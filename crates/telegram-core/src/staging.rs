//! Copy one explicit local selection from a checked descriptor into private
//! session storage before allowing TDLib to reopen it. No original path leaves
//! this module as a request argument.
use crate::media::{MAX_DOCUMENT_BYTES as LIMIT, SelectedAttachment};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) struct Stage {
    path: PathBuf,
    dir: PathBuf,
}
impl Drop for Stage {
    fn drop(&mut self) {
        // Remove precisely what was staged, never recursively remove directories.
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.dir);
    }
}
#[cfg(unix)]
fn nofollow_open(path: &Path) -> io::Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    if !path.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || path.file_name().is_none()
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path"));
    }
    let mut folder = File::open("/")?;
    let mut iter = path
        .components()
        .filter_map(|c| {
            if let Component::Normal(s) = c {
                Some(s)
            } else {
                None
            }
        })
        .peekable();
    while let Some(name) = iter.next() {
        let name = CString::new(name.as_bytes())?;
        let leaf = iter.peek().is_none();
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | if leaf {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: folder is a live directory FD, name is a NUL-terminated single path component.
        let fd = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful openat returns a newly owned descriptor.
        let opened = unsafe { File::from_raw_fd(fd) };
        if leaf {
            return Ok(opened);
        }
        folder = opened;
    }
    Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path"))
}
#[cfg(unix)]
fn private_owned_dir(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    path.is_absolute()
        && !path.components().any(|c| matches!(c, Component::ParentDir))
        && path
            .ancestors()
            .all(|a| fs::symlink_metadata(a).is_ok_and(|m| m.is_dir()))
        && fs::symlink_metadata(path).is_ok_and(|m| {
            m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == unsafe { libc::geteuid() }
        })
}
#[cfg(unix)]
fn unchanged(a: &Metadata, b: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
impl Stage {
    #[cfg(unix)]
    pub(super) fn prepare(
        root: &Path,
        selection: &SelectedAttachment,
    ) -> Result<Self, &'static str> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if !private_owned_dir(root) {
            return Err("Private upload staging is unavailable.");
        }
        let (source, original) = selection.selection();
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .ok_or("Select a regular local file with a valid name.")?;
        let mut input =
            nofollow_open(source).map_err(|_| "Cannot open the selected regular file.")?;
        let before = input
            .metadata()
            .map_err(|_| "Cannot inspect the selected file.")?;
        if !before.is_file() || before.len() == 0 || before.len() > LIMIT {
            return Err("Select a nonempty regular file up to 128 MiB.");
        }
        if !unchanged(original, &before) {
            return Err("The selected file changed; select it again.");
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Cannot create private upload staging.")?
            .as_nanos();
        let dir = root.join(format!(
            ".upload-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|_| "Cannot create private upload staging.")?;
        let stage = Stage {
            path: dir.join(
                if selection.media_kind() == crate::media::MediaKind::Photo {
                    "photo.jpg"
                } else {
                    name
                },
            ),
            dir,
        };
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage.path)
            .map_err(|_| "Cannot create private upload copy.")?;
        let copied = io::copy(&mut (&mut input).take(LIMIT + 1), &mut output)
            .map_err(|_| "Cannot copy the selected file.")?;
        let after = input
            .metadata()
            .map_err(|_| "Cannot inspect the selected file.")?;
        if copied != before.len() || !unchanged(&before, &after) {
            return Err("The selected file changed; select it again.");
        }
        output
            .sync_all()
            .map_err(|_| "Cannot finish private upload copy.")?;
        Ok(stage)
    }
    #[cfg(not(unix))]
    pub(super) fn prepare(_: &Path, _: &SelectedAttachment) -> Result<Self, &'static str> {
        Err("Private upload staging is supported only on Unix.")
    }
    /// Only the immutable reviewed native recording may be staged; fixed
    /// filename, no caller-selected path, no file until explicit Send.
    #[cfg(unix)]
    pub(super) fn prepare_bytes(root: &Path, bytes: &[u8]) -> Result<Self, &'static str> {
        Self::prepare_fixed_bytes(root, bytes, "voice.ogg", crate::voice::MAX_BYTES)
    }
    #[cfg(unix)]
    pub(super) fn prepare_profile_photo(
        root: &Path,
        photo: &crate::media::SelectedProfilePhoto,
    ) -> Result<Self, &'static str> {
        Self::prepare_fixed_bytes(root, photo.bytes(), "profile.jpg", 10_000_000)
    }
    #[cfg(not(unix))]
    pub(super) fn prepare_profile_photo(
        _: &Path,
        _: &crate::media::SelectedProfilePhoto,
    ) -> Result<Self, &'static str> {
        Err("Private profile photo staging is unavailable.")
    }
    #[cfg(unix)]
    fn prepare_fixed_bytes(
        root: &Path,
        bytes: &[u8],
        name: &'static str,
        max: usize,
    ) -> Result<Self, &'static str> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if !private_owned_dir(root) || bytes.is_empty() || bytes.len() > max {
            return Err("Private upload staging is unavailable.");
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Cannot create upload staging.")?
            .as_nanos();
        let dir = root.join(format!(
            ".upload-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|_| "Cannot create private upload staging.")?;
        let stage = Stage {
            path: dir.join(name),
            dir,
        };
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage.path)
            .map_err(|_| "Cannot create private upload copy.")?;
        output
            .write_all(bytes)
            .and_then(|_| output.sync_all())
            .map_err(|_| "Cannot finish private upload copy.")?;
        Ok(stage)
    }
    #[cfg(not(unix))]
    pub(super) fn prepare_bytes(_: &Path, _: &[u8]) -> Result<Self, &'static str> {
        Err("Voice staging is unavailable.")
    }
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}
