//! One explicit selected-chat native draft read, then one correlated re-read
//! before a local-only copy. The separate queue actor holds native writes.
use super::{Request, State, kind};
use crate::{
    AuthStage, Event,
    access::{BasicDeliveryAuthority, DeliveryTarget},
    cloud_draft::{Command as C, Event as E, Permit, TextDraft},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
const WAIT: Duration = Duration::from_secs(30);
const REVIEW: Duration = Duration::from_secs(180);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Reading,
    Review,
    Rechecking,
    Delivering,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Op {
    chat: i64,
    g: u64,
    phase: Phase,
}
struct Flow {
    op: Op,
    owner: i64,
    view: u64,
    target: DeliveryTarget,
    authority: BasicDeliveryAuthority,
    title: String,
    permit: Permit,
    deadline: Instant,
    dispatched: bool,
    draft: Option<TextDraft>,
}
#[derive(Default)]
pub(super) struct CloudDraft {
    latest: u64,
    flow: Option<Flow>,
}
impl CloudDraft {
    pub(super) fn active(&self) -> bool {
        self.flow.is_some()
    }
}
impl State {
    pub(super) fn cloud_context(
        &self,
        chat: i64,
    ) -> Option<(u64, i64, DeliveryTarget, BasicDeliveryAuthority)> {
        // The existing strict ordinary selected/open-view context excludes
        // secret, protected, bot/forum/paid, anchored and incompatible work.
        let (current, view, owner) = self.cloud_native_context()?;
        if current != chat || !self.access.reviewed_basic_readable(chat) {
            return None;
        }
        let target = self.access.reviewed_basic_target(chat)?;
        Some((
            view,
            owner,
            target,
            self.access.reviewed_basic_authority(chat)?,
        ))
    }
    fn cloud_current(&self, f: &Flow) -> bool {
        self.cloud_context(f.op.chat)
            .is_some_and(|(view, owner, target, authority)| {
                view == f.view && owner == f.owner && target == f.target && authority == f.authority
            })
            && self
                .chats
                .get(&f.op.chat)
                .is_some_and(|c| c.title == f.title)
            && f.permit.current(f.op.g)
    }
    fn cloud_fail(&mut self, chat: i64, g: u64, reason: &str) {
        self.events.push_back(Event::CloudDraft(E::Failed {
            chat,
            generation: g,
            reason: reason.into(),
        }));
    }
    pub(super) fn close_cloud_draft(&mut self, reason: Option<&str>) {
        let Some(f) = self.cloud_draft.flow.take() else {
            return;
        };
        f.permit.revoke();
        self.take_queued_requests(|q| matches!(q,Request::CloudDraft(op) if op.g==f.op.g));
        // All these operations are reads. Retiring an in-flight correlation
        // after dismissal cannot conceal a mutation or require a retry.
        self.pending
            .retain(|_, q| !matches!(q,Request::CloudDraft(op) if op.g==f.op.g));
        // Old review text must never remain queued for a revoked dialog.
        self.events
            .retain(|event| !matches!(event,Event::CloudDraft(e) if e.scope()==(f.op.chat,f.op.g)));
        if let Some(reason) = reason {
            self.cloud_fail(f.op.chat, f.op.g, reason)
        }
    }
    pub(super) fn recheck_cloud_draft(&mut self) {
        if self.native_visibility_identity().is_none() || self.auth != AuthStage::Ready {
            self.events.retain(|event| {
                !matches!(event, Event::CloudDraft(E::Ready { .. } | E::Copy { .. }))
            });
        }
        if self
            .cloud_draft
            .flow
            .as_ref()
            .is_some_and(|f| Instant::now() >= f.deadline || !self.cloud_current(f))
        {
            self.close_cloud_draft(Some("The draft review expired or the current chat or account changed. Reopen it to try again."));
        }
    }
    pub(super) fn cloud_draft_command(&mut self, c: C) {
        self.recheck_cloud_draft();
        self.recheck_cloud_queue();
        match c {
            C::Review {
                chat,
                generation: g,
                permit,
            } => {
                if g == 0 || g <= self.cloud_draft.latest || !permit.current(g) {
                    return;
                }
                self.cloud_draft.latest = g;
                self.close_cloud_draft(None);
                let Some((view, owner, target, authority)) = self.cloud_context(chat) else {
                    self.cloud_fail(
                        chat,
                        g,
                        "Open a verified ordinary writable chat before reviewing its native draft.",
                    );
                    return;
                };
                let Some(title) = self
                    .chats
                    .get(&chat)
                    .map(|c| c.title.clone())
                    .filter(|t| !t.is_empty() && t.chars().count() <= 512)
                else {
                    self.cloud_fail(chat, g, "The current chat could not be verified.");
                    return;
                };
                let op = Op {
                    chat,
                    g,
                    phase: Phase::Reading,
                };
                self.cloud_draft.flow = Some(Flow {
                    op,
                    owner,
                    view,
                    target,
                    authority,
                    title,
                    permit,
                    deadline: Instant::now() + WAIT,
                    dispatched: false,
                    draft: None,
                });
                self.request(
                    Request::CloudDraft(op),
                    json!({"@type":"getChat","chat_id":chat}),
                );
            }
            C::Copy {
                chat,
                generation: g,
                permit,
            } => {
                let Some(f) = self.cloud_draft.flow.as_mut().filter(|f| {
                    f.op.chat == chat
                        && f.op.g == g
                        && f.op.phase == Phase::Review
                        && f.draft.is_some()
                        && f.permit.same(&permit)
                        && permit.current(g)
                }) else {
                    return;
                };
                f.op.phase = Phase::Rechecking;
                f.dispatched = false;
                f.deadline = Instant::now() + WAIT;
                let op = f.op;
                self.request(
                    Request::CloudDraft(op),
                    json!({"@type":"getChat","chat_id":chat}),
                );
            }
            C::ReviewQueue {
                chat,
                generation: g,
                permit,
                text,
            } => {
                let Some(f) = self.cloud_draft.flow.as_ref().filter(|f| {
                    f.op.chat == chat
                        && f.op.g == g
                        && f.op.phase == Phase::Review
                        && f.draft.is_none()
                        && f.permit.same(&permit)
                        && self.cloud_current(f)
                }) else {
                    self.cloud_fail(chat, g, "A current native empty-draft review is required.");
                    return;
                };
                if !crate::cloud_draft::valid_queue_text(&text) {
                    self.cloud_fail(
                        chat,
                        g,
                        "This local text cannot be queued without normalization.",
                    );
                    return;
                }
                // Transfer the exact still-active empty-native review permit
                // without revoking it. All later writes belong to the queue actor.
                let _ = f;
                self.cloud_draft.flow.take();
                self.events
                    .retain(|e| !matches!(e,Event::CloudDraft(v) if v.scope()==(chat,g)));
                self.begin_cloud_queue(chat, g, permit, text);
            }
            C::ConfirmQueue {
                chat,
                generation: g,
                permit,
            } => self.confirm_cloud_queue(chat, g, permit),
            C::Dismiss { generation: g } => {
                self.dismiss_cloud_queue(g);
                if self.cloud_draft.flow.as_ref().is_some_and(|f| f.op.g == g) {
                    self.close_cloud_draft(None);
                }
                self.events
                    .retain(|event| !matches!(event,Event::CloudDraft(e) if e.scope().1==g));
            }
        }
    }
    pub(super) fn allow_cloud_draft_dispatch(&mut self, raw: &Value) -> bool {
        if self.cloud_queue_owns(raw) {
            return self.allow_cloud_queue_dispatch(raw);
        }
        // Unowned remote draft mutation is denied, even if an arbitrary
        // native envelope somehow reaches the queue.
        if kind(raw) == "setChatDraftMessage" {
            return false;
        }
        let owned = raw["@extra"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .and_then(|id| match self.pending.get(&id) {
                Some(Request::CloudDraft(op)) => Some(*op),
                _ => None,
            });
        let Some(op) = owned else {
            return true;
        };
        let valid = self.cloud_draft.flow.as_ref().is_some_and(|f| {
            f.op == op
                && !f.dispatched
                && self.cloud_current(f)
                && Instant::now() < f.deadline
                && *raw == json!({"@type":"getChat","chat_id":op.chat,"@extra":raw["@extra"]})
        });
        if valid {
            self.cloud_draft.flow.as_mut().unwrap().dispatched = true;
        } else {
            self.close_cloud_draft(Some("The exact native draft read was not authorized."));
        }
        valid
    }
    pub(super) fn cloud_draft_reply(&mut self, op: Op, v: &Value) {
        let Some(f) = self
            .cloud_draft
            .flow
            .as_ref()
            .filter(|f| f.op == op && f.dispatched)
        else {
            return;
        };
        if !self.cloud_current(f)
            || Instant::now() >= f.deadline
            || kind(v) != "chat"
            || v["id"].as_i64() != Some(op.chat)
            || v["title"].as_str() != Some(&f.title)
            || v["has_protected_content"] != false
            || v["view_as_topics"] != false
            || self
                .access
                .delivery_fresh_chat(op.chat, f.target, v)
                .is_none()
        {
            self.close_cloud_draft(Some(
                "Could not verify the native draft in the exact current ordinary chat.",
            ));
            return;
        }
        let Some(native) = v.get("draft_message") else {
            self.close_cloud_draft(Some("Telegram did not return a readable draft."));
            return;
        };
        let draft = match crate::cloud_draft::parse(native) {
            Ok(d) => d,
            Err(reason) => {
                self.close_cloud_draft(Some(reason));
                return;
            }
        };
        if op.phase == Phase::Reading {
            let f = self.cloud_draft.flow.as_mut().unwrap();
            f.op.phase = Phase::Review;
            f.dispatched = false;
            f.deadline = Instant::now() + REVIEW;
            f.draft = draft.clone();
            self.events.push_back(Event::CloudDraft(E::Ready {
                chat: op.chat,
                generation: op.g,
                draft,
            }));
        } else if op.phase == Phase::Rechecking {
            let Some(d) = draft.filter(|d| f.draft.as_ref() == Some(d)) else {
                self.close_cloud_draft(Some("The native draft changed. Nothing was copied. Reopen it to review the current text."));
                return;
            };
            // Retain the exact review until the UI dismisses its permit. A
            // newer draft/account/navigation update can still revoke a queued
            // copy before the composer receives it.
            let f = self.cloud_draft.flow.as_mut().unwrap();
            f.op.phase = Phase::Delivering;
            f.dispatched = false;
            f.deadline = Instant::now() + WAIT;
            self.events.push_back(Event::CloudDraft(E::Copy {
                chat: op.chat,
                generation: op.g,
                draft: d,
            }));
        }
    }
    pub(super) fn observe_cloud_draft(&mut self, v: &Value) {
        let Some(f) = self.cloud_draft.flow.as_ref() else {
            return;
        };
        // Do not parse or retain drafts from other chats, even metadata.
        let native = match kind(v) {
            "updateChatDraftMessage" if v["chat_id"].as_i64() == Some(f.op.chat) => {
                v.get("draft_message")
            }
            "updateNewChat" if v["chat"]["id"].as_i64() == Some(f.op.chat) => {
                v["chat"].get("draft_message")
            }
            _ => return,
        };
        let same = f.op.phase != Phase::Reading
            && native
                .and_then(|d| crate::cloud_draft::parse(d).ok())
                .as_ref()
                == Some(&f.draft);
        if !same {
            self.close_cloud_draft(Some("The native draft changed. Reopen it before copying."));
        }
    }
}
