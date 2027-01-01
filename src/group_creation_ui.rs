//! New private group is a progressive step inside the current Contacts panel.
//! No contact-directory request is made by this flow.
use super::{Contact, ContactPanel, Desktop};
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        input::{Input, InputState},
        notification::Notification,
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashSet;
use telegram_core::{
    Command,
    group_creation::{self as gc, Command as C, Event as E, Outcome, Permit, Review},
};
#[derive(Default)]
pub(super) struct GroupUi {
    sequence: u64,
    flow: Option<Flow>,
    pending: Option<(u64, u64)>,
    unknown: bool,
}
impl GroupUi {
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
    session: u64,
    permit: Permit,
    offered: Vec<Contact>,
    phase: Phase,
}
impl Drop for Flow {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
struct Form {
    grant: Review,
    name: Entity<InputState>,
    selected: HashSet<i64>,
    _changed: Subscription,
}
#[derive(Clone, PartialEq, Eq)]
struct Draft {
    title: String,
    selected: Vec<Contact>,
}
enum Phase {
    Loading,
    Editing(Form),
    Review(Form, Draft),
    Pending,
    Done(String),
}
impl Form {
    fn draft(&self, cx: &App) -> Option<Draft> {
        let input = self.name.read(cx);
        let title = input.value().to_string();
        if input.is_composing()
            || !gc::valid_title(&title)
            || self.selected.is_empty()
            || self.selected.len() > self.grant.chosen_limit
        {
            return None;
        }
        let selected = self
            .grant
            .candidates
            .iter()
            .filter(|c| self.selected.contains(&c.user_id))
            .cloned()
            .collect::<Vec<_>>();
        (selected.len() == self.selected.len()).then_some(Draft { title, selected })
    }
}
impl Desktop {
    pub(crate) fn contact_group_modal_active(&self) -> bool {
        self.contacts.group.visible() || self.contacts.add.visible()
    }
    pub(crate) fn contact_group_busy(&self) -> bool {
        self.contacts.group.busy() || self.contacts.add.busy()
    }
    pub(super) fn contact_group_ui_scope(&self, cx: &App) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && !self.folder_ui.busy()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.quote_ui.busy()
            && !self.poll_voters_ui.active()
            && !self.text_delivery.switch_busy()
            && !self.poll_creation.switch_busy()
            && !self.poll_stop.switch_busy()
            && !self.chat_tools.switch_busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.voice_recorder.active_work()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.switch_busy()
            && !self.exports.busy()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.audio_player.export_scope_blocked()
            && !self.attachments.picker_in_progress()
            && !self.attachments.active_transfers()
            && !self.cache_busy()
            && !self.contact_cards.active_work()
            && !self.locations.busy()
            && !self.edit_lane_busy()
            && self.contacts.picker.as_ref().is_some_and(|p| {
                p.dialog.is_some()
                    && !p.manage
                    && !p.loading
                    && !p.editing
                    && p.query.is_empty()
                    && p.error.is_none()
                    && p.opening.is_none()
                    && p.rows.read(cx).delegate().rows.iter().any(|c| c.can_remove)
            })
    }
    pub(super) fn can_offer_group_creation(&self, cx: &App) -> bool {
        !self.contacts.group.busy()
            && !self.contacts.add.busy()
            && !self.contacts.group.unknown
            && self.contact_group_ui_scope(cx)
    }
    fn group_foreground(&self, g: u64, w: &mut Window, cx: &mut App) -> bool {
        self.contacts.group.flow.as_ref().is_some_and(|f| {
            f.generation == g
                && f.session == self.session_id()
                && self.contacts.picker.as_ref().is_some_and(|p| {
                    p.generation == f.directory
                        && f.offered
                            .iter()
                            .all(|c| p.rows.read(cx).delegate().rows.contains(c))
                })
                && self.contact_group_ui_scope(cx)
        }) && w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
    }
    pub(super) fn open_group_creation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_offer_group_creation(cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let p = self.contacts.picker.as_ref().unwrap();
        let offered = p
            .rows
            .read(cx)
            .delegate()
            .rows
            .iter()
            .take(gc::MAX_CANDIDATES)
            .filter(|c| c.can_remove)
            .cloned()
            .collect::<Vec<_>>();
        if offered.is_empty() {
            return;
        }
        let directory = p.generation;
        let Some(generation) = self.contacts.group.sequence.checked_add(1) else {
            return;
        };
        self.contacts.group.sequence = generation;
        let permit = Permit::new(generation);
        if !self.command(
            Command::GroupCreation(C::Open {
                generation,
                directory,
                visible: offered.clone(),
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        self.stop_outgoing_typing();
        self.contacts.group.flow = Some(Flow {
            generation,
            directory,
            session: self.session_id(),
            permit,
            offered,
            phase: Phase::Loading,
        });
        cx.notify();
    }
    pub(crate) fn leave_contact_group_workflow(&mut self, cx: &mut Context<Self>) {
        self.leave_member_add(cx);
        if let Some(f) = self.contacts.group.flow.take() {
            if f.permit.active() {
                f.permit.revoke();
                let _ = self.command(
                    Command::GroupCreation(C::Cancel {
                        generation: f.generation,
                    }),
                    cx,
                );
            }
            cx.notify();
        }
    }
    pub(crate) fn reconcile_contact_group_workflow(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reconcile_member_add(w, cx);
        if self.contacts.group.flow.as_ref().is_some_and(|f| {
            !matches!(f.phase, Phase::Done(_)) && !self.group_foreground(f.generation, w, cx)
        }) {
            self.leave_contact_group_workflow(cx);
        }
    }
    pub(crate) fn receive_group_creation(
        &mut self,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            E::Ready { generation, result } => {
                if !self.group_foreground(generation, w, cx)
                    || !self
                        .contacts
                        .group
                        .flow
                        .as_ref()
                        .is_some_and(|f| matches!(f.phase, Phase::Loading))
                {
                    return;
                }
                let f = self.contacts.group.flow.as_ref().unwrap();
                match result {
                    Ok(grant)
                        if grant.directory == f.directory
                            && !grant.candidates.is_empty()
                            && grant.chosen_limit > 0
                            && grant.chosen_limit <= gc::MAX_SELECTED
                            && grant.chosen_limit <= grant.candidates.len()
                            && grant.candidates.len() <= gc::MAX_CANDIDATES
                            && grant.candidates.iter().all(|c| f.offered.contains(c))
                            && grant
                                .candidates
                                .iter()
                                .map(|c| c.user_id)
                                .collect::<HashSet<_>>()
                                .len()
                                == grant.candidates.len() =>
                    {
                        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Group name"));
                        let changed = cx.observe(&input, |_, _, cx| cx.notify());
                        input.update(cx, |s, cx| s.focus(w, cx));
                        self.contacts.group.flow.as_mut().unwrap().phase = Phase::Editing(Form {
                            grant,
                            name: input,
                            selected: HashSet::new(),
                            _changed: changed,
                        });
                    }
                    Ok(_) => {
                        self.contacts.group.flow.as_mut().unwrap().phase =
                            Phase::Done("The contact selection could not be verified.".into())
                    }
                    Err(reason) => {
                        self.contacts.group.flow.as_mut().unwrap().phase = Phase::Done(reason)
                    }
                }
            }
            E::Result {
                generation,
                outcome,
            } => {
                let session = self.session_id();
                let visible = self.contacts.group.flow.as_ref().is_some_and(|f| {
                    f.generation == generation
                        && f.session == session
                        && !matches!(f.phase, Phase::Done(_))
                });
                let matching = self.contacts.group.pending == Some((generation, session));
                if !visible && !matching {
                    return;
                }
                if matching {
                    self.contacts.group.pending = None;
                }
                let (note, generic) = match outcome {
                    Outcome::Created {
                        title,
                        added,
                        not_added,
                    } => {
                        let generic = if not_added.is_empty() {
                            "Telegram verified the new group."
                        } else {
                            "Group created; some selected contacts were not added. Check Telegram."
                        };
                        let note = if not_added.is_empty() {
                            format!(
                                "Created {title}. Telegram verified {added} added contacts and will update the chat list."
                            )
                        } else {
                            format!(
                                "Created {title} with {added} added contacts. Telegram could not add:\n{}\nNo invitation links were shared.",
                                not_added.join("\n")
                            )
                        };
                        (note, generic)
                    }
                    Outcome::Rejected(reason) => {
                        (reason, "Group creation was not submitted or was rejected.")
                    }
                    Outcome::Unknown(reason) => {
                        self.contacts.group.unknown = true;
                        (
                            reason,
                            "Telegram could not verify the new group. Check the chat list; do not repeat.",
                        )
                    }
                };
                if visible {
                    self.contacts.group.flow.as_mut().unwrap().phase = Phase::Done(note);
                } else if matching {
                    w.push_notification(Notification::info(generic), cx);
                }
            }
        }
        cx.notify();
    }
    fn toggle_group_member(
        &mut self,
        g: u64,
        id: i64,
        checked: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.group_foreground(g, w, cx) {
            return;
        }
        let Some(Phase::Editing(form)) = self.contacts.group.flow.as_mut().map(|f| &mut f.phase)
        else {
            return;
        };
        if !form.grant.candidates.iter().any(|c| c.user_id == id) {
            return;
        }
        if checked {
            if form.selected.len() < form.grant.chosen_limit {
                form.selected.insert(id);
            }
        } else {
            form.selected.remove(&id);
        }
        cx.notify();
    }
    fn review_group(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.group_foreground(g, w, cx) {
            return;
        }
        let f = self.contacts.group.flow.as_mut().unwrap();
        let Phase::Editing(form) = &f.phase else {
            return;
        };
        let Some(draft) = form.draft(cx) else {
            return;
        };
        let Phase::Editing(form) = std::mem::replace(&mut f.phase, Phase::Loading) else {
            unreachable!()
        };
        f.phase = Phase::Review(form, draft);
        cx.notify();
    }
    fn back_group(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.group_foreground(g, w, cx) {
            return;
        }
        let f = self.contacts.group.flow.as_mut().unwrap();
        if matches!(f.phase, Phase::Review(..)) {
            if let Phase::Review(form, _) = std::mem::replace(&mut f.phase, Phase::Loading) {
                f.phase = Phase::Editing(form);
                cx.notify();
            }
        }
    }
    fn submit_group(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.group_foreground(g, w, cx)
            || self.contacts.group.pending.is_some()
            || self.contacts.group.unknown
        {
            return;
        }
        let f = self.contacts.group.flow.as_ref().unwrap();
        let Phase::Review(form, draft) = &f.phase else {
            return;
        };
        if form.draft(cx).as_ref() != Some(draft) || !f.permit.active() {
            return;
        }
        let c = C::Confirm {
            generation: g,
            permit: f.permit.clone(),
            title: draft.title.clone(),
            selected: draft.selected.clone(),
        };
        if self.command(Command::GroupCreation(c), cx) {
            self.contacts.group.pending = Some((g, self.session_id()));
            self.contacts.group.flow.as_mut().unwrap().phase = Phase::Pending;
            cx.notify();
        }
    }
    #[cfg(test)]
    pub(crate) fn group_name_fixture(&self) -> Option<Entity<InputState>> {
        let Phase::Editing(form) = &self.contacts.group.flow.as_ref()?.phase else {
            return None;
        };
        Some(form.name.clone())
    }
}
impl ContactPanel {
    pub(super) fn render_group_creation(
        &self,
        app: &Desktop,
        w: &mut Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let f = app.contacts.group.flow.as_ref()?;
        let g = f.generation;
        let owner = self.owner.clone();
        let close = self.owner.clone();
        let cancel = self.owner.clone();
        let mut body = v_flex()
            .gap_3()
            .min_w_0()
            .id("group-create-panel")
            .test_support()
            .child(div().font_semibold().child("New private group"));
        let cap = px((f32::from(w.bounds().size.height) - 410.).clamp(82., 320.));
        body = match &f.phase {
            Phase::Loading => body.child("Checking loaded contacts…"),
            Phase::Pending => {
                body.child("Waiting for Telegram to confirm the group. Do not repeat.")
            }
            Phase::Done(note) => body.child(
                v_flex().max_h(cap).overflow_y_scrollbar().child(
                    div()
                        .id("group-create-result")
                        .test_support()
                        .role(Role::Label)
                        .aria_value(note.clone())
                        .text_sm()
                        .child(note.clone()),
                ),
            ),
            Phase::Editing(form) => {
                let mut list = v_flex().gap_2().max_h(cap).overflow_y_scrollbar();
                for person in &form.grant.candidates {
                    let id = person.user_id;
                    let checked = form.selected.contains(&id);
                    let weak = self.owner.clone();
                    list = list.child(
                        Checkbox::new(("group-member", id as u64))
                            .checked(checked)
                            .disabled(!checked && form.selected.len() >= form.grant.chosen_limit)
                            .label(gc::label(person))
                            .on_click(move |checked, w, cx| {
                                let _ = weak.update(cx, |app, cx| {
                                    app.toggle_group_member(g, id, *checked, w, cx)
                                });
                            }),
                    );
                }
                body.child(div().text_xs().child("Group name")).child(Input::new(&form.name).aria_label("Group name, 1–128 characters, ordinary single spaces"))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Name: 1–128 characters, no leading, trailing or repeated spaces. Choose only from already loaded saved people. Telegram will try to add the selected contacts; no invitations or links are sent separately."))
                    .child(div().text_sm().font_semibold().child(format!("Selected {} of {}",form.selected.len(),form.grant.chosen_limit)))
                    .child(list).child(h_flex().gap_2().justify_end()
                        .child(Button::new("group-edit-cancel").ghost().label("Cancel").on_click(move|_,_,cx|{let _=cancel.update(cx,|app,cx|app.leave_contact_group_workflow(cx));}))
                        .child(Button::new("review-group").primary().label("Review group")
                       .disabled(form.draft(cx).is_none()).on_click(move|_,w,cx|{let _=owner.update(cx,|app,cx|app.review_group(g,w,cx));})))
            }
            Phase::Review(_, draft) => {
                let back = self.owner.clone();
                let mut list = v_flex().gap_1().max_h(cap).overflow_y_scrollbar();
                for c in &draft.selected {
                    list = list.child(div().text_sm().child(gc::label(c)));
                }
                body.child(div().font_semibold().child(draft.title.clone()))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("Create a private group and try to add these {} contacts. Messages will not auto-delete.",draft.selected.len())))
                    .child(list).child(h_flex().gap_2().justify_end()
                        .child(Button::new("group-review-back").ghost().label("Back").on_click(move|_,w,cx|{let _=back.update(cx,|app,cx|app.back_group(g,w,cx));}))
                        .child(Button::new("create-group-confirm").primary().label("Create group").on_click(move|_,w,cx|{let _=owner.update(cx,|app,cx|app.submit_group(g,w,cx));})))
            }
        };
        Some(
            body.when(
                !matches!(f.phase, Phase::Editing(_) | Phase::Review(..)),
                |body| {
                    body.child(
                        h_flex().justify_start().child(
                            Button::new("group-back-contacts")
                                .ghost()
                                .small()
                                .label("Back to contacts")
                                .on_click(move |_, _, cx| {
                                    let _ = close
                                        .update(cx, |app, cx| app.leave_contact_group_workflow(cx));
                                }),
                        ),
                    )
                },
            )
            .into_any_element(),
        )
    }
}
