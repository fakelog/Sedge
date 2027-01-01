//! A single native folder creation review from the existing folder menu.
//! Only current already loaded candidate chats; never import or move chats.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        dialog::DialogId,
        input::{Input, InputState},
        notification::Notification,
        scroll::ScrollableElement as _,
        *,
    },
    *,
};
use std::collections::HashSet;
use telegram_core::{
    ChatList, Command,
    folder_creation::{self, Command as C, Event as E, Outcome, Permit, Review},
};
#[derive(Default)]
pub(crate) struct FolderUi {
    sequence: u64,
    flow: Option<Flow>,
    pending: Option<(u64, u64)>,
    unknown: bool,
}
impl FolderUi {
    pub(crate) fn modal_active(&self) -> bool {
        self.flow.is_some()
    }
    pub(crate) fn busy(&self) -> bool {
        self.modal_active() || self.pending.is_some() || self.unknown
    }
    pub(crate) fn reset_session(&mut self) {
        self.flow.take();
        self.pending = None;
        self.unknown = false;
    }
}
struct Flow {
    generation: u64,
    session: u64,
    list: ChatList,
    permit: Permit,
    dialog: Option<DialogId>,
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
    name: String,
    ids: Vec<i64>,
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
        let name = input.value().to_string();
        if input.is_composing()
            || !folder_creation::valid_name(&name)
            || self.selected.is_empty()
            || self.selected.len() > self.grant.chosen_limit
        {
            return None;
        }
        let ids = self
            .grant
            .candidates
            .iter()
            .filter(|c| self.selected.contains(&c.chat))
            .map(|c| c.chat)
            .collect::<Vec<_>>();
        (ids.len() == self.selected.len()).then_some(Draft { name, ids })
    }
}
impl Desktop {
    pub(crate) fn can_offer_folder_creation(&self, cx: &App) -> bool {
        !self.folder_ui.busy()
            && self.folder_scope_ui(self.discovery.list)
            && !self.inbox.read(cx).delegate().listed_chats().is_empty()
    }
    fn folder_scope_ui(&self, list: ChatList) -> bool {
        self.workspace_ready()
            && self.discovery.list == list
            && !self.settings.visible()
            && !self.scoped_history_active()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.discovery.list_error.is_none()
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
            && !self.contact_management.busy()
            && !self.block_user.busy()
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
    }
    fn folder_foreground(&self, g: u64, w: &mut Window, cx: &mut App) -> bool {
        self.folder_ui.flow.as_ref().is_some_and(|f| {
            f.generation == g
                && f.session == self.session_id()
                && f.dialog.is_some()
                && self.folder_scope_ui(f.list)
        }) && w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
    }
    pub(crate) fn open_folder_creation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.folder_ui.busy()
            || !self.folder_scope_ui(self.discovery.list)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let visible = self
            .inbox
            .read(cx)
            .delegate()
            .listed_chats()
            .iter()
            .take(folder_creation::MAX_CANDIDATES)
            .map(|c| c.id)
            .collect::<Vec<_>>();
        if visible.is_empty() {
            w.push_notification(
                Notification::warning("Load ordinary chats before creating a folder."),
                cx,
            );
            return;
        }
        let Some(generation) = self.folder_ui.sequence.checked_add(1) else {
            return;
        };
        self.folder_ui.sequence = generation;
        let list = self.discovery.list;
        let permit = Permit::new(generation);
        if !self.command(
            Command::FolderCreation(C::Open {
                generation,
                list,
                visible,
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        self.stop_outgoing_typing();
        self.folder_ui.flow = Some(Flow {
            generation,
            session: self.session_id(),
            list,
            permit,
            dialog: None,
            phase: Phase::Loading,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let sub = cx.observe(&owner, |_, _, cx| cx.notify());
            Panel {
                owner: owner.downgrade(),
                generation,
                _updates: sub,
            }
        });
        let weak = cx.weak_entity();
        let width = px((f32::from(w.bounds().size.width) - 32.).max(260.).min(460.));
        let id = w.open_dialog(cx, move |d, _, _| {
            let weak = weak.clone();
            d.title("New chat folder")
                .width(width)
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |app, cx| app.dismiss_folder_creation(generation, cx));
                })
                .child(panel.clone())
        });
        self.folder_ui.flow.as_mut().unwrap().dialog = Some(id);
        cx.notify();
    }
    fn dismiss_folder_creation(&mut self, g: u64, cx: &mut Context<Self>) {
        if self
            .folder_ui
            .flow
            .as_ref()
            .is_some_and(|f| f.generation == g)
        {
            self.folder_ui.flow.take();
            let _ = self.command(Command::FolderCreation(C::Cancel { generation: g }), cx);
            cx.notify();
        }
    }
    pub(crate) fn leave_folder_creation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((g, id)) = self
            .folder_ui
            .flow
            .as_ref()
            .map(|f| (f.generation, f.dialog))
        {
            self.dismiss_folder_creation(g, cx);
            if let Some(id) = id {
                w.close_dialog_by_id(id, cx);
            }
        }
    }
    pub(crate) fn reconcile_folder_creation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .folder_ui
            .flow
            .as_ref()
            .is_some_and(|f| !self.folder_foreground(f.generation, w, cx))
        {
            self.leave_folder_creation(w, cx);
        }
    }
    pub(crate) fn receive_folder_creation(&mut self, e: E, w: &mut Window, cx: &mut Context<Self>) {
        match e {
            E::Ready { generation, result } => {
                if !self.folder_foreground(generation, w, cx)
                    || !self
                        .folder_ui
                        .flow
                        .as_ref()
                        .is_some_and(|f| matches!(f.phase, Phase::Loading) && f.permit.active())
                {
                    return;
                }
                match result {
                    Ok(grant)
                        if grant.generation == generation
                            && grant.list == self.discovery.list
                            && grant.chosen_limit > 0
                            && !grant.candidates.is_empty()
                            && grant.candidates.len() <= folder_creation::MAX_CANDIDATES =>
                    {
                        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Folder name"));
                        let changed = cx.observe(&input, |_, _, cx| cx.notify());
                        input.update(cx, |s, cx| s.focus(w, cx));
                        self.folder_ui.flow.as_mut().unwrap().phase = Phase::Editing(Form {
                            grant,
                            name: input,
                            selected: HashSet::new(),
                            _changed: changed,
                        });
                    }
                    Ok(_) => {
                        self.folder_ui.flow.as_mut().unwrap().phase =
                            Phase::Done("Folder review could not be verified.".into())
                    }
                    Err(reason) => {
                        self.folder_ui.flow.as_mut().unwrap().phase = Phase::Done(reason)
                    }
                }
            }
            E::Result {
                generation,
                outcome,
            } => {
                let matching = self.folder_ui.pending == Some((generation, self.session_id()));
                let visible =
                    self.folder_ui.flow.as_ref().is_some_and(|f| {
                        f.generation == generation && f.session == self.session_id()
                    });
                if !matching && !visible {
                    return;
                }
                let note = match outcome {
                    Outcome::Created { folder_id: _, name } => {
                        self.folder_ui.pending = None;
                        format!("Created {name}. Telegram updates the folder menu.")
                    }
                    Outcome::Rejected(reason) => {
                        if matching {
                            self.folder_ui.pending = None;
                        }
                        reason
                    }
                    Outcome::Unknown(reason) => {
                        self.folder_ui.pending = None;
                        self.folder_ui.unknown = true;
                        reason
                    }
                };
                if visible {
                    self.folder_ui.flow.as_mut().unwrap().phase = Phase::Done(note);
                } else {
                    w.push_notification(Notification::info(note), cx);
                }
            }
        }
        cx.notify();
    }
    fn select_folder_chat(
        &mut self,
        g: u64,
        id: i64,
        checked: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.folder_foreground(g, w, cx) {
            return;
        }
        let Some(Phase::Editing(form)) = self.folder_ui.flow.as_mut().map(|f| &mut f.phase) else {
            return;
        };
        if !form.grant.candidates.iter().any(|c| c.chat == id) {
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
    fn review_folder(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.folder_foreground(g, w, cx) {
            return;
        }
        let f = self.folder_ui.flow.as_mut().unwrap();
        let Phase::Editing(form) = &f.phase else {
            return;
        };
        let Some(draft) = form.draft(cx) else { return };
        let Phase::Editing(form) = std::mem::replace(&mut f.phase, Phase::Loading) else {
            unreachable!()
        };
        f.phase = Phase::Review(form, draft);
        cx.notify();
    }
    fn submit_folder(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.folder_foreground(g, w, cx)
            || self.folder_ui.pending.is_some()
            || self.folder_ui.unknown
        {
            return;
        }
        let Some(f) = self.folder_ui.flow.as_ref() else {
            return;
        };
        let Phase::Review(form, draft) = &f.phase else {
            return;
        };
        if form.draft(cx).as_ref() != Some(draft) || !f.permit.active() {
            return;
        }
        let c = C::Confirm {
            generation: g,
            permit: f.permit.clone(),
            name: draft.name.clone(),
            included: draft.ids.clone(),
        };
        if self.command(Command::FolderCreation(c), cx) {
            self.folder_ui.pending = Some((g, self.session_id()));
            self.folder_ui.flow.as_mut().unwrap().phase = Phase::Pending;
            cx.notify();
        }
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex()
            .gap_3()
            .min_w_0()
            .id("folder-create-panel")
            .test_support();
        let Some(owner) = self.owner.upgrade() else {
            return body.child("Session closed.");
        };
        let app = owner.read(cx);
        let g = self.generation;
        let Some(f) = app.folder_ui.flow.as_ref().filter(|f| f.generation == g) else {
            return body.child("Folder creation closed.");
        };
        let weak = self.owner.clone();
        let cap = px((f32::from(w.bounds().size.height) - 330.).clamp(100., 360.));
        match &f.phase {
            Phase::Loading => body.child("Checking Telegram’s folder limits…"),
            Phase::Pending => {
                body.child("Waiting for Telegram to verify the new folder. Do not repeat.")
            }
            Phase::Done(note) => body.child(
                div()
                    .id("folder-create-result")
                    .test_support()
                    .role(Role::Label)
                    .aria_value(note.clone())
                    .text_sm()
                    .child(note.clone()),
            ),
            Phase::Editing(form) => {
                let mut list = v_flex().gap_2().max_h(cap).overflow_y_scrollbar();
                for c in &form.grant.candidates {
                    let id = c.chat;
                    let checked = form.selected.contains(&id);
                    let weak = self.owner.clone();
                    list = list.child(
                        Checkbox::new(("folder-chat", id as u64))
                            .checked(checked)
                            .disabled(!checked && form.selected.len() >= form.grant.chosen_limit)
                            .label(c.title.clone())
                            .on_click(move |checked, w, cx| {
                                let _ = weak.update(cx, |app, cx| {
                                    app.select_folder_chat(g, id, *checked, w, cx)
                                });
                            }),
                    );
                }
                body.child(Input::new(&form.name).aria_label("Folder name, 1–12 characters"))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Choose from up to 256 already loaded chats. Creating a folder does not move or archive them."))
                    .child(div().text_sm().font_semibold().child(format!("Selected {} of {}",form.selected.len(),form.grant.chosen_limit)))
                    .child(list)
                    .child(h_flex().justify_end().child(Button::new("review-folder").primary().label("Review folder").disabled(form.draft(cx).is_none()).on_click(move|_,w,cx|{let _=weak.update(cx,|app,cx|app.review_folder(g,w,cx));})))
            }
            Phase::Review(form, draft) => {
                let back = self.owner.clone();
                let mut list = v_flex().gap_1().max_h(cap).overflow_y_scrollbar();
                for c in form
                    .grant
                    .candidates
                    .iter()
                    .filter(|c| draft.ids.contains(&c.chat))
                {
                    list = list.child(div().text_sm().child(c.title.clone()));
                }
                body.child(div().font_semibold().child(draft.name.clone()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "Create a private folder with these {} chats.",
                                draft.ids.len()
                            )),
                    )
                    .child(list)
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("folder-review-back")
                                    .ghost()
                                    .label("Back")
                                    .on_click(move |_, w, cx| {
                                        let _ = back.update(cx, |app, cx| {
                                            if app.folder_foreground(g, w, cx) {
                                                let f = app.folder_ui.flow.as_mut().unwrap();
                                                if matches!(f.phase, Phase::Review(..)) {
                                                    if let Phase::Review(form, _) =
                                                        std::mem::replace(
                                                            &mut f.phase,
                                                            Phase::Loading,
                                                        )
                                                    {
                                                        f.phase = Phase::Editing(form);
                                                        cx.notify();
                                                    }
                                                }
                                            }
                                        });
                                    }),
                            )
                            .child(
                                Button::new("create-folder-confirm")
                                    .primary()
                                    .label("Create folder")
                                    .on_click(move |_, w, cx| {
                                        let _ =
                                            weak.update(cx, |app, cx| app.submit_folder(g, w, cx));
                                    }),
                            ),
                    )
            }
        }
    }
}

#[cfg(test)]
impl Desktop {
    pub(crate) fn folder_name_fixture(&self) -> Option<Entity<InputState>> {
        let Phase::Editing(form) = &self.folder_ui.flow.as_ref()?.phase else {
            return None;
        };
        Some(form.name.clone())
    }
}
