//! Explicit timing edits and removal of one singleton we sent in this worker.
//! TDLib 1.8.66 uses date-bearing scheduled server IDs, distinct from ordinary
//! and yet-unsent IDs. Never send now, delete a delivered ID, or mutate an
//! unproven forwarded/album/other-device row.
use super::{Clock, DeliveryTarget, ListKey, MAX_LIST, Request, State, kind, number};
use crate::{
    AuthStage, Event, ScheduledRemovalGrant as RemovalGrant, ScheduledRemovalOutcome as Removal,
    ScheduledTimeEditLimits as Limits, ScheduledTimeEditOutcome as Retime,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    time::Instant,
};

const MAX_OWNED: usize = 256;
const MAX_PENDING: usize = 4;
const BASE: i64 = 1 << 30;
const SERVER_MASK: i64 = (1 << 18) - 1;

// MessageId.cpp / ScheduledServerMessageId.h in pinned TDLib 1.8.66.
fn encoded_id(server: i64, date: i64) -> Option<i64> {
    if !(1..=SERVER_MASK).contains(&server) || !(BASE + 1..=i32::MAX as i64).contains(&date) {
        return None;
    }
    let id = ((date - BASE) << 21) | (server << 3) | 4;
    (id > 0 && id <= (1i64 << 51)).then_some(id)
}
fn server_id(id: i64, date: i64) -> Option<i64> {
    let server = (id >> 3) & SERVER_MASK;
    (encoded_id(server, date) == Some(id)).then_some(server)
}
fn scheduled_server_sub_id(id: i64) -> Option<i64> {
    let sub = (id >> 3) & SERVER_MASK;
    (id > 0 && id <= (1i64 << 51) && id & 7 == 4 && sub > 0).then_some(sub)
}
/// The signed GetChatScheduledMessagesRequest passes total_count=-1 to
/// get_messages_object, which replaces it with the actual returned length
/// (after filtering absent native objects). This is a bounded native list
/// projection, not a guarantee of server freshness or recipient delivery.
pub(super) fn complete_scheduled_sub_ids(chat: i64, raw: &Value) -> Option<HashSet<i64>> {
    let rows = raw["messages"].as_array().filter(|rows| {
        kind(raw) == "messages"
            && rows.len() <= MAX_LIST
            && raw["total_count"].as_i64() == i64::try_from(rows.len()).ok()
    })?;
    let mut full_ids = HashSet::new();
    let mut sub_ids = HashSet::new();
    for m in rows {
        let id = m["id"].as_i64()?;
        let state = &m["scheduling_state"];
        let send_date = state["send_date"].as_i64();
        let class = id & 7;
        let actual_state = match kind(state) {
            "messageSchedulingStateSendAtDate" => {
                send_date.is_some_and(|d| (1..=i32::MAX as i64).contains(&d))
                    && state["repeat_period"]
                        .as_i64()
                        .is_some_and(|d| (0..=i32::MAX as i64).contains(&d))
                    && (class != 4 || send_date.and_then(|d| server_id(id, d)).is_some())
            }
            "messageSchedulingStateSendWhenOnline" => true,
            "messageSchedulingStateSendWhenVideoProcessed" => {
                send_date.is_some_and(|d| (0..=i32::MAX as i64).contains(&d))
            }
            _ => false,
        };
        let sender = &m["sender_id"];
        let sender_valid = match kind(sender) {
            "messageSenderUser" => sender["user_id"].as_i64().is_some_and(|i| i > 0),
            "messageSenderChat" => sender["chat_id"].as_i64().is_some_and(|i| i != 0),
            _ => false,
        };
        if kind(m) != "message"
            || m["chat_id"].as_i64() != Some(chat)
            || m["is_outgoing"] != true
            || !m["topic_id"].is_null()
            || m["date"].as_i64() != Some(0)
            || m["edit_date"].as_i64() != Some(0)
            || !sender_valid
            || kind(&m["content"]).is_empty()
            || !(m["sending_state"].is_null()
                || matches!(
                    kind(&m["sending_state"]),
                    "messageSendingStatePending" | "messageSendingStateFailed"
                ))
            || id <= 0
            || id > (1i64 << 51)
            || !matches!(class, 4 | 5 | 6)
            || (class == 4 && scheduled_server_sub_id(id).is_none())
            || !full_ids.insert(id)
            || !actual_state
        {
            return None;
        }
        // A duplicated native sub-ID is ambiguous even across different
        // dates/classes. Don't treat a local/unsent collision as absence of
        // the reviewed server item, or allow a destructive review.
        let sub = (id >> 3) & SERVER_MASK;
        if sub != 0 && !sub_ids.insert(sub) {
            return None;
        }
    }
    Some(sub_ids)
}
fn removal_absent(k: Key, raw: &Value) -> bool {
    complete_scheduled_sub_ids(k.chat, raw).is_some_and(|ids| !ids.contains(&k.server))
}
// TDLib 1.8.66's generated tl_json_converter.cpp omits null custom pointers.
// Use only for the documented nullable fields below, not required primitives
// or required custom objects (sender, content, scheduling state).
fn absent_pointer(v: &Value, field: &str) -> bool {
    v[field].is_null()
}
fn exact_zero(v: &Value, field: &str) -> bool {
    v[field].as_i64() == Some(0)
}
// int64 is a decimal JSON string in the signed native converter.
fn exact_zero64(v: &Value, field: &str) -> bool {
    v[field].as_str() == Some("0")
}
fn canonical_content(content: &Value) -> Option<Value> {
    if kind(content) != "messageText"
        || !absent_pointer(content, "link_preview")
        || (!absent_pointer(content, "link_preview_options")
            && kind(&content["link_preview_options"]) != "linkPreviewOptions")
        || serde_json::to_writer(Bounded(0), content).is_err()
    {
        return None;
    }
    let mut body = content.clone();
    // Equivalent omitted/null documented pointer representations must not
    // produce a false content change. Keep all actual non-null options.
    let fields = body.as_object_mut()?;
    fields.remove("link_preview");
    if absent_pointer(content, "link_preview_options") {
        fields.remove("link_preview_options");
    }
    Some(body)
}
struct Bounded(usize);
impl Write for Bounded {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(b.len())
            .filter(|n| *n <= 65536)
            .ok_or_else(|| io::Error::other("scheduled text too large"))?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Source {
    chat: i64,
    id: i64,
    server: i64,
    date: i64,
    owner: i64,
    sender: Value,
    channel_post: bool,
    content: Value,
}
impl Source {
    fn read(chat: i64, owner: i64, raw: &Value) -> Option<Self> {
        if owner <= 0
            || kind(raw) != "message"
            || number(&raw["chat_id"]) != chat
            || raw["is_outgoing"] != true
            || !absent_pointer(raw, "sending_state")
            || !absent_pointer(raw, "topic_id")
            || raw["date"].as_i64() != Some(0)
            || raw["edit_date"].as_i64() != Some(0)
            || !exact_zero64(raw, "media_album_id")
            || !absent_pointer(raw, "forward_info")
            || !absent_pointer(raw, "import_info")
            || !absent_pointer(raw, "receiver_id")
            || !absent_pointer(raw, "reply_to")
            || !absent_pointer(raw, "reply_markup")
            || !crate::media::ordinary_media_lifetime(raw)
            || !absent_pointer(raw, "suggested_post_info")
            || !absent_pointer(raw, "guest_bot_caller_id")
            || !exact_zero(raw, "via_bot_user_id")
            || !exact_zero(raw, "sender_business_bot_user_id")
            || !exact_zero(raw, "paid_message_star_count")
            || !exact_zero64(raw, "effect_id")
            || raw["is_paid_star_suggested_post"] != false
            || raw["is_paid_gram_suggested_post"] != false
            || raw["auto_delete_in"].as_f64() != Some(0.0)
        {
            return None;
        }
        let state = &raw["scheduling_state"];
        if kind(state) != "messageSchedulingStateSendAtDate"
            || state["repeat_period"].as_i64() != Some(0)
        {
            return None;
        }
        let date = state["send_date"].as_i64()?;
        let id = number(&raw["id"]);
        let server = server_id(id, date)?;
        let sender = &raw["sender_id"];
        let channel_post = raw["is_channel_post"].as_bool()?;
        if !((!channel_post
            && kind(sender) == "messageSenderUser"
            && number(&sender["user_id"]) == owner)
            || (channel_post
                && kind(sender) == "messageSenderChat"
                && number(&sender["chat_id"]) == chat))
        {
            return None;
        }
        let content = &raw["content"];
        let formatted = &content["text"];
        if kind(content) != "messageText"
            || kind(formatted) != "formattedText"
            || !formatted["entities"]
                .as_array()
                .is_some_and(|e| e.len() <= 256)
            || !formatted["text"]
                .as_str()
                .is_some_and(|t| !t.is_empty() && t.len() <= 16384 && !t.contains('\0'))
            || serde_json::to_writer(Bounded(0), sender).is_err()
        {
            return None;
        }
        Some(Self {
            chat,
            id,
            server,
            date,
            owner,
            sender: sender.clone(),
            channel_post,
            content: canonical_content(content)?,
        })
    }
    fn same_message(&self, other: &Self) -> bool {
        self.chat == other.chat
            && self.server == other.server
            && self.owner == other.owner
            && self.sender == other.sender
            && self.channel_post == other.channel_post
            && self.content == other.content
    }
    fn changed_to(&self, other: &Self, new_date: i64) -> bool {
        self.same_message(other)
            && other.date == new_date
            && encoded_id(self.server, new_date) == Some(other.id)
            && other.id != self.id
    }
}
struct Owned {
    id: i64,
    date: i64,
    owner: i64,
    target: DeliveryTarget,
    expected: String,
}
impl Owned {
    fn matches(&self, s: &Source, target: DeliveryTarget) -> bool {
        self.id == s.id
            && self.date == s.date
            && self.owner == s.owner
            && self.target == target
            && s.content["text"]["text"].as_str() == Some(self.expected.as_str())
    }
}
struct Published {
    list: ListKey,
    rows: HashMap<i64, Source>,
    removal_complete: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Retime,
    Remove,
}
#[derive(Clone, Copy)]
enum Action {
    Retime(i64),
    Remove,
}
impl Action {
    fn operation(self) -> Operation {
        match self {
            Self::Retime(_) => Operation::Retime,
            Self::Remove => Operation::Remove,
        }
    }
    fn allowed(self, k: Key, clock: &Clock) -> bool {
        self.operation() == k.operation
            && clock.permits(k.old_date)
            && match self {
                Self::Retime(new) => {
                    new != k.old_date && clock.permits(new) && encoded_id(k.server, new).is_some()
                }
                Self::Remove => server_id(k.message, k.old_date) == Some(k.server),
            }
    }
    fn body(self, k: Key) -> Value {
        match self {
            Self::Retime(new) => json!({"@type":"editMessageSchedulingState","chat_id":k.chat,
                "message_id":k.message,"scheduling_state":{"@type":"messageSchedulingStateSendAtDate","send_date":new,"repeat_period":0}}),
            Self::Remove => json!({"@type":"deleteMessages","chat_id":k.chat,
                "message_ids":[k.message],"revoke":!matches!(k.target,DeliveryTarget::Saved(_))}),
        }
    }
}
enum Outcome {
    Rescheduled { message_id: i64, send_date: i64 },
    AcknowledgedRemoval,
    Rejected(String),
    Unverified(String),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    operation: Operation,
    chat: i64,
    message: i64,
    server: i64,
    old_date: i64,
    owner: i64,
    target: DeliveryTarget,
    view_generation: u64,
    list_generation: u64,
    generation: u64,
    token: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Message {
        final_check: bool,
    },
    Properties {
        final_check: bool,
    },
    Clock {
        final_check: bool,
        epoch: u64,
        started: Instant,
    },
    Wire,
    Readback,
}
enum Phase {
    Check(Step),
    Ready,
    Wire,
    Readback,
    Unknown,
}
struct Plan {
    key: Key,
    source: Source,
    confirmed: Option<Action>,
    phase: Phase,
    dispatched: bool,
    readback_dispatched: bool,
}
impl Plan {
    fn new_date(&self) -> Option<i64> {
        match self.confirmed {
            Some(Action::Retime(date)) => Some(date),
            _ => None,
        }
    }
}
#[derive(Default)]
pub(super) struct Editing {
    latest: u64,
    owned: HashMap<(i64, i64), Owned>,
    published: Option<Published>,
    active: Option<Plan>,
    pending: HashMap<i64, Plan>,
}
impl Editing {
    pub(super) fn active(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn has_native_write(&self) -> bool {
        !self.pending.is_empty() || self.active.as_ref().is_some_and(|p| p.confirmed.is_some())
    }
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.pending.contains_key(&chat)
            || self
                .active
                .as_ref()
                .is_some_and(|p| p.key.chat == chat && p.confirmed.is_some())
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.active() || self.pending.contains_key(&chat)
    }
    pub(super) fn blocks_person(&self, user: i64) -> bool {
        self.active() || self.pending.values().any(|p|matches!(p.key.target,DeliveryTarget::User(i)|DeliveryTarget::Saved(i)if i==user))
    }
    pub(super) fn remember(
        &mut self,
        chat: i64,
        id: i64,
        date: i64,
        owner: i64,
        target: DeliveryTarget,
        expected: String,
    ) {
        let Some(server) = server_id(id, date) else {
            return;
        };
        if owner <= 0 {
            return;
        }
        if self.owned.len() >= MAX_OWNED && !self.owned.contains_key(&(chat, server)) {
            // A full in-memory receipt registry becomes read-only for new rows.
            // Do not evict a still-reviewed operation's ownership.
            return;
        }
        self.owned.insert(
            (chat, server),
            Owned {
                id,
                date,
                owner,
                target,
                expected,
            },
        );
    }
    fn owned_matches(&self, s: &Source, target: DeliveryTarget) -> bool {
        self.owned
            .get(&(s.chat, s.server))
            .is_some_and(|o| o.matches(s, target))
    }
}
impl State {
    pub(super) fn publish_schedule_edit_candidates(
        &mut self,
        list: ListKey,
        raw: &[Value],
        rows: &mut [crate::ScheduledMessage],
        truncated: bool,
        removal_complete: bool,
    ) {
        self.text_delivery.edit.published = None;
        let Some(owner) = self.access.known_own_user() else {
            return;
        };
        if truncated || self.profile_identity_blocked() {
            return;
        }
        let mut duplicates = HashSet::new();
        let mut seen = HashSet::new();
        let mut eligible = HashMap::new();
        for item in raw {
            let date = item["scheduling_state"]["send_date"].as_i64();
            if let Some(server) = date.and_then(|date| server_id(number(&item["id"]), date)) {
                if !seen.insert(server) {
                    duplicates.insert(server);
                }
            }
            let Some(s) = Source::read(list.chat, owner, item) else {
                continue;
            };
            if self.text_delivery.edit.owned_matches(&s, list.target)
                && !self.text_delivery.edit.pending.contains_key(&list.chat)
            {
                eligible.insert(s.id, s);
            }
        }
        eligible.retain(|_, s| !duplicates.contains(&s.server));
        // A complete explicit native list that no longer contains the same
        // receipt retires that provenance. Never retarget an old receipt to a
        // reused server sub-ID; pending edits must first settle exactly.
        if !self.text_delivery.edit.pending.contains_key(&list.chat) {
            let retained: HashSet<_> = eligible.values().map(|s| s.server).collect();
            self.text_delivery
                .edit
                .owned
                .retain(|(chat, server), _| *chat != list.chat || retained.contains(server));
        }
        for row in rows {
            row.may_edit_time = eligible.contains_key(&row.message_id);
            row.may_remove = removal_complete && row.may_edit_time;
        }
        self.text_delivery.edit.published = Some(Published {
            list,
            rows: eligible,
            removal_complete,
        });
    }
    fn schedule_ready_event(
        &mut self,
        operation: Operation,
        chat: i64,
        message: i64,
        generation: u64,
        result: Result<Limits, String>,
    ) {
        let event = match operation {
            Operation::Retime => Event::ScheduledTimeEditReady {
                chat_id: chat,
                message_id: message,
                generation,
                result,
            },
            Operation::Remove => Event::ScheduledRemovalReady {
                chat_id: chat,
                message_id: message,
                generation,
                result: result.map(|l| RemovalGrant {
                    token: l.token,
                    old_send_date: l.old_send_date,
                    native_unix_time: l.native_unix_time,
                }),
            },
        };
        self.events.push_back(event);
    }
    fn edit_ready(&mut self, k: Key, result: Result<Limits, String>) {
        self.schedule_ready_event(k.operation, k.chat, k.message, k.generation, result);
    }
    fn schedule_result_event(
        &mut self,
        operation: Operation,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
        outcome: Outcome,
    ) {
        let event = match operation {
            Operation::Retime => Event::ScheduledTimeEditResult {
                chat_id: chat,
                message_id: message,
                generation,
                token,
                outcome: match outcome {
                    Outcome::Rescheduled {
                        message_id,
                        send_date,
                    } => Retime::Rescheduled {
                        message_id,
                        send_date,
                    },
                    Outcome::Rejected(reason) => Retime::Rejected(reason),
                    Outcome::Unverified(reason) => Retime::Unverified(reason),
                    Outcome::AcknowledgedRemoval => unreachable!("removal result in timing lane"),
                },
            },
            Operation::Remove => Event::ScheduledRemovalResult {
                chat_id: chat,
                message_id: message,
                generation,
                token,
                outcome: match outcome {
                    Outcome::AcknowledgedRemoval => Removal::AcknowledgedRemoval,
                    Outcome::Rejected(reason) => Removal::Rejected(reason),
                    Outcome::Unverified(reason) => Removal::Unverified(reason),
                    Outcome::Rescheduled { .. } => unreachable!("timing result in removal lane"),
                },
            },
        };
        self.events.push_back(event);
    }
    fn edit_result(&mut self, k: Key, outcome: Outcome) {
        self.schedule_result_event(
            k.operation,
            k.chat,
            k.message,
            k.generation,
            k.token,
            outcome,
        );
    }
    fn edit_current(&self, p: &Plan) -> bool {
        let k = p.key;
        self.delivery_context_allowed()
            && !self.search.global_active()
            && !self.voice_record.review_active()
            && !self.voice_record.busy(k.chat)
            && !self.video_upload.busy(k.chat)
            && !self.album_upload.busy(k.chat)
            && !self.stickers.busy(k.chat)
            && self.view.chat == k.chat
            && self.view.generation == k.view_generation
            && self.access.known_own_user() == Some(k.owner)
            && self.access.delivery_target(k.chat) == Some(k.target)
            && self.text_delivery.review.is_none()
            && self.text_delivery.list.is_none()
            && self.text_delivery.edit.owned_matches(&p.source, k.target)
            && self.text_delivery.edit.published.as_ref().is_some_and(|l| {
                l.list.chat == k.chat
                    && l.list.generation == k.list_generation
                    && l.list.view_generation == k.view_generation
                    && (k.operation != Operation::Remove || l.removal_complete)
                    && l.rows.get(&k.message) == Some(&p.source)
            })
    }
    fn edit_reject_active(&mut self, k: Key, reason: impl Into<String>) {
        if !self
            .text_delivery
            .edit
            .active
            .as_ref()
            .is_some_and(|p| p.key == k)
        {
            return;
        }
        let p = self.text_delivery.edit.active.take().unwrap();
        let reason = reason.into();
        if p.confirmed.is_none() && !matches!(p.phase, Phase::Ready) {
            self.edit_ready(k, Err(reason));
        } else {
            self.edit_result(k, Outcome::Rejected(reason));
        }
    }
    pub(crate) fn request_scheduled_time_edit(
        &mut self,
        chat: i64,
        message: i64,
        list_generation: u64,
        generation: u64,
    ) {
        self.request_schedule_mutation(
            Operation::Retime,
            chat,
            message,
            list_generation,
            generation,
        );
    }
    pub(crate) fn request_scheduled_removal(
        &mut self,
        chat: i64,
        message: i64,
        list_generation: u64,
        generation: u64,
    ) {
        self.request_schedule_mutation(
            Operation::Remove,
            chat,
            message,
            list_generation,
            generation,
        );
    }
    fn request_schedule_mutation(
        &mut self,
        operation: Operation,
        chat: i64,
        message: i64,
        list_generation: u64,
        generation: u64,
    ) {
        let fail = |s: &mut Self, reason: &str| {
            s.schedule_ready_event(operation, chat, message, generation, Err(reason.into()))
        };
        let Some((list, source)) = self
            .text_delivery
            .edit
            .published
            .as_ref()
            .filter(|l| {
                l.list.chat == chat
                    && l.list.generation == list_generation
                    && (operation != Operation::Remove || l.removal_complete)
            })
            .and_then(|l| l.rows.get(&message).map(|s| (l.list, s.clone())))
        else {
            return fail(
                self,
                "Only verified singleton text schedules from the current native list and this session can be changed.",
            );
        };
        if generation == 0
            || generation <= self.text_delivery.edit.latest
            || self.send_busy(chat)
            || self.text_delivery.edit.active()
            || self.text_delivery.edit.pending.len() >= MAX_PENDING
        {
            return fail(
                self,
                "This schedule review is stale or another native operation is pending.",
            );
        }
        self.text_delivery.edit.latest = generation;
        self.next += 1;
        let k = Key {
            operation,
            chat,
            message,
            server: source.server,
            old_date: source.date,
            owner: source.owner,
            target: list.target,
            view_generation: list.view_generation,
            list_generation,
            generation,
            token: self.next,
        };
        let p = Plan {
            key: k,
            source,
            confirmed: None,
            phase: Phase::Check(Step::Message { final_check: false }),
            dispatched: false,
            readback_dispatched: false,
        };
        if !self.edit_current(&p) {
            return self.edit_ready(
                k,
                Err("The scheduled message or destination changed.".into()),
            );
        }
        self.text_delivery.edit.active = Some(p);
        self.edit_message_request(k, false);
    }
    fn edit_step(&mut self, k: Key, step: Step, body: Value) {
        if let Some(p) = self
            .text_delivery
            .edit
            .active
            .as_mut()
            .filter(|p| p.key == k)
        {
            p.phase = Phase::Check(step);
            self.request(Request::ScheduleMutation(k, step), body);
        }
    }
    fn edit_message_request(&mut self, k: Key, final_check: bool) {
        self.edit_step(
            k,
            Step::Message { final_check },
            json!({"@type":"getMessage","chat_id":k.chat,"message_id":k.message}),
        );
    }
    pub(crate) fn confirm_scheduled_time_edit(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
        new_date: i64,
    ) {
        self.confirm_schedule_mutation(chat, message, generation, token, Action::Retime(new_date));
    }
    pub(crate) fn confirm_scheduled_removal(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
    ) {
        self.confirm_schedule_mutation(chat, message, generation, token, Action::Remove);
    }
    fn confirm_schedule_mutation(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
        action: Action,
    ) {
        let operation = action.operation();
        if self.text_delivery.edit.pending.get(&chat).is_some_and(|p| {
            p.key.operation == operation
                && p.key.generation == generation
                && p.key.token == token
                && p.key.message == message
        }) {
            return;
        }
        let Some(p) = self.text_delivery.edit.active.as_ref().filter(|p| {
            p.key.operation == operation
                && p.key.chat == chat
                && p.key.message == message
                && p.key.generation == generation
                && p.key.token == token
                && matches!(p.phase, Phase::Ready)
        }) else {
            return self.schedule_result_event(
                operation,
                chat,
                message,
                generation,
                token,
                Outcome::Rejected("This schedule review is stale.".into()),
            );
        };
        let k = p.key;
        if !self.edit_current(p)
            || self.send_busy(chat)
            || !self
                .text_delivery
                .clock
                .as_ref()
                .is_some_and(|c| action.allowed(k, c))
        {
            return self.edit_reject_active(
                k,
                "The reviewed action is no longer within Telegram's safe native schedule window.",
            );
        }
        self.text_delivery.edit.active.as_mut().unwrap().confirmed = Some(action);
        self.edit_message_request(k, true);
    }
    pub(crate) fn schedule_edit_reply(&mut self, k: Key, step: Step, raw: &Value) {
        if step == Step::Wire {
            return self.schedule_edit_wire_reply(k, raw);
        }
        if step == Step::Readback {
            return self.schedule_edit_readback(k, raw);
        }
        let Some(p) = self
            .text_delivery
            .edit
            .active
            .as_ref()
            .filter(|p| p.key == k && matches!(p.phase,Phase::Check(s)if s==step))
        else {
            return;
        };
        if !self.edit_current(p) {
            return self.edit_reject_active(k, "The scheduled message review changed.");
        }
        match step {
            Step::Message { final_check } => {
                if Source::read(k.chat, k.owner, raw).as_ref() != Some(&p.source) {
                    return self.edit_reject_active(
                        k,
                        "Telegram did not return the exact unchanged scheduled text.",
                    );
                }
                self.edit_step(
                    k,
                    Step::Properties { final_check },
                    json!({"@type":"getMessageProperties","chat_id":k.chat,"message_id":k.message}),
                );
            }
            Step::Properties { final_check } => {
                let allowed = kind(raw) == "messageProperties"
                    && match k.operation {
                        Operation::Retime => raw["can_edit_scheduling_state"] == true,
                        // TDLib scheduled deletion permissions explicitly differ
                        // for Saved Messages. Both required booleans are checked.
                        Operation::Remove => {
                            let saved = matches!(k.target, DeliveryTarget::Saved(_));
                            raw["can_edit_scheduling_state"] == true
                                && raw["can_be_deleted_only_for_self"].as_bool() == Some(saved)
                                && raw["can_be_deleted_for_all_users"].as_bool() == Some(!saved)
                        }
                    };
                if !allowed {
                    return self.edit_reject_active(
                        k,
                        "Telegram did not grant the exact scheduled action permission.",
                    );
                }
                self.edit_step(
                    k,
                    Step::Clock {
                        final_check,
                        epoch: self.text_delivery.clock_epoch,
                        started: Instant::now(),
                    },
                    json!({"@type":"getOption","name":"unix_time"}),
                );
            }
            Step::Clock {
                final_check,
                epoch,
                started,
            } => {
                let Some(clock) = Clock::native(raw, Some(started)) else {
                    return self
                        .edit_reject_active(k, "Telegram's current time could not be verified.");
                };
                if epoch == self.text_delivery.clock_epoch {
                    self.text_delivery.clock = Some(clock);
                }
                let Some(clock) = self.text_delivery.clock.as_ref() else {
                    return self
                        .edit_reject_active(k, "Telegram's current time could not be verified.");
                };
                if !clock.permits(k.old_date) {
                    return self.edit_reject_active(k,"The existing schedule is too close to delivery or no longer in Telegram's date range.");
                }
                if final_check {
                    let Some(action) = p.confirmed.filter(|a| a.allowed(k, clock)) else {
                        return self.edit_reject_active(
                            k,
                            "The reviewed scheduled action is no longer safely in the future.",
                        );
                    };
                    let mut p = self.text_delivery.edit.active.take().unwrap();
                    p.phase = Phase::Wire;
                    self.text_delivery.edit.pending.insert(k.chat, p);
                    self.request(Request::ScheduleMutation(k, Step::Wire), action.body(k));
                } else {
                    let Some((earliest_send_at, latest_send_at)) = clock.bounds() else {
                        return self
                            .edit_reject_active(k, "Telegram's schedule window is unavailable.");
                    };
                    let limits = Limits {
                        token: k.token,
                        old_send_date: k.old_date,
                        native_unix_time: clock.unix,
                        earliest_send_at,
                        latest_send_at,
                    };
                    self.text_delivery.edit.active.as_mut().unwrap().phase = Phase::Ready;
                    self.edit_ready(k, Ok(limits));
                }
            }
            _ => unreachable!(),
        }
    }
    /// Distinct scheduled namespace: a removal request can never be routed
    /// to an ordinary message delete, even if its @extra or body is altered.
    pub(crate) fn allow_schedule_edit_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|x| x.parse::<u64>().ok());
        let owner = tag.and_then(|tag| match self.pending.get(&tag) {
            Some(Request::ScheduleMutation(k, step)) => Some((*k, *step)),
            _ => None,
        });
        let Some((k, step)) = owner else {
            let method = kind(raw);
            let scheduled_delete = method == "deleteMessages"
                && raw["message_ids"].as_array().is_some_and(|ids| {
                    ids.iter().any(|id| {
                        let id = number(id);
                        id > 0 && id & 4 != 0
                    })
                });
            if method == "editMessageSchedulingState" || scheduled_delete {
                // An unowned/early stale native reply can remove a pending
                // tag before this queued object is selected. Fail closed and
                // retire only the original still-undispatched exact plan.
                let key = self
                    .text_delivery
                    .edit
                    .pending
                    .get(&number(&raw["chat_id"]))
                    .filter(|p| {
                        !p.dispatched
                            && matches!(p.phase, Phase::Wire)
                            && ((method == "editMessageSchedulingState"
                                && number(&raw["message_id"]) == p.key.message)
                                || (scheduled_delete
                                    && raw["message_ids"] == json!([p.key.message])))
                    })
                    .map(|p| p.key);
                if let Some(k) = key {
                    self.pending.retain(
                        |_, q| !matches!(q,Request::ScheduleMutation(key,Step::Wire)if *key==k),
                    );
                    self.edit_reject_pending(k,"The exact scheduled action lost its native request owner before dispatch. Nothing was submitted.");
                }
                return false;
            }
            if method == "deleteMessages" {
                // Preserve existing ordinary message actions under their
                // exact Mutation owner. A mistagged schedule action cannot
                // become a generic ordinary delete.
                return tag
                    .and_then(|tag| self.pending.get(&tag))
                    .is_some_and(|q| match q {
                        Request::Mutation {
                            i,
                            id,
                            action: crate::MessageAction::Delete,
                        } => {
                            *id > 0
                                && *id & 4 == 0
                                && !crate::sponsored::is_sponsored_id(*id)
                                && raw["chat_id"].as_i64() == Some(*i)
                                && raw["message_ids"] == json!([id])
                                && raw["revoke"].is_boolean()
                        }
                        _ => false,
                    });
            }
            return true;
        };
        // A duplicate queued object must not consume the actual reply owner
        // of an already dispatched write or readback.
        if self
            .text_delivery
            .edit
            .pending
            .get(&k.chat)
            .is_some_and(|p| {
                p.key == k
                    && ((step == Step::Wire && p.dispatched)
                        || (step == Step::Readback && p.readback_dispatched))
            })
        {
            return false;
        }
        let exact = |mut expected: Value| {
            expected["@extra"] = raw["@extra"].clone();
            expected == *raw
        };
        let valid=match step {
            Step::Wire => self.text_delivery.edit.pending.get(&k.chat)
                .filter(|p|p.key==k && !p.dispatched && matches!(p.phase,Phase::Wire))
                .is_some_and(|p| self.edit_current(p)
                    && p.confirmed.is_some_and(|action|
                        self.text_delivery.clock.as_ref().is_some_and(|c|action.allowed(k,c))
                        && exact(action.body(k)))),
            Step::Readback => self.text_delivery.edit.pending.get(&k.chat)
                .filter(|p|p.key==k && p.dispatched && matches!(p.phase,Phase::Readback))
                .is_some_and(|p| self.schedule_native_owner(k) &&
                    match p.confirmed {
                        Some(Action::Retime(d))=>encoded_id(k.server,d).is_some_and(|id|
                            exact(json!({"@type":"getMessage","chat_id":k.chat,"message_id":id}))),
                        Some(Action::Remove)=>exact(json!({"@type":"getChatScheduledMessages","chat_id":k.chat})),
                        None=>false,
                    }),
            _ => self.text_delivery.edit.active.as_ref()
                .filter(|p|p.key==k && matches!(p.phase,Phase::Check(s) if s==step))
                .is_some_and(|p| self.edit_current(p) &&
                    match step {
                        Step::Message {..}=>exact(json!({"@type":"getMessage","chat_id":k.chat,"message_id":k.message})),
                        Step::Properties {..}=>exact(json!({"@type":"getMessageProperties","chat_id":k.chat,"message_id":k.message})),
                        Step::Clock {..}=>exact(json!({"@type":"getOption","name":"unix_time"})),
                        _=>false,
                    }),
        };
        if !valid {
            // Only release the exact tagged owner, never other pending
            // requests; a post-wire failure remains unverified and reserved.
            if let Some(tag) = tag {
                self.pending.remove(&tag);
            }
            match step {
                Step::Wire=>self.edit_reject_pending(k,"The exact scheduled action changed or was unsafe before native dispatch. Nothing was submitted."),
                Step::Readback=>self.edit_unverified(k,"The native verification scope changed after submission. Do not retry automatically."),
                _=>self.edit_reject_active(k,"The exact scheduled review changed before native dispatch."),
            }
        }
        valid
    }
    /// Mark only after every independent native guard accepted this object.
    pub(crate) fn mark_schedule_edit_dispatch(&mut self, raw: &Value) {
        let Some((k, step)) = raw["@extra"]
            .as_str()
            .and_then(|tag| tag.parse::<u64>().ok())
            .and_then(|tag| match self.pending.get(&tag) {
                Some(Request::ScheduleMutation(k, s)) => Some((*k, *s)),
                _ => None,
            })
        else {
            return;
        };
        if let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get_mut(&k.chat)
            .filter(|p| p.key == k)
        {
            match step {
                Step::Wire if !p.dispatched && matches!(p.phase, Phase::Wire) => {
                    p.dispatched = true
                }
                Step::Readback if p.dispatched && matches!(p.phase, Phase::Readback) => {
                    p.readback_dispatched = true
                }
                _ => {}
            }
        }
    }
    fn edit_reject_pending(&mut self, k: Key, reason: &str) {
        if self
            .text_delivery
            .edit
            .pending
            .get(&k.chat)
            .is_some_and(|p| p.key == k && !p.dispatched)
        {
            self.text_delivery.edit.pending.remove(&k.chat);
            self.edit_result(k, Outcome::Rejected(reason.into()));
        }
    }
    fn cancel_queued_edits(&mut self, matching: impl Fn(&Key) -> bool, reason: &str) {
        // A queued duplicate of an already drained owner must not erase
        // the real native reply correlation.
        let eligible: HashSet<_> = self
            .text_delivery
            .edit
            .pending
            .values()
            .filter(|p| !p.dispatched && matching(&p.key))
            .map(|p| p.key.token)
            .collect();
        for req in self.take_queued_requests(
            |q| matches!(q,Request::ScheduleMutation(k,Step::Wire)if eligible.contains(&k.token)),
        ) {
            if let Request::ScheduleMutation(k, Step::Wire) = req {
                self.edit_reject_pending(k, reason);
            }
        }
    }
    pub(super) fn cancel_edit_scope(&mut self, reason: &str) {
        if let Some(k) = self.text_delivery.edit.active.as_ref().map(|p| p.key) {
            self.edit_reject_active(k, reason);
        }
        self.cancel_queued_edits(|_| true, reason);
        self.text_delivery.edit.published = None;
    }
    pub(crate) fn cancel_scheduled_time_edit(&mut self, chat: i64, generation: u64) {
        self.dismiss_schedule_mutation(Operation::Retime, chat, generation);
    }
    pub(crate) fn dismiss_scheduled_removal(&mut self, chat: i64, generation: u64) {
        self.dismiss_schedule_mutation(Operation::Remove, chat, generation);
    }
    fn dismiss_schedule_mutation(&mut self, operation: Operation, chat: i64, generation: u64) {
        let reason = "Scheduled action review was canceled before native submission.";
        if let Some(k) = self
            .text_delivery
            .edit
            .active
            .as_ref()
            .map(|p| p.key)
            .filter(|k| k.operation == operation && k.chat == chat && k.generation == generation)
        {
            self.edit_reject_active(k, reason);
        }
        self.cancel_queued_edits(
            |k| k.operation == operation && k.chat == chat && k.generation == generation,
            reason,
        );
    }
    pub(super) fn recheck_schedule_edit_scope(&mut self) {
        if let Some(k) = self
            .text_delivery
            .edit
            .active
            .as_ref()
            .filter(|p| !self.edit_current(p))
            .map(|p| p.key)
        {
            self.edit_reject_active(k, "The scheduled message or conversation changed.");
        }
        self.validate_queued_schedule_edits();
    }
    pub(crate) fn validate_queued_schedule_edits(&mut self) {
        let invalid: HashSet<_> =
            self.text_delivery
                .edit
                .pending
                .values()
                .filter(|p| {
                    !self.edit_current(p)
                        || !self.text_delivery.clock.as_ref().is_some_and(|c| {
                            p.confirmed.is_some_and(|action| action.allowed(p.key, c))
                        })
                })
                .map(|p| p.key.token)
                .collect();
        self.cancel_queued_edits(
            |k| invalid.contains(&k.token),
            "The scheduled action changed or is too close to delivery. No action was submitted.",
        );
    }
    fn edit_unverified(&mut self, k: Key, reason: &str) {
        if let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get_mut(&k.chat)
            .filter(|p| p.key == k && !matches!(p.phase, Phase::Unknown))
        {
            p.phase = Phase::Unknown;
            self.text_delivery.edit.owned.remove(&(k.chat, k.server));
            self.edit_result(k, Outcome::Unverified(reason.into()));
        }
    }
    fn schedule_native_owner(&self, k: Key) -> bool {
        self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && !self.profile_identity_blocked()
            && self.access.known_own_user() == Some(k.owner)
    }
    fn schedule_edit_wire_reply(&mut self, k: Key, raw: &Value) {
        let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get(&k.chat)
            .filter(|p| p.key == k && matches!(p.phase, Phase::Wire) && p.dispatched)
        else {
            return;
        };
        if kind(raw) != "ok" || !self.schedule_native_owner(k) {
            return self.edit_unverified(k,"Telegram did not verify the scheduled action. The message may have changed or already been delivered; do not retry automatically.");
        }
        let body = match p.confirmed {
            Some(Action::Retime(date)) => {
                let Some(id) = encoded_id(k.server, date) else {
                    return self.edit_unverified(
                        k,
                        "The new native scheduled identity could not be verified.",
                    );
                };
                json!({"@type":"getMessage","chat_id":k.chat,"message_id":id})
            }
            Some(Action::Remove) => json!({"@type":"getChatScheduledMessages","chat_id":k.chat}),
            None => {
                return self.edit_unverified(
                    k,
                    "The submitted scheduled action identity could not be verified.",
                );
            }
        };
        self.text_delivery
            .edit
            .pending
            .get_mut(&k.chat)
            .unwrap()
            .phase = Phase::Readback;
        self.request(Request::ScheduleMutation(k, Step::Readback), body);
    }
    fn schedule_edit_readback(&mut self, k: Key, raw: &Value) {
        let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get(&k.chat)
            .filter(|p| p.key == k && matches!(p.phase, Phase::Readback))
        else {
            return;
        };
        if !p.dispatched || !self.schedule_native_owner(k) {
            return self.edit_unverified(k,"The native account changed before scheduled-action verification. Do not retry automatically.");
        }
        match p.confirmed {
            Some(Action::Remove) => {
                // TDLib may emit optimistic delete updates before the actual
                // acknowledgment, and its list is at most committed native
                // cache. Require both real acknowledgment and complete
                // returned list with the stable scheduled server sub-ID absent.
                if !p.readback_dispatched || !removal_absent(k, raw) {
                    return self.edit_unverified(k,"Telegram did not return a complete scheduled list without the reviewed item. It may already have been delivered or changed; do not retry automatically.");
                }
                self.text_delivery.edit.pending.remove(&k.chat);
                self.text_delivery.edit.owned.remove(&(k.chat, k.server));
                self.text_delivery.edit.published = None;
                self.edit_result(k, Outcome::AcknowledgedRemoval);
            }
            Some(Action::Retime(date)) => {
                let Some(source) =
                    Source::read(k.chat, k.owner, raw).filter(|s| p.source.changed_to(s, date))
                else {
                    return self.edit_unverified(k,"Telegram acknowledged the timing edit but did not return the exact new scheduled message. Delivery status is unknown; do not retry automatically.");
                };
                self.text_delivery.edit.pending.remove(&k.chat);
                if let Some(owned) = self.text_delivery.edit.owned.get_mut(&(k.chat, k.server)) {
                    owned.id = source.id;
                    owned.date = source.date;
                }
                self.text_delivery.edit.published = None;
                self.edit_result(
                    k,
                    Outcome::Rescheduled {
                        message_id: source.id,
                        send_date: source.date,
                    },
                );
            }
            None => {
                self.edit_unverified(k, "The submitted scheduled action could not be verified.")
            }
        }
    }
    pub(super) fn finish_schedule_edit_session(&mut self) {
        self.cancel_edit_scope("The session closed before the scheduled action was submitted.");
        let pending: Vec<_> = self
            .text_delivery
            .edit
            .pending
            .drain()
            .map(|(_, p)| p)
            .collect();
        for p in pending {
            if !matches!(p.phase, Phase::Unknown) {
                self.edit_result(
                    p.key,
                    Outcome::Unverified(
                        "The authorization session closed before verifying the scheduled action."
                            .into(),
                    ),
                );
            }
        }
    }
    // Native updates may rekey the old date after dispatch. Before dispatch,
    // any source change revokes the exact review. During an actual operation,
    // only the exact proposed new source is consistent; do not infer success.
    pub(crate) fn observe_schedule_edit_message(&mut self, raw: &Value) {
        let id = number(&raw["id"]);
        let chat = number(&raw["chat_id"]);
        let Some(server) = scheduled_server_sub_id(id) else {
            return;
        };
        let k = (chat, server);
        let Some(owned) = self.text_delivery.edit.owned.get(&k) else {
            return;
        };
        let owner = owned.owner;
        let target = owned.target;
        let snapshot = Source::read(chat, owner, raw);
        if let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get(&chat)
            .filter(|p| p.key.server == server)
        {
            let key = p.key;
            if p.dispatched {
                let consistent = snapshot.as_ref().is_some_and(|s| {
                    *s == p.source || p.new_date().is_some_and(|d| p.source.changed_to(s, d))
                });
                if !consistent {
                    self.edit_unverified(key, "The native scheduled message changed or may have been delivered; the scheduled action is unverified.");
                }
                return;
            }
        }
        let expected_snapshot = self
            .text_delivery
            .edit
            .published
            .as_ref()
            .and_then(|l| l.rows.get(&owned.id));
        if !snapshot.as_ref().is_some_and(|s| {
            self.text_delivery.edit.owned_matches(s, target)
                && expected_snapshot.is_none_or(|old| old == s)
        }) {
            self.invalidate_schedule_source(
                chat,
                server,
                "The exact native scheduled source changed before the reviewed action.",
            );
        }
    }
    fn invalidate_schedule_source(&mut self, chat: i64, server: i64, reason: &str) {
        if let Some(k) = self
            .text_delivery
            .edit
            .active
            .as_ref()
            .map(|p| p.key)
            .filter(|k| k.chat == chat && k.server == server)
        {
            self.edit_reject_active(k, reason);
        }
        self.cancel_queued_edits(|k| k.chat == chat && k.server == server, reason);
        self.text_delivery.edit.owned.remove(&(chat, server));
        if let Some(l) = self
            .text_delivery
            .edit
            .published
            .as_mut()
            .filter(|l| l.list.chat == chat)
        {
            l.rows.retain(|_, s| s.server != server);
        }
    }
    pub(crate) fn observe_schedule_edit_removed(&mut self, chat: i64, id: i64, delivered: bool) {
        let server = (id >> 3) & SERVER_MASK;
        if server == 0 || id & 7 != 4 || id <= 0 || id > (1 << 51) {
            return;
        }
        if let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get(&chat)
            .filter(|p| p.key.server == server)
        {
            let k = p.key;
            if p.dispatched {
                // Normal successful reschedule deletes the old full ID and
                // re-adds at the new date. Delivery or deletion of the new
                // full ID is distinct and invalidates authoritative proof.
                if delivered || id != k.message {
                    self.edit_unverified(k, "The native scheduled message changed or may have been delivered; the scheduled action is unverified.");
                }
                return;
            }
        }
        if self
            .text_delivery
            .edit
            .owned
            .get(&(chat, server))
            .is_some_and(|o| o.id == id)
        {
            self.invalidate_schedule_source(
                chat,
                server,
                "The reviewed scheduled message is no longer current.",
            );
        }
    }
    pub(crate) fn observe_schedule_edit_content(&mut self, chat: i64, id: i64, body: &Value) {
        let server = (id >> 3) & SERVER_MASK;
        if server == 0 || id & 7 != 4 || id <= 0 || id > (1 << 51) {
            return;
        }
        if let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get(&chat)
            .filter(|p| p.key.server == server)
        {
            let k = p.key;
            if p.dispatched {
                if canonical_content(body).as_ref() != Some(&p.source.content) {
                    self.edit_unverified(k, "The native scheduled message changed or may have been delivered; the scheduled action is unverified.");
                }
                return;
            }
        }
        let identical = self
            .text_delivery
            .edit
            .published
            .as_ref()
            .and_then(|l| l.rows.get(&id))
            .is_some_and(|s| {
                s.chat == chat && canonical_content(body).as_ref() == Some(&s.content)
            });
        if !identical && self.text_delivery.edit.owned.contains_key(&(chat, server)) {
            self.invalidate_schedule_source(
                chat,
                server,
                "The reviewed scheduled content changed.",
            );
        }
    }
    pub(crate) fn observe_schedule_edit_metadata(&mut self, chat: i64, id: i64, raw: &Value) {
        let server = (id >> 3) & SERVER_MASK;
        if server == 0 || id & 7 != 4 || id <= 0 || id > (1 << 51) {
            return;
        }
        if let Some(p) = self
            .text_delivery
            .edit
            .pending
            .get(&chat)
            .filter(|p| p.key.server == server)
        {
            let k = p.key;
            if p.dispatched {
                // TDLib may publish an edit/rekey while applying its server
                // update. Scheduled messages have edit_date=0; the actual
                // unchanged body is verified by the post-ack message read.
                if raw["edit_date"].as_i64() != Some(0) || !raw["reply_markup"].is_null() {
                    self.edit_unverified(k, "The native scheduled message changed or may have been delivered; the scheduled action is unverified.");
                }
                return;
            }
        }
        if self.text_delivery.edit.owned.contains_key(&(chat, server)) {
            self.invalidate_schedule_source(
                chat,
                server,
                "The reviewed scheduled message metadata changed.",
            );
        }
    }
}
