//! Typed topic workspace with a separate scoped text composer and retained drafts.
//! Ordinary chat state and message/media actions remain in their own owners.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        bubble::{Bubble, BubbleVariant},
        button::*,
        input::{Input, InputEditsEvent, Textarea, TextareaState},
        list::{List, ListDelegate, ListItem, ListState},
        message::{Message as MessageRow, MessageAlignment, MessageContent, MessageHeader},
        message_scroller::MessageScroller,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command, Message,
    forum::{ConversationKey, ForumCommand, ForumCursor, ForumEvent, ForumTopic, TopicSendOutcome},
    validate_draft,
};

#[derive(Default)]
pub(crate) struct TopicRows {
    rows: Vec<ForumTopic>,
    loading: bool,
}
impl TopicRows {
    pub fn row(&self, ix: IndexPath) -> Option<&ForumTopic> {
        self.rows.get(ix.row)
    }
}
impl ListDelegate for TopicRows {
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
        Some((self.row(ix)?.key.topic()? as u64).into())
    }
    fn is_item_disabled(&self, _: IndexPath, _: &App) -> bool {
        self.loading
    }
    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let t = self.row(ix)?;
        let mut name = t.title.clone();
        if t.is_general {
            name.push_str(", general topic");
        }
        if t.closed {
            name.push_str(", closed");
        }
        if t.hidden {
            name.push_str(", hidden");
        }
        if t.pinned {
            name.push_str(", pinned");
        }
        if t.unread_count > 0 {
            name.push_str(&format!(", {} unread", t.unread_count));
        }
        Some(name.into())
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let topic = self.row(ix)?;
        Some(
            ListItem::new(("forum-topic", topic.key.topic()? as u64))
                .disabled(self.loading)
                .child(
                    h_flex()
                        .h(rems(3.5))
                        .items_center()
                        .gap_3()
                        .px_3()
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .gap_1()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .text_sm()
                                                .font_semibold()
                                                .truncate()
                                                .child(topic.title.clone()),
                                        )
                                        .when(topic.closed, |v| {
                                            v.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("Closed"),
                                            )
                                        })
                                        .when(topic.hidden, |v| {
                                            v.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("Hidden"),
                                            )
                                        })
                                        .when(topic.pinned, |v| {
                                            v.child(
                                                Icon::new(gpui_kit::assets::IconName::Pin)
                                                    .size_3()
                                                    .text_color(cx.theme().muted_foreground),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(
                                            topic
                                                .last_message
                                                .lines()
                                                .next()
                                                .unwrap_or_default()
                                                .to_owned(),
                                        ),
                                ),
                        )
                        .when(topic.unread_count > 0, |v| {
                            v.child(
                                div()
                                    .px_2()
                                    .rounded(cx.theme().radius)
                                    .bg(cx.theme().primary)
                                    .text_color(cx.theme().primary_foreground)
                                    .text_xs()
                                    .child(topic.unread_count.to_string()),
                            )
                        }),
                ),
        )
    }
}
use std::collections::HashMap;

pub(crate) struct Directory {
    chat: i64,
    generation: u64,
    query: String,
    next: Option<ForumCursor>,
    loading: bool,
    loaded: bool,
    stale: bool,
    truncated: bool,
    error: Option<String>,
}
pub(crate) struct Topic {
    pub(crate) key: ConversationKey,
    pub(crate) generation: u64,
    pub messages: Vec<Message>,
    pub(crate) editor: Entity<TextareaState>,
    _edits: Subscription,
    pub(crate) write_allowed: bool,
    loading: bool,
    has_more: bool,
    error: Option<(i64, String, bool)>,
}
#[derive(Default)]
struct TopicDraft {
    text: String,
    revision: u64,
    error: Option<String>,
}
struct PendingTopicSend {
    key: ConversationKey,
    operation: u64,
    revision: u64,
    text: String,
    unverified: bool,
}
#[derive(Default)]
pub(crate) struct ForumView {
    latest: u64,
    directory: Option<Directory>,
    pub topic: Option<Topic>,
    drafts: HashMap<ConversationKey, TopicDraft>,
    sending: HashMap<i64, PendingTopicSend>,
    edit_revision: u64,
    operation: u64,
}
impl ForumView {
    pub(crate) fn switch_busy(&self) -> bool {
        !self.sending.is_empty()
    }

    pub fn active(&self) -> bool {
        self.directory.is_some()
    }
    pub fn clear(&mut self) {
        self.directory = None;
        self.topic = None;
    }
    pub(crate) fn chat_busy(&self, chat: i64) -> bool {
        self.sending.contains_key(&chat)
    }
    pub(crate) fn busy_label(&self, chat: i64) -> Option<&'static str> {
        self.sending.get(&chat).map(|p| {
            if p.unverified {
                "Topic delivery is unverified. Sending is paused in this chat."
            } else {
                "A topic message is awaiting Telegram’s confirmation."
            }
        })
    }
    pub(crate) fn draft_revision(&self, key: ConversationKey) -> u64 {
        self.drafts.get(&key).map_or(0, |d| d.revision)
    }
    pub(crate) fn draft(&self, key: ConversationKey) -> &str {
        self.drafts.get(&key).map_or("", |d| d.text.as_str())
    }
    pub(crate) fn record_edit(&mut self, key: ConversationKey, text: String, user_edit: bool) {
        if !user_edit && self.draft(key) == text {
            return;
        }
        let Some(revision) = self.edit_revision.checked_add(1) else {
            return;
        };
        self.edit_revision = revision;
        let d = self.drafts.entry(key).or_default();
        d.text = text;
        d.revision = revision;
    }
}

impl Desktop {
    fn forum_interactive(&self) -> bool {
        self.workspace_ready() && !self.settings.visible() && !self.thread_view.active()
    }
    fn stash_topic_editor(&mut self, cx: &App) {
        if let Some(t) = self
            .forum_view
            .topic
            .as_ref()
            .filter(|t| !t.editor.read(cx).is_composing())
        {
            let key = t.key;
            let value = t.editor.read(cx).value().to_string();
            self.forum_view.record_edit(key, value, false);
        }
    }
    pub(crate) fn clear_forum_view(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.forum_view.active() {
            return;
        }
        self.transcript_paging.cancel();
        self.stash_topic_editor(cx);
        self.forum_view.clear();
        // Preserve the generation until a new session. Late replies from the
        // previous topic must not restart a cleared view.
        self.forum_history.update(cx, |s, cx| s.reset(0, cx));
        self.forum_rows.update(cx, |s, cx| {
            *s.delegate_mut() = Default::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.forum_query.update(cx, |s, cx| s.set_value("", w, cx));
    }
    pub(crate) fn focus_forum(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.forum_view.topic.is_some() {
            self.reading_focus.focus(w, cx);
        } else {
            self.forum_query.update(cx, |s, cx| s.focus(w, cx));
        }
    }
    pub(crate) fn browse_topics(
        &mut self,
        chat: i64,
        query: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.conversation.chat_id != Some(chat)
            || !self.forum_interactive()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.inbox.read(cx).delegate().forum_available(chat) != Some(true)
        {
            return;
        }
        let query = query.trim().to_owned();
        if query.chars().count() > 256 || query.contains('\0') {
            return;
        }
        let Some(generation) = self.forum_view.latest.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::Forum(ForumCommand::Browse {
                chat_id: chat,
                generation,
                query: query.clone(),
            }),
            cx,
        ) {
            return;
        }
        // Do not move or discard the ordinary chat's draft, edit, or scroll position.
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
        self.message_tools.selected = None;
        self.chat_tools.invalidate();
        self.clear_search(w, cx);
        self.stash_topic_editor(cx);
        self.forum_view.latest = generation;
        self.forum_view.topic = None;
        self.forum_view.directory = Some(Directory {
            chat,
            generation,
            query: query.clone(),
            next: None,
            loading: true,
            loaded: false,
            stale: false,
            truncated: false,
            error: None,
        });
        self.forum_rows.update(cx, |s, cx| {
            *s.delegate_mut() = TopicRows {
                rows: vec![],
                loading: true,
            };
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.forum_query.update(cx, |s, cx| {
            s.set_value(query, w, cx);
            s.focus(w, cx);
        });
        self.show_inbox = false;
        cx.notify();
    }
    pub(crate) fn submit_topic_query(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.forum_view.topic.is_some() || !self.forum_interactive() {
            return;
        }
        let Some(d) = self.forum_view.directory.as_ref() else {
            return;
        };
        let (chat, query) = (d.chat, self.forum_query.read(cx).value().to_string());
        if d.loading && d.query == query.trim() {
            return;
        }
        self.browse_topics(chat, query, w, cx);
    }
    pub(crate) fn more_topics(&mut self, cx: &mut Context<Self>) {
        if !self.forum_interactive() {
            return;
        }
        let Some(d) = self.forum_view.directory.as_ref() else {
            return;
        };
        let Some(cursor) = d.next else { return };
        if d.loading || self.forum_view.topic.is_some() {
            return;
        }
        if self.command(
            Command::Forum(ForumCommand::More {
                chat_id: d.chat,
                generation: d.generation,
                cursor,
            }),
            cx,
        ) {
            if let Some(d) = self.forum_view.directory.as_mut() {
                d.loading = true;
                d.error = None;
            }
            self.forum_rows.update(cx, |s, cx| {
                s.delegate_mut().loading = true;
                cx.notify();
            });
            cx.notify();
        }
    }
    pub(crate) fn select_topic(
        &mut self,
        key: ConversationKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.forum_interactive() {
            return;
        }
        let Some(d) = self.forum_view.directory.as_ref() else {
            return;
        };
        if d.chat != key.chat_id
            || d.loading
            || !d.loaded
            || self.forum_view.topic.is_some()
            || !self
                .forum_rows
                .read(cx)
                .delegate()
                .rows
                .iter()
                .any(|t| t.key == key)
        {
            return;
        }
        let Some(generation) = self.forum_view.latest.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::Forum(ForumCommand::Select {
                key,
                directory_generation: d.generation,
                generation,
            }),
            cx,
        ) {
            return;
        }
        self.stash_topic_editor(cx);
        let editor = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder("Write to this topic")
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        self.restore_topic_if_pristine(key);
        let cached = self.forum_view.draft(key).to_string();
        editor.update(cx, |s, cx| s.set_value(cached, w, cx));
        let edits = cx.subscribe_in(
            &editor,
            w,
            move |view, state, event: &InputEditsEvent, w, cx| {
                if view.forum_view.topic.as_ref().is_some_and(|t| {
                    t.key == key && t.generation == generation && t.editor == *state
                }) && let Some((_, after)) = event.edits().last()
                {
                    // Immutable snapshots keep revision identity even if an edit
                    // returns to the previous text before Telegram acknowledges.
                    let text = after.to_string();
                    if state.read(cx).is_composing() || state.read(cx).value().as_ref() != text {
                        return;
                    }
                    if !state.read(cx).focus_handle(cx).is_focused(w)
                        || w.has_active_dialog(cx)
                        || w.has_active_sheet(cx)
                        || (Self::narrow(w) && view.show_inbox)
                        || view.thread_view.active()
                        || !view.topic_writable(key, generation, cx)
                    {
                        let saved = view.forum_view.draft(key);
                        if state.read(cx).value().as_ref() != saved {
                            state.update(cx, |s, cx| s.set_value(saved.to_owned(), w, cx));
                        }
                        return;
                    }
                    view.forum_view.record_edit(key, text, true);
                    view.capture_topic_draft(key, cx);
                    cx.notify();
                }
            },
        );
        self.forum_view.latest = generation;
        self.forum_view.topic = Some(Topic {
            key,
            generation,
            messages: vec![],
            editor,
            _edits: edits,
            write_allowed: false,
            loading: true,
            has_more: false,
            error: None,
        });
        self.forum_history.update(cx, |s, cx| s.reset(0, cx));
        self.reading_focus.focus(w, cx);
        cx.notify();
    }
    pub(crate) fn earlier_topic_messages(&mut self, cx: &mut Context<Self>) {
        if !self.forum_interactive() {
            return;
        }
        let Some(t) = self.forum_view.topic.as_ref() else {
            return;
        };
        if t.loading {
            return;
        }
        let from = if let Some((from, _, retryable)) = &t.error {
            if !retryable {
                return;
            }
            *from
        } else if t.has_more {
            match t.messages.iter().map(|m| m.id).min() {
                Some(id) => id,
                None => return,
            }
        } else {
            return;
        };
        if self.command(
            Command::Forum(ForumCommand::Earlier {
                key: t.key,
                generation: t.generation,
                from_message_id: from,
            }),
            cx,
        ) {
            if let Some(t) = self.forum_view.topic.as_mut() {
                t.loading = true;
                t.error = None;
            }
            cx.notify();
        }
    }
    pub(crate) fn back_to_topics(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.forum_interactive() {
            return;
        }
        let Some(t) = self.forum_view.topic.as_ref() else {
            return;
        };
        if self.command(
            Command::Forum(ForumCommand::BackToTopics {
                key: t.key,
                generation: t.generation,
            }),
            cx,
        ) {
            self.stash_topic_editor(cx);
            self.forum_view.topic = None;
            self.forum_rows.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
        }
    }
    /// Only the normal chat's backend scope is restored; its own history/draft
    /// entities were never repurposed for a forum topic.
    pub(crate) fn close_topics(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.forum_view.directory.as_ref() else {
            return true;
        };
        if !self.forum_interactive() {
            return false;
        }
        let chat = d.chat;
        if !self.command(
            Command::Forum(ForumCommand::Close {
                chat_id: chat,
                directory_generation: d.generation,
            }),
            cx,
        ) {
            return false;
        }
        self.clear_forum_view(w, cx);
        self.focus_conversation(chat, w, cx);
        cx.notify();
        true
    }
    pub(crate) fn topic_writable(&self, key: ConversationKey, generation: u64, cx: &App) -> bool {
        self.forum_interactive()
            && self
                .forum_view
                .topic
                .as_ref()
                .is_some_and(|t| t.key == key && t.generation == generation && t.write_allowed)
            && self
                .forum_rows
                .read(cx)
                .delegate()
                .rows
                .iter()
                .any(|r| r.key == key && !r.closed && !r.hidden)
            && self.inbox.read(cx).delegate().can_send(key.chat_id) == Some(true)
    }
    fn submit_topic_text(
        &mut self,
        key: ConversationKey,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.topic_writable(key, generation, cx)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.scoped_chat_busy(key.chat_id)
            || self.poll_creation.submitted_in(key.chat_id)
            || self.text_delivery.submitted_in(key.chat_id)
            || self.conversation.is_sending(key.chat_id)
            || self.attachments.sending(key.chat_id)
        {
            return;
        }
        let Some(t) = self.forum_view.topic.as_ref() else {
            return;
        };
        if t.editor.read(cx).is_composing() {
            return;
        }
        let text = t.editor.read(cx).value().to_string();
        if validate_draft(&text, &[]).is_err() {
            return;
        }
        self.forum_view.record_edit(key, text.clone(), false);
        let Some(d) = self.forum_view.drafts.get(&key) else {
            return;
        };
        let revision = d.revision;
        let Some(operation) = self.forum_view.operation.checked_add(1) else {
            return;
        };
        if self.command(
            Command::Forum(ForumCommand::SendText {
                key,
                generation,
                operation,
                draft_revision: revision,
                text: text.clone(),
            }),
            cx,
        ) {
            self.forum_view.operation = operation;
            self.forum_view.sending.insert(
                key.chat_id,
                PendingTopicSend {
                    key,
                    operation,
                    revision,
                    text,
                    unverified: false,
                },
            );
            self.forum_view.drafts.get_mut(&key).unwrap().error = None;
            cx.notify();
        }
    }
    fn topic_send_result(
        &mut self,
        key: ConversationKey,
        operation: u64,
        revision: u64,
        outcome: TopicSendOutcome,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self
            .forum_view
            .sending
            .get(&key.chat_id)
            .filter(|p| p.key == key && p.operation == operation && p.revision == revision)
        else {
            return;
        };
        if matches!(outcome, TopicSendOutcome::Unverified(_)) {
            let TopicSendOutcome::Unverified(reason) = outcome else {
                unreachable!()
            };
            self.forum_view
                .sending
                .get_mut(&key.chat_id)
                .unwrap()
                .unverified = true;
            self.forum_view.drafts.entry(key).or_default().error = Some(reason);
            cx.notify();
            return;
        }
        if matches!(outcome,TopicSendOutcome::Delivered{message_id} if message_id<=0) {
            return;
        }
        let sent = p.text.clone();
        // Capture an editor change that may not yet have emitted its event.
        self.stash_topic_editor(cx);
        self.forum_view.sending.remove(&key.chat_id);
        let d = self.forum_view.drafts.entry(key).or_default();
        let mut delivered = false;
        match outcome {
            TopicSendOutcome::Delivered { .. } => {
                d.error = None;
                if d.revision == revision
                    && d.text == sent
                    && !self
                        .forum_view
                        .topic
                        .as_ref()
                        .is_some_and(|t| t.key == key && t.editor.read(cx).is_composing())
                {
                    delivered = true;
                    d.text.clear();
                    if let Some(t) = self.forum_view.topic.as_ref().filter(|t| t.key == key) {
                        t.editor.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                }
            }
            TopicSendOutcome::Failed(reason) => d.error = Some(reason),
            TopicSendOutcome::Unverified(_) => unreachable!(),
        }
        if delivered {
            self.private_draft_delivered(key, revision, cx);
        }
        cx.notify();
    }
    pub(crate) fn receive_forum(
        &mut self,
        event: ForumEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ForumEvent::SendResult {
                key,
                operation,
                draft_revision,
                outcome,
            } => {
                // A submitted send belongs to its original draft even while
                // another topic, Settings or the account screen is visible.
                self.topic_send_result(key, operation, draft_revision, outcome, w, cx);
            }
            _ if !self.workspace_ready() => return,
            ForumEvent::WriteAccess {
                key,
                generation,
                allowed,
            } => {
                if let Some(t) = self
                    .forum_view
                    .topic
                    .as_mut()
                    .filter(|t| t.key == key && t.generation == generation)
                {
                    t.write_allowed = allowed;
                    if !allowed
                        && !self.settings.visible()
                        && t.editor.read(cx).focus_handle(cx).is_focused(w)
                    {
                        self.reading_focus.focus(w, cx);
                    }
                }
            }
            ForumEvent::Topics {
                chat_id,
                generation,
                topics,
                next,
                loading,
                stale,
                truncated,
            } => {
                let Some(d) = self.forum_view.directory.as_mut() else {
                    return;
                };
                if d.chat != chat_id
                    || d.generation != generation
                    || self.conversation.chat_id != Some(chat_id)
                {
                    return;
                }
                d.next = next;
                d.loading = loading;
                d.stale = stale;
                d.truncated = truncated;
                if !loading {
                    d.loaded = true;
                }
                self.forum_rows.update(cx, |s, cx| {
                    let selected = s
                        .selected_index()
                        .and_then(|ix| s.delegate().row(ix))
                        .map(|r| r.key);
                    let rows = topics
                        .into_iter()
                        .filter(|t| t.key.chat_id == chat_id && t.key.topic().is_some())
                        .collect();
                    *s.delegate_mut() = TopicRows { rows, loading };
                    let ix = selected
                        .and_then(|k| s.delegate().rows.iter().position(|t| t.key == k))
                        .map(IndexPath::new);
                    s.set_selected_index(ix, w, cx);
                    cx.notify();
                });
            }
            ForumEvent::TopicsFailed {
                chat_id,
                generation,
                reason,
            } => {
                let Some(d) = self
                    .forum_view
                    .directory
                    .as_mut()
                    .filter(|d| d.chat == chat_id && d.generation == generation)
                else {
                    return;
                };
                d.loading = false;
                d.error = Some(reason);
                self.forum_rows.update(cx, |s, cx| {
                    s.delegate_mut().loading = false;
                    cx.notify();
                });
            }
            ForumEvent::History {
                key,
                generation,
                messages,
                has_more,
                loading,
                failed_from,
            } => {
                let Some(t) = self
                    .forum_view
                    .topic
                    .as_mut()
                    .filter(|t| t.key == key && t.generation == generation)
                else {
                    return;
                };
                if self.conversation.chat_id != Some(key.chat_id) {
                    return;
                }
                let new: Vec<_> = messages
                    .into_iter()
                    .filter(|m| m.chat_id == key.chat_id)
                    .collect();
                let old = &t.messages;
                let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
                let suffix = old[prefix..]
                    .iter()
                    .rev()
                    .zip(new[prefix..].iter().rev())
                    .take_while(|(a, b)| a == b)
                    .count();
                let remove = prefix..old.len() - suffix;
                let insert = new.len() - prefix - suffix;
                t.messages = new;
                t.loading = loading;
                t.has_more = has_more;
                if !loading && failed_from.is_none() {
                    t.error = None;
                }
                if !remove.is_empty() || insert != 0 {
                    self.forum_history
                        .update(cx, |s, cx| s.splice(remove, insert, cx));
                }
            }
            ForumEvent::HistoryFailed {
                key,
                generation,
                from_message_id,
                retryable,
                reason,
            } => {
                if let Some(t) = self
                    .forum_view
                    .topic
                    .as_mut()
                    .filter(|t| t.key == key && t.generation == generation)
                {
                    t.loading = false;
                    t.error = Some((from_message_id, reason, retryable));
                }
            }
        }
        cx.notify();
    }

    fn topic_footer(&self, t: &Topic, cx: &mut Context<Self>) -> AnyElement {
        let key = t.key;
        let generation = t.generation;
        let writable = self.topic_writable(key, generation, cx);
        let busy = self.scoped_chat_busy_label(key.chat_id);
        let valid = validate_draft(&t.editor.read(cx).value(), &[]).is_ok()
            && !t.editor.read(cx).is_composing();
        let pending = busy.is_some();
        let other_pending = self.conversation.is_sending(key.chat_id)
            || self.attachments.sending(key.chat_id)
            || self.poll_creation.submitted_in(key.chat_id)
            || self.text_delivery.submitted_in(key.chat_id);
        v_flex().gap_2().px_4().py_3().border_t_1().border_color(cx.theme().border)
            .when_some(self.forum_view.drafts.get(&key).and_then(|d|d.error.clone()),|v,e|
                v.child(div().text_sm().text_color(cx.theme().danger).child(e)))
            .when_some(busy,|v,label|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child(label)))
            .when(other_pending && !pending,|v|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Another chat message is awaiting confirmation.")))
            .when(!writable,|v|v.child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Read-only topic. Sending is unavailable. Return to Topics to review access.")))
            .when(writable,|v|v
                .when(self.draft_notice_visible(key),|v|v.child(self.private_draft_notice(key,cx)))
                .child(h_flex().gap_2().items_end()
                    .child(div().min_w_0().flex_1()
                        .on_action(cx.listener(move |view,action:&gpui_kit::component::input::Enter,w,cx|{
                            if action.shift {cx.propagate();} else {view.submit_topic_text(key,generation,w,cx);}
                        }))
                        .child(Textarea::new(&t.editor).aria_label("Topic message. Enter to send, Shift Enter for a new line.")))
                    .child(Button::new("send-topic-message").primary().label("Send")
                        .accessibility_label("Send text to this topic")
                        .disabled(!valid || pending || other_pending)
                        .on_click(cx.listener(move |view,_,w,cx|view.submit_topic_text(key,generation,w,cx)))))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Text only. Replies, attachments and other topic actions are not yet supported.")))
            .into_any_element()
    }

    pub(crate) fn forum_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.forum_view.directory.as_ref() else {
            return div().into_any_element();
        };
        let chat = d.chat;
        let chat_title = self
            .inbox
            .read(cx)
            .delegate()
            .title(chat)
            .unwrap_or("Chat")
            .to_owned();
        let header = h_flex()
            .h(rems(3.75))
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("forum-back-chat")
                    .ghost()
                    .small()
                    .label("Chat")
                    .accessibility_label("Back to chat")
                    .on_click(cx.listener(|view, _, w, cx| {
                        view.close_topics(w, cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_semibold()
                    .truncate()
                    .child(chat_title),
            );
        if let Some(t) = self.forum_view.topic.as_ref() {
            let info = self
                .forum_rows
                .read(cx)
                .delegate()
                .rows
                .iter()
                .find(|r| r.key == t.key);
            let title = info
                .map(|r| r.title.clone())
                .unwrap_or_else(|| "Topic".into());
            let count = t.messages.len();
            let owner = cx.weak_entity();
            let history = MessageScroller::new(
                "forum-history",
                self.forum_history.clone(),
                move |ix, _, cx| {
                    owner
                        .upgrade()
                        .and_then(|view| {
                            let app = view.read(cx);
                            let rows = &app.forum_view.topic.as_ref()?.messages;
                            let m = rows.get(ix)?;
                            let previous = ix.checked_sub(1).and_then(|before| rows.get(before));
                            let reply = crate::transcript::reply_preview(m, rows.iter());
                            let row = scoped_readonly_row(
                                m,
                                previous,
                                false,
                                None,
                                ("forum-message", "forum-body"),
                                reply,
                                cx,
                            );
                            Some(app.transcript_paging.row(&app.forum_history, ix, row))
                        })
                        .unwrap_or_else(|| div().into_any_element())
                },
            )
            .with_row_style(StyleRefinement::default().px_3().pb_0())
            .size_full();
            return v_flex()
                .id("forum-pane")
                .track_focus(&self.navigation.conversation)
                .role(Role::Region)
                .aria_label("Forum topic")
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .child(header)
                .child(
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("forum-back-topics")
                                .small()
                                .ghost()
                                .label("Topics")
                                .accessibility_label("Back to topics")
                                .on_click(cx.listener(|view, _, w, cx| view.back_to_topics(w, cx))),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .font_semibold()
                                .truncate()
                                .child(title),
                        )
                        .when(info.is_some_and(|r| r.closed), |h| {
                            h.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Closed"),
                            )
                        }),
                )
                .when(t.has_more || t.error.is_some(), |v| {
                    v.child(
                        v_flex()
                            .px_4()
                            .gap_2()
                            .when_some(
                                t.error.as_ref().map(|(_, error, _)| error.clone()),
                                |v, e| {
                                    v.child(div().text_sm().text_color(cx.theme().danger).child(e))
                                },
                            )
                            .when(
                                t.error.as_ref().is_none_or(|(_, _, retryable)| *retryable),
                                |v| {
                                    v.child(
                                        Button::new("forum-earlier")
                                            .small()
                                            .ghost()
                                            .label(if t.error.is_some() {
                                                "Retry history"
                                            } else {
                                                "Earlier messages"
                                            })
                                            .loading(t.loading)
                                            .disabled(t.loading)
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                view.earlier_topic_messages(cx)
                                            })),
                                    )
                                },
                            ),
                    )
                })
                .child(self.reading_region(
                    "forum-transcript",
                    "Topic history",
                    &self.forum_history,
                    if count > 0 {
                        history.into_any_element()
                    } else {
                        v_flex()
                            .size_full()
                            .justify_center()
                            .items_center()
                            .px_4()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if t.loading {
                                "Loading topic history…"
                            } else if t.error.is_some() {
                                "Topic history is unavailable."
                            } else {
                                "No messages in this topic."
                            })
                            .into_any_element()
                    },
                    cx,
                ))
                .child(self.topic_footer(t, cx))
                .into_any_element();
        }
        let query = self.forum_query.read(cx).value();
        let valid = query.trim().chars().count() <= 256
            && !query.contains('\0')
            && self.inbox.read(cx).delegate().forum_available(chat) == Some(true);
        let empty = self.forum_rows.read(cx).delegate().rows.is_empty();
        v_flex()
            .id("forum-pane")
            .track_focus(&self.navigation.conversation)
            .role(Role::Region)
            .aria_label("Forum topics")
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                v_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .child(div().text_lg().font_semibold().child("Topics"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(
                                Input::new(&self.forum_query).aria_label("Search topic names"),
                            ))
                            .child(
                                Button::new("forum-search")
                                    .label(if d.query == query.trim() {
                                        "Refresh"
                                    } else {
                                        "Search"
                                    })
                                    .loading(d.loading&&d.query==query.trim())
                                    .disabled(!valid||(d.loading&&d.query==query.trim()))
                                    .on_click(
                                        cx.listener(|view, _, w, cx| {
                                            view.submit_topic_query(w, cx)
                                        }),
                                    ),
                            ),
                    )
                    .when(query.trim().chars().count()>256||query.contains('\0'), |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child("Enter up to 256 characters."),
                        )
                    })
                    .when(d.truncated, |v|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Topic result limit reached. Narrow your search to see additional topics.")))
                .when(d.stale, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    "Topic activity changed. Refresh to update the unread counts.",
                                ),
                        )
                    })
                    .when_some(d.error.clone(), |v, e| {
                        v.child(div().text_sm().text_color(cx.theme().danger).child(e))
                    }),
            )
            .child(div().flex_1().min_h_0().child(if empty {
                v_flex()
                    .px_4()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if d.loading {
                        "Loading topics…"
                    } else if d.error.is_some() {
                        "Topics are unavailable."
                    } else {
                        "No topics found."
                    })
                    .into_any_element()
            } else {
                List::new(&self.forum_rows).size_full().into_any_element()
            }))
            .when(d.next.is_some(), |v| {
                v.child(
                    div().px_4().py_3().child(
                        Button::new("forum-more")
                            .small()
                            .label("More topics")
                            .loading(d.loading)
                            .disabled(d.loading)
                            .on_click(cx.listener(|view, _, _, cx| view.more_topics(cx))),
                    ),
                )
            })
            .into_any_element()
    }
}
pub(crate) fn scoped_readonly_row(
    message: &Message,
    previous: Option<&Message>,
    section_break: bool,
    section: Option<&'static str>,
    ids: (&'static str, &'static str),
    reply_preview: Option<String>,
    cx: &App,
) -> AnyElement {
    let rhythm = crate::transcript::Rhythm::new(message, previous, section_break);
    let alignment = if message.outgoing {
        MessageAlignment::End
    } else {
        MessageAlignment::Start
    };
    let name = if message.outgoing {
        "You"
    } else {
        message.sender.as_str()
    };
    let row = MessageRow::new()
        .alignment(alignment)
        .with_stack_style(StyleRefinement::default().gap_1())
        .when(rhythm.new_sender && !name.is_empty(), |row| {
            row.header(
                MessageHeader::new().items_center().child(
                    div()
                        .id(("scoped-sender", message.id as u64))
                        .test_support()
                        .truncate()
                        .child(name.to_owned()),
                ),
            )
        })
        .content(
            MessageContent::new().bubble(
                Bubble::new()
                    .alignment(alignment)
                    .with_variant(if message.outgoing {
                        BubbleVariant::Tinted
                    } else {
                        BubbleVariant::Secondary
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .max_w(rems(36.))
                            .gap_0()
                            .when_some(reply_preview, |v, quote| {
                                v.child(
                                    div()
                                        .id(("reply-preview", message.id as u64))
                                        .role(Role::Label)
                                        .aria_value(quote.clone())
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(quote),
                                )
                            })
                            .child(crate::rich_text::readonly_content(message, ids.1, cx))
                            .when_some(rhythm.time.clone(), |v, time| {
                                v.child(
                                    h_flex()
                                        .justify_end()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(time),
                                )
                            }),
                    ),
            ),
        );
    rhythm.wrap(ids.0, row, section, false, cx)
}
