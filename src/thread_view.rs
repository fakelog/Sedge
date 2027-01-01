//! Native channel comments. The canonical discussion owns its transcript,
//! exact source-scoped draft and submitted plain-text delivery.
use crate::{desktop::Desktop, forum::scoped_readonly_row, message_actions::Target};
use gpui_kit::{
    component::{
        button::*,
        input::{InputEditsEvent, Textarea, TextareaState},
        message_scroller::MessageScroller,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::{HashMap, HashSet};
use telegram_core::{
    Command, Message,
    forum::{ConversationKey, TopicSendOutcome as O},
    thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    validate_draft,
};

#[derive(Clone, PartialEq, Eq)]
struct Row {
    message: Message,
    root: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CommentDraftKey {
    pub source: ThreadSource,
    pub key: ConversationKey,
}
struct Editor {
    state: Entity<TextareaState>,
    _edits: Subscription,
}
#[derive(Default)]
struct Draft {
    text: String,
    revision: u64,
    error: Option<String>,
}
struct Pending {
    target: CommentDraftKey,
    operation: u64,
    revision: u64,
    text: String,
    unverified: bool,
}
pub(crate) struct Discussion {
    source: ThreadSource,
    generation: u64,
    key: Option<ConversationKey>,
    title: String,
    count: Option<u32>,
    rows: Vec<Row>,
    loading: bool,
    next_from: Option<i64>,
    error: Option<(i64, String, bool)>,
    write_allowed: bool,
    editor: Option<Editor>,
}
#[derive(Default)]
pub(crate) struct ThreadView {
    latest: u64,
    current: Option<Discussion>,
    drafts: HashMap<CommentDraftKey, Draft>,
    sending: HashMap<i64, Pending>,
    edit_revision: u64,
    operation: u64,
}
impl ThreadView {
    pub(crate) fn switch_busy(&self) -> bool {
        !self.sending.is_empty()
    }

    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }
    pub(crate) fn scope_identity(&self) -> Option<(ThreadSource, u64)> {
        let d = self.current.as_ref()?;
        Some((d.source, d.generation))
    }
    pub(crate) fn canonical_chat(&self) -> Option<i64> {
        self.current.as_ref()?.key.map(|k| k.chat_id)
    }
    pub(crate) fn chat_busy(&self, chat: i64) -> bool {
        self.sending.contains_key(&chat)
    }
    pub(crate) fn busy_label(&self, chat: i64) -> Option<&'static str> {
        self.sending.get(&chat).map(|p| {
            if p.unverified {
                "Comment delivery is unverified. Sending is paused in this chat."
            } else {
                "A comment is awaiting Telegram's confirmation."
            }
        })
    }
    pub(crate) fn draft(&self, target: CommentDraftKey) -> &str {
        self.drafts.get(&target).map_or("", |d| d.text.as_str())
    }
    fn record_edit(&mut self, target: CommentDraftKey, text: String, user_edit: bool) {
        if !user_edit && self.draft(target) == text {
            return;
        }
        let Some(revision) = self.edit_revision.checked_add(1) else {
            return;
        };
        self.edit_revision = revision;
        let d = self.drafts.entry(target).or_default();
        d.text = text;
        d.revision = revision;
    }
    pub(crate) fn editor(
        &self,
        target: CommentDraftKey,
        generation: u64,
    ) -> Option<Entity<TextareaState>> {
        let d = self.current.as_ref().filter(|d| {
            d.source == target.source && d.key == Some(target.key) && d.generation == generation
        })?;
        Some(d.editor.as_ref()?.state.clone())
    }
    pub(crate) fn focused_editor(&self, w: &Window, cx: &App) -> Option<(CommentDraftKey, u64)> {
        let d = self.current.as_ref()?;
        let key = d.key?;
        let editor = d.editor.as_ref()?;
        editor
            .state
            .read(cx)
            .focus_handle(cx)
            .is_focused(w)
            .then_some((
                CommentDraftKey {
                    source: d.source,
                    key,
                },
                d.generation,
            ))
    }
}
impl Desktop {
    pub(crate) fn scoped_chat_busy(&self, chat: i64) -> bool {
        self.contact_cards.busy(chat)
            || self.locations.busy_in(chat)
            || self.scoped_chat_busy_without_reviewed_basic(chat)
    }
    pub(crate) fn scoped_chat_busy_without_reviewed_basic(&self, chat: i64) -> bool {
        self.forum_view.chat_busy(chat)
            || self.thread_view.chat_busy(chat)
            || self.voice_recorder.sending(chat)
    }
    pub(crate) fn scoped_chat_busy_label(&self, chat: i64) -> Option<&'static str> {
        self.forum_view
            .busy_label(chat)
            .or_else(|| self.thread_view.busy_label(chat))
            .or_else(|| self.locations.busy_label(chat))
            .or_else(|| {
                self.voice_recorder
                    .sending(chat)
                    .then_some("Voice delivery is awaiting confirmation.")
            })
    }
    pub(crate) fn scoped_history_active(&self) -> bool {
        self.forum_view.active() || self.thread_view.active()
    }
    pub(crate) fn open_comments(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.scoped_history_active()
            || self.person_info_active()
            || self.group_info.active()
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
            || self.contacts.export_scope_blocked()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.forwarding.active()
            || self.reactions.active()
            || w.has_active_sheet(cx)
            || !self.granted(target).is_some_and(|g| g.comments)
        {
            return;
        }
        let Some(m) = self.target_message(target).filter(|m| m.channel_post) else {
            return;
        };
        let count = m.comment_count;
        let Some(generation) = self.thread_view.latest.checked_add(1) else {
            return;
        };
        let source = ThreadSource {
            chat_id: target.chat,
            message_id: target.message,
        };
        if !self.command(Command::Thread(C::Open { source, generation }), cx) {
            return;
        }
        w.close_dialog(cx);
        self.dismiss_photo(w, cx);
        self.dismiss_audio(cx);
        self.dismiss_voice(w, cx);
        self.dismiss_video(w, cx);
        self.leave_poll_creation_scope(w, cx);
        self.leave_private_contact_management_scope(w, cx);
        self.leave_context_block_scope(w, cx);
        self.close_profile_photos(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.leave_poll_stop_scope(w, cx);
        self.leave_text_delivery_scope(w, cx);
        self.clear_poll_drafts(cx);
        self.invalidate_attachment_scope(cx);
        self.clear_search(w, cx);
        self.message_tools.selected = None;
        self.chat_tools.invalidate();
        self.thread_view.latest = generation;
        self.thread_view.current = Some(Discussion {
            source,
            generation,
            key: None,
            title: String::new(),
            count,
            rows: vec![],
            loading: true,
            next_from: None,
            error: None,
            write_allowed: false,
            editor: None,
        });
        self.thread_history.update(cx, |s, cx| s.reset(0, cx));
        self.show_inbox = false;
        self.reading_focus.focus(w, cx);
        cx.notify();
    }
    fn stash_comment_editor(&mut self, cx: &App) {
        if let Some(d) = self.thread_view.current.as_ref()
            && let Some(key) = d.key
            && let Some(editor) = d.editor.as_ref()
            && !editor.state.read(cx).is_composing()
        {
            let target = CommentDraftKey {
                source: d.source,
                key,
            };
            let val = editor.state.read(cx).value().to_string();
            self.thread_view.record_edit(target, val, false);
        }
    }
    pub(crate) fn clear_thread_view(&mut self, cx: &mut Context<Self>) {
        self.stash_comment_editor(cx);
        if self.thread_view.current.take().is_some() {
            self.transcript_paging.cancel();
            self.thread_history.update(cx, |s, cx| s.reset(0, cx));
            cx.notify();
        }
    }
    pub(crate) fn close_comments(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.thread_view.current.as_ref() else {
            return true;
        };
        if !self.workspace_ready() || self.settings.visible() {
            return false;
        }
        let source = d.source;
        if !self.command(
            Command::Thread(C::Close {
                source,
                generation: d.generation,
            }),
            cx,
        ) {
            return false;
        }
        self.clear_thread_view(cx);
        self.focus_conversation(source.chat_id, w, cx);
        cx.notify();
        true
    }
    fn earlier_comments(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.thread_view.current.as_ref().filter(|d| !d.loading) else {
            return;
        };
        let Some(key) = d.key else {
            return;
        };
        if !self.workspace_ready() || self.settings.visible() {
            return;
        }
        let from = match &d.error {
            Some((from, _, true)) => *from,
            Some((_, _, false)) => return,
            None => match d.next_from {
                Some(id) => id,
                None => return,
            },
        };
        if self.command(
            Command::Thread(C::Earlier {
                source: d.source,
                key,
                generation: d.generation,
                from_message_id: from,
            }),
            cx,
        ) {
            if let Some(d) = self.thread_view.current.as_mut() {
                d.loading = true;
                d.error = None;
            }
            cx.notify();
        }
    }
    fn refresh_comments(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.thread_view.current.as_ref().filter(|d| !d.loading) else {
            return;
        };
        let Some(key) = d.key else {
            return;
        };
        if !self.workspace_ready() || self.settings.visible() {
            return;
        }
        if self.command(
            Command::Thread(C::Refresh {
                source: d.source,
                key,
                generation: d.generation,
            }),
            cx,
        ) {
            self.stash_comment_editor(cx);
            if self.thread_view.focused_editor(w, cx).is_some() {
                self.reading_focus.focus(w, cx);
            }
            if let Some(d) = self.thread_view.current.as_mut() {
                d.write_allowed = false;
                d.editor = None;
                d.loading = true;
                d.error = None;
            }
            cx.notify();
        }
    }
    pub(crate) fn comment_writable(&self, target: CommentDraftKey, generation: u64) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.forum_view.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.contacts.export_scope_blocked()
            && !self.forwarding.active()
            && !self.reactions.active()
            && self.conversation.chat_id == Some(target.source.chat_id)
            && self.thread_view.current.as_ref().is_some_and(|d| {
                d.source == target.source
                    && d.key == Some(target.key)
                    && d.generation == generation
                    && d.write_allowed
                    && d.editor.is_some()
            })
    }
    fn comment_access(
        &mut self,
        target: CommentDraftKey,
        generation: u64,
        allowed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.conversation.chat_id != Some(target.source.chat_id)
            || !self.thread_view.current.as_ref().is_some_and(|d| {
                d.source == target.source && d.key == Some(target.key) && d.generation == generation
            })
        {
            return;
        }
        if !allowed {
            self.stash_comment_editor(cx);
            if !self.settings.visible() && self.thread_view.focused_editor(w, cx).is_some() {
                self.reading_focus.focus(w, cx);
            }
        }
        let d = self.thread_view.current.as_mut().unwrap();
        d.write_allowed = allowed;
        // Commit only an actual, non-composing draft. Removing the old input
        // also drops preedit and stale callbacks when access is later restored.
        if !allowed {
            d.editor = None;
        }
        if allowed && d.editor.is_none() {
            let state = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .placeholder("Write a comment")
                    .auto_grow(1, 5)
                    .submit_on_enter(true)
            });
            let cached = self.thread_view.draft(target).to_string();
            state.update(cx, |s, cx| s.set_value(cached, w, cx));
            let edits = cx.subscribe_in(
                &state,
                w,
                move |view, state, event: &InputEditsEvent, w, cx| {
                    if view.thread_view.editor(target, generation).as_ref() == Some(state)
                        && let Some((_, after)) = event.edits().last()
                    {
                        let text = after.to_string();
                        if state.read(cx).is_composing() || state.read(cx).value().as_ref() != text
                        {
                            return;
                        }
                        if !state.read(cx).focus_handle(cx).is_focused(w)
                            || w.has_active_dialog(cx)
                            || w.has_active_sheet(cx)
                            || (Self::narrow(w) && view.show_inbox)
                            || !view.comment_writable(target, generation)
                        {
                            let saved = view.thread_view.draft(target);
                            if state.read(cx).value().as_ref() != saved {
                                state.update(cx, |s, cx| s.set_value(saved.to_owned(), w, cx));
                            }
                            return;
                        }
                        // Comments remain memory-only, even when ordinary/topic
                        // device draft retention is explicitly enabled.
                        view.thread_view.record_edit(target, text, true);
                        cx.notify();
                    }
                },
            );
            self.thread_view.current.as_mut().unwrap().editor = Some(Editor {
                state,
                _edits: edits,
            });
        }
        cx.notify();
    }
    fn submit_comment_text(
        &mut self,
        target: CommentDraftKey,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = target.key.chat_id;
        if !self.comment_writable(target, generation)
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.scoped_chat_busy(chat)
            || self.poll_creation.submitted_in(chat)
            || self.text_delivery.submitted_in(chat)
            || self.conversation.is_sending(chat)
            || self.attachments.sending(chat)
        {
            return;
        }
        let Some(editor) = self.thread_view.editor(target, generation) else {
            return;
        };
        if editor.read(cx).is_composing() {
            return;
        }
        let text = editor.read(cx).value().to_string();
        if validate_draft(&text, &[]).is_err() {
            return;
        }
        self.thread_view.record_edit(target, text.clone(), false);
        let Some(d) = self.thread_view.drafts.get(&target) else {
            return;
        };
        let revision = d.revision;
        let Some(operation) = self.thread_view.operation.checked_add(1) else {
            return;
        };
        if self.command(
            Command::Thread(C::SendText {
                source: target.source,
                key: target.key,
                generation,
                operation,
                draft_revision: revision,
                text: text.clone(),
            }),
            cx,
        ) {
            self.thread_view.operation = operation;
            self.thread_view.sending.insert(
                chat,
                Pending {
                    target,
                    operation,
                    revision,
                    text,
                    unverified: false,
                },
            );
            self.thread_view.drafts.get_mut(&target).unwrap().error = None;
            cx.notify();
        }
    }
    fn comment_send_result(
        &mut self,
        target: CommentDraftKey,
        operation: u64,
        revision: u64,
        outcome: O,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = target.key.chat_id;
        let Some(p) =
            self.thread_view.sending.get(&chat).filter(|p| {
                p.target == target && p.operation == operation && p.revision == revision
            })
        else {
            return;
        };
        if let O::Unverified(reason) = outcome {
            self.thread_view.sending.get_mut(&chat).unwrap().unverified = true;
            self.thread_view.drafts.entry(target).or_default().error = Some(reason);
            cx.notify();
            return;
        }
        if matches!(outcome,O::Delivered{message_id} if message_id<=0) {
            return;
        }
        let sent = p.text.clone();
        self.stash_comment_editor(cx);
        self.thread_view.sending.remove(&chat);
        let d = self.thread_view.drafts.entry(target).or_default();
        match outcome {
            O::Delivered { .. } => {
                d.error = None;
                if d.revision == revision
                    && d.text == sent
                    && !self.thread_view.current.as_ref().is_some_and(|current| {
                        current.source == target.source
                            && current.key == Some(target.key)
                            && current
                                .editor
                                .as_ref()
                                .is_some_and(|editor| editor.state.read(cx).is_composing())
                    })
                {
                    d.text.clear();
                    if let Some(current) = self
                        .thread_view
                        .current
                        .as_ref()
                        .filter(|t| t.source == target.source && t.key == Some(target.key))
                        && let Some(editor) = current.editor.as_ref()
                    {
                        editor.state.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                }
            }
            O::Failed(reason) => d.error = Some(reason),
            O::Unverified(_) => unreachable!(),
        }
        cx.notify();
    }
    pub(crate) fn receive_thread(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        let event = match event {
            E::SendResult {
                source,
                key,
                operation,
                draft_revision,
                outcome,
            } => {
                return self.comment_send_result(
                    CommentDraftKey { source, key },
                    operation,
                    draft_revision,
                    outcome,
                    w,
                    cx,
                );
            }
            E::WriteAccess {
                source,
                key,
                generation,
                allowed,
            } => {
                return self.comment_access(
                    CommentDraftKey { source, key },
                    generation,
                    allowed,
                    w,
                    cx,
                );
            }
            event => event,
        };
        if !self.workspace_ready() {
            return;
        }
        if matches!(&event,E::Failed{source,key,generation,retryable:false,..} if self.thread_view.current.as_ref().is_some_and(|d|d.source==*source && d.generation==*generation && key.is_none_or(|k|d.key==Some(k))))
        {
            self.stash_comment_editor(cx);
            if !self.settings.visible() && self.thread_view.focused_editor(w, cx).is_some() {
                self.reading_focus.focus(w, cx);
            }
        }
        let Some(d) = self.thread_view.current.as_mut() else {
            return;
        };
        match event {
            E::History {
                source,
                key,
                generation,
                discussion_title,
                comment_count,
                roots,
                messages,
                next_from,
                loading,
                failed_from,
            } => {
                if source != d.source
                    || generation != d.generation
                    || self.conversation.chat_id != Some(source.chat_id)
                    || key.chat_id == source.chat_id
                    || key.chat_id == 0
                    || key.thread_id().is_none()
                    || d.key.is_some_and(|current| current != key)
                {
                    return;
                }
                let mut seen = HashSet::new();
                let mut new: Vec<_> = roots
                    .into_iter()
                    .filter(|m| m.chat_id == key.chat_id && m.id > 0 && seen.insert(m.id))
                    .map(|message| Row {
                        message,
                        root: true,
                    })
                    .collect();
                if !seen.contains(&key.thread_id().unwrap()) {
                    return;
                }
                new.extend(
                    messages
                        .into_iter()
                        .filter(|m| m.chat_id == key.chat_id && m.id > 0 && seen.insert(m.id))
                        .map(|message| Row {
                            message,
                            root: false,
                        }),
                );
                let prefix = d.rows.iter().zip(&new).take_while(|(a, b)| a == b).count();
                let suffix = d.rows[prefix..]
                    .iter()
                    .rev()
                    .zip(new[prefix..].iter().rev())
                    .take_while(|(a, b)| a == b)
                    .count();
                let remove = prefix..d.rows.len() - suffix;
                let insert = new.len() - prefix - suffix;
                d.rows = new;
                d.key = Some(key);
                d.title = discussion_title;
                d.count = comment_count;
                d.next_from = next_from.filter(|id| *id > 0);
                d.loading = loading;
                if !loading && failed_from.is_none() {
                    d.error = None;
                }
                if !remove.is_empty() || insert != 0 {
                    self.thread_history
                        .update(cx, |s, cx| s.splice(remove, insert, cx));
                }
            }
            E::Failed {
                source,
                key,
                generation,
                from_message_id,
                retryable,
                reason,
            } => {
                if source != d.source
                    || generation != d.generation
                    || key.is_some_and(|k| d.key != Some(k))
                {
                    return;
                }
                d.loading = false;
                d.error = Some((from_message_id, reason, retryable));
                if !retryable {
                    d.write_allowed = false;
                    d.editor = None;
                    d.key = None;
                    d.next_from = None;
                    d.rows.clear();
                    self.thread_history.update(cx, |s, cx| s.reset(0, cx));
                }
            }
            E::WriteAccess { .. } | E::SendResult { .. } => unreachable!(),
        }
        cx.notify();
    }
    fn thread_footer(&self, d: &Discussion, cx: &mut Context<Self>) -> AnyElement {
        let target = d.key.map(|key| CommentDraftKey {
            source: d.source,
            key,
        });
        let generation = d.generation;
        let writable = target.is_some_and(|target| self.comment_writable(target, generation));
        let busy = d
            .key
            .and_then(|key| self.scoped_chat_busy_label(key.chat_id));
        let other_pending = d.key.is_some_and(|key| {
            self.poll_creation.submitted_in(key.chat_id)
                || self.text_delivery.submitted_in(key.chat_id)
                || self.conversation.is_sending(key.chat_id)
                || self.attachments.sending(key.chat_id)
        });
        let error = target
            .and_then(|target| self.thread_view.drafts.get(&target))
            .and_then(|d| d.error.clone());
        let mut footer = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .when_some(error, |v, e| {
                v.child(div().text_sm().text_color(cx.theme().danger).child(e))
            })
            .when_some(busy, |v, label| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
            })
            .when(other_pending && busy.is_none(), |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Another chat message is awaiting confirmation."),
                )
            });
        if let Some(target) = target.filter(|_| writable)
            && let Some(editor) = d.editor.as_ref()
        {
            let valid = validate_draft(&editor.state.read(cx).value(), &[]).is_ok()
                && !editor.state.read(cx).is_composing();
            footer = footer
                .child(
                    h_flex()
                        .gap_2()
                        .items_end()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .on_action(cx.listener(
                                    move |view,
                                          action: &gpui_kit::component::input::Enter,
                                          w,
                                          cx| {
                                        if action.shift {
                                            cx.propagate();
                                        } else {
                                            view.submit_comment_text(target, generation, w, cx);
                                        }
                                    },
                                ))
                                .child(Textarea::new(&editor.state).aria_label(
                                    "Comment. Enter to send, Shift Enter for a new line.",
                                )),
                        )
                        .child(
                            Button::new("send-comment")
                                .primary()
                                .label("Send")
                                .accessibility_label("Send text to this discussion")
                                .disabled(!valid || busy.is_some() || other_pending)
                                .on_click(cx.listener(move |view, _, w, cx| {
                                    view.submit_comment_text(target, generation, w, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .id("comment-write-status")
                        .role(Role::Label)
                        .aria_value("Text only. Refresh to check for replies.")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Text only. Refresh to check for replies."),
                );
        } else {
            footer = footer.child(
                div()
                    .id("comment-write-status")
                    .role(Role::Label)
                    .aria_value("Read-only comments. Refresh to check access and new messages.")
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Read-only comments. Refresh to check access and new messages."),
            );
        }
        footer.into_any_element()
    }
    pub(crate) fn thread_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.thread_view.current.as_ref() else {
            return div().into_any_element();
        };
        let title = self
            .inbox
            .read(cx)
            .delegate()
            .title(d.source.chat_id)
            .unwrap_or("Channel")
            .to_owned();
        let count = d
            .count
            .map(|n| format!("{n} {}", if n == 1 { "comment" } else { "comments" }))
            .unwrap_or_else(|| "Comments".into());
        let roots = d.rows.iter().take_while(|r| r.root).count();
        let owner = cx.weak_entity();
        let history = MessageScroller::new(
            "thread-history",
            self.thread_history.clone(),
            move |ix, _, cx| {
                owner
                    .upgrade()
                    .and_then(|view| {
                        let app = view.read(cx);
                        let d = app.thread_view.current.as_ref()?;
                        let row = d.rows.get(ix)?;
                        let previous = ix.checked_sub(1).and_then(|before| d.rows.get(before));
                        let section_break = previous.is_some_and(|before| before.root != row.root);
                        let section = (ix == 0 && row.root).then_some(if roots == 1 {
                            "Discussion post"
                        } else {
                            "Discussion posts"
                        });
                        let reply = crate::transcript::reply_preview(
                            &row.message,
                            d.rows.iter().map(|r| &r.message),
                        );
                        let body = scoped_readonly_row(
                            &row.message,
                            previous.map(|r| &r.message),
                            section_break,
                            section,
                            ("thread-message", "thread-body"),
                            reply,
                            cx,
                        );
                        Some(app.transcript_paging.row(&app.thread_history, ix, body))
                    })
                    .unwrap_or_else(|| div().into_any_element())
            },
        )
        .with_row_style(StyleRefinement::default().px_3().pb_0())
        .size_full();
        let retry = d.error.as_ref().is_some_and(|(_, _, retryable)| *retryable);
        v_flex()
            .id("thread-pane")
            .test_support()
            .track_focus(&self.navigation.conversation)
            .role(Role::Region)
            .aria_label("Channel comments")
            .flex_1()
            .h_full()
            .min_h_0()
            .min_w_0()
            .child(
                h_flex()
                    .h(rems(3.75))
                    .px_4()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("thread-back-channel")
                            .ghost()
                            .small()
                            .label("Channel")
                            .accessibility_label("Back to channel")
                            .on_click(cx.listener(|view, _, w, cx| {
                                view.close_comments(w, cx);
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .font_semibold()
                            .truncate()
                            .child(title),
                    ),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .items_center()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .id("discussion-count")
                                    .role(Role::Label)
                                    .aria_value(count.clone())
                                    .font_semibold()
                                    .child(count),
                            )
                            .when(!d.title.is_empty() && d.key.is_some(), |v| {
                                v.child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("Discussion · {}", d.title)),
                                )
                            }),
                    )
                    .when(d.key.is_some(), |h| {
                        h.child(
                            Button::new("thread-refresh")
                                .small()
                                .ghost()
                                .label("Refresh")
                                .disabled(d.loading)
                                .on_click(
                                    cx.listener(|view, _, w, cx| view.refresh_comments(w, cx)),
                                ),
                        )
                    }),
            )
            .when_some(d.error.as_ref().map(|(_, e, _)| e.clone()), |v, e| {
                v.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(e),
                )
            })
            .when(
                (d.next_from.is_some() || retry) && d.error.as_ref().is_none_or(|(_, _, r)| *r),
                |v| {
                    v.child(
                        div().px_4().child(
                            Button::new("thread-earlier")
                                .small()
                                .ghost()
                                .label(if retry {
                                    "Retry history"
                                } else {
                                    "Earlier comments"
                                })
                                .loading(d.loading)
                                .disabled(d.loading)
                                .on_click(cx.listener(|view, _, _, cx| view.earlier_comments(cx))),
                        ),
                    )
                },
            )
            .child(self.reading_region(
                "thread-transcript",
                "Channel comments transcript",
                &self.thread_history,
                if d.rows.is_empty() {
                    v_flex()
                        .size_full()
                        .justify_center()
                        .items_center()
                        .px_4()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if d.loading {
                            "Loading discussion…"
                        } else if d.error.is_some() {
                            "Discussion unavailable."
                        } else {
                            "No comments."
                        })
                        .into_any_element()
                } else {
                    history.into_any_element()
                },
                cx,
            ))
            .child(self.thread_footer(d, cx))
            .into_any_element()
    }
}
