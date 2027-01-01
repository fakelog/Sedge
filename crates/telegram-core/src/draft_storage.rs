//! Private authenticated encryption and atomic persistence; the existing profile
//! lock is held by the TDLib worker throughout. The key lives beside the DB,
//! so this protects stored ciphertext, not against processes with the user's access.
use crate::{
    DcMode, TextKind, TextSpan,
    drafts::{DraftSnapshot, DraftText, valid_key},
    forum::{ConversationKey, ConversationScope},
    storage::{DatabaseKey, DirectoryIdentity},
};
use ring::{aead, hkdf};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

const LIMIT: usize = 2 * 1024 * 1024;
const MAX_DRAFTS: usize = 128;
// Fixed wire order for version 1, not tied to the UI palette order.
const STYLES_V1: [TextKind; 6] = [
    TextKind::Bold,
    TextKind::Italic,
    TextKind::Underline,
    TextKind::Strike,
    TextKind::Code,
    TextKind::Spoiler,
];
const MAGIC: &[u8] = b"SEDGE-DRAFT\x01";
const NAME: &std::ffi::CStr = c"private-drafts-v1";
const PROBLEM: &str =
    "Private draft storage could not be verified. No unverified replacement will be attempted.";
type Values = HashMap<ConversationKey, DraftText>;
type Result<T> = std::result::Result<T, String>;

struct KeyLen;
impl hkdf::KeyType for KeyLen {
    fn len(&self) -> usize {
        32
    }
}
fn cipher(secret: &DatabaseKey, aad: &[u8]) -> Result<aead::LessSafeKey> {
    let derived = hkdf::Salt::new(hkdf::HKDF_SHA256, b"Sedge private draft storage v1")
        .extract(secret.secret());
    let info = [aad];
    let okm = derived.expand(&info, KeyLen).map_err(|_| PROBLEM)?;
    let mut key = Zeroizing::new([0u8; 32]);
    okm.fill(&mut *key).map_err(|_| PROBLEM)?;
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &*key).map_err(|_| PROBLEM)?,
    ))
}
fn encode(values: &Values) -> Result<Zeroizing<Vec<u8>>> {
    if values.len() > MAX_DRAFTS {
        return Err("The device draft limit is 128 conversations.".into());
    }
    let mut entries = Vec::with_capacity(values.len());
    for (key, draft) in values {
        if !draft.valid(*key) {
            return Err(
                "This draft cannot be retained safely with its current text or formatting.".into(),
            );
        }
        let topic = key.topic();
        let spans: Vec<_> = draft
            .spans
            .iter()
            .map(|s| {
                let id = STYLES_V1.iter().position(|k| *k == s.kind).ok_or(PROBLEM)?;
                Ok::<_, String>(json!([s.range.start, s.range.end, id]))
            })
            .collect::<Result<Vec<_>>>()?;
        entries.push(json!([key.chat_id, topic, draft.text, spans]));
    }
    let data = Zeroizing::new(serde_json::to_vec(&entries).map_err(|_| PROBLEM)?);
    if data.len() > LIMIT {
        return Err("The private draft storage limit is 2 MiB.".into());
    }
    Ok(data)
}
fn decode(bytes: &[u8]) -> Result<Values> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| PROBLEM)?;
    let entries = data
        .as_array()
        .filter(|a| a.len() <= MAX_DRAFTS)
        .ok_or(PROBLEM)?;
    let mut values = Values::new();
    for entry in entries {
        let row = entry.as_array().filter(|r| r.len() == 4).ok_or(PROBLEM)?;
        let chat_id = row[0].as_i64().ok_or(PROBLEM)?;
        let scope = if row[1].is_null() {
            ConversationScope::Chat
        } else {
            ConversationScope::Forum(
                i32::try_from(row[1].as_i64().ok_or(PROBLEM)?).map_err(|_| PROBLEM)?,
            )
        };
        let key = ConversationKey { chat_id, scope };
        let mut spans = Vec::new();
        for s in row[3]
            .as_array()
            .filter(|a| a.len() <= 512)
            .ok_or(PROBLEM)?
        {
            let s = s.as_array().filter(|s| s.len() == 3).ok_or(PROBLEM)?;
            let start = usize::try_from(s[0].as_u64().ok_or(PROBLEM)?).map_err(|_| PROBLEM)?;
            let end = usize::try_from(s[1].as_u64().ok_or(PROBLEM)?).map_err(|_| PROBLEM)?;
            let index = usize::try_from(s[2].as_u64().ok_or(PROBLEM)?).map_err(|_| PROBLEM)?;
            spans.push(TextSpan {
                range: start..end,
                kind: *STYLES_V1.get(index).ok_or(PROBLEM)?,
            });
        }
        let draft = DraftText {
            text: row[2].as_str().ok_or(PROBLEM)?.to_owned(),
            spans,
        };
        if !draft.valid(key) || values.insert(key, draft).is_some() {
            return Err(PROBLEM.into());
        }
    }
    Ok(values)
}
fn seal(key: &aead::LessSafeKey, aad: &[u8], values: &Values) -> Result<Vec<u8>> {
    let mut plain = encode(values)?;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| "Cannot obtain secure draft storage randomness.")?;
    // A new 96-bit system-random nonce for each snapshot; ring authenticates the
    // version, profile, DC and account identity supplied as associated data.
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(aad),
        &mut *plain,
    )
    .map_err(|_| PROBLEM)?;
    let mut sealed = MAGIC.to_vec();
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&plain);
    Ok(sealed)
}
fn open(key: &aead::LessSafeKey, aad: &[u8], sealed: &[u8]) -> Result<Values> {
    let data = sealed
        .strip_prefix(MAGIC)
        .filter(|b| b.len() >= 12 + aead::MAX_TAG_LEN && b.len() <= LIMIT + 12 + aead::MAX_TAG_LEN)
        .ok_or(PROBLEM)?;
    let (n, c) = data.split_at(12);
    let nonce = aead::Nonce::try_assume_unique_for_key(n).map_err(|_| PROBLEM)?;
    let mut buf = Zeroizing::new(c.to_vec());
    let plain = key
        .open_in_place(nonce, aead::Aad::from(aad), &mut buf)
        .map_err(|_| PROBLEM)?;
    decode(plain)
}
pub(super) struct Store {
    #[cfg(unix)]
    directory: File,
    #[cfg(unix)]
    path: std::path::PathBuf,
    #[cfg(unix)]
    identity: Option<unix::Identity>,
    cipher: aead::LessSafeKey,
    aad: Vec<u8>,
    enabled: bool,
    values: Values,
}
impl Store {
    #[cfg(all(unix, test))]
    pub(super) fn load(path: &Path, dc: DcMode, account: i64, key: &DatabaseKey) -> Result<Self> {
        let root = unix::directory_identity(&unix::private_directory(path)?)?;
        Self::load_bound(path, dc, account, key, root)
    }
    #[cfg(unix)]
    pub(super) fn load_bound(
        path: &Path,
        dc: DcMode,
        account: i64,
        key: &DatabaseKey,
        root: DirectoryIdentity,
    ) -> Result<Self> {
        use std::os::unix::ffi::OsStrExt;
        if account <= 0 || account >= (1i64 << 53) {
            return Err(PROBLEM.into());
        }
        let directory = unix::private_directory(path)?;
        if unix::directory_identity(&directory)? != root {
            return Err(PROBLEM.into());
        }
        let mut aad = MAGIC.to_vec();
        aad.push(u8::from(dc == DcMode::Test));
        aad.extend_from_slice(&account.to_be_bytes());
        aad.extend_from_slice(path.as_os_str().as_bytes());
        let cipher = cipher(key, &aad)?;
        let (identity, values) = match unix::read(&directory)? {
            Some((identity, encrypted)) => (Some(identity), open(&cipher, &aad, &encrypted)?),
            None => (None, Values::new()),
        };
        Ok(Self {
            directory,
            path: path.to_path_buf(),
            identity,
            cipher,
            aad,
            enabled: identity.is_some(),
            values,
        })
    }
    #[cfg(not(unix))]
    pub(super) fn load_bound(
        _: &Path,
        _: DcMode,
        _: i64,
        _: &DatabaseKey,
        _: DirectoryIdentity,
    ) -> Result<Self> {
        Err("Device draft storage is not available on this platform.".into())
    }
    pub(super) fn snapshot(&self) -> DraftSnapshot {
        DraftSnapshot {
            enabled: self.enabled,
            values: self.values.iter().map(|(k, v)| (*k, v.clone())).collect(),
        }
    }
    #[cfg(unix)]
    fn publish(&mut self, values: Values) -> Result<()> {
        unix::check_directory(&self.path, &self.directory)?;
        let bytes = seal(&self.cipher, &self.aad, &values)?;
        self.identity = Some(unix::publish(&self.directory, self.identity, &bytes)?);
        unix::check_directory(&self.path, &self.directory)?;
        self.values = values;
        self.enabled = true;
        Ok(())
    }
    #[cfg(unix)]
    pub(super) fn configure(&mut self, enabled: bool) -> Result<()> {
        if enabled == self.enabled {
            return Ok(());
        }
        if enabled {
            self.publish(Values::new())
        } else {
            unix::check_directory(&self.path, &self.directory)?;
            unix::remove(&self.directory, self.identity)?;
            unix::check_directory(&self.path, &self.directory)?;
            self.identity = None;
            self.enabled = false;
            self.values.clear();
            Ok(())
        }
    }
    #[cfg(unix)]
    pub(super) fn write(&mut self, key: ConversationKey, draft: Option<DraftText>) -> Result<()> {
        if !self.enabled || !valid_key(key) {
            return Err("Private draft retention is not available for this scope.".into());
        }
        if draft.as_ref().is_some_and(|d| !d.valid(key)) {
            return Err(
                "This draft cannot be retained safely with its current text or formatting.".into(),
            );
        }
        let mut values = self.values.clone();
        if let Some(draft) = draft {
            values.insert(key, draft);
        } else {
            values.remove(&key);
        }
        self.publish(values)
    }
    #[cfg(not(unix))]
    pub(super) fn configure(&mut self, _: bool) -> Result<()> {
        Err(PROBLEM.into())
    }
    #[cfg(not(unix))]
    pub(super) fn write(&mut self, _: ConversationKey, _: Option<DraftText>) -> Result<()> {
        Err(PROBLEM.into())
    }
}
#[cfg(unix)]
mod unix {
    use super::*;
    use std::fs;
    use std::{
        ffi::CString,
        io::ErrorKind,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::MetadataExt,
        },
    };

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) struct Identity {
        dev: u64,
        ino: u64,
        size: u64,
        mtime: i64,
        mtime_ns: i64,
        ctime: i64,
        ctime_ns: i64,
    }
    impl Identity {
        fn from_file(f: &File, max: u64) -> Result<Self> {
            let m = f.metadata().map_err(|_| PROBLEM)?;
            if !m.is_file()
                || m.uid() != unsafe { libc::geteuid() }
                || m.mode() & 0o7777 != 0o600
                || m.nlink() != 1
                || m.len() > max
            {
                return Err(PROBLEM.into());
            }
            Ok(Self {
                dev: m.dev(),
                ino: m.ino(),
                size: m.len(),
                mtime: m.mtime(),
                mtime_ns: m.mtime_nsec(),
                ctime: m.ctime(),
                ctime_ns: m.ctime_nsec(),
            })
        }
    }
    pub(super) fn directory_identity(f: &File) -> Result<DirectoryIdentity> {
        let m = f.metadata().map_err(|_| PROBLEM)?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7777 != 0o700 {
            return Err(PROBLEM.into());
        }
        Ok(DirectoryIdentity(m.dev(), m.ino()))
    }
    pub(super) fn private_directory(p: &Path) -> Result<File> {
        use std::os::unix::ffi::OsStrExt;
        if !p.is_absolute() || fs::canonicalize(p).ok().as_deref() != Some(p) {
            return Err(PROBLEM.into());
        }
        let mut dir = File::open("/").map_err(|_| PROBLEM)?;
        for component in p.components() {
            let name = match component {
                std::path::Component::RootDir => continue,
                std::path::Component::Normal(name) => {
                    CString::new(name.as_bytes()).map_err(|_| PROBLEM)?
                }
                _ => return Err(PROBLEM.into()),
            };
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(PROBLEM.into());
            }
            dir = unsafe { File::from_raw_fd(fd) };
        }
        directory_identity(&dir)?;
        Ok(dir)
    }
    pub(super) fn check_directory(path: &Path, retained: &File) -> Result<()> {
        let current = private_directory(path)?.metadata().map_err(|_| PROBLEM)?;
        let original = retained.metadata().map_err(|_| PROBLEM)?;
        if current.dev() != original.dev() || current.ino() != original.ino() {
            return Err(PROBLEM.into());
        }
        Ok(())
    }
    fn open_file(d: &File, name: &std::ffi::CStr) -> Result<Option<(File, Identity)>> {
        let fd = unsafe {
            libc::openat(
                d.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return if std::io::Error::last_os_error().kind() == ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(PROBLEM.into())
            };
        }
        let f = unsafe { File::from_raw_fd(fd) };
        let i = Identity::from_file(&f, (LIMIT + 64) as u64)?;
        Ok(Some((f, i)))
    }
    pub(super) fn read(d: &File) -> Result<Option<(Identity, Vec<u8>)>> {
        let Some((f, i)) = open_file(d, NAME)? else {
            return Ok(None);
        };
        let mut bytes = Vec::with_capacity(i.size as usize);
        (&f).take((LIMIT + 65) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| PROBLEM)?;
        if bytes.len() as u64 != i.size || Identity::from_file(&f, (LIMIT + 64) as u64)? != i {
            return Err(PROBLEM.into());
        }
        Ok(Some((i, bytes)))
    }
    fn check(d: &File, expected: Option<Identity>) -> Result<()> {
        if open_file(d, NAME)?.map(|(_, i)| i) != expected {
            Err(PROBLEM.into())
        } else {
            Ok(())
        }
    }
    struct Temp<'a> {
        dir: &'a File,
        name: CString,
    }
    impl Drop for Temp<'_> {
        fn drop(&mut self) {
            unsafe {
                libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0);
            }
        }
    }
    pub(super) fn publish(d: &File, expected: Option<Identity>, bytes: &[u8]) -> Result<Identity> {
        check(d, expected)?;
        let mut suffix = [0u8; 16];
        getrandom::fill(&mut suffix).map_err(|_| PROBLEM)?;
        let name = CString::new(format!(
            ".sedge-draft-{}.tmp",
            suffix
                .iter()
                .map(|n| format!("{n:02x}"))
                .collect::<String>()
        ))
        .map_err(|_| PROBLEM)?;
        let fd = unsafe {
            libc::openat(
                d.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(PROBLEM.into());
        }
        let tmp = Temp { dir: d, name };
        let mut f = unsafe { File::from_raw_fd(fd) };
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|_| PROBLEM)?;
        let i = Identity::from_file(&f, (LIMIT + 64) as u64)?;
        check(d, expected)?;
        let result = if expected.is_none() {
            // First opt-in must not clobber any unexpected new entry.
            unsafe {
                libc::linkat(
                    d.as_raw_fd(),
                    tmp.name.as_ptr(),
                    d.as_raw_fd(),
                    NAME.as_ptr(),
                    0,
                )
            }
        } else {
            unsafe {
                libc::renameat(
                    d.as_raw_fd(),
                    tmp.name.as_ptr(),
                    d.as_raw_fd(),
                    NAME.as_ptr(),
                )
            }
        };
        if result != 0 {
            return Err(PROBLEM.into());
        }
        drop(tmp);
        d.sync_all()
            .map_err(|_| "Private draft storage durability could not be confirmed.")?;
        let actual = open_file(d, NAME)?.ok_or(PROBLEM)?.1;
        if actual.dev != i.dev || actual.ino != i.ino || actual.size != i.size {
            return Err(PROBLEM.into());
        }
        Ok(actual)
    }
    pub(super) fn remove(d: &File, expected: Option<Identity>) -> Result<()> {
        check(d, expected)?;
        if expected.is_some() {
            if unsafe { libc::unlinkat(d.as_raw_fd(), NAME.as_ptr(), 0) } != 0 {
                return Err(PROBLEM.into());
            }
            d.sync_all()
                .map_err(|_| "Private draft deletion durability could not be confirmed.")?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
        path::PathBuf,
    };
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let mut id = [0u8; 16];
            getrandom::fill(&mut id).unwrap();
            let dir = std::env::temp_dir().join(format!(
                "sedge-private-draft-test-{}",
                u128::from_be_bytes(id)
            ));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }
        fn location(&self) -> PathBuf {
            self.0.join(NAME.to_str().unwrap())
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn ordinary(chat_id: i64) -> ConversationKey {
        ConversationKey {
            chat_id,
            scope: ConversationScope::Chat,
        }
    }
    fn plain(s: &str) -> DraftText {
        DraftText {
            text: s.into(),
            spans: vec![],
        }
    }
    #[test]
    fn encrypted_roundtrip_scopes_styles_random_nonce_and_explicit_disable() {
        let p = Temp::new();
        let key = DatabaseKey::test_key();
        let mut store = Store::load(&p.0, DcMode::Production, 42, &key).unwrap();
        assert!(!store.snapshot().enabled);
        assert!(!p.location().exists());
        assert!(
            store
                .write(ordinary(7), Some(plain("not opted in")))
                .is_err()
        );
        store.configure(true).unwrap();
        let body = DraftText {
            text: "α🙂 confidential fixture".into(),
            spans: vec![
                TextSpan {
                    range: 0..2,
                    kind: TextKind::Bold,
                },
                TextSpan {
                    range: 2..6,
                    kind: TextKind::Spoiler,
                },
            ],
        };
        store.write(ordinary(-5), Some(body.clone())).unwrap();
        let before = fs::read(p.location()).unwrap();
        assert!(
            !before
                .windows(b"confidential fixture".len())
                .any(|v| v == b"confidential fixture")
        );
        store.write(ordinary(-5), Some(body.clone())).unwrap();
        let after = fs::read(p.location()).unwrap();
        assert_ne!(
            &before[MAGIC.len()..MAGIC.len() + 12],
            &after[MAGIC.len()..MAGIC.len() + 12]
        );
        store
            .write(
                ConversationKey::forum(-5, 1),
                Some(plain("Topic 1 fixture")),
            )
            .unwrap();
        store
            .write(
                ConversationKey::forum(-5, 2),
                Some(plain("Topic 2 fixture")),
            )
            .unwrap();
        store.write(ordinary(88), Some(plain("   "))).unwrap();
        assert_eq!(fs::metadata(p.location()).unwrap().mode() & 0o7777, 0o600);
        assert_eq!(fs::metadata(p.location()).unwrap().nlink(), 1);
        assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
        drop(store);
        let mut reopened = Store::load(&p.0, DcMode::Production, 42, &key).unwrap();
        let data: Values = reopened.snapshot().values.into_iter().collect();
        assert!(data.get(&ordinary(-5)) == Some(&body));
        assert!(data.get(&ConversationKey::forum(-5, 1)) == Some(&plain("Topic 1 fixture")));
        assert!(data.get(&ConversationKey::forum(-5, 2)) == Some(&plain("Topic 2 fixture")));
        assert!(data.get(&ordinary(88)) == Some(&plain("   ")));
        reopened.write(ConversationKey::forum(-5, 1), None).unwrap();
        assert_eq!(reopened.snapshot().values.len(), 3);
        reopened.configure(false).unwrap();
        assert!(!p.location().exists());
        assert!(
            !Store::load(&p.0, DcMode::Production, 42, &key)
                .unwrap()
                .snapshot()
                .enabled
        );
    }
    #[test]
    fn copied_wrong_key_account_dc_or_corrupt_ciphertext_is_never_overwritten() {
        let a = Temp::new();
        let b = Temp::new();
        let key = DatabaseKey::test_key();
        let mut store = Store::load(&a.0, DcMode::Production, 42, &key).unwrap();
        store.configure(true).unwrap();
        store
            .write(ordinary(7), Some(plain("isolated fixture")))
            .unwrap();
        drop(store);
        let content = fs::read(a.location()).unwrap();
        assert!(Store::load(&a.0, DcMode::Production, 43, &key).is_err());
        assert!(Store::load(&a.0, DcMode::Test, 42, &key).is_err());
        assert!(
            Store::load(
                &a.0,
                DcMode::Production,
                42,
                &DatabaseKey::test_key_with(0x42)
            )
            .is_err()
        );
        assert_eq!(fs::read(a.location()).unwrap(), content);
        fs::copy(a.location(), b.location()).unwrap();
        assert!(Store::load(&b.0, DcMode::Production, 42, &key).is_err());
        assert_eq!(fs::read(b.location()).unwrap(), content);
        let mut corrupted = content;
        *corrupted.last_mut().unwrap() ^= 1;
        fs::write(a.location(), &corrupted).unwrap();
        assert!(Store::load(&a.0, DcMode::Production, 42, &key).is_err());
        assert_eq!(fs::read(a.location()).unwrap(), corrupted);
        let test = Temp::new();
        let mut store = Store::load(&test.0, DcMode::Test, 42, &key).unwrap();
        store.configure(true).unwrap();
        assert!(
            Store::load(&test.0, DcMode::Test, 42, &key)
                .unwrap()
                .snapshot()
                .enabled
        );
        assert!(Store::load(&test.0, DcMode::Production, 42, &key).is_err());
    }
    #[test]
    fn unsafe_storage_links_mode_replacement_and_moved_profile_fail_closed() {
        let p = Temp::new();
        let outside = Temp::new();
        let key = DatabaseKey::test_key();
        let sentinel = outside.0.join("sentinel");
        fs::write(&sentinel, b"retain").unwrap();
        symlink(&sentinel, p.location()).unwrap();
        assert!(Store::load(&p.0, DcMode::Production, 42, &key).is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"retain");
        fs::remove_file(p.location()).unwrap();
        let mut store = Store::load(&p.0, DcMode::Production, 42, &key).unwrap();
        store.configure(true).unwrap();
        let bytes = fs::read(p.location()).unwrap();
        let link = outside.0.join("hard-link");
        fs::hard_link(p.location(), &link).unwrap();
        assert!(
            store
                .write(ordinary(1), Some(plain("must not write")))
                .is_err()
        );
        assert_eq!(fs::read(&link).unwrap(), bytes);
        fs::remove_file(&link).unwrap();
        fs::set_permissions(p.location(), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Store::load(&p.0, DcMode::Production, 42, &key).is_err());
        fs::set_permissions(p.location(), fs::Permissions::from_mode(0o600)).unwrap();
        drop(store);
        let mut store = Store::load(&p.0, DcMode::Production, 42, &key).unwrap();
        fs::remove_file(p.location()).unwrap();
        fs::write(p.location(), b"replacement").unwrap();
        fs::set_permissions(p.location(), fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            store
                .write(ordinary(1), Some(plain("no overwrite")))
                .is_err()
        );
        assert!(store.configure(false).is_err());
        assert_eq!(fs::read(p.location()).unwrap(), b"replacement");
        let root = Temp::new();
        let dir = root.0.join("profile");
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let mut store = Store::load(&dir, DcMode::Production, 42, &key).unwrap();
        store.configure(true).unwrap();
        fs::rename(&dir, root.0.join("moved")).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        assert!(store.write(ordinary(1), Some(plain("not moved"))).is_err());
        assert!(!dir.join(NAME.to_str().unwrap()).exists());
        assert!(root.0.join("moved").join(NAME.to_str().unwrap()).exists());
    }
    #[test]
    fn differently_named_or_replaced_locked_profile_is_rejected_before_first_write() {
        let a = Temp::new();
        let b = Temp::new();
        let root = unix::directory_identity(&unix::private_directory(&a.0).unwrap()).unwrap();
        let key = DatabaseKey::test_key();
        assert!(Store::load_bound(&b.0, DcMode::Production, 42, &key, root).is_err());
        assert!(!b.location().exists());
    }
    #[test]
    fn unsupported_entities_topic_style_bad_ranges_duplicates_and_limits_rejected() {
        let p = Temp::new();
        let key = DatabaseKey::test_key();
        let mut store = Store::load(&p.0, DcMode::Production, 42, &key).unwrap();
        store.configure(true).unwrap();
        let before = fs::read(p.location()).unwrap();
        for (scope, span) in [
            (
                ordinary(7),
                TextSpan {
                    range: 0..2,
                    kind: TextKind::Link,
                },
            ),
            (
                ordinary(7),
                TextSpan {
                    range: 1..2,
                    kind: TextKind::Bold,
                },
            ),
            (
                ConversationKey::forum(7, 1),
                TextSpan {
                    range: 0..2,
                    kind: TextKind::Bold,
                },
            ),
        ] {
            assert!(
                store
                    .write(
                        scope,
                        Some(DraftText {
                            text: "αβ".into(),
                            spans: vec![span]
                        })
                    )
                    .is_err()
            )
        }
        assert!(
            store
                .write(
                    ConversationKey {
                        chat_id: 7,
                        scope: ConversationScope::Thread(1)
                    },
                    Some(plain("thread"))
                )
                .is_err()
        );
        assert!(
            store
                .write(ordinary(7), Some(plain(&"x".repeat(4097))))
                .is_err()
        );
        assert!(decode(br#"[[1,null,"A",[]],[1,null,"B",[]]]"#).is_err());
        let too_many: Values = (1..=MAX_DRAFTS as i64 + 1)
            .map(|i| (ordinary(i), plain("fixture")))
            .collect();
        assert!(encode(&too_many).is_err());
        assert_eq!(fs::read(p.location()).unwrap(), before);
    }
}
