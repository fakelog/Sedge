//! Add exactly one already loaded saved contact to the current basic group.
use super::{Contact, ContactPanel, Desktop};
use gpui_kit::{
    component::{
        button::*,
        notification::Notification,
        radio::{Radio, RadioGroup},
        scroll::ScrollableElement as _,
        *,
    },
    *,
};
use telegram_core::{
    Command,
    member_add::{Command as C, Event as E, Outcome, Permit},
    members::MemberKind,
};

#[derive(Default)]
pub(super) struct MemberAddUi {
    seq: u64,
    flow: Option<Flow>,
    pending: Option<(u64, u64)>,
    unknown: bool,
}
impl MemberAddUi {
    pub(super) fn visible(&self) -> bool {
        self.flow.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.visible() || self.pending.is_some()
    }
}
struct Flow {
    generation: u64,
    directory: u64,
    chat: i64,
    title: String,
    session: u64,
    permit: Permit,
    candidates: Vec<Contact>,
    selected: Option<Contact>,
    phase: Phase,
}
enum Phase {
    Select,
    Checking,
    Review,
    Pending,
    Done(String),
}
impl Drop for Flow {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
impl Desktop {
    pub(super) fn can_offer_member_add(&self, cx: &App) -> bool {
        !self.contacts.group.busy()
            && !self.contacts.add.busy()
            && !self.contacts.add.unknown
            && self.contact_group_ui_scope(cx)
            && self.contacts.picker.as_ref().is_some_and(|p| {
                let people = p.rows.read(cx).delegate();
                people.rows.iter().take(256).any(|c| people.removable(c))
            })
            && self.conversation.chat_id.is_some_and(|id| {
                self.inbox.read(cx).delegate().member_kind(id) == Some(MemberKind::BasicGroup)
                    && self
                        .inbox
                        .read(cx)
                        .delegate()
                        .title(id)
                        .is_some_and(|title| !title.is_empty())
            })
    }
    fn member_add_foreground(&self, g: u64, w: &mut Window, cx: &mut App) -> bool {
        self.contacts.add.flow.as_ref().is_some_and(|f| {
            f.generation == g
                && f.session == self.session_id()
                && self.conversation.chat_id == Some(f.chat)
                && self.inbox.read(cx).delegate().member_kind(f.chat)
                    == Some(MemberKind::BasicGroup)
                && self.inbox.read(cx).delegate().title(f.chat) == Some(f.title.as_str())
                && self.contact_group_ui_scope(cx)
                && self.contacts.picker.as_ref().is_some_and(|p| {
                    p.generation == f.directory
                        && f.selected
                            .as_ref()
                            .is_none_or(|c| p.rows.read(cx).delegate().rows.contains(c))
                })
        }) && w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
    }
    pub(super) fn open_member_add(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_offer_member_add(cx) || !w.is_window_active() || !w.visibility().is_visible() {
            return;
        }
        let p = self.contacts.picker.as_ref().unwrap();
        let chat = self.conversation.chat_id.unwrap();
        let title = self
            .inbox
            .read(cx)
            .delegate()
            .title(chat)
            .unwrap()
            .to_owned();
        let people = p.rows.read(cx).delegate();
        let candidates = people
            .rows
            .iter()
            .take(256)
            .filter(|c| people.removable(c))
            .cloned()
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return;
        }
        let Some(generation) = self.contacts.add.seq.checked_add(1) else {
            return;
        };
        self.contacts.add.seq = generation;
        self.contacts.add.flow = Some(Flow {
            generation,
            directory: p.generation,
            chat,
            title,
            session: self.session_id(),
            permit: Permit::new(generation),
            candidates,
            selected: None,
            phase: Phase::Select,
        });
        cx.notify();
    }
    pub(super) fn leave_member_add(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.contacts.add.flow.take() {
            if f.permit.active() && !matches!(f.phase, Phase::Select) {
                f.permit.revoke();
                let _ = self.command(
                    Command::MemberAdd(C::Cancel {
                        generation: f.generation,
                    }),
                    cx,
                );
            }
            cx.notify();
        }
    }
    pub(super) fn reconcile_member_add(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.contacts.add.flow.as_ref().is_some_and(|f| {
            !matches!(f.phase, Phase::Done(_)) && !self.member_add_foreground(f.generation, w, cx)
        }) {
            self.leave_member_add(cx);
        }
    }
    fn select_member_add(&mut self, g: u64, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.member_add_foreground(g, w, cx) {
            return;
        }
        let f = self.contacts.add.flow.as_mut().unwrap();
        if !matches!(f.phase, Phase::Select) {
            return;
        }
        if let Some(person) = f.candidates.iter().find(|p| p.user_id == id) {
            f.selected = Some(person.clone());
        }
        cx.notify();
    }
    fn review_member_add(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.member_add_foreground(g, w, cx) {
            return;
        }
        let f = self.contacts.add.flow.as_ref().unwrap();
        if !matches!(f.phase, Phase::Select) {
            return;
        }
        let Some(contact) = f.selected.clone() else {
            return;
        };
        let c = C::Review {
            generation: g,
            directory: f.directory,
            chat: f.chat,
            title: f.title.clone(),
            contact,
            permit: f.permit.clone(),
        };
        if self.command(Command::MemberAdd(c), cx) {
            self.contacts.add.flow.as_mut().unwrap().phase = Phase::Checking;
            cx.notify();
        }
    }
    fn submit_member_add(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.member_add_foreground(g, w, cx)
            || self.contacts.add.pending.is_some()
            || self.contacts.add.unknown
        {
            return;
        }
        let f = self.contacts.add.flow.as_ref().unwrap();
        if !matches!(f.phase, Phase::Review) || !f.permit.active() {
            return;
        }
        let cmd = C::Confirm {
            generation: g,
            permit: f.permit.clone(),
        };
        let session = f.session;
        if self.command(Command::MemberAdd(cmd), cx) {
            self.contacts.add.flow.as_mut().unwrap().phase = Phase::Pending;
            self.contacts.add.pending = Some((g, session));
            cx.notify();
        }
    }
    pub(crate) fn receive_member_add(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            E::Review { generation } => {
                if self.member_add_foreground(generation, w, cx) {
                    let f = self.contacts.add.flow.as_mut().unwrap();
                    if matches!(f.phase, Phase::Checking) && f.permit.active() {
                        f.phase = Phase::Review;
                    }
                }
            }
            E::Settled {
                generation,
                outcome,
            } => {
                let session = self.session_id();
                let visible = self
                    .contacts
                    .add
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.generation == generation && f.session == session);
                let pending = self.contacts.add.pending == Some((generation, session));
                if !visible && !pending {
                    return;
                }
                if pending {
                    self.contacts.add.pending = None;
                }
                let note=match outcome{
                    Outcome::Added=>"Telegram verified the contact is now an ordinary member. No earlier messages were requested for forwarding.".into(),
                    Outcome::NotAdded=>"Telegram reported that the contact was not added. No alternative invitation was sent.".into(),
                    Outcome::Rejected(reason)=>reason,
                    Outcome::Unknown(reason)=>{self.contacts.add.unknown=true;reason},
                };
                if visible {
                    self.contacts.add.flow.as_mut().unwrap().phase = Phase::Done(note);
                } else {
                    w.push_notification(
                        Notification::info(
                            "The member addition finished. Check the group members.",
                        ),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }
}
impl ContactPanel {
    pub(super) fn render_member_add(
        &self,
        app: &Desktop,
        w: &mut Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let f = app.contacts.add.flow.as_ref()?;
        let g = f.generation;
        let cap = px((f32::from(w.bounds().size.height) - 380.).clamp(82., 320.));
        let mut body = v_flex()
            .gap_3()
            .min_w_0()
            .child(div().font_semibold().child("Add a member"))
            .child(div().text_sm().font_semibold().child(f.title.clone()));
        let close = self.owner.clone();
        match &f.phase {
            Phase::Select => {
                let weak = self.owner.clone();
                let ids = f.candidates.iter().map(|c| c.user_id).collect::<Vec<_>>();
                let people = v_flex().max_h(cap).overflow_y_scrollbar().child(
                    RadioGroup::vertical("member-add-choices")
                        .gap_2()
                        .selected_index(
                            f.candidates
                                .iter()
                                .position(|c| Some(c) == f.selected.as_ref()),
                        )
                        .on_change(move |ix, w, cx| {
                            if let Some(id) = ids.get(*ix) {
                                let _ =
                                    weak.update(cx, |ui, cx| ui.select_member_add(g, *id, w, cx));
                            }
                        })
                        .children(f.candidates.iter().map(|person| {
                            Radio::new(("member-add-select", person.user_id as u64))
                                .label(telegram_core::group_creation::label(person))
                        })),
                );
                let owner = self.owner.clone();
                body=body.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Choose one saved contact. Telegram will check whether they can be added."))
                    .child(people).child(h_flex().gap_2().justify_end().child(Button::new("member-add-cancel").ghost().label("Cancel").on_click(move|_,_,cx|{let _=close.update(cx,|ui,cx|ui.leave_member_add(cx));}))
                    .child(Button::new("member-add-review").primary().label("Review addition").disabled(f.selected.is_none()).on_click(move|_,w,cx|{let _=owner.update(cx,|ui,cx|ui.review_member_add(g,w,cx));})));
            }
            Phase::Review => {
                let owner = self.owner.clone();
                body=body.child(div().font_semibold().child(telegram_core::group_creation::label(f.selected.as_ref()?)))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Add this contact as an ordinary member of this group. No earlier messages will be requested for forwarding; no invitation link will be sent."))
                    .child(h_flex().gap_2().justify_end().child(Button::new("member-add-review-cancel").ghost().label("Cancel").on_click(move|_,_,cx|{let _=close.update(cx,|ui,cx|ui.leave_member_add(cx));}))
                    .child(Button::new("member-add-confirm").primary().label("Add member").on_click(move|_,w,cx|{let _=owner.update(cx,|ui,cx|ui.submit_member_add(g,w,cx));})));
            }
            Phase::Checking | Phase::Pending | Phase::Done(_) => {
                let info = match &f.phase {
                    Phase::Checking => "Checking selected contact and current group permissions…",
                    Phase::Pending => "Waiting for Telegram to verify the addition. Do not repeat.",
                    Phase::Done(s) => s,
                    _ => unreachable!(),
                };
                body = body
                    .child(
                        div()
                            .id("member-add-status")
                            .test_support()
                            .role(Role::Label)
                            .aria_value(info.to_owned())
                            .text_sm()
                            .child(info.to_owned()),
                    )
                    .child(
                        h_flex().justify_start().child(
                            Button::new("member-add-back")
                                .ghost()
                                .label("Back to contacts")
                                .on_click(move |_, _, cx| {
                                    let _ = close.update(cx, |ui, cx| ui.leave_member_add(cx));
                                }),
                        ),
                    );
            }
        }
        Some(body.into_any_element())
    }
}
