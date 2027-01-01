//! Account-local contact management with a separate native identity review.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{avatar::Avatar, button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    contact::{
        Contact, ManageCommand as C, ManageEvent as E, ManageOutcome as O, ManageSource,
        ManagedPerson,
    },
};
#[derive(Default)]
pub(crate) struct ContactManagement {
    sequence: u64,
    current: Option<Flow>,
    last_add: Option<(i64, O)>,
}
struct Flow {
    generation: u64,
    source: ManageSource,
    dialog: Option<DialogId>,
    visible: bool,
    cancel_sent: bool,
    person: Option<ManagedPerson>,
    phase: Phase,
}
enum Phase {
    Checking,
    Review,
    Pending,
    Done(O),
}
impl ContactManagement {
    pub(crate) fn busy(&self) -> bool {
        self.current.is_some()
    }
    pub(crate) fn last_add(&self, chat: i64) -> Option<String> {
        if self.current.as_ref().is_some_and(|f| {
            matches!(f.source,ManageSource::PrivateChat{chat_id}if chat_id==chat)
                && matches!(f.phase, Phase::Pending)
        }) {
            return Some("The contact change is awaiting confirmation.".into());
        }
        self.last_add
            .as_ref()
            .filter(|(id, _)| *id == chat)
            .map(|(_, o)| result_text(o, true))
    }
}
pub(super) fn result_text(o: &O, add: bool) -> String {
    match o {
        O::Verified => (if add {
            "Added to saved Telegram contacts."
        } else {
            "Removed from saved Telegram contacts."
        })
        .into(),
        O::Rejected(reason) | O::Unverified(reason) => reason.clone(),
    }
}
impl Desktop {
    pub(crate) fn add_contact_available(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.block_user.busy()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && !self.contact_cards.busy(chat)
            && !self.attachments.video_blocks_person_in(chat)
            && !self.attachments.album_blocks_person_in(chat)
            && !self.attachments.sticker_blocks_person_in(chat)
            && !self.voice_recorder.modal_active()
            && !self.forum_view.active()
            && !self.thread_view.active()
            && !self.contacts.export_scope_blocked()
            && self.conversation.chat_id == Some(chat)
            && self.discovery.search.is_none()
            && self.inbox.read(cx).delegate().can_add_contact(chat)
    }
    fn management_source_current(&self, source: &ManageSource, cx: &App) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.block_user.busy()
            && !self.text_delivery.modal_active()
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && !self.voice_recorder.modal_active()
            && match source {
                ManageSource::Saved {
                    directory_generation,
                    contact,
                } => self.saved_removal_available(*directory_generation, contact, cx),
                ManageSource::PrivateChat { chat_id } => self.add_contact_available(*chat_id, cx),
            }
    }
    pub(crate) fn open_add_contact_review(
        &mut self,
        chat_id: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = ManageSource::PrivateChat { chat_id };
        self.open_contact_management(source, w, cx)
    }
    pub(crate) fn open_remove_contact_review(
        &mut self,
        directory_generation: u64,
        contact: Contact,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_contact_management(
            ManageSource::Saved {
                directory_generation,
                contact,
            },
            w,
            cx,
        )
    }
    fn open_contact_management(
        &mut self,
        source: ManageSource,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.contact_management.busy()
            || !self.management_source_current(&source, cx)
            || !w.has_active_dialog(cx)
        {
            return;
        }
        let Some(generation) = self.contact_management.sequence.checked_add(1) else {
            return;
        };
        let add = matches!(source, ManageSource::PrivateChat { .. });
        if !self.command(
            Command::ManageContact(C::Review {
                generation,
                source: source.clone(),
            }),
            cx,
        ) {
            return;
        }
        self.contact_management.sequence = generation;
        if add {
            self.chat_tools.invalidate();
            w.close_dialog(cx);
            self.dismiss_audio(cx);
            self.dismiss_video(w, cx);
        }
        self.contact_management.current = Some(Flow {
            generation,
            source,
            dialog: None,
            visible: true,
            cancel_sent: false,
            person: None,
            phase: Phase::Checking,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| ReviewPanel {
            owner: owner.downgrade(),
            generation,
            _subscription: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let dismissed = weak.clone();
            dialog
                .title(if add {
                    "Add to contacts?"
                } else {
                    "Remove saved contact?"
                })
                .on_ok(|_, _, _| false)
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = dismissed
                        .update(cx, |v, cx| v.contact_management_dismissed(generation, cx));
                })
        });
        if let Some(f) = self.contact_management.current.as_mut() {
            f.dialog = Some(dialog)
        }
        cx.notify();
    }
    fn confirm_contact_management(
        &mut self,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.contact_management.current.as_ref().filter(|f| {
            f.generation == generation
                && f.visible
                && f.dialog.is_some()
                && matches!(f.phase, Phase::Review)
        }) else {
            return;
        };
        if !self.management_source_current(&f.source, cx) || !w.has_active_dialog(cx) {
            return;
        }
        let Some(reviewed) = f.person.clone() else {
            return;
        };
        if self.command(
            Command::ManageContact(C::Confirm {
                generation,
                reviewed,
            }),
            cx,
        ) {
            self.contact_management.current.as_mut().unwrap().phase = Phase::Pending;
            cx.notify();
        }
    }
    fn contact_management_dismissed(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(f) = self
            .contact_management
            .current
            .as_mut()
            .filter(|f| f.generation == generation && f.visible)
        else {
            return;
        };
        f.visible = false;
        f.dialog = None;
        let pending = matches!(f.phase, Phase::Pending);
        let cancel = !matches!(f.phase, Phase::Done(_)) && !f.cancel_sent;
        f.cancel_sent |= cancel;
        if !pending {
            self.contact_management.current = None;
        }
        if cancel {
            let _ = self.command(Command::ManageContact(C::Cancel { generation }), cx);
        }
        cx.notify();
    }
    fn close_contact_management_dialog(
        &mut self,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = self
            .contact_management
            .current
            .as_ref()
            .filter(|f| f.generation == generation && f.visible)
            .and_then(|f| f.dialog);
        self.contact_management_dismissed(generation, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx)
        }
    }
    pub(crate) fn leave_private_contact_management_scope(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(g) = self
            .contact_management
            .current
            .as_ref()
            .filter(|f| f.visible && matches!(f.source, ManageSource::PrivateChat { .. }))
            .map(|f| f.generation)
        {
            self.close_contact_management_dialog(g, w, cx)
        }
    }
    pub(crate) fn leave_saved_contact_management_scope(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(g) = self
            .contact_management
            .current
            .as_ref()
            .filter(|f| f.visible && matches!(f.source, ManageSource::Saved { .. }))
            .map(|f| f.generation)
        {
            self.close_contact_management_dialog(g, w, cx)
        }
    }
    pub(crate) fn reset_contact_management(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .contact_management
            .current
            .take()
            .and_then(|f| f.dialog)
        {
            w.close_dialog_by_id(id, cx);
        }
        self.contact_management.last_add = None;
    }
    pub(crate) fn receive_contact_management(
        &mut self,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready() {
            return;
        }
        match event {
            E::Review {
                generation,
                source,
                person,
            } => {
                if self.contact_management.current.as_ref().is_some_and(|f| {
                    f.generation == generation
                        && f.source == source
                        && f.visible
                        && matches!(f.phase, Phase::Checking)
                }) && self.management_source_current(&source, cx)
                {
                    let f = self.contact_management.current.as_mut().unwrap();
                    f.person = Some(person);
                    f.phase = Phase::Review;
                    cx.notify();
                } else if self
                    .contact_management
                    .current
                    .as_ref()
                    .is_some_and(|f| f.generation == generation && f.source == source)
                {
                    self.close_contact_management_dialog(generation, w, cx);
                }
            }
            E::Result {
                generation,
                source,
                outcome,
            } => {
                let Some(f) = self.contact_management.current.as_mut().filter(|f| {
                    f.generation == generation
                        && f.source == source
                        && !matches!(f.phase, Phase::Done(_))
                }) else {
                    return;
                };
                let visible = f.visible;
                if visible {
                    f.phase = Phase::Done(outcome.clone());
                } else {
                    self.contact_management.current = None;
                }
                match source {
                    ManageSource::PrivateChat { chat_id } => {
                        self.contact_management.last_add = Some((chat_id, outcome))
                    }
                    ManageSource::Saved {
                        directory_generation,
                        ..
                    } => self.saved_management_result(directory_generation, outcome, w, cx),
                }
                cx.notify();
            }
        }
    }
}
struct ReviewPanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    _subscription: Subscription,
}
impl Render for ReviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return body;
        };
        let app = owner.read(cx);
        let g = self.generation;
        let Some(f) = app
            .contact_management
            .current
            .as_ref()
            .filter(|f| f.generation == g && f.visible && app.workspace_ready())
        else {
            return body;
        };
        let add = matches!(f.source, ManageSource::PrivateChat { .. });
        let body = body.when_some(f.person.as_ref(), |b, p| {
            b.child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(Avatar::new().name(p.name.clone()).with_size(px(44.)))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(div().font_semibold().child(p.name.clone()))
                            .when_some(p.username.as_ref(), |d, u| {
                                d.child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("@{u}")),
                                )
                            }),
                    ),
            )
        });
        let weak = owner.downgrade();
        let close = weak.clone();
        let footer = h_flex().justify_end().gap_2().child(
            Button::new("cancel-contact-management")
                .label(match f.phase {
                    Phase::Pending => "Close",
                    Phase::Done(_) => "Done",
                    _ => "Cancel",
                })
                .on_click(move |_, w, cx| {
                    let _ = close.update(cx, |v, cx| v.close_contact_management_dialog(g, w, cx));
                }),
        );
        match &f.phase{
            Phase::Checking=>body.child("Checking the Telegram contact identity…").child(footer),
            Phase::Review=>{
                let confirm=Button::new("confirm-contact-management").label(if add{"Add contact"}else{"Remove contact"})
                    .when(add,|b|b.primary()).when(!add,|b|b.danger()).disabled(!app.management_source_current(&f.source,cx))
                    .on_click(move|_,w,cx|{let _=weak.update(cx,|v,cx|v.confirm_contact_management(g,w,cx));});
                body.child(div().text_sm().child(if add{
                    "Save this existing Telegram user using their displayed name. No address book, phone number or message is sent. Your existing contact-based privacy rules still apply; Sedge requests no phone-sharing exception."
                }else{
                    "Remove this person from your saved Telegram contacts. Their chat and history remain. This does not block or report them. Existing contact-based privacy rules still apply."
                })).child(div().text_xs().text_color(cx.theme().muted_foreground).child("Sedge will recheck their identity and contact status before requesting the change.")).child(footer.child(confirm))
            }
            Phase::Pending=>body.child(div().id("contact-management-pending").text_sm().child("Waiting for the matching Telegram contact update and current contact state…").test_support())
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Closing cancels an unsent request. If already submitted, verification continues.")).child(footer),
            Phase::Done(outcome)=>body.child(div().id("contact-management-result").text_sm().child(result_text(outcome,add)).test_support()).child(footer),
        }
    }
}
