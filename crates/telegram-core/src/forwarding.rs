//! One deliberate, attributed TDLib forward. No copy reconstruction, silent
//! target selection, paid send, topic inference or success before native delivery.
use super::{Request, State, error, kind, number};
use crate::{Event, ForwardTargetOrigin, TextFormatting, formatting::parse};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{self, Write},
};

const MAX_INT53: u64 = (1 << 53) - 1;
const MAX_VERSION_BYTES: usize = 128 * 1024;

fn valid_id(i: i64) -> bool {
    i != 0 && i.unsigned_abs() <= MAX_INT53
}
/// Both protection flags are required. A missing property is not permission.
pub(super) fn allowed_properties(v: &Value) -> bool {
    kind(v) == "messageProperties"
        && v["can_be_forwarded"] == true
        && v["has_protected_content_by_current_user"] == false
        && v["has_protected_content_by_other_user"] == false
}
#[derive(PartialEq, Eq)]
struct SourceVersion {
    content: Value,
    edit_date: i64,
}
struct Bounded(usize);
impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_VERSION_BYTES)
            .ok_or_else(|| io::Error::other("source version too large"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl SourceVersion {
    fn from_message(v: &Value) -> Option<Self> {
        serde_json::to_writer(Bounded(0), &v["content"]).ok()?;
        Some(Self {
            content: v["content"].clone(),
            edit_date: number(&v["edit_date"]),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    SourceBegin,
    PropertiesBegin,
    Pick,
    TargetPick,
    PrivatePick(i64),
    AwaitConfirm,
    SourceConfirm,
    PropertiesConfirm,
    TargetConfirm,
    PrivateConfirm(i64),
}
#[derive(Clone)]
struct Candidate {
    id: i64,
    title: String,
    origin: ForwardTargetOrigin,
    stamp: (u64, u64),
}
#[derive(Clone, Copy)]
pub(super) struct Receipt {
    pub(super) token: u64,
    pub(super) source: i64,
    pub(super) message: i64,
    pub(super) target: i64,
    private_proven: Option<i64>,
}
struct Plan {
    token: u64,
    source: i64,
    message: i64,
    view_generation: u64,
    selection: u64,
    text: String,
    formatting: TextFormatting,
    version: Option<SourceVersion>,
    candidate: Option<Candidate>,
    phase: Phase,
    serial: u64,
}
impl Plan {
    fn target(&self) -> Option<i64> {
        self.candidate.as_ref().map(|c| c.id)
    }
    fn receipt(&self, private_proven: Option<i64>) -> Option<Receipt> {
        Some(Receipt {
            token: self.token,
            source: self.source,
            message: self.message,
            target: self.target()?,
            private_proven,
        })
    }
}
#[derive(Default)]
pub(super) struct Forwarding {
    active: Option<Plan>,
    waiting: HashMap<(i64, i64), Receipt>,
    uncertain: HashSet<i64>,
    early: VecDeque<(i64, i64, Result<(), String>)>,
}
impl Forwarding {
    pub(super) fn switch_busy(&self) -> bool {
        self.active.is_some() || !self.uncertain.is_empty() || !self.waiting.is_empty()
    }

    pub(super) fn blocks_typing(&self) -> bool {
        self.active.is_some()
    }
}

impl Forwarding {
    pub(super) fn export_scope_blocked(&self) -> bool {
        self.active.is_some()
    }
}
impl State {
    pub(super) fn forward_source(&self, chat: i64, message: i64) -> bool {
        self.ready_for_actions()
            && !self.text_edit.busy(chat)
            && self.view.chat == chat
            && valid_id(chat)
            && message > 0
            && valid_id(message)
            && self.view.rows.get(&message).is_some_and(|m| {
                m.is_text
                    && m.text.len() <= 16384
                    && !matches!(m.formatting, TextFormatting::Invalid)
            })
            && self
                .view
                .contexts
                .get(&message)
                .is_some_and(|c| c.forwardable_text)
            && self.access.forward_source_allowed(chat)
    }
    fn plan_source_valid(&self, p: &Plan) -> bool {
        self.forward_source(p.source, p.message)
            && self.view.generation == p.view_generation
            && self.view.selection_epoch == p.selection
            && self
                .view
                .selection
                .as_ref()
                .is_some_and(|(id, text)| *id == p.message && *text == p.text)
            && self
                .view
                .rows
                .get(&p.message)
                .is_some_and(|m| m.text == p.text && m.formatting == p.formatting)
    }
    fn result(
        &mut self,
        token: u64,
        source: i64,
        message: i64,
        target: Option<i64>,
        outcome: Result<(), String>,
    ) {
        self.events.push_back(Event::ForwardResult {
            token,
            source_chat_id: source,
            message_id: message,
            target_chat_id: target,
            result: outcome,
        })
    }
    fn rejection(&mut self, p: Plan, target: Option<i64>, reason: impl Into<String>) {
        self.result(
            p.token,
            p.source,
            p.message,
            target.or(p.target()),
            Err(reason.into()),
        )
    }
    fn finish(&mut self, r: Receipt, outcome: Result<(), String>) {
        self.result(r.token, r.source, r.message, Some(r.target), outcome)
    }
    pub(super) fn cancel_active_forward(&mut self, reason: &'static str) {
        if let Some(p) = self.forwarding.active.take() {
            self.rejection(p, None, reason)
        }
    }
    fn cancel_queued_forwards(&mut self, matches: impl Fn(&Receipt) -> bool, reason: &'static str) {
        for q in self.take_queued_requests(|q| matches!(q, Request::ForwardSend(r) if matches(r))) {
            if let Request::ForwardSend(r) = q {
                self.forwarding
                    .early
                    .retain(|(chat, _, _)| *chat != r.target);
                self.finish(r, Err(reason.into()));
            }
        }
    }
    pub(super) fn cancel_forward_scope(&mut self, reason: &'static str) {
        self.cancel_active_forward(reason);
        self.cancel_queued_forwards(|_| true, reason);
    }
    pub(super) fn invalidate_forward_source(&mut self, chat: i64, message: Option<i64>) {
        let reason = "The source message or its permission changed; review it again.";
        if self
            .forwarding
            .active
            .as_ref()
            .is_some_and(|p| p.source == chat && message.is_none_or(|id| id == p.message))
        {
            self.cancel_active_forward(reason);
        }
        self.cancel_queued_forwards(
            |r| r.source == chat && message.is_none_or(|id| id == r.message),
            reason,
        );
    }
    pub(super) fn invalidate_forward_destination(&mut self, chat: i64) {
        self.cancel_queued_forwards(
            |r| r.target == chat,
            "The destination changed; review it again.",
        );
    }
    pub(super) fn recheck_queued_forward_access(&mut self) {
        let invalid: HashSet<_> = self
            .pending
            .values()
            .filter_map(|q| match q {
                Request::ForwardSend(r)
                    if !self.forward_source(r.source, r.message)
                        || !self
                            .access
                            .forward_target_allowed(r.target, r.private_proven) =>
                {
                    Some(r.token)
                }
                _ => None,
            })
            .collect();
        self.cancel_queued_forwards(
            |r| invalid.contains(&r.token),
            "The source or destination permission changed; review it again.",
        );
    }
    fn take_plan(&mut self, token: u64) -> Option<Plan> {
        if self
            .forwarding
            .active
            .as_ref()
            .is_some_and(|p| p.token == token)
        {
            self.forwarding.active.take()
        } else {
            None
        }
    }
    fn check_request(&mut self, mut p: Plan, phase: Phase, request: Value) {
        p.phase = phase;
        p.serial = self.next + 1;
        self.request(
            Request::ForwardCheck {
                token: p.token,
                serial: p.serial,
                phase,
            },
            request,
        );
        self.forwarding.active = Some(p);
    }
    pub(super) fn begin_forward(&mut self, chat: i64, message: i64) {
        self.cancel_active_forward("A new forwarding selection was started.");
        self.next += 1;
        let token = self.next;
        let Some((text, formatting)) = self
            .view
            .rows
            .get(&message)
            .map(|m| (m.text.clone(), m.formatting.clone()))
            .filter(|(text, _)| {
                self.forward_source(chat, message)
                    && self
                        .view
                        .selection
                        .as_ref()
                        .is_some_and(|(id, s)| *id == message && s == text)
            })
        else {
            self.result(
                token,
                chat,
                message,
                None,
                Err("Select an ordinary text message in the open conversation first.".into()),
            );
            return;
        };
        let p = Plan {
            token,
            source: chat,
            message,
            view_generation: self.view.generation,
            selection: self.view.selection_epoch,
            text,
            formatting,
            version: None,
            candidate: None,
            phase: Phase::SourceBegin,
            serial: 0,
        };
        self.check_request(
            p,
            Phase::SourceBegin,
            json!({"@type":"getMessage","chat_id":chat,"message_id":message}),
        );
    }
    fn stamp(&self, origin: ForwardTargetOrigin, chat: i64) -> Option<(u64, u64)> {
        match origin {
            ForwardTargetOrigin::Listed(list) => self.lists.forward_stamp(list, chat),
            ForwardTargetOrigin::Search { generation } => self
                .search
                .forward_candidate(generation, chat)
                .then_some((generation, 0)),
        }
    }
    fn target_valid(&self, c: &Candidate) -> bool {
        self.stamp(c.origin, c.id) == Some(c.stamp)
            && self
                .chats
                .get(&c.id)
                .is_some_and(|chat| chat.title == c.title)
            && self.access.forward_target_known(c.id)
    }
    pub(super) fn choose_forward_target(
        &mut self,
        token: u64,
        id: i64,
        origin: ForwardTargetOrigin,
    ) {
        let Some(mut p) = self.take_plan(token) else {
            return;
        };
        if !self.plan_source_valid(&p)
            || !matches!(
                p.phase,
                Phase::Pick | Phase::AwaitConfirm | Phase::TargetPick | Phase::PrivatePick(_)
            )
        {
            return self.rejection(
                p,
                Some(id),
                "The source or forwarding step changed; start again.",
            );
        }
        let c = (|| {
            if !valid_id(id) || !self.access.forward_target_known(id) {
                return None;
            }
            Some(Candidate {
                id,
                title: self.chats.get(&id)?.title.clone(),
                origin,
                stamp: self.stamp(origin, id)?,
            })
        })();
        let Some(c) = c else {
            return self.rejection(
                p,
                Some(id),
                "This destination is unavailable, unsupported, paid, or no longer listed.",
            );
        };
        p.candidate = Some(c);
        self.check_request(
            p,
            Phase::TargetPick,
            json!({"@type":"getChat","chat_id":id}),
        );
    }
    pub(super) fn confirm_forward(&mut self, token: u64, id: i64) {
        let Some(p) = self.take_plan(token) else {
            return;
        };
        if p.phase != Phase::AwaitConfirm
            || p.target() != Some(id)
            || !self.plan_source_valid(&p)
            || !p.candidate.as_ref().is_some_and(|c| self.target_valid(c))
        {
            return self.rejection(
                p,
                Some(id),
                "The reviewed source or destination changed; choose again.",
            );
        }
        let (chat, message) = (p.source, p.message);
        self.check_request(
            p,
            Phase::SourceConfirm,
            json!({"@type":"getMessage","chat_id":chat,"message_id":message}),
        );
    }
    pub(super) fn cancel_forward(&mut self, token: u64) {
        if let Some(p) = self.take_plan(token) {
            self.rejection(p, None, "Forward cancelled.");
        }
        self.cancel_queued_forwards(|r| r.token == token, "Forward cancelled before submission.");
    }
    fn target_ready(&mut self, p: Plan, private_proven: Option<i64>, confirm: bool) {
        let c = p.candidate.as_ref().expect("checked candidate");
        if !self.plan_source_valid(&p)
            || !self.target_valid(c)
            || !self.access.forward_target_allowed(c.id, private_proven)
        {
            return self.rejection(
                p,
                None,
                "Sending to this destination is unavailable or unverified.",
            );
        }
        if !confirm {
            let chat = self.chats[&c.id].clone();
            self.events.push_back(Event::ForwardTargetReady {
                token: p.token,
                source_chat_id: p.source,
                message_id: p.message,
                target_chat: chat,
            });
            self.forwarding.active = Some(Plan {
                phase: Phase::AwaitConfirm,
                ..p
            });
            return;
        }
        let receipt = p.receipt(private_proven).expect("checked destination");
        if self.forwarding.waiting.len() >= 32 || self.send_busy(c.id) {
            return self.rejection(
                p,
                None,
                "Another message to this destination awaits confirmation.",
            );
        }
        self.request(Request::ForwardSend(receipt),json!({
            "@type":"forwardMessages","chat_id":receipt.target,"from_chat_id":receipt.source,
            "topic_id":null,"message_ids":[receipt.message],"send_copy":false,"remove_caption":false,
            "options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":false,
                        "from_background":false,"protect_content":false,"allow_paid_broadcast":false,
                        "paid_message_star_count":0,"update_order_of_installed_sticker_sets":false,
                        "scheduling_state":null,"effect_id":"0","sending_id":0,"only_preview":false}
        }));
    }
    pub(super) fn forward_check(&mut self, token: u64, serial: u64, phase: Phase, v: &Value) {
        if !self
            .forwarding
            .active
            .as_ref()
            .is_some_and(|p| p.token == token && p.serial == serial && p.phase == phase)
        {
            return;
        }
        let mut p = self.forwarding.active.take().unwrap();
        if !self.plan_source_valid(&p)
            || p.candidate.as_ref().is_some_and(|c| !self.target_valid(c))
        {
            return self.rejection(p, None, "The reviewed source or destination changed.");
        }
        if kind(v) == "error" {
            return self.rejection(p, None, error(v));
        }
        match phase {
            Phase::SourceBegin | Phase::SourceConfirm => {
                let eligible = kind(v) == "message"
                    && number(&v["chat_id"]) == p.source
                    && number(&v["id"]) == p.message
                    && v["sending_state"].is_null()
                    && super::actions::ActionContext::from_message(v).forwardable_text
                    && v["content"]["text"]["text"].as_str() == Some(p.text.as_str())
                    && parse(&v["content"]["text"]) == p.formatting;
                let Some(version) = SourceVersion::from_message(v).filter(|_| eligible) else {
                    return self.rejection(
                        p,
                        None,
                        "The source no longer matches the selected text message.",
                    );
                };
                if phase == Phase::SourceBegin {
                    p.version = Some(version);
                } else if p.version.as_ref() != Some(&version) {
                    return self.rejection(
                        p,
                        None,
                        "The source message was edited; review it again.",
                    );
                }
                let (chat, message) = (p.source, p.message);
                self.check_request(
                    p,
                    if phase == Phase::SourceBegin {
                        Phase::PropertiesBegin
                    } else {
                        Phase::PropertiesConfirm
                    },
                    json!({"@type":"getMessageProperties","chat_id":chat,"message_id":message}),
                );
            }
            Phase::PropertiesBegin | Phase::PropertiesConfirm => {
                if !allowed_properties(v) {
                    return self.rejection(
                        p,
                        None,
                        "Telegram does not permit forwarding this message.",
                    );
                }
                if phase == Phase::PropertiesBegin {
                    self.events.push_back(Event::ForwardReady {
                        token: p.token,
                        source_chat_id: p.source,
                        message_id: p.message,
                    });
                    p.phase = Phase::Pick;
                    self.forwarding.active = Some(p);
                } else {
                    let target = p.target().unwrap();
                    self.check_request(
                        p,
                        Phase::TargetConfirm,
                        json!({"@type":"getChat","chat_id":target}),
                    );
                }
            }
            Phase::TargetPick | Phase::TargetConfirm => {
                let c = p.candidate.as_ref().expect("checked candidate");
                let confirm = phase == Phase::TargetConfirm;
                if kind(v) != "chat"
                    || number(&v["id"]) != c.id
                    || v["title"].as_str() != Some(c.title.as_str())
                    || !self.access.matches_forward_target(c.id, v)
                    || kind(&v["block_list"]) == "blockListMain"
                {
                    return self.rejection(
                        p,
                        None,
                        "The destination identity or permissions changed.",
                    );
                }
                if let Some(user) = self.access.private_user(c.id) {
                    self.check_request(
                        p,
                        if confirm {
                            Phase::PrivateConfirm(user)
                        } else {
                            Phase::PrivatePick(user)
                        },
                        json!({"@type":"canSendMessageToUser","user_id":user,"only_local":false}),
                    );
                } else {
                    self.target_ready(p, None, confirm)
                }
            }
            Phase::PrivatePick(user) | Phase::PrivateConfirm(user) => {
                let c = p.candidate.as_ref().expect("checked candidate");
                if kind(v) != "canSendMessageToUserResultOk"
                    || self.access.private_user(c.id) != Some(user)
                {
                    return self.rejection(p,None,"Telegram does not permit sending to this recipient without a restriction or payment.");
                }
                self.target_ready(p, Some(user), phase == Phase::PrivateConfirm(user));
            }
            _ => self.rejection(p, None, "Unexpected forwarding response."),
        }
    }

    pub(super) fn forward_busy(&self, target: i64) -> bool {
        self.pending
            .values()
            .any(|r| matches!(r,Request::ForwardSend(r)if r.target==target))
            || self.forwarding.uncertain.contains(&target)
            || self
                .forwarding
                .waiting
                .keys()
                .any(|(chat, _)| *chat == target)
    }
    /// Route one native outcome only to the forwarding owner when its
    /// exact pending message or sole in-flight target reservation matches.
    pub(super) fn forward_delivery(
        &mut self,
        chat: i64,
        old: i64,
        outcome: Result<(), String>,
    ) -> bool {
        if !valid_id(chat) || !valid_id(old) {
            return false;
        }
        if let Some(r) = self.forwarding.waiting.remove(&(chat, old)) {
            self.finish(r, outcome);
            true
        } else if self.pending.iter().any(|(tag, r)| {
            matches!(r,Request::ForwardSend(r) if r.target==chat)
                && !self
                    .requests
                    .iter()
                    .any(|q| q["@extra"].as_str() == Some(tag.to_string().as_str()))
        }) {
            if self.forwarding.early.len() >= 128 {
                self.forwarding.early.pop_front();
            }
            self.forwarding.early.push_back((chat, old, outcome));
            true
        } else {
            false
        }
    }
    pub(super) fn finish_forwarding_session(&mut self) {
        self.cancel_forward_scope("The session ended before forwarding was submitted.");
        let mut unsettled: Vec<_> = self.forwarding.waiting.drain().map(|(_, r)| r).collect();
        unsettled.extend(self.pending.values().filter_map(|q| {
            if let Request::ForwardSend(r) = q {
                Some(*r)
            } else {
                None
            }
        }));
        for r in unsettled {
            self.finish(
                r,
                Err("The session closed before Telegram confirmed the forward.".into()),
            );
        }
        self.forwarding.early.clear();
        self.forwarding.uncertain.clear();
    }
    fn uncertain_forward(&mut self, r: Receipt, reason: &'static str) {
        self.forwarding
            .early
            .retain(|(chat, _, _)| *chat != r.target);
        self.forwarding.uncertain.insert(r.target);
        self.finish(r, Err(reason.into()));
    }
    pub(super) fn forward_reply(&mut self, r: Receipt, v: &Value) {
        if kind(v) == "error" {
            self.forwarding
                .early
                .retain(|(chat, _, _)| *chat != r.target);
            self.finish(r, Err(error(v)));
            return;
        }
        let Some(m) = v["messages"]
            .as_array()
            .filter(|msgs| kind(v) == "messages" && msgs.len() == 1)
            .map(|msgs| &msgs[0])
        else {
            self.uncertain_forward(r, "Unexpected forward response; delivery is unverified.");
            return;
        };
        let id = number(&m["id"]);
        if kind(m) != "message"
            || number(&m["chat_id"]) != r.target
            || !valid_id(id)
            || m["is_outgoing"] != true
            || kind(&m["content"]) != "messageText"
        {
            self.uncertain_forward(r,"The returned forwarded message did not match the confirmed destination; delivery is unverified.");
            return;
        }
        if let Some(idx) = self
            .forwarding
            .early
            .iter()
            .position(|(chat, old, _)| (*chat, *old) == (r.target, id))
        {
            let (_, _, done) = self.forwarding.early.remove(idx).unwrap();
            self.finish(r, done);
        } else if kind(&m["sending_state"]) == "messageSendingStateFailed" {
            self.finish(r, Err(error(&m["sending_state"]["error"])));
        } else if kind(&m["sending_state"]) == "messageSendingStatePending"
            || m["sending_state"].is_null()
        {
            self.forwarding.waiting.insert((r.target, id), r);
        } else {
            self.uncertain_forward(
                r,
                "Unknown forwarded-message state; delivery is unverified.",
            );
        }
        self.forwarding
            .early
            .retain(|(chat, _, _)| *chat != r.target);
    }
}
