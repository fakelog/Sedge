//! A contextual message action. The source selection and reply are local to
//! this dialog; the ordinary composer and its revision are never borrowed.
use crate::{desktop::Desktop, message_actions::Target};
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        input::{Textarea, TextareaState},
        scroll::ScrollableElement as _,
        *,
    },
    *,
};
use std::{collections::HashMap, ops::Range};
use telegram_core::{
    Command, TextDeliveryOutcome as Outcome,
    quote::{Command as C, Event, Permit, Target as Key},
};
#[derive(Default)]
pub(crate) struct QuoteUi {
    sequence: u64,
    flow: Option<Flow>,
    outstanding: HashMap<i64, Key>,
}
impl QuoteUi {
    pub(crate) fn waiting(&self, chat: i64) -> bool {
        self.outstanding.contains_key(&chat)
    }
    pub(crate) fn busy_in(&self, chat: i64) -> bool {
        self.waiting(chat) || self.flow.as_ref().is_some_and(|f| f.key.chat == chat)
    }
    pub(crate) fn busy(&self) -> bool {
        self.flow.is_some() || !self.outstanding.is_empty()
    }
    pub(crate) fn modal_active(&self) -> bool {
        self.flow.is_some()
    }
    pub(crate) fn reset_session(&mut self) {
        // Never recycle a visible dialog generation across worker epochs.
        self.flow.take();
        self.outstanding.clear();
    }
}
struct Flow {
    key: Key,
    session: u64,
    permit: Permit,
    dialog: Option<DialogId>,
    phase: Phase,
}
impl Drop for Flow {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
enum Phase {
    Checking,
    Editing(Inputs),
    Review {
        inputs: Inputs,
        range: Range<usize>,
        reply: String,
        preview: String,
    },
    Submitted,
    Finished(String),
}
struct Inputs {
    token: u64,
    original: String,
    max: usize,
    source: Entity<TextareaState>,
    reply: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}
impl Inputs {
    fn read(&self, cx: &App) -> Option<(Range<usize>, String, String)> {
        let source = self.source.read(cx);
        let reply = self.reply.read(cx);
        if source.is_composing()
            || reply.is_composing()
            || source.value().to_string() != self.original
        {
            return None;
        }
        let range = source.selected_range();
        let selected = self.original.get(range.clone())?;
        let text = reply.value().to_string();
        if selected.is_empty()
            || selected.trim() != selected
            || selected.chars().count() > self.max
            || text.trim() != text
            || telegram_core::validate_draft(&text, &[]).is_err()
        {
            return None;
        }
        Some((range, text, selected.to_owned()))
    }
}
impl Desktop {
    pub(crate) fn offer_quote(&self, t: Target, cx: &App) -> bool {
        self.quote_scope_ui(t, cx) && !self.quote_ui.busy()
    }
    fn quote_scope_ui(&self, t: Target, cx: &App) -> bool {
        self.delivery_scope(t.chat, cx)
            && self.granted(t).is_some_and(|g| g.reply)
            && self.target_message(t).is_some_and(|m| {
                m.is_text
                    && !m.channel_post
                    && telegram_core::read_receipts::server_message_id(m.id)
                    && !m.text.is_empty()
                    && m.formatting.spans().iter().all(|s| {
                        matches!(
                            s.kind,
                            telegram_core::TextKind::Bold
                                | telegram_core::TextKind::Italic
                                | telegram_core::TextKind::Underline
                                | telegram_core::TextKind::Strike
                        )
                    })
                    && !matches!(m.formatting, telegram_core::TextFormatting::Invalid)
            })
            && !self.text_delivery.switch_busy()
            && !self.scoped_chat_busy(t.chat)
            && !self.message_tools.intents.contains_key(&t.chat)
            && !self.attachments.reviewing(t.chat)
            && !self.attachments.picker_in_progress()
            && !self.attachments.active_transfers()
            && !self.cache_busy()
            && !self.exports.busy()
            && !self.conversation.is_sending(t.chat)
            && !self.voice_recorder.active_work()
            && !self.poll_creation.submitted_in(t.chat)
    }
    fn quote_foreground(&self, k: Key, w: &mut Window, cx: &mut App) -> bool {
        self.quote_ui.flow.as_ref().is_some_and(|f| {
            f.key == k && f.session == self.session_id() && f.dialog.is_some() && f.permit.active()
        }) && w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && (!Self::narrow(w) || !self.show_inbox)
    }
    pub(crate) fn open_quote(&mut self, t: Target, w: &mut Window, cx: &mut Context<Self>) {
        if !self.offer_quote(t, cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(generation) = self.quote_ui.sequence.checked_add(1) else {
            return;
        };
        self.quote_ui.sequence = generation;
        let key = Key {
            chat: t.chat,
            message: t.message,
            generation,
        };
        let permit = Permit::new(key);
        if !self.command(
            Command::Quote(C::Open {
                target: key,
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        w.close_dialog(cx);
        self.quote_ui.flow = Some(Flow {
            key,
            session: self.session_id(),
            permit,
            dialog: None,
            phase: Phase::Checking,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let updates = cx.observe(&owner, |_, _, cx| cx.notify());
            QuotePanel {
                owner: owner.downgrade(),
                key,
                _updates: updates,
            }
        });
        let weak = cx.weak_entity();
        let dialog = w.open_dialog(cx, move |d, _, _| {
            let weak = weak.clone();
            d.title("Quote a message")
                .width(px(440.))
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |app, cx| app.dismiss_quote(key, cx));
                })
                .child(panel.clone())
        });
        self.quote_ui.flow.as_mut().unwrap().dialog = Some(dialog);
        cx.notify();
    }
    fn dismiss_quote(&mut self, k: Key, cx: &mut Context<Self>) {
        if self.quote_ui.flow.as_ref().is_some_and(|f| f.key == k) {
            self.quote_ui.flow = None;
            let _ = self.command(Command::Quote(C::Cancel(k)), cx);
            cx.notify();
        }
    }
    pub(crate) fn leave_quote(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((k, d)) = self.quote_ui.flow.as_ref().map(|f| (f.key, f.dialog)) {
            self.dismiss_quote(k, cx);
            if let Some(d) = d {
                w.close_dialog_by_id(d, cx);
            }
        }
    }
    pub(crate) fn reconcile_quote(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let invalid = self.quote_ui.flow.as_ref().is_some_and(|f| {
            f.session != self.session_id()
                || !self.workspace_ready()
                || self.settings.visible()
                || self.scoped_history_active()
                || self.conversation.chat_id != Some(f.key.chat)
                || !w.is_window_active()
                || !w.visibility().is_visible()
                || !w.has_active_dialog(cx)
                || w.has_active_sheet(cx)
                || (Self::narrow(w) && self.show_inbox)
                || (matches!(
                    f.phase,
                    Phase::Checking | Phase::Editing(_) | Phase::Review { .. }
                ) && !self.quote_scope_ui(
                    Target {
                        chat: f.key.chat,
                        message: f.key.message,
                    },
                    cx,
                ))
        });
        if invalid {
            self.leave_quote(w, cx);
        }
    }
    pub(crate) fn receive_quote(&mut self, e: Event, w: &mut Window, cx: &mut Context<Self>) {
        match e {
            Event::Ready {
                target: k,
                token,
                text,
                max,
            } => {
                if !self
                    .quote_ui
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.key == k && matches!(f.phase, Phase::Checking))
                {
                    return;
                }
                let t = Target {
                    chat: k.chat,
                    message: k.message,
                };
                if !self.quote_foreground(k, w, cx)
                    || !self.quote_scope_ui(t, cx)
                    || !self.target_message(t).is_some_and(|m| m.text == text)
                {
                    self.leave_quote(w, cx);
                    return;
                }
                let source = cx.new(|cx| TextareaState::new(w, cx).auto_grow(2, 5));
                source.update(cx, |s, cx| s.set_value(text.clone(), w, cx));
                let reply = cx.new(|cx| {
                    TextareaState::new(w, cx)
                        .auto_grow(2, 4)
                        .placeholder("Write your reply")
                });
                let subscriptions = [
                    cx.observe(&source, |_, _, cx| cx.notify()),
                    cx.observe(&reply, |_, _, cx| cx.notify()),
                ];
                source.update(cx, |s, cx| s.focus(w, cx));
                self.quote_ui.flow.as_mut().unwrap().phase = Phase::Editing(Inputs {
                    token,
                    original: text,
                    max,
                    source,
                    reply,
                    _subscriptions: subscriptions,
                });
            }
            Event::Result { target: k, outcome } => {
                let known = self.quote_ui.outstanding.get(&k.chat) == Some(&k);
                let showing = self.quote_ui.flow.as_ref().is_some_and(|f| f.key == k);
                if !known && !showing {
                    return;
                }
                let note = match outcome {
                    Outcome::Unverified(s) => s,
                    Outcome::Sent => {
                        if known {
                            self.quote_ui.outstanding.remove(&k.chat);
                        }
                        "Telegram confirmed the quoted reply.".into()
                    }
                    Outcome::Rejected(s) => {
                        if known {
                            self.quote_ui.outstanding.remove(&k.chat);
                        }
                        s
                    }
                    Outcome::Scheduled { .. } => {
                        "Unexpected scheduled quote result. Do not resend.".into()
                    }
                };
                if showing {
                    self.quote_ui.flow.as_mut().unwrap().phase = Phase::Finished(note);
                } else {
                    self.message_tools.errors.insert(k.chat, note);
                }
            }
        }
        cx.notify();
    }
    fn review_selection(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) {
        if !self.quote_foreground(k, w, cx)
            || !self.quote_scope_ui(
                Target {
                    chat: k.chat,
                    message: k.message,
                },
                cx,
            )
        {
            return;
        }
        let Some(f) = self.quote_ui.flow.as_mut().filter(|f| f.key == k) else {
            return;
        };
        let Phase::Editing(i) = &f.phase else { return };
        let Some((range, reply, preview)) = i.read(cx) else {
            return;
        };
        let Phase::Editing(inputs) = std::mem::replace(&mut f.phase, Phase::Checking) else {
            unreachable!()
        };
        f.phase = Phase::Review {
            inputs,
            range,
            reply,
            preview,
        };
        cx.notify();
    }
    fn submit_selection(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) {
        if !self.quote_foreground(k, w, cx)
            || self.quote_ui.outstanding.contains_key(&k.chat)
            || !self.quote_scope_ui(
                Target {
                    chat: k.chat,
                    message: k.message,
                },
                cx,
            )
        {
            return;
        }
        let Some(f) = self.quote_ui.flow.as_ref().filter(|f| f.key == k) else {
            return;
        };
        let Phase::Review {
            inputs,
            range,
            reply,
            ..
        } = &f.phase
        else {
            return;
        };
        let command = C::Confirm {
            target: k,
            token: inputs.token,
            range: range.clone(),
            reply: reply.clone(),
        };
        if self.command(Command::Quote(command), cx) {
            self.quote_ui.outstanding.insert(k.chat, k);
            self.quote_ui.flow.as_mut().unwrap().phase = Phase::Submitted;
            cx.notify();
        }
    }
}
struct QuotePanel {
    owner: WeakEntity<Desktop>,
    key: Key,
    _updates: Subscription,
}
impl Render for QuotePanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex()
            .min_w_0()
            .gap_2()
            .id("selected-quote-panel")
            .max_h(px(
                (f32::from(w.bounds().size.height) - 180.).clamp(120., 470.)
            ))
            .overflow_y_scrollbar();
        let Some(owner) = self.owner.upgrade() else {
            return body.child("Session closed.");
        };
        let k = self.key;
        let app = owner.read(cx);
        let Some(f) = app.quote_ui.flow.as_ref().filter(|f| f.key == k) else {
            return body.child("Review closed.");
        };
        let weak = self.owner.clone();
        match &f.phase {
            Phase::Checking => body.child("Checking the original message and your permissions…"),
            Phase::Editing(i) => {
                if !f.permit.active()
                    || !w.is_window_active()
                    || !w.visibility().is_visible()
                    || !app.quote_scope_ui(
                        Target {
                            chat: k.chat,
                            message: k.message,
                        },
                        cx,
                    )
                {
                    return body.child("The message is no longer available.");
                }
                body.child("Select the exact passage to quote.")
                    .child(
                        Textarea::new(&i.source)
                            .readonly(true)
                            .aria_label("Original message. Select a passage."),
                    )
                    .child(Textarea::new(&i.reply).aria_label("Your reply"))
                    .child(
                        h_flex().child(
                            Button::new("review-quote")
                                .primary()
                                .label("Review reply")
                                .disabled(i.read(cx).is_none())
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        weak.update(cx, |app, cx| app.review_selection(k, w, cx));
                                }),
                        ),
                    )
            }
            Phase::Review { preview, reply, .. } => {
                if !f.permit.active()
                    || !w.is_window_active()
                    || !w.visibility().is_visible()
                    || !app.quote_scope_ui(
                        Target {
                            chat: k.chat,
                            message: k.message,
                        },
                        cx,
                    )
                {
                    return body.child("The message is no longer available.");
                }
                let back = self.owner.clone();
                body.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Selected passage"),
                )
                .child(preview.clone())
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Your reply"),
                )
                .child(reply.clone())
                .child(
                    h_flex()
                        .gap_2()
                        .child(Button::new("change-quote").ghost().label("Back").on_click(
                            move |_, _, cx| {
                                let _ = back.update(cx, |app, cx| {
                                    if let Some(f) = app.quote_ui.flow.as_mut().filter(|f| {
                                        f.key == k && matches!(f.phase, Phase::Review { .. })
                                    }) {
                                        if let Phase::Review { inputs, .. } =
                                            std::mem::replace(&mut f.phase, Phase::Checking)
                                        {
                                            f.phase = Phase::Editing(inputs);
                                        }
                                        cx.notify();
                                    }
                                });
                            },
                        ))
                        .child(
                            Button::new("send-quote")
                                .primary()
                                .label("Send reply")
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        weak.update(cx, |app, cx| app.submit_selection(k, w, cx));
                                }),
                        ),
                )
            }
            Phase::Submitted => body.child("Waiting for Telegram. Do not resend."),
            Phase::Finished(s) => body.child(s.clone()),
        }
    }
}

#[cfg(test)]
impl Desktop {
    pub(crate) fn quote_editors(&self) -> Option<(Entity<TextareaState>, Entity<TextareaState>)> {
        let Phase::Editing(i) = &self.quote_ui.flow.as_ref()?.phase else {
            return None;
        };
        Some((i.source.clone(), i.reply.clone()))
    }
}
