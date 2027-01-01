//! Local per-profile database key management. Protection is limited to storage
//! separation from the database: the raw secret is stored in this same profile,
//! so it does not defend against a process with the user's filesystem access.
use crate::{DcMode, StorageState};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

const KEY_FILE: &str = "database.key";
const LOCK_FILE: &str = ".session.lock";
const TEST_MARKER: &str = ".test-dc-v1";
const TEST_MARKER_CONTENT: &[u8] = b"sedge-test-dc-v1\n";
const KEY_LEN: usize = 32;
pub(super) struct DatabaseKey(Zeroizing<[u8; KEY_LEN]>);
impl DatabaseKey {
    pub(super) fn secret(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
    pub(super) fn base64(&self) -> String {
        STANDARD.encode(&*self.0)
    }
    #[cfg(test)]
    pub(super) fn test_key() -> Self {
        Self::test_key_with(0x19)
    }
    #[cfg(test)]
    pub(super) fn test_key_with(byte: u8) -> Self {
        Self(Zeroizing::new([byte; KEY_LEN]))
    }
}
/// Device and inode of an identity-bound profile directory.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DirectoryIdentity(pub u64, pub u64);
/// A read-only directory handle pins the identity until the explicit choice
/// is consumed. Its inode cannot be recycled after unlink/recreate while
/// the handle remains open. It does not acquire or duplicate the session lock.
#[derive(Clone)]
struct DirectoryPin {
    identity: DirectoryIdentity,
    file: Arc<File>,
}
/// A local profile choice binds the exact lane and existing directory identity
/// (or an explicitly unoccupied location). It contains no account credentials.
#[derive(Clone)]
pub struct LocalProfileSelection {
    path: PathBuf,
    mode: DcMode,
    root: Option<DirectoryPin>,
    parent: PathBuf,
    parent_pin: DirectoryPin,
}
impl LocalProfileSelection {
    pub fn path(&self) -> &Path {
        &self.path
    }
}
/// The worker owns the separate lock file and read-only root handle until it terminates.
pub(super) struct PreparedProfile {
    pub key: DatabaseKey,
    pub lock: File,
    pub root_guard: File,
    pub root_identity: DirectoryIdentity,
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    };
    fn uid() -> u32 {
        unsafe { libc::geteuid() }
    }
    fn checked_path(p: &Path) -> Result<(), String> {
        if !p.is_absolute()
            || p.parent().is_none()
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("A dedicated absolute session directory is required.".into());
        }
        Ok(())
    }
    pub(crate) fn validate_dc_path(p: &Path, mode: DcMode) -> Result<(), String> {
        checked_path(p)?;
        let names = p
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>();
        let has_test_component = names.iter().any(|name| {
            *name == DcMode::Test.base_name() || name.starts_with("sedge-test-dc-profile-")
        });
        if mode == DcMode::Production {
            if has_test_component {
                return Err("A Test DC profile cannot be opened in production mode.".into());
            }
            return Ok(());
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Test DC requires a dedicated test profile name.")?;
        if DcMode::Test.profile_id(name).is_none()
            || names
                .iter()
                .take(names.len().saturating_sub(1))
                .any(|name| {
                    *name == DcMode::Production.base_name()
                        || name.starts_with("sedge-profile-")
                        || *name == DcMode::Test.base_name()
                        || name.starts_with("sedge-test-dc-profile-")
                })
        {
            return Err("Test DC requires an independent sedge-test-dc profile, not a nested or production profile.".into());
        }
        // Never traverse a symlink or alias, including an ancestor of a not-yet
        // created profile. Existing ancestors must resolve to the literal path.
        let mut nearest = None;
        let ancestors = p.ancestors().collect::<Vec<_>>();
        // Walk from the filesystem root so an aliased ancestor is rejected
        // before even inspecting a hypothetical child within its target.
        for ancestor in ancestors.into_iter().rev() {
            match fs::symlink_metadata(ancestor) {
                Ok(md) => {
                    if !md.is_dir() || fs::canonicalize(ancestor).ok().as_deref() != Some(ancestor)
                    {
                        return Err("Test DC storage requires canonical, real directory paths without symlinks.".into());
                    }
                    if ancestor != p {
                        nearest = Some(md);
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                Err(_) => return Err("Cannot validate the Test DC storage path.".into()),
            }
        }
        // The nearest existing parent must be owned by this user and not
        // writable by another user/group. The profile itself is mode 0700.
        if nearest.is_none_or(|md| md.uid() != uid() || md.mode() & 0o022 != 0) {
            return Err(
                "Test DC requires an owned data parent directory that other users cannot modify."
                    .into(),
            );
        }
        Ok(())
    }
    fn valid_dir(md: &fs::Metadata) -> bool {
        md.is_dir() && md.uid() == uid() && md.mode() & 0o7777 == 0o700
    }
    fn valid_key(md: &fs::Metadata) -> bool {
        md.is_file()
            && md.uid() == uid()
            && md.mode() & 0o7777 == 0o600
            && md.nlink() == 1
            && md.len() == KEY_LEN as u64
    }
    pub(crate) fn private_dir(p: &Path) -> Result<(), String> {
        checked_path(p)?;
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(p)
            .map_err(|_| "Cannot create private session directory.")?;
        let md = fs::symlink_metadata(p).map_err(|_| "Cannot inspect session directory.")?;
        if !valid_dir(&md) {
            return Err(
                "Session directory must be a real directory owned by you with mode 0700.".into(),
            );
        }
        Ok(())
    }
    fn directory_has_contents(p: &Path) -> Result<bool, String> {
        match fs::symlink_metadata(p) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Ok(md) if valid_dir(&md) => fs::read_dir(p)
                .map_err(|_| "Cannot inspect session data.".into())
                .and_then(|mut it| match it.next() {
                    None => Ok(false),
                    Some(Ok(_)) => Ok(true),
                    Some(Err(_)) => Err("Cannot inspect session data.".into()),
                }),
            _ => Err(
                "Existing session directories must be real private mode 0700 directories.".into(),
            ),
        }
    }
    fn marker_present(p: &Path) -> Result<bool, String> {
        let marker = p.join(TEST_MARKER);
        let mut file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(marker)
        {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err("Cannot open the private Test DC identity marker.".into()),
        };
        let md = file
            .metadata()
            .map_err(|_| "Cannot inspect the Test DC identity marker.")?;
        if !md.is_file()
            || md.uid() != uid()
            || md.mode() & 0o7777 != 0o600
            || md.nlink() != 1
            || md.len() != TEST_MARKER_CONTENT.len() as u64
        {
            return Err("Invalid Test DC identity marker.".into());
        }
        let mut bytes = [0u8; TEST_MARKER_CONTENT.len()];
        file.read_exact(&mut bytes)
            .map_err(|_| "Cannot read the Test DC identity marker.")?;
        if bytes != TEST_MARKER_CONTENT {
            return Err("Invalid Test DC identity marker.".into());
        }
        Ok(true)
    }
    fn create_marker(p: &Path) -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(p.join(TEST_MARKER))
            .map_err(|_| "Cannot create the private Test DC identity marker.")?;
        file.write_all(TEST_MARKER_CONTENT)
            .and_then(|_| file.sync_all())
            .map_err(|_| "Cannot persist the Test DC identity marker.")?;
        File::open(p)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| "Cannot persist the Test DC profile directory entry.".into())
    }
    pub(crate) fn inspect_for_dc(p: &Path, mode: DcMode) -> Result<StorageState, String> {
        validate_dc_path(p, mode)?;
        let root = match fs::symlink_metadata(p) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(StorageState::Fresh),
            Ok(md) if valid_dir(&md) => md,
            _ => {
                return Err("Session directory must be a real private mode 0700 directory.".into());
            }
        };
        drop(root);
        if mode == DcMode::Test && !marker_present(p)? {
            // No marker means no established test identity. Never inspect a
            // database/key that might be a copied or misnamed production profile.
            let entries = fs::read_dir(p).map_err(|_| "Cannot inspect the test profile.")?;
            for entry in entries {
                if entry
                    .map_err(|_| "Cannot inspect the test profile.")?
                    .file_name()
                    != LOCK_FILE
                {
                    return Err("Unmarked existing profile: Test DC will not open, copy or migrate it. Choose a fresh test profile.".into());
                }
            }
            return Ok(StorageState::Fresh);
        }
        if mode == DcMode::Production {
            match fs::symlink_metadata(p.join(TEST_MARKER)) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Ok(_) => {
                    return Err("A Test DC profile cannot be opened in production mode.".into());
                }
                Err(_) => return Err("Cannot verify the profile's data center identity.".into()),
            }
        }
        let data = directory_has_contents(&p.join("database"))?;
        let files = directory_has_contents(&p.join("files"))?;
        match fs::symlink_metadata(p.join(KEY_FILE)){
            Ok(md) if valid_key(&md)=>return Ok(StorageState::KeyPresent),
            Ok(_)=>return Err("The local database key is invalid or not a regular private 32-byte mode 0600 file. Restore its original copy.".into()),
            Err(e) if e.kind()==ErrorKind::NotFound=>{},
            Err(_)=>return Err("Cannot inspect the existing local database key.".into())
        }
        if data || files {
            return Ok(StorageState::ExistingWithoutKey);
        }
        // Do not assume an unfamiliar or older profile layout is empty.
        let it = fs::read_dir(p).map_err(|_| "Cannot inspect the session directory.")?;
        for entry in it {
            let name = entry
                .map_err(|_| "Cannot inspect the session directory.")?
                .file_name();
            if name != "database"
                && name != "files"
                && name != LOCK_FILE
                && !(mode == DcMode::Test && name == TEST_MARKER)
            {
                return Ok(StorageState::ExistingWithoutKey);
            }
        }
        Ok(StorageState::Fresh)
    }
    fn identity(md: &fs::Metadata) -> DirectoryIdentity {
        DirectoryIdentity(md.dev(), md.ino())
    }
    fn real_ancestor(p: &Path) -> Result<(PathBuf, DirectoryIdentity), String> {
        let mut nearest = None;
        for ancestor in p.ancestors().collect::<Vec<_>>().into_iter().rev() {
            match fs::symlink_metadata(ancestor) {
                Ok(md)
                    if md.is_dir()
                        && fs::canonicalize(ancestor).ok().as_deref() == Some(ancestor) =>
                {
                    nearest = Some((ancestor.to_owned(), md));
                }
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                _ => {
                    return Err(
                        "Local profiles require real canonical directory paths, without aliases."
                            .into(),
                    );
                }
            }
        }
        let (parent, md) = nearest.ok_or("Cannot verify the local data parent.")?;
        if md.uid() != uid() || md.mode() & 0o022 != 0 {
            return Err("Choose an owned data parent not writable by other users.".into());
        }
        Ok((parent, identity(&md)))
    }
    fn local_root(p: &Path) -> Result<Option<DirectoryIdentity>, String> {
        match fs::symlink_metadata(p) {
            Ok(md) if valid_dir(&md) && fs::canonicalize(p).ok().as_deref() == Some(p) => {
                Ok(Some(identity(&md)))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            _ => Err("Selected profile must be a real private directory, without aliases.".into()),
        }
    }
    pub(crate) fn validate_local_parent(p: &Path, mode: DcMode) -> Result<(), String> {
        validate_dc_path(p, mode)?;
        let leaf = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Invalid profile name.")?;
        if mode.profile_id(leaf).is_none()
            || p.parent().into_iter().flat_map(Path::components).any(|c| {
                c.as_os_str().to_str().is_some_and(|n| {
                    DcMode::Production.profile_id(n).is_some()
                        || DcMode::Test.profile_id(n).is_some()
                })
            })
        {
            return Err(
                "Choose a dedicated sibling profile in the current data center lane.".into(),
            );
        }
        real_ancestor(p.parent().ok_or("Invalid profile parent.")?)?;
        Ok(())
    }
    pub(crate) fn select(
        p: &Path,
        mode: DcMode,
        absent: bool,
    ) -> Result<LocalProfileSelection, String> {
        validate_local_parent(p, mode)?;
        let (parent, parent_identity) =
            real_ancestor(p.parent().ok_or("Invalid profile parent.")?)?;
        let parent_pin = DirectoryPin {
            identity: parent_identity,
            file: Arc::new(open_directory(&parent, parent_identity)?),
        };
        let root_identity = local_root(p)?;
        if absent && root_identity.is_some() {
            return Err("The selected separate profile location is no longer unused.".into());
        }
        let root = root_identity
            .map(|identity| {
                open_directory(p, identity).map(|file| DirectoryPin {
                    identity,
                    file: Arc::new(file),
                })
            })
            .transpose()?;
        if inspect_for_dc(p, mode)? == StorageState::ExistingWithoutKey {
            return Err(missing_key());
        }
        let choice = LocalProfileSelection {
            path: p.to_owned(),
            mode,
            root,
            parent,
            parent_pin,
        };
        validate_selection(&choice, p, mode)?;
        Ok(choice)
    }
    pub(crate) fn validate_selection(
        choice: &LocalProfileSelection,
        p: &Path,
        mode: DcMode,
    ) -> Result<(), String> {
        if choice.path != p || choice.mode != mode {
            return Err("Choose the exact profile in the current data center lane.".into());
        }
        let (parent, parent_identity) =
            real_ancestor(p.parent().ok_or("Invalid profile parent.")?)?;
        // Verify both the retained descriptors and the paths. Retention
        // prevents inode reuse while a reviewed choice is waiting to open.
        let parent_md = choice
            .parent_pin
            .file
            .metadata()
            .map_err(|_| "Cannot verify the selected data parent.")?;
        let parent_valid = parent_md.is_dir()
            && parent_md.uid() == uid()
            && parent_md.mode() & 0o022 == 0
            && parent_md.nlink() > 0
            && identity(&parent_md) == choice.parent_pin.identity;
        let root_valid = choice.root.as_ref().is_none_or(|pin| {
            pin.file
                .metadata()
                .is_ok_and(|md| valid_dir(&md) && md.nlink() > 0 && identity(&md) == pin.identity)
        });
        if !parent_valid
            || !root_valid
            || choice.parent != parent
            || choice.parent_pin.identity != parent_identity
            || choice.root.as_ref().map(|pin| pin.identity) != local_root(p)?
        {
            return Err("The selected local profile location changed. Choose the profile again; no data has been opened.".into());
        }
        Ok(())
    }
    pub(crate) fn prepare_selected(
        p: &Path,
        mode: DcMode,
        choice: &LocalProfileSelection,
    ) -> Result<PreparedProfile, String> {
        validate_selection(choice, p, mode)?;
        if choice.root.is_some() {
            return prepare_locked(p, mode, Some(choice));
        }
        // Create absent components exclusively through an open, identity-bound
        // parent descriptor. Never accept a concurrently occupied fresh slot.
        let mut next = choice.parent.clone();
        let mut current = choice.parent_pin.clone();
        let mut parent = choice.parent.clone();
        let mut parent_pin = current.clone();
        for component in p
            .strip_prefix(&choice.parent)
            .map_err(|_| "Invalid profile path.")?
            .components()
        {
            // Work through the retained descriptor rather than reopen a path
            // that could now point at a newly allocated directory.
            if real_ancestor(&next)? != (next.clone(), current.identity) {
                return Err("Profile parent changed while creating the selected slot.".into());
            }
            let dir = &current.file;
            let name = std::ffi::CString::new(component.as_os_str().as_encoded_bytes())
                .map_err(|_| "Invalid profile name.")?;
            // SAFETY: retained validated directory descriptor and NUL-terminated
            // single path component. mkdirat is exclusive, no overwrite.
            if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                return Err(
                    "The chosen profile location was not created exclusively. Choose again.".into(),
                );
            }
            // Capture the created directory from the retained parent, then
            // ensure the pathname still resolves to that exact directory.
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err("Cannot verify the newly created profile directory.".into());
            }
            let child = unsafe { File::from_raw_fd(fd) };
            let md = child
                .metadata()
                .map_err(|_| "Cannot verify the newly created profile directory.")?;
            if !valid_dir(&md) || md.nlink() == 0 {
                return Err("New profile directory is not private.".into());
            }
            parent = next.clone();
            parent_pin = current;
            next.push(component);
            current = DirectoryPin {
                identity: identity(&md),
                file: Arc::new(child),
            };
            if local_root(&next)? != Some(current.identity)
                || real_ancestor(&parent)? != (parent.clone(), parent_pin.identity)
            {
                return Err("Profile parent changed while creating the selected slot.".into());
            }
        }
        let locked_choice = LocalProfileSelection {
            path: p.to_owned(),
            mode,
            root: Some(current),
            parent,
            parent_pin,
        };
        prepare_locked(p, mode, Some(&locked_choice))
    }
    fn open_directory(p: &Path, expected: DirectoryIdentity) -> Result<File, String> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(p)
            .map_err(|_| "Cannot open the selected directory.")?;
        if identity(
            &dir.metadata()
                .map_err(|_| "Cannot verify selected directory.")?,
        ) != expected
        {
            return Err("The selected directory identity changed.".into());
        }
        Ok(dir)
    }
    fn local_lock(dir: &File) -> Result<File, String> {
        // SAFETY: open only the fixed lock filename under a verified directory.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c".session.lock".as_ptr(),
                libc::O_RDWR
                    | libc::O_CREAT
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_CLOEXEC,
                0o600 as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err("Cannot open the private session lock.".into());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let md = file
            .metadata()
            .map_err(|_| "Cannot inspect session lock.")?;
        if !md.is_file() || md.uid() != uid() || md.mode() & 0o7777 != 0o600 || md.nlink() != 1 {
            return Err("Session lock must be a regular private file.".into());
        }
        // SAFETY: the owned descriptor remains open until the worker exits.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("This session profile is already open or cannot be locked.".into());
        }
        Ok(file)
    }
    fn read_key(p: &Path) -> Result<DatabaseKey, String> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(p.join(KEY_FILE))
            .map_err(|_| "Cannot read the local database key.")?;
        if !valid_key(
            &file
                .metadata()
                .map_err(|_| "Cannot inspect the local database key.")?,
        ) {
            return Err(
                "Invalid local database key file. Restore the original private key.".into(),
            );
        }
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        file.read_exact(&mut *bytes)
            .map_err(|_| "Cannot read the complete database key.")?;
        let mut trailing = [0u8; 1];
        if file
            .read(&mut trailing)
            .map_err(|_| "Cannot verify database key size.")?
            != 0
        {
            return Err("Invalid database key length.".into());
        }
        Ok(DatabaseKey(bytes))
    }
    fn new_key(p: &Path) -> Result<DatabaseKey, String> {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        getrandom::fill(&mut *key)
            .map_err(|_| "The operating system could not generate a database key.")?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| "Cannot generate a private temporary name.")?;
        let tmp = p.join(format!(
            ".key-{}.tmp",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        let target = p.join(KEY_FILE);
        // Write and fsync before atomic no-clobber publication. A crash may leave
        // a private temporary file; it is never interpreted as a working key.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
            .map_err(|_| "Cannot create the private database key.")?;
        let write = (|| {
            file.write_all(&*key)
                .map_err(|_| "Cannot write the database key.")?;
            file.sync_all()
                .map_err(|_| "Cannot persist the database key.")?;
            if !valid_key(
                &file
                    .metadata()
                    .map_err(|_| "Cannot inspect new database key.")?,
            ) {
                return Err("New key is not a private mode 0600 regular file.");
            }
            fs::hard_link(&tmp, &target).map_err(
                |_| "Cannot publish the new database key without replacing an existing file.",
            )?;
            Ok::<_, &str>(())
        })();
        // Only remove the temporary file this invocation created. Never delete or
        // repair an existing database, key or previously abandoned file.
        fs::remove_file(&tmp).map_err(|_| "The private temporary key could not be cleaned up.")?;
        write?;
        File::open(p)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| "Cannot persist the session directory entry.")?;
        read_key(p)
    }
    pub(crate) fn prepare_for_dc(p: &Path, mode: DcMode) -> Result<PreparedProfile, String> {
        // Refuse legacy/unknown or broken data before touching a pre-existing profile.
        let inspected = inspect_for_dc(p, mode)?;
        if inspected == StorageState::ExistingWithoutKey {
            return Err(missing_key());
        }
        private_dir(p)?;
        validate_dc_path(p, mode)?;
        prepare_locked(p, mode, None)
    }
    fn prepare_locked(
        p: &Path,
        mode: DcMode,
        choice: Option<&LocalProfileSelection>,
    ) -> Result<PreparedProfile, String> {
        if let Some(choice) = choice {
            validate_selection(choice, p, mode)?;
        }
        let root_md =
            fs::symlink_metadata(p).map_err(|_| "Cannot verify the locked profile directory.")?;
        if !valid_dir(&root_md) {
            return Err("Cannot verify the locked profile directory.".into());
        }
        let root_identity = DirectoryIdentity(root_md.dev(), root_md.ino());
        let root_guard = match choice.and_then(|t| t.root.as_ref()) {
            Some(pin) if pin.identity == root_identity => pin
                .file
                .try_clone()
                .map_err(|_| "Cannot retain the selected profile directory.")?,
            Some(_) => return Err("The selected profile identity changed.".into()),
            None => open_directory(p, root_identity)?,
        };
        let lock = local_lock(&root_guard)?;
        let locked_md = fs::symlink_metadata(p).map_err(|_| "Cannot verify the locked profile.")?;
        if !valid_dir(&locked_md) || identity(&locked_md) != root_identity {
            return Err("The locked profile identity changed.".into());
        }
        if let Some(choice) = choice {
            validate_selection(choice, p, mode)?;
        }
        // Inspect again while holding the profile lock (another instance may have
        // prepared a key while we were getting the lock).
        let key = match inspect_for_dc(p, mode)? {
            StorageState::KeyPresent => read_key(p)?,
            StorageState::Fresh => {
                if mode == DcMode::Test && !marker_present(p)? {
                    create_marker(p)?;
                }
                new_key(p)?
            }
            StorageState::ExistingWithoutKey => return Err(missing_key()),
        };
        for child in ["database", "files"] {
            private_dir(&p.join(child))?
        }
        let final_md =
            fs::symlink_metadata(p).map_err(|_| "Cannot verify the locked profile directory.")?;
        let lock_md = fs::symlink_metadata(p.join(LOCK_FILE))
            .map_err(|_| "Cannot verify the locked profile identity.")?;
        let retained = lock
            .metadata()
            .map_err(|_| "Cannot verify the locked profile identity.")?;
        if !valid_dir(&final_md)
            || DirectoryIdentity(final_md.dev(), final_md.ino()) != root_identity
            || lock_md.dev() != retained.dev()
            || lock_md.ino() != retained.ino()
            || lock_md.nlink() != 1
        {
            return Err("The profile identity changed while opening it.".into());
        }
        if let Some(choice) = choice {
            validate_selection(choice, p, mode)?;
        }
        Ok(PreparedProfile {
            key,
            lock,
            root_guard,
            root_identity,
        })
    }
    fn missing_key() -> String {
        "This profile already contains session data but has no database key. It may be an older unencrypted session or a session whose key was lost. Restore its original key or choose a different, empty profile. Existing files have not been migrated or deleted.".into()
    }
}
#[cfg(all(unix, test))]
pub(super) use unix::private_dir;
#[cfg(unix)]
pub(super) use unix::{
    inspect_for_dc, prepare_for_dc, prepare_selected, select, validate_dc_path,
    validate_local_parent, validate_selection,
};
#[cfg(not(unix))]
pub(super) fn validate_local_parent(_: &Path, _: DcMode) -> Result<(), String> {
    Err("Private session storage is supported only on Unix.".into())
}
#[cfg(not(unix))]
pub(super) fn select(_: &Path, _: DcMode, _: bool) -> Result<LocalProfileSelection, String> {
    Err("Private session storage is supported only on Unix.".into())
}
#[cfg(not(unix))]
pub(super) fn validate_selection(
    _: &LocalProfileSelection,
    _: &Path,
    _: DcMode,
) -> Result<(), String> {
    Err("Private session storage is supported only on Unix.".into())
}
#[cfg(not(unix))]
pub(super) fn prepare_selected(
    _: &Path,
    _: DcMode,
    _: &LocalProfileSelection,
) -> Result<PreparedProfile, String> {
    Err("Private session storage is supported only on Unix.".into())
}
#[cfg(all(unix, test))]
pub(super) fn inspect(p: &Path) -> Result<StorageState, String> {
    inspect_for_dc(p, DcMode::Production)
}
#[cfg(all(unix, test))]
pub(super) fn prepare(p: &Path) -> Result<PreparedProfile, String> {
    prepare_for_dc(p, DcMode::Production)
}
#[cfg(not(unix))]
pub(super) fn validate_dc_path(_: &Path, _: DcMode) -> Result<(), String> {
    Err("Private session storage is supported only on Unix.".into())
}
#[cfg(not(unix))]
pub(super) fn inspect_for_dc(_: &Path, _: DcMode) -> Result<StorageState, String> {
    Err("Private session storage is supported only on Unix.".into())
}
#[cfg(not(unix))]
pub(super) fn prepare_for_dc(_: &Path, _: DcMode) -> Result<PreparedProfile, String> {
    Err("Private session storage is supported only on Unix.".into())
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new() -> Self {
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce).unwrap();
            let p = std::env::temp_dir().join(format!(
                "sedge-storage-test-{}",
                nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
            ));
            private_dir(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn profile_choice_pins_unlinked_root_and_parent_until_explicit_reselection() {
        let identity = |md: &fs::Metadata| DirectoryIdentity(md.dev(), md.ino());
        let tmp = Tmp::new();
        let slot = tmp.0.join("sedge");
        private_dir(&slot).unwrap();
        let ticket = select(&slot, DcMode::Production, false).unwrap();
        let root = ticket.root.as_ref().unwrap();
        let old = root.identity;
        fs::remove_dir(&slot).unwrap();
        assert_eq!(
            root.file.metadata().unwrap().nlink(),
            0,
            "retained directory descriptor survives unlink"
        );
        private_dir(&slot).unwrap();
        assert!(
            identity(&fs::symlink_metadata(&slot).unwrap()) != old,
            "a pinned inode cannot be recycled"
        );
        assert!(prepare_selected(&slot, DcMode::Production, &ticket).is_err());
        assert!(!slot.join(KEY_FILE).exists());
        assert!(!slot.join(LOCK_FILE).exists());
        let parent = tmp.0.join("data");
        private_dir(&parent).unwrap();
        let fresh = parent.join("sedge");
        let ticket = select(&fresh, DcMode::Production, true).unwrap();
        let old = ticket.parent_pin.identity;
        fs::remove_dir(&parent).unwrap();
        assert_eq!(ticket.parent_pin.file.metadata().unwrap().nlink(), 0);
        private_dir(&parent).unwrap();
        assert!(identity(&fs::symlink_metadata(&parent).unwrap()) != old);
        assert!(prepare_selected(&fresh, DcMode::Production, &ticket).is_err());
        assert!(!fresh.exists());
        // A newly reviewed slot still creates its own key/lock exclusively.
        let reselection = select(&fresh, DcMode::Production, true).unwrap();
        let prepared = prepare_selected(&fresh, DcMode::Production, &reselection).unwrap();
        assert!(identity(&prepared.root_guard.metadata().unwrap()) == prepared.root_identity);
        let existing = select(&fresh, DcMode::Production, false).unwrap();
        assert!(prepare_selected(&fresh, DcMode::Production, &existing).is_err());
        drop(prepared);
        drop(prepare_selected(&fresh, DcMode::Production, &existing).unwrap());
    }
    #[test]
    fn selected_slots_bind_lane_parent_and_exact_root_and_never_reuse_occupied_fresh_choice() {
        let tmp = Tmp::new();
        let default = tmp.0.join("sedge");
        let separate = tmp.0.join("sedge-profile-1");
        let test = tmp.0.join("sedge-test-dc");
        let choice = select(&default, DcMode::Production, true).unwrap();
        assert!(!default.exists());
        let prepared = prepare_selected(&default, DcMode::Production, &choice).unwrap();
        let original = fs::read(default.join(KEY_FILE)).unwrap();
        let reopen = select(&default, DcMode::Production, false).unwrap();
        assert!(
            prepare_selected(&default, DcMode::Production, &reopen).is_err(),
            "lock retained"
        );
        assert!(prepare_selected(&separate, DcMode::Production, &reopen).is_err());
        assert!(prepare_selected(&default, DcMode::Test, &reopen).is_err());
        drop(prepared);
        drop(prepare_selected(&default, DcMode::Production, &reopen).unwrap());
        let choice = select(&separate, DcMode::Production, true).unwrap();
        drop(prepare_for_dc(&separate, DcMode::Production).unwrap());
        let other_key = fs::read(separate.join(KEY_FILE)).unwrap();
        assert!(prepare_selected(&separate, DcMode::Production, &choice).is_err());
        assert_eq!(fs::read(separate.join(KEY_FILE)).unwrap(), other_key);
        assert_ne!(other_key, original);
        let choice = select(&test, DcMode::Test, true).unwrap();
        drop(prepare_selected(&test, DcMode::Test, &choice).unwrap());
        assert_ne!(fs::read(test.join(KEY_FILE)).unwrap(), original);
        let old = tmp.0.join("previous");
        fs::rename(&default, &old).unwrap();
        private_dir(&default).unwrap();
        assert!(prepare_selected(&default, DcMode::Production, &reopen).is_err());
        assert!(!default.join(KEY_FILE).exists());
        assert!(!default.join(LOCK_FILE).exists());
        assert_eq!(fs::read(old.join(KEY_FILE)).unwrap(), original);
    }
    #[test]
    fn selected_profiles_refuse_aliases_substituted_parents_and_create_missing_ancestry_exclusively()
     {
        let tmp = Tmp::new();
        let parent = tmp.0.join("data");
        private_dir(&parent).unwrap();
        let slot = parent.join("sedge");
        let selection = select(&slot, DcMode::Production, true).unwrap();
        let old = tmp.0.join("prior");
        fs::rename(&parent, &old).unwrap();
        private_dir(&parent).unwrap();
        assert!(prepare_selected(&slot, DcMode::Production, &selection).is_err());
        assert!(!slot.exists());
        let alias = tmp.0.join("alias");
        symlink(&parent, &alias).unwrap();
        assert!(select(&alias.join("sedge"), DcMode::Production, true).is_err());
        symlink(&old, &slot).unwrap();
        assert!(select(&slot, DcMode::Production, false).is_err());
        let fresh = tmp.0.join("fresh/deep/sedge");
        let selection = select(&fresh, DcMode::Production, true).unwrap();
        assert!(!fresh.exists());
        drop(prepare_selected(&fresh, DcMode::Production, &selection).unwrap());
        assert!(fresh.join(KEY_FILE).exists());
        let contested = tmp.0.join("contested/deep/sedge");
        let choice = select(&contested, DcMode::Production, true).unwrap();
        private_dir(contested.parent().unwrap()).unwrap();
        assert!(prepare_selected(&contested, DcMode::Production, &choice).is_err());
        assert!(!contested.exists());
    }
    #[test]
    fn test_dc_identity_is_private_persistent_and_disjoint_from_production() {
        let tmp = Tmp::new();
        let prod = tmp.0.join("sedge");
        let test = tmp.0.join("sedge-test-dc-profile-1");
        let production = prepare(&prod).unwrap();
        let production_key = fs::read(prod.join(KEY_FILE)).unwrap();
        drop(production);
        assert!(inspect_for_dc(&prod, DcMode::Test).is_err());
        assert!(prepare_for_dc(&prod, DcMode::Test).is_err());
        assert_eq!(
            inspect_for_dc(&test, DcMode::Test).unwrap(),
            StorageState::Fresh
        );
        assert!(!test.exists());
        let prepared = prepare_for_dc(&test, DcMode::Test).unwrap();
        let marker = test.join(TEST_MARKER);
        assert_eq!(fs::read(&marker).unwrap(), TEST_MARKER_CONTENT);
        assert_eq!(fs::metadata(&marker).unwrap().mode() & 0o7777, 0o600);
        assert_ne!(fs::read(test.join(KEY_FILE)).unwrap(), production_key);
        assert!(prepare_for_dc(&test, DcMode::Test).is_err());
        assert!(inspect(&test).is_err());
        assert!(prepare(&test).is_err());
        drop(prepared);
        assert_eq!(
            inspect_for_dc(&test, DcMode::Test).unwrap(),
            StorageState::KeyPresent
        );
        let reopened = prepare_for_dc(&test, DcMode::Test).unwrap();
        drop(reopened);
        assert_eq!(fs::read(prod.join(KEY_FILE)).unwrap(), production_key);
        // A test marker copied into a production-named profile must still block prod.
        let marked_prod = tmp.0.join("sedge-profile-1");
        private_dir(&marked_prod).unwrap();
        fs::copy(&marker, marked_prod.join(TEST_MARKER)).unwrap();
        assert!(inspect(&marked_prod).is_err());
        assert!(prepare(&marked_prod).is_err());
    }
    #[test]
    fn test_dc_rejects_aliases_nested_paths_and_unmarked_existing_data_without_touching_it() {
        let tmp = Tmp::new();
        let prod = tmp.0.join("sedge");
        private_dir(&prod).unwrap();
        let data = prod.join("existing-production");
        fs::write(&data, b"fixture production data").unwrap();
        let test = tmp.0.join("sedge-test-dc");
        symlink(&prod, &test).unwrap();
        assert!(prepare_for_dc(&test, DcMode::Test).is_err());
        assert!(prepare_for_dc(&prod.join("sedge-test-dc"), DcMode::Test).is_err());
        fs::remove_file(&test).unwrap();
        let alias = tmp.0.join("alias");
        symlink(&prod, &alias).unwrap();
        assert!(prepare_for_dc(&alias.join("sedge-test-dc"), DcMode::Test).is_err());
        private_dir(&test).unwrap();
        fs::write(test.join("unmarked-data"), b"unexpected session fixture").unwrap();
        assert!(inspect_for_dc(&test, DcMode::Test).is_err());
        assert!(prepare_for_dc(&test, DcMode::Test).is_err());
        assert!(!test.join(TEST_MARKER).exists());
        assert!(!test.join(KEY_FILE).exists());
        assert_eq!(
            fs::read(test.join("unmarked-data")).unwrap(),
            b"unexpected session fixture"
        );
        assert_eq!(fs::read(&data).unwrap(), b"fixture production data");
    }
    #[test]
    fn fresh_key_persists_reopens_and_is_unique_with_profile_lock() {
        let t = Tmp::new();
        let p = t.0.join("first");
        assert_eq!(inspect(&p).unwrap(), StorageState::Fresh);
        assert!(!p.exists());
        let first = prepare(&p).unwrap();
        let encoded = first.key.base64();
        let raw = STANDARD.decode(&encoded).unwrap();
        assert_eq!(raw.len(), 32);
        assert_ne!(raw, vec![0u8; 32]);
        assert_eq!(fs::read(p.join(KEY_FILE)).unwrap(), raw);
        let md = fs::symlink_metadata(p.join(KEY_FILE)).unwrap();
        assert_eq!(md.mode() & 0o7777, 0o600);
        assert_eq!(md.nlink(), 1);
        assert_eq!(inspect(&p).unwrap(), StorageState::KeyPresent);
        assert!(prepare(&p).is_err()); // Same profile cannot have a second owner.
        drop(first);
        let reopened = prepare(&p).unwrap();
        assert_eq!(reopened.key.base64(), encoded);
        let independent = prepare(&t.0.join("separate")).unwrap();
        assert_ne!(independent.key.base64(), encoded);
    }
    #[test]
    fn legacy_or_lost_key_profile_stays_byte_for_byte_unchanged() {
        let t = Tmp::new();
        let p = &t.0;
        private_dir(&p.join("database")).unwrap();
        let old = p.join("database").join("db.sqlite");
        fs::write(&old, b"existing profile fixture").unwrap();
        assert_eq!(inspect(p).unwrap(), StorageState::ExistingWithoutKey);
        let reason = prepare(p).err().unwrap();
        assert!(reason.contains("original key") && reason.contains("different"));
        assert_eq!(fs::read(old).unwrap(), b"existing profile fixture");
        assert!(!p.join(KEY_FILE).exists());
        assert!(!p.join(LOCK_FILE).exists());
        assert!(!p.join("files").exists());
    }
    #[test]
    fn malformed_symlink_and_hardlink_keys_are_rejected_without_overwrite() {
        let t = Tmp::new();
        let p = t.0.join("profile");
        let established = prepare(&p).unwrap();
        drop(established);
        let key = p.join(KEY_FILE);
        let golden = fs::read(&key).unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(prepare(&p).is_err());
        assert_eq!(fs::read(&key).unwrap(), golden);
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&key, t.0.join("hardlink")).unwrap();
        assert!(prepare(&p).is_err());
        fs::remove_file(t.0.join("hardlink")).unwrap();
        let original = t.0.join("original");
        fs::rename(&key, &original).unwrap();
        symlink(&original, &key).unwrap();
        assert!(inspect(&p).is_err());
        assert!(prepare(&p).is_err());
        assert_eq!(fs::read(&original).unwrap(), golden);
        fs::remove_file(&key).unwrap();
        fs::rename(&original, &key).unwrap();
        let mut file = OpenOptions::new().write(true).open(&key).unwrap();
        file.set_len(31).unwrap();
        file.flush().unwrap();
        assert!(prepare(&p).is_err());
        assert_eq!(fs::metadata(key).unwrap().len(), 31);
    }
}
