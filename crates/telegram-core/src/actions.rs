//! Server-checked, explicitly initiated operations on a message in the open chat.
use super::{Request, State, error, kind, number};
use crate::{
    Event, MessageAction, TextSpan,
    formatting::{json_entities, validate_draft},
};
use serde_json::{Value, json};

/// Native message identity for a destructive poll-stop review. Candidate
/// metadata is never permission to edit; that comes from getMessageProperties.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct StopSource {
    pub(super) channel_post: bool,
    outgoing: bool,
    sender_chat: bool,
    sender: i64,
    edit_date: i64,
}
impl StopSource {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        if kind(v) != "message"
            || kind(&v["content"]) != "messagePoll"
            || !v.get("topic_id").is_some_and(Value::is_null)
            || !v.get("sending_state").is_some_and(Value::is_null)
            || !v.get("scheduling_state").is_some_and(Value::is_null)
            || v["paid_message_star_count"].as_i64() != Some(0)
            || v["is_paid_star_suggested_post"] != false
            || v["is_paid_gram_suggested_post"] != false
            || crate::media::unavailable_message_reason(v).is_some()
        {
            return None;
        }
        let outgoing = v["is_outgoing"].as_bool()?;
        let channel_post = v["is_channel_post"].as_bool()?;
        if !outgoing && !channel_post {
            return None;
        }
        let sender = &v["sender_id"];
        let (sender_chat, sender) = match kind(sender) {
            "messageSenderUser" => (false, number(&sender["user_id"])),
            "messageSenderChat" => (true, number(&sender["chat_id"])),
            _ => return None,
        };
        if sender == 0 || sender.unsigned_abs() > ((1u64 << 53) - 1) {
            return None;
        }
        let edit_date = v["edit_date"].as_i64().filter(|i| *i >= 0)?;
        Some(Self {
            channel_post,
            outgoing,
            sender_chat,
            sender,
            edit_date,
        })
    }
    pub(super) fn same_sender(&self, other: &Self) -> bool {
        self.channel_post == other.channel_post
            && self.outgoing == other.outgoing
            && self.sender_chat == other.sender_chat
            && self.sender == other.sender
    }
    pub(super) fn with_edit_date(mut self, date: i64) -> Option<Self> {
        if date < 0 {
            return None;
        }
        self.edit_date = date;
        Some(self)
    }
}
#[derive(Clone)]
pub(super) struct ActionContext {
    pub(super) quote_source: Option<crate::quote::Source>,
    pub(super) edit_source: Option<super::text_edit_state::Source>,
    pub(super) forwardable_text: bool,
    pub(super) reaction_candidate: bool,
    pub(super) content_voice_candidate: bool,
    pub(super) content_video_candidate: bool,
    pub(super) reaction_identity: Option<super::reactions::Stamp>,
    pub(super) reactions: Option<super::reactions::ReactionSnapshot>,
    topic: Value,
    pub(super) ordinary_topic: bool,
    pub(super) stop_source: Option<StopSource>,
    pub(super) bot_source: Option<super::bot_keyboard_state::Source>,
    pub(super) read_date_source: Option<super::message_read_date_state::Source>,
    pub(super) channel_post: bool,
    pub(super) ephemeral: bool,
    pub(super) unavailable_reason: Option<&'static str>,
    pub(super) ordinary_media_lifetime: bool,
    pub(super) can_save: bool,
}
impl ActionContext {
    pub(super) fn from_message(v: &Value) -> Self {
        let unavailable = crate::media::unavailable_message_reason(v);
        let mut result = Self {
            quote_source: crate::quote::Source::read(v),
            edit_source: super::text_edit_state::Source::from_message(v),
            reaction_candidate: super::reactions::eligible_message(v),
            // Exact signed native ordinary, free, non-ephemeral received
            // voice. Signed td/generate/tl_json_converter.cpp omits null
            // custom-object fields. Accept absent/null for these objects
            // only; required native primitive facts remain explicit.
            content_voice_candidate: kind(&v["content"]) == "messageVoiceNote"
                && v["is_outgoing"] == false
                && v["is_channel_post"] == false
                && v["topic_id"].is_null()
                && v["sending_state"].is_null()
                && v["scheduling_state"].is_null()
                && crate::media::ordinary_media_lifetime(v)
                && unavailable.is_none()
                && v["paid_message_star_count"].as_i64() == Some(0)
                && v["is_paid_star_suggested_post"] == false
                && v["is_paid_gram_suggested_post"] == false,
            // Note source is independently checked by the signed media
            // projection: incoming, exact ordinary/free/non-secret data.
            content_video_candidate: kind(&v["content"]) == "messageVideoNote"
                && unavailable.is_none()
                && crate::media::MediaAttachment::from_message(v)
                    .is_some_and(|a| a.video_note().is_some() && a.can_save()),
            reaction_identity: super::reactions::Stamp::from_message(v),
            reactions: super::reactions::ReactionSnapshot::from_message(v),
            forwardable_text: kind(&v["content"]) == "messageText"
                && v["topic_id"].is_null()
                && unavailable.is_none()
                && number(&v["paid_message_star_count"]) == 0
                && v["is_paid_star_suggested_post"] != true
                && v["is_paid_gram_suggested_post"] != true,
            topic: v["topic_id"].clone(),
            ordinary_topic: v.get("topic_id").is_some_and(Value::is_null),
            stop_source: StopSource::from_message(v),
            read_date_source: super::message_read_date_state::Source::from_message(v),
            bot_source: super::bot_keyboard_state::Source::from_message(v),
            channel_post: v["is_channel_post"] == true,
            ephemeral: unavailable.is_some(),
            unavailable_reason: unavailable,
            ordinary_media_lifetime: crate::media::ordinary_media_lifetime(v),
            can_save: v["can_be_saved"] == true,
        };
        if let Some(reason) = unavailable {
            result.restrict_lifetime(reason);
        }
        result
    }
    pub(super) fn restrict_lifetime(&mut self, reason: &'static str) {
        self.ephemeral = true;
        self.unavailable_reason = Some(reason);
        self.ordinary_media_lifetime = false;
        self.can_save = false;
        self.quote_source = None;
        self.edit_source = None;
        self.forwardable_text = false;
        self.reaction_candidate = false;
        self.content_voice_candidate = false;
        self.content_video_candidate = false;
        self.reaction_identity = None;
        self.reactions = None;
        self.stop_source = None;
        self.read_date_source = None;
        self.bot_source = None;
    }
}
pub(super) enum Intent {
    Read,
    Reply(String, Vec<TextSpan>),
    Delete { revoke: bool },
}
impl Intent {
    fn action(&self) -> Option<MessageAction> {
        match self {
            Self::Delete { .. } => Some(MessageAction::Delete),
            _ => None,
        }
    }
}

pub(super) fn text_input(text: String, spans: &[TextSpan]) -> Result<Value, &'static str> {
    let entities = json_entities(&text, spans)?;
    Ok(
        json!({"@type":"inputMessageText","text":{"@type":"formattedText","text":text,"entities":entities},"link_preview_options":{"@type":"linkPreviewOptions","is_disabled":true},"clear_draft":false}),
    )
}
impl State {
    pub(super) fn send_text(
        &mut self,
        i: i64,
        text: String,
        spans: Vec<TextSpan>,
        reply: Option<(i64, Value)>,
    ) {
        let problem = if !self.ready_for_actions() || self.view.chat != i || i == 0 {
            Some("Open the chat before sending.")
        } else if self.access.can_send(i) != Some(true) {
            Some("Text sending is unavailable or unverified here.")
        } else if self.send_busy(i) {
            Some("Another message is awaiting confirmation.")
        } else {
            validate_draft(&text, &spans).err()
        };
        if let Some(reason) = problem {
            self.outcome(i, Err(reason.into()));
            return;
        }
        let content = match text_input(text, &spans) {
            Ok(v) => v,
            Err(e) => return self.outcome(i, Err(e.into())),
        };
        let mut v = json!({"@type":"sendMessage","chat_id":i,"input_message_content":content});
        if let Some((id, topic)) = reply {
            v["reply_to"] = json!({"@type":"inputMessageReplyToMessage","message_id":id});
            if !topic.is_null() {
                v["topic_id"] = topic
            }
        }
        self.request(Request::Send(i), v)
    }
    fn rejected(&mut self, i: i64, id: i64, intent: &Intent, reason: String) {
        let e = match intent {
            Intent::Read => Event::ActionsFailed {
                chat_id: i,
                message_id: id,
                reason,
            },
            Intent::Reply(_, _) => Event::SendFailed { chat_id: i, reason },
            _ => Event::ActionResult {
                chat_id: i,
                message_id: id,
                action: intent.action().unwrap(),
                result: Err(reason),
            },
        };
        self.events.push_back(e)
    }
    fn selected(&self, id: i64) -> bool {
        self.view
            .selection
            .as_ref()
            .is_some_and(|(picked, _)| *picked == id)
    }
    fn checked_target(&self, i: i64, id: i64) -> bool {
        self.ready_for_actions()
            && !self.group_info_open()
            && self.view.chat == i
            && i != 0
            && id > 0
            && self.view.rows.contains_key(&id)
    }
    pub(super) fn actions(&mut self, i: i64, id: i64, intent: Intent) {
        if !self.checked_target(i, id) {
            return self.rejected(
                i,
                id,
                &intent,
                "This message is no longer in the open conversation.".into(),
            );
        }
        if matches!(intent, Intent::Read) {
            self.cancel_active_forward("The message selection changed.");
            self.cancel_active_reactions("The message selection changed.");
            self.view.selection_epoch += 1;
            self.view.selection = Some((id, self.view.rows[&id].text.clone()));
        } else {
            if self.text_edit.busy(i) {
                return self.rejected(
                    i,
                    id,
                    &intent,
                    "Another text edit is awaiting confirmation.".into(),
                );
            }
            if !self.selected(id) {
                return self.rejected(
                    i,
                    id,
                    &intent,
                    "Select the message again before changing it.".into(),
                );
            }
            let invalid = match &intent {
                Intent::Reply(t, spans) => validate_draft(t, spans).err(),
                _ => None,
            };
            if let Some(reason) = invalid {
                return self.rejected(i, id, &intent, reason.into());
            }
            if self.pending.values().any(|q|matches!(q,Request::Mutation{i:chat,id:target,..}if (*chat,*target)==(i,id))
                ||matches!(q,Request::Properties{i:chat,id:target,intent:other,..} if (*chat,*target)==(i,id)&&!matches!(other,Intent::Read))){
                return self.rejected(i,id,&intent,"Another action is already pending for this message.".into())
            }
        }
        self.request(
            Request::Properties {
                i,
                id,
                g: self.view.generation,
                selection: self.view.selection_epoch,
                intent,
            },
            json!({"@type":"getMessageProperties","chat_id":i,"message_id":id}),
        );
    }
    pub(super) fn properties(
        &mut self,
        i: i64,
        id: i64,
        g: u64,
        selection: u64,
        intent: Intent,
        v: &Value,
    ) {
        if self.view.generation != g
            || self.view.selection_epoch != selection
            || !self.checked_target(i, id)
            || !self.selected(id)
        {
            if matches!(intent, Intent::Read) {
                return;
            }
            return self.rejected(
                i,
                id,
                &intent,
                "The selected conversation or message changed.".into(),
            );
        }
        if kind(v) != "messageProperties" {
            return self.rejected(
                i,
                id,
                &intent,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected message permissions response.".into()
                },
            );
        }
        let can_read_date = matches!(intent, Intent::Read) && self.offer_read_date(i, id, v);
        let context = self.view.contexts.get(&id);
        if !matches!(intent, Intent::Read) && self.text_edit.busy(i) {
            return self.rejected(
                i,
                id,
                &intent,
                "Another text edit is awaiting confirmation.".into(),
            );
        }
        let can_reply = v["can_be_replied"] == true
            && self.access.can_send(i) == Some(true)
            && context.is_some_and(|c| !c.ephemeral);
        let can_edit = v["can_be_edited"] == true && self.can_offer_text_edit(i, id);
        let can_forward = self.forward_source(i, id) && super::forwarding::allowed_properties(v);
        let can_react = self.can_open_reactions(i, id);
        let can_comments = v["can_get_message_thread"] == true
            && self
                .channel_comment_candidate(crate::thread::ThreadSource {
                    chat_id: i,
                    message_id: id,
                })
                .is_some();
        // Never let a self-only request fall through to TDLib's always-revoke behavior.
        let delete_self =
            v["can_be_deleted_only_for_self"] == true && self.access.local_delete_scope(i);
        let delete_all = v["can_be_deleted_for_all_users"] == true;
        match intent {
            Intent::Read=>self.events.push_back(Event::MessageActions{chat_id:i,message_id:id,can_reply,can_edit,can_forward,can_react,can_comments,can_read_date,delete_self,delete_all}),
            Intent::Reply(text,spans) if can_reply=>self.send_text(i,text,spans,Some((id,context.unwrap().topic.clone()))),
            Intent::Delete{revoke} if if revoke{delete_all}else{delete_self}=>{
                self.request(Request::Mutation{i,id,action:MessageAction::Delete},json!({"@type":"deleteMessages","chat_id":i,"message_ids":[id],"revoke":revoke}))
            }
            other=>self.rejected(i,id,&other,"The message changed or Telegram no longer permits that action.".into()),
        }
    }
    pub(super) fn mutated(&mut self, i: i64, id: i64, action: MessageAction, v: &Value) {
        let result = if kind(v) == "error" {
            Err(error(v))
        } else {
            match action {
                MessageAction::Delete if kind(v) == "ok" => {
                    if self.view.chat == i {
                        self.view.rows.remove(&id);
                        self.view.contexts.remove(&id);
                        if self.view.fetching {
                            self.view.deletes.insert(id);
                        }
                        self.events.push_back(self.view.event());
                    }
                    Ok(())
                }
                _ => Err("Unexpected message operation response from TDLib.".into()),
            }
        };
        self.events.push_back(Event::ActionResult {
            chat_id: i,
            message_id: id,
            action,
            result,
        });
    }
}
