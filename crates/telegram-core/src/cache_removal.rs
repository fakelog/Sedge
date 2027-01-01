//! A review concerns just one reusable, already received file in this profile.
//! No native ID, path or message by itself is permission to remove anything.
use super::{FileTransfer, LocalMedia, MediaAttachment, MediaKind};
use crate::Message;
use serde_json::Value;
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

/// Native remote identity is opaque, private and never included in logs/UI.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Remote(String);
impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Remote(verified)")
    }
}
impl Remote {
    pub(crate) fn new(raw: &Value) -> Option<Self> {
        let r = &raw["remote"];
        let id = r["id"].as_str()?;
        let unique = r["unique_id"].as_str()?;
        (r["@type"] == "remoteFile"
            && !id.is_empty()
            && id.len() <= 4096
            && !id.contains(':')
            && !unique.is_empty()
            && unique.len() <= 512
            && unique
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then(|| Self(unique.to_owned()))
    }
}
pub(crate) fn reusable(raw: &Value) -> bool {
    let l = &raw["local"];
    let r = &raw["remote"];
    l["can_be_deleted"] == true
        && l["can_be_downloaded"] == true
        && l["is_downloading_completed"] == true
        && l["is_downloading_active"] == false
        && r["is_uploading_completed"] == true
        && r["is_uploading_active"] == false
        && Remote::new(raw).is_some()
}
pub(crate) fn ordinary(v: &Value) -> bool {
    v["@type"] == "message"
        && v["is_outgoing"] == false
        && v["is_channel_post"] == false
        && v["can_be_saved"] == true
        && v["is_paid_star_suggested_post"] == false
        && v["is_paid_gram_suggested_post"] == false
        && v["paid_message_star_count"].as_i64() == Some(0)
        && (v["media_album_id"].as_str() == Some("0") || v["media_album_id"].as_i64() == Some(0))
        && [
            "sending_state",
            "scheduling_state",
            "topic_id",
            "restriction_info",
            "suggested_post_info",
        ]
        .iter()
        .all(|key| v[key].is_null())
        && super::ordinary_media_lifetime(v)
        && super::unavailable_message_reason(v).is_none()
        && (match v["content"]["@type"].as_str() {
            Some("messagePhoto" | "messageVideo" | "messageAnimation") => {
                v["content"]["has_spoiler"] == false
            }
            _ => v["content"].get("has_spoiler").is_none_or(|s| s == false),
        })
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    chat: i64,
    message: i64,
    file: i32,
    kind: MediaKind,
    size: u64,
    remote: Remote,
    local: LocalMedia,
}
impl Source {
    fn from_row(m: &Message) -> Option<Self> {
        if m.outgoing
            || m.channel_post
            || m.album.is_some()
            || !crate::read_receipts::server_message_id(m.id)
        {
            return None;
        }
        let a = m.media.as_ref()?;
        let f = a.file();
        let local = m.local_media.as_ref()?;
        if !a.cache_ordinary || !a.can_save() || a.spoiler || !f.cache_reusable {
            return None;
        }
        let size = f
            .size
            .filter(|s| *s != 0 && local.export_size(f.id) == Some(*s))?;
        Some(Self {
            chat: m.chat_id,
            message: m.id,
            file: f.id,
            kind: a.kind,
            size,
            remote: f.cache_remote.clone()?,
            local: local.clone(),
        })
    }
}
#[derive(Clone)]
pub struct Review {
    source: Source,
    state: Arc<AtomicU8>,
    created: Instant,
}
impl fmt::Debug for Review {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Review(scoped cache copy)")
    }
}
impl Review {
    pub fn from_message(m: &Message) -> Option<Self> {
        Some(Self {
            source: Source::from_row(m)?,
            state: Arc::new(AtomicU8::new(0)),
            created: Instant::now(),
        })
    }
    pub fn eligible(m: &Message) -> bool {
        Source::from_row(m).is_some()
    }
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
    pub fn matches(&self, m: &Message) -> bool {
        Source::from_row(m).as_ref() == Some(&self.source)
    }
    pub fn cancel(&self) {
        let _ = self
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
    }
    pub(crate) fn live(&self, now: Instant) -> bool {
        self.state.load(Ordering::Acquire) == 0
            && now.saturating_duration_since(self.created) < Duration::from_secs(60)
    }
    pub(crate) fn claim(&self, now: Instant) -> bool {
        self.live(now)
            && self
                .state
                .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        self.file() == other.file()
            || self.source.remote == other.source.remote
            || self.source.local.path == other.source.local.path
    }
    pub(crate) fn aliases(&self, row: &Message) -> bool {
        row.media.as_ref().is_some_and(|a| {
            a.file().id == self.file()
                || a.file().cache_remote.as_ref() == Some(&self.source.remote)
        }) || row
            .local_media
            .as_ref()
            .is_some_and(|l| l.path == self.source.local.path)
    }
    pub fn chat(&self) -> i64 {
        self.source.chat
    }
    pub fn message(&self) -> i64 {
        self.source.message
    }
    pub fn file(&self) -> i32 {
        self.source.file
    }
    pub fn bytes(&self) -> u64 {
        self.source.size
    }
    pub(crate) fn pin(&self) -> Option<Pinned> {
        Pinned::new(&self.source.local)
    }
    pub(crate) fn agrees_file(&self, raw: &Value) -> bool {
        let Some(f) = FileTransfer::from_file(raw) else {
            return false;
        };
        f.id == self.file()
            && f.size == Some(self.bytes())
            && f.cache_reusable
            && f.cache_remote.as_ref() == Some(&self.source.remote)
            && raw["local"]["path"]
                .as_str()
                .is_some_and(|p| self.source.local.path.as_os_str() == std::ffi::OsStr::new(p))
            && LocalMedia::verify(&self.source.local.root, raw, &f).as_ref()
                == Some(&self.source.local)
    }
    pub(crate) fn agrees_message(&self, m: &Value) -> bool {
        ordinary(m)
            && m["id"].as_i64() == Some(self.message())
            && m["chat_id"].as_i64() == Some(self.chat())
            && MediaAttachment::from_message(m).is_some_and(|a| {
                a.kind == self.source.kind
                    && a.can_save()
                    && !a.spoiler
                    && a.file_value(&m["content"])
                        .is_some_and(|f| self.agrees_file(f))
            })
    }
    pub(crate) fn native_absent(&self, raw: &Value) -> bool {
        let l = &raw["local"];
        let r = &raw["remote"];
        FileTransfer::from_file(raw).is_some_and(|f| {
            f.id == self.file()
                && f.size == Some(self.bytes())
                && f.cache_remote.as_ref() == Some(&self.source.remote)
        }) && l["path"] == ""
            && l["can_be_deleted"] == false
            && l["is_downloading_active"] == false
            && l["is_downloading_completed"] == false
            && l["downloaded_prefix_size"].as_u64() == Some(0)
            && l["downloaded_size"].as_u64() == Some(0)
            && l["can_be_downloaded"] == true
            && r["is_uploading_active"] == false
            && r["is_uploading_completed"] == true
    }
}
pub enum Command {
    Review(Review),
    Confirm(Review),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Unavailable,
    Removed,
    Unknown,
}
#[derive(Clone)]
pub struct Event {
    pub review: Review,
    pub status: Status,
}

/// Pin the verified directory and original inode across the native call. Only
/// ENOENT at that exact directory entry proves absence, never EACCES or a
/// replaced parent. No filesystem mutation is implemented here.
pub(crate) struct Pinned {
    #[cfg(unix)]
    parent: std::fs::File,
    #[cfg(unix)]
    original: std::fs::File,
}
impl Pinned {
    #[cfg(unix)]
    fn new(local: &LocalMedia) -> Option<Self> {
        let (parent, name) = local.verified_parent().ok()?;
        let original = super::open_media_at(&parent, name, false).ok()?;
        local.check_verified_file(&original).ok()?;
        Some(Self { parent, original })
    }
    #[cfg(not(unix))]
    fn new(_: &LocalMedia) -> Option<Self> {
        None
    }
    #[cfg(unix)]
    pub(crate) fn check(&self, review: &Review, absent: bool) -> bool {
        use std::os::{
            fd::AsRawFd,
            unix::{ffi::OsStrExt, fs::MetadataExt},
        };
        let local = &review.source.local;
        let Ok((dir, name)) = local.verified_parent() else {
            return false;
        };
        let (Ok(a), Ok(b)) = (self.parent.metadata(), dir.metadata()) else {
            return false;
        };
        if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
            return false;
        }
        if !absent {
            return local.check_verified_file(&self.original).is_ok()
                && super::open_media_at(&dir, name, false)
                    .is_ok_and(|f| local.check_verified_file(&f).is_ok());
        }
        let Ok(name) = std::ffi::CString::new(name.as_bytes()) else {
            return false;
        };
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: the pinned directory and NUL-terminated name are valid; the
        // output stat is never read. A dangling symlink is present, not absent.
        let result = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        result < 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT)
            && self.original.metadata().is_ok_and(|m| m.nlink() == 0)
    }
    #[cfg(not(unix))]
    pub(crate) fn check(&self, _: &Review, _: bool) -> bool {
        false
    }
}
