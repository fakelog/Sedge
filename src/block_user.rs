//! A separate, deliberate main-block-list review from the ordinary chat actions.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{avatar::Avatar, button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    blocked::{BlockUserCommand as C, BlockUserEvent as E, Identity, Outcome},
};

#[derive(Default)]
pub(crate) struct BlockUser {
    sequence: u64,
    current: Option<Flow>,
    last: Option<(i64, Outcome)>,
}
struct Flow {
    chat: i64,
    generation: u64,
    dialog: Option<DialogId>,
    visible: bool,
    cancel_sent: bool,
    identity: Option<Identity>,
    phase: Phase,
}
enum Phase {
    Checking,
    Review,
    Pending,
    Done(Outcome),
}
impl BlockUser {
    pub(crate) fn busy(&self) -> bool {
        self.current.is_some()
    }
    pub(crate) fn pending(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|f| matches!(f.phase, Phase::Pending))
    }
    pub(crate) fn last_for(&self, chat: i64) -> Option<String> {
        if self
            .current
            .as_ref()
            .is_some_and(|f| f.chat == chat && matches!(f.phase, Phase::Pending))
        {
            return Some("The block request is awaiting server-list verification.".into());
        }
        self.last
            .as_ref()
            .filter(|(c, _)| *c == chat)
            .map(|(_, r)| outcome_text(r))
    }
}
fn outcome_text(r: &Outcome) -> String {
    match r {
        Outcome::Verified => "Account blocked. The main block list was verified.".into(),
        Outcome::Rejected(reason) | Outcome::Unverified(reason) => reason.clone(),
    }
}
impl Desktop {
    fn block_context_available(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.forum_view.active()
            && !self.thread_view.active()
            && !self.contacts.export_scope_blocked()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.contact_management.busy()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && !self.contact_cards.busy(chat)
            && !self.attachments.video_blocks_person_in(chat)
            && !self.attachments.album_blocks_person_in(chat)
            && !self.attachments.sticker_blocks_person_in(chat)
            && !self.voice_recorder.modal_active()
            && self.conversation.chat_id == Some(chat)
            && self.discovery.search.is_none()
            && self.inbox.read(cx).delegate().can_block_user(chat)
    }
    pub(crate) fn can_start_block_user(&self, chat: i64, cx: &App) -> bool {
        self.block_context_available(chat, cx) && self.block_user.current.is_none()
    }
    pub(crate) fn open_context_block(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        // This control belongs to the currently shown Chat actions dialog.
        if !self.can_start_block_user(chat, cx) || !w.has_active_dialog(cx) {
            return;
        }
        let Some(generation) = self.block_user.sequence.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::BlockUser(C::Review {
                chat_id: chat,
                generation,
            }),
            cx,
        ) {
            return;
        }
        self.block_user.sequence = generation;
        self.chat_tools.invalidate();
        w.close_dialog(cx);
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.block_user.current = Some(Flow {
            chat,
            generation,
            dialog: None,
            visible: true,
            cancel_sent: false,
            identity: None,
            phase: Phase::Checking,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| BlockPanel {
            owner: owner.downgrade(),
            generation,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let dismissed = weak.clone();
            dialog
                .title("Block user?")
                .on_ok(|_, _, _| false)
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = dismissed
                        .update(cx, |v, cx| v.context_block_dialog_dismissed(generation, cx));
                })
        });
        if let Some(f) = self.block_user.current.as_mut() {
            f.dialog = Some(dialog)
        }
        cx.notify();
    }
    fn confirm_context_block(&mut self, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.block_user.current.as_ref().filter(|f| {
            f.generation == generation
                && f.visible
                && f.dialog.is_some()
                && matches!(f.phase, Phase::Review)
        }) else {
            return;
        };
        if !self.block_context_available(f.chat, cx) || !w.has_active_dialog(cx) {
            return;
        }
        let chat_id = f.chat;
        let Some(reviewed) = f.identity.clone() else {
            return;
        };
        if self.command(
            Command::BlockUser(C::Confirm {
                chat_id,
                generation,
                reviewed,
            }),
            cx,
        ) {
            self.block_user.current.as_mut().unwrap().phase = Phase::Pending;
            cx.notify();
        }
    }
    fn context_block_dialog_dismissed(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(f) = self
            .block_user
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
        let chat_id = f.chat;
        if !pending {
            self.block_user.current = None;
        }
        if cancel {
            let _ = self.command(
                Command::BlockUser(C::Cancel {
                    chat_id,
                    generation,
                }),
                cx,
            );
        }
        cx.notify();
    }
    fn close_context_block_dialog(
        &mut self,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = self
            .block_user
            .current
            .as_ref()
            .filter(|f| f.generation == generation && f.visible)
            .and_then(|f| f.dialog);
        self.context_block_dialog_dismissed(generation, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx)
        }
    }
    pub(crate) fn leave_context_block_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self
            .block_user
            .current
            .as_ref()
            .filter(|f| f.visible)
            .map(|f| f.generation)
        {
            self.close_context_block_dialog(g, w, cx);
        }
    }
    pub(crate) fn reset_context_block(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.block_user.current.take().and_then(|f| f.dialog) {
            w.close_dialog_by_id(id, cx);
        }
        self.block_user.last = None;
    }
    pub(crate) fn receive_context_block(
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
                chat_id,
                generation,
                identity,
            } => {
                if self.block_user.current.as_ref().is_some_and(|f| {
                    f.chat == chat_id
                        && f.generation == generation
                        && f.visible
                        && matches!(f.phase, Phase::Checking)
                }) && self.block_context_available(chat_id, cx)
                {
                    let f = self.block_user.current.as_mut().unwrap();
                    f.identity = Some(identity);
                    f.phase = Phase::Review;
                    cx.notify();
                } else if self
                    .block_user
                    .current
                    .as_ref()
                    .is_some_and(|f| f.chat == chat_id && f.generation == generation)
                {
                    self.close_context_block_dialog(generation, w, cx);
                }
            }
            E::Result {
                chat_id,
                generation,
                outcome,
            } => {
                let Some(f) = self.block_user.current.as_mut().filter(|f| {
                    f.chat == chat_id
                        && f.generation == generation
                        && !matches!(f.phase, Phase::Done(_))
                }) else {
                    return;
                };
                self.block_user.last = Some((chat_id, outcome.clone()));
                if f.visible {
                    f.phase = Phase::Done(outcome);
                } else {
                    // Cancellation may be too late after dispatch. A hidden
                    // exact flow still settles only its original conversation.
                    self.block_user.current = None;
                }
                cx.notify();
            }
        }
    }
}

struct BlockPanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    _updates: Subscription,
}
impl Render for BlockPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return body;
        };
        let app = owner.read(cx);
        let g = self.generation;
        let Some(f) = app
            .block_user
            .current
            .as_ref()
            .filter(|f| f.generation == g && f.visible && app.workspace_ready())
        else {
            return body;
        };
        let weak = owner.downgrade();
        let body = body.when_some(f.identity.as_ref(), |b, i| {
            b.child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(Avatar::new().name(i.name.clone()).with_size(px(44.)))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(div().font_semibold().child(i.name.clone()))
                            .when_some(i.username.as_ref(), |d, u| {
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
        let closing = weak.clone();
        let footer = h_flex().justify_end().gap_2().child(
            Button::new("cancel-block-user")
                .label(match f.phase {
                    Phase::Pending => "Close",
                    Phase::Done(_) => "Done",
                    _ => "Cancel",
                })
                .on_click(move |_, w, cx| {
                    let _ = closing.update(cx, |v, cx| v.close_context_block_dialog(g, w, cx));
                }),
        );
        match &f.phase {
            Phase::Checking=>body.child("Checking the user’s identity…").child(footer),
            Phase::Review=>body.child(div().text_sm().child("They won’t be able to message you or view your status, profile photo or stories through Telegram’s main block list. This does not report spam or delete message history."))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Sedge will recheck the exact user and verify the server list."))
                .child(footer.child(Button::new("confirm-block-user").danger().label("Block user")
                    .disabled(!app.block_context_available(f.chat,cx)).on_click(move|_,w,cx|{let _=weak.update(cx,|v,cx|v.confirm_context_block(g,w,cx));}))),
            Phase::Pending=>body.child(div().id("block-user-pending").text_sm().child("Checking the account and server block list…").test_support())
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Closing cancels an unsent request. If already submitted, verification continues."))
                .child(footer),
            Phase::Done(outcome)=>body.child(div().id("block-user-result").text_sm()
                .when(!matches!(outcome,Outcome::Verified),|d|d.text_color(cx.theme().muted_foreground))
                .child(outcome_text(outcome)).test_support()).child(footer)
        }
    }
}
