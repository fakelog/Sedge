//! An explicit, native-authorized poll stop review. Neither clicking Stop nor
//! receiving an unverified response changes the actual poll's closed state.
use crate::{desktop::Desktop, message_actions::Target};
use gpui_kit::{
    component::{button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashMap;
use telegram_core::{Command, Message, Poll, PollStopOutcome};

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    poll_id: String,
    revision: u64,
}
impl Stamp {
    fn of(p: &Poll) -> Self {
        Self {
            poll_id: p.id.clone(),
            revision: p.revision,
        }
    }
    fn matches(&self, p: &Poll) -> bool {
        self.poll_id == p.id && self.revision == p.revision
    }
}
enum Phase {
    Checking,
    Ready(u64),
    Failed(String),
    Submitted,
}
struct Review {
    serial: u64,
    target: Target,
    stamp: Stamp,
    dialog: Option<DialogId>,
    phase: Phase,
}
struct Submission {
    generation: u64,
    token: u64,
    stamp: Stamp,
    cancel_requested: bool,
    uncertain: Option<String>,
    verified_closed: bool,
    observed_closed: bool,
}
impl Submission {
    fn status(&self) -> String {
        if let Some(reason) = &self.uncertain {
            format!(
                "Poll stop not confirmed. {reason} The poll stays locked until this session ends."
            )
        } else if self.verified_closed {
            "Telegram confirmed the stop. Waiting for the updated poll…".into()
        } else {
            "Waiting for Telegram to confirm the poll stop…".into()
        }
    }
}
#[derive(Default)]
pub(crate) struct PollStopTools {
    sequence: u64,
    review: Option<Review>,
    pending: HashMap<Target, Submission>,
    errors: HashMap<Target, (String, String)>,
}
impl PollStopTools {
    pub(crate) fn switch_busy(&self) -> bool {
        self.modal_active() || !self.pending.is_empty()
    }

    pub(crate) fn modal_active(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.dialog.is_some())
    }
    pub(crate) fn blocks_typing(&self, chat: i64) -> bool {
        self.modal_active() || self.pending.keys().any(|t| t.chat == chat)
    }
    fn visible(&self, serial: u64) -> Option<&Review> {
        self.review
            .as_ref()
            .filter(|r| r.serial == serial && r.dialog.is_some())
    }
    fn pending_for(&self, poll_id: &str) -> Option<&Submission> {
        self.pending.values().find(|p| p.stamp.poll_id == poll_id)
    }
    pub(crate) fn busy(&self, p: &Poll) -> bool {
        self.pending_for(&p.id).is_some()
    }
    pub(crate) fn status(&self, p: &Poll) -> Option<String> {
        self.pending_for(&p.id).map(Submission::status)
    }
    pub(crate) fn error(&self, t: Target, p: &Poll) -> Option<&str> {
        self.errors
            .get(&t)
            .filter(|(id, _)| id == &p.id)
            .map(|(_, e)| e.as_str())
    }
    pub(crate) fn observe(&mut self, m: &Message) {
        let t = Target::of(m);
        if self
            .errors
            .get(&t)
            .is_some_and(|(id, _)| m.poll.as_ref().is_none_or(|p| &p.id != id || p.is_closed))
        {
            self.errors.remove(&t);
        }
        if let Some(p) = m.poll.as_ref().filter(|p| p.is_closed && !p.pending) {
            for stop in self
                .pending
                .values_mut()
                .filter(|s| s.stamp.poll_id == p.id)
            {
                stop.observed_closed = true;
            }
            self.pending
                .retain(|_, s| !(s.verified_closed && s.observed_closed && s.uncertain.is_none()));
        }
    }
}
impl Desktop {
    fn poll_stop_scope(&self, t: Target) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(t.chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.text_delivery.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.exports.busy()
            && self.target_message(t).is_some()
    }
    fn stop_current(&self, t: Target, stamp: &Stamp) -> Option<&Poll> {
        if !self.poll_stop_scope(t) {
            return None;
        }
        self.target_message(t)?.poll.as_ref().filter(|p| {
            stamp.matches(p)
                && p.revision != 0
                && !p.is_closed
                && p.may_request_stop
                && !self.polls.busy(t, p)
                && !self.poll_stop.busy(p)
        })
    }
    pub(crate) fn may_request_poll_stop(&self, t: Target, p: &Poll) -> bool {
        !self.poll_stop.modal_active() && self.stop_current(t, &Stamp::of(p)).is_some()
    }
    pub(crate) fn request_poll_stop(&mut self, t: Target, w: &mut Window, cx: &mut Context<Self>) {
        if self.granted(t).is_none()
            || self.poll_stop.modal_active()
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(p) = self.target_message(t).and_then(|m| m.poll.as_ref()) else {
            return;
        };
        let stamp = Stamp::of(p);
        if self.stop_current(t, &stamp).is_none() {
            return;
        }
        let Some(serial) = self.poll_stop.sequence.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::RequestPollStop {
                chat_id: t.chat,
                message_id: t.message,
                poll_id: stamp.poll_id.clone(),
                revision: stamp.revision,
                generation: serial,
            },
            cx,
        ) {
            return;
        }
        self.poll_stop.sequence = serial;
        self.poll_stop.errors.remove(&t);
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.poll_stop.review = Some(Review {
            serial,
            target: t,
            stamp,
            dialog: None,
            phase: Phase::Checking,
        });
        let owner = cx.entity();
        let body = cx.new(|cx| {
            let subscription = cx.observe(&owner, |_, _, cx| cx.notify());
            StopPanel {
                owner: owner.downgrade(),
                serial,
                _subscription: subscription,
            }
        });
        let footer = cx.new(|cx| {
            let subscription = cx.observe(&owner, |_, _, cx| cx.notify());
            StopFooter {
                owner: owner.downgrade(),
                serial,
                _subscription: subscription,
            }
        });
        w.close_dialog(cx);
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Stop poll?")
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.dismiss_poll_stop(serial, cx));
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        self.poll_stop.review.as_mut().unwrap().dialog = Some(dialog);
        cx.notify();
    }

    pub(crate) fn poll_stop_ready(
        &mut self,
        t: Target,
        poll_id: String,
        revision: u64,
        generation: u64,
        result: Result<u64, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stamp = Stamp { poll_id, revision };
        let Some(review) = self
            .poll_stop
            .visible(generation)
            .filter(|r| r.target == t && r.stamp == stamp && matches!(r.phase, Phase::Checking))
        else {
            return;
        };
        if !self.poll_stop_scope(t) || !w.has_active_dialog(cx) {
            let serial = review.serial;
            self.close_poll_stop(serial, w, cx);
            return;
        }
        let phase = match result {
            Ok(token) if token != 0 && self.stop_current(t, &stamp).is_some() => {
                Phase::Ready(token)
            }
            Ok(_) => {
                let _ = self.command(
                    Command::CancelPollStop {
                        chat_id: t.chat,
                        generation,
                    },
                    cx,
                );
                Phase::Failed("The poll changed or Telegram returned an invalid stop grant. Reopen Message actions to review again.".into())
            }
            Err(reason) => Phase::Failed(reason),
        };
        self.poll_stop.review.as_mut().unwrap().phase = phase;
        cx.notify();
    }

    fn confirm_poll_stop(
        &mut self,
        serial: u64,
        token: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self
            .poll_stop
            .visible(serial)
            .filter(|r| matches!(r.phase,Phase::Ready(t)if t==token))
        else {
            return;
        };
        let t = review.target;
        let stamp = review.stamp.clone();
        let poll_id = stamp.poll_id.clone();
        if self.stop_current(t, &stamp).is_none()
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        if self.command(
            Command::ConfirmPollStop {
                chat_id: t.chat,
                message_id: t.message,
                poll_id: stamp.poll_id.clone(),
                revision: stamp.revision,
                generation: serial,
                token,
            },
            cx,
        ) {
            self.poll_stop.pending.insert(
                t,
                Submission {
                    generation: serial,
                    token,
                    stamp,
                    cancel_requested: false,
                    uncertain: None,
                    verified_closed: false,
                    observed_closed: false,
                },
            );
            self.poll_stop.review.as_mut().unwrap().phase = Phase::Submitted;
        } else {
            let reason = self
                .error
                .take()
                .unwrap_or_else(|| "Poll stop is no longer available.".into());
            let _ = self.command(
                Command::CancelPollStop {
                    chat_id: t.chat,
                    generation: serial,
                },
                cx,
            );
            self.poll_stop.review.as_mut().unwrap().phase = Phase::Failed(reason);
        }
        self.remeasure_stopped_poll(t, &poll_id, cx);
    }

    pub(crate) fn poll_stop_result(
        &mut self,
        t: Target,
        poll_id: String,
        revision: u64,
        generation: u64,
        token: u64,
        outcome: PollStopOutcome,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stamp = Stamp { poll_id, revision };
        let Some(pending) = self
            .poll_stop
            .pending
            .get(&t)
            .filter(|p| p.stamp == stamp && p.generation == generation && p.token == token)
        else {
            return;
        };
        if pending.uncertain.is_some() || pending.verified_closed {
            return;
        }
        let observed_closed = pending.observed_closed;
        let source_visible = self
            .conversation
            .messages
            .iter()
            .any(|m| m.poll.as_ref().is_some_and(|p| p.id == stamp.poll_id));
        let review_visible = self.poll_stop.visible(generation).is_some_and(|r| {
            r.target == t && r.stamp == stamp && matches!(r.phase, Phase::Submitted)
        });
        match outcome {
            PollStopOutcome::Closed => {
                if observed_closed || !source_visible {
                    self.poll_stop.pending.remove(&t);
                    if review_visible {
                        self.close_poll_stop(generation, w, cx);
                    }
                } else {
                    // Even a definitive terminal result cannot manufacture
                    // closed timeline presentation ahead of the native message.
                    self.poll_stop.pending.get_mut(&t).unwrap().verified_closed = true;
                }
            }
            PollStopOutcome::Rejected(reason) => {
                self.poll_stop.pending.remove(&t);
                self.poll_stop
                    .errors
                    .insert(t, (stamp.poll_id.clone(), reason.clone()));
                if review_visible {
                    self.poll_stop.review.as_mut().unwrap().phase = Phase::Failed(reason);
                }
            }
            PollStopOutcome::Unverified(reason) => {
                self.poll_stop.pending.get_mut(&t).unwrap().uncertain = Some(reason);
            }
        }
        self.remeasure_stopped_poll(t, &stamp.poll_id, cx);
    }

    fn remeasure_stopped_poll(&self, t: Target, poll_id: &str, cx: &mut Context<Self>) {
        let rows: Vec<_> = self
            .conversation
            .messages
            .iter()
            .enumerate()
            .filter_map(|(row, m)| {
                ((m.chat_id == t.chat && m.id == t.message)
                    || m.poll.as_ref().is_some_and(|p| p.id == poll_id))
                .then_some(row)
            })
            .collect();
        if !rows.is_empty() {
            self.history.update(cx, |s, cx| {
                for row in rows {
                    s.remeasure_items(row..row + 1, cx);
                }
            });
        }
        cx.notify();
    }
    fn dismiss_poll_stop(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(r) = self.poll_stop.visible(serial) else {
            return;
        };
        let (t, cancel) = (
            r.target,
            matches!(r.phase, Phase::Checking | Phase::Ready(_)),
        );
        self.poll_stop.review = None;
        if cancel {
            let _ = self.command(
                Command::CancelPollStop {
                    chat_id: t.chat,
                    generation: serial,
                },
                cx,
            );
        }
        cx.notify();
    }
    fn close_poll_stop(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.poll_stop.visible(serial).and_then(|r| r.dialog);
        self.dismiss_poll_stop(serial, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    /// Only actual scope navigation requests cancellation of queued work.
    /// A dispatched native stop retains the exact poll-ID lock until native
    /// confirmation, rejection before dispatch, or session teardown.
    pub(crate) fn leave_poll_stop_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let chat = self
            .poll_stop
            .review
            .as_ref()
            .filter(|r| r.dialog.is_some())
            .map(|r| r.target.chat)
            .or(self.conversation.chat_id);
        if let Some(serial) = self
            .poll_stop
            .review
            .as_ref()
            .filter(|r| r.dialog.is_some())
            .map(|r| r.serial)
        {
            self.close_poll_stop(serial, w, cx);
        }
        let Some(chat) = chat else { return };
        let tickets: Vec<_> = self
            .poll_stop
            .pending
            .iter()
            .filter(|(t, p)| {
                t.chat == chat && !p.cancel_requested && !p.verified_closed && p.uncertain.is_none()
            })
            .map(|(t, p)| (*t, p.generation))
            .collect();
        for (t, generation) in tickets {
            if self.command(
                Command::CancelPollStop {
                    chat_id: chat,
                    generation,
                },
                cx,
            ) && let Some(p) = self
                .poll_stop
                .pending
                .get_mut(&t)
                .filter(|p| p.generation == generation)
            {
                p.cancel_requested = true;
            }
        }
    }
    pub(crate) fn reset_poll_stop(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.poll_stop.review.take().and_then(|r| r.dialog);
        self.poll_stop.pending.clear();
        self.poll_stop.errors.clear();
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn reconcile_poll_stop(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self
            .poll_stop
            .review
            .as_ref()
            .filter(|r| r.dialog.is_some())
        else {
            return;
        };
        let serial = r.serial;
        let t = r.target;
        if !self.poll_stop_scope(t) || (Self::narrow(w) && self.show_inbox) {
            self.leave_poll_stop_scope(w, cx);
        } else if matches!(r.phase, Phase::Submitted) && !self.poll_stop.pending.contains_key(&t) {
            self.close_poll_stop(serial, w, cx);
        } else if matches!(r.phase, Phase::Checking | Phase::Ready(_))
            && self.stop_current(t, &r.stamp).is_none()
        {
            let _ = self.command(
                Command::CancelPollStop {
                    chat_id: t.chat,
                    generation: serial,
                },
                cx,
            );
            self.poll_stop.review.as_mut().unwrap().phase =
                Phase::Failed("The poll changed. Reopen Message actions to review again.".into());
            cx.notify();
        }
    }
}

struct StopPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for StopPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let Some(r) = app.poll_stop.visible(self.serial) else {
            return base;
        };
        let question = app
            .target_message(r.target)
            .and_then(|m| m.poll.as_ref())
            .filter(|p| r.stamp.matches(p))
            .map(|p| p.question.clone());
        let content = base
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "In {}",
                        app.inbox
                            .read(cx)
                            .delegate()
                            .title(r.target.chat)
                            .unwrap_or("this chat")
                    )),
            )
            .when_some(question, |v, question| {
                v.child(
                    div()
                        .id("stop-poll-question")
                        .test_support()
                        .role(Role::Label)
                        .aria_value(question.clone())
                        .text_sm()
                        .font_semibold()
                        .child(question),
                )
            });
        match &r.phase{
            Phase::Checking=>content.child(div().id("stop-poll-checking").test_support().text_sm().child("Checking whether Telegram allows stopping this poll…")),
            Phase::Ready(_)=>content.child("People will no longer be able to vote or change their answers. This cannot be undone."),
            Phase::Failed(reason)=>content.child(div().id("stop-poll-error").test_support().text_sm().text_color(cx.theme().danger).child(reason.clone())),
            Phase::Submitted=>content.child(div().id("stop-poll-pending").test_support().text_sm().text_color(cx.theme().muted_foreground)
                .child(app.poll_stop.pending.get(&r.target).map(Submission::status)
                    .unwrap_or_else(||"Waiting for Telegram…".into())))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Closing this review does not cancel a submitted poll stop.")),
        }
    }
}
struct StopFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for StopFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().gap_2().justify_end();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let serial = self.serial;
        let Some(r) = app.poll_stop.visible(serial) else {
            return base;
        };
        let weak = owner.downgrade();
        let base = base.child(
            Button::new("cancel-stop-poll")
                .ghost()
                .label(if matches!(r.phase, Phase::Submitted | Phase::Failed(_)) {
                    "Close"
                } else {
                    "Cancel"
                })
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_poll_stop(serial, w, cx));
                }),
        );
        if let Phase::Ready(token) = r.phase {
            let weak = owner.downgrade();
            base.child(
                Button::new("confirm-stop-poll")
                    .danger()
                    .label("Stop poll")
                    .disabled(app.stop_current(r.target, &r.stamp).is_none())
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| v.confirm_poll_stop(serial, token, w, cx));
                    }),
            )
        } else {
            base
        }
    }
}
