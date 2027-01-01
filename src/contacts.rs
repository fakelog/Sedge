//! The account's saved Telegram contacts. No system address book is accessed.
use crate::desktop::Desktop;
#[path = "group_creation_ui.rs"]
mod group_creation_ui;
#[path = "member_add_ui.rs"]
mod member_add_ui;
use gpui_kit::{
    component::{
        avatar::Avatar,
        button::*,
        dialog::DialogId,
        input::{Input, InputEvent, InputState},
        list::{List, ListDelegate, ListEvent, ListItem, ListState},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashMap;
use telegram_core::{
    AuthStage, Command,
    contact::{Contact, ContactCommand as C, ContactEvent as E, ManageOutcome},
};

#[derive(Default)]
pub(crate) struct Contacts {
    sequence: u64,
    picker: Option<Picker>,
    group: group_creation_ui::GroupUi,
    add: member_add_ui::MemberAddUi,
}
impl Contacts {
    pub(crate) fn export_scope_blocked(&self) -> bool {
        self.picker.is_some()
    }
}
struct Picker {
    id: u64,
    generation: u64,
    query: String,
    input: Entity<InputState>,
    rows: Entity<ListState<People>>,
    loading: bool,
    editing: bool,
    manage: bool,
    manage_status: Option<String>,
    more: bool,
    truncated: bool,
    unavailable: usize,
    opening: Option<i64>,
    error: Option<String>,
    dialog: Option<DialogId>,
    _subscriptions: Vec<Subscription>,
}
#[derive(Default)]
struct People {
    rows: Vec<Contact>,
    names: HashMap<String, usize>,
    manage: bool,
}
impl People {
    fn set(&mut self, rows: Vec<Contact>) {
        self.names.clear();
        for c in &rows {
            *self.names.entry(c.name.to_lowercase()).or_default() += 1;
        }
        self.rows = rows;
    }
    fn removable(&self, c: &Contact) -> bool {
        c.can_remove
            && self.rows.contains(c)
            && !self.rows.iter().any(|other| {
                other.user_id != c.user_id
                    && match (&c.username, &other.username) {
                        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                        (None, None) => c.name.to_lowercase() == other.name.to_lowercase(),
                        _ => false,
                    }
            })
    }
    fn secondary(&self, c: &Contact) -> Option<String> {
        c.username.as_ref().map(|u| format!("@{u}")).or_else(|| {
            if self.manage {
                return None;
            }
            (self.names.get(&c.name.to_lowercase()).copied().unwrap_or(0) > 1)
                .then(|| format!("Telegram ID {}", c.user_id))
        })
    }
}
impl ListDelegate for People {
    type Item = ListItem;
    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }
    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
    fn item_key(&self, ix: IndexPath, _: &App) -> Option<SelectionKey> {
        Some((self.rows.get(ix.row)?.user_id as u64).into())
    }
    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let c = self.rows.get(ix.row)?;
        Some(
            format!(
                "{} {}{}",
                if self.manage {
                    if self.removable(c) {
                        "Review removal for"
                    } else {
                        "Removal unavailable for"
                    }
                } else {
                    "Open chat with"
                },
                c.name,
                self.secondary(c)
                    .map(|x| format!(", {x}"))
                    .unwrap_or_default()
            )
            .into(),
        )
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let c = self.rows.get(ix.row)?;
        Some(
            ListItem::new(("contact-row", c.user_id as u64)).child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .items_center()
                    .child(Avatar::new().name(c.name.clone()).small())
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .truncate()
                                    .child(c.name.clone()),
                            )
                            .when_some(self.secondary(c), |d, s| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(s),
                                )
                            }),
                    )
                    .when(self.manage, |h| {
                        h.child(
                            div()
                                .text_xs()
                                .text_color(if self.removable(c) {
                                    cx.theme().danger
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(if self.removable(c) {
                                    "Remove…"
                                } else {
                                    "Unavailable"
                                }),
                        )
                    }),
            ),
        )
    }
}

impl Desktop {
    pub(crate) fn show_contacts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Some(AuthStage::Ready))
            || self.is_closing()
            || self.disconnecting
            || self.account.signout_pending
            || self.contacts.picker.is_some()
            || self.settings.visible()
        {
            return;
        }
        self.dismiss_voice(w, cx);
        self.leave_context_block_scope(w, cx);
        self.close_profile_photos(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.contacts.sequence += 1;
        let serial = self.contacts.sequence;
        if !self.command(
            Command::Contacts(C::Browse {
                generation: serial,
                query: String::new(),
            }),
            cx,
        ) {
            return;
        }
        self.suspend_global_messages(w, cx);
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Find a Telegram contact"));
        let rows = cx.new(|cx| ListState::new(People::default(), w, cx));
        let subs = vec![
            cx.subscribe_in(&input, w, move |this, _, event, w, cx| match event {
                InputEvent::Change => this.edit_contact_query(serial, w, cx),
                InputEvent::PressEnter { .. } => this.submit_contact_query(serial, w, cx),
                _ => {}
            }),
            cx.subscribe_in(&rows, w, move |this, s, event, w, cx| {
                if let ListEvent::Confirm(ix) = event
                    && let Some(c) = s.read(cx).delegate().rows.get(ix.row).cloned()
                {
                    if this
                        .contacts
                        .picker
                        .as_ref()
                        .is_some_and(|p| p.id == serial && p.manage)
                    {
                        if let Some(g) = this.contacts.picker.as_ref().map(|p| p.generation) {
                            this.open_remove_contact_review(g, c, w, cx);
                        }
                    } else {
                        this.pick_contact(serial, c, cx)
                    }
                }
            }),
        ];
        self.contacts.picker = Some(Picker {
            id: serial,
            generation: serial,
            query: String::new(),
            loading: true,
            editing: false,
            manage: false,
            manage_status: None,
            more: false,
            truncated: false,
            unavailable: 0,
            opening: None,
            error: None,
            input,
            rows,
            dialog: None,
            _subscriptions: subs,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| ContactPanel {
            owner: owner.downgrade(),
            serial,
            _subscription: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Contacts")
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.contact_dismissed(serial, cx));
                })
                .child(panel.clone())
        });
        let p = self.contacts.picker.as_mut().unwrap();
        p.dialog = Some(dialog);
        p.input.update(cx, |s, cx| s.focus(w, cx));
        cx.notify()
    }
    pub(crate) fn saved_removal_available(&self, g: u64, contact: &Contact, cx: &App) -> bool {
        !self.block_user.busy()
            && !self.contact_group_modal_active()
            && self.contacts.picker.as_ref().is_some_and(|p| {
                p.generation == g
                    && p.manage
                    && !p.editing
                    && !p.loading
                    && p.opening.is_none()
                    && p.rows.read(cx).delegate().removable(contact)
            })
    }
    fn toggle_contact_management_mode(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.contact_management.busy()
            || self.block_user.busy()
            || self.contact_group_modal_active()
        {
            return;
        }
        let Some(p) = self
            .contacts
            .picker
            .as_mut()
            .filter(|p| p.id == id && !p.editing && !p.loading && p.opening.is_none())
        else {
            return;
        };
        p.manage = !p.manage;
        p.manage_status = None;
        let mode = p.manage;
        p.rows.update(cx, |s, cx| {
            s.delegate_mut().manage = mode;
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        cx.notify()
    }
    pub(crate) fn saved_management_result(
        &mut self,
        g: u64,
        outcome: ManageOutcome,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.contacts.picker.as_mut().filter(|p| p.generation == g) else {
            return;
        };
        if matches!(outcome, ManageOutcome::Unverified(_)) {
            p.editing = true;
            p.more = false;
            p.error = Some(
                "Contact change not confirmed. Refresh the saved contacts before another change."
                    .into(),
            );
            // Hide the stale projection rather than pretending the reviewed
            // person was removed.
            p.rows.update(cx, |s, cx| {
                s.set_selected_index(None, w, cx);
                cx.notify();
            });
        }
        p.manage_status = Some(crate::contact_management::result_text(&outcome, false));
        cx.notify();
    }
    fn contact_dismissed(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.contacts.picker.as_ref().is_some_and(|p| p.id == id) {
            self.leave_contact_group_workflow(cx);
            let p = self.contacts.picker.take().unwrap();
            let _ = self.command(
                Command::Contacts(C::Dismiss {
                    generation: p.generation,
                }),
                cx,
            );
            cx.notify()
        }
    }
    pub(crate) fn close_contact_view(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        dismiss: bool,
    ) {
        self.leave_contact_group_workflow(cx);
        self.leave_saved_contact_management_scope(w, cx);
        if let Some(p) = self.contacts.picker.take() {
            if dismiss {
                let _ = self.command(
                    Command::Contacts(C::Dismiss {
                        generation: p.generation,
                    }),
                    cx,
                );
            }
            if let Some(id) = p.dialog {
                w.close_dialog_by_id(id, cx)
            }
            cx.notify()
        }
    }
    fn edit_contact_query(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.contact_management.busy() || self.contact_group_modal_active() {
            return;
        }

        let Some(p) = self.contacts.picker.as_mut().filter(|p| p.id == id) else {
            return;
        };
        let was_live = !p.editing;
        p.editing = true;
        p.loading = false;
        p.opening = None;
        p.more = false;
        p.truncated = false;
        p.unavailable = 0;
        p.error = None;
        p.manage_status = None;
        p.rows.update(cx, |s, cx| {
            s.delegate_mut().set(vec![]);
            s.set_selected_index(None, w, cx);
            cx.notify()
        });
        let generation = p.generation;
        if was_live {
            let _ = self.command(Command::Contacts(C::Dismiss { generation }), cx);
        }
        cx.notify()
    }
    fn submit_contact_query(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.contact_management.busy() || self.contact_group_modal_active() {
            return;
        }

        let Some(p) = self
            .contacts
            .picker
            .as_ref()
            .filter(|p| p.id == id && !p.loading && p.opening.is_none())
        else {
            return;
        };
        let query = p.input.read(cx).value().trim().to_string();
        self.contacts.sequence += 1;
        let g = self.contacts.sequence;
        if !self.command(
            Command::Contacts(C::Browse {
                generation: g,
                query: query.clone(),
            }),
            cx,
        ) {
            self.contacts.picker.as_mut().unwrap().error =
                Some("Contact request wasn't queued. Try again.".into());
            return;
        }
        let p = self.contacts.picker.as_mut().unwrap();
        p.generation = g;
        p.query = query;
        p.loading = true;
        p.editing = false;
        p.more = false;
        p.truncated = false;
        p.unavailable = 0;
        p.error = None;
        p.manage_status = None;
        p.rows.update(cx, |s, cx| {
            s.delegate_mut().set(vec![]);
            s.set_selected_index(None, w, cx);
            cx.notify()
        });
        cx.notify()
    }
    fn more_contacts(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.contact_management.busy() || self.contact_group_modal_active() {
            return;
        }

        let Some(p) =
            self.contacts.picker.as_ref().filter(|p| {
                p.id == id && p.more && !p.loading && !p.editing && p.opening.is_none()
            })
        else {
            return;
        };
        let generation = p.generation;
        if self.command(Command::Contacts(C::More { generation }), cx) {
            self.contacts.picker.as_mut().unwrap().loading = true;
        } else {
            self.contacts.picker.as_mut().unwrap().error =
                Some("Could not request the next contacts page. Try again.".into());
        }
        cx.notify()
    }
    fn pick_contact(&mut self, id: u64, contact: Contact, cx: &mut Context<Self>) {
        if self.contact_management.busy() || self.contact_group_modal_active() {
            return;
        }

        let Some(p) = self
            .contacts
            .picker
            .as_ref()
            .filter(|p| p.id == id && !p.loading && !p.editing && p.opening.is_none())
        else {
            return;
        };
        if !p
            .rows
            .read(cx)
            .delegate()
            .rows
            .iter()
            .any(|c| *c == contact)
        {
            return;
        }
        let generation = p.generation;
        let uid = contact.user_id;
        if self.command(
            Command::Contacts(C::Open {
                generation,
                contact,
            }),
            cx,
        ) {
            let p = self.contacts.picker.as_mut().unwrap();
            p.opening = Some(uid);
            p.error = None;
        } else {
            self.contacts.picker.as_mut().unwrap().error =
                Some("Could not open the contact. Try again.".into());
        }
        cx.notify()
    }
    pub(crate) fn receive_contacts(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Some(AuthStage::Ready) || self.account.signout_pending || self.is_closing()
        {
            return;
        }
        let g = match &event {
            E::Page { generation, .. }
            | E::Opened { generation, .. }
            | E::Failed { generation, .. } => *generation,
        };
        let Some(p) = self
            .contacts
            .picker
            .as_mut()
            .filter(|p| p.generation == g && !p.editing)
        else {
            return;
        };
        match event {
            E::Page {
                rows,
                more,
                truncated,
                unavailable,
                ..
            } => {
                p.loading = false;
                p.more = more;
                p.truncated = truncated;
                p.unavailable = unavailable;
                p.rows.update(cx, |s, cx| {
                    s.delegate_mut().set(rows);
                    s.set_selected_index(None, w, cx);
                    cx.notify()
                });
            }
            E::Failed { reason, .. } => {
                p.opening = None;
                p.loading = false;
                p.error = Some(reason);
            }
            E::Opened { user_id, chat, .. } if p.opening == Some(user_id) => {
                self.close_contact_view(w, cx, false);
                let id = chat.id;
                self.inbox.update(cx, |s, cx| {
                    s.delegate_mut().remember(vec![chat]);
                    cx.notify()
                });
                self.open_chat(id, w, cx);
            }
            E::Opened { .. } => {}
        }
        cx.notify()
    }
}
struct ContactPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for ContactPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let app = owner.read(cx);
        let busy = app.contact_management.busy();
        let manage_blocked = app.block_user.busy();
        let Some(p) = app.contacts.picker.as_ref().filter(|p| p.id == self.serial) else {
            return div().into_any_element();
        };
        if let Some(form) = self.render_member_add(app, w, cx) {
            return form;
        }
        if let Some(form) = self.render_group_creation(app, w, cx) {
            return form;
        }
        let group_owner = self.owner.clone();
        let group_available = app.can_offer_group_creation(cx);
        let add_available = app.can_offer_member_add(cx);
        let add_owner = self.owner.clone();
        let id = p.id;
        let w1 = self.owner.clone();
        let w2 = self.owner.clone();
        let mode_owner = self.owner.clone();
        let empty = p.rows.read(cx).delegate().rows.is_empty();
        let status = if busy {
            Some("Waiting for the reviewed contact change…".into())
        } else if let Some(e) = &p.error {
            Some(e.clone())
        } else if p.opening.is_some() {
            Some("Opening conversation…".into())
        } else if p.editing {
            Some("Press Enter to find contacts.".into())
        } else if p.loading {
            Some("Loading contacts…".into())
        } else if p.unavailable > 0 {
            Some(format!(
                "{} contact details couldn't be loaded.",
                p.unavailable
            ))
        } else if p.truncated {
            Some("Not all matches are shown. Refine your search.".into())
        } else if empty {
            Some(
                if p.query.is_empty() {
                    "No saved Telegram contacts."
                } else {
                    "No matching contacts."
                }
                .into(),
            )
        } else {
            None
        };
        let height = (f32::from(w.bounds().size.height) * 0.46).clamp(112., 340.);
        v_flex()
            .gap_2()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&p.input)
                                .aria_label("Find a saved contact")
                                .disabled(busy),
                        ),
                    )
                    .child(
                        Button::new("contact-search")
                            .small()
                            .label(if p.error.is_some() { "Retry" } else { "Search" })
                            .disabled(busy || p.loading || p.opening.is_some())
                            .on_click(move |_, w, cx| {
                                let _ = w1.update(cx, |v, cx| v.submit_contact_query(id, w, cx));
                            }),
                    ),
            )
            .when_some(status, |s, t| {
                s.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t),
                )
            })
            .when_some(p.manage_status.clone(), |d, message| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(message),
                )
            })
            .when(!empty && !p.editing, |d| {
                d.child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(if p.manage {
                                    "Select a contact to review removal."
                                } else {
                                    "Select a contact to open their chat."
                                }),
                        )
                        .child(
                            Button::new("toggle-contact-management")
                                .small()
                                .ghost()
                                .label(if p.manage { "Done managing" } else { "Manage" })
                                .disabled(
                                    manage_blocked || busy || p.loading || p.opening.is_some(),
                                )
                                .on_click(move |_, w, cx| {
                                    let _ = mode_owner.update(cx, |v, cx| {
                                        v.toggle_contact_management_mode(id, w, cx)
                                    });
                                }),
                        ),
                )
            })
            .when(!empty && !p.editing, |d| {
                d.child(div().h(px(height)).child(List::new(&p.rows).size_full()))
            })
            .when(group_available || add_available, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .when(group_available, |row| {
                            row.child(
                                Button::new("new-private-group")
                                    .small()
                                    .outline()
                                    .label("New group…")
                                    .on_click(move |_, w, cx| {
                                        let _ = group_owner
                                            .update(cx, |app, cx| app.open_group_creation(w, cx));
                                    }),
                            )
                        })
                        .when(add_available, |row| {
                            row.child(
                                Button::new("add-group-member")
                                    .small()
                                    .outline()
                                    .label("Add member…")
                                    .on_click(move |_, w, cx| {
                                        let _ = add_owner
                                            .update(cx, |app, cx| app.open_member_add(w, cx));
                                    }),
                            )
                        }),
                )
            })
            .when(p.more, |d| {
                d.child(
                    Button::new("contact-more")
                        .small()
                        .label("Load more contacts")
                        .disabled(busy || p.loading || p.opening.is_some())
                        .on_click(move |_, _, cx| {
                            let _ = w2.update(cx, |v, cx| v.more_contacts(id, cx));
                        }),
                )
            })
            .into_any_element()
    }
}
