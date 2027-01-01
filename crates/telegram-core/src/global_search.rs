//! Explicit account-owned TDLib global message search. Opaque server cursors,
//! bounded projections, exact chat/message identity, never a native read receipt.
use super::{Query, QueryKind, Search, validated_query};
use crate::state::{Request, State, kind, number, preview};
use crate::{
    AuthStage, Event, GlobalSearchDates, GlobalSearchDestination as Destination, GlobalSearchHit,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const LIMIT: usize = 40;
const MAX_HITS: usize = 200;
const MAX_PAGES: usize = 5;
const MAX_OFFSET: usize = 4096;
const MAX_CHANGED: usize = 4096;
type Key = (i64, i64);

struct Candidate {
    hit: GlobalSearchHit,
    ordinary_scope: bool,
}
pub(super) struct GlobalQuery {
    owner: i64,
    dates: GlobalSearchDates,
    seen: HashSet<Key>,
    targets: HashMap<Key, Destination>,
    changed: HashSet<Key>,
    offsets: HashSet<String>,
    cursor: String,
    requested: String,
    next: String,
    limited: bool,
    pages: usize,
    pending: bool,
    dispatched: bool,
    hydrating: Option<i64>,
    page: Vec<Candidate>,
}
impl GlobalQuery {
    fn new(owner: i64, dates: GlobalSearchDates) -> Self {
        Self {
            owner,
            dates,
            seen: HashSet::new(),
            targets: HashMap::new(),
            changed: HashSet::new(),
            offsets: HashSet::new(),
            cursor: String::new(),
            requested: String::new(),
            next: String::new(),
            limited: false,
            pages: 0,
            pending: true,
            dispatched: false,
            hydrating: None,
            page: vec![],
        }
    }
}
fn search_wire(text: &str, offset: &str, dates: GlobalSearchDates) -> Value {
    json!({"@type":"searchMessages","chat_list":null,"query":text,"offset":offset,"limit":LIMIT,
        "filter":null,"chat_type_filter":null,"min_date":dates.min_date(),"max_date":dates.max_date()})
}
fn native_id(id: i64) -> bool {
    id != 0 && (-(1i64 << 53)..(1i64 << 53)).contains(&id)
}
fn display(value: &str, max: usize) -> String {
    value.chars().map(|c|if c.is_whitespace(){' ' }else{c}).filter(|c| !c.is_control() && !matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(max).collect()
}
fn candidate(raw: &Value, state: &State) -> Option<Candidate> {
    let chat = number(&raw["chat_id"]);
    let id = number(&raw["id"]);
    if !State::global_stored_message(raw) {
        return None;
    }
    let sender = &raw["sender_id"];
    let who = match kind(sender) {
        "messageSenderUser" => state
            .names
            .get(&number(&sender["user_id"]))
            .map(String::as_str)
            .unwrap_or("Telegram user"),
        "messageSenderChat" => state
            .chats
            .get(&number(&sender["chat_id"]))
            .map(|c| c.title.as_str())
            .unwrap_or("Chat"),
        _ => "Unknown sender",
    };
    let text = if raw["can_be_saved"] != true {
        "Protected message".into()
    } else if !raw.get("restriction_info").is_some_and(Value::is_null) {
        "Restricted message".into()
    } else {
        let text = preview(raw);
        if text.is_empty() {
            "Message".into()
        } else {
            display(&text, 280)
        }
    };
    Some(Candidate {
        hit: GlobalSearchHit {
            chat_id: chat,
            message_id: id,
            chat_title: String::new(),
            sender: display(who, 100),
            timestamp: number(&raw["date"]),
            outgoing: raw["is_outgoing"] == true,
            preview: text,
            destination: Destination::Chat,
        },
        ordinary_scope: raw.get("topic_id").is_some_and(Value::is_null),
    })
}
impl Search {
    fn global(&self) -> Option<(&Query, &GlobalQuery)> {
        let q = self.current.as_ref()?;
        let QueryKind::Global(g) = &q.kind else {
            return None;
        };
        Some((q, g))
    }
    pub(in crate::state) fn global_active(&self) -> bool {
        self.global().is_some()
    }
    fn global_mut(&mut self) -> Option<&mut GlobalQuery> {
        let QueryKind::Global(g) = &mut self.current.as_mut()?.kind else {
            return None;
        };
        Some(g)
    }
}
impl State {
    /// Search previews and their historical anchor share one stored-message
    /// proof. Nullable native pointers have already been canonicalized at
    /// ingress; required lifecycle scalars must still be real and exact.
    pub(in crate::state) fn global_stored_message(raw: &Value) -> bool {
        let chat = number(&raw["chat_id"]);
        let id = number(&raw["id"]);
        kind(raw) == "message"
            && native_id(chat)
            && native_id(id)
            && id > 0
            && !crate::sponsored::is_sponsored_id(id)
            && raw.get("sending_state").is_some_and(Value::is_null)
            && raw.get("scheduling_state").is_some_and(Value::is_null)
            && raw.get("self_destruct_type").is_some_and(Value::is_null)
            && raw.get("receiver_id").is_some_and(Value::is_null)
            && crate::media::ordinary_media_lifetime(raw)
            && crate::media::unavailable_message_reason(raw).is_none()
    }
    pub(in crate::state::search) fn global_owner(&self) -> Option<i64> {
        self.access
            .known_own_user()
            .filter(|owner| self.access.is_own_user(*owner))
    }
    fn global_base_available(&self, owner: i64) -> bool {
        self.auth == AuthStage::Ready
            && !self.profile_identity_blocked()
            && !self.account.signing_out()
            && !self.settings_workspace_open()
            && !self.contacts_workspace_open()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && self.global_owner() == Some(owner)
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
            && !self.text_delivery.export_scope_blocked()
    }
    pub(in crate::state::search) fn global_search_available(&self, owner: i64) -> bool {
        self.global_base_available(owner)
            && !self.video_upload.active()
            && !self.album_upload.active()
            && !self.stickers.active()
            && !self.voice_record.review_active()
    }
    /// Check ownership before the generic visibility transition revokes a
    /// staged video/voice review. An obsolete request is only a search error,
    /// not authority to cancel a different operation. A current explicit
    /// search may legitimately leave the old media review.
    pub(in crate::state) fn global_search_intent_current(
        &self,
        generation: u64,
        query: &str,
        offset: &str,
        dates: GlobalSearchDates,
    ) -> bool {
        if generation <= self.search.latest || offset.len() > MAX_OFFSET || offset.contains('\0') {
            return false;
        }
        let Some(text) = validated_query(query) else {
            return false;
        };
        let Some(owner) = self
            .global_owner()
            .filter(|i| self.global_base_available(*i))
        else {
            return false;
        };
        offset.is_empty()
            || self.search.global().is_some_and(|(q, g)| {
                q.text == text
                    && g.dates == dates
                    && g.owner == owner
                    && !g.pending
                    && g.cursor == offset
                    && g.pages < MAX_PAGES
                    && g.seen.len() < MAX_HITS
            })
    }
    pub(in crate::state) fn interrupt_global_search(&mut self) {
        if let Some((q, _)) = self.search.global() {
            let generation = q.generation;
            self.cancel_global_search();
            self.events.push_back(Event::GlobalSearchInvalidated {
                generation,
                reason: "Search closed by another action. Search again when ready.".into(),
            });
        }
    }
    pub(in crate::state) fn cancel_global_search(&mut self) {
        if self.search.global().is_some() {
            self.search.invalidate();
        }
        let matching = |r: &Request| {
            matches!(
                r,
                Request::GlobalMessageSearch { .. } | Request::GlobalSearchChat { .. }
            )
        };
        self.take_queued_requests(matching);
        self.pending.retain(|_, r| !matching(r));
    }
    pub(in crate::state) fn allow_native_global_search_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return kind(raw) != "searchMessages";
        };
        let (generation, hydrating) = match self.pending.get(&tag) {
            Some(Request::GlobalMessageSearch { generation }) => (*generation, None),
            Some(Request::GlobalSearchChat { generation, id }) => (*generation, Some(*id)),
            _ => return kind(raw) != "searchMessages",
        };
        // Do not consume a valid reply owner if a drained request is replayed.
        if self.search.global().is_some_and(|(q, g)| {
            q.generation == generation && g.pending && g.hydrating == hydrating && g.dispatched
        }) {
            return false;
        }
        let allowed = self.search.global().is_some_and(|(q, g)| {
            let mut expected = hydrating.map_or_else(
                || search_wire(&q.text, &g.requested, g.dates),
                |id| json!({"@type":"getChat","chat_id":id}),
            );
            expected["@extra"] = json!(tag.to_string());
            expected == *raw
                && q.generation == generation
                && g.pending
                && g.hydrating == hydrating
                && self.global_search_available(g.owner)
        });
        if allowed {
            self.search.global_mut().unwrap().dispatched = true;
        } else {
            self.pending.remove(&tag);
            if self
                .search
                .global()
                .is_some_and(|(q, g)| q.generation == generation && g.pending)
            {
                self.cancel_global_search();
                self.search_failed(
                    generation,
                    None,
                    "The exact message search request was no longer available.".into(),
                );
            }
        }
        allowed
    }

    pub(in crate::state) fn search_global_messages(
        &mut self,
        generation: u64,
        query: String,
        offset: String,
        dates: GlobalSearchDates,
    ) {
        let Some(text) = validated_query(&query)
            .filter(|_| offset.len() <= MAX_OFFSET && !offset.contains('\0'))
        else {
            if self.search.accept(generation) {
                self.cancel_global_search();
                self.search_failed(generation, None, "Enter 1–256 search characters.".into());
            }
            return;
        };
        let Some(owner) = self
            .global_owner()
            .filter(|i| self.global_search_available(*i))
        else {
            if self.search.accept(generation) {
                self.cancel_global_search();
                self.search_failed(
                    generation,
                    None,
                    "A visible, verified Telegram session is required.".into(),
                );
            }
            return;
        };
        if !self.search.accept(generation) {
            return;
        }
        let mut g = if offset.is_empty() {
            self.clear_search();
            GlobalQuery::new(owner, dates)
        } else {
            match self.search.current.take() {
                Some(Query {
                    text: old,
                    kind: QueryKind::Global(g),
                    ..
                }) if old == text
                    && g.dates == dates
                    && g.owner == owner
                    && !g.pending
                    && g.cursor == offset
                    && g.pages < MAX_PAGES
                    && g.seen.len() < MAX_HITS =>
                {
                    g
                }
                _ => {
                    self.cancel_global_search();
                    self.search_failed(
                        generation,
                        None,
                        "This search page is no longer current. Search again.".into(),
                    );
                    return;
                }
            }
        };
        // A genuinely accepted search hides the ordinary channel surface.
        // Revoke its exact actor-side binding/queued witness now. Clearing
        // the query later cannot revive a lease; only a fresh foreground
        // Bind for the acknowledged channel can request sponsored messages.
        self.suspend_sponsored_scope();
        g.pending = true;
        g.dispatched = false;
        g.requested = offset.clone();
        g.hydrating = None;
        g.page.clear();
        g.next.clear();
        g.limited = false;
        self.search.current = Some(Query {
            generation,
            text: text.clone(),
            kind: QueryKind::Global(g),
        });
        // Only a genuinely accepted query can leave the ordinary schedule
        // review. Exact queued owners are withdrawable; already physically
        // submitted mutations retain their original native reply/readback.
        self.cancel_text_delivery_scope("Global search hid the ordinary scheduled-action scope.");
        self.request(
            Request::GlobalMessageSearch { generation },
            search_wire(&text, &offset, dates),
        );
    }
    pub(in crate::state) fn global_message_search_reply(&mut self, generation: u64, v: &Value) {
        let Some((_q, g)) = self.search.global().filter(|(q, g)| {
            q.generation == generation
                && g.pending
                && g.hydrating.is_none()
                && self.global_search_available(g.owner)
        }) else {
            return;
        };
        if kind(v) != "foundMessages"
            || v["messages"].as_array().is_none_or(|a| a.len() > LIMIT)
            || v["next_offset"].as_str().is_none()
        {
            let g = self.search.global_mut().unwrap();
            g.pending = false;
            g.cursor = g.requested.clone();
            self.search_failed(
                generation,
                None,
                if kind(v) == "error" {
                    crate::state::error(v)
                } else {
                    "Unexpected Telegram message search page.".into()
                },
            );
            return;
        }
        let mut seen = g.seen.clone();
        let mut page = vec![];
        for raw in v["messages"].as_array().unwrap() {
            if seen.len() >= MAX_HITS {
                break;
            }
            if !g.dates.contains(raw["date"].as_i64()) {
                continue;
            }
            if let Some(c) = candidate(raw, self) {
                let key = (c.hit.chat_id, c.hit.message_id);
                if !g.changed.contains(&key) && seen.insert(key) {
                    page.push(c);
                }
            }
        }
        let next = v["next_offset"].as_str().unwrap();
        let cursor = if !next.is_empty()
            && next.len() <= MAX_OFFSET
            && !next.contains('\0')
            && next != g.requested
            && !g.offsets.contains(next)
            && g.pages + 1 < MAX_PAGES
            && seen.len() < MAX_HITS
        {
            next.to_owned()
        } else {
            String::new()
        };
        let g = self.search.global_mut().unwrap();
        g.pages += 1;
        g.seen = seen;
        g.page = page;
        g.limited = !next.is_empty() && cursor.is_empty();
        g.next = cursor;
        g.offsets.insert(g.requested.clone());
        self.hydrate_global_search(generation);
    }
    fn hydrate_global_search(&mut self, generation: u64) {
        let Some((q, g)) = self.search.global().filter(|(q, g)| {
            q.generation == generation
                && g.pending
                && g.hydrating.is_none()
                && self.global_search_available(g.owner)
        }) else {
            return;
        };
        if let Some(id) = g
            .page
            .iter()
            .map(|r| r.hit.chat_id)
            .find(|id| !self.chats.contains_key(id))
        {
            let g = self.search.global_mut().unwrap();
            g.hydrating = Some(id);
            g.dispatched = false;
            self.request(
                Request::GlobalSearchChat { generation, id },
                json!({"@type":"getChat","chat_id":id}),
            );
            return;
        }
        let query = q.text.clone();
        let mut results = vec![];
        let mut chats = vec![];
        let mut chat_ids = HashSet::new();
        // Only known native non-secret chat types can be opened. We never
        // coerce forum/thread/unknown scopes into an ordinary message anchor.
        for c in &g.page {
            let key = (c.hit.chat_id, c.hit.message_id);
            if g.changed.contains(&key) {
                continue;
            }
            let Some((anchor, protected)) = self.access.global_search_scope(c.hit.chat_id) else {
                continue;
            };
            let Some(chat) = self.chats.get(&c.hit.chat_id) else {
                continue;
            };
            let mut hit = c.hit.clone();
            hit.chat_title = display(&chat.title, 120);
            if hit.chat_title.is_empty() {
                hit.chat_title = "Telegram chat".into();
            }
            if protected {
                hit.preview = "Protected message".into();
            }
            hit.destination = if c.ordinary_scope && anchor {
                Destination::Message
            } else {
                Destination::Chat
            };
            results.push(hit);
            if chat_ids.insert(chat.id) {
                let mut chat = chat.clone();
                chat.last_message.clear();
                chat.can_send_text = self.access.can_send(chat.id);
                chat.can_send_document = self
                    .access
                    .can_send_media(chat.id, crate::media::MediaKind::Document);
                chat.can_send_photo = self
                    .access
                    .can_send_media(chat.id, crate::media::MediaKind::Photo);
                chat.can_send_video = self.access.can_send_video(chat.id);
                chat.can_send_video_note = self.access.can_send_video_note(chat.id);
                chat.can_send_photo_album = self.access.can_send_photo_album(chat.id);
                chat.member_kind = self.access.member_target(chat.id).map(|target| target.kind);
                chat.can_send_polls = self.access.can_send_polls(chat.id);
                chat.can_send_with_options = self.access.can_send_with_options(chat.id);
                chat.can_add_contact = self.access.add_contact_candidate(chat.id).is_some();
                chat.can_block_user = self.access.block_user_candidate(chat.id).is_some();
                chat.forum_available = self.access.forum_available(chat.id);
                chats.push(chat);
            }
        }
        let g = self.search.global_mut().unwrap();
        for hit in &results {
            g.targets
                .insert((hit.chat_id, hit.message_id), hit.destination);
        }
        g.page.clear();
        g.pending = false;
        g.cursor = std::mem::take(&mut g.next);
        self.events.push_back(Event::GlobalMessageSearch {
            generation,
            query,
            hits: results,
            chats,
            next_offset: g.cursor.clone(),
            limited: g.limited,
        });
    }
    pub(in crate::state) fn global_search_chat_reply(
        &mut self,
        generation: u64,
        id: i64,
        v: &Value,
    ) {
        let Some((_, g)) = self.search.global().filter(|(q, g)| {
            q.generation == generation
                && g.pending
                && g.hydrating == Some(id)
                && self.global_search_available(g.owner)
        }) else {
            return;
        };
        let _ = g;
        let valid = kind(v) == "chat" && number(&v["id"]) == id;
        if valid && !self.chats.contains_key(&id) {
            self.ingest_chat(v);
        }
        let g = self.search.global_mut().unwrap();
        g.hydrating = None;
        if !valid || !self.chats.contains_key(&id) {
            g.page.retain(|c| c.hit.chat_id != id);
        }
        self.hydrate_global_search(generation);
    }
    pub(in crate::state) fn global_result_changed(&mut self, chat: i64, message: i64) {
        if !native_id(chat) || message <= 0 {
            return;
        }
        let Some((q, g)) = self.search.global() else {
            return;
        };
        let generation = q.generation;
        let key = (chat, message);
        if !g.pending && !g.targets.contains_key(&key) {
            return;
        }
        if g.changed.len() >= MAX_CHANGED && !g.changed.contains(&key) {
            self.cancel_global_search();
            self.events.push_back(Event::GlobalSearchInvalidated {
                generation,
                reason: "Messages changed during this search. Search again.".into(),
            });
            return;
        }
        let g = self.search.global_mut().unwrap();
        g.changed.insert(key);
        g.page.retain(|r| (r.hit.chat_id, r.hit.message_id) != key);
        if g.targets.remove(&key).is_some() {
            self.events.push_back(Event::GlobalSearchHitInvalidated {
                generation,
                chat_id: chat,
                message_id: message,
            });
        }
    }
    pub(in crate::state) fn global_chat_protected(&mut self, chat: i64) {
        let Some((_, g)) = self.search.global() else {
            return;
        };
        let keys: Vec<_> = g.targets.keys().filter(|k| k.0 == chat).copied().collect();
        for (_, message) in keys {
            self.global_result_changed(chat, message);
        }
        if let Some(g) = self.search.global_mut() {
            for c in &mut g.page {
                if c.hit.chat_id == chat {
                    c.hit.preview = "Protected message".into();
                }
            }
        }
    }
    pub(in crate::state) fn global_result_current(
        &self,
        generation: u64,
        chat: i64,
        message: i64,
        destination: Destination,
    ) -> bool {
        !crate::sponsored::is_sponsored_id(message)
            && self.search.global().is_some_and(|(q, g)| {
                q.generation == generation
                    && !g.pending
                    && g.targets.get(&(chat, message)) == Some(&destination)
                    && self.global_search_available(g.owner)
            })
            && self
                .access
                .global_search_scope(chat)
                .is_some_and(|(anchor, _)| destination == Destination::Chat || anchor)
    }
    pub(in crate::state) fn open_global_result(
        &mut self,
        generation: u64,
        chat: i64,
        message: i64,
        destination: Destination,
    ) {
        let valid = self.global_result_current(generation, chat, message, destination);
        if !valid {
            self.events.push_back(Event::GlobalSearchOpenFailed {
                generation,
                chat_id: chat,
                message_id: message,
                reason: "This search result is no longer current. Search again.".into(),
            });
            return;
        }
        // Selection is the user's explicit open. openChat is a native chat
        // lifecycle action; never call viewMessages or mark read in search.
        self.open_chat(
            chat,
            (destination == Destination::Message).then_some(message),
        );
        self.view.global_anchor = (destination == Destination::Message).then_some(message);
    }
}
