use crate::desktop::Desktop;
use gpui_kit::{
    component::{button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use std::collections::{HashMap, HashSet};
use telegram_core::{
    Command, Message, MessageAction,
    message_read_date::{Command as DateCommand, Event as DateEvent, Result as DateResult},
    read_receipts::server_message_id,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Target {
    pub chat: i64,
    pub message: i64,
}
impl Target {
    pub fn of(m: &Message) -> Self {
        Self {
            chat: m.chat_id,
            message: m.id,
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Grants {
    pub reply: bool,
    pub edit: bool,
    pub forward: bool,
    pub react: bool,
    pub comments: bool,
    pub read_date: bool,
    pub delete_self: bool,
    pub delete_all: bool,
}
pub(crate) enum Availability {
    Loading,
    Ready(Grants),
    Failed(String),
}
pub(crate) enum ComposeIntent {
    Reply {
        target: Target,
        preview: String,
    },
    Edit {
        target: Target,
        original: String,
        original_spans: Vec<telegram_core::TextSpan>,
        text: String,
        formatting: crate::rich_text::EditFormatting,
        generation: u64,
        token: u64,
        revision: u64,
        phase: crate::rich_edit_ui::EditPhase,
    },
}
struct DateLookup {
    target: Target,
    generation: u64,
    result: Option<DateResult>,
}
#[derive(Default)]
pub(crate) struct MessageTools {
    pub(crate) panel_generation: u64,
    pub(crate) action_panel: Option<(u64, u64, FocusHandle, DialogId)>,
    pub(crate) cache: Option<crate::cache_removal_ui::Ui>,
    date_lookup: Option<DateLookup>,
    pub selected: Option<(Target, Availability)>,
    pub intents: HashMap<i64, ComposeIntent>,
    pub edits_pending: HashSet<Target>,
    pub(crate) edit_request: Option<crate::rich_edit_ui::EditRequest>,
    pub(crate) edit_sequence: u64,
    pub deletes_pending: HashSet<Target>,
    pub errors: HashMap<i64, String>,
}
fn preview(message: &Message) -> String {
    let displayed = message.preview_text();
    let mut chars = displayed
        .trim()
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c });
    let mut s: String = chars.by_ref().take(96).collect();
    if chars.next().is_some() {
        s.push('…');
    }
    s
}
fn read_date_label(result: DateResult) -> String {
    match result {
        DateResult::Read(date) => jiff::Timestamp::from_second(date)
            .ok()
            .map(|t| {
                let local = t.to_zoned(jiff::tz::TimeZone::system());
                format!("Read on {}", local.strftime("%Y-%m-%d %H:%M:%S %Z"))
            })
            .unwrap_or_else(|| "Read time unavailable.".into()),
        DateResult::Unread => "Telegram reports that this message is unread.".into(),
        DateResult::TooOld => "This message is too old to show its read time.".into(),
        DateResult::PeerPrivacy => "The other person's privacy settings hide the read time.".into(),
        DateResult::OwnPrivacy => "Your privacy settings currently hide this read time.".into(),
        DateResult::Unavailable => "Read time unavailable.".into(),
    }
}
impl Desktop {
    pub(crate) fn read_date_lookup_active(&self) -> bool {
        self.message_tools.date_lookup.is_some()
    }
    fn date_available(&self, t: Target, cx: &App) -> bool {
        self.granted(t).is_some_and(|g| g.read_date)
            && self
                .target_message(t)
                .is_some_and(|m| m.outgoing && !m.channel_post && server_message_id(m.id))
            && self.inbox.read(cx).delegate().can_block_user(t.chat)
            && !self.voice_recorder.active_work()
            && !self.attachments.video_work_active()
            && !self.attachments.album_work_active()
            && !self.attachments.active_transfers()
            && !self.attachments.picker_in_progress()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && !self.text_delivery.submitted_in(t.chat)
            && !self.text_delivery.schedule_edit_native_write_pending()
            && !self.forwarding.active()
            && !self.reactions.active()
    }
    fn lookup_read_date(
        &mut self,
        t: Target,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.message_tools.panel_generation != generation
            || self.message_tools.date_lookup.is_some()
            || !w.has_active_dialog(cx)
            || !self.date_available(t, cx)
        {
            return;
        }
        if self.command(
            Command::MessageReadDate(DateCommand::Lookup {
                chat_id: t.chat,
                message_id: t.message,
                generation,
            }),
            cx,
        ) {
            self.message_tools.date_lookup = Some(DateLookup {
                target: t,
                generation,
                result: None,
            });
            cx.notify();
        }
    }
    fn dismiss_read_date(&mut self, t: Target, generation: u64, cx: &mut Context<Self>) {
        if self
            .message_tools
            .date_lookup
            .as_ref()
            .is_some_and(|d| d.target == t && d.generation == generation)
        {
            self.message_tools.date_lookup = None;
            let _ = self.command(
                Command::MessageReadDate(DateCommand::Dismiss {
                    chat_id: t.chat,
                    message_id: t.message,
                    generation,
                }),
                cx,
            );
            cx.notify();
        }
    }
    pub(crate) fn reconcile_read_date_ui(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.message_tools.date_lookup.as_ref().filter(|d| {
            !self.workspace_ready()
                || !w.has_active_dialog(cx)
                || !self.date_available(d.target, cx)
        }) {
            let (t, g) = (d.target, d.generation);
            self.dismiss_read_date(t, g, cx);
        }
    }
    pub(crate) fn receive_read_date(
        &mut self,
        e: DateEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t = Target {
            chat: e.chat_id,
            message: e.message_id,
        };
        if !w.has_active_dialog(cx) || !self.date_available(t, cx) {
            return;
        }
        if let Some(d) = self
            .message_tools
            .date_lookup
            .as_mut()
            .filter(|d| d.target == t && d.generation == e.generation)
        {
            d.result = Some(e.result);
            cx.notify();
        }
    }
    pub(crate) fn target_message(&self, t: Target) -> Option<&Message> {
        (self.workspace_ready() && self.conversation.chat_id == Some(t.chat))
            .then(|| {
                self.conversation
                    .messages
                    .iter()
                    .find(|m| m.id == t.message)
            })
            .flatten()
    }
    pub(crate) fn granted(&self, t: Target) -> Option<Grants> {
        if self.scoped_history_active()
            || self.settings.visible()
            || self.member_overview.active()
            || self.group_info.active()
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
        {
            return None;
        }
        match self.message_tools.selected.as_ref() {
            Some((selected, Availability::Ready(g)))
                if *selected == t && self.target_message(t).is_some() =>
            {
                Some(*g)
            }
            _ => None,
        }
    }
    /// Restore the exact selection after changing chats or inspecting another message.
    /// A capability read is never allowed to replay the user's mutation automatically.
    pub(crate) fn recheck_intent(&mut self, t: Target, edit: bool, cx: &mut Context<Self>) -> bool {
        if let Some(g) = self.granted(t) {
            if if edit { g.edit } else { g.reply } {
                return true;
            }
            self.message_tools.errors.insert(
                t.chat,
                "This action is no longer available for the message.".into(),
            );
            cx.notify();
            return false;
        }
        if self.target_message(t).is_none() {
            return false;
        }
        if !matches!(self.message_tools.selected.as_ref(),Some((target,Availability::Loading)) if *target==t)
            && self.command(
                Command::SelectMessage {
                    chat_id: t.chat,
                    message_id: t.message,
                },
                cx,
            )
        {
            self.message_tools.selected = Some((t, Availability::Loading));
            self.message_tools.errors.insert(
                t.chat,
                "Checking whether this message can still be changed…".into(),
            );
            cx.notify();
        }
        false
    }
    pub(crate) fn open_message_actions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_actions(target, false, w, cx);
    }
    /// A visible comment count is descriptive, never an authorization.
    /// Both triggers use the same native SelectMessage permission request.
    pub(crate) fn review_comments(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.scoped_history_active()
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.contacts.export_scope_blocked()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.forwarding.active()
            || self.reactions.active()
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self
                .discovery
                .searching(crate::discovery::SearchScope::Messages(target.chat))
            || !self
                .target_message(target)
                .is_some_and(|m| m.channel_post && m.comment_count.is_some())
        {
            return;
        }
        self.open_actions(target, true, w, cx);
    }
    fn open_actions(
        &mut self,
        target: Target,
        comments_only: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel_generation) = self.message_tools.panel_generation.checked_add(1) else {
            return;
        };
        if self.cache_busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.target_message(target).is_none()
            || !self.command(
                Command::SelectMessage {
                    chat_id: target.chat,
                    message_id: target.message,
                },
                cx,
            )
        {
            return;
        }
        if (!Self::narrow(w) || !self.show_inbox)
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
        {
            self.interrupt_text_edit_for_actions(target, cx);
        }
        if let Some(d) = self.message_tools.date_lookup.take() {
            let _ = self.command(
                Command::MessageReadDate(DateCommand::Dismiss {
                    chat_id: d.target.chat,
                    message_id: d.target.message,
                    generation: d.generation,
                }),
                cx,
            );
        }
        self.message_tools.panel_generation = panel_generation;
        self.message_tools.selected = Some((target, Availability::Loading));
        let owner = cx.entity();
        let focus = cx.focus_handle();
        let panel = cx.new(|cx| {
            let sub = cx.observe(&owner, |_, _, cx| cx.notify());
            ActionPanel {
                owner: owner.downgrade(),
                target,
                comments_only,
                panel_generation,
                focus: focus.clone(),
                _updates: sub,
            }
        });
        let weak = owner.downgrade();
        let dialog_id = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(if comments_only {
                    "Comments"
                } else {
                    "Message actions"
                })
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.dismiss_cache(panel_generation);
                        if app
                            .message_tools
                            .action_panel
                            .as_ref()
                            .is_some_and(|(generation, ..)| *generation == panel_generation)
                        {
                            app.message_tools.action_panel = None;
                        }
                        app.dismiss_read_date(target, panel_generation, cx)
                    });
                })
        });
        self.message_tools.action_panel = Some((
            panel_generation,
            self.session_id(),
            focus.clone(),
            dialog_id,
        ));
        // This explicit native panel owns keyboard focus. In particular the
        // reviewed cache action may only begin from its real focused subtree.
        focus.focus(w, cx);
        cx.notify();
    }
    pub(crate) fn actions_reply(
        &mut self,
        target: Target,
        availability: Availability,
        cx: &mut Context<Self>,
    ) {
        if let Some((current, state)) = self.message_tools.selected.as_mut()
            && *current == target
        {
            if self
                .message_tools
                .intents
                .get(&target.chat)
                .is_some_and(|intent| match intent {
                    ComposeIntent::Edit { target: t, .. }
                    | ComposeIntent::Reply { target: t, .. } => *t == target,
                })
            {
                match &availability {
                    Availability::Failed(e) => {
                        self.message_tools.errors.insert(target.chat, e.clone());
                    }
                    Availability::Ready(_) => {
                        self.message_tools.errors.remove(&target.chat);
                    }
                    Availability::Loading => {}
                }
            }
            *state = availability;
            cx.notify();
        }
    }
    fn compose_for(&mut self, t: Target, edit: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.granted(t) else { return };
        if self.attachments.reviewing(t.chat)
            || self.conversation.is_sending(t.chat)
            || self.text_delivery.submitted_in(t.chat)
            || self
                .message_tools
                .edits_pending
                .iter()
                .any(|p| p.chat == t.chat)
        {
            return;
        }
        if self.message_tools.intents.contains_key(&t.chat) {
            self.message_tools.errors.insert(
                t.chat,
                "Finish or cancel the current reply or edit first.".into(),
            );
            w.close_dialog(cx);
            cx.notify();
            return;
        }
        let Some(m) = self.target_message(t) else {
            return;
        };
        if edit {
            if g.edit && crate::rich_edit_ui::supported_source(m) {
                self.request_text_edit(t, w, cx);
            }
            return;
        }
        let intent = if g.reply && self.inbox.read(cx).delegate().can_send(t.chat) == Some(true) {
            ComposeIntent::Reply {
                target: t,
                preview: preview(m),
            }
        } else {
            return;
        };
        self.message_tools.errors.remove(&t.chat);
        self.message_tools.intents.insert(t.chat, intent);
        self.sync_composer(t.chat, w, cx);
        w.close_dialog(cx);
        self.composer.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    pub(crate) fn sync_composer(&self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        let text = match self.message_tools.intents.get(&id) {
            Some(ComposeIntent::Edit { text, .. }) => text.as_str(),
            _ => self.conversation.draft(id),
        };
        self.composer
            .update(cx, |s, cx| s.set_value(text.to_owned(), w, cx));
    }
    pub(crate) fn cancel_compose(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        if self.scoped_history_active()
            || self.settings.visible()
            || self.conversation.is_sending(id)
            || self
                .message_tools
                .edits_pending
                .iter()
                .any(|p| p.chat == id)
        {
            return;
        }
        self.cancel_text_edit_for(id, cx);
        self.message_tools.intents.remove(&id);
        self.message_tools.errors.remove(&id);
        self.sync_composer(id, w, cx);
        self.composer.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    fn confirm_delete(&mut self, t: Target, revoke: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.granted(t) else { return };
        if !(if revoke { g.delete_all } else { g.delete_self })
            || self.message_tools.deletes_pending.contains(&t)
        {
            return;
        }
        let Some(msg) = self.target_message(t) else {
            return;
        };
        let excerpt = preview(msg);
        let chat = self
            .inbox
            .read(cx)
            .delegate()
            .title(t.chat)
            .unwrap_or("this chat")
            .to_owned();
        let title = if revoke {
            "Delete for everyone?"
        } else {
            "Delete for me?"
        };
        let action = if revoke {
            "Delete for everyone"
        } else {
            "Delete for me"
        };
        let scope = if revoke {
            format!("Remove this message from {chat} for all participants. This cannot be undone.")
        } else {
            format!(
                "Remove this message from your own history in {chat}. Other participants keep their copy."
            )
        };
        let owner = cx.weak_entity();
        w.close_dialog(cx);
        w.open_dialog(cx, move |dialog, _, _| {
            let owner = owner.clone();
            // A destructive action is never the dialog's implicit Enter/default command.
            dialog
                .title(title)
                .child(
                    v_flex()
                        .gap_3()
                        .child(scope.clone())
                        .child(div().text_sm().child(excerpt.clone())),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("keep-message")
                                .label("Cancel")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("confirm-delete")
                                .danger()
                                .label(action)
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |app, cx| {
                                        let Some(g) = app.granted(t) else {
                                            w.close_dialog(cx);
                                            return;
                                        };
                                        if !(if revoke { g.delete_all } else { g.delete_self })
                                            || app.message_tools.deletes_pending.contains(&t)
                                        {
                                            return;
                                        }
                                        if app.command(
                                            Command::DeleteMessage {
                                                chat_id: t.chat,
                                                message_id: t.message,
                                                revoke,
                                            },
                                            cx,
                                        ) {
                                            app.message_tools.deletes_pending.insert(t);
                                            app.message_tools.errors.remove(&t.chat);
                                            w.close_dialog(cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                )
        });
    }
    pub(crate) fn action_result(
        &mut self,
        t: Target,
        action: MessageAction,
        result: Result<(), String>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            MessageAction::Delete => {
                if !self.message_tools.deletes_pending.remove(&t) {
                    return;
                }
            }
            // Edits now have their own native generation/token result.
            MessageAction::Edit => return,
        }
        if let Err(e) = result {
            if matches!(self.message_tools.selected.as_ref(), Some((selected,_)) if *selected==t) {
                self.message_tools.selected = None;
            }
            self.message_tools.errors.insert(t.chat, e);
        } else {
            self.message_tools.errors.remove(&t.chat);
        }
        cx.notify();
    }
}
struct ActionPanel {
    owner: WeakEntity<Desktop>,
    target: Target,
    comments_only: bool,
    panel_generation: u64,
    focus: FocusHandle,
    _updates: Subscription,
}
impl Render for ActionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0().track_focus(&self.focus);
        let Some(owner) = self.owner.upgrade() else {
            return base.child("Session closed.");
        };
        let app = owner.read(cx);
        let Some(m) = app.target_message(self.target) else {
            return base.child("This message is no longer available.");
        };
        let target = self.target;
        if app.message_tools.panel_generation != self.panel_generation {
            return base.child("Message no longer selected.");
        }
        let base = base.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(preview(m)),
        );
        let Some((selected, state)) = app.message_tools.selected.as_ref() else {
            return base.child("Message no longer selected.");
        };
        if *selected != target {
            return base.child("Message no longer selected.");
        }
        match state {
            Availability::Loading => base.child("Checking available actions…"),
            Availability::Failed(reason) => base.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(reason.clone()),
            ),
            Availability::Ready(g) => {
                let owner = self.owner.clone();
                let comments_button = || {
                    let weak = owner.clone();
                    let label = m
                        .comment_count
                        .map(|n| format!("Comments · {n}"))
                        .unwrap_or_else(|| "Comments".into());
                    Button::new("comments-action")
                        .label(label)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |app, cx| app.open_comments(target, w, cx));
                        })
                };
                if self.comments_only {
                    return if g.comments
                        && m.channel_post
                        && app.granted(target).is_some_and(|g| g.comments)
                    {
                        base.child(h_flex().child(comments_button()))
                    } else {
                        base.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Comments are unavailable for this post."),
                        )
                    };
                }
                if let Some(p) = app.cache_panel(target, self.panel_generation, &owner, cx) {
                    return base.child(p);
                }
                if app.cache_busy() {
                    return base.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Waiting for the previous downloaded copy operation."),
                    );
                }
                let cache = app.cache_eligible(target);
                let composing_busy = app.attachments.reviewing(target.chat)
                    || app.conversation.is_sending(target.chat)
                    || app
                        .message_tools
                        .edits_pending
                        .iter()
                        .any(|p| p.chat == target.chat);
                let deleting = app.message_tools.deletes_pending.contains(&target);
                let stop = m
                    .poll
                    .as_ref()
                    .is_some_and(|p| app.may_request_poll_stop(target, p));
                let compose = |id: &'static str, label: &'static str, edit: bool| {
                    let owner = owner.clone();
                    Button::new(id)
                        .label(label)
                        .disabled(composing_busy || (edit && app.edit_lane_busy()))
                        .on_click(move |_, w, cx| {
                            let _ =
                                owner.update(cx, |app, cx| app.compose_for(target, edit, w, cx));
                        })
                };
                let delete = |id: &'static str, label: &'static str, revoke: bool| {
                    let owner = owner.clone();
                    Button::new(id)
                        .ghost()
                        .label(label)
                        .disabled(deleting)
                        .on_click(move |_, w, cx| {
                            let _ = owner
                                .update(cx, |app, cx| app.confirm_delete(target, revoke, w, cx));
                        })
                };
                let writable = app.inbox.read(cx).delegate().can_send(target.chat) == Some(true);
                let can_read_date = app.date_available(target, cx);
                let lookup = app
                    .message_tools
                    .date_lookup
                    .as_ref()
                    .filter(|d| d.target == target && d.generation == self.panel_generation);
                let panel_generation = self.panel_generation;
                base.child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .when(g.reply && writable, |v| {
                            v.child(compose("reply-action", "Reply", false))
                        })
                        .when(g.reply && app.offer_quote(target, cx), |v| {
                            let weak = owner.clone();
                            v.child(
                                Button::new("quote-action")
                                    .ghost()
                                    .label("Quote selection…")
                                    .on_click(move |_, w, cx| {
                                        let _ = weak
                                            .update(cx, |app, cx| app.open_quote(target, w, cx));
                                    }),
                            )
                        })
                        .when(g.edit && crate::rich_edit_ui::supported_source(m), |v| {
                            v.child(compose(
                                "edit-action",
                                if m.formatting.has_spoiler() {
                                    "Edit · reveal spoilers"
                                } else {
                                    "Edit"
                                },
                                true,
                            ))
                        })
                        .when(g.forward && m.is_text, |v| {
                            let weak = owner.clone();
                            v.child(
                                Button::new("forward-action")
                                    .label("Forward…")
                                    .disabled(app.forwarding.active())
                                    .on_click(move |_, w, cx| {
                                        let _ = weak
                                            .update(cx, |app, cx| app.start_forward(target, w, cx));
                                    }),
                            )
                        })
                        .when(g.comments && m.channel_post, |v| v.child(comments_button()))
                        .when(g.react, |v| {
                            let weak = owner.clone();
                            v.child(
                                Button::new("react-action")
                                    .ghost()
                                    .label("React…")
                                    .disabled(app.reactions.active())
                                    .on_click(move |_, w, cx| {
                                        let _ = weak.update(cx, |app, cx| {
                                            app.open_reactions(target, w, cx)
                                        });
                                    }),
                            )
                        })
                        .when(stop, |v| {
                            let weak = owner.clone();
                            v.child(
                                Button::new("stop-poll-action")
                                    .ghost()
                                    .label("Stop poll…")
                                    .on_click(move |_, w, cx| {
                                        let _ = weak.update(cx, |app, cx| {
                                            app.request_poll_stop(target, w, cx)
                                        });
                                    }),
                            )
                        })
                        .when(can_read_date && lookup.is_none(), |v| {
                            let owner = owner.clone();
                            v.child(
                                Button::new("message-read-date")
                                    .ghost()
                                    .label("Read time…")
                                    .on_click(move |_, w, cx| {
                                        let _ = owner.update(cx, |app, cx| {
                                            app.lookup_read_date(target, panel_generation, w, cx)
                                        });
                                    }),
                            )
                        })
                        .when(cache, |v| {
                            let owner = owner.clone();
                            v.child(
                                Button::new("cache-review-open")
                                    .ghost()
                                    .label("Remove download…")
                                    .accessibility_label("Review removal of this downloaded copy")
                                    .on_click(move |_, w, cx| {
                                        let _ = owner.update(cx, |app, cx| {
                                            app.begin_cache_review(target, panel_generation, w, cx)
                                        });
                                    }),
                            )
                        })
                        .when(g.delete_self, |v| {
                            v.child(delete("delete-self-action", "Delete for me…", false))
                        })
                        .when(g.delete_all, |v| {
                            v.child(delete("delete-all-action", "Delete for everyone…", true))
                        })
                        .when(
                            !(g.reply && writable
                                || g.edit
                                || (g.forward && m.is_text)
                                || g.react
                                || (g.comments && m.channel_post)
                                || cache
                                || can_read_date
                                || g.delete_self
                                || g.delete_all
                                || stop),
                            |v| v.child("No actions are available for this message."),
                        ),
                )
                .when_some(lookup.filter(|_| can_read_date), |v, d| {
                    let label = d
                        .result
                        .map(read_date_label)
                        .unwrap_or_else(|| "Checking read time…".into());
                    v.child(
                        div()
                            .id("message-read-date-result")
                            .role(gpui_kit::Role::Label)
                            .aria_value(label.clone())
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(label)
                            .test_support(),
                    )
                })
            }
        }
    }
}
