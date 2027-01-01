//! Explicit advanced text delivery in a verified ordinary conversation.
//! TDLib silently sends a date within ten seconds immediately. Use its own
//! clock, a larger safety margin, and recheck the still-queued request at the
//! actual transport boundary. An accepted schedule is not recipient delivery.
use super::{Request, State, actions::text_input, error, kind, number, preview};
#[path = "schedule_edit.rs"]
pub(super) mod edit;
#[path = "quote_flow.rs"]
pub(super) mod quote_flow;
use crate::{
    Event, ScheduledList, ScheduledMessage, ScheduledStatus, ScheduledWhen, TextDeliveryLimits,
    TextDeliveryMode as Mode, TextDeliveryOutcome as Outcome, TextSpan,
    access::{DeliveryChatProof, DeliveryTarget},
    formatting::validate_draft,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

const MIN_LEAD: i64 = 120;
const MAX_LEAD: i64 = 367 * 86400;
const MAX_SENDS: usize = 4;
const MAX_EARLY: usize = 32;
const MAX_LIST: usize = 256;
const MAX_ID: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    chat: i64,
    generation: u64,
    token: u64,
    view_generation: u64,
    quote_target: Option<(i64, u64)>,
    target: DeliveryTarget,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ListKey {
    chat: i64,
    generation: u64,
    view_generation: u64,
    target: DeliveryTarget,
}
struct Clock {
    unix: i64,
    observed: Instant,
    uncertainty: i64,
}
impl Clock {
    fn native(raw: &Value, requested: Option<Instant>) -> Option<Self> {
        if kind(raw) != "optionValueInteger" {
            return None;
        }
        let unix = raw["value"]
            .as_i64()
            .or_else(|| raw["value"].as_str()?.parse().ok())?;
        if !(1..=i32::MAX as i64).contains(&unix) {
            return None;
        }
        let now = Instant::now();
        let uncertainty = requested.map_or(0, |at| {
            (i64::try_from(now.saturating_duration_since(at).as_secs()).unwrap_or(i64::MAX))
                .saturating_add(1)
        });
        Some(Self {
            unix,
            observed: now,
            uncertainty,
        })
    }
    fn upper_now(&self) -> i64 {
        self.unix
            .saturating_add(self.uncertainty)
            .saturating_add(i64::try_from(self.observed.elapsed().as_secs()).unwrap_or(i64::MAX))
            .saturating_add(1)
    }
    fn bounds(&self) -> Option<(i64, i64)> {
        let earliest = self.upper_now().saturating_add(MIN_LEAD);
        let latest = self.unix.saturating_add(MAX_LEAD).min(i32::MAX as i64);
        (earliest <= latest).then_some((earliest, latest))
    }
    fn permits(&self, date: i64) -> bool {
        self.bounds()
            .is_some_and(|(min, max)| (min..=max).contains(&date))
    }
}
enum Stage {
    Limits,
    QuoteReady,
    Ready {
        limits: TextDeliveryLimits,
    },
    Confirm {
        expected: String,
        content: Value,
        mode: Mode,
        proof: Option<DeliveryChatProof>,
    },
}
struct Review {
    quote: Option<quote_flow::Quote>,
    key: Key,
    stage: Stage,
}
enum Delivery {
    Wire {
        early: HashMap<i64, Outcome>,
        uncertain: bool,
    },
    Pending {
        id: i64,
    },
    Unknown {
        id: Option<i64>,
    },
}
struct Submission {
    quote: Option<quote_flow::Quote>,
    key: Key,
    owner: Option<i64>,
    native_dispatched: bool,
    expected: String,
    mode: Mode,
    delivery: Delivery,
}

#[derive(Default)]
pub(super) struct Deliveries {
    latest_quote: u64,
    latest: u64,
    review: Option<Review>,
    sends: HashMap<i64, Submission>,
    clock: Option<Clock>,
    clock_epoch: u64,
    latest_list: u64,
    list: Option<ListKey>,
    edit: edit::Editing,
}

impl Deliveries {
    pub(super) fn switch_busy(&self) -> bool {
        !self.sends.is_empty()
            || self.review.is_some()
            || self.edit.active()
            || self.edit.has_native_write()
    }

    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.review.is_some()
            || self.list.is_some()
            || self.sends.contains_key(&chat)
            || self.edit.blocks_typing(chat)
    }
    pub(super) fn export_scope_blocked(&self) -> bool {
        self.review.is_some() || self.list.is_some() || self.edit.active()
    }
    fn blocks_person(&self, user: i64) -> bool {
        self.review.is_some() || self.list.is_some() || self.edit.blocks_person(user) || self.sends.values().any(|s|
            matches!(s.key.target, DeliveryTarget::User(i) | DeliveryTarget::Saved(i) if i == user))
    }
}

fn valid_id(i: i64) -> bool {
    i > 0 && i.unsigned_abs() <= MAX_ID
}
fn scheduled_date(mode: Mode) -> Option<i64> {
    if let Mode::Scheduled { send_date, .. } = mode {
        Some(send_date)
    } else {
        None
    }
}
fn schedule_matches(mode: Mode, v: &Value) -> bool {
    match mode {
        Mode::Regular | Mode::Silent => v["scheduling_state"].is_null(),
        Mode::Scheduled { send_date, .. } => {
            let state = &v["scheduling_state"];
            kind(state) == "messageSchedulingStateSendAtDate"
                && state["send_date"].as_i64() == Some(send_date)
                && state["repeat_period"].as_i64() == Some(0)
        }
    }
}
fn body(k: Key, content: Value, mode: Mode) -> Value {
    let (silent, scheduling) = match mode {
        Mode::Regular => (false, Value::Null),
        Mode::Silent => (true, Value::Null),
        Mode::Scheduled { send_date, silent } => (
            silent,
            json!({"@type":"messageSchedulingStateSendAtDate","send_date":send_date,"repeat_period":0}),
        ),
    };
    json!({"@type":"sendMessage","chat_id":k.chat,"topic_id":null,"reply_to":null,"reply_markup":null,
        "options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":silent,
            "from_background":false,"protect_content":false,"allow_paid_broadcast":false,"paid_message_star_count":0,
            "update_order_of_installed_sticker_sets":false,"scheduling_state":scheduling,"effect_id":"0",
            "sending_id":k.token as i32,"only_preview":false},
        "input_message_content":content})
}
fn message_matches(s: &Submission, v: &Value) -> bool {
    s.quote
        .as_ref()
        .is_none_or(|q| s.native_dispatched && q.matches_reply(s.key, v))
        && kind(v) == "message"
        && number(&v["chat_id"]) == s.key.chat
        && valid_id(number(&v["id"]))
        && v["is_outgoing"] == true
        && v["topic_id"].is_null()
        && kind(&v["content"]) == "messageText"
        && v["content"]["text"]["text"].as_str() == Some(&s.expected)
}
fn accepted(s: &Submission, v: &Value) -> Outcome {
    match s.mode {
        Mode::Scheduled { send_date, .. } => Outcome::Scheduled {
            message_id: number(&v["id"]),
            send_date,
        },
        _ => Outcome::Sent,
    }
}
// A direct correlated response without sending_state is terminal only when
// its ID is TDLib's native server class. Scheduled server IDs have low
// three bits 100; an ordinary server ID has the low 20 bits zero.
fn server_id(mode: Mode, id: i64) -> bool {
    valid_id(id)
        && match mode {
            Mode::Scheduled { .. } => id & 7 == 4,
            _ => id & ((1 << 20) - 1) == 0,
        }
}
fn list_message(chat: i64, v: &Value) -> Option<ScheduledMessage> {
    if kind(v) != "message"
        || number(&v["chat_id"]) != chat
        || !valid_id(number(&v["id"]))
        || !v["topic_id"].is_null()
        || v["is_outgoing"] != true
    {
        return None;
    }
    let state = v.get("scheduling_state")?;
    if state.is_null() {
        return None;
    }
    let when = match kind(state) {
        "messageSchedulingStateSendAtDate" => {
            let send_date = state["send_date"]
                .as_i64()
                .filter(|n| (1..=i32::MAX as i64).contains(n))?;
            let repeat_period = i32::try_from(state["repeat_period"].as_i64()?)
                .ok()
                .filter(|n| *n >= 0)?;
            ScheduledWhen::AtDate {
                send_date,
                repeat_period,
            }
        }
        "messageSchedulingStateSendWhenOnline" => ScheduledWhen::WhenOnline,
        "messageSchedulingStateSendWhenVideoProcessed" => {
            let send_date = state["send_date"]
                .as_i64()
                .filter(|n| (0..=i32::MAX as i64).contains(n))?;
            ScheduledWhen::VideoProcessing { send_date }
        }
        _ => ScheduledWhen::Unknown,
    };
    let status = match kind(&v["sending_state"]) {
        "" if v["sending_state"].is_null() => ScheduledStatus::Scheduled,
        "messageSendingStatePending" => ScheduledStatus::Pending,
        "messageSendingStateFailed" => ScheduledStatus::Failed,
        _ => ScheduledStatus::Unknown,
    };
    // Use existing spoiler-aware preview projection, never chat raw text or
    // local paths. Limit each row to a short human-readable summary.
    let label = preview(v);
    let mut p: String = label.chars().take(160).collect();
    if label.chars().count() > 160 {
        p.push('…');
    }
    Some(ScheduledMessage {
        message_id: number(&v["id"]),
        preview: p,
        when,
        status,
        may_edit_time: false,
        may_remove: false,
    })
}

impl State {
    pub(super) fn advanced_text_blocks_person(&self, user: i64) -> bool {
        self.text_delivery.blocks_person(user)
    }
    fn delivery_context_allowed(&self) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && !self.search.global_active()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.video_upload.active()
            && !self.album_upload.active()
            && !self.stickers.active()
            && !self.contact_cards.active()
            && !self.locations.active_review()
            && !self.cache_removal.active_review()
            && !self.settings.export_scope_blocked()
            && !self.text_edit.active()
            && !self.contacts.export_scope_blocked()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
    }
    fn delivery_current(&self, k: Key) -> bool {
        self.delivery_context_allowed()
            && self.view.chat == k.chat
            && self.view.generation == k.view_generation
            && self.access.delivery_target(k.chat) == Some(k.target)
            && self.quote_current(k)
    }
    pub(super) fn schedule_edit_native_write_pending(&self) -> bool {
        self.text_delivery.edit.has_native_write()
    }
    pub(super) fn advanced_text_busy(&self, chat: i64) -> bool {
        self.text_delivery.sends.contains_key(&chat)
            || self.text_delivery.edit.busy(chat)
            || self.text_delivery.review.as_ref().is_some_and(|r| {
                r.key.chat == chat
                    && (r.quote.is_some() || matches!(r.stage, Stage::Confirm { .. }))
            })
    }
    fn text_ready(&mut self, k: Key, result: Result<TextDeliveryLimits, String>) {
        self.events.push_back(Event::TextDeliveryReady {
            chat_id: k.chat,
            generation: k.generation,
            result,
        });
    }
    fn text_result(&mut self, k: Key, outcome: Outcome) {
        if let Some(target) = k.quote_id() {
            self.events
                .push_back(Event::Quote(crate::quote::Event::Result {
                    target,
                    outcome,
                }));
            return;
        }
        self.events.push_back(Event::TextDeliveryResult {
            chat_id: k.chat,
            generation: k.generation,
            token: k.token,
            outcome,
        });
    }
    fn finish_send(&mut self, k: Key, outcome: Outcome) {
        if self
            .text_delivery
            .sends
            .get(&k.chat)
            .is_some_and(|s| s.key == k)
        {
            let sent = self.text_delivery.sends.remove(&k.chat).unwrap();
            if let Some(q) = sent.quote.as_ref() {
                q.permit.revoke();
            }
            if let Outcome::Scheduled {
                message_id,
                send_date,
            } = &outcome
                && let Some(owner) = sent
                    .owner
                    .filter(|id| self.access.known_own_user() == Some(*id))
                && sent.native_dispatched
                && self.auth == crate::AuthStage::Ready
                && !self.account.signing_out()
                && !self.profile_identity_blocked()
            {
                self.text_delivery.edit.remember(
                    k.chat,
                    *message_id,
                    *send_date,
                    owner,
                    k.target,
                    sent.expected,
                );
            }
            self.text_result(k, outcome);
        }
    }
    fn unknown_send(&mut self, k: Key, id: Option<i64>, reason: &str) {
        if let Some(s) = self
            .text_delivery
            .sends
            .get_mut(&k.chat)
            .filter(|s| s.key == k)
        {
            if matches!(s.delivery, Delivery::Unknown { .. }) {
                return;
            }
            s.delivery = Delivery::Unknown { id };
            if let Some(q) = s.quote.as_ref() {
                q.permit.revoke();
            }
            self.text_result(k, Outcome::Unverified(reason.into()));
        }
    }
    fn reject_text_review(&mut self, k: Key, reason: impl Into<String>) {
        if !self
            .text_delivery
            .review
            .as_ref()
            .is_some_and(|r| r.key == k)
        {
            return;
        }
        let r = self.text_delivery.review.take().unwrap();
        if let Some(q) = r.quote.as_ref() {
            q.permit.revoke();
            self.take_queued_requests(|req|matches!(req,
                Request::QuoteRead(key,..)|Request::AdvancedTextChat(key)|Request::AdvancedTextTarget(key)|Request::AdvancedTextPrivate(key) if *key==k));
        }
        let reason = reason.into();
        if k.quote_target.is_none() && matches!(r.stage, Stage::Limits) {
            self.text_ready(k, Err(reason));
        } else {
            self.text_result(k, Outcome::Rejected(reason));
        }
    }
    fn cancel_review(&mut self, reason: &str) {
        if let Some(k) = self.text_delivery.review.as_ref().map(|r| r.key) {
            self.reject_text_review(k, reason);
        }
    }
    fn cancel_queued_delivery(&mut self, matching: impl Fn(&Key) -> bool, reason: &str) {
        // A duplicated raw queue entry must not cause a physically drained
        // quote/scheduled submission's real native response owner to vanish.
        let claimed: Vec<_> = self
            .text_delivery
            .sends
            .values()
            .filter(|s| s.native_dispatched)
            .map(|s| s.key)
            .collect();
        for req in self.take_queued_requests(
            |q| matches!(q,Request::AdvancedTextSend(k)if matching(k)&&!claimed.contains(k)),
        ) {
            if let Request::AdvancedTextSend(k) = req {
                self.finish_send(k, Outcome::Rejected(reason.into()));
            }
        }
    }
    pub(super) fn cancel_text_delivery_scope(&mut self, reason: &str) {
        self.cancel_review(reason);
        self.cancel_queued_delivery(|_| true, reason);
        self.cancel_edit_scope(reason);
        if let Some(k) = self.text_delivery.list.take() {
            self.scheduled_list_event(k, Err("The scheduled-message scope changed.".into()));
        }
    }
    pub(super) fn cancel_text_delivery(&mut self, chat: i64, generation: u64) {
        let reason = "Text delivery was canceled before native submission.";
        if let Some(k) = self
            .text_delivery
            .review
            .as_ref()
            .map(|r| r.key)
            .filter(|k| k.quote_target.is_none() && k.chat == chat && k.generation == generation)
        {
            self.reject_text_review(k, reason);
        }
        self.cancel_queued_delivery(
            |k| k.quote_target.is_none() && k.chat == chat && k.generation == generation,
            reason,
        );
    }
    pub(super) fn text_delivery_rights_changed(&mut self) {
        let reason = "The conversation or free text-sending permission changed before submission.";
        if self
            .text_delivery
            .review
            .as_ref()
            .is_some_and(|r| !self.delivery_current(r.key))
        {
            self.cancel_review(reason);
        }
        let invalid: HashSet<_> = self
            .text_delivery
            .sends
            .values()
            .filter(|s| !self.delivery_current(s.key))
            .map(|s| s.key.token)
            .collect();
        self.cancel_queued_delivery(|k| invalid.contains(&k.token), reason);
        if let Some(k) = self
            .text_delivery
            .list
            .filter(|k| !self.scheduled_list_current(*k))
        {
            self.text_delivery.list = None;
            self.scheduled_list_event(k, Err("The scheduled-message scope changed.".into()));
        }
        self.recheck_schedule_edit_scope();
    }
    pub(super) fn text_clock_update(&mut self, v: &Value) {
        self.text_delivery.clock_epoch = self.text_delivery.clock_epoch.saturating_add(1);
        self.text_delivery.clock = Clock::native(v, None);
        self.validate_queued_text_deliveries();
        self.validate_queued_schedule_edits();
    }
    pub(crate) fn validate_queued_text_deliveries(&mut self) {
        let invalid: HashSet<_> = self
            .text_delivery
            .sends
            .values()
            .filter(|s| {
                !self.delivery_current(s.key)
                    || scheduled_date(s.mode).is_some_and(|date| {
                        !self
                            .text_delivery
                            .clock
                            .as_ref()
                            .is_some_and(|clock| clock.permits(date))
                    })
            })
            .map(|s| s.key.token)
            .collect();
        self.cancel_queued_delivery(|k|invalid.contains(&k.token),
            "The destination or safe native schedule window changed before dispatch. Nothing was sent.");
    }
    fn request_clock(&mut self, k: Key, final_check: bool) {
        self.request(
            Request::AdvancedTextClock {
                key: k,
                epoch: self.text_delivery.clock_epoch,
                started: Instant::now(),
                final_check,
            },
            json!({"@type":"getOption","name":"unix_time"}),
        );
    }
    pub(super) fn request_text_delivery(&mut self, chat: i64, generation: u64) {
        if self
            .text_delivery
            .review
            .as_ref()
            .is_some_and(|r| r.key.chat == chat && r.key.generation == generation)
        {
            return;
        }
        let Some(target) = self.access.delivery_target(chat) else {
            self.events.push_back(Event::TextDeliveryReady {
                chat_id: chat,
                generation,
                result: Err(
                    "This free ordinary text destination is unavailable or unverified.".into(),
                ),
            });
            return;
        };
        let mut k = Key {
            chat,
            generation,
            quote_target: None,
            token: 0,
            view_generation: self.view.generation,
            target,
        };
        if generation == 0
            || generation <= self.text_delivery.latest
            || !valid_chat(chat)
            || !self.delivery_current(k)
            || self.send_busy(chat)
            || self
                .text_delivery
                .review
                .as_ref()
                .is_some_and(|r| r.quote.is_some())
            || self.text_delivery.edit.active()
            || self.text_delivery.sends.len() >= MAX_SENDS
        {
            return self.text_ready(
                k,
                Err(
                    "The text delivery review is stale or another message awaits confirmation."
                        .into(),
                ),
            );
        }
        self.text_delivery.latest = generation;
        self.cancel_review("A newer ordinary text delivery review was opened.");
        self.next += 1;
        if self.next > i32::MAX as u64 {
            return self.text_ready(k, Err("Reconnect before another reviewed send.".into()));
        }
        k.token = self.next;
        self.text_delivery.review = Some(Review {
            quote: None,
            key: k,
            stage: Stage::Limits,
        });
        self.request_clock(k, false);
    }
    pub(super) fn text_clock_reply(
        &mut self,
        k: Key,
        epoch: u64,
        started: Instant,
        final_check: bool,
        v: &Value,
    ) {
        if !self
            .text_delivery
            .review
            .as_ref()
            .is_some_and(|r| r.key == k)
        {
            return;
        }
        if !self.delivery_current(k) {
            return self.reject_text_review(k, "The reviewed conversation changed.");
        }
        let Some(clock) = Clock::native(v, Some(started)) else {
            return self.reject_text_review(k, "Telegram's native time could not be verified.");
        };
        if self.text_delivery.clock_epoch == epoch {
            self.text_delivery.clock = Some(clock);
        }
        let Some(clock) = self.text_delivery.clock.as_ref() else {
            return self.reject_text_review(k, "Telegram's native time could not be verified.");
        };
        if final_check {
            let Some(mode) = self.checked_mode(k) else {
                return self.reject_text_review(k, "The text review changed.");
            };
            if scheduled_date(mode).is_none_or(|date| clock.permits(date)) {
                self.send_reviewed_text(k);
            } else {
                self.reject_text_review(k,"The requested date is no longer safely within Telegram's scheduling window. Review a new time.");
            }
        } else {
            let Some((earliest, latest)) = clock.bounds() else {
                return self
                    .reject_text_review(k, "Telegram's scheduling date range is unavailable.");
            };
            let limits = TextDeliveryLimits {
                token: k.token,
                native_unix_time: clock.unix,
                earliest_send_at: earliest,
                latest_send_at: latest,
            };
            self.text_delivery.review.as_mut().unwrap().stage = Stage::Ready {
                limits: limits.clone(),
            };
            self.text_ready(k, Ok(limits));
        }
    }
    pub(super) fn send_text_with_options(
        &mut self,
        chat: i64,
        generation: u64,
        token: u64,
        text: String,
        spans: Vec<TextSpan>,
        mode: Mode,
    ) {
        if self
            .text_delivery
            .sends
            .get(&chat)
            .is_some_and(|s| s.key.generation == generation && s.key.token == token)
            || self.text_delivery.review.as_ref().is_some_and(|r| {
                r.key.chat == chat
                    && r.key.generation == generation
                    && r.key.token == token
                    && matches!(r.stage, Stage::Confirm { .. })
            })
        {
            return;
        }
        let Some((k, limits)) = self.text_delivery.review.as_ref().and_then(|r| {
            if r.quote.is_some()
                || r.key.chat != chat
                || r.key.generation != generation
                || r.key.token != token
            {
                return None;
            }
            if let Stage::Ready { limits } = &r.stage {
                Some((r.key, limits.clone()))
            } else {
                None
            }
        }) else {
            self.events.push_back(Event::TextDeliveryResult {
                chat_id: chat,
                generation,
                token,
                outcome: Outcome::Rejected("This delivery review is stale.".into()),
            });
            return;
        };
        if !self.delivery_current(k)
            || self.send_busy(chat)
            || self.text_delivery.sends.len() >= MAX_SENDS
        {
            return self.reject_text_review(k, "The reviewed destination is no longer available.");
        }
        if let Some(date) = scheduled_date(mode)
            && !(limits.earliest_send_at..=limits.latest_send_at).contains(&date)
        {
            return self.reject_text_review(
                k,
                "Select an absolute future date within the reviewed Telegram scheduling range.",
            );
        }
        if let Err(e) = validate_draft(&text, &spans) {
            return self.reject_text_review(k, e);
        }
        let content = match text_input(text.clone(), &spans) {
            Ok(c) => c,
            Err(e) => return self.reject_text_review(k, e),
        };
        self.text_delivery.review.as_mut().unwrap().stage = Stage::Confirm {
            expected: text,
            content,
            mode,
            proof: None,
        };
        self.request(
            Request::AdvancedTextChat(k),
            json!({"@type":"getChat","chat_id":chat}),
        );
    }
    fn checked_mode(&self, k: Key) -> Option<Mode> {
        if !self.delivery_current(k) {
            return None;
        }
        self.text_delivery
            .review
            .as_ref()
            .filter(|r| r.key == k)
            .and_then(|r| {
                if let Stage::Confirm { mode, .. } = &r.stage {
                    Some(*mode)
                } else {
                    None
                }
            })
    }
    pub(super) fn advanced_text_chat(&mut self, k: Key, v: &Value) {
        if k.quote_target.is_some() && v["has_protected_content"] != false {
            return self.reject_text_review(k, "The message is protected.");
        }
        if self.checked_mode(k).is_none() {
            return self.reject_text_review(k, "The reviewed text delivery changed.");
        }
        let Some(proof) = self.access.delivery_fresh_chat(k.chat, k.target, v) else {
            return self.reject_text_review(
                k,
                "Telegram did not verify the reviewed free ordinary chat.",
            );
        };
        if let Stage::Confirm { proof: slot, .. } =
            &mut self.text_delivery.review.as_mut().unwrap().stage
        {
            *slot = Some(proof);
        }
        match k.target {
            DeliveryTarget::Saved(_) => self.advance_text_clock(k),
            DeliveryTarget::User(i) => self.request(
                Request::AdvancedTextTarget(k),
                json!({"@type":"getUser","user_id":i}),
            ),
            DeliveryTarget::Basic(i) => self.request(
                Request::AdvancedTextTarget(k),
                json!({"@type":"getBasicGroup","basic_group_id":i}),
            ),
            DeliveryTarget::Super(i) => self.request(
                Request::AdvancedTextTarget(k),
                json!({"@type":"getSupergroup","supergroup_id":i}),
            ),
        }
    }
    pub(super) fn advanced_text_target(&mut self, k: Key, v: &Value) {
        if self.checked_mode(k).is_none() {
            return self.reject_text_review(k, "The reviewed text delivery changed.");
        }
        if let DeliveryTarget::User(i) = k.target {
            if !self.access.delivery_fresh_user(i, v) {
                return self.reject_text_review(
                    k,
                    "Telegram did not verify the ordinary private recipient.",
                );
            }
            self.request(
                Request::AdvancedTextPrivate(k),
                json!({"@type":"canSendMessageToUser","user_id":i,"only_local":false}),
            );
        } else {
            let proof = self.text_delivery.review.as_ref().and_then(|r| {
                if let Stage::Confirm { proof, .. } = &r.stage {
                    proof.as_ref()
                } else {
                    None
                }
            });
            if !proof.is_some_and(|p| self.access.delivery_fresh_group(k.chat, k.target, v, p)) {
                return self.reject_text_review(
                    k,
                    "Telegram did not verify the group's free writing permission.",
                );
            }
            self.advance_text_clock(k);
        }
    }
    pub(super) fn advanced_text_private(&mut self, k: Key, v: &Value) {
        if self.checked_mode(k).is_some()
            && let DeliveryTarget::User(i) = k.target
        {
            self.access.private_verdict(i, v);
            self.video_rights_changed();
            self.album_rights_changed();
            self.chats_dirty = true;
            if kind(v) == "canSendMessageToUserResultOk" {
                return self.advance_text_clock(k);
            }
        }
        self.reject_text_review(k, "Telegram did not verify a free private recipient.");
    }
    fn advance_text_clock(&mut self, k: Key) {
        match self.checked_mode(k) {
            Some(Mode::Scheduled { .. }) => self.request_clock(k, true),
            Some(_) if k.quote_target.is_some() => self.start_quote_read(k, true),
            Some(_) => self.send_reviewed_text(k),
            None => self.reject_text_review(k, "The text delivery review changed."),
        }
    }
    fn send_reviewed_text(&mut self, k: Key) {
        let Some(mode) = self.checked_mode(k) else {
            return self.reject_text_review(k, "The text review changed.");
        };
        if scheduled_date(mode).is_some_and(|date| {
            !self
                .text_delivery
                .clock
                .as_ref()
                .is_some_and(|c| c.permits(date))
        }) {
            return self.reject_text_review(
                k,
                "The date is no longer safely in the future; nothing was sent.",
            );
        }
        let review = self.text_delivery.review.take().unwrap();
        let Stage::Confirm {
            expected,
            content,
            mode,
            ..
        } = review.stage
        else {
            return;
        };
        let mut request = body(k, content, mode);
        if let Some(q) = &review.quote {
            request["reply_to"] = q.input_reply(k);
        }
        self.text_delivery.sends.insert(
            k.chat,
            Submission {
                quote: review.quote,
                key: k,
                owner: self.access.known_own_user(),
                native_dispatched: false,
                expected,
                mode,
                delivery: Delivery::Wire {
                    early: HashMap::new(),
                    uncertain: false,
                },
            },
        );
        self.request(Request::AdvancedTextSend(k), request);
    }
    /// Provenance for later singleton retiming is granted only to an exact
    /// reviewed single scheduled send at the *actual* transport boundary.
    pub(crate) fn mark_advanced_text_dispatch(&mut self, raw: &Value) {
        let Some(k) = raw["@extra"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .and_then(|tag| self.pending.get(&tag))
            .and_then(|r| match r {
                Request::AdvancedTextSend(k) => Some(*k),
                _ => None,
            })
        else {
            return;
        };
        let Some(s) = self
            .text_delivery
            .sends
            .get_mut(&k.chat)
            .filter(|s| s.key == k)
        else {
            return;
        };
        if s.quote.is_some() {
            s.native_dispatched = true;
            return;
        }
        if !matches!(s.mode, Mode::Scheduled { .. }) {
            return;
        }
        let options = &raw["options"];
        let content = &raw["input_message_content"];
        if kind(raw) == "sendMessage"
            && number(&raw["chat_id"]) == k.chat
            && raw.get("topic_id").is_some_and(Value::is_null)
            && raw.get("reply_to").is_some_and(Value::is_null)
            && options["sending_id"].as_i64() == Some(k.token as i64)
            && options["paid_message_star_count"].as_i64() == Some(0)
            && schedule_matches(s.mode, options)
            && kind(content) == "inputMessageText"
            && content["text"]["text"].as_str() == Some(s.expected.as_str())
        {
            s.native_dispatched = true;
        }
    }
    fn is_queued_delivery(&self, k: Key) -> bool {
        self.requests.iter().any(|v| {
            v["@extra"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .and_then(|tag| self.pending.get(&tag))
                .is_some_and(|q| matches!(q,Request::AdvancedTextSend(key)if *key==k))
        })
    }
    pub(super) fn advanced_text_sent(&mut self, k: Key, v: &Value) {
        let Some(s) = self
            .text_delivery
            .sends
            .get(&k.chat)
            .filter(|s| s.key == k && matches!(s.delivery, Delivery::Wire { .. }))
        else {
            return;
        };
        if s.quote.is_some() && !s.native_dispatched {
            return self.unknown_send(
                k,
                None,
                "Quote reply dispatch was not verified. Do not resend.",
            );
        }
        if kind(v) == "error" {
            if s.quote.is_some() && !quote_error(v) {
                return self.unknown_send(k, None, "Unverified quote error. Do not resend.");
            }
            return self.finish_send(k, Outcome::Rejected(error(v)));
        }
        if !message_matches(s, v) {
            return self.unknown_send(
                k,
                None,
                "Telegram returned an unverified delivery response. Do not resend.",
            );
        }
        let id = number(&v["id"]);
        let mode = s.mode;
        let direct_outcome = accepted(s, v);
        let s = self.text_delivery.sends.get_mut(&k.chat).unwrap();
        let Delivery::Wire { early, uncertain } = &mut s.delivery else {
            return;
        };
        let sending = &v["sending_state"];
        if kind(sending) == "messageSendingStateFailed" && kind(&sending["error"]) == "error" {
            if s.quote.is_some() && !quote_error(&sending["error"]) {
                return self.unknown_send(k, Some(id), "Unverified failed quote. Do not resend.");
            }
            return self.finish_send(k, Outcome::Rejected(error(&sending["error"])));
        }
        if kind(sending) == "messageSendingStatePending"
            && sending["sending_id"].as_i64() == Some(k.token as i64)
        {
            if !schedule_matches(s.mode, v) {
                return self.unknown_send(k,Some(id),"Telegram did not confirm the scheduled delivery mode; the message may send immediately. Do not resend.");
            }
            if *uncertain {
                return self.unknown_send(
                    k,
                    Some(id),
                    "Conflicting early delivery events; await the exact Telegram result.",
                );
            }
            if let Some(outcome) = early.remove(&id) {
                if matches!(outcome, Outcome::Unverified(_)) {
                    return self.unknown_send(
                        k,
                        Some(id),
                        "Telegram did not confirm the requested delivery mode. Do not resend.",
                    );
                }
                return self.finish_send(k, outcome);
            }
            s.delivery = Delivery::Pending { id };
        } else if v["sending_state"].is_null() && server_id(mode, id) && schedule_matches(mode, v) {
            self.finish_send(k, direct_outcome);
        } else {
            self.unknown_send(
                k,
                None,
                "Telegram did not verify the native delivery state. Do not resend.",
            );
        }
    }
    pub(super) fn advanced_text_delivery(
        &mut self,
        update: &Value,
        result: Result<(), String>,
    ) -> bool {
        let m = &update["message"];
        let chat = number(&m["chat_id"]);
        let old = number(&update["old_message_id"]);
        let Some(k) = self.text_delivery.sends.get(&chat).map(|s| s.key) else {
            return false;
        };
        if self.is_queued_delivery(k) {
            return false;
        }
        let s = self.text_delivery.sends.get_mut(&chat).unwrap();
        if s.quote.is_some()
            && !message_matches(s, m)
            && matches!(s.delivery,Delivery::Pending{id}|Delivery::Unknown{id:Some(id)} if id==old)
        {
            self.unknown_send(
                k,
                Some(old),
                "Telegram did not confirm the exact quote reply. Do not resend.",
            );
            return true;
        }
        if !valid_id(old) || !message_matches(s, m) {
            return false;
        }
        let outcome = match result {
            Ok(())
                if m["sending_state"].is_null()
                    && schedule_matches(s.mode, m)
                    && (s.quote.is_none() || server_id(s.mode, number(&m["id"]))) =>
            {
                accepted(s, m)
            }
            Err(e)
                if kind(&update["error"]) == "error"
                    && (s.quote.is_none() || quote_error(&update["error"])) =>
            {
                Outcome::Rejected(e)
            }
            _ => Outcome::Unverified(
                "Telegram did not confirm the requested delivery mode; do not resend.".into(),
            ),
        };
        match &mut s.delivery {
            Delivery::Wire { early, uncertain } => {
                if let Some(previous) = early.get(&old) {
                    if previous != &outcome {
                        *uncertain = true;
                        early.remove(&old);
                    }
                } else if early.len() < MAX_EARLY {
                    early.insert(old, outcome);
                } else {
                    *uncertain = true;
                }
                true
            }
            Delivery::Pending { id } | Delivery::Unknown { id: Some(id) } if *id == old => {
                if matches!(outcome, Outcome::Unverified(_)) {
                    self.unknown_send(k,Some(old),"Telegram returned a different or inconsistent delivery mode. If scheduling was requested, the message may already have been sent immediately. Do not resend.")
                } else {
                    self.finish_send(k, outcome);
                }
                true
            }
            _ => false,
        }
    }
    pub(super) fn advanced_text_deleted(&mut self, chat: i64, id: i64) {
        if let Some(s) = self.text_delivery.sends.get(&chat)
            && matches!(s.delivery,Delivery::Pending{id:known}if known==id)
        {
            self.unknown_send(
                s.key,
                Some(id),
                "Telegram removed the pending message before confirming the requested delivery.",
            );
        }
    }
    fn scheduled_list_current(&self, k: ListKey) -> bool {
        self.delivery_context_allowed()
            && self.view.chat == k.chat
            && self.view.generation == k.view_generation
            && self.access.delivery_target(k.chat) == Some(k.target)
    }
    fn scheduled_list_event(&mut self, k: ListKey, result: Result<ScheduledList, String>) {
        self.events.push_back(Event::ScheduledMessages {
            chat_id: k.chat,
            generation: k.generation,
            result,
        });
    }
    pub(super) fn request_scheduled_messages(&mut self, chat: i64, generation: u64) {
        let Some(target) = self.access.delivery_target(chat) else {
            self.events.push_back(Event::ScheduledMessages {
                chat_id: chat,
                generation,
                result: Err("Scheduled messages are unavailable in this unverified chat.".into()),
            });
            return;
        };
        let k = ListKey {
            chat,
            generation,
            view_generation: self.view.generation,
            target,
        };
        if generation == 0
            || generation <= self.text_delivery.latest_list
            || !self.scheduled_list_current(k)
        {
            return self.scheduled_list_event(
                k,
                Err("The scheduled-message review is stale or unavailable.".into()),
            );
        }
        self.cancel_edit_scope(
            "A new scheduled list was requested before the scheduled action was submitted.",
        );
        self.text_delivery.latest_list = generation;
        self.text_delivery.list = Some(k);
        self.request(
            Request::AdvancedScheduledList(k),
            json!({"@type":"getChatScheduledMessages","chat_id":chat}),
        );
    }
    pub(super) fn scheduled_messages_reply(&mut self, k: ListKey, v: &Value) {
        if self.text_delivery.list != Some(k) {
            return;
        }
        self.text_delivery.list = None;
        if !self.scheduled_list_current(k) {
            return self
                .scheduled_list_event(k, Err("The scheduled-message scope changed.".into()));
        }
        if kind(v) == "error" {
            return self.scheduled_list_event(k, Err(error(v)));
        }
        let Some(rows) = v["messages"].as_array().filter(|_| kind(v) == "messages") else {
            return self.scheduled_list_event(
                k,
                Err("Telegram did not return a scheduled-message list.".into()),
            );
        };
        let mut messages = Vec::new();
        let mut ids = HashSet::new();
        let mut truncated = rows.len() > MAX_LIST;
        for raw in rows.iter().take(MAX_LIST) {
            if raw.is_null() {
                truncated = true;
                continue;
            }
            let Some(m) = list_message(k.chat, raw) else {
                return self.scheduled_list_event(
                    k,
                    Err("Telegram returned an unverified scheduled-message row.".into()),
                );
            };
            if !ids.insert(m.message_id) {
                return self.scheduled_list_event(
                    k,
                    Err("Telegram returned duplicate scheduled-message identities.".into()),
                );
            }
            messages.push(m);
        }
        let removal_complete = !truncated && edit::complete_scheduled_sub_ids(k.chat, v).is_some();
        self.publish_schedule_edit_candidates(k, rows, &mut messages, truncated, removal_complete);
        self.scheduled_list_event(
            k,
            Ok(ScheduledList {
                messages,
                truncated,
            }),
        );
    }
    pub(super) fn finish_text_delivery_session(&mut self) {
        self.cancel_text_delivery_scope("The session closed before text delivery was submitted.");
        let keys: Vec<_> = self
            .text_delivery
            .sends
            .drain()
            .map(|(_, s)| {
                if let Some(q) = s.quote.as_ref() {
                    q.permit.revoke();
                }
                s.key
            })
            .collect();
        for k in keys {
            self.text_result(
                k,
                Outcome::Unverified("The session closed before Telegram verified delivery.".into()),
            );
        }
        self.finish_schedule_edit_session();
        self.text_delivery = Deliveries::default();
    }
}
fn quote_error(v: &Value) -> bool {
    kind(v) == "error"
        && v["code"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .is_some()
        && v["message"].is_string()
}
fn valid_chat(chat: i64) -> bool {
    chat != 0 && chat.unsigned_abs() <= MAX_ID
}

#[cfg(test)]
impl State {
    // Deterministic transport-boundary regression: age only the captured
    // monotonic observation, without changing the operating system clock.
    pub(super) fn age_delivery_clock_for_test(&mut self, seconds: u64) {
        let c = self.text_delivery.clock.as_mut().unwrap();
        c.observed = c
            .observed
            .checked_sub(std::time::Duration::from_secs(seconds))
            .unwrap();
    }
}
