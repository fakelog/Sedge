//! Media projections and explicit-action TDLib requests (schema 1.8.66, a9966eb).
//! The actor must validate authorization, the current message/chat, media-specific
//! permissions and user intent. No local or remote paths from TDLib are exposed.
#[path = "cache_removal.rs"]
pub mod cache_removal;
#[path = "media_export.rs"]
pub mod export;
use serde_json::{Value, json};
use std::{
    fs::{self, Metadata},
    path::{Component, Path, PathBuf},
};

const MAX_INT53: u64 = (1 << 53) - 1;
pub const MAX_DOCUMENT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_PHOTO_BYTES: u64 = 10_000_000;
const MAX_PHOTO_SIZES: usize = 32;
/// A deliberately bounded local-viewer subset, not a generic sticker format guarantee.
pub const MAX_STATIC_STICKER_BYTES: u64 = 512 * 1024;
pub const MAX_STATIC_STICKER_DIMENSION: u32 = 512;
const MAX_CAPTION_CHARS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    Document,
    Audio,
    VoiceNote,
    VideoNote,
    Sticker,
    Animation,
}

impl MediaKind {
    /// Corresponding chatPermissions field. This is only one component of
    /// the actor's complete role, chat and server permission checks.
    pub fn permission_field(self) -> &'static str {
        match self {
            Self::Photo => "can_send_photos",
            Self::Video => "can_send_videos",
            Self::Document => "can_send_documents",
            Self::Audio => "can_send_audios",
            Self::VoiceNote => "can_send_voice_notes",
            Self::VideoNote => "can_send_video_notes",
            Self::Sticker | Self::Animation => "can_send_other_messages",
        }
    }
}

fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or_default()
}
fn nonnegative(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n <= MAX_INT53)
}
fn positive_dimension(v: &Value) -> Option<u32> {
    v.as_u64()
        .filter(|n| (1..=i32::MAX as u64).contains(n))
        .map(|n| n as u32)
}
fn bounded(v: &Value, max_chars: usize) -> String {
    v.as_str()
        .unwrap_or_default()
        .chars()
        .take(max_chars)
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// Transfer state only: neither paths, URLs, remote IDs, raw media nor inline
/// thumbnails are exposed. Progress counters alone never prove completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTransfer {
    cache_reusable: bool,
    cache_remote: Option<cache_removal::Remote>,
    pub id: i32,
    pub size: Option<u64>,
    pub expected_size: Option<u64>,
    pub can_be_downloaded: bool,
    pub download_active: bool,
    pub download_completed: bool,
    pub download_offset: Option<u64>,
    pub downloaded_prefix_size: Option<u64>,
    pub downloaded_size: Option<u64>,
    pub upload_active: bool,
    pub upload_completed: bool,
    pub uploaded_size: Option<u64>,
}
impl FileTransfer {
    pub fn from_file(v: &Value) -> Option<Self> {
        if kind(v) != "file"
            || kind(&v["local"]) != "localFile"
            || kind(&v["remote"]) != "remoteFile"
        {
            return None;
        }
        let id = i32::try_from(v["id"].as_i64()?).ok().filter(|i| *i > 0)?;
        let local = &v["local"];
        let remote = &v["remote"];
        // URL-only sources need application-side file generation. This client
        // does not implement or approve application-side URL fetching.
        let remote_url = remote["id"]
            .as_str()
            .is_some_and(|s| s.starts_with("http://") || s.starts_with("https://"));
        Some(Self {
            cache_reusable: cache_removal::reusable(v),
            cache_remote: cache_removal::Remote::new(v),
            id,
            size: nonnegative(&v["size"]).filter(|n| *n != 0),
            expected_size: nonnegative(&v["expected_size"]).filter(|n| *n != 0),
            can_be_downloaded: local["can_be_downloaded"] == true && !remote_url,
            download_active: local["is_downloading_active"] == true,
            download_completed: local["is_downloading_completed"] == true,
            download_offset: nonnegative(&local["download_offset"]),
            downloaded_prefix_size: nonnegative(&local["downloaded_prefix_size"]),
            downloaded_size: nonnegative(&local["downloaded_size"]),
            upload_active: remote["is_uploading_active"] == true,
            upload_completed: remote["is_uploading_completed"] == true,
            uploaded_size: nonnegative(&remote["uploaded_size"]),
        })
    }
    pub fn from_update(update: &Value) -> Option<Self> {
        if kind(update) != "updateFile" {
            return None;
        }
        Self::from_file(&update["file"])
    }
}

/// Native metadata for the supported static, ordinary regular sticker subset.
/// This describes the wire projection only; the viewer independently verifies
/// the cached bytes, actual codec, dimensions and absence of animation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticSticker {
    pub width: u32,
    pub height: u32,
    pub emoji: String,
}
fn static_sticker(content: &Value, object: &Value) -> Option<StaticSticker> {
    if kind(content) != "messageSticker"
        || content["is_premium"] != false
        || kind(&object["format"]) != "stickerFormatWebp"
        || kind(&object["full_type"]) != "stickerFullTypeRegular"
        || !object["full_type"]["premium_animation"].is_null()
        || content["has_spoiler"] == true
    {
        return None;
    }
    let width = positive_dimension(&object["width"])?;
    let height = positive_dimension(&object["height"])?;
    if width > MAX_STATIC_STICKER_DIMENSION || height > MAX_STATIC_STICKER_DIMENSION {
        return None;
    }
    // Preserve emoji sequences (variation selectors and ZWJ), but never allow
    // a display-only native label to carry control/bidi overrides or grow unbounded.
    let emoji = object["emoji"].as_str().unwrap_or_default().chars()
        .filter(|c| !c.is_control() && !c.is_whitespace()
            && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(24).collect();
    Some(StaticSticker {
        width,
        height,
        emoji,
    })
}

/// Native metadata for the narrow received, ordinary silent-MP4 animation
/// playback subset. This is not a codec guarantee: only the actual bounded
/// decoder may accept bytes, and it must reject every audio track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationPreview {
    chat_id: i64,
    message_id: i64,
    file_id: i32,
    width: u32,
    height: u32,
    duration: u32,
}
impl AnimationPreview {
    pub fn matches_message(self, chat_id: i64, message_id: i64, file_id: i32) -> bool {
        self.chat_id == chat_id && self.message_id == message_id && self.file_id == file_id
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    pub(crate) fn file_id(self) -> i32 {
        self.file_id
    }
    pub fn accepts_decoded(self, metadata: crate::video::Metadata) -> bool {
        metadata.audio_frames.is_none()
            && metadata.frame_bytes().is_some()
            && (metadata.width, metadata.height) == (self.width, self.height)
            // TDLib's duration is sender-defined whole seconds; the actual
            // decoder owns timing, allowing only an ordinary rounding difference.
            && metadata.duration_us.abs_diff(u64::from(self.duration) * 1_000_000) < 1_000_000
    }
}
fn animation_preview(
    message: &Value,
    content: &Value,
    object: &Value,
    file: &FileTransfer,
) -> Option<AnimationPreview> {
    if kind(content) != "messageAnimation" || kind(object) != "animation" {
        return None;
    }
    let chat_id = message["chat_id"]
        .as_i64()
        .filter(|id| *id != 0 && id.unsigned_abs() <= MAX_INT53)?;
    let message_id = message["id"]
        .as_i64()
        .filter(|id| crate::read_receipts::server_message_id(*id))?;
    let album_id = message["media_album_id"]
        .as_i64()
        .or_else(|| message["media_album_id"].as_str()?.parse().ok())?;
    if message["is_outgoing"] != false
        || message["is_channel_post"] != false
        || !message["sending_state"].is_null()
        || !message["scheduling_state"].is_null()
        || !message["topic_id"].is_null()
        || !message["restriction_info"].is_null()
        || !message["suggested_post_info"].is_null()
        || message["is_paid_star_suggested_post"] != false
        || message["is_paid_gram_suggested_post"] != false
        || message["paid_message_star_count"].as_i64() != Some(0)
        || album_id != 0 // Animations are not supported native album items.
        || message["can_be_saved"] != true
        || !ordinary_media_lifetime(message)
        || content["is_secret"] != false
        || content["has_spoiler"] != false
        || object["mime_type"].as_str() != Some("video/mp4")
    {
        return None;
    }
    let width = positive_dimension(&object["width"]).filter(|width| *width <= 1280)?;
    let height = positive_dimension(&object["height"]).filter(|height| *height <= 720)?;
    let duration = positive_dimension(&object["duration"]).filter(|duration| *duration <= 600)?;
    Some(AnimationPreview {
        chat_id,
        message_id,
        file_id: file.id,
        width,
        height,
        duration,
    })
}

// TDLib 1.8.66 Message distinguishes nullable self_destruct_type from
// required self_destruct_in and ephemeral_message_id primitives. Only these
// exact ordinary values can authorize generic media. auto_delete_in is a
// separate chat retention timer, not an open-once content lifecycle.
pub(crate) fn ordinary_media_lifetime(message: &Value) -> bool {
    message["self_destruct_type"].is_null()
        && message["ephemeral_content"].is_null()
        && message["self_destruct_in"].as_f64() == Some(0.0)
        && message["ephemeral_message_id"].as_i64() == Some(0)
}
pub(crate) fn generic_media_content(content: &Value) -> bool {
    matches!(
        kind(content),
        "messagePhoto"
            | "messageVideo"
            | "messageDocument"
            | "messageAudio"
            | "messageVoiceNote"
            | "messageVideoNote"
            | "messageSticker"
            | "messageAnimation"
    )
}
pub(crate) fn unavailable_content_reason(content: &Value) -> Option<&'static str> {
    if matches!(
        kind(content),
        "messageExpiredPhoto"
            | "messageExpiredVideo"
            | "messageExpiredVideoNote"
            | "messageExpiredVoiceNote"
    ) {
        Some("Expired media unavailable")
    } else if content["is_secret"] == true {
        Some("Secret media unavailable")
    } else if (matches!(
        kind(content),
        "messageAnimation" | "messagePhoto" | "messageVideo" | "messageVideoNote"
    ) || content.get("is_secret").is_some())
        && content["is_secret"].as_bool() != Some(false)
    {
        Some("Media confidentiality unverified; preview unavailable")
    } else {
        None
    }
}
pub(crate) fn unavailable_message_reason(message: &Value) -> Option<&'static str> {
    if let Some(reason) = unavailable_content_reason(&message["content"]) {
        return Some(reason);
    }
    if !message["self_destruct_type"].is_null() {
        return Some(match kind(&message["self_destruct_type"]) {
            "messageSelfDestructTypeImmediately" => "View-once media unavailable",
            "messageSelfDestructTypeTimer" => "Self-destructing media unavailable",
            _ => "Unsupported self-destructing media",
        });
    }
    if !message["ephemeral_content"].is_null()
        || message["ephemeral_message_id"]
            .as_i64()
            .is_some_and(|id| id != 0)
    {
        return Some("Ephemeral media unavailable");
    }
    if message["self_destruct_in"]
        .as_f64()
        .is_some_and(|n| n > 0.0)
    {
        return Some("Self-destructing media unavailable");
    }
    if message
        .get("self_destruct_in")
        .is_some_and(|v| v.as_f64() != Some(0.0))
        || message
            .get("ephemeral_message_id")
            .is_some_and(|v| v.as_i64() != Some(0))
        || generic_media_content(&message["content"]) && !ordinary_media_lifetime(message)
    {
        return Some("Media lifetime unverified; preview unavailable");
    }
    None
}

/// TDLib's sender-defined dimensions/duration and factual viewed state for
/// the supported received ordinary video-note subset. This is not decoder
/// metadata, playback proof or permission to mark content opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoNote {
    chat_id: i64,
    message_id: i64,
    file_id: i32,
    length: u32,
    duration: u32,
    viewed: bool,
    playback_allowed: bool,
}
impl VideoNote {
    pub fn matches_message(self, chat_id: i64, message_id: i64, file_id: i32) -> bool {
        self.chat_id == chat_id && self.message_id == message_id && self.file_id == file_id
    }
    /// Native viewed-only updates do not replace the actual local source.
    pub fn same_source(self, other: Self) -> bool {
        self.matches_message(other.chat_id, other.message_id, other.file_id)
            && self.length == other.length
            && self.duration == other.duration
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    pub(crate) fn file_id(self) -> i32 {
        self.file_id
    }
    pub(crate) fn playback_allowed(self) -> bool {
        self.playback_allowed
    }
    pub fn length(self) -> u32 {
        self.length
    }
    pub fn duration(self) -> u32 {
        self.duration
    }
    pub fn viewed(self) -> bool {
        self.viewed
    }
    /// The bounded native decoder must independently establish a square
    /// H.264 MP4 matching the advertised side and whole-second duration.
    pub fn matches_metadata(self, decoded: crate::video::Metadata) -> bool {
        decoded.frame_bytes().is_some()
            && decoded.width == self.length
            && decoded.height == self.length
            && decoded
                .duration_us
                .abs_diff(u64::from(self.duration) * 1_000_000)
                <= 1_000_000
    }
}
fn ordinary_video_note(message: &Value, object: &Value, file: &FileTransfer) -> Option<VideoNote> {
    let m = message;
    let c = &m["content"];
    if kind(c) != "messageVideoNote"
        || kind(object) != "videoNote"
        || !crate::read_receipts::server_message_id(m["id"].as_i64()?)
        || !m["chat_id"]
            .as_i64()
            .is_some_and(|i| i != 0 && i.unsigned_abs() <= MAX_INT53)
        || m["is_outgoing"] != false
        || m["is_channel_post"] != false
        || !m["topic_id"].is_null()
        || !m["sending_state"].is_null()
        || !m["scheduling_state"].is_null()
        || !m["restriction_info"].is_null()
        || !m["suggested_post_info"].is_null()
        || m["paid_message_star_count"].as_i64() != Some(0)
        || m["is_paid_star_suggested_post"] != false
        || m["is_paid_gram_suggested_post"] != false
        || m["media_album_id"]
            .as_i64()
            .or_else(|| m["media_album_id"].as_str()?.parse().ok())
            != Some(0)
        || !ordinary_media_lifetime(m)
        || c["is_secret"] != false
        || !(c["has_spoiler"].is_null() || c["has_spoiler"] == false)
    {
        return None;
    }
    Some(VideoNote {
        chat_id: m["chat_id"].as_i64()?,
        message_id: m["id"].as_i64()?,
        file_id: file.id,
        length: positive_dimension(&object["length"]).filter(|n| *n <= 720)?,
        duration: positive_dimension(&object["duration"]).filter(|n| *n <= 600)?,
        viewed: c["is_viewed"].as_bool()?,
        playback_allowed: m["can_be_saved"] == true && bounded_video_note_file(file),
    })
}
fn bounded_video_note_file(file: &FileTransfer) -> bool {
    // Unknown native size cannot establish the bounded downloaded-note
    // subset. The explicit worker rechecks the actual local file and cap.
    file.size
        .is_some_and(|n| n <= crate::video::MAX_VIDEO_UPLOAD_BYTES)
        && file
            .expected_size
            .is_none_or(|n| n <= crate::video::MAX_VIDEO_UPLOAD_BYTES)
}

/// Exact ordinary received AAC/M4A metadata. This is a local-source binding,
/// not a decoder result or permission to expose another cached file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct M4aMetadata {
    chat_id: i64,
    message_id: i64,
    file_id: i32,
    duration: u32,
    advertised_size: Option<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct M4aPreview {
    chat_id: i64,
    message_id: i64,
    file_id: i32,
    duration: u32,
    size: u64,
}
impl M4aPreview {
    pub fn matches_message(self, chat_id: i64, message_id: i64, file_id: i32) -> bool {
        (self.chat_id, self.message_id, self.file_id) == (chat_id, message_id, file_id)
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    pub(crate) fn file_id(self) -> i32 {
        self.file_id
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    pub(crate) fn size(self) -> u64 {
        self.size
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    pub(crate) fn accepts_duration(self, frames: u64) -> bool {
        (1..=crate::audio::M4A_MAX_SECONDS * crate::audio::SAMPLE_RATE).contains(&frames)
            && frames.abs_diff(u64::from(self.duration) * crate::audio::SAMPLE_RATE)
                < crate::audio::SAMPLE_RATE
    }
}
fn m4a_preview(message: &Value, audio: &Value, file: &FileTransfer) -> Option<M4aMetadata> {
    let content = &message["content"];
    let chat_id = message["chat_id"]
        .as_i64()
        .filter(|i| *i != 0 && i.unsigned_abs() <= MAX_INT53)?;
    let message_id = message["id"]
        .as_i64()
        .filter(|i| crate::read_receipts::server_message_id(*i))?;
    if kind(content) != "messageAudio"
        || kind(audio) != "audio"
        || !matches!(
            audio["mime_type"].as_str(),
            Some("audio/mp4" | "audio/x-m4a")
        )
        || message["is_outgoing"] != false
        || message["is_channel_post"] != false
        || message["can_be_saved"] != true
        || !ordinary_media_lifetime(message)
        || message["auto_delete_in"].as_f64() != Some(0.0)
        || !message["topic_id"].is_null()
        || !message["scheduling_state"].is_null()
        || !message["sending_state"].is_null()
        || !message["restriction_info"].is_null()
        || !message["suggested_post_info"].is_null()
        || message["paid_message_star_count"].as_i64() != Some(0)
        || message["is_paid_star_suggested_post"] != false
        || message["is_paid_gram_suggested_post"] != false
        || message["media_album_id"]
            .as_i64()
            .or_else(|| message["media_album_id"].as_str()?.parse().ok())
            != Some(0)
        || content.get("is_secret").is_some()
        || content.get("has_spoiler").is_some()
    {
        return None;
    }
    Some(M4aMetadata {
        chat_id,
        message_id,
        file_id: file.id,
        duration: positive_dimension(&audio["duration"])
            .filter(|n| u64::from(*n) <= crate::audio::M4A_MAX_SECONDS)?,
        advertised_size: file.size,
    })
}
/// Ordinary media only. Secret/self-destructing media need a distinct
/// lifecycle; protected media may have metadata but no download action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaAttachment {
    cache_ordinary: bool,
    pub kind: MediaKind,
    pub caption: String,
    /// Untrusted display-only label, not a path or suggested save destination.
    pub name: String,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration: Option<u32>,
    pub spoiler: bool,
    file: FileTransfer,
    can_save: bool,
    static_sticker: Option<StaticSticker>,
    animation_preview: Option<AnimationPreview>,
    m4a_preview: Option<M4aMetadata>,
    voice_listened: Option<bool>,
    video_note: Option<VideoNote>,
}
impl MediaAttachment {
    pub fn from_message(message: &Value) -> Option<Self> {
        if kind(message) != "message"
            || message["id"]
                .as_i64()
                .is_some_and(crate::sponsored::is_sponsored_id)
            || unavailable_message_reason(message).is_some()
        {
            return None;
        }
        let content = &message["content"];
        let (media_kind, object, file, dimensions) = match kind(content) {
            "messagePhoto" => {
                let photo = &content["photo"];
                if kind(photo) != "photo" {
                    return None;
                }
                let (file, w, h) = photo["sizes"]
                    .as_array()?
                    .iter()
                    .take(MAX_PHOTO_SIZES)
                    .filter_map(|s| {
                        if kind(s) != "photoSize" {
                            return None;
                        }
                        Some((
                            FileTransfer::from_file(&s["photo"])?,
                            positive_dimension(&s["width"])?,
                            positive_dimension(&s["height"])?,
                        ))
                    })
                    .max_by_key(|(_, w, h)| u64::from(*w) * u64::from(*h))?;
                (MediaKind::Photo, photo, file, (Some(w), Some(h)))
            }
            typ => {
                let (media_kind, key, file_key) = match typ {
                    "messageVideo" => (MediaKind::Video, "video", "video"),
                    "messageDocument" => (MediaKind::Document, "document", "document"),
                    "messageAudio" => (MediaKind::Audio, "audio", "audio"),
                    "messageVoiceNote" => (MediaKind::VoiceNote, "voice_note", "voice"),
                    "messageVideoNote" => (MediaKind::VideoNote, "video_note", "video"),
                    "messageSticker" => (MediaKind::Sticker, "sticker", "sticker"),
                    "messageAnimation" => (MediaKind::Animation, "animation", "animation"),
                    _ => return None,
                };
                let obj = &content[key];
                let expected_type = match media_kind {
                    MediaKind::VoiceNote => "voiceNote",
                    MediaKind::VideoNote => "videoNote",
                    _ => key,
                };
                if kind(obj) != expected_type {
                    return None;
                }
                let dimensions = match media_kind {
                    MediaKind::VideoNote => {
                        let length = positive_dimension(&obj["length"]);
                        (length, length)
                    }
                    MediaKind::Video | MediaKind::Animation | MediaKind::Sticker => (
                        positive_dimension(&obj["width"]),
                        positive_dimension(&obj["height"]),
                    ),
                    _ => (None, None),
                };
                (
                    media_kind,
                    obj,
                    FileTransfer::from_file(&obj[file_key])?,
                    dimensions,
                )
            }
        };
        let animation_preview = animation_preview(message, content, object, &file);
        let video_note = ordinary_video_note(message, object, &file);
        let m4a_preview = m4a_preview(message, object, &file);
        Some(Self {
            kind: media_kind,
            cache_ordinary: cache_removal::ordinary(message),
            caption: crate::formatting::preview_value(&content["caption"])
                .chars()
                .take(4096)
                .collect(),
            name: bounded(&object["file_name"], 256).replace(['/', '\\', '\n', '\t'], "_"),
            mime_type: bounded(&object["mime_type"], 128),
            width: dimensions.0,
            height: dimensions.1,
            duration: object["duration"]
                .as_u64()
                .filter(|n| *n <= i32::MAX as u64)
                .map(|n| n as u32),
            spoiler: content["has_spoiler"] == true,
            file,
            // Unknown permissions fail closed.
            can_save: message["can_be_saved"] == true,
            static_sticker: static_sticker(content, object),
            animation_preview,
            m4a_preview,
            voice_listened: (media_kind == MediaKind::VoiceNote)
                .then(|| content["is_listened"].as_bool())
                .flatten(),
            video_note,
        })
    }
    pub fn static_sticker(&self) -> Option<&StaticSticker> {
        self.static_sticker.as_ref().filter(|_| {
            self.kind == MediaKind::Sticker
                && self
                    .file
                    .size
                    .or(self.file.expected_size)
                    .is_none_or(|size| size <= MAX_STATIC_STICKER_BYTES)
        })
    }
    pub fn animation_preview(&self) -> Option<AnimationPreview> {
        self.animation_preview.filter(|preview| {
            self.kind == MediaKind::Animation
                && self.can_save
                && !self.spoiler
                && self.mime_type == "video/mp4"
                && self.file.id == preview.file_id
                && self.width == Some(preview.width)
                && self.height == Some(preview.height)
                && self.duration == Some(preview.duration)
                && self
                    .file
                    .size
                    .or(self.file.expected_size)
                    .is_some_and(|size| (1..=crate::video::MAX_VIDEO_UPLOAD_BYTES).contains(&size))
        })
    }
    pub fn m4a_preview(&self) -> Option<M4aPreview> {
        let metadata = self.m4a_preview?;
        let size = self
            .file
            .size
            .filter(|n| (1..=crate::audio::M4A_MAX_BYTES).contains(n))?;
        (self.kind == MediaKind::Audio
            && self.can_save
            && !self.spoiler
            && matches!(self.mime_type.as_str(), "audio/mp4" | "audio/x-m4a")
            && self.file.id == metadata.file_id
            && self.duration == Some(metadata.duration)
            && metadata.advertised_size.is_none_or(|n| n == size)
            && self.file.expected_size.is_none_or(|n| n == size)
            && self.file.download_completed
            && !self.file.download_active)
            .then_some(M4aPreview {
                chat_id: metadata.chat_id,
                message_id: metadata.message_id,
                file_id: metadata.file_id,
                duration: metadata.duration,
                size,
            })
    }
    /// TDLib authority, not a local playback position.
    pub fn voice_listened(&self) -> Option<bool> {
        self.voice_listened
    }
    /// Only an actual native updateMessageContentOpened changes this state.
    pub fn video_note(&self) -> Option<VideoNote> {
        let mut note = self.video_note.filter(|note| {
            self.kind == MediaKind::VideoNote
                && !self.spoiler
                && self.file.id == note.file_id
                && self.width == Some(note.length)
                && self.height == Some(note.length)
                && self.duration == Some(note.duration)
        })?;
        // Current access and transfer projection decide playback, not an old
        // saved metadata witness. Status itself remains native metadata only.
        note.playback_allowed = self.can_save && bounded_video_note_file(&self.file);
        Some(note)
    }
    pub(crate) fn mark_content_opened(&mut self) {
        if self.kind == MediaKind::VoiceNote {
            self.voice_listened = Some(true);
        }
        if let Some(note) = &mut self.video_note {
            note.viewed = true;
        }
    }
    pub fn can_save(&self) -> bool {
        self.can_save
            && (self.kind != MediaKind::VideoNote
                || self.video_note().is_some_and(VideoNote::playback_allowed))
    }
    pub(crate) fn restrict_saving(&mut self) {
        self.can_save = false;
    }
    pub(crate) fn file_value<'a>(&self, content: &'a Value) -> Option<&'a Value> {
        let candidate = match self.kind {
            MediaKind::Photo => content["photo"]["sizes"]
                .as_array()?
                .iter()
                .take(MAX_PHOTO_SIZES)
                .map(|s| &s["photo"])
                .find(|v| v["id"].as_i64() == Some(i64::from(self.file.id)))?,
            MediaKind::Video => &content["video"]["video"],
            MediaKind::Document => &content["document"]["document"],
            MediaKind::Audio => &content["audio"]["audio"],
            MediaKind::VoiceNote => &content["voice_note"]["voice"],
            MediaKind::VideoNote => &content["video_note"]["video"],
            MediaKind::Sticker => &content["sticker"]["sticker"],
            MediaKind::Animation => &content["animation"]["animation"],
        };
        (candidate["id"].as_i64() == Some(i64::from(self.file.id))).then_some(candidate)
    }
    pub fn file(&self) -> &FileTransfer {
        &self.file
    }
    /// Worker must also demultiplex events to its own TDLib client.
    pub fn apply_transfer(&mut self, transfer: &FileTransfer) -> bool {
        if self.file.id != transfer.id {
            return false;
        }
        self.file = transfer.clone();
        true
    }
    /// Native async download following an explicit click, not a preview.
    pub fn download_request(&self) -> Result<Value, &'static str> {
        if !self.can_save() || !self.file.can_be_downloaded {
            return Err("Downloading this attachment is unavailable.");
        }
        if self.file.download_completed || self.file.download_active {
            return Err("This attachment is already available or downloading.");
        }
        Ok(
            json!({"@type":"downloadFile","file_id":self.file.id,"priority":16,
                  "offset":0,"limit":0,"synchronous":false}),
        )
    }
    /// The actor must own the matching pending/active request, not cancel
    /// another transfer just because this message references the same file ID.
    pub fn cancel_download_request(&self) -> Result<Value, &'static str> {
        if !self.can_save || self.file.download_completed {
            return Err("No cancellable download for this attachment.");
        }
        Ok(json!({"@type":"cancelDownloadFile","file_id":self.file.id,"only_if_pending":false}))
    }
}

/// Verified complete TDLib-owned cached file. No path from a message or a
/// viewer is ever opened directly: the proof includes the profile root and the
/// file identity seen at download completion.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalMedia {
    root: PathBuf,
    path: PathBuf,
    file_id: i32,
    #[cfg(unix)]
    root_identity: (u64, u64),
    #[cfg(unix)]
    identity: LocalIdentity,
}
#[cfg(unix)]
#[derive(Clone, PartialEq, Eq)]
struct LocalIdentity {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
#[cfg(unix)]
impl LocalIdentity {
    fn of(m: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_ns: m.ctime_nsec(),
        }
    }
}
impl std::fmt::Debug for LocalMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalMedia(verified)")
    }
}
impl LocalMedia {
    pub fn as_path(&self) -> &Path {
        &self.path
    }
    #[cfg(unix)]
    pub(crate) fn verify(root: &Path, raw: &Value, transfer: &FileTransfer) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        if !transfer.download_completed || FileTransfer::from_file(raw).as_ref() != Some(transfer) {
            return None;
        }
        let path = Path::new(raw["local"]["path"].as_str()?);
        if !root.is_absolute()
            || !path.is_absolute()
            || !path.starts_with(root)
            || path == root
            || path.components().any(|c| matches!(c, Component::ParentDir))
            || root.components().any(|c| matches!(c, Component::ParentDir))
            || !path
                .ancestors()
                .skip(1)
                .all(|a| fs::symlink_metadata(a).is_ok_and(|m| m.is_dir()))
        {
            return None;
        }
        let root_md = fs::symlink_metadata(root).ok()?;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if !root_md.is_dir() || root_md.uid() != uid || root_md.mode() & 0o077 != 0 {
            return None;
        }
        let md = fs::symlink_metadata(path).ok()?;
        if !md.is_file() || md.uid() != uid || transfer.size.is_some_and(|size| size != md.len()) {
            return None;
        }
        if md.nlink() != 1 {
            return None;
        }
        Some(Self {
            root: root.to_owned(),
            path: path.to_owned(),
            file_id: transfer.id,
            root_identity: (root_md.dev(), root_md.ino()),
            identity: LocalIdentity::of(&md),
        })
    }
    #[cfg(not(unix))]
    pub(crate) fn verify(_: &Path, _: &Value, _: &FileTransfer) -> Option<Self> {
        None
    }
    #[cfg(unix)]
    fn open_verified_file(&self, file_id: i32) -> Result<fs::File, String> {
        if self.file_id != file_id {
            return Err("The downloaded file identity changed.".into());
        }
        let (directory, name) = self.verified_parent()?;
        let file = open_media_at(&directory, name, false)?;
        self.check_verified_file(&file)?;
        Ok(file)
    }
    #[cfg(unix)]
    fn verified_parent(&self) -> Result<(fs::File, &std::ffi::OsStr), String> {
        use std::os::unix::fs::MetadataExt;
        let root = open_media_dir(&self.root)?;
        let root_md = root
            .metadata()
            .map_err(|_| "Cannot inspect the media directory.")?;
        let uid = unsafe { libc::geteuid() };
        if !root_md.is_dir()
            || root_md.uid() != uid
            || root_md.mode() & 0o077 != 0
            || (root_md.dev(), root_md.ino()) != self.root_identity
        {
            return Err("The private media directory changed.".into());
        }
        let rel = self
            .path
            .strip_prefix(&self.root)
            .map_err(|_| "Invalid local media scope.")?;
        let mut directory = root;
        let mut components = rel.components().peekable();
        while let Some(c) = components.next() {
            let Component::Normal(name) = c else {
                return Err("Invalid local media path.".into());
            };
            if components.peek().is_some() {
                directory = open_media_at(&directory, name, true)?;
                let md = directory
                    .metadata()
                    .map_err(|_| "Cannot inspect a media subdirectory.")?;
                if md.uid() != uid || md.mode() & 0o022 != 0 {
                    return Err("A media subdirectory is not private.".into());
                }
            } else {
                return Ok((directory, name));
            }
        }
        Err("Invalid local media path.".into())
    }
    #[cfg(unix)]
    fn check_verified_file(&self, file: &fs::File) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let md = file
            .metadata()
            .map_err(|_| "Cannot inspect downloaded media.")?;
        let uid = unsafe { libc::geteuid() };
        if !md.is_file()
            || md.uid() != uid
            || md.nlink() != 1
            || LocalIdentity::of(&md) != self.identity
        {
            return Err("The downloaded file changed or is no longer available.".into());
        }
        Ok(())
    }

    /// Read a bounded, already downloaded file through the exact verified
    /// descriptor-relative path. A user-visible attachment must still authorize
    /// this action at the point of use; this capability is not a permission grant.
    #[cfg(unix)]
    pub fn read_verified(&self, file_id: i32, max_bytes: u64) -> Result<Vec<u8>, String> {
        use std::io::Read;
        if self.identity.size == 0 || self.identity.size > max_bytes || max_bytes > 32 * 1024 * 1024
        {
            return Err(
                "The downloaded file is unavailable or exceeds the viewer size limit.".into(),
            );
        }
        let mut file = self.open_verified_file(file_id)?;
        let mut bytes = Vec::with_capacity(self.identity.size as usize);
        file.by_ref()
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read the downloaded file.")?;
        self.check_verified_file(&file)?;
        if bytes.len() as u64 != self.identity.size {
            return Err("The downloaded file changed while it was being read.".into());
        }
        Ok(bytes)
    }
    #[cfg(not(unix))]
    pub fn read_verified(&self, _: i32, _: u64) -> Result<Vec<u8>, String> {
        Err("The private media viewer is unavailable on this platform.".into())
    }
    #[cfg(feature = "test-fixtures")]
    #[doc(hidden)]
    pub fn verified_test_download(root: &Path, path: &Path, id: i32) -> Option<Self> {
        let size = fs::metadata(path).ok()?.len();
        let raw = json!({"@type":"file","id":id,"size":size,"local":{"@type":"localFile","path":path.to_str()?,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}});
        let transfer = FileTransfer::from_file(&raw)?;
        Self::verify(root, &raw, &transfer)
    }
}
#[cfg(unix)]
fn open_media_at(dir: &fs::File, name: &std::ffi::OsStr, is_dir: bool) -> Result<fs::File, String> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    let name = CString::new(name.as_bytes()).map_err(|_| "Invalid media path.")?;
    // SAFETY: the directory fd is alive; no creation flag (thus no mode argument).
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK
                | if is_dir { libc::O_DIRECTORY } else { 0 },
        )
    };
    if fd < 0 {
        return Err("The private media file or directory is no longer available.".into());
    }
    // SAFETY: this is a newly owned descriptor.
    Ok(unsafe { fs::File::from_raw_fd(fd) })
}
#[cfg(unix)]
fn open_media_dir(root: &Path) -> Result<fs::File, String> {
    let mut dir = fs::File::open("/").map_err(|_| "Cannot open media directory.")?;
    if !root.is_absolute() {
        return Err("Invalid media root.".into());
    }
    for c in root.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(name) => dir = open_media_at(&dir, name, true)?,
            _ => return Err("Invalid media root.".into()),
        }
    }
    Ok(dir)
}

/// Metadata from a trusted media selection/probe, never inferred from a
/// filename. Actual codec/media validation and transcoding are separate work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendAttachmentKind {
    Document,
    Photo {
        width: u32,
        height: u32,
    },
    Video {
        width: u32,
        height: u32,
        duration: u32,
    },
    Animation {
        width: u32,
        height: u32,
        duration: u32,
    },
    Audio {
        duration: u32,
        title: String,
        performer: String,
    },
    VoiceNote {
        duration: u32,
    },
    VideoNote {
        length: u32,
        duration: u32,
    },
    Sticker {
        width: u32,
        height: u32,
        emoji: String,
    },
}
impl SendAttachmentKind {
    pub fn media_kind(&self) -> MediaKind {
        match self {
            Self::Document => MediaKind::Document,
            Self::Photo { .. } => MediaKind::Photo,
            Self::Video { .. } => MediaKind::Video,
            Self::Animation { .. } => MediaKind::Animation,
            Self::Audio { .. } => MediaKind::Audio,
            Self::VoiceNote { .. } => MediaKind::VoiceNote,
            Self::VideoNote { .. } => MediaKind::VideoNote,
            Self::Sticker { .. } => MediaKind::Sticker,
        }
    }
}

/// Explicit native picker selection, never a path from chat text, downloaded
/// metadata, remote names or URLs. No Debug: contains a private local path.
#[derive(Clone)]
pub struct SelectedAttachment {
    path: PathBuf,
    initial: Metadata,
    kind: SendAttachmentKind,
}
fn inspect_selected(path: &Path) -> Result<Metadata, &'static str> {
    if path.to_str().is_none_or(|s| s.contains('\0'))
        || !path.is_absolute()
        || path.file_name().is_none()
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err("Select an absolute, valid local file path.");
    }
    for ancestor in path.ancestors().skip(1) {
        let md = fs::symlink_metadata(ancestor).map_err(|_| "Cannot inspect selected folder.")?;
        if !md.file_type().is_dir() {
            return Err("Selected path includes a symbolic link or invalid folder.");
        }
    }
    let md = fs::symlink_metadata(path).map_err(|_| "Cannot inspect selected file.")?;
    if !md.file_type().is_file() || md.len() == 0 || md.len() > MAX_UPLOAD_BYTES {
        return Err("Select a nonempty regular file within the supported size limit.");
    }
    Ok(md)
}
fn unchanged(a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() || a.modified().ok() != b.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev()
            && a.ino() == b.ino()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        true
    }
}
fn dimensions_valid(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && width <= i32::MAX as u32 && height <= i32::MAX as u32
}
fn metadata_valid(kind: &SendAttachmentKind, size: u64) -> bool {
    match kind {
        SendAttachmentKind::Document => true,
        SendAttachmentKind::Photo { width, height } => {
            dimensions_valid(*width, *height)
                && u64::from(*width) + u64::from(*height) <= 10_000
                && u64::from(*width.max(height)) <= 20 * u64::from(*width.min(height))
                && size <= MAX_PHOTO_BYTES
        }
        SendAttachmentKind::Video {
            width,
            height,
            duration,
        }
        | SendAttachmentKind::Animation {
            width,
            height,
            duration,
        } => dimensions_valid(*width, *height) && *duration <= i32::MAX as u32,
        SendAttachmentKind::Audio {
            duration,
            title,
            performer,
        } => {
            *duration <= i32::MAX as u32
                && title.chars().count() <= 256
                && performer.chars().count() <= 256
                && !title.contains('\0')
                && !performer.contains('\0')
        }
        SendAttachmentKind::VoiceNote { duration } => *duration <= i32::MAX as u32,
        SendAttachmentKind::VideoNote { length, duration } => {
            (1..=640).contains(length) && *duration <= 60
        }
        SendAttachmentKind::Sticker {
            width,
            height,
            emoji,
        } => {
            dimensions_valid(*width, *height)
                && emoji.chars().count() <= 32
                && !emoji.contains('\0')
        }
    }
}

/// Small, already decoded review image; no path, URL or encoded external asset.
pub struct PhotoPreview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
fn decode_checked_jpeg(
    bytes: &[u8],
    orient: bool,
    profile_photo: bool,
) -> Result<((u32, u32), image::DynamicImage), &'static str> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, Limits};
    use std::io::Cursor;
    if bytes.is_empty() || bytes.len() as u64 > MAX_PHOTO_BYTES {
        return Err("JPEG photos must be at most 10 MB.");
    }
    if image::guess_format(bytes).ok() != Some(ImageFormat::Jpeg) {
        return Err(
            "Photo sending currently supports JPEG images only. Choose Document for other files.",
        );
    }
    if !bytes.ends_with(&[0xff, 0xd9]) {
        return Err(
            "The JPEG is incomplete or has trailing data. Choose an ordinary standalone JPEG.",
        );
    }
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes))
        .map_err(|_| "The selected JPEG is invalid.")?;
    let (width, height) = decoder.dimensions();
    if profile_photo && (width != height || !(160..=1280).contains(&width)) {
        return Err("Choose a square JPEG between 160 and 1280 pixels.");
    }
    let kind = SendAttachmentKind::Photo { width, height };
    if !metadata_valid(&kind, bytes.len() as u64) {
        return Err(
            "JPEG photos must have positive dimensions, width + height at most 10,000 and aspect ratio at most 20:1.",
        );
    }
    // At most 25 million pixels are possible under the signed TDLib dimension
    // constraint. Check decoded bytes too; cap decoder allocations.
    if decoder.total_bytes() > 100_000_000 {
        return Err("The JPEG decoded size exceeds the supported limit.");
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(9_999);
    limits.max_image_height = Some(9_999);
    limits.max_alloc = Some(128 * 1024 * 1024);
    decoder
        .set_limits(limits)
        .map_err(|_| "The JPEG exceeds supported decode limits.")?;
    let orientation = if orient {
        Some(
            decoder
                .orientation()
                .map_err(|_| "The JPEG orientation metadata is invalid.")?,
        )
    } else {
        None
    };
    let mut decoded = DynamicImage::from_decoder(decoder)
        .map_err(|_| "The selected JPEG cannot be fully decoded.")?;
    if (decoded.width(), decoded.height()) != (width, height) {
        return Err("Unexpected JPEG decoded dimensions.");
    }
    if let Some(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    Ok(((width, height), decoded))
}
fn decoded_preview(decoded: image::DynamicImage) -> PhotoPreview {
    let frame = if decoded.width() > 640 || decoded.height() > 640 {
        decoded.thumbnail(640, 640).into_rgba8()
    } else {
        decoded.into_rgba8()
    };
    let (width, height) = frame.dimensions();
    PhotoPreview {
        width,
        height,
        rgba: frame.into_raw(),
    }
}
fn inspect_jpeg(
    bytes: &[u8],
    preview: bool,
) -> Result<((u32, u32), Option<PhotoPreview>), &'static str> {
    let (dimensions, decoded) = decode_checked_jpeg(bytes, preview, false)?;
    Ok((dimensions, preview.then(|| decoded_preview(decoded))))
}
/// A bounded, metadata-free static profile JPEG. The reviewed bytes are
/// immutable and no original local path is retained or sent to Telegram.
#[derive(Clone)]
pub struct SelectedProfilePhoto {
    bytes: std::sync::Arc<[u8]>,
    dimension: u32,
}
impl SelectedProfilePhoto {
    pub fn select_jpeg(path: &Path) -> Result<(Self, PhotoPreview), &'static str> {
        let initial = inspect_selected(path)?;
        let raw = read_selected_jpeg(path, &initial)?;
        let ((dimension, _), decoded) = decode_checked_jpeg(&raw, true, true)?;
        let mut encoded = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 90)
            .encode_image(&decoded.into_rgb8())
            .map_err(|_| "The selected image could not be prepared.")?;
        let (_, reviewed) = decode_checked_jpeg(&encoded, true, true)?;
        Ok((
            Self {
                bytes: encoded.into(),
                dimension,
            },
            decoded_preview(reviewed),
        ))
    }
    pub fn dimension(&self) -> u32 {
        self.dimension
    }
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub(crate) fn matches_stage(&self, path: &Path) -> bool {
        inspect_selected(path)
            .and_then(|initial| read_selected_jpeg(path, &initial))
            .is_ok_and(|bytes| bytes.as_slice() == self.bytes())
    }
}

#[cfg(unix)]
fn read_selected_jpeg(path: &Path, initial: &Metadata) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    if !initial.is_file() || initial.len() == 0 || initial.len() > MAX_PHOTO_BYTES {
        return Err("JPEG photos must be at most 10 MB.");
    }
    let dir = open_media_dir(path.parent().ok_or("Invalid selected path.")?)
        .map_err(|_| "Cannot open the selected folder without following links.")?;
    let mut file = open_media_at(
        &dir,
        path.file_name().ok_or("Invalid selected path.")?,
        false,
    )
    .map_err(|_| "Cannot open the selected JPEG.")?;
    let before = file
        .metadata()
        .map_err(|_| "Cannot inspect the selected JPEG.")?;
    if !before.is_file() || !unchanged(initial, &before) {
        return Err("The selected file changed; select it again.");
    }
    let mut data = Vec::with_capacity(initial.len() as usize);
    file.by_ref()
        .take(MAX_PHOTO_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| "Cannot read the selected JPEG.")?;
    let after = file
        .metadata()
        .map_err(|_| "Cannot recheck the selected JPEG.")?;
    if data.len() as u64 != initial.len() || !unchanged(initial, &after) {
        return Err("The selected file changed; select it again.");
    }
    Ok(data)
}
#[cfg(not(unix))]
fn read_selected_jpeg(_: &Path, _: &Metadata) -> Result<Vec<u8>, &'static str> {
    Err("Private local JPEG selection is unavailable on this platform.")
}
/// A video picker proof minted only by the bounded byte inspector. Arbitrary
/// SendAttachmentKind::Video metadata is not accepted by the video-send actor.
/// No Debug: local path and content fingerprint stay private.
#[derive(Clone)]
pub struct SelectedVideo {
    source: SelectedAttachment,
    metadata: crate::video::UploadMetadata,
    digest: [u8; 32],
}

#[cfg(unix)]
fn checked_video_bytes(path: &Path, initial: &Metadata) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    let limit = crate::video::MAX_VIDEO_UPLOAD_BYTES;
    if !initial.is_file() || initial.len() == 0 || initial.len() > limit {
        return Err("Select an MP4 video up to 8 MiB.");
    }
    let dir = open_media_dir(path.parent().ok_or("Invalid selected file.")?)
        .map_err(|_| "Cannot open the selected folder without following links.")?;
    let mut file = open_media_at(
        &dir,
        path.file_name().ok_or("Invalid selected file.")?,
        false,
    )
    .map_err(|_| "Cannot open the selected MP4 file.")?;
    let before = file
        .metadata()
        .map_err(|_| "Cannot inspect selected MP4.")?;
    if !before.is_file() || !unchanged(initial, &before) {
        return Err("The selected file changed; select it again.");
    }
    let mut bytes = Vec::with_capacity(initial.len() as usize);
    file.by_ref()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read selected MP4.")?;
    let after = file
        .metadata()
        .map_err(|_| "Cannot recheck selected MP4.")?;
    if bytes.len() as u64 != initial.len() || !unchanged(initial, &after) {
        return Err("The selected file changed; select it again.");
    }
    Ok(bytes)
}
#[cfg(not(unix))]
fn checked_video_bytes(_: &Path, _: &Metadata) -> Result<Vec<u8>, &'static str> {
    Err("Private local MP4 selection is unavailable on this platform.")
}
fn reviewed_digest(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA256 fixed width")
}
impl SelectedVideo {
    /// Native single-file picker only. Inspect the actual bounded immutable
    /// bytes; retain metadata and digest, not file contents or a decoded frame.
    pub fn select_mp4(path: &Path) -> Result<Self, &'static str> {
        Self::inspect_mp4(path).map(|(proof, _)| proof)
    }
    pub fn select_note(path: &Path) -> Result<(Self, crate::video::VideoFrame), &'static str> {
        let (mut proof, bytes) = Self::inspect_mp4(path)?;
        let frame = crate::video::verify_note(bytes, proof.metadata)?;
        proof.source.kind = SendAttachmentKind::VideoNote {
            length: proof.metadata.width,
            duration: proof.metadata.duration_seconds(),
        };
        Ok((proof, frame))
    }
    pub fn media_kind(&self) -> MediaKind {
        self.source.media_kind()
    }
    fn inspect_mp4(path: &Path) -> Result<(Self, Vec<u8>), &'static str> {
        if !crate::video::available() {
            return Err("MP4 video sending requires the native-video build.");
        }
        if !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("mp4"))
        {
            return Err("Choose a standalone .mp4 video.");
        }
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Choose a video with a readable file name.")?;
        if name.trim() != name
            || name.chars().any(|c| {
                c.is_control()
                    || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return Err("Choose a video with an unambiguous file name.");
        }
        let initial = inspect_selected(path)?;
        let bytes = checked_video_bytes(path, &initial)?;
        let metadata = crate::video::inspect_upload(&bytes)?;
        let digest = reviewed_digest(&bytes);
        let kind = SendAttachmentKind::Video {
            width: metadata.width,
            height: metadata.height,
            duration: metadata.duration_seconds(),
        };
        Ok((
            Self {
                source: SelectedAttachment {
                    path: path.to_owned(),
                    initial,
                    kind,
                },
                metadata,
                digest,
            },
            bytes,
        ))
    }
    pub fn metadata(&self) -> crate::video::UploadMetadata {
        self.metadata
    }
    pub fn size(&self) -> u64 {
        self.source.size()
    }
    pub(crate) fn source(&self) -> &SelectedAttachment {
        &self.source
    }
    /// TDLib receives only a private copy whose bytes match the picked review
    /// and whose native metadata was independently revalidated.
    pub(crate) fn verified_stage(&self, path: &Path) -> Result<SelectedAttachment, &'static str> {
        let staged = Self::select_mp4(path)?;
        if staged.metadata != self.metadata
            || staged.digest != self.digest
            || staged.size() != self.size()
        {
            return Err("The staged video did not match the file you reviewed.");
        }
        // The all-frame note proof binds these exact bytes, not the picker path or suffix.
        let mut selected = staged.source;
        selected.kind = self.source.kind.clone();
        Ok(selected)
    }
}
pub const MIN_ALBUM_PHOTOS: usize = 2;
pub const MAX_ALBUM_PHOTOS: usize = 10;
pub const MAX_ALBUM_BYTES: u64 = MAX_PHOTO_BYTES * MAX_ALBUM_PHOTOS as u64;

pub fn album_caption_valid(caption: &str) -> bool {
    caption.chars().count() <= MAX_CAPTION_CHARS
        && caption.trim() == caption
        && !caption.chars().any(|c| c.is_control() && c != '\n')
}

/// Actual local thumbnails, not remote URLs or claimed photo dimensions.
pub struct AlbumPhotoPreview {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    pub image: PhotoPreview,
}
#[derive(Clone)]
pub(crate) struct SelectedAlbumPhoto {
    source: SelectedAttachment,
    digest: [u8; 32],
    dimensions: (u32, u32),
}
/// Ordered, digest-bound local JPEG selections. No Debug or arbitrary
/// user-supplied dimensions. Swapping two items preserves the byte proofs.
#[derive(Clone)]
pub struct SelectedAlbum {
    items: Vec<SelectedAlbumPhoto>,
}
impl SelectedAlbumPhoto {
    pub(crate) fn source(&self) -> &SelectedAttachment {
        &self.source
    }
    pub(crate) fn verified_stage(&self, path: &Path) -> Result<SelectedAttachment, &'static str> {
        let initial = inspect_selected(path)?;
        let bytes = read_selected_jpeg(path, &initial)?;
        let (dimensions, _) = inspect_jpeg(&bytes, false)?;
        if dimensions != self.dimensions
            || initial.len() != self.source.size()
            || reviewed_digest(&bytes) != self.digest
        {
            return Err("A staged JPEG did not match the image you reviewed.");
        }
        Ok(SelectedAttachment {
            path: path.to_owned(),
            initial,
            kind: SendAttachmentKind::Photo {
                width: dimensions.0,
                height: dimensions.1,
            },
        })
    }
}
impl SelectedAlbum {
    pub fn select_jpegs(paths: &[PathBuf]) -> Result<(Self, Vec<AlbumPhotoPreview>), &'static str> {
        if !(MIN_ALBUM_PHOTOS..=MAX_ALBUM_PHOTOS).contains(&paths.len()) {
            return Err("Choose 2–10 JPEG photos for an album.");
        }
        let mut items = Vec::with_capacity(paths.len());
        let mut previews = Vec::with_capacity(paths.len());
        let mut total = 0u64;
        for path in paths {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Choose photos with readable file names.")?;
            if name.trim() != name || name.chars().any(|c| c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            {
                return Err("Choose photos with unambiguous file names.");
            }
            if items
                .iter()
                .any(|i: &SelectedAlbumPhoto| i.source.path == *path)
            {
                return Err("Choose each photo only once.");
            }
            let initial = inspect_selected(path)?;
            total = total
                .checked_add(initial.len())
                .filter(|n| *n <= MAX_ALBUM_BYTES)
                .ok_or("The album exceeds the supported size limit.")?;
            let bytes = read_selected_jpeg(path, &initial)?;
            let (dimensions, preview) = inspect_jpeg(&bytes, true)?;
            let mut image = preview.expect("preview requested");
            // The album uses small thumbnails and decodes one source at a time.
            if image.width.max(image.height) > 160 {
                let rgba = image::RgbaImage::from_raw(image.width, image.height, image.rgba)
                    .ok_or("Invalid decoded JPEG preview.")?;
                let reduced = image::imageops::thumbnail(&rgba, 160, 160);
                let (width, height) = reduced.dimensions();
                image = PhotoPreview {
                    width,
                    height,
                    rgba: reduced.into_raw(),
                };
            }
            previews.push(AlbumPhotoPreview {
                name: name.to_owned(),
                width: dimensions.0,
                height: dimensions.1,
                size: initial.len(),
                image,
            });
            items.push(SelectedAlbumPhoto {
                source: SelectedAttachment {
                    path: path.to_owned(),
                    initial,
                    kind: SendAttachmentKind::Photo {
                        width: dimensions.0,
                        height: dimensions.1,
                    },
                },
                digest: reviewed_digest(&bytes),
                dimensions,
            });
        }
        Ok((Self { items }, previews))
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn size(&self) -> u64 {
        self.items.iter().map(|p| p.source.size()).sum()
    }
    pub fn swap(&mut self, a: usize, b: usize) -> bool {
        if a >= self.len() || b >= self.len() {
            return false;
        }
        self.items.swap(a, b);
        true
    }
    pub(crate) fn items(&self) -> &[SelectedAlbumPhoto] {
        &self.items
    }
}

impl SelectedAttachment {
    /// Explicit picker result. Decode actual bytes from a checked open handle,
    /// keep only a small review image, and bind the exact source identity.
    pub fn select_jpeg(path: &Path) -> Result<(Self, PhotoPreview), &'static str> {
        let initial = inspect_selected(path)?;
        let bytes = read_selected_jpeg(path, &initial)?;
        let ((width, height), preview) = inspect_jpeg(&bytes, true)?;
        let selected = Self {
            path: path.to_owned(),
            initial,
            kind: SendAttachmentKind::Photo { width, height },
        };
        Ok((selected, preview.expect("preview requested")))
    }
    pub(crate) fn validated_staged_photo(path: &Path, source: &Self) -> Result<Self, &'static str> {
        let SendAttachmentKind::Photo { width, height } = source.kind else {
            return Err("Select a JPEG photo first.");
        };
        let initial = inspect_selected(path)?;
        let bytes = read_selected_jpeg(path, &initial)?;
        let (dimensions, _) = inspect_jpeg(&bytes, false)?;
        if dimensions != (width, height) {
            return Err("Selected photo geometry changed or did not match its review.");
        }
        Ok(Self {
            path: path.to_owned(),
            initial,
            kind: SendAttachmentKind::Photo { width, height },
        })
    }
    pub fn new(path: &Path, kind: SendAttachmentKind) -> Result<Self, &'static str> {
        let initial = inspect_selected(path)?;
        if matches!(kind, SendAttachmentKind::Document) && initial.len() > MAX_DOCUMENT_BYTES {
            return Err("This client currently stages documents up to 128 MiB.");
        }
        if !metadata_valid(&kind, initial.len()) {
            return Err("Selected media metadata or size is invalid.");
        }
        Ok(Self {
            path: path.to_owned(),
            initial,
            kind,
        })
    }
    pub(crate) fn selection(&self) -> (&Path, &Metadata) {
        (&self.path, &self.initial)
    }
    pub fn media_kind(&self) -> MediaKind {
        self.kind.media_kind()
    }
    pub fn size(&self) -> u64 {
        self.initial.len()
    }

    /// A trusted picker selection does not authorize sending. Check the actual
    /// Send click, active destination, and media-specific permissions first.
    /// TDLib reopens inputFileLocal by path: rechecking metadata mitigates
    /// stale selection but is not race-proof. A durable upload pipeline can
    /// stage a private copy from an open handle as a separate step.
    pub fn send_request(
        &self,
        chat_id: i64,
        caption: &str,
        silent: bool,
    ) -> Result<Value, &'static str> {
        if chat_id == 0 || chat_id.unsigned_abs() > MAX_INT53 {
            return Err("Invalid chat.");
        }
        if caption.contains('\0') || caption.chars().count() > MAX_CAPTION_CHARS {
            return Err("Attachment caption exceeds the supported limit or is invalid.");
        }
        let current = inspect_selected(&self.path)?;
        if !unchanged(&self.initial, &current) {
            return Err("The selected file changed; select it again.");
        }
        let input = json!({"@type":"inputFileLocal","path":self.path.to_str().expect("validated")});
        let caption = json!({"@type":"formattedText","text":caption,"entities":[]});
        let content = match &self.kind {
            SendAttachmentKind::Document => {
                json!({"@type":"inputMessageDocument","document":{"@type":"inputDocument","document":input,"thumbnail":null,"disable_content_type_detection":true},"caption":caption})
            }
            SendAttachmentKind::Photo { width, height } => {
                json!({"@type":"inputMessagePhoto","photo":{"@type":"inputPhoto","photo":input,"thumbnail":null,"video":null,"added_sticker_file_ids":[],"width":width,"height":height},"caption":caption,"show_caption_above_media":false,"self_destruct_type":null,"has_spoiler":false})
            }
            SendAttachmentKind::Video {
                width,
                height,
                duration,
            } => {
                json!({"@type":"inputMessageVideo","video":{"@type":"inputVideo","video":input,"thumbnail":null,"cover":null,"start_timestamp":0,"added_sticker_file_ids":[],"duration":duration,"width":width,"height":height,"supports_streaming":false},"caption":caption,"show_caption_above_media":false,"self_destruct_type":null,"has_spoiler":false})
            }
            SendAttachmentKind::Animation {
                width,
                height,
                duration,
            } => {
                json!({"@type":"inputMessageAnimation","animation":{"@type":"inputAnimation","animation":input,"thumbnail":null,"added_sticker_file_ids":[],"duration":duration,"width":width,"height":height},"caption":caption,"show_caption_above_media":false,"has_spoiler":false})
            }
            SendAttachmentKind::Audio {
                duration,
                title,
                performer,
            } => {
                json!({"@type":"inputMessageAudio","audio":{"@type":"inputAudio","audio":input,"album_cover_thumbnail":null,"duration":duration,"title":title,"performer":performer},"caption":caption})
            }
            SendAttachmentKind::VoiceNote { duration } => {
                json!({"@type":"inputMessageVoiceNote","voice_note":{"@type":"inputVoiceNote","voice_note":input,"duration":duration,"waveform":""},"caption":caption,"self_destruct_type":null})
            }
            SendAttachmentKind::VideoNote { length, duration } => {
                if caption["text"] != "" {
                    return Err("Video notes cannot include a caption.");
                }
                json!({"@type":"inputMessageVideoNote","video_note":{"@type":"inputVideoNote","video_note":input,"thumbnail":null,"duration":duration,"length":length},"self_destruct_type":null})
            }
            SendAttachmentKind::Sticker {
                width,
                height,
                emoji,
            } => {
                if caption["text"] != "" {
                    return Err("Stickers cannot include a caption.");
                }
                json!({"@type":"inputMessageSticker","sticker":{"@type":"inputSticker","sticker":input,"thumbnail":null,"width":width,"height":height},"emoji":emoji})
            }
        };
        Ok(
            json!({"@type":"sendMessage","chat_id":chat_id,"topic_id":null,"reply_to":null,"reply_markup":null,
            "options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":silent,
                "from_background":false,"protect_content":false,"allow_paid_broadcast":false,"paid_message_star_count":0,
                "update_order_of_installed_sticker_sets":false,"scheduling_state":null,"effect_id":"0","sending_id":0,"only_preview":false},
            "input_message_content":content}),
        )
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
