//! One native permission-checked read date owner; no background queries.
use super::{Request, State, kind};
use crate::{
    Event,
    message_read_date::{Command as C, Event as E, Result as R},
    read_receipts::server_message_id,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    user: i64,
    date: i64,
    edit: i64,
    content: &'static str,
}
impl Source {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        if kind(v) != "message"
            || !server_message_id(v["id"].as_i64()?)
            || v["is_outgoing"] != true
            || v["is_channel_post"] != false
            || !v.get("topic_id").is_some_and(Value::is_null)
            || !v.get("sending_state").is_some_and(Value::is_null)
            || !v.get("scheduling_state").is_some_and(Value::is_null)
            || !crate::media::ordinary_media_lifetime(v)
            || crate::media::unavailable_message_reason(v).is_some()
            || v["auto_delete_in"].as_f64() != Some(0.0)
            || v["paid_message_star_count"].as_i64() != Some(0)
            || v["is_paid_star_suggested_post"] != false
            || v["is_paid_gram_suggested_post"] != false
            || !v["import_info"].is_null()
            || !v["guest_bot_caller_id"].is_null()
            || v["sender_business_bot_user_id"].as_i64() != Some(0)
            || kind(&v["sender_id"]) != "messageSenderUser"
        {
            return None;
        }
        let content = match kind(&v["content"]) {
            "messageText" => "messageText",
            "messagePhoto" => "messagePhoto",
            "messageVideo" => "messageVideo",
            "messageDocument" => "messageDocument",
            "messageAudio" => "messageAudio",
            "messageVoiceNote" => "messageVoiceNote",
            "messageVideoNote" => "messageVideoNote",
            "messageSticker" => "messageSticker",
            "messageAnimation" => "messageAnimation",
            "messagePoll" => "messagePoll",
            _ => return None,
        };
        let user = v["sender_id"]["user_id"]
            .as_i64()
            .filter(|n| (1..(1i64 << 53)).contains(n))?;
        let date = v["date"]
            .as_i64()
            .filter(|n| (1..=i64::from(i32::MAX)).contains(n))?;
        let edit = v["edit_date"]
            .as_i64()
            .filter(|n| (0..=i64::from(i32::MAX)).contains(n))?;
        Some(Self {
            user,
            date,
            edit,
            content,
        })
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Scope {
    chat: i64,
    message: i64,
    peer: i64,
    view: u64,
    selection: u64,
    source: Source,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Message,
    Properties,
    Date,
}
impl Step {
    fn method(self) -> &'static str {
        match self {
            Self::Message => "getMessage",
            Self::Properties => "getMessageProperties",
            Self::Date => "getMessageReadDate",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    generation: u64,
    step: Step,
}
struct Lookup {
    scope: Scope,
    generation: u64,
    step: Option<Step>,
    dispatched: bool,
    deadline: Instant,
}
#[derive(Default)]
pub(super) struct ReadDate {
    offer: Option<Scope>,
    lookup: Option<Lookup>,
    latest: u64,
}

impl State {
    pub(super) fn read_date_active(&self) -> bool {
        self.message_read_date.lookup.is_some()
    }
    fn read_date_scope(&self, chat: i64, message: i64) -> Option<Scope> {
        if !self.ready_for_actions()
            || self.profile_identity_blocked()
            || self.view.chat != chat
            || self.view.anchored
            || self.receipt_organization_blocked(chat)
            || !self
                .view
                .selection
                .as_ref()
                .is_some_and(|(id, _)| *id == message)
            || !self
                .view
                .rows
                .get(&message)
                .is_some_and(|m| m.chat_id == chat && m.outgoing && !m.channel_post)
            || self.person_info_open()
            || self.group_info_open()
            || self.bot_action_active()
            || self.schedule_edit_native_write_pending()
            || self.settings.export_scope_blocked()
            || self.contacts.export_scope_blocked()
            || self.search.export_scope_blocked()
            || self.contact_management_busy()
            || self.context_block_busy()
            || self.voice_record.active_work()
            || self.video_upload.active_work()
            || self.album_upload.active_work()
            || self.stickers.active_work()
            || self.jobs.active_transfers()
            || self.text_delivery.export_scope_blocked()
            || self.text_edit.active()
            || self.advanced_text_busy(chat)
            || self.forwarding.export_scope_blocked()
            || self.reactions.export_scope_blocked()
            || self.poll_creation.export_scope_blocked()
            || self.polls.stop_review_active()
        {
            return None;
        }
        let peer = self.access.read_date_peer(chat)?;
        let context = self.view.contexts.get(&message)?;
        if context.ephemeral
            || !context.ordinary_media_lifetime
            || context.unavailable_reason.is_some()
        {
            return None;
        }
        let source = context.read_date_source.clone()?;
        if self.access.known_own_user() != Some(source.user) || source.user == peer {
            return None;
        }
        Some(Scope {
            chat,
            message,
            peer,
            view: self.view.generation,
            selection: self.view.selection_epoch,
            source,
        })
    }
    pub(super) fn offer_read_date(&mut self, chat: i64, message: i64, properties: &Value) -> bool {
        self.message_read_date.offer = (properties["can_get_read_date"] == true)
            .then(|| self.read_date_scope(chat, message))
            .flatten();
        self.message_read_date.offer.is_some()
    }
    fn read_date_event(&mut self, chat: i64, message: i64, generation: u64, result: R) {
        self.events.push_back(Event::MessageReadDate(E {
            chat_id: chat,
            message_id: message,
            generation,
            result,
        }));
    }
    fn discard_read_date_lookup(&mut self, report: bool) {
        let Some(l) = self.message_read_date.lookup.take() else {
            return;
        };
        self.take_queued_requests(
            |r| matches!(r, Request::MessageReadDate(op) if op.generation == l.generation),
        );
        self.events
            .retain(|e| !matches!(e, Event::MessageReadDate(x) if x.generation == l.generation));
        if report {
            self.read_date_event(l.scope.chat, l.scope.message, l.generation, R::Unavailable);
        }
    }
    pub(super) fn close_read_date(&mut self) {
        self.message_read_date.offer = None;
        self.discard_read_date_lookup(false);
    }
    pub(super) fn recheck_read_date(&mut self) {
        if self
            .message_read_date
            .offer
            .as_ref()
            .is_some_and(|s| self.read_date_scope(s.chat, s.message).as_ref() != Some(s))
        {
            self.message_read_date.offer = None;
        }
        if self.message_read_date.lookup.as_ref().is_some_and(|l| {
            self.read_date_scope(l.scope.chat, l.scope.message).as_ref() != Some(&l.scope)
        }) {
            self.discard_read_date_lookup(
                self.ready_for_actions() && !self.profile_identity_blocked(),
            );
        }
    }
    fn request_read_date_step(&mut self, step: Step) {
        let Some(l) = self.message_read_date.lookup.as_mut() else {
            return;
        };
        l.step = Some(step);
        l.dispatched = false;
        let op = Operation {
            generation: l.generation,
            step,
        };
        let raw =
            json!({"@type":step.method(),"chat_id":l.scope.chat,"message_id":l.scope.message});
        self.request(Request::MessageReadDate(op), raw);
    }
    pub(super) fn read_date_command(&mut self, c: C) {
        match c {
            C::Lookup {
                chat_id,
                message_id,
                generation,
            } => {
                if generation == 0 || generation <= self.message_read_date.latest {
                    return;
                }
                self.message_read_date.latest = generation;
                self.discard_read_date_lookup(false);
                self.stop_typing();
                // Selection capability is one-use; reopening the message
                // actions is required before any separately requested lookup.
                let Some(scope) = self.message_read_date.offer.take().filter(|s| {
                    s.chat == chat_id
                        && s.message == message_id
                        && self.read_date_scope(chat_id, message_id).as_ref() == Some(s)
                }) else {
                    self.read_date_event(chat_id, message_id, generation, R::Unavailable);
                    return;
                };
                self.revoke_organization_review();
                self.message_read_date.lookup = Some(Lookup {
                    scope,
                    generation,
                    step: None,
                    dispatched: false,
                    deadline: Instant::now() + Duration::from_secs(20),
                });
                self.request_read_date_step(Step::Message);
            }
            C::Dismiss {
                chat_id,
                message_id,
                generation,
            } => {
                if self.message_read_date.lookup.as_ref().is_some_and(|l| {
                    l.generation == generation
                        && l.scope.chat == chat_id
                        && l.scope.message == message_id
                }) {
                    self.close_read_date();
                }
            }
        }
    }
    fn finish_read_date(&mut self, result: R) {
        let Some(l) = self.message_read_date.lookup.as_mut() else {
            return;
        };
        l.step = None;
        let (chat, message, generation) = (l.scope.chat, l.scope.message, l.generation);
        self.read_date_event(chat, message, generation, result);
    }
    pub(super) fn read_date_reply(&mut self, op: Operation, v: &Value) {
        self.recheck_read_date();
        let Some(l) =
            self.message_read_date.lookup.as_ref().filter(|l| {
                l.generation == op.generation && l.step == Some(op.step) && l.dispatched
            })
        else {
            return;
        };
        if Instant::now() >= l.deadline {
            self.finish_read_date(R::Unavailable);
            return;
        }
        match op.step {
            Step::Message
                if v["chat_id"].as_i64() == Some(l.scope.chat)
                    && v["id"].as_i64() == Some(l.scope.message)
                    && Source::from_message(v).as_ref() == Some(&l.scope.source) =>
            {
                self.request_read_date_step(Step::Properties)
            }
            Step::Properties
                if kind(v) == "messageProperties" && v["can_get_read_date"] == true =>
            {
                self.request_read_date_step(Step::Date)
            }
            Step::Date => {
                let result = match kind(v) {
                    "messageReadDateRead" => v["read_date"]
                        .as_i64()
                        .filter(|date| (l.scope.source.date..=i64::from(i32::MAX)).contains(date))
                        .map(R::Read)
                        .unwrap_or(R::Unavailable),
                    "messageReadDateUnread" => R::Unread,
                    "messageReadDateTooOld" => R::TooOld,
                    "messageReadDateUserPrivacyRestricted" => R::PeerPrivacy,
                    "messageReadDateMyPrivacyRestricted" => R::OwnPrivacy,
                    _ => R::Unavailable,
                };
                self.finish_read_date(result);
            }
            _ => self.finish_read_date(R::Unavailable),
        }
    }
    pub(super) fn allow_read_date_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return kind(raw) != "getMessageReadDate";
        };
        let Some(Request::MessageReadDate(op)) = self.pending.get(&tag) else {
            return kind(raw) != "getMessageReadDate";
        };
        let op = *op;
        self.recheck_read_date();
        let valid = self.message_read_date.lookup.as_ref().is_some_and(|l| {
            l.generation == op.generation
                && l.step == Some(op.step)
                && !l.dispatched
                && now < l.deadline
                && kind(raw) == op.step.method()
                && raw["chat_id"].as_i64() == Some(l.scope.chat)
                && raw["message_id"].as_i64() == Some(l.scope.message)
        });
        if valid {
            self.message_read_date.lookup.as_mut().unwrap().dispatched = true;
        } else if !self.message_read_date.lookup.as_ref().is_some_and(|l| {
            l.generation == op.generation && l.step == Some(op.step) && l.dispatched
        }) {
            // Never consume an actual dispatched request's reply owner on a
            // duplicate detached envelope.
            self.pending.remove(&tag);
        }
        valid
    }
    pub(super) fn tick_read_date(&mut self, now: Instant) {
        if let Some(l) = self
            .message_read_date
            .lookup
            .as_ref()
            .filter(|l| now >= l.deadline)
        {
            if l.step.is_some() {
                self.discard_read_date_lookup(true);
            } else {
                // A lost dismissal never turns a completed lookup into a
                // permanent read/typing suppression. The UI modal itself
                // retains its ordinary viewport guard while it is visible.
                self.message_read_date.lookup = None;
            }
            self.reconcile_receipt_context();
            self.reconcile_content_context();
        }
    }
}
