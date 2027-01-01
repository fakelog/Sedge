//! Compact GPUI Kit inline buttons. All callback actions go through a separate
//! review; reply text is plain bot-provided content and links are never opened.
use crate::{desktop::Desktop, message_actions::Target as MessageTarget};
use gpui_kit::{
    component::{button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command, Message,
    bot_keyboard::{Command as C, Event as E, Outcome, Permit, Settlement, Target},
};

struct Lease(Permit);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
enum Phase {
    Checking,
    Review(String),
    Submitted,
    Finished(Outcome),
}
struct Review {
    target: Target,
    serial: u64,
    label: String,
    session: u64,
    lease: Lease,
    dialog: Option<DialogId>,
    phase: Phase,
    settlement: Option<Settlement>,
}
struct Pending {
    target: Target,
    generation: u64,
    session: u64,
}
#[derive(Default)]
pub(crate) struct BotKeyboardUi {
    sequence: u64,
    review: Option<Review>,
    pending: Option<Pending>,
    unverified: bool,
}
impl BotKeyboardUi {
    pub(crate) fn active(&self) -> bool {
        self.review.is_some()
    }
    pub(crate) fn switch_busy(&self) -> bool {
        self.active() || self.pending.is_some() || self.unverified
    }
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(crate) fn reset_session(&mut self) {
        self.revoke();
        // Never reuse an old callback generation in another local profile.
        self.review = None;
        self.pending = None;
        self.unverified = false;
    }
    fn settle(&mut self, t: Target, g: u64, session: u64, result: Settlement) -> bool {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| p.target == t && p.generation == g && p.session == session)
        {
            return false;
        }
        self.pending = None;
        if result == Settlement::Unverified {
            self.unverified = true;
        }
        true
    }
    pub(crate) fn revoke(&self) {
        if let Some(r) = &self.review {
            r.lease.0.revoke();
        }
    }
    fn current(&self, serial: u64) -> Option<&Review> {
        self.review.as_ref().filter(|r| r.serial == serial)
    }
}
fn message_target(t: Target) -> MessageTarget {
    MessageTarget {
        chat: t.chat_id,
        message: t.message_id,
    }
}
fn button_id(t: Target) -> SharedString {
    format!("bot-button-{}-{}-{}", t.message_id, t.row, t.column).into()
}
fn short_label(label: &str) -> String {
    let mut chars = label.chars();
    let mut text = chars.by_ref().take(24).collect::<String>();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}
pub(crate) fn keyboard(
    message: &Message,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> Option<AnyElement> {
    let keyboard = message.bot_keyboard.as_ref()?;
    let app = owner.upgrade()?;
    let enabled = app.read(cx).bot_surface(message.chat_id)
        && !app.read(cx).bot_keyboard.active()
        && !app.read(cx).bot_keyboard.pending();
    let mut list = v_flex().gap_1().min_w_0().mt_2();
    let mut unsupported = false;
    for (r, row) in keyboard.rows.iter().enumerate() {
        let mut strip = h_flex().gap_1().flex_wrap().min_w_0();
        for (c, b) in row.iter().enumerate() {
            let target = Target {
                chat_id: message.chat_id,
                message_id: message.id,
                revision: keyboard.revision,
                row: u16::try_from(r).ok()?,
                column: u16::try_from(c).ok()?,
            };
            let weak = owner.clone();
            unsupported |= !b.callback;
            strip = strip.child(
                Button::new(button_id(target))
                    .small()
                    .outline()
                    .label(short_label(&b.label))
                    .accessibility_label(format!("Bot button: {}", b.label))
                    .tooltip(if b.callback {
                        b.label.clone()
                    } else {
                        format!("{} — unavailable", b.label)
                    })
                    .disabled(!enabled || !b.callback)
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| v.review_bot_callback(target, w, cx));
                    }),
            );
        }
        list = list.child(strip);
    }
    if keyboard.uncertain {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Previous bot response unverified; buttons unavailable for this session."),
        );
    } else if unsupported {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Some bot buttons are unavailable."),
        );
    }
    Some(list.into_any_element())
}
impl Desktop {
    fn bot_surface(&self, chat: i64) -> bool {
        self.workspace_ready()
            && self.connection.as_deref() == Some("Connected")
            && self.conversation.chat_id == Some(chat)
            && !self.conversation.loading
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.edit_request_in(chat)
            && !self
                .message_tools
                .intents
                .get(&chat)
                .is_some_and(|i| matches!(i, crate::message_actions::ComposeIntent::Edit { .. }))
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.poll_creation.modal_active()
            && !self.poll_creation.submitted_in(chat)
            && !self.poll_stop.blocks_typing(chat)
            && !self.polls.blocks_typing(chat)
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.text_delivery.blocks_typing(chat)
            && !self.text_delivery.schedule_edit_native_write_pending()
            && !self.voice_recorder.active_work()
            && !self.attachments.active_transfers()
            && !self.attachments.video_work_active()
            && !self.attachments.album_work_active()
            && !self.attachments.sticker_work_active()
            && !self.attachments.picker_in_progress()
            && !self.exports.busy()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.audio_player.export_scope_blocked()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.discovery.global_open.is_none()
    }
    fn bot_button_label(&self, t: Target) -> Option<&str> {
        self.target_message(message_target(t))?
            .bot_keyboard
            .as_ref()?
            .button(t)
            .filter(|b| b.callback)
            .map(|b| b.label.as_str())
    }
    fn bot_window_scope(&self, chat: i64, w: &mut Window, cx: &mut App) -> bool {
        self.bot_surface(chat)
            && (!Self::narrow(w) || !self.show_inbox)
            && !w.has_active_sheet(cx)
            && w.is_window_active()
            && w.visibility().is_visible()
    }
    pub(crate) fn review_bot_callback(
        &mut self,
        t: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bot_keyboard.active()
            || self.bot_keyboard.pending()
            || w.has_active_dialog(cx)
            || !self.bot_window_scope(t.chat_id, w, cx)
        {
            return;
        }
        let Some(label) = self.bot_button_label(t).map(str::to_owned) else {
            return;
        };
        let Some(serial) = self.bot_keyboard.sequence.checked_add(1) else {
            return;
        };
        let permit = Permit::new();
        if !self.command(
            Command::BotKeyboard(C::Review {
                target: t,
                generation: serial,
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        self.bot_keyboard.sequence = serial;
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.transcript_paging.cancel();
        self.message_tools.selected = None;
        self.bot_keyboard.review = Some(Review {
            target: t,
            serial,
            label,
            session: self.session_id(),
            lease: Lease(permit),
            dialog: None,
            phase: Phase::Checking,
            settlement: None,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| Panel {
            owner: owner.downgrade(),
            serial,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let footer = cx.new(|cx| Footer {
            owner: owner.downgrade(),
            serial,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Bot action")
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.dismiss_bot_callback(serial, cx));
                })
                .child(panel.clone())
                .footer(footer.clone())
        });
        self.bot_keyboard.review.as_mut().unwrap().dialog = Some(dialog);
        cx.notify();
    }
    fn confirm_bot_callback(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self
            .bot_keyboard
            .current(serial)
            .filter(|r| matches!(r.phase, Phase::Review(_)))
        else {
            return;
        };
        let t = r.target;
        if r.session != self.session_id()
            || !self.bot_window_scope(t.chat_id, w, cx)
            || !w.has_active_dialog(cx)
            || self.bot_button_label(t) != Some(r.label.as_str())
        {
            return;
        }
        if self.command(
            Command::BotKeyboard(C::Confirm {
                target: t,
                generation: serial,
            }),
            cx,
        ) {
            self.bot_keyboard.pending = Some(Pending {
                target: t,
                generation: serial,
                session: self.session_id(),
            });
            self.bot_keyboard.review.as_mut().unwrap().phase = Phase::Submitted;
        } else {
            let r = self.bot_keyboard.review.as_mut().unwrap();
            r.lease.0.revoke();
            r.phase = Phase::Finished(Outcome::Changed);
        }
        cx.notify();
    }
    fn dismiss_bot_callback(&mut self, serial: u64, cx: &mut Context<Self>) {
        if self.bot_keyboard.current(serial).is_none() {
            return;
        }
        let r = self.bot_keyboard.review.take().unwrap();
        r.lease.0.revoke();
        let _ = self.command(
            Command::BotKeyboard(C::Dismiss {
                target: r.target,
                generation: serial,
            }),
            cx,
        );
        cx.notify();
    }
    pub(crate) fn close_bot_callback(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((serial, dialog)) = self
            .bot_keyboard
            .review
            .as_ref()
            .map(|r| (r.serial, r.dialog))
        {
            self.dismiss_bot_callback(serial, cx);
            if let Some(id) = dialog {
                w.close_dialog_by_id(id, cx);
            }
        }
    }
    pub(crate) fn reconcile_bot_callback(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.bot_keyboard.review.as_ref() else {
            return;
        };
        if r.session != self.session_id()
            || !w.has_active_dialog(cx)
            || !self.bot_window_scope(r.target.chat_id, w, cx)
        {
            self.close_bot_callback(w, cx);
        } else if matches!(r.phase, Phase::Checking | Phase::Review(_))
            && self.bot_button_label(r.target) != Some(r.label.as_str())
        {
            let r = self.bot_keyboard.review.as_mut().unwrap();
            r.lease.0.revoke();
            r.phase = Phase::Finished(Outcome::Changed);
            cx.notify();
        }
    }
    pub(crate) fn receive_bot_callback(&mut self, e: E, w: &mut Window, cx: &mut Context<Self>) {
        let session = self.session_id();
        if let E::Settled {
            target,
            generation,
            settlement,
        } = &e
        {
            if self
                .bot_keyboard
                .settle(*target, *generation, session, *settlement)
            {
                // A hidden result updates only ownership. If the reviewed
                // dialog remains present, an ambiguous/canceled status is
                // sufficient to make it terminal, never synthesize a reply.
                if let Some(r) = self.bot_keyboard.review.as_mut().filter(|r| {
                    r.target == *target
                        && r.serial == *generation
                        && r.session == session
                        && matches!(r.phase, Phase::Submitted)
                }) {
                    r.settlement = Some(*settlement);
                    match settlement {
                        Settlement::Unverified => r.phase = Phase::Finished(Outcome::Unverified),
                        Settlement::NotDispatched => r.phase = Phase::Finished(Outcome::Changed),
                        Settlement::Answered => {}
                    }
                }
                cx.notify();
            }
            return;
        }
        // The visible answer also proves the corresponding settlement if
        // transport delivery has not yet delivered its content-free event.
        if let E::Finished {
            target,
            generation,
            outcome,
        } = &e
        {
            let settlement = match outcome {
                Outcome::Answer { .. } => Settlement::Answered,
                Outcome::Unverified => Settlement::Unverified,
                Outcome::Changed => Settlement::NotDispatched,
            };
            if self
                .bot_keyboard
                .settle(*target, *generation, session, settlement)
            {
                if let Some(r) = self.bot_keyboard.review.as_mut().filter(|r| {
                    r.target == *target && r.serial == *generation && r.session == session
                }) {
                    r.settlement = Some(settlement);
                }
                cx.notify();
            }
        }
        let (t, g) = match &e {
            E::Review {
                target, generation, ..
            }
            | E::Finished {
                target, generation, ..
            } => (*target, *generation),
            E::Settled { .. } => return,
        };
        let Some(r) = self
            .bot_keyboard
            .current(g)
            .filter(|r| r.target == t && r.session == self.session_id())
        else {
            return;
        };
        if !self.bot_window_scope(t.chat_id, w, cx) || !w.has_active_dialog(cx) {
            return;
        }
        let phase = match e {
            E::Review { bot, label, .. }
                if matches!(r.phase, Phase::Checking)
                    && label == r.label
                    && self.bot_button_label(t) == Some(label.as_str()) =>
            {
                Phase::Review(bot)
            }
            E::Finished { outcome, .. } if !matches!(r.phase, Phase::Finished(_)) => {
                let settlement = match &outcome {
                    Outcome::Answer { .. } => Settlement::Answered,
                    Outcome::Unverified => Settlement::Unverified,
                    Outcome::Changed => Settlement::NotDispatched,
                };
                if r.settlement.is_some_and(|expected| expected != settlement) {
                    return;
                }
                if matches!(outcome, Outcome::Answer { .. } | Outcome::Unverified)
                    && !matches!(r.phase, Phase::Submitted)
                {
                    return;
                }
                Phase::Finished(outcome)
            }
            _ => return,
        };
        self.bot_keyboard.review.as_mut().unwrap().phase = phase;
        cx.notify();
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let Some(r) = owner.read(cx).bot_keyboard.current(self.serial) else {
            return base;
        };
        let base = base.child(
            div()
                .id("bot-action-label")
                .test_support()
                .role(Role::Label)
                .aria_value(r.label.clone())
                .text_sm()
                .font_semibold()
                .child(r.label.clone()),
        );
        match &r.phase {
            Phase::Checking=>base.child(div().id("bot-action-checking").test_support().text_sm().child("Checking this button with Telegram…")),
            Phase::Review(bot)=>base
                .child(div().id("bot-action-peer").test_support().role(Role::Label).aria_value(bot.clone()).text_sm().text_color(cx.theme().muted_foreground).child(format!("Bot: {bot}")))
                .child(div().text_sm().child("This sends the selected button to the bot. The bot may perform an action outside Telegram. Only continue if you intend this action.")),
            Phase::Submitted=>base
                .child(div().id("bot-action-pending").test_support().text_sm().child("Waiting for the bot's answer…"))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Closing this review cannot undo an already sent callback.")),
            Phase::Finished(outcome)=> match outcome {
                Outcome::Changed=>base.child(div().id("bot-action-changed").test_support().text_sm().child("The button or conversation changed, or could not be verified. No callback was sent.")),
                Outcome::Unverified=>base.child(div().id("bot-action-unknown").test_support().text_sm().child("No verified bot answer. The bot may have performed the action. Sedge did not retry.")),
                Outcome::Answer{text,alert,link_omitted}=>base
                    .child(div().id("bot-action-answer-title").test_support().font_semibold().text_sm().child(if *alert{"Bot alert"}else{"Bot response"}))
                    .when(!text.is_empty(),|v|v.child(div().id("bot-action-answer").test_support().role(Role::Label)
                        .aria_value(text.clone()).text_sm().max_h(rems(12.)).overflow_y_scroll().child(text.clone())))
                    .when(*link_omitted,|v|v.child(div().text_sm().text_color(cx.theme().muted_foreground).child("The bot returned a link. Sedge did not open it.")))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("This is the bot's answer, not confirmation of an external action.")),
            }
        }
    }
}
struct Footer {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _updates: Subscription,
}
impl Render for Footer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().gap_2().justify_end();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let serial = self.serial;
        let Some(r) = owner.read(cx).bot_keyboard.current(serial) else {
            return base;
        };
        let weak = owner.downgrade();
        let base = base.child(
            Button::new("close-bot-action")
                .ghost()
                .label(
                    if matches!(r.phase, Phase::Submitted | Phase::Finished(_)) {
                        "Close"
                    } else {
                        "Cancel"
                    },
                )
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_bot_callback(w, cx));
                }),
        );
        if matches!(r.phase, Phase::Review(_)) {
            let weak = owner.downgrade();
            base.child(
                Button::new("confirm-bot-action")
                    .primary()
                    .label("Send to bot")
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| v.confirm_bot_callback(serial, w, cx));
                    }),
            )
        } else {
            base
        }
    }
}
