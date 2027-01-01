//! Explicit create-only queue of an ordinary plain draft in native TDLib.
//! Signed 1.8.66 acknowledges local state, then asynchronously schedules
//! messages.saveDraft (+ possible native binlog replay). No server CAS/ACK.
use super::{Request, State, kind};
use crate::{
    Event,
    access::{BasicDeliveryAuthority, DeliveryTarget},
    cloud_draft::{Event as E, Permit, QueueOutcome as O, TextDraft, valid_queue_text},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
const WAIT: Duration = Duration::from_secs(30);
const REVIEW: Duration = Duration::from_secs(180);
const EMPTY: &str = "Telegram's current native draft is not empty. Nothing was queued; existing drafts are never replaced here.";
const CONTEXT: &str = "The current chat, account or review changed. Nothing was queued.";
const UNKNOWN: &str = "The draft request may have been accepted. Server synchronization is unconfirmed; reconnect before trying another upload. Sedge will not retry.";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Entities,
    ReviewMarkdown,
    ReviewChat,
    Review,
    CheckMarkdown,
    CheckChat,
    Write,
    Verify,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Op {
    chat: i64,
    g: u64,
    step: Step,
}
struct Flow {
    op: Op,
    owner: i64,
    view: u64,
    target: DeliveryTarget,
    authority: BasicDeliveryAuthority,
    title: String,
    permit: Permit,
    text: String,
    deadline: Instant,
    dispatched: bool,
    submitted: bool,
    observed: Option<TextDraft>,
    conflict: bool,
}
#[derive(Default)]
pub(super) struct CloudQueue {
    flow: Option<Flow>,
    uncertain: bool,
}
impl CloudQueue {
    pub(super) fn busy(&self) -> bool {
        self.flow.is_some()
    }
}
fn plain_entities(v: &Value) -> bool {
    kind(v) == "textEntities"
        && v["entities"].as_array().is_some_and(Vec::is_empty)
        && v.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "@type" | "entities" | "@extra" | "@client_id"))
        })
}
fn markdown_off(v: &Value) -> bool {
    match kind(v) {
        "optionValueEmpty" => v.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "@type" | "@extra" | "@client_id"))
        }),
        "optionValueBoolean" => {
            v["value"] == false
                && v.as_object().is_some_and(|o| {
                    o.keys()
                        .all(|k| matches!(k.as_str(), "@type" | "value" | "@extra" | "@client_id"))
                })
        }
        _ => false,
    }
}
fn wire(op: Op, text: &str) -> Option<Value> {
    Some(match op.step {
        Step::Entities => json!({"@type":"getTextEntities","text":text}),
        Step::ReviewMarkdown | Step::CheckMarkdown => {
            json!({"@type":"getOption","name":"always_parse_markdown"})
        }
        Step::ReviewChat | Step::CheckChat | Step::Verify => {
            json!({"@type":"getChat","chat_id":op.chat})
        }
        Step::Write => {
            json!({"@type":"setChatDraftMessage","chat_id":op.chat,"topic_id":null,"draft_message":{"@type":"draftMessage","reply_to":null,"date":0,"content":{"@type":"draftMessageContentText","text":{"@type":"formattedText","text":text,"entities":[]},"link_preview_options":{"@type":"linkPreviewOptions","is_disabled":true,"url":"","force_small_media":false,"force_large_media":false,"show_above_text":false}},"effect_id":"0","suggested_post_info":null}})
        }
        Step::Review => return None,
    })
}
impl State {
    fn queue_current(&self, f: &Flow) -> bool {
        self.cloud_context(f.op.chat)
            .is_some_and(|(view, owner, target, authority)| {
                view == f.view && owner == f.owner && target == f.target && authority == f.authority
            })
            && self
                .chats
                .get(&f.op.chat)
                .is_some_and(|c| c.title == f.title)
            && (f.submitted || f.permit.current(f.op.g))
    }
    fn queue_event(&mut self, chat: i64, g: u64, outcome: O) {
        self.events.push_back(Event::CloudDraft(E::QueueSettled {
            chat,
            generation: g,
            outcome,
        }));
    }
    fn queue_finish(&mut self, outcome: Option<O>) {
        let Some(f) = self.cloud_queue.flow.take() else {
            return;
        };
        f.permit.revoke();
        let unknown = matches!(outcome, Some(O::Unverified(_)));
        if unknown && f.submitted {
            self.cloud_queue.uncertain = true;
        }
        self.take_queued_requests(|q| matches!(q,Request::CloudQueue(o) if o.g==f.op.g));
        self.pending.retain(|_,q|!matches!(q,Request::CloudQueue(o) if o.g==f.op.g && !(f.submitted&&o.step==Step::Write)));
        self.events
            .retain(|e| !matches!(e,Event::CloudDraft(v) if v.scope()==(f.op.chat,f.op.g)));
        if let Some(outcome) = outcome {
            self.queue_event(f.op.chat, f.op.g, outcome);
        }
    }
    pub(super) fn cancel_cloud_queue_scope(&mut self) {
        if let Some(f) = self.cloud_queue.flow.as_ref() {
            let o = if f.submitted {
                O::Unverified(UNKNOWN.into())
            } else {
                O::Rejected(CONTEXT.into())
            };
            self.queue_finish(Some(o));
        }
    }
    pub(super) fn close_cloud_queue_session(&mut self) {
        self.cancel_cloud_queue_scope();
        self.cloud_queue.uncertain = false;
    }
    pub(super) fn dismiss_cloud_queue(&mut self, g: u64) {
        if let Some(f) = self.cloud_queue.flow.as_ref().filter(|f| f.op.g == g) {
            // A dismissed dialog can revoke the queued write. It cannot undo
            // a physically submitted native setter. Keep its exact owner/readback.
            if !f.submitted {
                self.queue_finish(None);
            }
        }
    }
    pub(super) fn recheck_cloud_queue(&mut self) {
        if self.native_visibility_identity().is_none() {
            self.events
                .retain(|e| !matches!(e, Event::CloudDraft(E::QueueReady { .. })));
        }
        if let Some(f) = self.cloud_queue.flow.as_ref() {
            if !self.queue_current(f) || Instant::now() >= f.deadline {
                self.cancel_cloud_queue_scope();
            }
        }
    }
    fn queue_next(&mut self, step: Step) {
        let Some(f) = self.cloud_queue.flow.as_mut() else {
            return;
        };
        f.op.step = step;
        f.deadline = Instant::now() + if step == Step::Review { REVIEW } else { WAIT };
        f.dispatched = false;
        let op = f.op;
        let payload = wire(op, &f.text);
        if let Some(payload) = payload {
            self.request(Request::CloudQueue(op), payload);
        }
    }
    pub(super) fn begin_cloud_queue(&mut self, chat: i64, g: u64, permit: Permit, text: String) {
        if self.cloud_queue.uncertain || self.cloud_queue.busy() {
            permit.revoke();
            self.queue_event(chat,g,O::Rejected("An earlier draft upload is unresolved. Reconnect before queuing another draft.".into()));
            return;
        }
        if !valid_queue_text(&text) || !permit.current(g) {
            permit.revoke();
            self.queue_event(chat, g, O::Rejected(CONTEXT.into()));
            return;
        }
        let Some((view, owner, target, authority)) = self.cloud_context(chat) else {
            permit.revoke();
            self.queue_event(chat, g, O::Rejected(CONTEXT.into()));
            return;
        };
        let Some(title) = self
            .chats
            .get(&chat)
            .map(|c| c.title.clone())
            .filter(|t| !t.is_empty() && t.chars().count() <= 512)
        else {
            permit.revoke();
            self.queue_event(chat, g, O::Rejected(CONTEXT.into()));
            return;
        };
        self.cloud_queue.flow = Some(Flow {
            op: Op {
                chat,
                g,
                step: Step::Entities,
            },
            owner,
            view,
            target,
            authority,
            title,
            permit,
            text,
            deadline: Instant::now() + WAIT,
            dispatched: false,
            submitted: false,
            observed: None,
            conflict: false,
        });
        self.queue_next(Step::Entities);
    }
    pub(super) fn confirm_cloud_queue(&mut self, chat: i64, g: u64, permit: Permit) {
        if self.cloud_queue.flow.as_ref().is_some_and(|f| {
            f.op.chat == chat
                && f.op.g == g
                && f.op.step == Step::Review
                && self.queue_current(f)
                && f.permit.same(&permit)
                && Instant::now() < f.deadline
        }) {
            self.queue_next(Step::CheckMarkdown);
        }
    }
    fn queue_op(&self, raw: &Value) -> Option<Op> {
        raw["@extra"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .and_then(|tag| match self.pending.get(&tag) {
                Some(Request::CloudQueue(op)) => Some(*op),
                _ => None,
            })
    }
    pub(super) fn cloud_queue_owns(&self, raw: &Value) -> bool {
        self.queue_op(raw).is_some()
    }
    pub(super) fn allow_cloud_queue_dispatch(&mut self, raw: &Value) -> bool {
        let Some(op) = self.queue_op(raw) else {
            return false;
        };
        let Some(f) = self
            .cloud_queue
            .flow
            .as_ref()
            .filter(|f| f.op == op && !f.dispatched)
        else {
            return false;
        };
        let exact = self.queue_current(f)
            && Instant::now() < f.deadline
            && wire(op, &f.text).is_some_and(|mut v| {
                v["@extra"] = raw["@extra"].clone();
                v == *raw
            });
        if !exact {
            self.cancel_cloud_queue_scope();
            return false;
        }
        if op.step == Step::Write && !f.permit.claim(op.g) {
            self.cancel_cloud_queue_scope();
            return false;
        }
        let f = self.cloud_queue.flow.as_mut().unwrap();
        f.dispatched = true;
        if op.step == Step::Write {
            f.submitted = true;
            f.deadline = Instant::now() + WAIT;
        }
        true
    }
    fn queue_chat_matches(&self, f: &Flow, v: &Value) -> bool {
        kind(v) == "chat"
            && v["id"].as_i64() == Some(f.op.chat)
            && v["title"].as_str() == Some(&f.title)
            && v["has_protected_content"] == false
            && v["view_as_topics"] == false
            && self
                .access
                .delivery_fresh_chat(f.op.chat, f.target, v)
                .is_some()
    }
    fn queue_candidate_matches(f: &Flow, d: &TextDraft) -> bool {
        d.text == f.text && d.previews_disabled && d.date > 0
    }
    pub(super) fn cloud_queue_reply(&mut self, op: Op, v: &Value) {
        let Some(f) = self
            .cloud_queue
            .flow
            .as_ref()
            .filter(|f| f.op == op && f.dispatched)
        else {
            return;
        };
        if !self.queue_current(f) || Instant::now() >= f.deadline {
            self.cancel_cloud_queue_scope();
            return;
        }
        match op.step {
            Step::Entities => {
                if plain_entities(v) {
                    self.queue_next(Step::ReviewMarkdown)
                } else {
                    self.queue_finish(Some(O::Rejected("Telegram would interpret entities in this text. Queue only plain text with no URLs, mentions or other native entities.".into())));
                }
            }
            Step::ReviewMarkdown | Step::CheckMarkdown => {
                if markdown_off(v) {
                    self.queue_next(if op.step == Step::ReviewMarkdown {
                        Step::ReviewChat
                    } else {
                        Step::CheckChat
                    })
                } else {
                    self.queue_finish(Some(O::Rejected("Telegram's Markdown interpretation could not be ruled out. No draft was queued.".into())));
                }
            }
            Step::ReviewChat | Step::CheckChat => {
                if !self.queue_chat_matches(f, v) {
                    self.queue_finish(Some(O::Rejected(
                        "The exact current native chat could not be verified. Nothing was queued."
                            .into(),
                    )));
                    return;
                }
                if !v.get("draft_message").is_some_and(Value::is_null) {
                    self.queue_finish(Some(O::Rejected(EMPTY.into())));
                    return;
                }
                if op.step == Step::ReviewChat {
                    let text = f.text.clone();
                    self.queue_next(Step::Review);
                    self.events.push_back(Event::CloudDraft(E::QueueReady {
                        chat: op.chat,
                        generation: op.g,
                        text,
                    }));
                } else {
                    self.queue_next(Step::Write);
                }
            }
            Step::Write => {
                if kind(v) == "ok" {
                    if f.conflict {
                        self.queue_finish(Some(O::Unverified(UNKNOWN.into())));
                    } else {
                        self.queue_next(Step::Verify);
                    }
                } else if kind(v) == "error" && matches!(v["code"].as_i64(), Some(400 | 403)) {
                    self.queue_finish(Some(O::Rejected(
                        "TDLib rejected the draft queue request.".into(),
                    )));
                } else {
                    self.queue_finish(Some(O::Unverified(UNKNOWN.into())));
                }
            }
            Step::Verify => {
                let verified = !f.conflict
                    && self.queue_chat_matches(f, v)
                    && v.get("draft_message")
                        .and_then(|d| crate::cloud_draft::parse(d).ok().flatten())
                        .is_some_and(|d| {
                            Self::queue_candidate_matches(f, &d)
                                && f.observed.as_ref().is_none_or(|seen| seen == &d)
                        });
                self.queue_finish(Some(if verified {
                    O::NativeAccepted
                } else {
                    O::Unverified(UNKNOWN.into())
                }));
            }
            Step::Review => {}
        }
    }
    pub(super) fn observe_cloud_queue(&mut self, v: &Value) {
        let Some(f) = self.cloud_queue.flow.as_ref() else {
            return;
        };
        if kind(v) == "updateOption" && v["name"] == "always_parse_markdown" && !f.submitted {
            if !markdown_off(&v["value"]) {
                self.queue_finish(Some(O::Rejected(
                    "Telegram's Markdown option changed. Nothing was queued.".into(),
                )));
            }
            return;
        }
        let d = match kind(v) {
            "updateChatDraftMessage" if v["chat_id"].as_i64() == Some(f.op.chat) => {
                v.get("draft_message")
            }
            "updateNewChat" if v["chat"]["id"].as_i64() == Some(f.op.chat) => {
                v["chat"].get("draft_message")
            }
            _ => return,
        };
        if !f.submitted {
            if !d.is_some_and(Value::is_null) {
                self.queue_finish(Some(O::Rejected(EMPTY.into())));
            }
            return;
        }
        let current = d.and_then(|d| crate::cloud_draft::parse(d).ok().flatten());
        let exact = current.as_ref().is_some_and(|current| {
            Self::queue_candidate_matches(f, current)
                && f.observed.as_ref().is_none_or(|old| old == current)
        });
        let f = self.cloud_queue.flow.as_mut().unwrap();
        f.conflict |= !exact;
        if exact {
            f.observed = current;
        }
    }
}
