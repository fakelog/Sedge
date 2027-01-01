//! Export only an existing verified local-media capability. On Linux an
//! anonymous inode in the chosen directory is streamed and synced, then the
//! exact inode is published without replacing any existing directory entry.
//! Filesystems without that primitive are deliberately not downgraded.
use super::LocalMedia;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const MAX_EXPORT_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    fn check(&self) -> Result<(), String> {
        if self.0.load(Ordering::Acquire) {
            Err("Save cancelled.".into())
        } else {
            Ok(())
        }
    }
}

impl LocalMedia {
    /// A file-size bound, not an authorization: the caller must still obtain
    /// current native message permission and the user-selected destination.
    pub fn export_size(&self, file_id: i32) -> Option<u64> {
        #[cfg(target_os = "linux")]
        {
            (self.file_id == file_id && self.identity.size <= MAX_EXPORT_BYTES)
                .then_some(self.identity.size)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = file_id;
            None
        }
    }

    pub fn prepare_export(
        &self,
        file_id: i32,
        destination: &Path,
        cancel: Cancellation,
    ) -> Result<PreparedExport, String> {
        #[cfg(target_os = "linux")]
        {
            linux::prepare(self, file_id, destination, cancel)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (file_id, destination, cancel);
            Err("Atomic save is unavailable on this platform.".into())
        }
    }
}
/// A private anonymous file, never a successful save yet. Dropping it abandons
/// the staged data (including on stale picker/permission/session changes).
pub struct PreparedExport {
    #[cfg(target_os = "linux")]
    state: linux::Prepared,
}
impl PreparedExport {
    /// Called only after the visible application rechecks its exact scope and
    /// source. On success the chosen filename refers to the verified copy.
    pub fn publish(self) -> Result<u64, String> {
        #[cfg(target_os = "linux")]
        {
            self.state.publish()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err("Atomic save is unavailable on this platform.".into())
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::media::open_media_dir;
    use std::{
        ffi::CString,
        fs::{File, Metadata},
        io::{self, Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
        path::{Component, PathBuf},
    };
    fn identity(m: &Metadata) -> (u64, u64) {
        (m.dev(), m.ino())
    }
    fn destination_parts(path: &Path) -> Result<(&Path, CString), String> {
        let raw = path.as_os_str().as_bytes();
        let last = raw.rsplit(|b| *b == b'/').next().unwrap_or_default();
        if !path.is_absolute()
            || last.is_empty()
            || last == b"."
            || last == b".."
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err("Choose an absolute, new file path.".into());
        }
        let name = CString::new(last).map_err(|_| "Invalid destination name.")?;
        Ok((path.parent().ok_or("Invalid destination directory.")?, name))
    }
    fn stat_at(dir: &File, name: &CString) -> io::Result<libc::stat> {
        // SAFETY: descriptor and C string are owned; initialize stat on success.
        let mut stat = std::mem::MaybeUninit::uninit();
        let rc = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { stat.assume_init() })
        }
    }
    fn require_absent(dir: &File, name: &CString) -> Result<(), String> {
        match stat_at(dir, name) {
            Ok(_) => {
                Err("A file already exists at the chosen destination. Nothing was replaced.".into())
            }
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
            Err(_) => Err("Cannot check the chosen destination.".into()),
        }
    }
    fn verify_parent(dir: &File, path: &Path) -> Result<(), String> {
        let current = open_media_dir(path)
            .map_err(|_| "The chosen destination directory changed or contains a symbolic link.")?;
        let a = dir
            .metadata()
            .map_err(|_| "Cannot inspect destination directory.")?;
        let b = current
            .metadata()
            .map_err(|_| "Cannot recheck destination directory.")?;
        if !a.is_dir() || !b.is_dir() || identity(&a) != identity(&b) {
            return Err("The chosen destination directory changed.".into());
        }
        Ok(())
    }
    fn anonymous_file(dir: &File) -> Result<File, String> {
        // SAFETY: create an anonymous, private regular file on the exact
        // chosen directory descriptor. No path-visible temp name exists.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c".".as_ptr(),
                libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(
                "This destination does not support safe anonymous-file saving, or is not writable."
                    .into(),
            );
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    fn exact_link(tmp: &File, dir: &File, name: &CString) -> Result<(), String> {
        // Link the actual anonymous descriptor, not an attacker-replaceable
        // path. linkat never replaces its destination.
        let rc = unsafe {
            libc::linkat(
                tmp.as_raw_fd(),
                c"".as_ptr(),
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::AT_EMPTY_PATH,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let first = io::Error::last_os_error();
        if first.raw_os_error() == Some(libc::EEXIST) {
            return Err("The chosen destination already exists. Nothing was replaced.".into());
        }
        // Unprivileged Linux linkat(AT_EMPTY_PATH) can require a capability.
        // Only the kernel's self-descriptor link is followed here, never
        // a caller-supplied symbolic link.
        if matches!(
            first.raw_os_error(),
            Some(libc::ENOENT | libc::EPERM | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            let fd_path = CString::new(format!("/proc/self/fd/{}", tmp.as_raw_fd()))
                .map_err(|_| "Invalid descriptor.")?;
            let rc = unsafe {
                libc::linkat(
                    libc::AT_FDCWD,
                    fd_path.as_ptr(),
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::AT_SYMLINK_FOLLOW,
                )
            };
            if rc == 0 {
                return Ok(());
            }
            if io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
                return Err("The chosen destination already exists. Nothing was replaced.".into());
            }
        }
        Err(
            "The destination could not publish this file without replacing an existing entry."
                .into(),
        )
    }

    pub(super) struct Prepared {
        proof: LocalMedia,
        file_id: i32,
        source: File,
        dir: File,
        parent: PathBuf,
        name: CString,
        temp: File,
        copied: u64,
        cancel: Cancellation,
    }
    pub(super) fn prepare(
        proof: &LocalMedia,
        file_id: i32,
        destination: &Path,
        cancel: Cancellation,
    ) -> Result<PreparedExport, String> {
        cancel.check()?;
        let size = proof
            .export_size(file_id)
            .ok_or("The verified attachment exceeds the 4 GiB save limit or changed.")?;
        let (parent, name) = destination_parts(destination)?;
        // Never place an export in its own profile/database/cache tree.
        if proof
            .root
            .parent()
            .is_some_and(|profile| destination.starts_with(profile))
        {
            return Err("Choose a destination outside this application's private profile.".into());
        }
        let dir = open_media_dir(parent)
            .map_err(|_| "Choose an existing destination directory without symbolic links.")?;
        require_absent(&dir, &name)?;
        let mut source = proof.open_verified_file(file_id)?;
        verify_parent(&dir, parent)?;
        cancel.check()?;
        let mut temp = anonymous_file(&dir)?;
        let mut buf = vec![0u8; 128 * 1024];
        let mut copied = 0u64;
        while copied < size {
            cancel.check()?;
            let want = (size - copied).min(buf.len() as u64) as usize;
            let read = source
                .read(&mut buf[..want])
                .map_err(|_| "Cannot read the verified downloaded file.")?;
            if read == 0 {
                return Err("The downloaded file changed while copying.".into());
            }
            cancel.check()?;
            temp.write_all(&buf[..read])
                .map_err(|_| "Cannot write the chosen destination.")?;
            copied += read as u64;
        }
        proof.check_verified_file(&source)?;
        let _ = proof.open_verified_file(file_id)?;
        cancel.check()?;
        temp.sync_all()
            .map_err(|_| "Cannot finish writing the destination file.")?;
        let md = temp.metadata().map_err(|_| "Cannot inspect staged copy.")?;
        if !md.is_file() || md.nlink() != 0 || md.len() != size {
            return Err("The staged copy changed.".into());
        }
        Ok(PreparedExport {
            state: Prepared {
                proof: proof.clone(),
                file_id,
                source,
                dir,
                parent: parent.to_owned(),
                name,
                temp,
                copied,
                cancel,
            },
        })
    }
    impl Prepared {
        pub(super) fn publish(self) -> Result<u64, String> {
            self.cancel.check()?;
            self.proof.check_verified_file(&self.source)?;
            let _ = self.proof.open_verified_file(self.file_id)?;
            verify_parent(&self.dir, &self.parent)?;
            require_absent(&self.dir, &self.name)?;
            let before = self
                .temp
                .metadata()
                .map_err(|_| "Cannot inspect staged copy.")?;
            if before.nlink() != 0 || !before.is_file() || before.len() != self.copied {
                return Err("The staged copy changed.".into());
            }
            self.cancel.check()?;
            exact_link(&self.temp, &self.dir, &self.name)?;
            // The visible entry must identify the exact inode and copied byte
            // count. Never unlink an unrelated entry on a post-publication race.
            let verified = stat_at(&self.dir, &self.name).is_ok_and(|st| {
                st.st_dev as u64 == before.dev()
                    && st.st_ino as u64 == before.ino()
                    && st.st_mode & libc::S_IFMT == libc::S_IFREG
                    && st.st_size >= 0
                    && st.st_size as u64 == self.copied
            });
            if !verified || verify_parent(&self.dir, &self.parent).is_err() {
                return Err("The destination changed just after publishing. Check the chosen location; no other file was removed.".into());
            }
            // The completed bytes were already fsynced. Directory durability
            // is best effort on filesystems that don't implement fsync.
            let _ = self.dir.sync_all();
            Ok(self.copied)
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::media::FileTransfer;
    use serde_json::json;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt, symlink},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Fixture {
        root: PathBuf,
        files: PathBuf,
        source: PathBuf,
        destination: PathBuf,
        proof: LocalMedia,
        data: Vec<u8>,
    }
    impl Fixture {
        fn new() -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "sedge-export-fixture-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let profile = root.join("profile");
            let files = profile.join("files");
            let destination = root.join("destination");
            for p in [&profile, &files, &destination] {
                fs::DirBuilder::new().mode(0o700).create(p).unwrap();
            }
            let source = files.join("cached.bin");
            let data = (0..(640 * 1024))
                .map(|i| (i % 251) as u8)
                .collect::<Vec<_>>();
            fs::write(&source, &data).unwrap();
            let raw = json!({"@type":"file","id":42,"size":data.len(),"local":{"@type":"localFile","path":source,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}});
            let transfer = FileTransfer::from_file(&raw).unwrap();
            let proof = LocalMedia::verify(&files, &raw, &transfer).unwrap();
            Self {
                root,
                files,
                source,
                destination,
                proof,
                data,
            }
        }
        fn choose(&self) -> PathBuf {
            self.destination.join("chosen.bin")
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn verified_large_copy_is_anonymous_until_exact_atomic_publication() {
        let f = Fixture::new();
        let selected = f.choose();
        let staged = f
            .proof
            .prepare_export(42, &selected, Cancellation::default())
            .unwrap();
        assert!(!selected.exists());
        assert_eq!(fs::read_dir(&f.destination).unwrap().count(), 0);
        assert_eq!(staged.publish().unwrap(), f.data.len() as u64);
        assert_eq!(fs::read(&selected).unwrap(), f.data);
        assert_eq!(fs::read(&f.source).unwrap(), f.data);
        assert_eq!(fs::metadata(&selected).unwrap().mode() & 0o077, 0);
        assert_eq!(fs::metadata(&selected).unwrap().nlink(), 1);
        assert_ne!(
            fs::metadata(&selected).unwrap().ino(),
            fs::metadata(&f.source).unwrap().ino()
        );
    }

    #[test]
    fn same_source_existing_or_symlink_destinations_never_change() {
        let f = Fixture::new();
        let selected = f.choose();
        fs::write(&selected, b"existing").unwrap();
        assert!(
            f.proof
                .prepare_export(42, &selected, Cancellation::default())
                .is_err()
        );
        assert_eq!(fs::read(&selected).unwrap(), b"existing");
        assert!(
            f.proof
                .prepare_export(42, &f.source, Cancellation::default())
                .is_err()
        );
        assert!(
            f.proof
                .prepare_export(42, &f.files.join("new"), Cancellation::default())
                .is_err()
        );
        fs::remove_file(&selected).unwrap();
        symlink(&f.source, &selected).unwrap();
        assert!(
            f.proof
                .prepare_export(42, &selected, Cancellation::default())
                .is_err()
        );
        assert!(
            fs::symlink_metadata(&selected)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let alias = f.root.join("alias");
        symlink(&f.destination, &alias).unwrap();
        assert!(
            f.proof
                .prepare_export(42, &alias.join("new"), Cancellation::default())
                .is_err()
        );
        assert!(
            f.proof
                .prepare_export(42, Path::new("relative.bin"), Cancellation::default())
                .is_err()
        );
        assert_eq!(fs::read(&f.source).unwrap(), f.data);
    }

    #[test]
    fn destination_race_and_cancel_drop_anonymous_copy_without_overwrite() {
        let f = Fixture::new();
        let selected = f.choose();
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert!(f.proof.prepare_export(42, &selected, cancelled).is_err());
        let cancel = Cancellation::default();
        let staged = f
            .proof
            .prepare_export(42, &selected, cancel.clone())
            .unwrap();
        cancel.cancel();
        assert!(staged.publish().is_err());
        assert_eq!(fs::read_dir(&f.destination).unwrap().count(), 0);
        let staged = f
            .proof
            .prepare_export(42, &selected, Cancellation::default())
            .unwrap();
        fs::write(&selected, b"racing writer").unwrap();
        assert!(staged.publish().is_err());
        assert_eq!(fs::read(&selected).unwrap(), b"racing writer");
        assert_eq!(fs::read_dir(&f.destination).unwrap().count(), 1);
    }

    #[test]
    fn replaced_source_or_destination_parent_invalidates_publication() {
        let f = Fixture::new();
        let selected = f.choose();
        let staged = f
            .proof
            .prepare_export(42, &selected, Cancellation::default())
            .unwrap();
        let original = f.files.join("original");
        fs::rename(&f.source, &original).unwrap();
        fs::write(&f.source, &f.data).unwrap();
        assert!(staged.publish().is_err());
        assert!(!selected.exists());
        assert!(
            f.proof
                .prepare_export(42, &selected, Cancellation::default())
                .is_err()
        );
        fs::remove_file(&f.source).unwrap();
        symlink(&original, &f.source).unwrap();
        assert!(
            f.proof
                .prepare_export(42, &selected, Cancellation::default())
                .is_err()
        );
        assert_eq!(fs::read(&original).unwrap(), f.data);
        let g = Fixture::new();
        let dest = g.choose();
        let staged = g
            .proof
            .prepare_export(42, &dest, Cancellation::default())
            .unwrap();
        let moved = g.root.join("moved");
        fs::rename(&g.destination, &moved).unwrap();
        fs::create_dir(&g.destination).unwrap();
        assert!(staged.publish().is_err());
        assert!(!dest.exists() && !moved.join("chosen.bin").exists());
    }
}
