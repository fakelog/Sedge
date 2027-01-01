//! Signed TDLib 1.8.66 own static profile photo contract. `setProfilePhoto`
//! returns Ok, not a photo ID or bytes. A matching tagged Ok and changed
//! current self photo are evidence of confirmation, not a pixel-level proof.
use crate::self_profile::{PhotoIdentity, PhotoSnapshot};
use serde_json::{Value, json};
use std::path::Path;

fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or_default()
}
fn id(v: &Value) -> Option<i64> {
    let raw = v.as_str()?;
    let id: i64 = raw.parse().ok()?;
    (id != 0 && id.to_string() == raw).then_some(id)
}
// The positive/negative sign of a native photo int64 is opaque; do not round it.
pub(super) fn user(v: &Value, owner: i64) -> Option<Option<PhotoIdentity>> {
    if kind(v) != "user" || v["id"].as_i64() != Some(owner) || kind(&v["type"]) != "userTypeRegular"
    {
        return None;
    }
    let photo = v.get("profile_photo")?;
    if photo.is_null() {
        return Some(None);
    }
    if kind(photo) != "profilePhoto" || photo["is_personal"].as_bool() != Some(false) {
        return None;
    }
    Some(Some(PhotoIdentity {
        id: id(&photo["id"])?,
        animated: photo["has_animation"].as_bool()?,
    }))
}
// ChatPhoto's animation/small_animation/sticker are documented nullable.
fn optional_object(v: &Value, field: &str, expected: &str) -> Option<bool> {
    match v.get(field) {
        None | Some(Value::Null) => Some(false),
        Some(x) if kind(x) == expected => Some(true),
        _ => None,
    }
}
fn chat_photo(v: &Value) -> Option<(PhotoIdentity, bool)> {
    if kind(v) != "chatPhoto" {
        return None;
    }
    let animated = optional_object(v, "animation", "animatedChatPhoto")?;
    let small = optional_object(v, "small_animation", "animatedChatPhoto")?;
    if small && !animated {
        return None;
    }
    Some((
        PhotoIdentity {
            id: id(&v["id"])?,
            animated,
        },
        optional_object(v, "sticker", "chatPhotoSticker")?,
    ))
}
pub(super) fn full(v: &Value) -> Option<PhotoSnapshot> {
    if kind(v) != "userFullInfo" || !v.get("personal_photo")?.is_null() {
        return None;
    }
    let main = v.get("photo")?;
    let (main, sticker) = if main.is_null() {
        (None, false)
    } else {
        let (id, sticker) = chat_photo(main)?;
        (Some(id), sticker)
    };
    let public = v.get("public_photo")?;
    let public = if public.is_null() {
        None
    } else {
        Some(chat_photo(public)?.0.id)
    };
    Some(PhotoSnapshot {
        main,
        public,
        sticker,
    })
}
pub(super) fn same_current(user: Option<PhotoIdentity>, full: &PhotoSnapshot) -> bool {
    // A null main with a visible public/unknown fallback does not establish the
    // current main photo. Sedge does not edit ambiguous own-photo layouts.
    user == full.main
}
pub(super) fn verified(base: &PhotoSnapshot, actual: &PhotoSnapshot) -> bool {
    actual
        .main
        .is_some_and(|p| !p.animated && base.main.is_none_or(|old| old.id != p.id))
        && !actual.sticker
        && base.public == actual.public
}
pub(super) fn write(path: &Path) -> Option<Value> {
    Some(
        json!({"@type":"setProfilePhoto","photo":{"@type":"inputChatPhotoStatic","photo":{"@type":"inputFileLocal","path":path.to_str()?}},"is_public":false}),
    )
}
