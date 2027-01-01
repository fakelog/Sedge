//! Explicit, manually entered contact card. No device contacts or recipient
//! lookup. One native review and one separately confirmed send; the ordinary
//! composer draft is untouched.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    contact_card::{Card, Command as C, Event as E, Outcome, Permit, Received, Review},
};

#[derive(Default)]
pub(crate) struct ContactCardUi {
    next: u64,
    flow: Option<Flow>,
    pending: Option<Pending>,
    notice: Option<(i64, String)>,
}
struct Flow {
    chat: i64,
    generation: u64,
    session: u64,
    dialog: Option<DialogId>,
    focus: FocusHandle,
    fields: [Entity<InputState>; 3],
    _subscriptions: Vec<Subscription>,
    phase: Phase,
}
enum Phase {
    Editing,
    Checking { card: Card, permit: Permit },
    Reviewed { review: Review, permit: Permit },
    Sending { token: u64, permit: Permit },
    Done(Outcome),
}
struct Pending {
    chat: i64,
    generation: u64,
    token: u64,
    session: u64,
    unknown: bool,
}
impl ContactCardUi {
    pub(crate) fn active(&self) -> bool {
        self.flow.is_some()
    }
    pub(crate) fn active_work(&self) -> bool {
        self.active() || self.pending.is_some()
    }
    pub(crate) fn busy(&self, chat: i64) -> bool {
        self.flow.as_ref().is_some_and(|f| f.chat == chat)
            || self.pending.as_ref().is_some_and(|p| p.chat == chat)
    }
    pub(crate) fn busy_label(&self, chat: i64) -> Option<&str> {
        self.pending
            .as_ref()
            .filter(|p| p.chat == chat)
            .map(|p| {
                if p.unknown {
                    "Contact delivery unverified; do not resend in this session."
                } else {
                    "Waiting for Telegram to confirm the contact card…"
                }
            })
            .or_else(|| {
                self.notice
                    .as_ref()
                    .filter(|(i, _)| *i == chat)
                    .map(|(_, s)| s.as_str())
            })
    }
}
impl Flow {
    fn card(&self, cx: &App) -> Option<Card> {
        let [first, last, phone] = self.fields.each_ref().map(|s| s.read(cx));
        if first.is_composing() || last.is_composing() || phone.is_composing() {
            return None;
        }
        Card::manual(
            first.value().as_ref(),
            last.value().as_ref(),
            phone.value().as_ref(),
        )
    }
    fn revoke(&self) {
        match &self.phase {
            Phase::Checking { permit, .. }
            | Phase::Reviewed { permit, .. }
            | Phase::Sending { permit, .. } => permit.revoke(),
            _ => {}
        }
    }
}
impl Drop for Flow {
    fn drop(&mut self) {
        self.revoke();
    }
}
impl Desktop {
    /// Shared normal-conversation eligibility. The two contextual forms
    /// retain independent fields but can never own review/send together.
    pub(crate) fn reviewed_basic_ui_context(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && !self.cache_busy()
            && !self.profile_switch.pending()
            && self.conversation.chat_id == Some(chat)
            && self.inbox.read(cx).delegate().can_send_reviewed_basic(chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.scoped_chat_busy_without_reviewed_basic(chat)
            && !self.contacts.export_scope_blocked()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.discovery.search.is_some()
            && self.discovery.location.is_none()
            && !self.conversation.is_sending(chat)
            && !self.message_tools.intents.contains_key(&chat)
            && !self.edit_request_in(chat)
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_creation.submitted_in(chat)
            && !self.poll_stop.modal_active()
            && !self.quote_ui.busy()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && !self.voice_recorder.active_work()
            && !self.attachments.switch_busy()
            && !self.exports.busy()
            && !self.bot_keyboard.active()
    }
    fn contact_card_context(&self, chat: i64, cx: &App) -> bool {
        self.reviewed_basic_ui_context(chat, cx) && !self.locations.busy()
    }
    pub(crate) fn may_contact_card(&self, chat: i64, cx: &App) -> bool {
        self.contact_card_context(chat, cx) && !self.contact_cards.active_work()
    }
    pub(crate) fn open_contact_card(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.may_contact_card(chat, cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(generation) = self.contact_cards.next.checked_add(1) else {
            return;
        };
        self.contact_cards.next = generation;
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.stop_outgoing_typing();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.suspend_sponsored(cx);
        let fields = [
            cx.new(|cx| InputState::new(w, cx).placeholder("First name")),
            cx.new(|cx| InputState::new(w, cx).placeholder("Last name (optional)")),
            cx.new(|cx| InputState::new(w, cx).placeholder("+12025550123")),
        ];
        let focus = cx.focus_handle();
        let mut subscriptions = Vec::new();
        for field in &fields {
            subscriptions.push(cx.observe(field, |_, _, cx| cx.notify()));
        }
        subscriptions.push(cx.on_focus_out(&focus, w, move |ui, _, _, cx| {
            if let Some(f) = ui
                .contact_cards
                .flow
                .as_ref()
                .filter(|f| f.generation == generation)
            {
                f.revoke();
                cx.notify();
            }
        }));
        let first = fields[0].clone();
        self.contact_cards.notice = None;
        self.contact_cards.flow = Some(Flow {
            chat,
            generation,
            session: self.session_id(),
            dialog: None,
            focus,
            fields,
            _subscriptions: subscriptions,
            phase: Phase::Editing,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| Panel {
            owner: owner.downgrade(),
            generation,
            _observe: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let close = weak.clone();
            dialog
                .title("Contact card")
                .width(px(420.))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = close.update(cx, |ui, cx| ui.contact_card_dismissed(generation, cx));
                })
                .child(panel.clone())
        });
        self.contact_cards.flow.as_mut().unwrap().dialog = Some(id);
        first.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    fn contact_card_dismissed(&mut self, generation: u64, cx: &mut Context<Self>) {
        if !self
            .contact_cards
            .flow
            .as_ref()
            .is_some_and(|f| f.generation == generation)
        {
            return;
        }
        let f = self.contact_cards.flow.take().unwrap();
        f.revoke();
        if !matches!(f.phase, Phase::Editing | Phase::Done(_)) {
            let _ = self.command(
                Command::ContactCard(C::Cancel {
                    chat_id: f.chat,
                    generation,
                }),
                cx,
            );
        }
        cx.notify();
    }
    pub(crate) fn close_contact_card(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.contact_cards.flow.as_ref() else {
            return;
        };
        let (generation, dialog) = (f.generation, f.dialog);
        self.contact_card_dismissed(generation, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn reset_contact_card(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_contact_card(w, cx);
        self.contact_cards.pending = None;
        self.contact_cards.notice = None;
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn contact_card_fixture_fields(&self) -> Option<[Entity<InputState>; 3]> {
        self.contact_cards.flow.as_ref().map(|f| f.fields.clone())
    }
    fn pane_current(&self, generation: u64, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.contact_cards.flow.as_ref().is_some_and(|f| {
            f.generation == generation
                && f.session == self.session_id()
                && self.contact_card_context(f.chat, cx)
                && f.dialog.is_some()
                && w.has_active_dialog(cx)
                && !w.has_active_sheet(cx)
                && w.is_window_active()
                && w.visibility().is_visible()
                && (!Self::narrow(w) || !self.show_inbox)
                && f.focus.contains_focused(w, cx)
        })
    }
    pub(crate) fn reconcile_contact_card(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.contact_cards.flow.as_ref() else {
            return;
        };
        let prewire = matches!(f.phase, Phase::Checking { .. } | Phase::Reviewed { .. });
        let valid = f.session == self.session_id()
            && self.contact_card_context(f.chat, cx)
            && f.dialog.is_some()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && w.is_window_active()
            && w.visibility().is_visible()
            && (!Self::narrow(w) || !self.show_inbox);
        let lease = match &f.phase {
            Phase::Checking { permit, .. } | Phase::Reviewed { permit, .. } => permit.active(),
            _ => true,
        };
        if !valid || (prewire && !lease) {
            self.close_contact_card(w, cx);
        }
    }
    fn review_contact_card(&mut self, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.pane_current(generation, w, cx) {
            return;
        }
        let f = self.contact_cards.flow.as_ref().unwrap();
        if !matches!(f.phase, Phase::Editing) {
            return;
        }
        let Some(card) = f.card(cx) else {
            return;
        };
        let chat = f.chat;
        let focus = f.focus.clone();
        focus.focus(w, cx);
        let permit = Permit::new(chat, generation);
        if self.command(
            Command::ContactCard(C::Review {
                chat_id: chat,
                generation,
                permit: permit.clone(),
                card: card.clone(),
            }),
            cx,
        ) {
            self.contact_cards.flow.as_mut().unwrap().phase = Phase::Checking { permit, card };
            cx.notify();
        } else {
            permit.revoke();
        }
    }
    fn confirm_contact_card(
        &mut self,
        generation: u64,
        token: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_current(generation, w, cx) || self.contact_cards.pending.is_some() {
            return;
        }
        let f = self.contact_cards.flow.as_ref().unwrap();
        let Phase::Reviewed { review, permit } = &f.phase else {
            return;
        };
        if review.token != token || !permit.active() {
            return;
        }
        let (chat, session, permit, focus) = (f.chat, f.session, permit.clone(), f.focus.clone());
        focus.focus(w, cx);
        if self.command(
            Command::ContactCard(C::Confirm {
                chat_id: chat,
                generation,
                token,
                permit: permit.clone(),
            }),
            cx,
        ) {
            self.contact_cards.pending = Some(Pending {
                chat,
                generation,
                token,
                session,
                unknown: false,
            });
            self.contact_cards.flow.as_mut().unwrap().phase = Phase::Sending { token, permit };
            cx.notify();
        }
    }
    pub(crate) fn receive_contact_card(
        &mut self,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            E::Ready {
                chat_id,
                generation,
                result,
            } => {
                let Some(f) = self.contact_cards.flow.as_ref().filter(|f| {
                    f.chat == chat_id
                        && f.generation == generation
                        && f.session == self.session_id()
                }) else {
                    return;
                };
                let Phase::Checking { card, permit } = &f.phase else {
                    return;
                };
                let phase = match result {
                    Ok(r)
                        if r.token > 0
                            && r.card == *card
                            && permit.active()
                            && self.pane_current(generation, w, cx) =>
                    {
                        Phase::Reviewed {
                            review: r,
                            permit: permit.clone(),
                        }
                    }
                    Err(reason) => Phase::Done(Outcome::Rejected(reason)),
                    _ => {
                        permit.revoke();
                        Phase::Done(Outcome::Rejected(
                            "Contact review could not be verified.".into(),
                        ))
                    }
                };
                self.contact_cards.flow.as_mut().unwrap().phase = phase;
            }
            E::Result {
                chat_id,
                generation,
                token,
                outcome,
            } => {
                let owned = self.contact_cards.pending.as_ref().is_some_and(|p| {
                    p.chat == chat_id
                        && p.generation == generation
                        && p.token == token
                        && p.session == self.session_id()
                        && !p.unknown
                });
                let reviewed = self.contact_cards.flow.as_ref().is_some_and(|f| {
                    f.chat == chat_id
                        && f.generation == generation
                        && f.session == self.session_id()
                        && matches!(&f.phase,Phase::Reviewed{review,..}if review.token==token)
                });
                if !owned && !(reviewed && matches!(&outcome, Outcome::Rejected(_))) {
                    return;
                }
                if owned {
                    if matches!(outcome, Outcome::Unverified(_)) {
                        self.contact_cards.pending.as_mut().unwrap().unknown = true;
                    } else {
                        self.contact_cards.pending = None;
                    }
                    self.contact_cards.notice = match &outcome {
                        Outcome::Sent => None,
                        Outcome::Rejected(s) | Outcome::Unverified(s) => Some((chat_id, s.clone())),
                    };
                }
                if let Some(f) = self
                    .contact_cards
                    .flow
                    .as_mut()
                    .filter(|f| f.chat == chat_id && f.generation == generation)
                {
                    if matches!(&f.phase,Phase::Sending{token:t,..}if *t==token) || reviewed {
                        f.phase = Phase::Done(outcome);
                    }
                }
            }
        }
        cx.notify();
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    _observe: Subscription,
}
fn field(state: &Entity<InputState>, id: &'static str, label: &'static str) -> impl IntoElement {
    let input = state.clone();
    v_flex()
        .w_full()
        .gap_1()
        .child(div().text_sm().font_semibold().child(label))
        .on_action(move |_: &gpui_kit::component::input::Enter, w, cx| {
            if input.read(cx).focus_handle(cx).is_focused(w) && input.read(cx).is_composing() {
                input.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(Input::new(state).id(id).aria_label(label))
}
fn detail(id: &'static str, label: &'static str, value: &str, cx: &App) -> impl IntoElement {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .test_support()
                .text_sm()
                .role(Role::Label)
                .aria_value(value.to_owned())
                .child(value.to_owned()),
        )
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = v_flex().min_w_0().gap_3();
        let Some(owner) = self.owner.upgrade() else {
            return root.into_any_element();
        };
        let ui = owner.read(cx);
        let Some(f) = ui
            .contact_cards
            .flow
            .as_ref()
            .filter(|f| f.generation == self.generation)
        else {
            return root.into_any_element();
        };
        let generation = f.generation;
        let weak = self.owner.clone();
        let mut body = v_flex().min_w_0().gap_3();
        let mut primary: Option<AnyElement> = None;
        match &f.phase{
            Phase::Editing=>{
                body=body.child(div().text_sm().child("Enter the details you want to share. Use an international number with + and 7–15 digits. No contacts will be imported."))
                    .child(field(&f.fields[0],"contact-card-first","First name"))
                    .child(field(&f.fields[1],"contact-card-last","Last name (optional)"))
                    .child(field(&f.fields[2],"contact-card-phone","Phone number"));
                let go=weak.clone();
                primary=Some(Button::new("review-contact-card").primary().label("Review contact").disabled(f.card(cx).is_none())
                    .on_click(move|_,w,cx|{let _=go.update(cx,|ui,cx|ui.review_contact_card(generation,w,cx));}).into_any_element());
            }
            Phase::Checking{..}=>body=body.child(div().id("contact-card-checking").test_support().text_sm().child("Checking the current recipient and permission…")),
            Phase::Reviewed{review,..}=>{
                body=body.child(detail("contact-card-recipient","Send to",&review.recipient,cx))
                    .child(detail("contact-card-reviewed-first","First name",review.card.first_name(),cx));
                if !review.card.last_name().is_empty(){body=body.child(detail("contact-card-reviewed-last","Last name",review.card.last_name(),cx));}
                body=body.child(detail("contact-card-reviewed-phone","Phone number",review.card.phone_number(),cx))
                    .child(div().text_sm().child("This shares the displayed name and number with the recipient. It does not add the contact to your address book."));
                let go=weak.clone();let token=review.token;
                primary=Some(Button::new("confirm-contact-card").primary().label("Send contact")
                    .on_click(move|_,w,cx|{let _=go.update(cx,|ui,cx|ui.confirm_contact_card(generation,token,w,cx));}).into_any_element());
            }
            Phase::Sending{..}=>body=body.child(div().id("contact-card-sending").test_support().text_sm().child("Waiting for Telegram to confirm this contact card. Closing does not cancel a submitted send.")),
            Phase::Done(outcome)=>{
                let(reason,id)=match outcome{
                    Outcome::Sent=>("Telegram confirmed the contact card.".to_owned(),"contact-card-sent"),
                    Outcome::Rejected(s)=>(s.clone(),"contact-card-rejected"),
                    Outcome::Unverified(s)=>(s.clone(),"contact-card-unverified")
                };
                body=body.child(div().id(id).test_support().text_sm().role(Role::Label).aria_value(reason.clone()).child(reason));
            }
        }
        let close = weak.clone();
        let height = px((f32::from(w.bounds().size.height) - 240.).clamp(170., 380.));
        root.track_focus(&f.focus)
            .child(
                div()
                    .w_full()
                    .max_h(height)
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .flex_wrap()
                    .child(
                        Button::new("close-contact-card")
                            .label(
                                if matches!(&f.phase, Phase::Sending { .. } | Phase::Done(_)) {
                                    "Close"
                                } else {
                                    "Cancel"
                                },
                            )
                            .on_click(move |_, w, cx| {
                                let _ = close.update(cx, |ui, cx| ui.close_contact_card(w, cx));
                            }),
                    )
                    .when_some(primary, |v, button| v.child(button)),
            )
            .into_any_element()
    }
}
/// Plain native message row; deliberately no clickable number/user links.
pub(crate) fn received_card(message_id: i64, card: &Received, cx: &App) -> AnyElement {
    let c = card.card();
    let name = if c.last_name().is_empty() {
        c.first_name().to_owned()
    } else {
        format!("{} {}", c.first_name(), c.last_name())
    };
    v_flex()
        .id(("received-contact-card", message_id as u64))
        .test_support()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Contact card"),
        )
        .child(
            div()
                .id(("received-contact-name", message_id as u64))
                .test_support()
                .text_sm()
                .font_semibold()
                .role(Role::Label)
                .aria_value(name.clone())
                .child(name),
        )
        .child(
            div()
                .id(("received-contact-phone", message_id as u64))
                .test_support()
                .text_sm()
                .role(Role::Label)
                .aria_value(c.phone_number().to_owned())
                .child(c.phone_number().to_owned()),
        )
        .into_any_element()
}
