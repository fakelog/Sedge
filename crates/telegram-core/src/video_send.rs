//! The only outgoing Video path: a typed local picker proof, fresh free
//! ordinary-chat authority, an explicit reviewed Send, and an exact native
//! owner. No generic send success can consume this upload.
use super::{Request, State, error, kind, number};
use crate::{
    Event,
    access::{VideoAuthority, VideoChatProof, VideoTarget},
    media::{FileTransfer, MediaAttachment, MediaKind, SelectedVideo},
    staging::Stage as LocalStage,
    video_upload::{Command as C, Event as E, Outcome as O, Permit},
};
use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_SENDS: usize = 4;
const MAX_EARLY: usize = 32;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    chat: i64,
    generation: u64,
    token: u64,
    view: u64,
    target: VideoTarget,
    media: MediaKind,
}
#[derive(Clone, Copy)]
pub(super) enum Step {
    Chat,
    Target,
    Private,
    NoteRecipient,
}
enum ReviewStage {
    Checking,
    Ready,
    Confirm(String),
}
struct Review {
    key: Key,
    permit: Permit,
    authority: VideoAuthority,
    video: SelectedVideo,
    stage: ReviewStage,
    chat_proof: Option<VideoChatProof>,
}
enum Delivery {
    Queued,
    Wire {
        early: HashMap<i64, (Option<i32>, Result<(), String>)>,
        uncertain: bool,
    },
    Pending(i64),
    Unknown(Option<i64>),
}
struct Upload {
    key: Key,
    authority: VideoAuthority,
    permit: Permit,
    // TDLib may reopen this path. Never drop it on an ambiguous response.
    _file: LocalStage,
    caption: String,
    metadata: crate::video::UploadMetadata,
    size: u64,
    frozen_request: Value,
    file_id: Option<i32>,
    delivery: Delivery,
}
#[derive(Default)]
pub(super) struct Uploads {
    latest: u64,
    review: Option<Review>,
    sends: HashMap<i64, Upload>,
}
impl Uploads {
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.review.as_ref().is_some_and(|r| r.key.chat == chat) || self.sends.contains_key(&chat)
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.review.is_some() || self.sends.contains_key(&chat)
    }
    pub(super) fn active(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn active_work(&self) -> bool {
        self.active() || !self.sends.is_empty()
    }
    fn blocks_person(&self, user: i64) -> bool {
        self.active() || self.sends.values().any(|u|
            matches!(u.key.target, VideoTarget::User(i) | VideoTarget::Saved(i) if i == user))
    }
}

fn valid_id(i: i64) -> bool {
    i > 0 && i.unsigned_abs() <= ((1u64 << 53) - 1)
}
fn ordinary_server_id(i: i64) -> bool {
    valid_id(i) && i & ((1 << 20) - 1) == 0
}
fn matches_message(u: &Upload, v: &Value) -> bool {
    kind(v) == "message"
        && number(&v["chat_id"]) == u.key.chat
        && valid_id(number(&v["id"]))
        && v["is_outgoing"] == true
        && v.get("topic_id").is_some_and(Value::is_null)
        && v.get("scheduling_state").is_some_and(Value::is_null)
        && match u.key.media {
            MediaKind::Video => {
                kind(&v["content"]) == "messageVideo"
                    && v["content"]["caption"]["text"].as_str() == Some(u.caption.as_str())
            }
            MediaKind::VideoNote => verified_note_file(u, v).is_some(),
            _ => false,
        }
}
fn verified_note_file(u: &Upload, v: &Value) -> Option<FileTransfer> {
    let c = &v["content"];
    let n = &c["video_note"];
    if kind(c) != "messageVideoNote"
        || kind(n) != "videoNote"
        || c["is_secret"] != false
        || c["is_viewed"].as_bool().is_none()
        || c.get("caption").is_some()
        || !crate::media::ordinary_media_lifetime(v)
        || v["is_channel_post"] != false
        || v["is_paid_star_suggested_post"] != false
        || v["is_paid_gram_suggested_post"] != false
        || v["media_album_id"]
            .as_i64()
            .or_else(|| v["media_album_id"].as_str()?.parse().ok())
            != Some(0)
        || v["paid_message_star_count"].as_i64() != Some(0)
        || !v.get("reply_to").is_some_and(Value::is_null)
        || !v.get("suggested_post_info").is_some_and(Value::is_null)
        || !v.get("forward_info").is_some_and(Value::is_null)
        || !v.get("restriction_info").is_some_and(Value::is_null)
        || n["duration"].as_u64() != Some(u64::from(u.metadata.duration_seconds()))
        || n["length"].as_u64() != Some(u64::from(u.metadata.width))
    {
        return None;
    }
    let file = FileTransfer::from_file(&n["video"])?;
    let known = file.size.or(file.expected_size);
    (known == Some(u.size)
        && file.expected_size.is_none_or(|size| size == u.size)
        && u.file_id.is_none_or(|id| id == file.id))
    .then_some(file)
}
fn note_recipient_allows(v: &Value) -> bool {
    kind(v) == "userFullInfo"
        && v["has_restricted_voice_and_video_note_messages"] == false
        && v["outgoing_paid_message_star_count"].as_i64() == Some(0)
        && v.get("block_list")
            .is_some_and(|b| b.is_null() || kind(b) == "blockListStories")
}
impl State {
    pub(super) fn note_recipient_update(&mut self, v: &Value) {
        if kind(v) == "updateUserFullInfo" && !note_recipient_allows(&v["user_full_info"]) {
            self.cancel_video_where(|k| k.media == MediaKind::VideoNote && matches!(k.target, VideoTarget::User(i) if Some(i) == v["user_id"].as_i64()), "The recipient can no longer receive this video note.");
        }
    }
    fn video_event(&mut self, event: E) {
        self.events.push_back(Event::VideoUpload(event));
    }
    fn video_ready(&mut self, chat: i64, generation: u64, result: Result<u64, String>) {
        self.video_event(E::Ready {
            chat_id: chat,
            generation,
            result,
        });
    }
    fn video_result(&mut self, key: Key, outcome: O) {
        self.video_event(E::Result {
            chat_id: key.chat,
            generation: key.generation,
            token: key.token,
            outcome,
        });
    }
    pub(super) fn video_blocks_person(&self, user: i64) -> bool {
        self.video_upload.blocks_person(user)
    }
    fn video_context_allowed(&self, chat: i64) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && self.view.chat == chat
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.album_upload.active()
            && !self.stickers.active()
            && !self.album_upload.busy(chat)
            && !self.stickers.busy(chat)
            && !self.voice_record.review_active()
            && !self.voice_record.busy(chat)
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
            && !self.search.export_scope_blocked()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.blocks_typing(chat)
    }
    fn video_current(&self, key: Key, authority: &VideoAuthority, permit: &Permit) -> bool {
        self.video_context_allowed(key.chat)
            && permit.binds(key.chat, key.generation)
            && self.view.generation == key.view
            && self.access.reviewed_media_target(key.chat, key.media) == Some(key.target)
            && self
                .access
                .reviewed_media_authority(key.chat, key.media)
                .as_ref()
                == Some(authority)
    }
    fn video_review_current(&self, key: Key) -> bool {
        self.video_upload
            .review
            .as_ref()
            .is_some_and(|r| r.key == key && self.video_current(key, &r.authority, &r.permit))
    }
    fn reject_video_review(&mut self, reason: &str) {
        if let Some(r) = self.video_upload.review.take() {
            r.permit.revoke();
            if matches!(r.stage, ReviewStage::Checking) {
                self.video_ready(r.key.chat, r.key.generation, Err(reason.into()));
            } else {
                self.video_result(r.key, O::Rejected(reason.into()));
            }
        }
    }
    fn finish_video(&mut self, key: Key, outcome: O) {
        if self
            .video_upload
            .sends
            .get(&key.chat)
            .is_some_and(|u| u.key == key)
        {
            let u = self.video_upload.sends.remove(&key.chat).unwrap();
            u.permit.revoke();
            // Drop only for definitive terminal or pre-dispatch cancellation.
            drop(u);
            self.video_result(key, outcome);
        }
    }
    fn unknown_video(&mut self, key: Key, id: Option<i64>, reason: &str) {
        let Some(u) = self
            .video_upload
            .sends
            .get_mut(&key.chat)
            .filter(|u| u.key == key)
        else {
            return;
        };
        if matches!(u.delivery, Delivery::Unknown(_)) {
            return;
        }
        u.delivery = Delivery::Unknown(id);
        u.permit.revoke();
        self.video_result(key, O::Unverified(reason.into()));
    }
    fn cancel_video_where(&mut self, matching: impl Fn(Key) -> bool, reason: &str) {
        if self
            .video_upload
            .review
            .as_ref()
            .is_some_and(|r| matching(r.key))
        {
            self.reject_video_review(reason);
        }
        // Revocation is immediate even for a drained owner. Only the truly
        // queued owner's file can be discarded; TDLib retains the rest.
        for u in self.video_upload.sends.values().filter(|u| matching(u.key)) {
            u.permit.revoke();
        }
        // A pending request entry is not proof that it has not been dispatched.
        for request in
            self.take_queued_requests(|q| matches!(q,Request::VideoUploadSend(k)if matching(*k)))
        {
            if let Request::VideoUploadSend(key) = request {
                self.finish_video(key, O::Rejected(reason.into()));
            }
        }
    }
    pub(super) fn cancel_video_scope(&mut self, reason: &str) {
        self.cancel_video_where(|_| true, reason);
    }
    pub(super) fn video_rights_changed(&mut self) {
        let invalid_review = self
            .video_upload
            .review
            .as_ref()
            .is_some_and(|r| !self.video_current(r.key, &r.authority, &r.permit));
        if invalid_review {
            self.reject_video_review("Video permission or reviewed destination changed.");
        }
        let keys: Vec<_> = self
            .video_upload
            .sends
            .values()
            .filter(|u| {
                matches!(u.delivery, Delivery::Queued)
                    && !self.video_current(u.key, &u.authority, &u.permit)
            })
            .map(|u| u.key)
            .collect();
        if !keys.is_empty() {
            self.cancel_video_where(
                |k| keys.contains(&k),
                "Video permission expired before dispatch.",
            );
        }
    }
    pub(super) fn finish_video_session(&mut self) {
        self.cancel_video_scope("The session closed before the reviewed video was sent.");
        // The native client has closed. Its staged files can now be released.
        for (_, u) in std::mem::take(&mut self.video_upload.sends) {
            u.permit.revoke();
            if !matches!(u.delivery, Delivery::Unknown(_)) {
                self.video_result(
                    u.key,
                    O::Unverified(
                        "Telegram did not confirm video delivery before the session closed.".into(),
                    ),
                );
            }
        }
    }
    pub(super) fn video_upload_command(&mut self, cmd: C) {
        self.video_rights_changed();
        match cmd {
            C::Review {
                chat_id: chat,
                generation,
                permit,
                video,
            } => {
                if self.video_upload.review.as_ref().is_some_and(|r| {
                    r.key.chat == chat
                        && r.key.generation == generation
                        && r.permit.matches(&permit)
                }) {
                    return;
                }
                if generation <= self.video_upload.latest
                    || !permit.binds(chat, generation)
                    || !crate::video::available()
                    || !self.video_context_allowed(chat)
                    || self.video_upload.review.is_some()
                    || self.send_busy(chat)
                    || self.video_upload.sends.len() >= MAX_SENDS
                {
                    permit.revoke();
                    self.video_ready(
                        chat,
                        generation,
                        Err("Video review is unavailable or obsolete.".into()),
                    );
                    return;
                }
                let media = video.media_kind();
                let Some(target) = self.access.reviewed_media_target(chat, media) else {
                    permit.revoke();
                    self.video_ready(
                        chat,
                        generation,
                        Err("Video permission is unavailable or unverified here.".into()),
                    );
                    return;
                };
                let Some(authority) = self.access.reviewed_media_authority(chat, media) else {
                    permit.revoke();
                    self.video_ready(
                        chat,
                        generation,
                        Err("Video permission is unavailable or unverified here.".into()),
                    );
                    return;
                };
                let Some(token) = self.next.checked_add(1).filter(|v| *v <= i32::MAX as u64) else {
                    permit.revoke();
                    self.video_ready(
                        chat,
                        generation,
                        Err("The video review token is unavailable.".into()),
                    );
                    return;
                };
                self.next = token;
                self.video_upload.latest = generation;
                let key = Key {
                    chat,
                    generation,
                    token,
                    view: self.view.generation,
                    target,
                    media,
                };
                self.clear_incoming_typing();
                self.video_upload.review = Some(Review {
                    key,
                    permit,
                    authority,
                    video,
                    stage: ReviewStage::Checking,
                    chat_proof: None,
                });
                self.video_get_chat(key);
            }
            C::Confirm {
                chat_id: chat,
                generation,
                token,
                permit,
                caption,
            } => {
                let key = self
                    .video_upload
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
                let Some(key) = key.filter(|k| self.video_review_current(*k)) else {
                    self.video_event(E::Result {
                        chat_id: chat,
                        generation,
                        token,
                        outcome: O::Rejected(
                            "This video review expired. Review the selected file again.".into(),
                        ),
                    });
                    return;
                };
                if key.media == MediaKind::VideoNote && !caption.is_empty() {
                    self.reject_video_review("Video notes do not support captions.");
                    return;
                }
                if caption.contains('\0') || caption.chars().count() > 1024 {
                    self.reject_video_review("Invalid video caption (maximum 1024 characters).");
                    return;
                }
                let r = self.video_upload.review.as_mut().unwrap();
                r.stage = ReviewStage::Confirm(caption);
                r.chat_proof = None;
                self.video_get_chat(key);
            }
            C::Cancel {
                chat_id,
                generation,
            } => {
                self.cancel_video_where(
                    |k| k.chat == chat_id && k.generation == generation,
                    "Video review canceled before submission.",
                );
            }
        }
    }
    fn video_get_chat(&mut self, key: Key) {
        self.request(
            Request::VideoUploadCheck(key, Step::Chat),
            json!({"@type":"getChat","chat_id":key.chat}),
        );
    }
    pub(super) fn video_check_reply(&mut self, key: Key, step: Step, v: &Value) {
        if !self
            .video_upload
            .review
            .as_ref()
            .is_some_and(|r| r.key == key)
        {
            return;
        }
        if !self.video_review_current(key) || kind(v) == "error" {
            self.reject_video_review("Current native video permissions could not be verified.");
            return;
        }
        match step {
            Step::Chat => {
                let Some(proof) = self
                    .access
                    .reviewed_media_fresh_chat(key.chat, key.target, key.media, v)
                else {
                    self.reject_video_review("Video permission or chat identity changed.");
                    return;
                };
                self.video_upload.review.as_mut().unwrap().chat_proof = Some(proof);
                match key.target {
                    VideoTarget::Saved(_) => self.video_check_complete(key),
                    VideoTarget::User(user) => self.request(
                        Request::VideoUploadCheck(key, Step::Target),
                        json!({"@type":"getUser","user_id":user}),
                    ),
                    VideoTarget::Basic(i) => self.request(
                        Request::VideoUploadCheck(key, Step::Target),
                        json!({"@type":"getBasicGroup","basic_group_id":i}),
                    ),
                    VideoTarget::Super(i) => self.request(
                        Request::VideoUploadCheck(key, Step::Target),
                        json!({"@type":"getSupergroup","supergroup_id":i}),
                    ),
                }
            }
            Step::Target => {
                if let VideoTarget::User(user) = key.target {
                    if !self.access.video_fresh_user(user, v) {
                        self.reject_video_review(
                            "The recipient is not a verified ordinary private chat.",
                        );
                        return;
                    }
                    self.request(
                        Request::VideoUploadCheck(key, Step::Private),
                        json!({"@type":"canSendMessageToUser","user_id":user,"only_local":false}),
                    );
                } else if self
                    .video_upload
                    .review
                    .as_ref()
                    .and_then(|r| r.chat_proof.as_ref())
                    .is_some_and(|p| {
                        self.access
                            .reviewed_media_fresh_group(key.chat, key.target, key.media, v, p)
                    })
                {
                    self.video_check_complete(key);
                } else {
                    self.reject_video_review("Fresh group video permission is unavailable.");
                }
            }
            Step::NoteRecipient => {
                if key.media == MediaKind::VideoNote
                    && matches!(key.target, VideoTarget::User(_))
                    && note_recipient_allows(v)
                {
                    self.video_check_complete(key);
                } else {
                    self.reject_video_review("Telegram did not verify permission to send a video note to this recipient.");
                }
            }
            Step::Private => {
                if let VideoTarget::User(user) = key.target
                    && kind(v) == "canSendMessageToUserResultOk"
                {
                    if key.media == MediaKind::VideoNote {
                        self.request(
                            Request::VideoUploadCheck(key, Step::NoteRecipient),
                            json!({"@type":"getUserFullInfo","user_id":user}),
                        );
                    } else {
                        self.video_check_complete(key);
                    }
                } else {
                    self.reject_video_review("Telegram did not verify a free, permitted recipient.")
                }
            }
        }
    }
    fn video_check_complete(&mut self, key: Key) {
        if !self.video_review_current(key) {
            self.reject_video_review("The video review expired before verification.");
            return;
        }
        if matches!(
            self.video_upload.review.as_ref().unwrap().stage,
            ReviewStage::Checking
        ) {
            self.video_upload.review.as_mut().unwrap().stage = ReviewStage::Ready;
            self.video_ready(key.chat, key.generation, Ok(key.token));
            return;
        }
        let r = self.video_upload.review.take().unwrap();
        let ReviewStage::Confirm(caption) = r.stage else {
            r.permit.revoke();
            self.video_result(
                key,
                O::Rejected("An explicit video Send is required.".into()),
            );
            return;
        };
        let prepared = (|| {
            let stage = LocalStage::prepare(&self.options.data_dir, r.video.source())?;
            let staged = r.video.verified_stage(stage.path())?;
            let mut request = staged.send_request(key.chat, &caption, false)?;
            request["options"]["sending_id"] = json!(key.token as i32);
            Ok::<_, &'static str>((stage, request))
        })();
        match prepared {
            Ok((stage, request)) if self.video_current(key, &r.authority, &r.permit) => {
                self.video_upload.sends.insert(
                    key.chat,
                    Upload {
                        key,
                        authority: r.authority,
                        permit: r.permit,
                        _file: stage,
                        caption,
                        metadata: r.video.metadata(),
                        size: r.video.size(),
                        frozen_request: request.clone(),
                        file_id: None,
                        delivery: Delivery::Queued,
                    },
                );
                self.request(Request::VideoUploadSend(key), request);
            }
            Err(reason) => {
                r.permit.revoke();
                self.video_result(key, O::Rejected(reason.into()));
            }
            Ok(_) => {
                r.permit.revoke();
                self.video_result(
                    key,
                    O::Rejected("The video review expired while staging.".into()),
                );
            }
        }
    }
    fn video_wire_matches(u: &Upload, request: &Value) -> bool {
        u.frozen_request
            .as_object()
            .zip(request.as_object())
            .is_some_and(|(expected, actual)| {
                actual.len() == expected.len() + 1
                    && expected.iter().all(|(k, v)| actual.get(k) == Some(v))
            })
    }
    /// A malformed note/video envelope may resemble a quote or another
    /// reviewed action. The exact still-queued media owner must reject and
    /// release it before another actor's payload-kind guard can veto it.
    /// This preflight never claims a permit or marks a request as dispatched.
    pub(super) fn validate_video_envelope(&mut self, request: &Value) -> bool {
        let Some(tag) = request["@extra"]
            .as_str()
            .and_then(|t| t.parse::<u64>().ok())
        else {
            return true;
        };
        let Some(Request::VideoUploadSend(key)) = self.pending.get(&tag) else {
            return true;
        };
        let key = *key;
        let exact = self.video_upload.sends.get(&key.chat).is_some_and(|u| {
            u.key == key
                && matches!(u.delivery, Delivery::Queued)
                && Self::video_wire_matches(u, request)
        });
        if exact {
            true
        } else {
            self.allow_native_video_dispatch(request)
        }
    }
    /// Called for each actual transport dispatch, after its batch is drained
    /// and immediately before the native send. UI revocation crosses the mailbox.
    pub(crate) fn allow_native_video_dispatch(&mut self, request: &Value) -> bool {
        let video_request = kind(request) == "sendMessage"
            && matches!(
                kind(&request["input_message_content"]),
                "inputMessageVideo" | "inputMessageVideoNote"
            );
        let Some(tag) = request["@extra"]
            .as_str()
            .and_then(|t| t.parse::<u64>().ok())
        else {
            return !video_request;
        };
        let Some(Request::VideoUploadSend(key)) = self.pending.get(&tag) else {
            return !video_request;
        };
        let key = *key;
        let Some(u) = self
            .video_upload
            .sends
            .get(&key.chat)
            .filter(|u| u.key == key)
        else {
            self.pending.remove(&tag);
            return false;
        };
        if !matches!(u.delivery, Delivery::Queued) {
            return false;
        }
        let exact_wire = Self::video_wire_matches(u, request);
        if !exact_wire || !self.video_current(key, &u.authority, &u.permit) {
            self.pending.remove(&tag);
            self.finish_video(
                key,
                O::Rejected("Video permission or review expired before native dispatch.".into()),
            );
            return false;
        }
        self.video_upload.sends.get_mut(&key.chat).unwrap().delivery = Delivery::Wire {
            early: HashMap::new(),
            uncertain: false,
        };
        true
    }
    pub(super) fn video_upload_reply(&mut self, key: Key, v: &Value) {
        let Some(u) = self
            .video_upload
            .sends
            .get(&key.chat)
            .filter(|u| u.key == key)
        else {
            return;
        };
        if !matches!(u.delivery, Delivery::Wire { .. }) {
            return;
        }
        if kind(v) == "error" {
            self.finish_video(key, O::Rejected(error(v)));
            return;
        }
        if !matches_message(u, v) {
            self.unknown_video(
                key,
                None,
                "Telegram returned an unexpected video response. Do not resend.",
            );
            return;
        }
        let id = number(&v["id"]);
        let pending = &v["sending_state"];
        if pending.is_null() && v.get("sending_state").is_some() && ordinary_server_id(id) {
            self.finish_video(key, O::Sent);
            return;
        }
        if kind(pending) == "messageSendingStateFailed" && kind(&pending["error"]) == "error" {
            self.finish_video(key, O::Rejected(error(&pending["error"])));
            return;
        }
        if kind(pending) != "messageSendingStatePending"
            || pending["sending_id"].as_i64() != Some(key.token as i64)
        {
            self.unknown_video(
                key,
                None,
                "Telegram did not identify the exact pending video. Do not resend.",
            );
            return;
        }
        let Delivery::Wire { early, uncertain } = std::mem::replace(
            &mut self.video_upload.sends.get_mut(&key.chat).unwrap().delivery,
            Delivery::Pending(id),
        ) else {
            unreachable!()
        };
        let transfer = if key.media == MediaKind::VideoNote {
            self.video_upload
                .sends
                .get(&key.chat)
                .and_then(|u| verified_note_file(u, v))
        } else {
            MediaAttachment::from_message(v)
                .filter(|m| m.kind == MediaKind::Video)
                .map(|m| m.file().clone())
        };
        if let Some(transfer) = transfer {
            self.video_upload.sends.get_mut(&key.chat).unwrap().file_id = Some(transfer.id);
            self.video_event(E::Transfer {
                chat_id: key.chat,
                generation: key.generation,
                token: key.token,
                transfer,
            });
        }
        if uncertain {
            self.unknown_video(
                key,
                Some(id),
                "Conflicting early video delivery responses. Do not resend.",
            );
        } else if let Some((early_file, outcome)) = early.get(&id) {
            if key.media == MediaKind::VideoNote
                && self
                    .video_upload
                    .sends
                    .get(&key.chat)
                    .and_then(|u| u.file_id)
                    != *early_file
            {
                self.unknown_video(
                    key,
                    Some(id),
                    "The early video note result identified another file. Do not resend.",
                );
                return;
            }
            self.finish_video(
                key,
                match outcome {
                    Ok(()) => O::Sent,
                    Err(e) => O::Rejected(e.clone()),
                },
            );
        }
    }
    pub(super) fn video_upload_delivery(&mut self, v: &Value) -> bool {
        let m = &v["message"];
        let chat = number(&m["chat_id"]);
        let old = number(&v["old_message_id"]);
        let Some(u) = self.video_upload.sends.get(&chat) else {
            return false;
        };
        let key = u.key;
        if !valid_id(old) {
            return false;
        }
        let outcome = if !matches_message(u, m) {
            None
        } else if kind(v) == "updateMessageSendSucceeded"
            && ordinary_server_id(number(&m["id"]))
            && m.get("sending_state").is_some_and(Value::is_null)
        {
            Some(Ok(()))
        } else if kind(v) == "updateMessageSendFailed" && kind(&v["error"]) == "error" {
            Some(Err(error(&v["error"])))
        } else {
            None
        };
        let early_file = (key.media == MediaKind::VideoNote)
            .then(|| verified_note_file(u, m).map(|f| f.id))
            .flatten();
        match &mut self.video_upload.sends.get_mut(&chat).unwrap().delivery {
            Delivery::Wire { early, uncertain } => {
                let Some(outcome) = outcome else { return false };
                let outcome = (early_file, outcome);
                if early.get(&old).is_some_and(|previous| previous != &outcome)
                    || early.len() >= MAX_EARLY
                {
                    *uncertain = true;
                } else {
                    early.insert(old, outcome);
                }
                true
            }
            Delivery::Pending(id) | Delivery::Unknown(Some(id)) if *id == old => {
                match outcome {
                    Some(Ok(())) => self.finish_video(key, O::Sent),
                    Some(Err(reason)) => self.finish_video(key, O::Rejected(reason)),
                    None => self.unknown_video(
                        key,
                        Some(old),
                        "Video delivery could not be correlated. Do not resend.",
                    ),
                }
                true
            }
            _ => false,
        }
    }
    pub(super) fn video_upload_transfer(&mut self, transfer: &FileTransfer) {
        let keys: Vec<_> = self
            .video_upload
            .sends
            .values()
            .filter(|u| {
                u.file_id == Some(transfer.id) && matches!(u.delivery, Delivery::Pending(_))
            })
            .map(|u| u.key)
            .collect();
        for key in keys {
            self.video_event(E::Transfer {
                chat_id: key.chat,
                generation: key.generation,
                token: key.token,
                transfer: transfer.clone(),
            });
        }
    }
}
