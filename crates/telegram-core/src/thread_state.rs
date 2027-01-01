//! An explicitly opened channel post's discussion. The source locator and
//! canonical conversation key never substitute for each other on the wire.
use super::{
    Request, State, content, error,
    forum_state::{message_key, readonly_message},
    kind, list, number,
};
use crate::{
    AuthStage, Event, Message, TextFormatting,
    formatting::parse,
    forum::{ConversationKey, ConversationScope},
    thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const PAGE_LIMIT: i32 = 51;
const MAX_ROOTS: usize = 64;
const MAX_INTERVENING: usize = 4096;
const MAX_LINK_UPDATES: usize = 128;
const MAX_ID: i64 = (1 << 53) - 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RequestKey {
    source: ThreadSource,
    generation: u64,
    view_generation: u64,
    source_group: i64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Properties,
    SourceLink,
    NativeThread,
    DiscussionChat,
    DiscussionGroup,
    DiscussionLink,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Page {
    request: RequestKey,
    key: ConversationKey,
    serial: u64,
    from: i64,
}
struct Discussion {
    request: RequestKey,
    step: Option<Step>,
    expected_chat: Option<i64>,
    group: Option<i64>,
    key: Option<ConversationKey>,
    locked_key: Option<ConversationKey>,
    verified: bool,
    revoked: bool,
    // Fresh chat/group proof is separate from authority to browse. A conflicting
    // live update invalidates writes until an explicit re-verification.
    chat_writable: bool,
    group_writable: bool,
    write_revoked: bool,
    title: String,
    roots: BTreeMap<i64, Message>,
    rows: BTreeMap<i64, Message>,
    candidate_roots: BTreeMap<i64, Message>,
    links: HashMap<i64, Option<i64>>,
    comment_count: Option<u32>,
    count_updated: bool,
    serial: u64,
    next_from: Option<i64>,
    loading: Option<i64>,
    failed_from: Option<i64>,
    edits: HashMap<i64, (String, bool, TextFormatting)>,
    deletes: HashSet<i64>,
    live: HashSet<i64>,
}
#[derive(Default)]
pub(super) struct ThreadWorkspace {
    latest: u64,
    current: Option<Discussion>,
}
impl ThreadWorkspace {
    pub(super) fn active(&self) -> bool {
        self.current.is_some()
    }
    pub(super) fn close(&mut self) {
        self.current = None;
    }
    fn event(&self) -> Option<Event> {
        let d = self.current.as_ref().filter(|d| d.verified && !d.revoked)?;
        let key = d.key?;
        let mut roots: Vec<_> = d.roots.values().cloned().collect();
        roots.sort_by_key(|m| (m.timestamp, m.id));
        let mut messages: Vec<_> = d.rows.values().cloned().collect();
        messages.sort_by_key(|m| (m.timestamp, m.id));
        Some(Event::Thread(E::History {
            source: d.request.source,
            key,
            generation: d.request.generation,
            discussion_title: d.title.clone(),
            comment_count: d.comment_count,
            roots,
            messages,
            next_from: d.next_from,
            loading: d.loading.is_some(),
            failed_from: d.failed_from,
        }))
    }
}
fn valid_chat(id: i64) -> bool {
    id != 0 && id.unsigned_abs() <= MAX_ID as u64
}
fn valid_message(id: i64) -> bool {
    (1..=MAX_ID).contains(&id)
}
pub(super) fn comment_count(info: &Value) -> Option<u32> {
    let r = &info["reply_info"];
    if kind(info) != "messageInteractionInfo" || kind(r) != "messageReplyInfo" {
        return None;
    }
    let n = r["reply_count"].as_i64()?;
    u32::try_from(n).ok()
}
fn thread_reply_count(v: &Value) -> Option<u32> {
    let r = &v["reply_info"];
    if kind(r) != "messageReplyInfo" {
        return None;
    }
    u32::try_from(r["reply_count"].as_i64()?).ok()
}
pub(super) fn linked_chat(v: &Value) -> Option<i64> {
    (kind(v) == "supergroupFullInfo")
        .then(|| v["linked_chat_id"].as_i64())
        .flatten()
        .filter(|id| valid_chat(*id))
}
pub(super) fn actual_discussion_chat(v: &Value, chat: i64) -> Option<(i64, String)> {
    let t = &v["type"];
    if kind(v) != "chat"
        || v["id"].as_i64() != Some(chat)
        || kind(t) != "chatTypeSupergroup"
        || t["is_channel"] != false
    {
        return None;
    }
    let id = t["supergroup_id"]
        .as_i64()
        .filter(|id| valid_message(*id))?;
    let title = v["title"].as_str()?.to_owned();
    Some((id, title))
}
pub(super) fn actual_discussion_group(v: &Value, group: i64) -> bool {
    kind(v) == "supergroup"
        && v["id"].as_i64() == Some(group)
        && v["is_channel"] == false
        && v["is_forum"] == false
        && v["is_direct_messages_group"] == false
}
/// Strict native write proof, independent of the ability to read public comments.
pub(super) fn comment_chat_writable(v: &Value, chat: i64, group: i64) -> bool {
    actual_discussion_chat(v, chat).is_some_and(|(g, _)| g == group)
        && v["permissions"]["can_send_basic_messages"] == true
        && v.get("block_list")
            .is_some_and(|b| b.is_null() || kind(b) == "blockListStories")
}
pub(super) fn comment_group_writable(v: &Value, group: i64) -> bool {
    let status = &v["status"];
    actual_discussion_group(v, group)
        && v["is_broadcast_group"] == false
        && v["paid_message_star_count"].as_i64() == Some(0)
        && match kind(status) {
            "chatMemberStatusMember" | "chatMemberStatusAdministrator" => true,
            "chatMemberStatusCreator" => status["is_member"] == true,
            "chatMemberStatusRestricted" => {
                status["is_member"] == true
                    && status["permissions"]["can_send_basic_messages"] == true
            }
            _ => false,
        }
}
/// Only the actual getMessageThread result may authorize explicit null-topic
/// roots. Revalidation must return the exact reviewed root IDs, never a guess.
pub(super) fn native_root_ids(v: &Value, key: ConversationKey) -> Option<Vec<i64>> {
    let thread = key.thread_id()?;
    if kind(v) != "messageThreadInfo"
        || v["chat_id"].as_i64() != Some(key.chat_id)
        || v["message_thread_id"].as_i64() != Some(thread)
        || thread_reply_count(v).is_none()
    {
        return None;
    }
    let rows = v["messages"]
        .as_array()
        .filter(|r| !r.is_empty() && r.len() <= MAX_ROOTS)?;
    let mut ids = Vec::with_capacity(rows.len());
    let ordinary = ConversationKey {
        chat_id: key.chat_id,
        scope: ConversationScope::Chat,
    };
    for row in rows {
        let id = number(&row["id"]);
        if !valid_message(id)
            || !matches!(message_key(row),Some(k) if k==key || k==ordinary)
            || ids.contains(&id)
        {
            return None;
        }
        ids.push(id);
    }
    ids.sort_unstable();
    (ids.first().copied() == Some(thread)).then_some(ids)
}
fn root_or_comment(key: ConversationKey, roots: &BTreeMap<i64, Message>, raw: &Value) -> bool {
    let id = number(&raw["id"]);
    if !valid_message(id) {
        return false;
    }
    let k = message_key(raw);
    k == Some(key)
        || (roots.contains_key(&id)
            && k == Some(ConversationKey {
                chat_id: key.chat_id,
                scope: ConversationScope::Chat,
            }))
}
impl State {
    pub(super) fn channel_comment_candidate(&self, source: ThreadSource) -> Option<i64> {
        if !valid_chat(source.chat_id)
            || !valid_message(source.message_id)
            || self.view.chat != source.chat_id
        {
            return None;
        }
        let c = self.view.contexts.get(&source.message_id)?;
        let m = self.view.rows.get(&source.message_id)?;
        (m.channel_post && c.channel_post && c.ordinary_topic && !c.ephemeral)
            .then(|| self.access.channel_source(source.chat_id))
            .flatten()
    }
    fn thread_current(&self, r: RequestKey) -> bool {
        self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && !self.forum.active()
            && self.view.generation == r.view_generation
            && self.channel_comment_candidate(r.source) == Some(r.source_group)
            && self
                .thread
                .current
                .as_ref()
                .is_some_and(|d| d.request == r && !d.revoked)
    }
    pub(super) fn thread_send_target(
        &self,
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
    ) -> Option<(i64, i64, Vec<i64>)> {
        let d = self.thread.current.as_ref()?;
        let group = d.group?;
        (d.request.source == source
            && d.request.generation == generation
            && d.key == Some(key)
            && d.verified
            && !d.revoked
            && d.step.is_none()
            && !d.write_revoked
            && d.chat_writable
            && d.group_writable
            && self.thread_current(d.request)
            && !d.roots.is_empty())
        .then(|| {
            (
                group,
                d.request.source_group,
                d.roots.keys().copied().collect(),
            )
        })
    }
    fn publish_thread_write_access(&mut self) {
        if let Some(d) = self.thread.current.as_ref()
            && let Some(key) = d.key
        {
            let source = d.request.source;
            let generation = d.request.generation;
            let allowed = self.thread_send_target(source, key, generation).is_some();
            self.events.push_back(Event::Thread(E::WriteAccess {
                source,
                key,
                generation,
                allowed,
            }));
        }
        self.cancel_obsolete_scoped_checks();
    }
    pub(super) fn revoke_thread_scope(
        &mut self,
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
        reason: &str,
    ) {
        if let Some(request) = self
            .thread
            .current
            .as_ref()
            .filter(|d| {
                d.request.source == source
                    && d.key == Some(key)
                    && d.request.generation == generation
                    && !d.revoked
            })
            .map(|d| d.request)
        {
            self.thread_failure(request, reason);
        }
    }
    pub(super) fn deny_thread_write_access(
        &mut self,
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
    ) {
        if let Some(d) = self.thread.current.as_mut().filter(|d| {
            d.request.source == source
                && d.key == Some(key)
                && d.request.generation == generation
                && !d.revoked
        }) {
            d.write_revoked = true;
            self.publish_thread_write_access();
        }
    }
    pub(super) fn thread_permissions_update(&mut self, chat: i64, permissions: &Value) {
        if let Some(d) = self
            .thread
            .current
            .as_mut()
            .filter(|d| !d.revoked && d.expected_chat == Some(chat))
        {
            if permissions["can_send_basic_messages"] != true {
                d.write_revoked = true;
            }
            self.publish_thread_write_access();
        }
    }
    pub(super) fn thread_block_update(&mut self, chat: i64, block: Option<&Value>) {
        if let Some(d) = self
            .thread
            .current
            .as_mut()
            .filter(|d| !d.revoked && d.expected_chat == Some(chat))
        {
            if !block.is_some_and(|v| v.is_null() || kind(v) == "blockListStories") {
                d.write_revoked = true;
            }
            self.publish_thread_write_access();
        }
    }
    fn publish_thread(&mut self) {
        if let Some(e) = self.thread.event() {
            self.events.push_back(e)
        }
    }
    fn thread_failure(&mut self, r: RequestKey, reason: impl Into<String>) {
        let Some(d) = self
            .thread
            .current
            .as_mut()
            .filter(|d| d.request == r && !d.revoked)
        else {
            return;
        };
        let key = d.key.filter(|_| d.verified).or(d.locked_key);
        d.revoked = true;
        d.verified = false;
        d.step = None;
        d.loading = None;
        d.next_from = None;
        d.rows.clear();
        d.roots.clear();
        d.candidate_roots.clear();
        d.edits.clear();
        d.deletes.clear();
        d.live.clear();
        self.events.push_back(Event::Thread(E::Failed {
            source: r.source,
            key,
            generation: r.generation,
            from_message_id: 0,
            retryable: false,
            reason: reason.into(),
        }));
        self.cancel_obsolete_scoped_checks();
    }
    fn page_failure(&mut self, p: Page, reason: impl Into<String>) {
        let Some(d) = self.thread.current.as_mut().filter(|d| {
            d.request == p.request
                && d.key == Some(p.key)
                && d.serial == p.serial
                && d.loading == Some(p.from)
        }) else {
            return;
        };
        d.loading = None;
        d.failed_from = Some(p.from);
        d.edits.clear();
        d.deletes.clear();
        d.live.clear();
        self.events.push_back(Event::Thread(E::Failed {
            source: p.request.source,
            key: Some(p.key),
            generation: p.request.generation,
            from_message_id: p.from,
            retryable: true,
            reason: reason.into(),
        }));
    }
    pub(super) fn thread_command(&mut self, c: C) {
        match c {
            C::Open { source, generation } => self.open_thread(source, generation),
            C::Close { source, generation } => {
                if self.thread.current.as_ref().is_some_and(|d| {
                    d.request.source == source && d.request.generation == generation
                }) {
                    self.thread.close();
                    self.cancel_obsolete_scoped_checks();
                    self.sync_all_poll_status();
                }
            }
            C::SendText {
                source,
                key,
                generation,
                operation,
                draft_revision,
                text,
            } => self.send_thread_text(source, key, generation, operation, draft_revision, text),
            C::Earlier {
                source,
                key,
                generation,
                from_message_id,
            } => {
                if let Some(d) = self.thread.current.as_ref().filter(|d| {
                    d.request.source == source
                        && d.request.generation == generation
                        && d.key == Some(key)
                        && d.verified
                        && d.loading.is_none()
                        && (d.failed_from == Some(from_message_id)
                            || (d.failed_from.is_none() && d.next_from == Some(from_message_id)))
                }) {
                    if self.thread_current(d.request) {
                        self.request_thread_page(from_message_id);
                    }
                }
            }
            C::Refresh {
                source,
                key,
                generation,
            } => {
                let Some(d) = self.thread.current.as_ref().filter(|d| {
                    d.request.source == source
                        && d.request.generation == generation
                        && d.key == Some(key)
                        && d.verified
                        && !d.revoked
                        && d.loading.is_none()
                        && d.step.is_none()
                }) else {
                    return;
                };
                let r = d.request;
                if !self.thread_current(r) {
                    return;
                }
                let d = self.thread.current.as_mut().unwrap();
                // Reverify the exact source and canonical link on explicit refresh.
                // A changed target requires going back and reviewing the post again.
                d.locked_key = Some(key);
                d.verified = false;
                d.chat_writable = false;
                d.group_writable = false;
                d.write_revoked = false;
                d.expected_chat = None;
                d.group = None;
                d.count_updated = false;
                d.candidate_roots.clear();
                d.links.clear();
                d.edits.clear();
                d.deletes.clear();
                d.live.clear();
                self.publish_thread_write_access();
                self.thread_request(r,Step::Properties,json!({"@type":"getMessageProperties","chat_id":source.chat_id,"message_id":source.message_id}));
            }
        }
    }
    fn open_thread(&mut self, source: ThreadSource, generation: u64) {
        if generation <= self.thread.latest {
            return;
        }
        self.thread.latest = generation;
        let group = self.channel_comment_candidate(source);
        if !self.ready_for_actions()
            || self.contacts_workspace_open()
            || self.person_info_open()
            || self.group_info_open()
            || group.is_none()
            || !self
                .view
                .selection
                .as_ref()
                .is_some_and(|(id, _)| *id == source.message_id)
        {
            self.events.push_back(Event::Thread(E::Failed {
                source,
                key: None,
                generation,
                from_message_id: 0,
                retryable: false,
                reason: "Select a current channel post with available comments.".into(),
            }));
            return;
        }
        let count = self
            .view
            .rows
            .get(&source.message_id)
            .and_then(|m| m.comment_count);
        let r = RequestKey {
            source,
            generation,
            view_generation: self.view.generation,
            source_group: group.unwrap(),
        };
        self.thread.current = Some(Discussion {
            request: r,
            step: None,
            expected_chat: None,
            group: None,
            key: None,
            locked_key: None,
            verified: false,
            revoked: false,
            chat_writable: false,
            group_writable: false,
            write_revoked: false,
            title: String::new(),
            roots: BTreeMap::new(),
            rows: BTreeMap::new(),
            candidate_roots: BTreeMap::new(),
            links: HashMap::new(),
            comment_count: count,
            count_updated: false,
            serial: 0,
            next_from: None,
            loading: None,
            failed_from: None,
            edits: HashMap::new(),
            deletes: HashSet::new(),
            live: HashSet::new(),
        });
        self.clear_search();
        self.cancel_private_contact_scope();
        self.cancel_context_block_scope("A separate comment thread was selected.");
        self.cancel_forward_scope("A separate comment thread was selected.");
        self.cancel_reaction_scope("A separate comment thread was selected.");
        self.cancel_poll_preflight("A separate comment thread was selected.");
        self.cancel_poll_creation_scope("A separate comment thread was selected.");
        self.cancel_video_scope("A separate comment thread was selected before video dispatch.");
        self.cancel_album_scope("A separate comment thread was selected before album dispatch.");
        self.cancel_text_delivery_scope("A separate comment thread was selected.");
        self.sync_all_poll_status();
        self.invalidate_organization();
        self.view.selection = None;
        self.view.selection_epoch = self.view.selection_epoch.saturating_add(1);
        self.thread_request(r,Step::Properties,json!({"@type":"getMessageProperties","chat_id":source.chat_id,"message_id":source.message_id}));
    }
    fn thread_request(&mut self, r: RequestKey, step: Step, request: Value) {
        let Some(d) = self
            .thread
            .current
            .as_mut()
            .filter(|d| d.request == r && !d.revoked)
        else {
            return;
        };
        d.step = Some(step);
        self.request(Request::ThreadCheck(r, step), request);
    }
    pub(super) fn thread_check(&mut self, r: RequestKey, step: Step, v: &Value) {
        if !self.thread_current(r)
            || !self
                .thread
                .current
                .as_ref()
                .is_some_and(|d| d.step == Some(step))
        {
            return;
        }
        if kind(v) == "error" {
            return self.thread_failure(r, error(v));
        }
        match step {
            Step::Properties => {
                if kind(v) != "messageProperties" || v["can_get_message_thread"] != true {
                    return self.thread_failure(
                        r,
                        "Telegram no longer exposes comments for this channel post.",
                    );
                }
                self.thread_request(
                    r,
                    Step::SourceLink,
                    json!({"@type":"getSupergroupFullInfo","supergroup_id":r.source_group}),
                );
            }
            Step::SourceLink => {
                let d = self.thread.current.as_ref().unwrap();
                let Some(chat) = linked_chat(v).filter(|chat| {
                    *chat != r.source.chat_id
                        && d.locked_key.is_none_or(|k| k.chat_id == *chat)
                        && d.links
                            .get(&r.source_group)
                            .is_none_or(|seen| *seen == Some(*chat))
                }) else {
                    return self.thread_failure(
                        r,
                        "Telegram did not confirm the channel's discussion group.",
                    );
                };
                self.thread.current.as_mut().unwrap().expected_chat = Some(chat);
                self.thread_request(r,Step::NativeThread,json!({"@type":"getMessageThread","chat_id":r.source.chat_id,"message_id":r.source.message_id}));
            }
            Step::NativeThread => {
                let d = self.thread.current.as_ref().unwrap();
                let chat = d.expected_chat.unwrap();
                let id = number(&v["message_thread_id"]);
                let key = ConversationKey::thread(chat, id);
                if kind(v) != "messageThreadInfo"
                    || v["chat_id"].as_i64() != Some(chat)
                    || !valid_message(id)
                    || d.locked_key.is_some_and(|k| k != key)
                {
                    return self.thread_failure(
                        r,
                        "The native discussion did not match the verified channel link.",
                    );
                }
                let Some(count) = thread_reply_count(v) else {
                    return self.thread_failure(
                        r,
                        "Telegram did not return the discussion's reply information.",
                    );
                };
                let Some(raw) = v["messages"]
                    .as_array()
                    .filter(|rows| !rows.is_empty() && rows.len() <= MAX_ROOTS)
                else {
                    return self.thread_failure(
                        r,
                        "Telegram did not identify the discussion's starting messages.",
                    );
                };
                let mut roots = BTreeMap::new();
                for row in raw {
                    let rid = number(&row["id"]);
                    let rk = message_key(row);
                    // The only null-topic exception: an explicit native root
                    // in this exact getMessageThread result, never inferred.
                    if !valid_message(rid)
                        || d.deletes.contains(&rid)
                        || !(rk == Some(key)
                            || rk
                                == Some(ConversationKey {
                                    chat_id: chat,
                                    scope: ConversationScope::Chat,
                                }))
                    {
                        return self.thread_failure(
                            r,
                            "A discussion root did not match the verified discussion.",
                        );
                    }
                    let Some(mut m) = self.message(row).map(readonly_message) else {
                        return self.thread_failure(r, "A discussion root was unavailable.");
                    };
                    if let Some((text, is_text, formatting)) = d.edits.get(&rid) {
                        m.text = text.clone();
                        m.is_text = *is_text;
                        m.formatting = formatting.clone();
                    }
                    if roots.insert(rid, m).is_some() {
                        return self
                            .thread_failure(r, "Telegram returned duplicate discussion roots.");
                    }
                }
                if roots.keys().next().copied() != Some(id) {
                    return self.thread_failure(
                        r,
                        "The native thread identifier did not match its root set.",
                    );
                }
                let d = self.thread.current.as_mut().unwrap();
                d.key = Some(key);
                d.candidate_roots = roots;
                if !d.count_updated {
                    d.comment_count = Some(count);
                }
                self.thread_request(
                    r,
                    Step::DiscussionChat,
                    json!({"@type":"getChat","chat_id":chat}),
                );
            }
            Step::DiscussionChat => {
                let chat = self.thread.current.as_ref().unwrap().expected_chat.unwrap();
                let Some((group, title)) = actual_discussion_chat(v, chat).filter(|(g, _)| {
                    *g != r.source_group
                        && self
                            .access
                            .supergroup_id(chat)
                            .is_none_or(|known| known == *g)
                        && self.access.discussion_group_not_conflicting(*g)
                }) else {
                    return self.thread_failure(
                        r,
                        "The discussion is not a verified distinct supergroup.",
                    );
                };
                let d = self.thread.current.as_mut().unwrap();
                d.group = Some(group);
                d.chat_writable = comment_chat_writable(v, chat, group);
                d.title = title;
                self.thread_request(
                    r,
                    Step::DiscussionGroup,
                    json!({"@type":"getSupergroup","supergroup_id":group}),
                );
            }
            Step::DiscussionGroup => {
                let group = self.thread.current.as_ref().unwrap().group.unwrap();
                if !actual_discussion_group(v, group)
                    || !self.access.discussion_group_not_conflicting(group)
                {
                    return self.thread_failure(
                        r,
                        "Telegram did not confirm an ordinary discussion supergroup.",
                    );
                }
                self.thread.current.as_mut().unwrap().group_writable =
                    comment_group_writable(v, group);
                self.thread_request(
                    r,
                    Step::DiscussionLink,
                    json!({"@type":"getSupergroupFullInfo","supergroup_id":group}),
                );
            }
            Step::DiscussionLink => {
                let d = self.thread.current.as_ref().unwrap();
                let group = d.group.unwrap();
                if linked_chat(v) != Some(r.source.chat_id)
                    || d.links
                        .get(&group)
                        .is_some_and(|seen| *seen != Some(r.source.chat_id))
                {
                    return self.thread_failure(
                        r,
                        "The discussion group's reciprocal channel link did not match.",
                    );
                }
                let d = self.thread.current.as_mut().unwrap();
                d.verified = true;
                d.step = None;
                d.roots = std::mem::take(&mut d.candidate_roots);
                self.request_thread_page(0);
                self.publish_thread_write_access();
            }
        }
    }
    fn request_thread_page(&mut self, from: i64) {
        let Some(d) = self
            .thread
            .current
            .as_ref()
            .filter(|d| d.verified && d.loading.is_none() && d.step.is_none())
        else {
            return;
        };
        if !self.thread_current(d.request) {
            return;
        }
        let Some(serial) = d.serial.checked_add(1) else {
            return;
        };
        let p = Page {
            request: d.request,
            key: d.key.unwrap(),
            serial,
            from,
        };
        let d = self.thread.current.as_mut().unwrap();
        d.serial = serial;
        d.loading = Some(from);
        d.failed_from = None;
        d.edits.clear();
        d.deletes.clear();
        d.live.clear();
        // The source channel post is the locator. Canonical group/topic IDs
        // are used only to validate the returned rows, never as RPC guesses.
        self.request(Request::ThreadHistory(p),json!({"@type":"getMessageThreadHistory","chat_id":p.request.source.chat_id,
            "message_id":p.request.source.message_id,"from_message_id":from,"offset":0,"limit":PAGE_LIMIT}));
        self.publish_thread();
    }
    pub(super) fn thread_history_reply(&mut self, p: Page, v: &Value) {
        if !self.thread_current(p.request)
            || !self.thread.current.as_ref().is_some_and(|d| {
                d.verified
                    && d.key == Some(p.key)
                    && d.serial == p.serial
                    && d.loading == Some(p.from)
            })
        {
            return;
        }
        if kind(v) != "messages" || !v["messages"].is_array() {
            return self.page_failure(
                p,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected discussion history response.".into()
                },
            );
        }
        let d = self.thread.current.as_ref().unwrap();
        if v["messages"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
            && !list(&v["messages"]).any(|m| root_or_comment(p.key, &d.roots, m))
        {
            return self.page_failure(
                p,
                "Telegram's history response did not identify this discussion thread.",
            );
        }
        let page: Vec<_> = list(&v["messages"])
            .filter(|m| root_or_comment(p.key, &d.roots, m))
            .filter_map(|m| self.message(m).map(readonly_message))
            .collect();
        let d = self.thread.current.as_mut().unwrap();
        let mut next = None;
        if p.from == 0 {
            // Refresh the latest page while retaining exact live updates that
            // arrived after this request and should beat its older snapshot.
            d.rows.retain(|id, _| d.live.contains(id));
        }
        for mut m in page {
            let id = m.id;
            let is_root = d.roots.contains_key(&id);
            if !is_root && (p.from == 0 || id < p.from) {
                next = Some(next.map_or(id, |old: i64| old.min(id)));
            }
            if d.deletes.contains(&id) || (!is_root && p.from > 0 && id >= p.from) {
                continue;
            }
            if let Some((text, is_text, formatting)) = d.edits.get(&id) {
                m.text = text.clone();
                m.is_text = *is_text;
                m.formatting = formatting.clone();
            }
            if is_root {
                if !d.live.contains(&id) {
                    d.roots.insert(id, m);
                }
            } else {
                d.rows.entry(id).or_insert(m);
            }
        }
        d.next_from = next;
        d.loading = None;
        d.failed_from = None;
        d.edits.clear();
        d.deletes.clear();
        d.live.clear();
        self.publish_thread();
    }
    pub(super) fn thread_revalidate_source(&mut self) {
        let Some(d) = self.thread.current.as_ref().filter(|d| !d.revoked) else {
            return;
        };
        let r = d.request;
        if !self.thread_current(r) {
            self.thread_failure(
                r,
                "The source channel post or its access changed. Return to the channel.",
            );
        }
    }
    pub(super) fn thread_link_update(&mut self, group: i64, v: &Value) {
        if !valid_message(group) {
            return;
        }
        let Some(d) = self.thread.current.as_mut().filter(|d| !d.revoked) else {
            return;
        };
        if d.verified && group != d.request.source_group && d.group != Some(group) {
            return;
        }
        let link = linked_chat(v);
        if d.links.len() >= MAX_LINK_UPDATES && !d.links.contains_key(&group) {
            let r = d.request;
            return self.thread_failure(r, "Discussion links changed too quickly to verify.");
        }
        d.links.insert(group, link);
        let r = d.request;
        if (group == r.source_group
            && d.expected_chat
                .is_some_and(|expected| link != Some(expected)))
            || (d.group == Some(group) && link != Some(r.source.chat_id))
        {
            self.thread_failure(
                r,
                "The channel's discussion link changed. Return to the channel.",
            );
        }
    }
    pub(super) fn thread_group_update(&mut self, v: &Value) {
        self.thread_revalidate_source();
        let Some(d) = self.thread.current.as_ref().filter(|d| !d.revoked) else {
            return;
        };
        if let Some(g) = d.group.filter(|g| *g == number(&v["id"])) {
            if !actual_discussion_group(v, g) {
                return self.thread_failure(
                    d.request,
                    "The discussion group changed type. Return to the channel.",
                );
            }
            if !comment_group_writable(v, g) {
                self.thread.current.as_mut().unwrap().write_revoked = true;
            }
            self.publish_thread_write_access();
        }
    }
    pub(super) fn thread_chat_update(&mut self, v: &Value) {
        let Some(d) = self.thread.current.as_ref().filter(|d| !d.revoked) else {
            return;
        };
        let Some(chat) = d.expected_chat.filter(|chat| *chat == number(&v["id"])) else {
            return;
        };
        let Some((group, _)) = actual_discussion_chat(v, chat)
            .filter(|(g, _)| d.group.is_none_or(|known| *g == known))
        else {
            return self.thread_failure(
                d.request,
                "The discussion chat identity changed. Return to the channel.",
            );
        };
        if !comment_chat_writable(v, chat, group) {
            self.thread.current.as_mut().unwrap().write_revoked = true;
        }
        self.publish_thread_write_access();
    }
    pub(super) fn comment_interaction_update(&mut self, chat: i64, id: i64, info: &Value) {
        let count = comment_count(info);
        if self.view.chat == chat {
            if self.view.fetching {
                if self.view.comment_edits.len() < 256 || self.view.comment_edits.contains_key(&id)
                {
                    self.view.comment_edits.insert(id, count);
                } else {
                    self.view.comment_edits_overflow = true;
                }
            }
            if let Some(m) = self.view.rows.get_mut(&id).filter(|m| m.channel_post)
                && m.comment_count != count
            {
                m.comment_count = count;
                self.events.push_back(Event::Message(m.clone()));
            }
        }
        if let Some(d) = self.thread.current.as_mut().filter(|d| {
            !d.revoked
                && d.request.source
                    == (ThreadSource {
                        chat_id: chat,
                        message_id: id,
                    })
        }) {
            d.comment_count = count;
            d.count_updated = true;
            self.publish_thread();
        }
    }
    pub(super) fn thread_live(&mut self, raw: &Value) {
        let Some(d) = self.thread.current.as_ref().filter(|d| !d.revoked) else {
            return;
        };
        if number(&raw["chat_id"]) == d.request.source.chat_id
            && number(&raw["id"]) == d.request.source.message_id
        {
            let count = if raw["is_channel_post"] == true {
                comment_count(&raw["interaction_info"])
            } else {
                None
            };
            let d = self.thread.current.as_mut().unwrap();
            d.comment_count = count;
            d.count_updated = true;
            self.publish_thread();
            return;
        }
        let Some(key) = d.key else {
            return;
        };
        if !self.thread_current(d.request) {
            return;
        }
        if !d.verified {
            let id = number(&raw["id"]);
            if d.candidate_roots.contains_key(&id)
                && root_or_comment(key, &d.candidate_roots, raw)
                && let Some(m) = self.message(raw).map(readonly_message)
            {
                self.thread
                    .current
                    .as_mut()
                    .unwrap()
                    .candidate_roots
                    .insert(id, m);
            }
            return;
        }
        if !root_or_comment(key, &d.roots, raw) {
            return;
        }
        let Some(m) = self.message(raw).map(readonly_message) else {
            return;
        };
        let d = self.thread.current.as_mut().unwrap();
        if d.deletes.contains(&m.id) {
            return;
        }
        if d.loading.is_some() {
            if d.live.len() + d.edits.len() + d.deletes.len() >= MAX_INTERVENING {
                let p = Page {
                    request: d.request,
                    key,
                    serial: d.serial,
                    from: d.loading.unwrap(),
                };
                return self.page_failure(
                    p,
                    "Discussion changed too quickly while loading. Refresh the page.",
                );
            }
            d.live.insert(m.id);
        }
        if d.roots.contains_key(&m.id) {
            d.roots.insert(m.id, m);
        } else {
            d.rows.insert(m.id, m);
        }
        self.publish_thread();
    }
    pub(super) fn thread_edit(&mut self, chat: i64, id: i64, body: &Value) {
        let Some(d) = self
            .thread
            .current
            .as_mut()
            .filter(|d| !d.revoked && d.expected_chat == Some(chat))
        else {
            return;
        };
        if !valid_message(id) {
            return;
        }
        let (mut text, is_text) = content(body);
        if let Some(poll) = super::polls::Snapshot::from_content(body) {
            text = format!("Poll: {}", poll.display.question);
        }
        let formatting = if is_text {
            parse(&body["text"])
        } else {
            TextFormatting::Plain
        };
        if !d.verified || d.loading.is_some() {
            if d.live.len() + d.edits.len() + d.deletes.len() >= MAX_INTERVENING {
                if let (Some(key), Some(from)) = (d.key, d.loading) {
                    let p = Page {
                        request: d.request,
                        key,
                        serial: d.serial,
                        from,
                    };
                    return self.page_failure(
                        p,
                        "Discussion changed too quickly while loading. Refresh the page.",
                    );
                }
                let r = d.request;
                return self
                    .thread_failure(r, "Discussion changed too quickly to verify its roots.");
            }
            d.edits
                .insert(id, (text.clone(), is_text, formatting.clone()));
        }
        let verified = d.verified;
        let row = if verified {
            d.roots.get_mut(&id).or_else(|| d.rows.get_mut(&id))
        } else {
            d.candidate_roots.get_mut(&id)
        };
        if let Some(m) = row {
            m.text = text;
            m.is_text = is_text;
            m.formatting = formatting;
            m.media = None;
            m.local_media = None;
            m.poll = None;
            m.reactions = None;
            self.publish_thread();
        }
    }
    pub(super) fn thread_delete(&mut self, chat: i64, id: i64) {
        let Some(d) = self.thread.current.as_mut().filter(|d| !d.revoked) else {
            return;
        };
        if d.request.source
            == (ThreadSource {
                chat_id: chat,
                message_id: id,
            })
            || d.key.is_some_and(|k| k.chat_id == chat)
                && (d.roots.contains_key(&id) || d.candidate_roots.contains_key(&id))
        {
            let r = d.request;
            return self.thread_failure(
                r,
                "The source channel post or a discussion root was removed.",
            );
        }
        if !valid_message(id) || d.expected_chat != Some(chat) {
            return;
        }
        if !d.verified {
            if d.edits.len() + d.deletes.len() >= MAX_INTERVENING {
                let r = d.request;
                return self
                    .thread_failure(r, "Discussion changed too quickly to verify its roots.");
            }
            d.deletes.insert(id);
            return;
        }
        if d.key.is_none_or(|k| k.chat_id != chat) {
            return;
        }
        if d.loading.is_some() {
            if d.live.len() + d.edits.len() + d.deletes.len() >= MAX_INTERVENING {
                let p = Page {
                    request: d.request,
                    key: d.key.unwrap(),
                    serial: d.serial,
                    from: d.loading.unwrap(),
                };
                return self.page_failure(
                    p,
                    "Discussion changed too quickly while loading. Refresh the page.",
                );
            }
            d.deletes.insert(id);
        }
        if d.rows.remove(&id).is_some() {
            self.publish_thread();
        }
    }
}
