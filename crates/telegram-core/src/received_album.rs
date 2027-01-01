//! Display metadata only. Signed TDLib 1.8.66 message.media_album_id is a
//! nonzero int64 album identity, not a count or permission. photoSize denotes
//! JPEG; actual cached bytes remain independently verified by the explicit
//! viewer. Never derive a group from timestamps, filenames or file IDs.
use crate::media::{self, MediaAttachment, MediaKind};
use serde_json::Value;

const MAX_INT53: u64 = (1u64 << 53) - 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlbumSender {
    User(i64),
    Chat(i64),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumMembership {
    id: i64,
    sender: Option<AlbumSender>,
    ordinary_static_photo: bool,
}
fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or_default()
}
fn valid_chat_id(id: i64) -> bool {
    id != 0 && id.unsigned_abs() <= MAX_INT53
}
impl AlbumMembership {
    /// Project every observed ordinary stored native album ID, including
    /// noneligible members, so a loaded mixed/protected/secret member blocks
    /// an apparently all-photo grouping. No network, media open or query.
    pub fn from_message(raw: &Value, attachment: Option<&MediaAttachment>) -> Option<Self> {
        if kind(raw) != "message"
            || !crate::read_receipts::server_message_id(raw["id"].as_i64()?)
            || !valid_chat_id(raw["chat_id"].as_i64()?)
            || !raw["sending_state"].is_null()
            || !raw["scheduling_state"].is_null()
        {
            return None;
        }
        let id = raw["media_album_id"]
            .as_i64()
            .or_else(|| raw["media_album_id"].as_str()?.parse().ok())
            .filter(|id| *id != 0)?;
        let sender = match kind(&raw["sender_id"]) {
            "messageSenderUser" => raw["sender_id"]["user_id"]
                .as_i64()
                .filter(|i| *i > 0 && valid_chat_id(*i))
                .map(AlbumSender::User),
            "messageSenderChat" => raw["sender_id"]["chat_id"]
                .as_i64()
                .filter(|i| valid_chat_id(*i))
                .map(AlbumSender::Chat),
            _ => None,
        };
        let content = &raw["content"];
        let ordinary_static_photo = sender.is_some()
            && raw["is_outgoing"]==false
            && raw["is_channel_post"]==false
            && raw["topic_id"].is_null()
            && raw["restriction_info"].is_null()
            && raw["suggested_post_info"].is_null()
            && raw["is_paid_star_suggested_post"]==false
            && raw["is_paid_gram_suggested_post"]==false
            && raw["paid_message_star_count"].as_i64()==Some(0)
            && raw["can_be_saved"]==true
            && media::ordinary_media_lifetime(raw)
            && media::unavailable_message_reason(raw).is_none()
            && kind(content)=="messagePhoto"
            && content["is_secret"]==false
            && content["has_spoiler"]==false
            // The signed messagePhoto.video is a documented nullable live
            // photo component. Absent/null is still; non-null is independent.
            && content["video"].is_null()
            && attachment.is_some_and(|a|a.kind==MediaKind::Photo&&a.can_save()&&!a.spoiler&&a.width.is_some()&&a.height.is_some()&&a.file_value(content).is_some());
        Some(Self {
            id,
            sender,
            ordinary_static_photo,
        })
    }
    pub fn id(&self) -> i64 {
        self.id
    }
    pub fn sender(&self) -> Option<AlbumSender> {
        self.sender
    }
    pub fn can_group_photo(&self) -> bool {
        self.ordinary_static_photo
    }
    pub(crate) fn restrict(&mut self) {
        self.ordinary_static_photo = false;
    }
    /// Stored album and sender identity cannot change through a content edit.
    /// A conflicting later/older snapshot never upgrades an existing witness.
    pub(crate) fn retain_conservative(&mut self, observed: Option<&Self>) {
        if !observed.is_some_and(|other| {
            other.id == self.id && other.sender == self.sender && other.ordinary_static_photo
        }) {
            self.restrict();
        }
    }
}
