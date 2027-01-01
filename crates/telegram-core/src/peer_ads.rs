//! Separate native public-search sponsorship owner. No forwarding recipient,
//! message search result, history ID, automatic click or external URL path.
use super::{QueryKind, validated_query};
use crate::access::SponsoredPeerIdentity;
use crate::state::{Request, State, kind};
use crate::{
    AuthStage, Event,
    sponsored_peers::{Command, Event as E, OpenKey, Peer, Permit, QueryLease, Target},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const MAX_ROWS: usize = 32;
const MAX_SEEN: usize = 4096;
const CACHE_AGE: Duration = Duration::from_secs(300);
const INT53: i64 = 1 << 53;
#[derive(Clone)]
struct Candidate {
    target: Target,
    sponsor_info: String,
    additional_info: String,
    expires_at: Instant,
}
struct Review {
    key: OpenKey,
    title: String,
    permit: Permit,
    phase: Phase,
}
#[derive(PartialEq, Eq)]
enum Phase {
    Verify,
    QueueOpen,
    NativeOpen,
}
pub(super) struct Query {
    generation: u64,
    owner: i64,
    text: String,
    lease: QueryLease,
    started: Instant,
    fetching: bool,
    candidates: Vec<Candidate>,
    hydrating: Option<i64>,
    rows: Vec<Peer>,
    identities: HashMap<Target, SponsoredPeerIdentity>,
    views: HashMap<Target, Permit>,
    review: Option<Review>,
    review_floor: u64,
}
#[derive(Default)]
pub(super) struct Ads {
    pub(super) current: Option<Query>,
    // Native IDs may be returned from the same cached query again. Retain
    // identity and use-count in this worker, never in ordinary chat/history.
    seen: HashMap<i64, (i64, Instant)>,
    viewed: HashSet<i64>,
    opened: HashSet<i64>,
}
fn native_id(raw: &Value) -> Option<i64> {
    raw.as_i64()
        .filter(|id| *id != 0 && (-INT53..INT53).contains(id))
}
fn display(s: &str, cap: usize) -> Option<String> {
    let unsafe_control = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    (s.len() <= cap && !s.chars().any(unsafe_control)).then(|| s.to_owned())
}
fn title(s: &str) -> Option<String> {
    display(s, 1024).filter(|s| !s.trim().is_empty())
}
#[derive(Clone, Copy)]
enum WireOwner {
    List(u64),
    Chat(u64, i64),
    View(Target),
    Review(OpenKey),
    Open(OpenKey),
}
fn wire_owner(tag: &Request) -> Option<WireOwner> {
    match *tag {
        Request::SponsoredPeerList { generation } => Some(WireOwner::List(generation)),
        Request::SponsoredPeerChat { generation, chat } => Some(WireOwner::Chat(generation, chat)),
        Request::SponsoredPeerView(target) => Some(WireOwner::View(target)),
        Request::SponsoredPeerReview(key) => Some(WireOwner::Review(key)),
        Request::SponsoredPeerOpen(key) => Some(WireOwner::Open(key)),
        _ => None,
    }
}
fn is_peer_wire(raw: &Value) -> bool {
    matches!(
        kind(raw),
        "getSearchSponsoredChats" | "viewSponsoredChat" | "openSponsoredChat"
    )
}
fn is_peer_request(tag: &Request) -> bool {
    matches!(
        tag,
        Request::SponsoredPeerList { .. }
            | Request::SponsoredPeerChat { .. }
            | Request::SponsoredPeerView(_)
            | Request::SponsoredPeerReview(_)
            | Request::SponsoredPeerOpen(_)
    )
}
impl State {
    pub(in crate::state) fn cancel_peer_ads(&mut self) {
        self.search.peer_ads.current = None;
        self.take_queued_requests(is_peer_request);
    }
    fn peer_query_valid(&self, generation: u64) -> bool {
        self.search.peer_ads.current.as_ref().is_some_and(|ads| {
            ads.generation == generation
                && ads.lease.current(generation)
                && self.auth == AuthStage::Ready
                && self.global_search_available(ads.owner)
                && self.search.current.as_ref().is_some_and(|q| {
                    q.generation == generation
                        && q.text == ads.text
                        && matches!(q.kind, QueryKind::Chats(_))
                })
        })
    }
    fn peer_result(&self, target: Target, now: Instant) -> Option<&Peer> {
        if !self.peer_query_valid(target.generation)
            || !self
                .search
                .current
                .as_ref()
                .is_some_and(|q| matches!(&q.kind,QueryKind::Chats(c) if c.published))
        {
            return None;
        }
        let q = self.search.peer_ads.current.as_ref()?;
        let identity = q.identities.get(&target)?;
        if self.access.sponsored_peer_identity(target.chat_id).as_ref() != Some(identity) {
            return None;
        }
        let row = q
            .rows
            .iter()
            .find(|r| r.target == target && now < r.expires_at)?;
        // A changed title is a changed reviewed identity, not a new click target.
        (title(&self.chats.get(&target.chat_id)?.title).as_ref() == Some(&row.title)).then_some(row)
    }
    pub(in crate::state) fn search_public_peers(
        &mut self,
        generation: u64,
        query: String,
        lease: QueryLease,
    ) {
        if generation <= self.search.latest {
            return;
        }
        let valid = validated_query(&query);
        self.search_chats(generation, query);
        let Some(text) = valid else {
            return;
        };
        let Some(owner) = self
            .global_owner()
            .filter(|owner| self.global_search_available(*owner))
        else {
            self.events.push_back(Event::SponsoredPeers(E::Results {
                generation,
                query: text,
                result: Err("Sponsored chats are unavailable in this session.".into()),
            }));
            return;
        };
        if !lease.current(generation) {
            return;
        }
        // Same explicit user query as the ordinary public results, not input
        // changes, suggestions, contacts/forwarding or global message search.
        if text.len() < 4 {
            self.events.push_back(Event::SponsoredPeers(E::Results {
                generation,
                query: text,
                result: Ok(vec![]),
            }));
            return;
        }
        self.search.peer_ads.current = Some(Query {
            generation,
            owner,
            text: text.clone(),
            lease,
            started: Instant::now(),
            fetching: true,
            candidates: vec![],
            hydrating: None,
            rows: vec![],
            identities: HashMap::new(),
            views: HashMap::new(),
            review: None,
            review_floor: 0,
        });
        if self.peer_query_valid(generation) {
            self.request(
                Request::SponsoredPeerList { generation },
                json!({"@type":"getSearchSponsoredChats","query":text}),
            );
        } else {
            self.cancel_peer_ads();
        }
    }
    fn peer_ads_failed(&mut self, generation: u64) {
        if self.peer_query_valid(generation) {
            let query = self.search.peer_ads.current.as_ref().unwrap().text.clone();
            self.events.push_back(Event::SponsoredPeers(E::Results {
                generation,
                query,
                result: Err("Sponsored chats are unavailable.".into()),
            }));
        }
        self.cancel_peer_ads();
    }
    pub(in crate::state) fn peer_ads_reply(&mut self, generation: u64, raw: &Value) {
        if !self.peer_query_valid(generation)
            || !self.search.peer_ads.current.as_ref().unwrap().fetching
        {
            return;
        }
        let Some(items) = raw["chats"]
            .as_array()
            .filter(|items| kind(raw) == "sponsoredChats" && items.len() <= MAX_ROWS)
        else {
            self.peer_ads_failed(generation);
            return;
        };
        let deadline = self.search.peer_ads.current.as_ref().unwrap().started + CACHE_AGE;
        let mut ids = HashSet::new();
        let mut candidates = Vec::new();
        for value in items {
            let decoded = (|| {
                let unique_id =
                    native_id(&value["unique_id"]).filter(|i| *i > 0 && ids.insert(*i))?;
                let chat_id = native_id(&value["chat_id"])?;
                if kind(value) != "sponsoredChat" {
                    return None;
                }
                let sponsor_info = display(value["sponsor_info"].as_str()?, 2048)?;
                let additional_info = display(value["additional_info"].as_str()?, 2048)?;
                let expiry = match self.search.peer_ads.seen.get(&unique_id) {
                    Some((old, expires)) if *old == chat_id => (*expires).min(deadline),
                    Some(_) => return None,
                    None if self.search.peer_ads.seen.len() < MAX_SEEN => deadline,
                    None => return None,
                };
                if expiry <= Instant::now() {
                    return None;
                }
                Some(Candidate {
                    target: Target {
                        generation,
                        unique_id,
                        chat_id,
                    },
                    sponsor_info,
                    additional_info,
                    expires_at: expiry,
                })
            })();
            let Some(candidate) = decoded else {
                self.peer_ads_failed(generation);
                return;
            };
            self.search
                .peer_ads
                .seen
                .entry(candidate.target.unique_id)
                .or_insert((candidate.target.chat_id, candidate.expires_at));
            candidates.push(candidate);
        }
        let q = self.search.peer_ads.current.as_mut().unwrap();
        q.fetching = false;
        q.candidates = candidates;
        self.hydrate_peer_ads(generation);
    }
    fn hydrate_peer_ads(&mut self, generation: u64) {
        if !self.peer_query_valid(generation) {
            return;
        }
        let q = self.search.peer_ads.current.as_mut().unwrap();
        if q.hydrating.is_some() {
            return;
        }
        if let Some(chat) = q
            .candidates
            .iter()
            .map(|c| c.target.chat_id)
            .find(|c| !self.chats.contains_key(c))
        {
            q.hydrating = Some(chat);
            self.request(
                Request::SponsoredPeerChat { generation, chat },
                json!({"@type":"getChat","chat_id":chat}),
            );
            return;
        }
        let rows: Option<Vec<_>> = q
            .candidates
            .iter()
            .map(|c| {
                let identity = self.access.sponsored_peer_identity(c.target.chat_id)?;
                Some((
                    identity,
                    Peer {
                        target: c.target,
                        title: title(&self.chats.get(&c.target.chat_id)?.title)?,
                        sponsor_info: c.sponsor_info.clone(),
                        additional_info: c.additional_info.clone(),
                        expires_at: c.expires_at,
                    },
                ))
            })
            .collect();
        let Some(rows) = rows else {
            self.peer_ads_failed(generation);
            return;
        };
        q.identities = rows.iter().map(|(i, p)| (p.target, *i)).collect();
        let rows: Vec<_> = rows.into_iter().map(|(_, p)| p).collect();
        q.rows = rows.clone();
        self.events.push_back(Event::SponsoredPeers(E::Results {
            generation,
            query: q.text.clone(),
            result: Ok(rows),
        }));
    }
    pub(in crate::state) fn peer_ads_chat_reply(
        &mut self,
        generation: u64,
        chat: i64,
        raw: &Value,
    ) {
        if !self.peer_query_valid(generation)
            || self.search.peer_ads.current.as_ref().unwrap().hydrating != Some(chat)
        {
            return;
        }
        if kind(raw) != "chat" || native_id(&raw["id"]) != Some(chat) {
            self.peer_ads_failed(generation);
            return;
        }
        if !self.chats.contains_key(&chat) {
            self.ingest_chat(raw);
        }
        self.search.peer_ads.current.as_mut().unwrap().hydrating = None;
        self.hydrate_peer_ads(generation);
    }
    fn peer_open_failed(&mut self, key: OpenKey, reason: &str) {
        if self
            .search
            .peer_ads
            .current
            .as_ref()
            .is_some_and(|q| q.review.as_ref().is_some_and(|r| r.key == key))
        {
            if let Some(review) = self.search.peer_ads.current.as_mut().unwrap().review.take() {
                review.permit.revoke();
            }
        }
        self.events
            .push_back(Event::SponsoredPeers(E::OpenUnavailable {
                key,
                reason: reason.into(),
            }));
    }
    pub(in crate::state) fn peer_ads_command(&mut self, command: Command) {
        let now = Instant::now();
        match command {
            Command::View { target, permit } => {
                if self.peer_result(target, now).is_none()
                    || !permit.current(target, false, 0, now)
                    || self.search.peer_ads.viewed.contains(&target.unique_id)
                {
                    return;
                }
                let q = self.search.peer_ads.current.as_mut().unwrap();
                if q.review.is_some() || q.views.contains_key(&target) {
                    return;
                }
                q.views.insert(target, permit);
                self.request(Request::SponsoredPeerView(target),json!({"@type":"viewSponsoredChat","sponsored_chat_unique_id":target.unique_id}));
            }
            Command::Open { key, title, permit } => {
                let target = key.target;
                if self.search.peer_ads.current.as_ref().is_some_and(|q| {
                    q.generation == target.generation && key.serial <= q.review_floor
                }) {
                    return;
                }
                if !permit.current(target, true, key.serial, now)
                    || self
                        .peer_result(target, now)
                        .is_none_or(|r| r.title != title)
                {
                    self.peer_open_failed(key, "This sponsored chat is no longer current.");
                    return;
                }
                let q = self.search.peer_ads.current.as_mut().unwrap();
                if key.serial <= q.review_floor
                    || q.review
                        .as_ref()
                        .is_some_and(|r| r.permit.current(r.key.target, true, r.key.serial, now))
                {
                    return;
                }
                q.review_floor = key.serial;
                q.review = Some(Review {
                    key,
                    title,
                    permit,
                    phase: Phase::Verify,
                });
                self.request(
                    Request::SponsoredPeerReview(key),
                    json!({"@type":"getChat","chat_id":target.chat_id}),
                );
            }
        }
    }
    fn peer_open_valid(&self, key: OpenKey, phase: Phase, now: Instant) -> bool {
        self.peer_result(key.target, now).is_some_and(|row| {
            self.search
                .peer_ads
                .current
                .as_ref()
                .unwrap()
                .review
                .as_ref()
                .is_some_and(|r| {
                    r.key == key
                        && r.title == row.title
                        && r.phase == phase
                        && r.permit.current(key.target, true, key.serial, now)
                })
        })
    }
    pub(in crate::state) fn peer_ads_review_reply(&mut self, key: OpenKey, raw: &Value) {
        let target = key.target;
        let now = Instant::now();
        if !self.peer_open_valid(key, Phase::Verify, now) {
            self.peer_open_failed(key, "The sponsored chat review expired or changed.");
            return;
        }
        let identity = self.search.peer_ads.current.as_ref().unwrap().identities[&target];
        if !self
            .access
            .sponsored_peer_fresh_chat(target.chat_id, identity, raw)
            || title(raw["title"].as_str().unwrap_or_default()).as_ref()
                != self.peer_result(target, now).map(|r| &r.title)
        {
            self.peer_open_failed(
                key,
                "The sponsored chat identity changed or is unavailable.",
            );
            return;
        }
        self.ingest_chat(raw);
        if !self.peer_open_valid(key, Phase::Verify, now) {
            self.peer_open_failed(key, "The sponsored chat is no longer available.");
            return;
        }
        if self.search.peer_ads.opened.contains(&target.unique_id) {
            // TDLib already received the one-use click for this cached result.
            if self
                .search
                .peer_ads
                .current
                .as_ref()
                .unwrap()
                .review
                .as_ref()
                .unwrap()
                .permit
                .claim(target, true, key.serial, now)
            {
                self.finish_peer_open(key);
            }
            return;
        }
        self.search
            .peer_ads
            .current
            .as_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap()
            .phase = Phase::QueueOpen;
        self.request(
            Request::SponsoredPeerOpen(key),
            json!({"@type":"openSponsoredChat","sponsored_chat_unique_id":target.unique_id}),
        );
    }
    pub(in crate::state) fn peer_ads_open_reply(&mut self, key: OpenKey, raw: &Value) {
        if !self.peer_open_valid(key, Phase::NativeOpen, Instant::now()) {
            self.peer_open_failed(key, "The sponsored chat review ended. No chat was opened.");
            return;
        }
        if kind(raw) != "ok" {
            self.peer_open_failed(
                key,
                "Telegram did not acknowledge the sponsored chat open. No chat was opened.",
            );
            return;
        }
        self.finish_peer_open(key);
    }
    fn finish_peer_open(&mut self, key: OpenKey) {
        // Only the still-mounted UI review may turn this correlated native
        // click acknowledgment into a normal OpenChat. A late result cannot
        // initiate hidden history loading. No ad-count success is asserted.
        self.search.peer_ads.current.as_mut().unwrap().review = None;
        self.events
            .push_back(Event::SponsoredPeers(E::OpenReady { key }));
    }
    // Validate the exact queued owner's method/fields before another
    // actor interprets the payload kind or a native action permit is claimed.
    // A mismatched envelope was never dispatched, so it spends neither
    // an impression nor an open and retires only this request's owner.
    pub(in crate::state) fn validate_peer_ads_envelope(&mut self, raw: &Value) -> bool {
        let Some(id) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return true;
        };
        let Some(owner) = self.pending.get(&id).and_then(wire_owner) else {
            return true;
        };
        // A replayed queued envelope is not the actual already-drained
        // native result owner. Refuse it without failing the genuine review
        // or consuming its correlation.
        let claimed = match owner {
            WireOwner::View(target) => self.search.peer_ads.viewed.contains(&target.unique_id),
            WireOwner::Open(key) => self
                .search
                .peer_ads
                .current
                .as_ref()
                .and_then(|q| q.review.as_ref())
                .is_some_and(|r| r.key == key && r.phase == Phase::NativeOpen),
            _ => false,
        };
        if claimed {
            return false;
        }
        let expected = match owner {
            WireOwner::List(generation) => self
                .search
                .peer_ads
                .current
                .as_ref()
                .filter(|q| q.generation == generation)
                .map(|q| json!({"@type":"getSearchSponsoredChats","query":q.text})),
            WireOwner::Chat(_, chat) => Some(json!({"@type":"getChat","chat_id":chat})),
            WireOwner::View(target) => Some(
                json!({"@type":"viewSponsoredChat","sponsored_chat_unique_id":target.unique_id}),
            ),
            WireOwner::Review(key) => Some(json!({"@type":"getChat","chat_id":key.target.chat_id})),
            WireOwner::Open(key) => Some(
                json!({"@type":"openSponsoredChat","sponsored_chat_unique_id":key.target.unique_id}),
            ),
        };
        if expected.is_some_and(|mut body| {
            body["@extra"] = raw["@extra"].clone();
            body == *raw
        }) {
            return true;
        }
        match owner {
            WireOwner::List(generation) | WireOwner::Chat(generation, _) => {
                if self
                    .search
                    .peer_ads
                    .current
                    .as_ref()
                    .is_some_and(|q| q.generation == generation)
                {
                    self.peer_ads_failed(generation);
                }
            }
            WireOwner::View(target) => {
                if let Some(permit) = self
                    .search
                    .peer_ads
                    .current
                    .as_mut()
                    .and_then(|q| q.views.remove(&target))
                {
                    permit.revoke();
                }
            }
            WireOwner::Review(key) | WireOwner::Open(key) => {
                self.peer_open_failed(
                    key,
                    "The native sponsored chat request no longer matches the review.",
                );
            }
        }
        self.pending.remove(&id);
        false
    }
    pub(in crate::state) fn allow_peer_ads_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        if !self.validate_peer_ads_envelope(raw) {
            return false;
        }
        let Some(id) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return !is_peer_wire(raw);
        };
        let Some(tag) = self.pending.get(&id) else {
            return !is_peer_wire(raw);
        };
        let allowed = match *tag {
            Request::SponsoredPeerList { generation } => self.peer_query_valid(generation),
            Request::SponsoredPeerChat { generation, chat } => {
                self.peer_query_valid(generation)
                    && self.search.peer_ads.current.as_ref().unwrap().hydrating == Some(chat)
            }
            Request::SponsoredPeerView(target) => {
                let allowed = self.peer_result(target, now).is_some()
                    && !self.search.peer_ads.viewed.contains(&target.unique_id);
                let permit = self
                    .search
                    .peer_ads
                    .current
                    .as_mut()
                    .and_then(|q| q.views.remove(&target));
                if let Some(permit) = permit {
                    if allowed && permit.claim(target, false, 0, now) {
                        self.search.peer_ads.viewed.insert(target.unique_id);
                        true
                    } else {
                        permit.revoke();
                        false
                    }
                } else {
                    false
                }
            }
            Request::SponsoredPeerReview(key) => {
                let valid = self.peer_open_valid(key, Phase::Verify, now);
                if !valid {
                    self.peer_open_failed(key, "The sponsored chat review ended.");
                }
                valid
            }
            Request::SponsoredPeerOpen(key) => {
                let target = key.target;
                let valid = self.peer_open_valid(key, Phase::QueueOpen, now)
                    && !self.search.peer_ads.opened.contains(&target.unique_id)
                    && self
                        .search
                        .peer_ads
                        .current
                        .as_ref()
                        .unwrap()
                        .review
                        .as_ref()
                        .unwrap()
                        .permit
                        .claim(target, true, key.serial, now);
                if valid {
                    self.search.peer_ads.opened.insert(target.unique_id);
                    self.search
                        .peer_ads
                        .current
                        .as_mut()
                        .unwrap()
                        .review
                        .as_mut()
                        .unwrap()
                        .phase = Phase::NativeOpen;
                } else {
                    self.peer_open_failed(key, "The sponsored chat review ended before dispatch.");
                }
                valid
            }
            _ => !is_peer_wire(raw),
        };
        if !allowed {
            // The exact typed owner should already have rejected a malformed
            // cross-kind envelope in its own preflight. Never retire an
            // unrelated pending owner merely because its raw kind was forged.
            if self.pending.get(&id).is_some_and(is_peer_request) {
                self.pending.remove(&id);
            }
        }
        allowed
    }
}
