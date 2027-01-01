//! TDLib 1.8.66 send_message_group returns input-ordered pending messages,
//! with a shared local album id and sending_id. Their individual temporary
//! ids, not photo file ids or the later server album id, own terminal updates.
use super::{Request, State, error, kind, number};
use crate::{
    Event,
    access::{ReviewedMediaAuthority, ReviewedMediaChatProof, ReviewedMediaTarget as Target},
    album_upload::{Command as C, Event as E, ItemStatus as Item, Outcome as O, Permit},
    media::{self, MediaKind, SelectedAlbum},
    staging::Stage as LocalStage,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MAX_SENDS: usize = 2;
const MAX_EARLY: usize = 64;
const PHOTO: MediaKind = MediaKind::Photo;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    chat: i64,
    generation: u64,
    token: u64,
    view: u64,
    target: Target,
}
#[derive(Clone, Copy)]
pub(super) enum Step {
    Chat,
    Target,
    Private,
}
enum ReviewStage {
    Checking,
    Ready,
    Confirm(String),
}
struct Review {
    key: Key,
    permit: Permit,
    authority: ReviewedMediaAuthority,
    album: SelectedAlbum,
    stage: ReviewStage,
    chat_proof: Option<ReviewedMediaChatProof>,
}
enum Phase {
    Queued,
    Wire {
        early: HashMap<i64, Item>,
        overflow: bool,
    },
    Mapped,
    Unknown,
}
struct Entry {
    local: Option<LocalStage>,
    old: Option<i64>,
    caption: String,
    dimensions: (u64, u64),
    status: Item,
}
struct Upload {
    key: Key,
    authority: ReviewedMediaAuthority,
    permit: Permit,
    entries: Vec<Entry>,
    phase: Phase,
}
#[derive(Default)]
pub(super) struct Albums {
    latest: u64,
    review: Option<Review>,
    sends: HashMap<i64, Upload>,
}
impl Albums {
    pub(super) fn active(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn active_work(&self) -> bool {
        self.active() || !self.sends.is_empty()
    }
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.review.as_ref().is_some_and(|r| r.key.chat == chat) || self.sends.contains_key(&chat)
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.active() || self.busy(chat)
    }
    pub(super) fn blocks_person(&self, user: i64) -> bool {
        self.active()
            || self
                .sends
                .values()
                .any(|u| matches!(u.key.target,Target::User(i)|Target::Saved(i) if i==user))
    }
}
impl Drop for Albums {
    fn drop(&mut self) {
        if let Some(r) = &self.review {
            r.permit.revoke();
        }
        for u in self.sends.values() {
            u.permit.revoke();
        }
    }
}

fn valid_id(i: i64) -> bool {
    i > 0 && i.unsigned_abs() <= (1u64 << 53) - 1
}
fn ordinary_server_id(i: i64) -> bool {
    crate::read_receipts::server_message_id(i)
}
/// Signed TDLib1.8.66 MessageId.h: ordinary yet-unsent IDs use the
/// low-three-bit tag 001. Scheduled, local, sponsored and malformed IDs
/// must never become owners of album outcomes.
fn ordinary_pending_id(i: i64) -> bool {
    i > 0 && i < (i64::from(i32::MAX) << 20) && i & 7 == 1
}
fn native_album(v: &Value) -> Option<i64> {
    v.as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| v.as_i64())
        .filter(|i| *i != 0)
}
fn photo_message(chat: i64, v: &Value) -> bool {
    kind(v) == "message"
        && number(&v["chat_id"]) == chat
        && valid_id(number(&v["id"]))
        && v["is_outgoing"] == true
        && v.get("topic_id").is_some_and(Value::is_null)
        && v.get("scheduling_state").is_some_and(Value::is_null)
        && kind(&v["content"]) == "messagePhoto"
        && media::ordinary_media_lifetime(v)
        && media::unavailable_message_reason(v).is_none()
}
/// Match the exact private staged item order and reviewed caption at the
/// physical transport boundary, never a detached or altered album request.
fn queued_album_matches(u: &Upload, raw: &Value) -> bool {
    let options = &raw["options"];
    kind(raw) == "sendMessageAlbum"
        && raw["chat_id"].as_i64() == Some(u.key.chat)
        && raw.get("topic_id").is_some_and(Value::is_null)
        && raw.get("reply_to").is_some_and(Value::is_null)
        && kind(options) == "messageSendOptions"
        && options["sending_id"].as_u64() == Some(u.key.token)
        && options["paid_message_star_count"].as_i64() == Some(0)
        && options["effect_id"].as_str() == Some("0")
        && options["allow_paid_broadcast"] == false
        && options["disable_notification"] == false
        && options["from_background"] == false
        && options["protect_content"] == false
        && options["only_preview"] == false
        && options.get("scheduling_state").is_some_and(Value::is_null)
        && options
            .get("suggested_post_info")
            .is_some_and(Value::is_null)
        && raw["input_message_contents"]
            .as_array()
            .is_some_and(|items| {
                items.len() == u.entries.len()
                    && items.iter().zip(&u.entries).all(|(c, e)| {
                        let photo = &c["photo"];
                        let file = &photo["photo"];
                        kind(c) == "inputMessagePhoto"
                            && kind(photo) == "inputPhoto"
                            && kind(file) == "inputFileLocal"
                            && e.local
                                .as_ref()
                                .and_then(|f| f.path().to_str())
                                .is_some_and(|path| file["path"].as_str() == Some(path))
                            && photo["width"].as_u64() == Some(e.dimensions.0)
                            && photo["height"].as_u64() == Some(e.dimensions.1)
                            && photo.get("thumbnail").is_some_and(Value::is_null)
                            && photo.get("video").is_some_and(Value::is_null)
                            && photo["added_sticker_file_ids"]
                                .as_array()
                                .is_some_and(Vec::is_empty)
                            && kind(&c["caption"]) == "formattedText"
                            && c["caption"]["text"].as_str() == Some(e.caption.as_str())
                            && c["caption"]["entities"]
                                .as_array()
                                .is_some_and(Vec::is_empty)
                            && c["show_caption_above_media"] == false
                            && c["has_spoiler"] == false
                            && c.get("self_destruct_type").is_some_and(Value::is_null)
                    })
            })
}
fn pending_ids(u: &Upload, v: &Value) -> Option<Vec<i64>> {
    let a = v["messages"].as_array()?;
    if kind(v) != "messages"
        || a.len() != u.entries.len()
        || v["total_count"].as_u64() != Some(a.len() as u64)
    {
        return None;
    }
    let mut ids = HashSet::new();
    let group = native_album(&a.first()?["media_album_id"])?;
    // TDLib generates a negative local id for all members before wire send.
    if group >= 0 {
        return None;
    }
    let mut order = Vec::with_capacity(a.len());
    for (m, e) in a.iter().zip(&u.entries) {
        let id = number(&m["id"]);
        if !photo_message(u.key.chat, m)
            || !ordinary_pending_id(id)
            || !ids.insert(id)
            || native_album(&m["media_album_id"]) != Some(group)
            || kind(&m["sending_state"]) != "messageSendingStatePending"
            || m["sending_state"]["sending_id"].as_i64() != Some(u.key.token as i64)
            || m["content"]["caption"]["text"].as_str() != Some(e.caption.as_str())
        {
            return None;
        }
        order.push(id);
    }
    Some(order)
}
fn terminal(chat: i64, v: &Value) -> Option<Item> {
    let m = &v["message"];
    if !photo_message(chat, m) {
        return None;
    }
    match kind(v) {
        "updateMessageSendSucceeded"
            if ordinary_server_id(number(&m["id"]))
                && m.get("sending_state").is_some_and(Value::is_null) =>
        {
            Some(Item::Delivered {
                message_id: number(&m["id"]),
                album_id: native_album(&m["media_album_id"]),
            })
        }
        "updateMessageSendFailed"
            if kind(&v["error"]) == "error"
                && kind(&m["sending_state"]) == "messageSendingStateFailed" =>
        {
            Some(Item::Failed(error(&v["error"])))
        }
        _ => None,
    }
}
fn mark(entry: &mut Entry, item: Item) {
    if entry.status.definitive() {
        return;
    }
    if item.definitive() {
        entry.local.take();
    }
    entry.status = item;
}
fn remember(early: &mut HashMap<i64, Item>, overflow: &mut bool, old: i64, item: Item) {
    if let Some(previous) = early.get_mut(&old) {
        if *previous != item {
            *previous = Item::Unverified("Conflicting native item events. Do not resend.".into());
        }
    } else if early.len() < MAX_EARLY {
        early.insert(old, item);
    } else {
        *overflow = true;
    }
}

impl State {
    fn album_event(&mut self, event: E) {
        self.events.push_back(Event::AlbumUpload(event));
    }
    fn album_ready(&mut self, chat: i64, generation: u64, result: Result<u64, String>) {
        self.album_event(E::Ready {
            chat_id: chat,
            generation,
            result,
        });
    }
    fn album_result(&mut self, k: Key, outcome: O) {
        self.album_event(E::Result {
            chat_id: k.chat,
            generation: k.generation,
            token: k.token,
            outcome,
        });
    }
    pub(super) fn album_blocks_person(&self, user: i64) -> bool {
        self.album_upload.blocks_person(user)
    }
    fn album_context(&self, chat: i64) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && self.view.chat == chat
            && !self.view.anchored
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.voice_record.review_active()
            && !self.voice_record.busy(chat)
            && !self.stickers.active()
            && !self.stickers.busy(chat)
            && !self.video_upload.active()
            && !self.video_upload.busy(chat)
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
            && !self.search.export_scope_blocked()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.blocks_typing(chat)
    }
    fn album_current(&self, k: Key, a: &ReviewedMediaAuthority, p: &Permit) -> bool {
        self.album_context(k.chat)
            && p.binds(k.chat, k.generation)
            && self.view.generation == k.view
            && self.access.reviewed_media_target(k.chat, PHOTO) == Some(k.target)
            && self.access.reviewed_media_authority(k.chat, PHOTO).as_ref() == Some(a)
    }
    fn album_review_current(&self, k: Key) -> bool {
        self.album_upload
            .review
            .as_ref()
            .is_some_and(|r| r.key == k && self.album_current(k, &r.authority, &r.permit))
    }
    fn reject_album_review(&mut self, reason: &str) {
        if let Some(r) = self.album_upload.review.take() {
            r.permit.revoke();
            if matches!(r.stage, ReviewStage::Checking) {
                self.album_ready(r.key.chat, r.key.generation, Err(reason.into()));
            } else {
                self.album_result(r.key, O::Rejected(reason.into()));
            }
        }
    }
    fn reject_album_send(&mut self, k: Key, reason: &str) {
        if self
            .album_upload
            .sends
            .get(&k.chat)
            .is_some_and(|u| u.key == k)
        {
            let u = self.album_upload.sends.remove(&k.chat).unwrap();
            u.permit.revoke();
            drop(u);
            self.album_result(k, O::Rejected(reason.into()));
        }
    }
    fn publish_album(&mut self, k: Key) {
        let Some(u) = self.album_upload.sends.get(&k.chat).filter(|u| u.key == k) else {
            return;
        };
        let items: Vec<_> = u.entries.iter().map(|e| e.status.clone()).collect();
        let settled = items.iter().all(Item::definitive);
        let grouped = if let Some(Item::Delivered {
            album_id: Some(id), ..
        }) = items.first()
        {
            items
                .iter()
                .all(|i| matches!(i,Item::Delivered{album_id:Some(g),..}if g==id))
        } else {
            false
        };
        if settled {
            let u = self.album_upload.sends.remove(&k.chat).unwrap();
            u.permit.revoke();
            drop(u);
        }
        self.album_result(
            k,
            O::Items {
                items,
                settled,
                grouped,
            },
        );
    }
    fn unknown_album(&mut self, k: Key, reason: &str) {
        let Some(u) = self
            .album_upload
            .sends
            .get_mut(&k.chat)
            .filter(|u| u.key == k)
        else {
            return;
        };
        u.phase = Phase::Unknown;
        u.permit.revoke();
        for e in &mut u.entries {
            mark(e, Item::Unverified(reason.into()));
        }
        self.publish_album(k);
    }
    fn cancel_album_where(&mut self, matching: impl Fn(Key) -> bool, reason: &str) {
        if self
            .album_upload
            .review
            .as_ref()
            .is_some_and(|r| matching(r.key))
        {
            self.reject_album_review(reason);
        }
        // Once physically handed off, the native item owner is no longer
        // revocable. Scope/navigation can withdraw only the queued upload.
        for u in self
            .album_upload
            .sends
            .values()
            .filter(|u| matching(u.key) && matches!(u.phase, Phase::Queued))
        {
            u.permit.revoke();
        }
        for q in self.take_queued_requests(|q| matches!(q,Request::AlbumSend(k)if matching(*k))) {
            if let Request::AlbumSend(k) = q {
                self.reject_album_send(k, reason);
            }
        }
    }
    pub(super) fn cancel_album_scope(&mut self, reason: &str) {
        self.cancel_album_where(|_| true, reason);
    }
    pub(super) fn album_rights_changed(&mut self) {
        if self
            .album_upload
            .review
            .as_ref()
            .is_some_and(|r| !self.album_current(r.key, &r.authority, &r.permit))
        {
            self.reject_album_review("Album permission or reviewed destination changed.");
        }
        let keys: Vec<_> = self
            .album_upload
            .sends
            .values()
            .filter(|u| {
                matches!(u.phase, Phase::Queued)
                    && !self.album_current(u.key, &u.authority, &u.permit)
            })
            .map(|u| u.key)
            .collect();
        for k in keys {
            self.cancel_album_where(
                |candidate| candidate == k,
                "Album permission changed before native dispatch.",
            );
        }
    }
    pub(super) fn finish_album_session(&mut self) {
        self.cancel_album_scope("The native session closed before album dispatch.");
        let keys: Vec<_> = self.album_upload.sends.values().map(|u| u.key).collect();
        for k in keys {
            self.unknown_album(
                k,
                "The native session closed before every album item was verified.",
            );
            if let Some(u) = self.album_upload.sends.remove(&k.chat) {
                u.permit.revoke();
            }
        }
    }
    pub(super) fn album_command(&mut self, cmd: C) {
        self.album_rights_changed();
        match cmd {
            C::Review {
                chat_id: chat,
                generation,
                permit,
                album,
            } => {
                if self.album_upload.review.as_ref().is_some_and(|r| {
                    r.key.chat == chat
                        && r.key.generation == generation
                        && r.permit.matches(&permit)
                }) {
                    return;
                }
                if generation <= self.album_upload.latest
                    || !permit.binds(chat, generation)
                    || !self.album_context(chat)
                    || self.album_upload.active()
                    || self.stickers.active()
                    || self.send_busy(chat)
                    || self.album_upload.sends.len() >= MAX_SENDS
                    || !(media::MIN_ALBUM_PHOTOS..=media::MAX_ALBUM_PHOTOS).contains(&album.len())
                {
                    permit.revoke();
                    return self.album_ready(
                        chat,
                        generation,
                        Err("Album review is unavailable or another send owns this chat.".into()),
                    );
                }
                let (Some(target), Some(authority)) = (
                    self.access.reviewed_media_target(chat, PHOTO),
                    self.access.reviewed_media_authority(chat, PHOTO),
                ) else {
                    permit.revoke();
                    return self.album_ready(
                        chat,
                        generation,
                        Err("Photo album permission cannot be verified.".into()),
                    );
                };
                let Some(token) = self.next.checked_add(1).filter(|v| *v <= i32::MAX as u64) else {
                    permit.revoke();
                    return self.album_ready(
                        chat,
                        generation,
                        Err("Reconnect before reviewing another album.".into()),
                    );
                };
                self.next = token;
                self.album_upload.latest = generation;
                let k = Key {
                    chat,
                    generation,
                    token,
                    view: self.view.generation,
                    target,
                };
                self.clear_incoming_typing();
                self.album_upload.review = Some(Review {
                    key: k,
                    permit,
                    authority,
                    album,
                    stage: ReviewStage::Checking,
                    chat_proof: None,
                });
                self.album_get_chat(k);
            }
            C::Confirm {
                chat_id: chat,
                generation,
                token,
                permit,
                caption,
            } => {
                let k = self
                    .album_upload
                    .review
                    .as_ref()
                    .filter(|r| {
                        r.key.chat == chat
                            && r.key.generation == generation
                            && r.key.token == token
                            && r.permit.matches(&permit)
                            && matches!(r.stage, ReviewStage::Ready)
                    })
                    .map(|r| r.key);
                let Some(k) = k.filter(|k| self.album_review_current(*k)) else {
                    // A duplicate confirmation cannot settle an existing owner.
                    if !self
                        .album_upload
                        .sends
                        .get(&chat)
                        .is_some_and(|u| u.key.generation == generation && u.key.token == token)
                        && !self.album_upload.review.as_ref().is_some_and(|r| {
                            r.key.chat == chat
                                && r.key.generation == generation
                                && r.key.token == token
                                && matches!(r.stage, ReviewStage::Confirm(_))
                        })
                    {
                        self.album_event(E::Result {
                            chat_id: chat,
                            generation,
                            token,
                            outcome: O::Rejected("The reviewed album is no longer current.".into()),
                        });
                    }
                    return;
                };
                if !media::album_caption_valid(&caption) {
                    return self.reject_album_review("Use a plain caption of at most 1,024 characters without surrounding whitespace or control characters.");
                }
                let r = self.album_upload.review.as_mut().unwrap();
                r.stage = ReviewStage::Confirm(caption);
                r.chat_proof = None;
                self.album_get_chat(k);
            }
            C::Cancel {
                chat_id,
                generation,
            } => self.cancel_album_where(
                |k| k.chat == chat_id && k.generation == generation,
                "Album review canceled before native submission.",
            ),
        }
    }
    fn album_get_chat(&mut self, k: Key) {
        self.request(
            Request::AlbumCheck(k, Step::Chat),
            json!({"@type":"getChat","chat_id":k.chat}),
        );
    }
    pub(super) fn album_check_reply(&mut self, k: Key, step: Step, v: &Value) {
        if !self
            .album_upload
            .review
            .as_ref()
            .is_some_and(|r| r.key == k)
        {
            return;
        }
        if !self.album_review_current(k) || kind(v) == "error" {
            return self.reject_album_review(
                "Current native photo album permissions could not be verified.",
            );
        }
        match step {
            Step::Chat => {
                let Some(proof) = self
                    .access
                    .reviewed_media_fresh_chat(k.chat, k.target, PHOTO, v)
                else {
                    return self.reject_album_review("Photo permission or destination changed.");
                };
                self.album_upload.review.as_mut().unwrap().chat_proof = Some(proof);
                match k.target {
                    Target::Saved(_) => self.album_check_complete(k),
                    Target::User(i) => self.request(
                        Request::AlbumCheck(k, Step::Target),
                        json!({"@type":"getUser","user_id":i}),
                    ),
                    Target::Basic(i) => self.request(
                        Request::AlbumCheck(k, Step::Target),
                        json!({"@type":"getBasicGroup","basic_group_id":i}),
                    ),
                    Target::Super(i) => self.request(
                        Request::AlbumCheck(k, Step::Target),
                        json!({"@type":"getSupergroup","supergroup_id":i}),
                    ),
                }
            }
            Step::Target => {
                if let Target::User(i) = k.target {
                    if !self.access.delivery_fresh_user(i, v) {
                        return self.reject_album_review(
                            "Recipient is not a verified ordinary private chat.",
                        );
                    }
                    self.request(
                        Request::AlbumCheck(k, Step::Private),
                        json!({"@type":"canSendMessageToUser","user_id":i,"only_local":false}),
                    );
                } else if self
                    .album_upload
                    .review
                    .as_ref()
                    .and_then(|r| r.chat_proof.as_ref())
                    .is_some_and(|p| {
                        self.access
                            .reviewed_media_fresh_group(k.chat, k.target, PHOTO, v, p)
                    })
                {
                    self.album_check_complete(k);
                } else {
                    self.reject_album_review("Fresh group photo permissions are unavailable.");
                }
            }
            Step::Private => {
                if matches!(k.target, Target::User(_)) && kind(v) == "canSendMessageToUserResultOk"
                {
                    self.album_check_complete(k);
                } else {
                    self.reject_album_review("Telegram did not verify a free permitted recipient.");
                }
            }
        }
    }
    fn album_check_complete(&mut self, k: Key) {
        if !self.album_review_current(k) {
            return self.reject_album_review("Album review expired.");
        }
        if matches!(
            self.album_upload.review.as_ref().unwrap().stage,
            ReviewStage::Checking
        ) {
            self.album_upload.review.as_mut().unwrap().stage = ReviewStage::Ready;
            self.album_ready(k.chat, k.generation, Ok(k.token));
            return;
        }
        let r = self.album_upload.review.take().unwrap();
        let ReviewStage::Confirm(caption) = r.stage else {
            r.permit.revoke();
            return self.album_result(k, O::Rejected("An explicit album Send is required.".into()));
        };
        let prepared = (|| {
            let mut entries = Vec::with_capacity(r.album.len());
            let mut contents = Vec::with_capacity(r.album.len());
            let mut options = Value::Null;
            for (i, photo) in r.album.items().iter().enumerate() {
                if !r.permit.is_allowed() {
                    return Err("Album review expired while staging.");
                }
                let local = LocalStage::prepare(&self.options.data_dir, photo.source())?;
                let staged = photo.verified_stage(local.path())?;
                let text = if i == 0 { caption.as_str() } else { "" };
                let mut single = staged.send_request(k.chat, text, false)?;
                if i == 0 {
                    options = single["options"].take();
                    options["sending_id"] = json!(k.token as i32);
                }
                let content = single["input_message_content"].take();
                let (Some(width), Some(height)) = (
                    content["photo"]["width"].as_u64(),
                    content["photo"]["height"].as_u64(),
                ) else {
                    return Err("The verified photo dimensions could not be serialized.");
                };
                contents.push(content);
                entries.push(Entry {
                    local: Some(local),
                    old: None,
                    caption: text.into(),
                    dimensions: (width, height),
                    status: Item::AwaitingResponse,
                });
            }
            Ok::<_, &'static str>((
                entries,
                json!({"@type":"sendMessageAlbum","chat_id":k.chat,
                "topic_id":null,"reply_to":null,"options":options,"input_message_contents":contents}),
            ))
        })();
        match prepared {
            Ok((entries, request)) if self.album_current(k, &r.authority, &r.permit) => {
                self.album_upload.sends.insert(
                    k.chat,
                    Upload {
                        key: k,
                        authority: r.authority,
                        permit: r.permit,
                        entries,
                        phase: Phase::Queued,
                    },
                );
                self.request(Request::AlbumSend(k), request);
            }
            Err(reason) => {
                r.permit.revoke();
                self.album_result(k, O::Rejected(reason.into()));
            }
            Ok(_) => {
                r.permit.revoke();
                self.album_result(k, O::Rejected("Album review expired while staging.".into()));
            }
        }
    }
    pub(super) fn allow_native_album_dispatch(&mut self, request: &Value) -> bool {
        let native_album = kind(request) == "sendMessageAlbum";
        let Some(tag) = request["@extra"]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
        else {
            return !native_album;
        };
        let Some(Request::AlbumSend(k)) = self.pending.get(&tag) else {
            return !native_album;
        };
        let k = *k;
        let Some(u) = self.album_upload.sends.get(&k.chat).filter(|u| u.key == k) else {
            self.pending.remove(&tag);
            return false;
        };
        if !matches!(u.phase, Phase::Queued) {
            return false;
        }
        if !self.album_current(k, &u.authority, &u.permit) || !queued_album_matches(u, request) {
            self.pending.remove(&tag);
            self.reject_album_send(
                k,
                "Album permission or review expired before native dispatch.",
            );
            return false;
        }
        self.album_upload.sends.get_mut(&k.chat).unwrap().phase = Phase::Wire {
            early: HashMap::new(),
            overflow: false,
        };
        self.publish_album(k);
        true
    }
    pub(super) fn album_send_reply(&mut self, k: Key, v: &Value) {
        let Some(u) = self
            .album_upload
            .sends
            .get(&k.chat)
            .filter(|u| u.key == k && matches!(u.phase, Phase::Wire { .. }))
        else {
            return;
        };
        if kind(v) == "error" {
            self.reject_album_send(k, &error(v));
            return;
        }
        let Some(ids) = pending_ids(u, v) else {
            return self.unknown_album(
                k,
                "Telegram did not identify every exact album item. Do not resend.",
            );
        };
        let u = self.album_upload.sends.get_mut(&k.chat).unwrap();
        let Phase::Wire { early, overflow } = std::mem::replace(&mut u.phase, Phase::Mapped) else {
            unreachable!()
        };
        let mut final_ids = HashSet::new();
        for (entry, id) in u.entries.iter_mut().zip(ids) {
            entry.old = Some(id);
            entry.status = Item::Pending;
            if let Some(item) = early.get(&id) {
                if matches!(item, Item::Delivered{message_id,..} if !final_ids.insert(*message_id))
                {
                    mark(entry, Item::Unverified("Two native album items reported the same final message. Do not resend.".into()));
                } else {
                    mark(entry, item.clone());
                }
            } else if overflow {
                mark(
                    entry,
                    Item::Unverified(
                        "An early native item event could not be verified. Do not resend.".into(),
                    ),
                );
            }
        }
        self.publish_album(k);
    }
    pub(super) fn album_delivery(&mut self, v: &Value) -> bool {
        let chat = number(&v["message"]["chat_id"]);
        let old = number(&v["old_message_id"]);
        let Some(u) = self.album_upload.sends.get_mut(&chat) else {
            return false;
        };
        if !ordinary_pending_id(old) {
            return false;
        }
        let k = u.key;
        match &mut u.phase {
            Phase::Wire { early, overflow } => {
                let Some(item) = terminal(chat, v) else {
                    return false;
                };
                remember(early, overflow, old, item);
                true
            }
            Phase::Mapped => {
                let Some(index) = u.entries.iter().position(|e| e.old == Some(old)) else {
                    return false;
                };
                let mut outcome = terminal(chat, v).unwrap_or_else(|| {
                    Item::Unverified(
                        "Telegram item delivery could not be correlated. Do not resend.".into(),
                    )
                });
                if matches!(&outcome, Item::Delivered{message_id,..} if u.entries.iter().enumerate().any(|(i,e)| i != index && matches!(&e.status,Item::Delivered{message_id:previous,..} if previous==message_id)))
                {
                    outcome = Item::Unverified(
                        "Two native album items reported the same final message. Do not resend."
                            .into(),
                    );
                }
                mark(&mut u.entries[index], outcome);
                self.publish_album(k);
                true
            }
            _ => false,
        }
    }
    pub(super) fn album_deleted(&mut self, v: &Value) {
        if v["is_permanent"] != true || v["from_cache"] != false {
            return;
        }
        let chat = number(&v["chat_id"]);
        let Some(u) = self.album_upload.sends.get_mut(&chat) else {
            return;
        };
        let Some(ids) = v["message_ids"].as_array() else {
            return;
        };
        let k = u.key;
        let mut changed = false;
        for old in ids.iter().map(number).filter(|id| ordinary_pending_id(*id)) {
            let item=Item::Unverified("Telegram removed this temporary item before delivery could be verified. Do not resend.".into());
            match &mut u.phase {
                Phase::Wire { early, overflow } => remember(early, overflow, old, item),
                Phase::Mapped => {
                    if let Some(e) = u
                        .entries
                        .iter_mut()
                        .find(|e| e.old == Some(old) && !e.status.definitive())
                    {
                        mark(e, item);
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if changed {
            self.publish_album(k);
        }
    }
}
