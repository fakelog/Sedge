//! One explicitly selected forum directory/topic. Normal chat state/drafts do
//! not enter these models. Raw TDLib topic identity gates every history/live row.
use super::{Request, State, content, error, kind, list, number, preview};
use crate::forum::{
    ConversationKey, ConversationScope, ForumCommand, ForumCursor, ForumEvent, ForumTopic,
};
use crate::{Event, Message, TextFormatting, formatting::parse};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const TOPIC_PAGE: i32 = 50;
const HISTORY_PAGE: i32 = 51;
const MAX_TOPICS: usize = 2000;
const MAX_TOPIC_PAGES: usize = 128;
const MAX_FETCH_INTERVENING: usize = 4096;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DirectoryRequest {
    chat: i64,
    supergroup: i64,
    generation: u64,
    view_generation: u64,
}
struct Directory {
    request: DirectoryRequest,
    query: String,
    verified: bool,
    revoked: bool,
    info_changes: HashMap<i32, (String, bool, bool, bool)>,
    pin_changes: HashMap<i32, bool>,
    rows: HashMap<i32, ForumTopic>,
    next: Option<ForumCursor>,
    offsets: HashSet<ForumCursor>,
    loading: bool,
    stale: bool,
    truncated: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct TopicRequest {
    key: ConversationKey,
    generation: u64,
    directory_generation: u64,
    serial: u64,
    from: i64,
}
struct TopicHistory {
    key: ConversationKey,
    generation: u64,
    serial: u64,
    rows: BTreeMap<i64, Message>,
    loading: Option<i64>,
    failed_from: Option<i64>,
    has_more: bool,
    write_access: Option<bool>,
    preflight_denied: bool,
    deletes: HashSet<i64>,
    edits: HashMap<i64, (String, bool, TextFormatting)>,
}
#[derive(Default)]
pub(super) struct ForumWorkspace {
    latest: u64,
    directory: Option<Directory>,
    topic: Option<TopicHistory>,
}
impl ForumWorkspace {
    pub(super) fn active(&self) -> bool {
        self.directory.is_some()
    }
    pub(super) fn close(&mut self) {
        self.directory = None;
        self.topic = None;
    }
    fn directory_event(&self) -> Option<Event> {
        let d = self.directory.as_ref()?;
        let mut topics: Vec<_> = d.rows.values().cloned().collect();
        topics.sort_by(|a, b| (b.order, b.key.topic()).cmp(&(a.order, a.key.topic())));
        Some(Event::Forum(ForumEvent::Topics {
            chat_id: d.request.chat,
            generation: d.request.generation,
            topics,
            next: d.next,
            loading: d.loading,
            stale: d.stale,
            truncated: d.truncated,
        }))
    }
    fn history_event(&self) -> Option<Event> {
        let t = self.topic.as_ref()?;
        let mut messages: Vec<_> = t.rows.values().cloned().collect();
        messages.sort_by_key(|m| (m.timestamp, m.id));
        Some(Event::Forum(ForumEvent::History {
            key: t.key,
            generation: t.generation,
            messages,
            has_more: t.has_more,
            loading: t.loading.is_some(),
            failed_from: t.failed_from,
        }))
    }
}
/// Null indicates the ordinary chat root, never General. Unsupported native
/// topic categories aren't conflated with either recognized scoped key.
pub(super) fn message_key(v: &Value) -> Option<ConversationKey> {
    let chat_id = number(&v["chat_id"]);
    if chat_id == 0 || kind(v) != "message" {
        return None;
    }
    let scope = match kind(&v["topic_id"]) {
        "messageTopicForum" => ConversationScope::Forum(
            i32::try_from(number(&v["topic_id"]["forum_topic_id"]))
                .ok()
                .filter(|id| *id > 0)?,
        ),
        "messageTopicThread" => {
            ConversationScope::Thread(number(&v["topic_id"]["message_thread_id"]))
        }
        "" if v.get("topic_id").is_some_and(Value::is_null) => ConversationScope::Chat,
        _ => return None,
    };
    if matches!(scope,ConversationScope::Thread(id)if id<=0) {
        return None;
    }
    Some(ConversationKey { chat_id, scope })
}
pub(super) fn topic_info(
    chat: i64,
    v: &Value,
) -> Option<(ConversationKey, String, bool, bool, bool)> {
    if kind(v) != "forumTopicInfo" || number(&v["chat_id"]) != chat {
        return None;
    }
    let id = i32::try_from(number(&v["forum_topic_id"]))
        .ok()
        .filter(|id| *id > 0)?;
    let title = v["name"].as_str()?.to_owned();
    Some((
        ConversationKey::forum(chat, id),
        title,
        v["is_general"].as_bool()?,
        v["is_closed"].as_bool()?,
        v["is_hidden"].as_bool()?,
    ))
}
fn topic_row(chat: i64, v: &Value) -> Option<ForumTopic> {
    if kind(v) != "forumTopic" {
        return None;
    }
    let (key, title, is_general, closed, hidden) = topic_info(chat, &v["info"])?;
    let last_message = if message_key(&v["last_message"]) == Some(key) {
        preview(&v["last_message"])
    } else {
        String::new()
    };
    Some(ForumTopic {
        key,
        title,
        is_general,
        closed,
        hidden,
        order: v["order"]
            .as_i64()
            .or_else(|| v["order"].as_str()?.parse().ok())?,
        pinned: v["is_pinned"].as_bool()?,
        unread_count: i32::try_from(v["unread_count"].as_i64()?)
            .ok()
            .filter(|n| *n >= 0)?,
        last_message,
    })
}
fn topic_cursor(v: &Value) -> Option<ForumCursor> {
    let c = ForumCursor {
        date: i32::try_from(v["next_offset_date"].as_i64()?).ok()?,
        message_id: v["next_offset_message_id"]
            .as_i64()
            .or_else(|| v["next_offset_message_id"].as_str()?.parse().ok())?,
        topic_id: i32::try_from(v["next_offset_forum_topic_id"].as_i64()?).ok()?,
    };
    (c.date >= 0 && c.message_id >= 0 && (c.topic_id > 0 || c == ForumCursor::default()))
        .then_some(c)
}
pub(super) fn readonly_message(mut m: Message) -> Message {
    // Scoped attachments and local cache handles have not been qualified.
    // Retain the human-readable content/formatting, never actionable paths.
    m.static_location = None;
    m.media = None;
    m.local_media = None;
    m.album = None;
    m.reactions = None;
    m.bot_keyboard = None;
    m.channel_post = false;
    m.comment_count = None;
    // Topic transcript is read-only. Keep only the already redacted
    // question, never actionable poll metadata or stale counts.
    if let Some(poll) = m.poll.take() {
        m.text = format!("Poll: {}", poll.question);
    }
    m
}
impl State {
    fn forum_session_ready(&self) -> bool {
        self.auth == crate::AuthStage::Ready && !self.account.signing_out()
    }
    fn directory_current(&self, r: DirectoryRequest) -> bool {
        self.forum_session_ready()
            && self.view.chat == r.chat
            && self.view.generation == r.view_generation
            && self
                .forum
                .directory
                .as_ref()
                .is_some_and(|d| d.request == r && !d.revoked)
            && self.access.supergroup_id(r.chat) == Some(r.supergroup)
    }
    fn history_current(&self, r: TopicRequest) -> bool {
        self.forum.directory.as_ref().is_some_and(|d| {
            self.directory_current(d.request)
                && d.verified
                && d.request.generation == r.directory_generation
        }) && self.forum.topic.as_ref().is_some_and(|t| {
            t.key == r.key
                && t.generation == r.generation
                && t.serial == r.serial
                && t.loading == Some(r.from)
        })
    }
    fn publish_forum_topics(&mut self) {
        if let Some(e) = self.forum.directory_event() {
            self.events.push_back(e);
        }
    }
    fn publish_forum_history(&mut self) {
        if let Some(e) = self.forum.history_event() {
            self.events.push_back(e);
        }
    }
    fn fail_forum_directory(&mut self, r: DirectoryRequest, reason: String) {
        if let Some(d) = self.forum.directory.as_mut().filter(|d| d.request == r) {
            d.loading = false;
        }
        self.events
            .push_back(Event::Forum(ForumEvent::TopicsFailed {
                chat_id: r.chat,
                generation: r.generation,
                reason,
            }));
    }
    fn fail_forum_history(&mut self, r: TopicRequest, reason: String) {
        if let Some(t) = self
            .forum
            .topic
            .as_mut()
            .filter(|t| t.key == r.key && t.generation == r.generation)
        {
            t.loading = None;
            t.failed_from = Some(r.from);
            t.edits.clear();
            t.deletes.clear();
        }
        self.events
            .push_back(Event::Forum(ForumEvent::HistoryFailed {
                key: r.key,
                generation: r.generation,
                from_message_id: r.from,
                retryable: self
                    .forum
                    .directory
                    .as_ref()
                    .is_some_and(|d| d.verified && d.request.generation == r.directory_generation),
                reason,
            }));
    }
    pub(super) fn forum_command(&mut self, command: ForumCommand) {
        match command {
            ForumCommand::Browse {
                chat_id,
                generation,
                query,
            } => self.browse_forum(chat_id, generation, query),
            ForumCommand::More {
                chat_id,
                generation,
                cursor,
            } => {
                let Some(d) = self.forum.directory.as_ref() else {
                    return;
                };
                if d.request.chat == chat_id
                    && d.request.generation == generation
                    && !d.loading
                    && d.verified
                    && d.next == Some(cursor)
                    && self.forum.topic.is_none()
                {
                    self.request_forum_topics(cursor);
                }
            }
            ForumCommand::Select {
                key,
                directory_generation,
                generation,
            } => self.open_topic(key, directory_generation, generation),
            ForumCommand::Earlier {
                key,
                generation,
                from_message_id,
            } => {
                let Some(t) = self.forum.topic.as_ref() else {
                    return;
                };
                let current = t.rows.keys().next().copied();
                if t.key == key
                    && t.generation == generation
                    && t.loading.is_none()
                    && (t.failed_from == Some(from_message_id)
                        || (t.failed_from.is_none()
                            && t.has_more
                            && current == Some(from_message_id)))
                {
                    self.request_topic_history(from_message_id);
                }
            }
            ForumCommand::SendText {
                key,
                generation,
                operation,
                draft_revision,
                text,
            } => self.send_topic_text(key, generation, operation, draft_revision, text),
            ForumCommand::BackToTopics { key, generation } => {
                if self
                    .forum
                    .topic
                    .as_ref()
                    .is_some_and(|t| t.key == key && t.generation == generation)
                {
                    self.forum.topic = None;
                    self.publish_forum_topics();
                }
            }
            ForumCommand::Close {
                chat_id,
                directory_generation,
            } => {
                if self.forum.directory.as_ref().is_some_and(|d| {
                    d.request.chat == chat_id && d.request.generation == directory_generation
                }) {
                    self.forum.close();
                    self.sync_all_poll_status();
                }
            }
        }
        self.cancel_obsolete_scoped_checks();
    }
    fn browse_forum(&mut self, chat: i64, generation: u64, query: String) {
        if generation <= self.forum.latest
            || self.thread.active()
            || self.contacts_workspace_open()
            || self.person_info_open()
            || self.group_info_open()
            || !self.forum_session_ready()
            || self.view.chat != chat
        {
            return;
        }
        let Some(supergroup) = self.access.supergroup_id(chat) else {
            self.events
                .push_back(Event::Forum(ForumEvent::TopicsFailed {
                    chat_id: chat,
                    generation,
                    reason: "This chat is not a known supergroup.".into(),
                }));
            return;
        };
        self.forum.latest = generation;
        self.forum.topic = None;
        let request = DirectoryRequest {
            chat,
            supergroup,
            generation,
            view_generation: self.view.generation,
        };
        self.forum.directory = Some(Directory {
            request,
            query: query.trim().to_owned(),
            verified: false,
            revoked: false,
            info_changes: HashMap::new(),
            pin_changes: HashMap::new(),
            rows: HashMap::new(),
            next: None,
            offsets: HashSet::new(),
            loading: true,
            stale: false,
            truncated: false,
        });
        self.clear_search();
        self.cancel_forward_scope("A separate forum topic scope was selected.");
        self.cancel_reaction_scope("A separate forum topic scope was selected.");
        self.cancel_poll_preflight("A separate forum topic scope was selected.");
        self.cancel_private_contact_scope();
        self.cancel_context_block_scope("A separate forum topic scope was selected.");
        self.cancel_poll_creation_scope("A separate forum topic scope was selected.");
        self.cancel_video_scope("A separate forum topic scope was selected before video dispatch.");
        self.cancel_album_scope("A separate forum topic scope was selected before album dispatch.");
        self.cancel_text_delivery_scope("A separate forum topic scope was selected.");
        self.sync_all_poll_status();
        self.invalidate_organization();
        self.view.selection = None;
        self.view.selection_epoch = self.view.selection_epoch.saturating_add(1);
        if query.chars().count() > 256 || query.contains('\0') {
            self.fail_forum_directory(
                request,
                "Enter a topic search of up to 256 characters.".into(),
            );
            return;
        }
        self.publish_forum_topics();
        self.request(
            Request::ForumVerify(request),
            json!({"@type":"getSupergroup","supergroup_id":supergroup}),
        );
    }
    pub(super) fn forum_verify_reply(&mut self, r: DirectoryRequest, v: &Value) {
        if !self.directory_current(r) {
            return;
        }
        // Exact native supergroup identity and explicit forum capability.
        if kind(v) == "supergroup" && number(&v["id"]) == r.supergroup {
            self.access.group(v, false);
            self.chats_dirty = true;
        }
        if kind(v) != "supergroup"
            || number(&v["id"]) != r.supergroup
            || v["is_forum"] != true
            || v["is_channel"] != false
            || v["is_direct_messages_group"] != false
        {
            self.fail_forum_directory(
                r,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Telegram did not confirm an accessible forum supergroup.".into()
                },
            );
            return;
        }
        self.forum.directory.as_mut().unwrap().verified = true;
        self.request_forum_topics(ForumCursor::default());
    }
    fn request_forum_topics(&mut self, cursor: ForumCursor) {
        let Some(d) = self.forum.directory.as_ref() else {
            return;
        };
        let r = d.request;
        let query = d.query.clone();
        if !self.directory_current(r) || !d.verified {
            return;
        }
        let d = self.forum.directory.as_mut().unwrap();
        d.loading = true;
        d.info_changes.clear();
        d.pin_changes.clear();
        d.offsets.insert(cursor);
        self.request(Request::ForumTopics{directory:r,cursor},json!({"@type":"getForumTopics","chat_id":r.chat,"query":query,"offset_date":cursor.date,"offset_message_id":cursor.message_id,"offset_forum_topic_id":cursor.topic_id,"limit":TOPIC_PAGE}));
        self.publish_forum_topics();
    }
    pub(super) fn forum_topics_reply(
        &mut self,
        r: DirectoryRequest,
        cursor: ForumCursor,
        v: &Value,
    ) {
        if !self.directory_current(r) {
            return;
        }
        if kind(v) != "forumTopics" || !v["topics"].is_array() || topic_cursor(v).is_none() {
            self.fail_forum_directory(
                r,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected forum-topic list response.".into()
                },
            );
            return;
        }
        let d = self.forum.directory.as_mut().unwrap();
        if !d.verified || !d.loading || !d.offsets.contains(&cursor) {
            return;
        }
        for mut row in list(&v["topics"]).filter_map(|t| topic_row(r.chat, t)) {
            let id = row.key.topic().unwrap();
            if let Some((title, general, closed, hidden)) = d.info_changes.get(&id) {
                row.title = title.clone();
                row.is_general = *general;
                row.closed = *closed;
                row.hidden = *hidden;
            }
            if let Some(pinned) = d.pin_changes.get(&id) {
                row.pinned = *pinned;
            }
            if d.rows.len() < MAX_TOPICS || d.rows.contains_key(&id) {
                d.rows.insert(id, row);
            }
        }
        d.loading = false;
        d.info_changes.clear();
        d.pin_changes.clear();
        let next = topic_cursor(v).unwrap();
        d.truncated = next != ForumCursor::default()
            && (d.rows.len() >= MAX_TOPICS || d.offsets.len() >= MAX_TOPIC_PAGES);
        d.next = if next != ForumCursor::default() && !d.offsets.contains(&next) && !d.truncated {
            Some(next)
        } else {
            None
        };
        self.publish_forum_topics();
    }
    fn open_topic(&mut self, key: ConversationKey, directory_generation: u64, generation: u64) {
        let Some(d) = self.forum.directory.as_ref() else {
            return;
        };
        let Some(id) = key.topic() else { return };
        if generation <= self.forum.latest
            || key.chat_id != d.request.chat
            || d.request.generation != directory_generation
            || !self.directory_current(d.request)
            || !d.verified
            || d.loading
            || !d.rows.contains_key(&id)
        {
            self.events
                .push_back(Event::Forum(ForumEvent::HistoryFailed {
                    key,
                    generation,
                    from_message_id: 0,
                    retryable: false,
                    reason: "Choose a topic from the current verified directory.".into(),
                }));
            return;
        }
        self.forum.latest = generation;
        self.forum.topic = Some(TopicHistory {
            key,
            generation,
            serial: 0,
            rows: BTreeMap::new(),
            loading: None,
            failed_from: None,
            has_more: true,
            write_access: None,
            preflight_denied: false,
            deletes: HashSet::new(),
            edits: HashMap::new(),
        });
        self.request_topic_history(0);
        self.publish_forum_write_access();
    }
    fn request_topic_history(&mut self, from: i64) {
        let (Some(d), Some(t)) = (&self.forum.directory, &self.forum.topic) else {
            return;
        };
        if !self.directory_current(d.request) || !d.verified || t.loading.is_some() || from < 0 {
            return;
        }
        let Some(serial) = t.serial.checked_add(1) else {
            return;
        };
        let r = TopicRequest {
            key: t.key,
            generation: t.generation,
            directory_generation: d.request.generation,
            serial,
            from,
        };
        let Some(id) = r.key.topic() else { return };
        let t = self.forum.topic.as_mut().unwrap();
        t.serial = serial;
        t.loading = Some(from);
        t.failed_from = None;
        t.edits.clear();
        t.deletes.clear();
        self.request(Request::ForumHistory(r),json!({"@type":"getForumTopicHistory","chat_id":r.key.chat_id,"forum_topic_id":id,"from_message_id":from,"offset":0,"limit":HISTORY_PAGE}));
        self.publish_forum_history();
    }
    pub(super) fn forum_history_reply(&mut self, r: TopicRequest, v: &Value) {
        if !self.history_current(r) {
            return;
        }
        if kind(v) != "messages" || !v["messages"].is_array() {
            self.fail_forum_history(
                r,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected forum history response.".into()
                },
            );
            return;
        }
        if v["messages"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
            && !list(&v["messages"]).any(|m| message_key(m) == Some(r.key))
        {
            self.fail_forum_history(
                r,
                "Telegram's history response did not identify the selected topic.".into(),
            );
            return;
        }
        let page: Vec<_> = list(&v["messages"])
            .filter(|m| message_key(m) == Some(r.key))
            .filter_map(|m| self.message(m))
            .filter(|m| m.id > 0 && (r.from == 0 || m.id < r.from))
            .map(readonly_message)
            .collect();
        let t = self.forum.topic.as_mut().unwrap();
        let mut advanced = false;
        for mut m in page {
            if t.deletes.contains(&m.id) {
                continue;
            }
            if let Some((text, is_text, formatting)) = t.edits.get(&m.id) {
                m.text = text.clone();
                m.is_text = *is_text;
                m.formatting = formatting.clone();
            }
            advanced = true;
            if let std::collections::btree_map::Entry::Vacant(entry) = t.rows.entry(m.id) {
                entry.insert(m);
            }
        }
        t.has_more = advanced;
        t.loading = None;
        t.failed_from = None;
        t.edits.clear();
        t.deletes.clear();
        self.publish_forum_history();
    }
    pub(super) fn forum_send_target(&self, key: ConversationKey, generation: u64) -> Option<i64> {
        let d = self.forum.directory.as_ref()?;
        let t = self.forum.topic.as_ref()?;
        let row = d.rows.get(&key.topic()?)?;
        (self.valid_forum_scope()
            && t.key == key
            && t.generation == generation
            && row.key == key
            && !t.preflight_denied
            && !row.closed
            && !row.hidden
            && self.access.forum_text_allowed(key.chat_id))
        .then_some(d.request.supergroup)
    }
    fn set_forum_write_access(&mut self, key: ConversationKey, generation: u64, allowed: bool) {
        if let Some(t) = self
            .forum
            .topic
            .as_mut()
            .filter(|t| t.key == key && t.generation == generation)
            && t.write_access != Some(allowed)
        {
            t.write_access = Some(allowed);
            self.events.push_back(Event::Forum(ForumEvent::WriteAccess {
                key,
                generation,
                allowed,
            }));
        }
    }
    pub(super) fn publish_forum_write_access(&mut self) {
        if let Some(t) = self.forum.topic.as_ref() {
            let (key, generation) = (t.key, t.generation);
            let allowed = self.forum_send_target(key, generation).is_some();
            self.set_forum_write_access(key, generation, allowed);
        }
        self.cancel_obsolete_scoped_checks();
    }
    pub(super) fn deny_forum_write_access(&mut self, key: ConversationKey, generation: u64) {
        if let Some(t) = self
            .forum
            .topic
            .as_mut()
            .filter(|t| t.key == key && t.generation == generation)
        {
            // A failed exact preflight is newer evidence than the directory
            // and cached chat rights. Re-select to review permission again.
            t.preflight_denied = true;
        }
        self.set_forum_write_access(key, generation, false);
    }
    fn valid_forum_scope(&self) -> bool {
        self.forum
            .directory
            .as_ref()
            .is_some_and(|d| d.verified && !d.revoked && self.directory_current(d.request))
    }
    pub(super) fn forum_live(&mut self, v: &Value) {
        if !self.valid_forum_scope() {
            return;
        }
        let Some(key) = message_key(v).filter(|k| matches!(k.scope, ConversationScope::Forum(_)))
        else {
            return;
        };
        if let Some(d) = self
            .forum
            .directory
            .as_mut()
            .filter(|d| d.request.chat == key.chat_id)
        {
            d.stale = true;
            self.publish_forum_topics();
        }
        if self.forum.topic.as_ref().is_none_or(|t| t.key != key) {
            return;
        }
        let Some(m) = self.message(v).filter(|m| m.id > 0).map(readonly_message) else {
            return;
        };
        let t = self.forum.topic.as_mut().unwrap();
        if t.deletes.contains(&m.id) {
            return;
        }
        t.rows.insert(m.id, m);
        self.publish_forum_history();
    }
    fn bound_forum_history_changes(&mut self, chat: i64) {
        let Some(t) = self.forum.topic.as_ref().filter(|t| t.key.chat_id == chat) else {
            return;
        };
        let Some(from) = t.loading else { return };
        if t.edits.len().saturating_add(t.deletes.len()) >= MAX_FETCH_INTERVENING {
            let Some(d) = self.forum.directory.as_ref() else {
                return;
            };
            let r = TopicRequest {
                key: t.key,
                generation: t.generation,
                directory_generation: d.request.generation,
                serial: t.serial,
                from,
            };
            self.fail_forum_history(
                r,
                "Topic changed too quickly while loading. Retry the page.".into(),
            );
        }
    }
    pub(super) fn forum_edit(&mut self, chat: i64, id: i64, body: &Value) {
        if !self.valid_forum_scope() {
            return;
        }
        self.bound_forum_history_changes(chat);
        let Some(t) = self
            .forum
            .topic
            .as_mut()
            .filter(|t| t.key.chat_id == chat && id > 0)
        else {
            return;
        };
        let (mut text, is_text) = content(body);
        if let Some(poll) = super::polls::Snapshot::from_content(body) {
            text = format!("Poll: {}", poll.display.question);
        }
        let formatting = if is_text {
            parse(&body["text"])
        } else {
            TextFormatting::Plain
        };
        if t.loading.is_some() {
            t.edits
                .insert(id, (text.clone(), is_text, formatting.clone()));
        }
        if let Some(m) = t.rows.get_mut(&id) {
            m.text = text;
            m.is_text = is_text;
            m.formatting = formatting;
            m.media = None;
            m.local_media = None;
            m.poll = None;
            self.publish_forum_history();
        }
    }
    pub(super) fn forum_delete(&mut self, chat: i64, id: i64) {
        if !self.valid_forum_scope() {
            return;
        }
        self.bound_forum_history_changes(chat);
        let Some(t) = self
            .forum
            .topic
            .as_mut()
            .filter(|t| t.key.chat_id == chat && id > 0)
        else {
            return;
        };
        if t.loading.is_some() {
            t.deletes.insert(id);
        }
        if t.rows.remove(&id).is_some() {
            self.publish_forum_history();
        }
    }
    pub(super) fn forum_info_update(&mut self, v: &Value) {
        if !self.valid_forum_scope() {
            return;
        }
        let chat = number(&v["chat_id"]);
        let Some(d) = self
            .forum
            .directory
            .as_mut()
            .filter(|d| d.request.chat == chat)
        else {
            return;
        };
        let Some((key, title, is_general, closed, hidden)) = topic_info(chat, v) else {
            return;
        };
        let id = key.topic().unwrap();
        if d.loading && (d.info_changes.len() < MAX_TOPICS || d.info_changes.contains_key(&id)) {
            d.info_changes
                .insert(id, (title.clone(), is_general, closed, hidden));
        }
        if let Some(row) = d.rows.get_mut(&id) {
            row.title = title;
            row.is_general = is_general;
            row.closed = closed;
            row.hidden = hidden;
        }
        d.stale = true;
        self.publish_forum_topics();
        self.publish_forum_write_access();
    }
    pub(super) fn forum_row_update(&mut self, chat: i64, id: i64, v: &Value) {
        if !self.valid_forum_scope() {
            return;
        }
        let Some(d) = self
            .forum
            .directory
            .as_mut()
            .filter(|d| d.request.chat == chat)
        else {
            return;
        };
        if let Ok(id) = i32::try_from(id)
            && let Some(pinned) = v["is_pinned"].as_bool()
        {
            if d.loading && (d.pin_changes.len() < MAX_TOPICS || d.pin_changes.contains_key(&id)) {
                d.pin_changes.insert(id, pinned);
            }
            if let Some(row) = d.rows.get_mut(&id) {
                row.pinned = pinned;
            }
        }
        d.stale = true;
        self.publish_forum_topics();
    }
    pub(super) fn forum_capability_update(&mut self, id: i64) {
        let Some(d) = self
            .forum
            .directory
            .as_ref()
            .filter(|d| d.request.supergroup == id && !d.revoked)
        else {
            return;
        };
        if self.access.forum_available(d.request.chat) == Some(true) {
            self.publish_forum_write_access();
            return;
        }
        let r = d.request;
        let topic = self.forum.topic.as_ref().map(|t| TopicRequest {
            key: t.key,
            generation: t.generation,
            directory_generation: r.generation,
            serial: t.serial,
            from: t.loading.unwrap_or(0),
        });
        let d = self.forum.directory.as_mut().unwrap();
        d.verified = false;
        d.revoked = true;
        d.rows.clear();
        d.next = None;
        self.publish_forum_topics();
        self.fail_forum_directory(
            r,
            "This supergroup no longer exposes verified forum topics.".into(),
        );
        if let Some(topic) = topic {
            if let Some(t) = self.forum.topic.as_mut() {
                t.rows.clear();
                t.has_more = false;
            }
            self.publish_forum_history();
            self.fail_forum_history(
                topic,
                "Forum topic access changed. Return to the chat.".into(),
            );
        }
        self.publish_forum_write_access();
    }
}
