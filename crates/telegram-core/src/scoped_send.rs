//! One scoped send reservation per chat, shared by forum topics and channel
//! comments. Only an exact native result for its captured scope can settle it.
use super::{
    Request, State,
    actions::text_input,
    error,
    forum_state::{message_key, topic_info},
    kind, number,
    thread_state::{
        actual_discussion_chat, actual_discussion_group, comment_chat_writable,
        comment_group_writable, linked_chat, native_root_ids,
    },
};
use crate::{
    Event,
    formatting::validate_draft,
    forum::{ConversationKey, ForumEvent, TopicSendOutcome as Outcome},
    thread::{ThreadEvent, ThreadSource},
};
use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_OUTSTANDING: usize = 32;
const MAX_EARLY: usize = 64;
const MAX_ID: i64 = (1 << 53) - 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Token {
    key: ConversationKey,
    generation: u64,
    operation: u64,
    revision: u64,
    group: i64,
    source: Option<ThreadSource>,
    source_group: i64,
    sending_id: i32,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Chat,
    Group,
    Topic,
    ThreadProperties,
    ThreadSourceLink,
    ThreadRootSet,
    ThreadDiscussionLink,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Checking(Step),
    Submitted,
    Waiting(i64),
    Unverified(Option<i64>),
}
#[derive(PartialEq, Eq)]
struct Early {
    outcome: Outcome,
    native_text: Option<String>,
}
struct Plan {
    token: Token,
    phase: Phase,
    // The draft belongs to the UI; retain only until the scoped wire is made.
    text: String,
    // TDLib can trim/normalize the outgoing text. Preserve its accepted
    // version for matching the native terminal, not a guessed normalization.
    native_text: Option<String>,
    root_ids: Vec<i64>,
    early: HashMap<i64, Early>,
    early_overflow: bool,
}
#[derive(Default)]
pub(super) struct ScopedSends {
    latest: u64,
    latest_thread: u64,
    plans: HashMap<i64, Plan>,
}

fn message_id(v: &Value) -> Option<i64> {
    v.as_i64().filter(|n| (1..=MAX_ID).contains(n))
}

fn native_comment_text(v: &Value) -> Option<String> {
    v["content"]["text"]["text"]
        .as_str()
        .filter(|t| !t.is_empty() && t.len() <= 4 * 4096 && !t.contains('\0'))
        .map(str::to_owned)
}
fn exact_message(v: &Value, key: ConversationKey) -> bool {
    message_key(v) == Some(key)
        && v["is_outgoing"] == true
        && message_id(&v["id"]).is_some()
        && kind(&v["content"]) == "messageText"
        && v["scheduling_state"].is_null()
}

fn verified_chat(v: &Value, token: Token) -> bool {
    kind(v) == "chat"
        && v["id"].as_i64() == Some(token.key.chat_id)
        && kind(&v["type"]) == "chatTypeSupergroup"
        && v["type"]["supergroup_id"].as_i64() == Some(token.group)
        && v["type"]["is_channel"] == false
        && v["permissions"]["can_send_basic_messages"] == true
        && v.get("block_list")
            .is_some_and(|b| b.is_null() || kind(b) == "blockListStories")
}

fn verified_group(v: &Value, token: Token) -> bool {
    let status = &v["status"];
    kind(v) == "supergroup"
        && v["id"].as_i64() == Some(token.group)
        && v["is_forum"] == true
        && v["is_channel"] == false
        && v["is_broadcast_group"] == false
        && v["is_direct_messages_group"] == false
        && v["paid_message_star_count"].as_i64() == Some(0)
        && match kind(status) {
            "chatMemberStatusMember" | "chatMemberStatusAdministrator" => true,
            "chatMemberStatusCreator" => status["is_member"] == true,
            "chatMemberStatusRestricted" => {
                status["is_member"] == true
                    && status["permissions"]["can_send_basic_messages"] == true
            }
            _ => false,
        }
}

fn verified_topic(v: &Value, token: Token) -> bool {
    kind(v) == "forumTopic"
        && topic_info(token.key.chat_id, &v["info"])
            .is_some_and(|(key, _, _, closed, hidden)| key == token.key && !closed && !hidden)
}

impl State {
    pub(super) fn scoped_send_busy(&self, chat: i64) -> bool {
        self.scoped_sends.plans.contains_key(&chat)
    }
    fn emit_scoped_outcome(&mut self, token: Token, outcome: Outcome) {
        if let Some(source) = token.source {
            self.events
                .push_back(Event::Thread(ThreadEvent::SendResult {
                    source,
                    key: token.key,
                    operation: token.operation,
                    draft_revision: token.revision,
                    outcome,
                }));
        } else {
            self.events.push_back(Event::Forum(ForumEvent::SendResult {
                key: token.key,
                operation: token.operation,
                draft_revision: token.revision,
                outcome,
            }));
        }
    }
    fn current_scoped_target(&self, p: &Plan) -> bool {
        let token = p.token;
        if let Some(source) = token.source {
            self.thread_send_target(source, token.key, token.generation)
                .is_some_and(|(group, source_group, roots)| {
                    group == token.group
                        && source_group == token.source_group
                        && roots == p.root_ids
                })
        } else {
            self.forum_send_target(token.key, token.generation) == Some(token.group)
        }
    }
    fn finish_scoped_send(&mut self, token: Token, outcome: Outcome) {
        if !self
            .scoped_sends
            .plans
            .get(&token.key.chat_id)
            .is_some_and(|p| p.token == token)
        {
            return;
        }
        self.scoped_sends.plans.remove(&token.key.chat_id);
        self.emit_scoped_outcome(token, outcome);
    }
    fn unverified_scoped_send(&mut self, token: Token, old: Option<i64>, reason: &'static str) {
        let Some(p) = self
            .scoped_sends
            .plans
            .get_mut(&token.key.chat_id)
            .filter(|p| p.token == token)
        else {
            return;
        };
        if matches!(p.phase, Phase::Unverified(_)) {
            return;
        }
        p.phase = Phase::Unverified(old);
        p.early.clear();
        self.emit_scoped_outcome(token, Outcome::Unverified(reason.into()));
    }
    pub(super) fn send_topic_text(
        &mut self,
        key: ConversationKey,
        generation: u64,
        operation: u64,
        revision: u64,
        text: String,
    ) {
        if operation == 0 || operation <= self.scoped_sends.latest {
            return; // Duplicate/stale UI operation cannot settle an active send.
        }
        self.scoped_sends.latest = operation;
        let group = self.forum_send_target(key, generation);
        let token = Token {
            key,
            generation,
            operation,
            revision,
            group: group.unwrap_or(0),
            source: None,
            source_group: 0,
            sending_id: 0,
        };
        let problem = if group.is_none() || revision == 0 {
            Some("This topic is closed, unavailable or not verified for sending.")
        } else if self.send_busy(key.chat_id) || self.scoped_sends.plans.len() >= MAX_OUTSTANDING {
            Some("Another message awaits Telegram's confirmation in this chat.")
        } else {
            validate_draft(&text, &[]).err()
        };
        if let Some(reason) = problem {
            self.emit_scoped_outcome(token, Outcome::Failed(reason.into()));
            return;
        }
        self.scoped_sends.plans.insert(
            key.chat_id,
            Plan {
                token,
                phase: Phase::Checking(Step::Chat),
                text,
                native_text: None,
                root_ids: vec![],
                early: HashMap::new(),
                early_overflow: false,
            },
        );
        self.request(
            Request::ScopedSendCheck(token, Step::Chat),
            json!({"@type":"getChat","chat_id":key.chat_id}),
        );
    }
    pub(super) fn send_thread_text(
        &mut self,
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
        operation: u64,
        revision: u64,
        text: String,
    ) {
        if operation == 0 || operation <= self.scoped_sends.latest_thread {
            return;
        }
        self.scoped_sends.latest_thread = operation;
        let target = self.thread_send_target(source, key, generation);
        let (group, source_group, root_ids) = target.unwrap_or_default();
        let mut token = Token {
            key,
            generation,
            operation,
            revision,
            group,
            source: Some(source),
            source_group,
            sending_id: 0,
        };
        let problem = if group == 0 || source_group == 0 || revision == 0 {
            Some("This discussion or sending permission is not verified. Refresh the comments.")
        } else if self.send_busy(key.chat_id) || self.scoped_sends.plans.len() >= MAX_OUTSTANDING {
            Some("Another message awaits Telegram's confirmation in this chat.")
        } else {
            validate_draft(&text, &[]).err()
        };
        if let Some(reason) = problem {
            return self.emit_scoped_outcome(token, Outcome::Failed(reason.into()));
        }
        // Reserve a session-unique native sending_id, disjoint from poll
        // creation's State.next token range. No ID wrap or automatic retry.
        self.next += 1;
        let Ok(sending_id) = i32::try_from(self.next) else {
            return self.emit_scoped_outcome(
                token,
                Outcome::Failed("Reconnect before sending another comment.".into()),
            );
        };
        token.sending_id = sending_id;
        self.scoped_sends.plans.insert(
            key.chat_id,
            Plan {
                token,
                phase: Phase::Checking(Step::ThreadProperties),
                text,
                native_text: None,
                root_ids,
                early: HashMap::new(),
                early_overflow: false,
            },
        );
        self.request(Request::ScopedSendCheck(token,Step::ThreadProperties),
            json!({"@type":"getMessageProperties","chat_id":source.chat_id,"message_id":source.message_id}));
    }
    fn advance_scope_check(&mut self, token: Token, step: Step, request: Value) {
        self.scoped_sends
            .plans
            .get_mut(&token.key.chat_id)
            .unwrap()
            .phase = Phase::Checking(step);
        self.request(Request::ScopedSendCheck(token, step), request);
    }
    fn queue_scoped_text(&mut self, token: Token) {
        let p = self.scoped_sends.plans.get_mut(&token.key.chat_id).unwrap();
        let (text, topic, options) = if token.source.is_some() {
            (
                std::mem::take(&mut p.text),
                json!({"@type":"messageTopicThread","message_thread_id":token.key.thread_id().unwrap()}),
                json!({"@type":"messageSendOptions","paid_message_star_count":0,"allow_paid_broadcast":false,
                "sending_id":token.sending_id,"only_preview":false}),
            )
        } else {
            (
                std::mem::take(&mut p.text),
                json!({"@type":"messageTopicForum","forum_topic_id":token.key.topic().unwrap()}),
                json!({"@type":"messageSendOptions","paid_message_star_count":0,"allow_paid_broadcast":false}),
            )
        };
        let content = match text_input(text, &[]) {
            Ok(v) => v,
            Err(e) => return self.finish_scoped_send(token, Outcome::Failed(e.into())),
        };
        p.phase = Phase::Submitted;
        self.request(
            Request::ScopedSend(token),
            json!({
                "@type":"sendMessage","chat_id":token.key.chat_id,"topic_id":topic,"reply_to":null,
                "options":options,"input_message_content":content
            }),
        );
    }
    /// Request::ScopedSend is not on the TDLib wire while its exact @extra
    /// remains in the worker's outbound queue. Authorization/permission
    /// updates and commands can arrive in the same burst before that queue
    /// is drained. A queued write can still be canceled without ambiguity.
    fn queued_scoped_send(&self, token: Token) -> Option<u64> {
        let tag = self.pending.iter().find_map(|(tag, request)| {
            matches!(request,Request::ScopedSend(t) if *t==token).then_some(*tag)
        })?;
        let tag_string = tag.to_string();
        self.requests
            .iter()
            .any(|r| r["@extra"].as_str() == Some(tag_string.as_str()))
            .then_some(tag)
    }
    pub(super) fn cancel_obsolete_scoped_checks(&mut self) {
        let abandoned: Vec<_> = self
            .scoped_sends
            .plans
            .values()
            .filter_map(|p| {
                if self.current_scoped_target(p) {
                    return None;
                }
                match p.phase {
                    Phase::Checking(_) => Some((p.token, None)),
                    Phase::Submitted => self
                        .queued_scoped_send(p.token)
                        .map(|tag| (p.token, Some(tag))),
                    // Once actually dispatched, the reservation belongs to its
                    // original scope even when that scope is no longer visible.
                    _ => None,
                }
            })
            .collect();
        for (token, queued) in abandoned {
            if let Some(tag) = queued {
                let tag_string = tag.to_string();
                self.requests
                    .retain(|r| r["@extra"].as_str() != Some(tag_string.as_str()));
                self.pending.remove(&tag);
            }
            self.finish_scoped_send(
                token,
                Outcome::Failed(
                    "The conversation or sending permission changed before the message was submitted."
                        .into(),
                ),
            );
        }
    }
    pub(super) fn scoped_send_check(&mut self, token: Token, step: Step, v: &Value) {
        let Some(p) = self
            .scoped_sends
            .plans
            .get(&token.key.chat_id)
            .filter(|p| p.token == token && p.phase == Phase::Checking(step))
        else {
            return;
        };
        if !self.current_scoped_target(p) {
            return self.finish_scoped_send(
                token,
                Outcome::Failed(
                    "The conversation or sending permission changed before submission.".into(),
                ),
            );
        }
        let source = token.source;
        let approved = match (source, step) {
            (None, Step::Chat) => verified_chat(v, token),
            (None, Step::Group) => verified_group(v, token),
            (None, Step::Topic) => verified_topic(v, token),
            (Some(_), Step::ThreadProperties) => {
                kind(v) == "messageProperties" && v["can_get_message_thread"] == true
            }
            (Some(_), Step::ThreadSourceLink) => linked_chat(v) == Some(token.key.chat_id),
            (Some(_), Step::ThreadRootSet) => {
                native_root_ids(v, token.key).is_some_and(|ids| ids == p.root_ids)
            }
            (Some(_), Step::Chat) => comment_chat_writable(v, token.key.chat_id, token.group),
            (Some(_), Step::Group) => comment_group_writable(v, token.group),
            (Some(source), Step::ThreadDiscussionLink) => linked_chat(v) == Some(source.chat_id),
            _ => false,
        };
        if !approved {
            let reason = if kind(v) == "error" {
                error(v)
            } else {
                if source.is_some() {
                    "Telegram did not confirm the exact writable, free discussion."
                } else {
                    "Telegram did not confirm an open, writable, free topic."
                }
                .into()
            };
            // Explicit rejection settles this attempt before revoking the
            // writable control (which would otherwise cancel the same token).
            self.finish_scoped_send(token, Outcome::Failed(reason));
            if kind(v) != "error" || matches!(number(&v["code"]), 401 | 403) {
                if let Some(source) = source {
                    let structural = kind(v) != "error"
                        && match step {
                            Step::ThreadProperties
                            | Step::ThreadSourceLink
                            | Step::ThreadRootSet
                            | Step::ThreadDiscussionLink => true,
                            Step::Chat => !actual_discussion_chat(v, token.key.chat_id)
                                .is_some_and(|(group, _)| group == token.group),
                            Step::Group => !actual_discussion_group(v, token.group),
                            _ => false,
                        };
                    if structural {
                        self.revoke_thread_scope(
                            source,
                            token.key,
                            token.generation,
                            "The verified discussion identity changed. Return to the channel.",
                        );
                    } else {
                        self.deny_thread_write_access(source, token.key, token.generation);
                    }
                } else {
                    self.deny_forum_write_access(token.key, token.generation);
                }
            }
            return;
        }
        match (source,step) {
            (Some(_),Step::ThreadProperties)=>self.advance_scope_check(token,Step::ThreadSourceLink,
                json!({"@type":"getSupergroupFullInfo","supergroup_id":token.source_group})),
            (Some(source),Step::ThreadSourceLink)=>self.advance_scope_check(token,Step::ThreadRootSet,
                json!({"@type":"getMessageThread","chat_id":source.chat_id,"message_id":source.message_id})),
            (Some(_),Step::ThreadRootSet)=>self.advance_scope_check(token,Step::Chat,
                json!({"@type":"getChat","chat_id":token.key.chat_id})),
            (_,Step::Chat)=>self.advance_scope_check(token,Step::Group,
                json!({"@type":"getSupergroup","supergroup_id":token.group})),
            (Some(_),Step::Group)=>self.advance_scope_check(token,Step::ThreadDiscussionLink,
                json!({"@type":"getSupergroupFullInfo","supergroup_id":token.group})),
            (None,Step::Group)=>self.advance_scope_check(token,Step::Topic,
                json!({"@type":"getForumTopic","chat_id":token.key.chat_id,"forum_topic_id":token.key.topic().unwrap()})),
            (None,Step::Topic)|(Some(_),Step::ThreadDiscussionLink)=>self.queue_scoped_text(token),
            _=>{}
        }
    }
    pub(super) fn scoped_send_reply(&mut self, token: Token, v: &Value) {
        if !self
            .scoped_sends
            .plans
            .get(&token.key.chat_id)
            .is_some_and(|p| p.token == token && p.phase == Phase::Submitted)
        {
            return;
        }
        if kind(v) == "error" {
            return self.finish_scoped_send(token, Outcome::Failed(error(v)));
        }
        let native_text = if token.source.is_some() {
            native_comment_text(v)
        } else {
            None
        };
        let text_matches = token.source.is_none() || native_text.is_some();
        let pending_matches = token.source.is_none()
            || kind(&v["sending_state"]) != "messageSendingStatePending"
            || v["sending_state"]["sending_id"].as_i64() == Some(i64::from(token.sending_id));
        if !exact_message(v, token.key) || !text_matches || !pending_matches {
            return self.unverified_scoped_send(token,None,"The returned message did not match the scoped conversation. Delivery is unverified; do not resend.");
        }
        let id = message_id(&v["id"]).unwrap();
        let p = self.scoped_sends.plans.get_mut(&token.key.chat_id).unwrap();
        let early = p.early.remove(&id);
        let overflow =
            p.early_overflow || early.as_ref().is_some_and(|e| e.native_text != native_text);
        p.native_text = native_text;
        p.early.clear();
        if let Some(e) = early.filter(|_| !overflow) {
            return self.finish_scoped_send(token, e.outcome);
        }
        match kind(&v["sending_state"]) {
            "messageSendingStateFailed" if kind(&v["sending_state"]["error"]) == "error" => {
                self.finish_scoped_send(token, Outcome::Failed(error(&v["sending_state"]["error"])))
            }
            "messageSendingStatePending" if !overflow => {
                self.scoped_sends
                    .plans
                    .get_mut(&token.key.chat_id)
                    .unwrap()
                    .phase = Phase::Waiting(id)
            }
            "" if v["sending_state"].is_null()
                && !overflow
                && (token.source.is_none()
                    || v.get("sending_state").is_some_and(Value::is_null)) =>
            {
                self.scoped_sends
                    .plans
                    .get_mut(&token.key.chat_id)
                    .unwrap()
                    .phase = Phase::Waiting(id)
            }
            _ => self.unverified_scoped_send(
                token,
                Some(id),
                "The message state is unverified. Do not resend until Telegram confirms delivery.",
            ),
        }
    }
    /// Intercept native send events when this chat is reserved. A wrong
    /// topic/old ID never settles the plan, nor falls through to a chat draft.
    pub(super) fn scoped_native_delivery(
        &mut self,
        update: &Value,
        result: Result<(), String>,
    ) -> bool {
        let m = &update["message"];
        let chat = number(&m["chat_id"]);
        let Some(p) = self.scoped_sends.plans.get(&chat) else {
            return false;
        };
        let token = p.token;
        let native_text = if token.source.is_some() {
            native_comment_text(m)
        } else {
            None
        };
        if token.source.is_some()
            && (self.queued_scoped_send(token).is_some() || native_text.is_none())
        {
            return true;
        }
        if token.source.is_some() && p.native_text.is_some() && p.native_text != native_text {
            return true;
        }

        let p = self.scoped_sends.plans.get_mut(&chat).unwrap();
        let Some(old) = message_id(&update["old_message_id"]) else {
            return true;
        };
        if !exact_message(m, token.key) {
            return true;
        }
        let outcome = match result {
            Ok(())
                if m["sending_state"].is_null()
                    && (token.source.is_none()
                        || m.get("sending_state").is_some_and(Value::is_null)) =>
            {
                Outcome::Delivered {
                    message_id: message_id(&m["id"]).unwrap(),
                }
            }
            Err(reason) if kind(&update["error"]) == "error" => Outcome::Failed(reason),
            _ => return true,
        };
        match p.phase {
            Phase::Submitted => {
                let early = Early {
                    outcome,
                    native_text,
                };
                if p.early.len() < MAX_EARLY || p.early.contains_key(&old) {
                    if let Some(previous) = p.early.get(&old) {
                        if previous != &early {
                            p.early_overflow = true;
                            p.early.remove(&old);
                        }
                    } else {
                        p.early.insert(old, early);
                    }
                } else {
                    p.early_overflow = true;
                }
            }
            Phase::Waiting(id) | Phase::Unverified(Some(id)) if old == id => {
                self.finish_scoped_send(token, outcome)
            }
            _ => {}
        }
        true
    }
    pub(super) fn scoped_pending_deleted(&mut self, chat: i64, id: i64) {
        let Some(p) = self.scoped_sends.plans.get(&chat) else {
            return;
        };
        if p.phase == Phase::Waiting(id) {
            let token = p.token;
            self.unverified_scoped_send(
                token,
                Some(id),
                "Telegram removed the pending message before delivery was verified.",
            );
        }
    }
    pub(super) fn finish_scoped_send_session(&mut self) {
        let plans = std::mem::take(&mut self.scoped_sends).plans;
        for (_, p) in plans {
            let outcome = if matches!(p.phase, Phase::Checking(_))
                || p.phase == Phase::Submitted && self.queued_scoped_send(p.token).is_some()
            {
                Outcome::Failed("The session closed before submission.".into())
            } else {
                Outcome::Unverified("The session closed before Telegram confirmed delivery.".into())
            };
            self.emit_scoped_outcome(p.token, outcome);
        }
    }
}

impl ScopedSends {
    pub(super) fn switch_busy(&self) -> bool {
        !self.plans.is_empty()
    }
}
