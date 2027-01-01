//! Explicit TDLib search, with independent generations and exact result navigation.
#[path = "global_search.rs"]
mod global_search;
#[path = "peer_ads.rs"]
mod peer_ads;
use super::{Request, State, error, kind, list, number};
use crate::{AuthStage, DateJumpAnchor, DateJumpCutoff, Event, MessageSearchFilter};
use serde_json::{Value, json};
use std::collections::HashSet;

const CHAT_LIMIT: usize = 80;
const MESSAGE_LIMIT: i32 = 50;
const MAX_RESULTS: usize = 2_000;
#[derive(Clone, Copy)]
pub(super) enum SearchSource {
    Known,
    Public,
}
struct ChatQuery {
    known: Option<Vec<i64>>,
    public: Option<Vec<i64>>,
    ids: Vec<i64>,
    hydrating: Option<i64>,
    published: bool,
}
struct MessageQuery {
    chat: i64,
    filter: MessageSearchFilter,
    ids: HashSet<i64>,
    cursor: i64,
    requested_from: i64,
    pending: bool,
    dispatched: bool,
}
struct DateQuery {
    chat: i64,
    owner: i64,
    view: u64,
    cutoff: DateJumpCutoff,
    dispatched: bool,
    pending: bool,
    anchor: Option<DateJumpAnchor>,
    deleted: HashSet<i64>,
    overflow: bool,
}
enum QueryKind {
    Date(DateQuery),
    Chats(ChatQuery),
    Messages(MessageQuery),
    Global(global_search::GlobalQuery),
}
struct Query {
    generation: u64,
    text: String,
    kind: QueryKind,
}
#[derive(Default)]
pub(super) struct Search {
    latest: u64,
    current: Option<Query>,
    peer_ads: peer_ads::Ads,
}
impl Search {
    pub(super) fn export_scope_blocked(&self) -> bool {
        self.current.is_some()
    }
    fn invalidate(&mut self) {
        self.peer_ads.current = None;
        self.current = None
    }
    pub(super) fn new_generation(&self, generation: u64) -> bool {
        generation > self.latest
    }
    fn accept(&mut self, generation: u64) -> bool {
        if generation <= self.latest {
            return false;
        }
        self.latest = generation;
        true
    }
    fn target(&self, generation: u64, chat: i64, id: i64) -> bool {
        self.current.as_ref().is_some_and(|q| {
            q.generation == generation
                && matches!(&q.kind,QueryKind::Messages(m)if m.chat==chat&&m.ids.contains(&id))
        })
    }
    pub(super) fn forward_candidate(&self, generation: u64, id: i64) -> bool {
        self.current.as_ref().is_some_and(|q| {
            q.generation == generation
                && matches!(&q.kind,QueryKind::Chats(c) if c.published && c.ids.contains(&id))
        })
    }
    pub(super) fn deleted(&mut self, chat: i64, id: i64) {
        if let Some(Query { kind, .. }) = &mut self.current {
            match kind {
                QueryKind::Messages(m) if m.chat == chat => {
                    m.ids.remove(&id);
                }
                QueryKind::Date(d) if d.chat == chat => {
                    if d.anchor.is_some_and(|a| a.message_id == id) {
                        d.anchor = None;
                    }
                    if d.pending {
                        if d.deleted.len() < MAX_RESULTS {
                            d.deleted.insert(id);
                        } else if !d.deleted.contains(&id) {
                            d.overflow = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
fn validated_query(query: &str) -> Option<String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 256 || query.contains('\0') {
        None
    } else {
        Some(query.to_owned())
    }
}
fn message_search_json(chat: i64, text: &str, from: i64, filter: MessageSearchFilter) -> Value {
    json!({"@type":"searchChatMessages","chat_id":chat,"query":text,
        "from_message_id":from,"offset":0,"limit":MESSAGE_LIMIT,
        "filter":{"@type":filter.native_type()}})
}
pub(super) fn native_date_anchor(v: &Value, chat: i64, cutoff: i32) -> Option<DateJumpAnchor> {
    if kind(v) != "message"
        || v["chat_id"].as_i64() != Some(chat)
        || !crate::read_receipts::server_message_id(v["id"].as_i64()?)
        || !v["topic_id"].is_null()
        || !v["sending_state"].is_null()
        || !v["scheduling_state"].is_null()
        || v["can_be_saved"] != true
        || v["paid_message_star_count"].as_i64() != Some(0)
        || v["is_paid_star_suggested_post"] != false
        || v["is_paid_gram_suggested_post"] != false
        || !v["restriction_info"].is_null()
        || !crate::media::ordinary_media_lifetime(v)
        || crate::media::unavailable_message_reason(v).is_some()
    {
        return None;
    }
    let timestamp = i32::try_from(v["date"].as_i64()?).ok()?;
    (timestamp > 0 && timestamp <= cutoff).then_some(DateJumpAnchor {
        message_id: v["id"].as_i64()?,
        timestamp,
    })
}
fn date_jump_json(chat: i64, cutoff: DateJumpCutoff) -> Value {
    json!({"@type":"getChatMessageByDate","chat_id":chat,"date":cutoff.seconds()})
}
impl State {
    fn cancel_date_jump_requests(&mut self) {
        self.take_queued_requests(|q| matches!(q, Request::DateJump { .. }));
        self.pending
            .retain(|_, q| !matches!(q, Request::DateJump { .. }));
        if self
            .search
            .current
            .as_ref()
            .is_some_and(|q| matches!(q.kind, QueryKind::Date(_)))
        {
            self.search.invalidate();
        }
    }
    fn date_jump_scope(&self, chat: i64, owner: i64, view: u64) -> bool {
        self.ready_for_actions()
            && !self.folder_creation.active()
            && self.native_visibility_identity() == Some(owner)
            && self.native_current_open_view()
            && self.view.chat == chat
            && self.view.generation == view
            && !self.view.fetching
            && self.access.global_search_scope(chat) == Some((true, false))
            && !self.settings_workspace_open()
            && !self.contacts.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.poll_creation.switch_busy()
            && !self.polls.switch_busy()
            && !self.text_delivery.switch_busy()
            && !self.text_edit.active()
            && !self.voice_record.active_work()
            && !self.jobs.active_transfers()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.locations.active()
            && !self.contact_cards.active()
            && !self.cache_removal.busy()
            && !self.forwarding.switch_busy()
            && !self.reactions.switch_busy()
            && !self.send_busy(chat)
    }
    fn date_event(
        &mut self,
        generation: u64,
        chat: i64,
        cutoff: DateJumpCutoff,
        result: Result<DateJumpAnchor, String>,
    ) {
        self.events.push_back(Event::DateJumpResult {
            generation,
            chat_id: chat,
            cutoff,
            result,
        });
    }
    pub(super) fn request_date_jump(&mut self, generation: u64, chat: i64, cutoff: DateJumpCutoff) {
        if !self.search.accept(generation) {
            return;
        }
        let view = self.view.generation;
        let Some(owner) = self
            .native_visibility_identity()
            .filter(|owner| self.date_jump_scope(chat, *owner, view))
        else {
            self.date_event(
                generation,
                chat,
                cutoff,
                Err(
                    "Jump to date needs a verified ordinary chat without restricted content."
                        .into(),
                ),
            );
            return;
        };
        self.clear_search();
        self.stop_typing();
        self.invalidate_receipt_context();
        self.invalidate_content_context();
        self.export_epoch = self.export_epoch.wrapping_add(1);
        self.search.current = Some(Query {
            generation,
            text: String::new(),
            kind: QueryKind::Date(DateQuery {
                chat,
                owner,
                view,
                cutoff,
                dispatched: false,
                pending: true,
                anchor: None,
                deleted: HashSet::new(),
                overflow: false,
            }),
        });
        self.request(
            Request::DateJump {
                generation,
                chat,
                cutoff,
            },
            date_jump_json(chat, cutoff),
        );
    }
    pub(super) fn allow_native_date_jump_dispatch(&mut self, raw: &Value) -> bool {
        let is_method = kind(raw) == "getChatMessageByDate";
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return !is_method;
        };
        let Some(Request::DateJump {
            generation,
            chat,
            cutoff,
        }) = self.pending.get(&tag)
        else {
            return !is_method;
        };
        let (g, c, cut) = (*generation, *chat, *cutoff);
        let Some(Query {
            kind: QueryKind::Date(d),
            ..
        }) = self.search.current.as_ref().filter(|q| q.generation == g)
        else {
            self.pending.remove(&tag);
            return false;
        };
        if d.dispatched {
            return false;
        }
        let mut expected = date_jump_json(c, cut);
        expected["@extra"] = raw["@extra"].clone();
        if !d.pending
            || d.chat != c
            || d.cutoff != cut
            || expected != *raw
            || !self.date_jump_scope(c, d.owner, d.view)
        {
            self.cancel_date_jump_requests();
            self.date_event(
                g,
                c,
                cut,
                Err("The date lookup is no longer current.".into()),
            );
            return false;
        }
        if let Some(Query {
            kind: QueryKind::Date(d),
            ..
        }) = self.search.current.as_mut()
        {
            d.dispatched = true;
        }
        true
    }
    pub(super) fn date_jump_reply(&mut self, g: u64, chat: i64, cutoff: DateJumpCutoff, v: &Value) {
        let Some(Query {
            kind: QueryKind::Date(d),
            ..
        }) = self.search.current.as_ref().filter(|q| q.generation == g)
        else {
            return;
        };
        if d.chat != chat || d.cutoff != cutoff || !d.pending || !d.dispatched {
            return;
        }
        let result = if !self.date_jump_scope(chat, d.owner, d.view) {
            Err("The conversation or account changed.".into())
        } else if kind(v) == "error" && v["code"].as_i64() == Some(404) {
            Err("No message exists on or before the selected UTC day.".into())
        } else {
            native_date_anchor(v, chat, cutoff.seconds())
                .filter(|a| !d.overflow && !d.deleted.contains(&a.message_id))
                .ok_or_else(|| {
                    "Telegram could not verify an ordinary message for that date.".into()
                })
        };
        if let Some(Query {
            kind: QueryKind::Date(d),
            ..
        }) = self.search.current.as_mut()
        {
            d.pending = false;
            d.anchor = result.as_ref().ok().copied();
        }
        self.date_event(g, chat, cutoff, result);
    }
    fn search_failed(&mut self, generation: u64, chat_id: Option<i64>, reason: String) {
        self.events.push_back(Event::SearchFailed {
            generation,
            chat_id,
            reason,
        })
    }
    pub(super) fn clear_search(&mut self) {
        self.cancel_message_search_requests();
        self.cancel_date_jump_requests();
        self.cancel_global_search();
        self.cancel_peer_ads();
        self.search.invalidate()
    }
    pub(super) fn search_chats(&mut self, generation: u64, query: String) {
        if !self.search.accept(generation) {
            return;
        }
        self.clear_search();
        let Some(text) = validated_query(&query).filter(|_| self.auth == AuthStage::Ready) else {
            self.search_failed(
                generation,
                None,
                "Search requires an active session and 1–256 characters.".into(),
            );
            return;
        };
        self.search.current = Some(Query {
            generation,
            text: text.clone(),
            kind: QueryKind::Chats(ChatQuery {
                known: None,
                public: None,
                ids: vec![],
                hydrating: None,
                published: false,
            }),
        });
        self.request(
            Request::SearchChats {
                generation,
                source: SearchSource::Known,
            },
            json!({"@type":"searchChatsOnServer","query":text,"limit":50}),
        );
        self.request(
            Request::SearchChats {
                generation,
                source: SearchSource::Public,
            },
            json!({"@type":"searchPublicChats","query":text}),
        );
    }
    pub(super) fn chat_search_reply(&mut self, generation: u64, source: SearchSource, v: &Value) {
        let Some(Query {
            generation: current,
            kind: QueryKind::Chats(c),
            ..
        }) = &mut self.search.current
        else {
            return;
        };
        if *current != generation {
            return;
        }
        if kind(v) != "chats" {
            self.search.invalidate();
            self.search_failed(
                generation,
                None,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected chat search response.".into()
                },
            );
            return;
        }
        let ids: Vec<_> = list(&v["chat_ids"])
            .map(number)
            .filter(|i| *i != 0)
            .take(CHAT_LIMIT)
            .collect();
        match source {
            SearchSource::Known => c.known = Some(ids),
            SearchSource::Public => c.public = Some(ids),
        }
        if let (Some(known), Some(public)) = (&c.known, &c.public) {
            let mut seen = HashSet::new();
            c.ids = known
                .iter()
                .chain(public)
                .copied()
                .filter(|id| seen.insert(*id))
                .take(CHAT_LIMIT)
                .collect();
            self.hydrate_search(generation);
        }
    }
    fn hydrate_search(&mut self, generation: u64) {
        let Some(Query {
            generation: current,
            text,
            kind: QueryKind::Chats(c),
        }) = &mut self.search.current
        else {
            return;
        };
        if *current != generation || c.hydrating.is_some() {
            return;
        }
        if let Some(id) = c.ids.iter().find(|i| !self.chats.contains_key(i)).copied() {
            // TDLib generally sends updateNewChat before returning the ID. For
            // a missing record, retrieve exactly that result ID, one at a time.
            c.hydrating = Some(id);
            self.request(
                Request::SearchChatDetails { generation, id },
                json!({"@type":"getChat","chat_id":id}),
            );
            return;
        }
        let rows = c
            .ids
            .iter()
            .filter_map(|id| self.chats.get(id))
            .map(|c| {
                let mut c = c.clone();
                c.can_send_text = self.access.can_send(c.id);
                c.can_send_document = self
                    .access
                    .can_send_media(c.id, crate::media::MediaKind::Document);
                c.can_send_photo = self
                    .access
                    .can_send_media(c.id, crate::media::MediaKind::Photo);
                c.can_send_video = self.access.can_send_video(c.id);
                c.can_send_video_note = self.access.can_send_video_note(c.id);
                c.can_send_photo_album = self.access.can_send_photo_album(c.id);
                c.can_send_sticker = self.access.can_send_sticker(c.id);
                c.can_send_polls = self.access.can_send_polls(c.id);
                c.can_send_with_options = self.access.can_send_with_options(c.id);
                c.can_add_contact = self.access.add_contact_candidate(c.id).is_some();
                c.can_block_user = self.access.block_user_candidate(c.id).is_some();
                c
            })
            .collect();
        c.published = true;
        self.events.push_back(Event::ChatSearch {
            generation,
            query: text.clone(),
            chats: rows,
        });
    }
    pub(super) fn search_chat_details(&mut self, generation: u64, id: i64, v: &Value) {
        let Some(Query {
            generation: current,
            kind: QueryKind::Chats(c),
            ..
        }) = &mut self.search.current
        else {
            return;
        };
        if *current != generation || c.hydrating != Some(id) {
            return;
        }
        c.hydrating = None;
        if kind(v) != "chat" || number(&v["id"]) != id {
            self.search.invalidate();
            self.search_failed(
                generation,
                None,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected result chat details.".into()
                },
            );
            return;
        }
        if !self.chats.contains_key(&id) {
            self.ingest_chat(v)
        }
        self.hydrate_search(generation);
    }
    fn cancel_message_search_requests(&mut self) {
        self.take_queued_requests(|r| matches!(r, Request::SearchMessages { .. }));
        self.pending
            .retain(|_, r| !matches!(r, Request::SearchMessages { .. }));
    }
    fn message_search_context(&self, chat: i64, filter: MessageSearchFilter) -> bool {
        self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && !self.profile_identity_blocked()
            && !self.scoped_history_active()
            && self.view.chat == chat
            && chat != 0
            && (filter == MessageSearchFilter::All
                || self
                    .access
                    .global_search_scope(chat)
                    .is_some_and(|(anchor, _)| anchor))
    }
    fn chat_message_search_scope(&self, chat: i64, filter: MessageSearchFilter) -> bool {
        self.ready_for_actions()
            && !self.settings_workspace_open()
            && self.message_search_context(chat, filter)
    }
    pub(super) fn search_messages(
        &mut self,
        generation: u64,
        chat: i64,
        filter: MessageSearchFilter,
        query: String,
        from: i64,
    ) {
        if !self.search.accept(generation) {
            return;
        }
        // Native request ownership is replaced only by an explicit newer
        // submission. No deferred request from an old filter can dispatch.
        self.cancel_message_search_requests();
        self.cancel_date_jump_requests();
        if !filter.accepts_query(&query) || !self.chat_message_search_scope(chat, filter) {
            self.search.invalidate();
            self.search_failed(
                generation,
                Some(chat),
                "Open a supported ordinary chat and enter up to 256 characters, or explicitly browse a media type."
                    .into(),
            );
            return;
        }
        let text = query.trim().to_owned();
        self.cancel_global_search();
        self.cancel_peer_ads();
        let ids = if from == 0 {
            HashSet::new()
        } else {
            match self.search.current.take() {
                Some(Query {
                    text: old,
                    kind: QueryKind::Messages(m),
                    ..
                }) if old == text
                    && m.chat == chat
                    && m.filter == filter
                    && from > 0
                    && m.cursor == from
                    && !m.pending =>
                {
                    m.ids
                }
                _ => {
                    self.search_failed(
                        generation,
                        Some(chat),
                        "The requested search page is stale.".into(),
                    );
                    return;
                }
            }
        };
        if ids.len() >= MAX_RESULTS {
            self.search.invalidate();
            self.search_failed(
                generation,
                Some(chat),
                "Search result limit reached. Refine the search.".into(),
            );
            return;
        }
        self.search.current = Some(Query {
            generation,
            text: text.clone(),
            kind: QueryKind::Messages(MessageQuery {
                chat,
                filter,
                ids,
                cursor: 0,
                requested_from: from,
                pending: true,
                dispatched: false,
            }),
        });
        self.request(
            Request::SearchMessages {
                generation,
                chat,
                filter,
            },
            message_search_json(chat, &text, from, filter),
        );
    }
    /// Current selected query and exact filter must still own the physical
    /// dispatch. Stale or forged envelopes are never sent.
    pub(super) fn allow_native_chat_message_search_dispatch(&mut self, raw: &Value) -> bool {
        let is_search = kind(raw) == "searchChatMessages";
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return !is_search;
        };
        let Some(Request::SearchMessages {
            generation,
            chat,
            filter,
        }) = self.pending.get(&tag)
        else {
            return !is_search;
        };
        let (generation, chat, filter) = (*generation, *chat, *filter);
        let owned=self.search.current.as_ref().is_some_and(|q|
            q.generation==generation && matches!(&q.kind,QueryKind::Messages(m) if m.chat==chat && m.filter==filter && m.pending));
        if self.search.current.as_ref().is_some_and(|q| {
            q.generation == generation && matches!(&q.kind,QueryKind::Messages(m)if m.dispatched)
        }) {
            return false;
        }
        let exact = owned
            && self.chat_message_search_scope(chat, filter)
            && self.search.current.as_ref().is_some_and(|q| {
                let QueryKind::Messages(m) = &q.kind else {
                    return false;
                };
                let mut expected = message_search_json(chat, &q.text, m.requested_from, filter);
                expected["@extra"] = raw["@extra"].clone();
                expected == *raw
            });
        if exact {
            if let Some(Query {
                kind: QueryKind::Messages(m),
                ..
            }) = self.search.current.as_mut()
            {
                m.dispatched = true;
            }
        } else {
            self.pending.remove(&tag);
            if owned {
                self.search.invalidate();
                self.search_failed(
                    generation,
                    Some(chat),
                    "The search request is no longer current.".into(),
                );
            }
        }
        exact
    }
    pub(super) fn message_search_reply(
        &mut self,
        generation: u64,
        chat: i64,
        filter: MessageSearchFilter,
        v: &Value,
    ) {
        let Some(Query {
            generation: current,
            text,
            kind: QueryKind::Messages(m),
        }) = &self.search.current
        else {
            return;
        };
        if *current != generation || m.chat != chat || m.filter != filter || !m.pending {
            return;
        }
        if !self.message_search_context(chat, filter) {
            self.search.invalidate();
            self.search_failed(
                generation,
                Some(chat),
                "The selected conversation changed.".into(),
            );
            return;
        }
        let (old_ids, query, requested_from) = (m.ids.clone(), text.clone(), m.requested_from);
        if kind(v) != "foundChatMessages" {
            // Keep previous pages usable and the exact previous cursor retryable.
            if let Some(Query {
                kind: QueryKind::Messages(m),
                ..
            }) = &mut self.search.current
            {
                m.pending = false;
                m.cursor = requested_from
            }
            self.search_failed(
                generation,
                Some(chat),
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected message search response.".into()
                },
            );
            return;
        }
        let mut ids = old_ids;
        let mut messages = vec![];
        for raw in list(&v["messages"]) {
            if ids.len() >= MAX_RESULTS {
                break;
            }
            let id = number(&raw["id"]);
            if id > 0
                && number(&raw["chat_id"]) == chat
                && filter.accepts_content(kind(&raw["content"]))
                && !ids.contains(&id)
                && let Some(message) = self.message(raw)
            {
                ids.insert(id);
                messages.push(message);
            }
        }
        let cursor = number(&v["next_from_message_id"]);
        let cursor = if cursor > 0 && cursor != requested_from && ids.len() < MAX_RESULTS {
            cursor
        } else {
            0
        };
        if let Some(Query {
            kind: QueryKind::Messages(m),
            ..
        }) = &mut self.search.current
        {
            m.pending = false;
            m.cursor = cursor;
            m.ids = ids
        }
        self.events.push_back(Event::MessageSearch {
            generation,
            chat_id: chat,
            filter,
            query,
            messages,
            next_from_message_id: cursor,
        });
    }
    pub(super) fn open_result_message(&mut self, generation: u64, chat: i64, id: i64) {
        // A clicked Go authorizes one exact native date lookup and the
        // matching ordinary anchor only. Never mark the global read proof.
        if let Some(Query {
            generation: current,
            kind: QueryKind::Date(d),
            ..
        }) = &self.search.current
        {
            let anchor = d.anchor.filter(|a| {
                a.message_id == id
                    && *current == generation
                    && d.chat == chat
                    && !d.pending
                    && self.date_jump_scope(chat, d.owner, d.view)
            });
            if let Some(anchor) = anchor {
                self.open_chat(chat, Some(anchor.message_id));
                self.view.date_anchor = Some(anchor);
                return;
            }
            self.search_failed(
                generation,
                Some(chat),
                "The selected date message is no longer current.".into(),
            );
            return;
        }
        let filter = self.search.current.as_ref().and_then(|q| match &q.kind {
            QueryKind::Messages(m) => Some(m.filter),
            _ => None,
        });
        if !filter.is_some_and(|filter| self.chat_message_search_scope(chat, filter))
            || !self.search.target(generation, chat, id)
        {
            self.search_failed(
                generation,
                Some(chat),
                "The search result is no longer current.".into(),
            );
            return;
        }
        self.open_chat(chat, Some(id));
    }
}
