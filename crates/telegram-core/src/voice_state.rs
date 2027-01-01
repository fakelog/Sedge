//! Fresh native permission and exact independent upload ownership for reviewed
//! captured voice notes. Native recording itself has no TDLib transport.
use super::{Request, State, error, kind, number};
use crate::{
    Event,
    access::VoiceTarget,
    media::{FileTransfer, MediaAttachment, MediaKind},
    staging::Stage,
    voice::{Intent, Permit, Recording, Update},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashMap;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    chat: i64,
    generation: u64,
    view: u64,
    target: VoiceTarget,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Chat,
    Private,
    Full,
    Group,
}
struct Review {
    key: Key,
    permit: Permit,
    ready: bool,
    chat: Option<Value>,
    send: Option<Recording>,
}
struct Upload {
    key: Key,
    _stage: Stage,
    id: Option<i64>,
    file: Option<i32>,
    early: HashMap<i64, Result<(), String>>,
}
#[derive(Default)]
pub(super) struct VoiceState {
    latest: u64,
    review: Option<Review>,
    uploads: HashMap<i64, Upload>,
}
impl VoiceState {
    pub(super) fn review_active(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn active_work(&self) -> bool {
        self.review_active() || !self.uploads.is_empty()
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.review.is_some() || self.busy(chat)
    }
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.uploads.contains_key(&chat)
            || self
                .review
                .as_ref()
                .is_some_and(|r| r.key.chat == chat && r.send.is_some())
    }
}
impl Drop for VoiceState {
    fn drop(&mut self) {
        if let Some(r) = &self.review {
            r.permit.cancel()
        }
    }
}
impl State {
    fn voice_event(&mut self, update: Update) {
        self.events.push_back(Event::Voice(update))
    }
    fn voice_context_available(&self) -> bool {
        self.ready_for_actions()
            && !self.settings_workspace_open()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.contacts_workspace_open()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.search.export_scope_blocked()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
            && !self.video_upload.active()
            && !self.album_upload.active()
            && !self.stickers.active()
    }
    fn voice_current(&self, k: Key) -> bool {
        self.voice_context_available()
            && !self.video_upload.busy(k.chat)
            && !self.album_upload.busy(k.chat)
            && !self.stickers.busy(k.chat)
            && self.view.chat == k.chat
            && self.view.generation == k.view
            && self.access.voice_target(k.chat) == Some(k.target)
    }
    fn voice_permission(&mut self, chat_id: i64, generation: u64, result: Result<Permit, String>) {
        self.voice_event(Update::Permission {
            chat_id,
            generation,
            result,
        })
    }
    fn voice_result(&mut self, k: Key, result: Result<(), String>) {
        self.voice_event(Update::Result {
            chat_id: k.chat,
            generation: k.generation,
            result,
        })
    }
    fn fail_voice_review(&mut self, reason: &str) {
        if let Some(r) = self.voice_record.review.take() {
            r.permit.cancel();
            if r.send.is_some() {
                self.voice_result(r.key, Err(reason.into()))
            } else if !r.ready {
                self.voice_permission(r.key.chat, r.key.generation, Err(reason.into()))
            } else {
                self.voice_event(Update::Revoked {
                    chat_id: r.key.chat,
                    generation: r.key.generation,
                })
            }
        }
    }
    pub(super) fn cancel_voice_scope(&mut self, reason: &str) {
        self.fail_voice_review(reason);
        for q in self.take_queued_requests(|q| matches!(q, Request::VoiceSend(_))) {
            if let Request::VoiceSend(k) = q {
                self.voice_record.uploads.remove(&k.chat);
                self.voice_result(k, Err(reason.into()));
            }
        }
    }
    pub(super) fn voice_command(&mut self, intent: Intent) {
        match intent {
            Intent::Check {
                chat_id,
                generation,
            } => {
                let target = self.access.voice_target(chat_id);
                if generation <= self.voice_record.latest
                    || generation == 0
                    || !self.voice_context_available()
                    || self.view.chat != chat_id
                    || self.send_busy(chat_id)
                    || target.is_none()
                {
                    self.voice_permission(
                        chat_id,
                        generation,
                        Err(
                            "Voice recording permission is unavailable in this conversation."
                                .into(),
                        ),
                    );
                    return;
                }
                self.fail_voice_review("The voice recording review changed.");
                self.voice_record.latest = generation;
                let k = Key {
                    chat: chat_id,
                    generation,
                    view: self.view.generation,
                    target: target.unwrap(),
                };
                let p = Permit::new(chat_id, generation);
                self.voice_record.review = Some(Review {
                    key: k,
                    permit: p,
                    ready: false,
                    chat: None,
                    send: None,
                });
                self.voice_get_chat(k);
            }
            Intent::Cancel {
                chat_id,
                generation,
            } => {
                if self
                    .voice_record
                    .review
                    .as_ref()
                    .is_some_and(|r| r.key.chat == chat_id && r.key.generation == generation)
                {
                    self.fail_voice_review("Voice recording canceled.")
                }
                for q in self.take_queued_requests(|q|matches!(q,Request::VoiceSend(k) if k.chat==chat_id&&k.generation==generation)){if let Request::VoiceSend(k)=q{self.voice_record.uploads.remove(&k.chat);self.voice_result(k,Err("Voice send canceled before native dispatch.".into()))}}
            }
            Intent::Send { permit, recording } => {
                let chat = permit.chat_id();
                let generation = permit.generation();
                let k = self
                    .voice_record
                    .review
                    .as_ref()
                    .filter(|r| {
                        r.ready
                            && r.send.is_none()
                            && r.permit.matches(&permit)
                            && recording.matches(&permit)
                    })
                    .map(|r| r.key);
                let Some(k) = k.filter(|k| {
                    self.voice_current(*k)
                        && !self.send_busy(chat)
                        && self.voice_record.uploads.len() < 4
                }) else {
                    self.voice_event(Update::Result {
                        chat_id: chat,
                        generation,
                        result: Err("Voice review expired or another send is pending.".into()),
                    });
                    return;
                };
                let r = self.voice_record.review.as_mut().unwrap();
                r.ready = false;
                r.chat = None;
                r.send = Some(recording);
                self.voice_get_chat(k);
            }
        }
    }
    fn voice_get_chat(&mut self, k: Key) {
        self.request(
            Request::VoiceCheck(k, Step::Chat),
            json!({"@type":"getChat","chat_id":k.chat}),
        )
    }
    fn voice_review_valid(&self, k: Key) -> bool {
        self.voice_current(k)
            && self
                .voice_record
                .review
                .as_ref()
                .is_some_and(|r| r.key == k && r.permit.valid() && !r.ready)
    }
    pub(super) fn voice_check_reply(&mut self, k: Key, step: Step, v: &Value) {
        if !self
            .voice_record
            .review
            .as_ref()
            .is_some_and(|r| r.key == k)
        {
            return;
        }
        if !self.voice_review_valid(k) || kind(v) == "error" {
            self.fail_voice_review("Current native voice permission could not be verified.");
            return;
        }
        match step {
            Step::Chat => {
                if !self.access.voice_fresh_chat(k.chat, k.target, v) {
                    self.fail_voice_review(
                        "Voice messages are not permitted in this conversation.",
                    );
                    return;
                }
                self.voice_record.review.as_mut().unwrap().chat = Some(
                    json!({"@type":"chat","id":k.chat,"type":v["type"],"has_protected_content":v["has_protected_content"],"permissions":v["permissions"],"block_list":v["block_list"]}),
                );
                match k.target {
                    VoiceTarget::Saved(_) => self.voice_check_complete(k),
                    VoiceTarget::User(user) => self.request(
                        Request::VoiceCheck(k, Step::Private),
                        json!({"@type":"canSendMessageToUser","user_id":user,"only_local":false}),
                    ),
                    VoiceTarget::Basic(id) => self.request(
                        Request::VoiceCheck(k, Step::Group),
                        json!({"@type":"getBasicGroup","basic_group_id":id}),
                    ),
                    VoiceTarget::Super(id) => self.request(
                        Request::VoiceCheck(k, Step::Group),
                        json!({"@type":"getSupergroup","supergroup_id":id}),
                    ),
                }
            }
            Step::Private => {
                let VoiceTarget::User(user) = k.target else {
                    return;
                };
                if kind(v) != "canSendMessageToUserResultOk" {
                    self.fail_voice_review("The recipient cannot receive free messages.");
                    return;
                }
                self.request(
                    Request::VoiceCheck(k, Step::Full),
                    json!({"@type":"getUserFullInfo","user_id":user}),
                );
            }
            Step::Full => {
                if kind(v) != "userFullInfo"
                    || v["has_restricted_voice_and_video_note_messages"] != false
                    || kind(&v["block_list"]) == "blockListMain"
                    || number(&v["outgoing_paid_message_star_count"]) > 0
                {
                    self.fail_voice_review("The recipient has restricted voice messages.");
                    return;
                }
                self.voice_check_complete(k)
            }
            Step::Group => {
                if !self
                    .voice_record
                    .review
                    .as_ref()
                    .and_then(|r| r.chat.as_ref())
                    .is_some_and(|c| self.access.voice_fresh_group(k.chat, k.target, v, c))
                {
                    self.fail_voice_review("Group voice messaging rights are unavailable.");
                    return;
                }
                self.voice_check_complete(k)
            }
        }
    }
    fn voice_check_complete(&mut self, k: Key) {
        if !self.voice_review_valid(k) {
            self.fail_voice_review("Voice recording permission expired.");
            return;
        }
        let r = self.voice_record.review.as_mut().unwrap();
        if let Some(recording) = r.send.take() {
            if !recording.matches(&r.permit) {
                r.permit.cancel();
                self.voice_record.review = None;
                self.voice_result(k, Err("The reviewed recording expired.".into()));
                return;
            }
            let stage = match Stage::prepare_bytes(&self.options.data_dir, recording.bytes()) {
                Ok(s) => s,
                Err(e) => {
                    r.permit.cancel();
                    self.voice_record.review = None;
                    self.voice_result(k, Err(e.into()));
                    return;
                }
            };
            if !r.permit.valid() {
                self.voice_record.review = None;
                self.voice_result(k, Err("The recording was canceled before dispatch.".into()));
                return;
            }
            let voice = json!({"@type":"inputMessageVoiceNote","voice_note":{"@type":"inputVoiceNote","voice_note":{"@type":"inputFileLocal","path":stage.path()},"duration":recording.duration(),"waveform":STANDARD.encode(recording.waveform())},"caption":null,"self_destruct_type":null});
            let body = json!({"@type":"sendMessage","chat_id":k.chat,"topic_id":null,"reply_to":null,"reply_markup":null,"options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":false,"from_background":false,"protect_content":false,"allow_paid_broadcast":false,"paid_message_star_count":0,"update_order_of_installed_sticker_sets":false,"scheduling_state":null,"effect_id":"0","sending_id":0,"only_preview":false},"input_message_content":voice});
            r.permit.cancel();
            self.voice_record.review = None;
            self.voice_record.uploads.insert(
                k.chat,
                Upload {
                    key: k,
                    _stage: stage,
                    id: None,
                    file: None,
                    early: HashMap::new(),
                },
            );
            self.request(Request::VoiceSend(k), body);
        } else {
            r.ready = true;
            r.permit.authorize();
            let p = r.permit.clone();
            self.voice_permission(k.chat, k.generation, Ok(p));
        }
    }
    pub(super) fn voice_send_reply(&mut self, k: Key, v: &Value) {
        let Some(upload) = self
            .voice_record
            .uploads
            .get_mut(&k.chat)
            .filter(|u| u.key == k)
        else {
            return;
        };
        if kind(v) == "error" {
            self.voice_record.uploads.remove(&k.chat);
            self.voice_result(k, Err(error(v)));
            return;
        }
        let id = number(&v["id"]);
        let media = MediaAttachment::from_message(v).filter(|a| a.kind == MediaKind::VoiceNote);
        if kind(v) != "message"
            || number(&v["chat_id"]) != k.chat
            || id == 0
            || v["is_outgoing"] != true
            || !v["topic_id"].is_null()
            || !v["scheduling_state"].is_null()
            || media.is_none()
        {
            self.voice_result(
                k,
                Err("Voice send response was not verified; no automatic retry.".into()),
            );
            return;
        }
        upload.id = Some(id);
        let media = media.unwrap();
        upload.file = Some(media.file().id);
        let progress = media.file().clone();
        let early = upload.early.remove(&id);
        if let Some(result) = early {
            self.voice_record.uploads.remove(&k.chat);
            self.voice_result(k, result);
            return;
        }
        if kind(&v["sending_state"]) == "messageSendingStateFailed" {
            self.voice_record.uploads.remove(&k.chat);
            self.voice_result(k, Err(error(&v["sending_state"]["error"])));
            return;
        }
        self.voice_event(Update::Transfer {
            chat_id: k.chat,
            generation: k.generation,
            transfer: progress,
        });
    }
    pub(super) fn voice_delivery(
        &mut self,
        chat: i64,
        id: i64,
        result: Result<(), String>,
        native: &Value,
        verified: bool,
    ) -> bool {
        if !verified || id == 0 || number(&native["id"]) == 0 || kind(native) != "message" {
            return false;
        }
        let Some(u) = self.voice_record.uploads.get_mut(&chat) else {
            return false;
        };
        // Only the same outgoing native voice content can settle the owner.
        if kind(&native["content"]) != "messageVoiceNote"
            || native["is_outgoing"] != true
            || !native["topic_id"].is_null()
            || !native["scheduling_state"].is_null()
        {
            return false;
        }
        if u.id == Some(id) {
            let k = u.key;
            self.voice_record.uploads.remove(&chat);
            self.voice_result(k, result);
            true
        } else if u.id.is_none() {
            if u.early.len() < 32 {
                u.early.insert(id, result);
            }
            true
        } else {
            false
        }
    }
    pub(super) fn voice_file(&mut self, v: &Value) {
        let Some(t) = FileTransfer::from_file(v) else {
            return;
        };
        let updates: Vec<_> = self
            .voice_record
            .uploads
            .values()
            .filter(|u| u.file == Some(t.id))
            .map(|u| Update::Transfer {
                chat_id: u.key.chat,
                generation: u.key.generation,
                transfer: t.clone(),
            })
            .collect();
        for e in updates {
            self.voice_event(e)
        }
    }
    pub(super) fn voice_closed(&mut self) {
        self.cancel_voice_scope("Authorization or transport closed.");
        let keys: Vec<_> = self
            .voice_record
            .uploads
            .drain()
            .map(|(_, u)| u.key)
            .collect();
        for k in keys {
            self.voice_result(
                k,
                Err("Voice delivery remains unconfirmed; no automatic retry.".into()),
            )
        }
    }
    pub(super) fn voice_native_update(&mut self, v: &Value) {
        let denied = |k: Key, c: Option<&Value>| match kind(v) {
            "updateChatPermissions" => {
                number(&v["chat_id"]) == k.chat && v["permissions"]["can_send_voice_notes"] != true
            }
            "updateChatBlockList" => {
                number(&v["chat_id"]) == k.chat
                    && !v["block_list"].is_null()
                    && kind(&v["block_list"]) != "blockListStories"
            }
            "updateChatHasProtectedContent" => {
                number(&v["chat_id"]) == k.chat && v["has_protected_content"] != false
            }
            "updateNewChat" => {
                number(&v["chat"]["id"]) == k.chat
                    && !self.access.voice_fresh_chat(k.chat, k.target, &v["chat"])
            }
            "updateUserFullInfo" => {
                matches!(k.target,VoiceTarget::User(i) if i==number(&v["user_id"]))
                    && (v["user_full_info"]["has_restricted_voice_and_video_note_messages"]
                        != false
                        || kind(&v["user_full_info"]["block_list"]) == "blockListMain"
                        || number(&v["user_full_info"]["outgoing_paid_message_star_count"]) > 0)
            }
            "updateBasicGroup" => {
                matches!(k.target,VoiceTarget::Basic(i) if i==number(&v["basic_group"]["id"]))
                    && c.is_some_and(|c| {
                        !self
                            .access
                            .voice_fresh_group(k.chat, k.target, &v["basic_group"], c)
                    })
            }
            "updateSupergroup" => {
                matches!(k.target,VoiceTarget::Super(i) if i==number(&v["supergroup"]["id"]))
                    && c.is_some_and(|c| {
                        !self
                            .access
                            .voice_fresh_group(k.chat, k.target, &v["supergroup"], c)
                    })
            }
            "updateOption" => {
                v["name"] == "my_id"
                    && matches!(k.target,VoiceTarget::Saved(i) if i!=number(&v["value"]["value"]))
            }
            _ => false,
        };
        // A permission update for a matching target also cancels a queued send
        // if its fresh check predates the update; already dispatched sends keep ownership.
        let revoke = self
            .voice_record
            .review
            .as_ref()
            .is_some_and(|r| denied(r.key, r.chat.as_ref()));
        let affected:Vec<_>=self.voice_record.uploads.values().filter(|u|match kind(v){"updateChatPermissions"|"updateChatBlockList"|"updateChatHasProtectedContent"=>number(&v["chat_id"])==u.key.chat,"updateNewChat"=>number(&v["chat"]["id"])==u.key.chat,"updateUserFullInfo"=>matches!(u.key.target,VoiceTarget::User(i) if i==number(&v["user_id"])),"updateBasicGroup"=>matches!(u.key.target,VoiceTarget::Basic(i) if i==number(&v["basic_group"]["id"])),"updateSupergroup"=>matches!(u.key.target,VoiceTarget::Super(i) if i==number(&v["supergroup"]["id"])),_=>false}).map(|u|u.key).collect();
        if revoke {
            self.fail_voice_review("Voice messaging permission changed.")
        }
        for q in
            self.take_queued_requests(|q| matches!(q,Request::VoiceSend(k) if affected.contains(k)))
        {
            if let Request::VoiceSend(k) = q {
                self.voice_record.uploads.remove(&k.chat);
                self.voice_result(
                    k,
                    Err("Voice permission changed before native dispatch.".into()),
                )
            }
        }
    }
}
