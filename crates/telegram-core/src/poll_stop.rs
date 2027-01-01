//! A stop is destructive and independent of the vote right. TDLib marks
//! polls closed locally before its server RPC completes, even on failure.
//! Freeze the reviewed open poll until an actual Ok and exact fresh closed
//! message confirm delivery. A failed/ambiguous native stop remains locked.
use super::{Identity, MAX_REFRESH, Snapshot, Target};
use crate::state::{Request, State, actions::StopSource, error, kind, number};
use crate::{AuthStage, Event, PollStopOutcome as Outcome, access::PollStopAuthority};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

const MAX_STOPS: usize = 8;
const MAX_CONFIRMED: usize = 256;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Key {
    target: Target,
    id: String,
    revision: u64,
    generation: u64,
    token: u64,
    view_generation: u64,
}
#[derive(Clone)]
struct Review {
    key: Key,
    identity: Identity,
    source: StopSource,
    authority: PollStopAuthority,
}
enum ReviewStage {
    Message,
    Properties,
    Ready,
}
struct Active {
    review: Review,
    stage: ReviewStage,
}
enum StopStage {
    Message,
    Properties,
    Wire,
    Refresh {
        remaining: HashSet<Target>,
        closed: HashMap<Target, Snapshot>,
    },
    Unknown,
}
struct Pending {
    review: Review,
    stage: StopStage,
}
#[derive(Default)]
pub(super) struct Stops {
    latest: u64,
    active: Option<Active>,
    pending: HashMap<String, Pending>,
    confirmed: VecDeque<String>,
}
impl Stops {
    pub(super) fn switch_busy(&self) -> bool {
        self.active.is_some() || !self.pending.is_empty()
    }

    pub(super) fn review_active(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.active.is_some()
            || self
                .pending
                .values()
                .any(|p| p.review.key.target.chat == chat)
    }
    pub(super) fn reserved(&self, id: &str) -> bool {
        self.pending.contains_key(id)
    }
    pub(super) fn frozen(&self, id: &str) -> bool {
        self.pending.get(id).is_some_and(|p| {
            matches!(
                p.stage,
                StopStage::Wire | StopStage::Refresh { .. } | StopStage::Unknown
            )
        })
    }
    pub(super) fn unknown(&self, id: &str) -> bool {
        self.pending
            .get(id)
            .is_some_and(|p| matches!(p.stage, StopStage::Unknown))
    }
    pub(super) fn confirmed(&self, id: &str) -> bool {
        self.confirmed.iter().any(|i| i == id)
    }
    fn remember_closed(&mut self, id: String) {
        if !self.confirmed(&id) {
            if self.confirmed.len() >= MAX_CONFIRMED {
                self.confirmed.pop_front();
            }
            self.confirmed.push_back(id);
        }
    }
    // Never expose native optimistic is_closed or quiz correctness for a
    // newly encountered copy without a prior committed open snapshot.
    pub(super) fn freeze_new_copy(&self, s: &mut Snapshot) {
        if self.frozen(&s.display.id) {
            s.identity.closed = false;
            s.display.is_closed = false;
            s.hide_uncertain("Telegram is confirming whether this poll has closed.");
        }
    }
    // Closure is irreversible and shared by the native poll ID. The actual
    // exact origin read can prove closure for copies, but not their visibility
    // or counts, so omit those until each copy's actual update/read arrives.
    pub(super) fn apply_confirmed(&self, s: &mut Snapshot) {
        if self.confirmed(&s.display.id) && !s.display.is_closed {
            s.identity.closed = true;
            s.display.is_closed = true;
            s.hide_uncertain(
                "Telegram confirmed closure; results for this copy are not refreshed.",
            );
        }
    }
}
impl Review {
    fn same(&self, s: &Snapshot) -> bool {
        self.identity == s.identity && !s.transient && !s.uncertain
    }
    fn same_closed(&self, s: &Snapshot) -> bool {
        // Vote counts, selected answers, vote restrictions and closed
        // flags may legitimately change at closure. The definition may not.
        let a = &self.identity;
        let b = &s.identity;
        a.id == b.id
            && a.question == b.question
            && a.description == b.description
            && a.options.len() == b.options.len()
            && a.options
                .iter()
                .zip(&b.options)
                .all(|(a, b)| a.id == b.id && a.text == b.text && a.media == b.media)
            && a.order == b.order
            && a.anonymous == b.anonymous
            && a.quiz == b.quiz
            && a.multiple == b.multiple
            && a.revoting == b.revoting
            && a.members_only == b.members_only
            && a.country_codes == b.country_codes
            && s.display.is_closed
            && !s.transient
            && !s.uncertain
    }
}
fn native_snapshot(key: &Key, raw: &Value) -> Option<(Snapshot, StopSource)> {
    if kind(raw) != "message"
        || number(&raw["chat_id"]) != key.target.chat
        || number(&raw["id"]) != key.target.message
    {
        return None;
    }
    let stamp = StopSource::from_message(raw)?;
    let snapshot = Snapshot::from_message(raw)?;
    (snapshot.display.id == key.id).then_some((snapshot, stamp))
}

impl State {
    pub(super) fn stop_candidate(&self, t: Target, s: &Snapshot) -> bool {
        self.poll_scope(t)
            && s.display
                .id
                .parse::<i64>()
                .ok()
                .is_some_and(|id| !(id < 0 && id > i32::MIN as i64))
            && s.identity.reviewable
            && !s.display.is_closed
            && !s.uncertain
            && !s.transient
            && !self.polls.stops.confirmed(&s.display.id)
            && self
                .view
                .contexts
                .get(&t.message)
                .and_then(|c| c.stop_source.as_ref())
                .is_some_and(|source| self.access.poll_stop_scope(t.chat, source.channel_post))
    }
    fn stop_ready(&mut self, k: &Key, result: Result<u64, String>) {
        self.events.push_back(Event::PollStopReady {
            chat_id: k.target.chat,
            message_id: k.target.message,
            poll_id: k.id.clone(),
            revision: k.revision,
            generation: k.generation,
            result,
        });
    }
    fn stop_result(&mut self, k: &Key, outcome: Outcome) {
        self.events.push_back(Event::PollStopResult {
            chat_id: k.target.chat,
            message_id: k.target.message,
            poll_id: k.id.clone(),
            revision: k.revision,
            generation: k.generation,
            token: k.token,
            outcome,
        });
    }
    fn stop_current(&self, r: &Review) -> bool {
        let k = &r.key;
        self.view.generation == k.view_generation
            && self.view.rows.contains_key(&k.target.message)
            && self
                .view
                .contexts
                .get(&k.target.message)
                .and_then(|c| c.stop_source.as_ref())
                == Some(&r.source)
            && self
                .access
                .poll_stop_authority(k.target.chat, r.source.channel_post)
                .as_ref()
                == Some(&r.authority)
            && !self.polls.pending.contains_key(&k.id)
            && self
                .view
                .poll_states
                .get(&k.target.message)
                .is_some_and(|s| {
                    s.display.id == k.id
                        && s.display.revision == k.revision
                        && r.same(s)
                        && self.stop_candidate(k.target, s)
                })
    }
    pub(crate) fn request_poll_stop(
        &mut self,
        chat: i64,
        message: i64,
        id: String,
        revision: u64,
        generation: u64,
    ) {
        let mut key = Key {
            target: Target { chat, message },
            id,
            revision,
            generation,
            token: 0,
            view_generation: self.view.generation,
        };
        if self.polls.stops.active.as_ref().is_some_and(|p| {
            p.review.key.target == key.target && p.review.key.generation == generation
        }) {
            return;
        }
        if generation == 0 || generation <= self.polls.stops.latest {
            return self.stop_ready(&key, Err("This stop review is stale.".into()));
        }
        self.polls.stops.latest = generation;
        if self.poll_reserved(&key.id) || self.polls.stops.pending.len() >= MAX_STOPS {
            return self.stop_ready(
                &key,
                Err("This poll already awaits Telegram's confirmation.".into()),
            );
        }
        let Some(snapshot) = self.view.poll_states.get(&message).filter(|s| {
            s.display.id == key.id
                && s.display.revision == revision
                && self.stop_candidate(key.target, s)
        }) else {
            return self.stop_ready(
                &key,
                Err("The reviewed poll is unavailable or cannot be reviewed for stopping.".into()),
            );
        };
        let source = self.view.contexts[&message].stop_source.clone().unwrap();
        let Some(authority) = self.access.poll_stop_authority(chat, source.channel_post) else {
            return self.stop_ready(&key, Err("The poll edit authority is unavailable.".into()));
        };
        let identity = snapshot.identity.clone();
        self.cancel_active_stop(|_| true, "A newer poll stop review was opened.");
        self.next += 1;
        key.token = self.next;
        let review = Review {
            key: key.clone(),
            identity,
            source,
            authority,
        };
        self.polls.stops.active = Some(Active {
            review,
            stage: ReviewStage::Message,
        });
        self.request(
            Request::PollStopBeginMessage(key.clone()),
            json!({"@type":"getMessage","chat_id":chat,"message_id":message}),
        );
    }
    fn matching_active(&self, k: &Key) -> bool {
        self.polls
            .stops
            .active
            .as_ref()
            .is_some_and(|p| p.review.key == *k)
    }
    fn reject_active(&mut self, k: &Key, reason: impl Into<String>) {
        if !self.matching_active(k) {
            return;
        }
        let p = self.polls.stops.active.take().unwrap();
        let reason = reason.into();
        if matches!(p.stage, ReviewStage::Ready) {
            self.stop_result(k, Outcome::Rejected(reason));
        } else {
            self.stop_ready(k, Err(reason));
        }
    }
    pub(crate) fn poll_stop_begin_message(&mut self, k: Key, raw: &Value) {
        let Some(p) = self
            .polls
            .stops
            .active
            .as_ref()
            .filter(|p| p.review.key == k && matches!(p.stage, ReviewStage::Message))
        else {
            return;
        };
        let verified = self.stop_current(&p.review)
            && !self.poll_reserved(&k.id)
            && native_snapshot(&k, raw)
                .is_some_and(|(s, stamp)| p.review.same(&s) && stamp == p.review.source);
        if !verified {
            return self.reject_active(&k, "Telegram did not verify the reviewed open poll.");
        }
        self.polls.stops.active.as_mut().unwrap().stage = ReviewStage::Properties;
        self.request(Request::PollStopBeginProperties(k.clone()),
            json!({"@type":"getMessageProperties","chat_id":k.target.chat,"message_id":k.target.message}));
    }
    pub(crate) fn poll_stop_begin_properties(&mut self, k: Key, raw: &Value) {
        let Some(p) = self
            .polls
            .stops
            .active
            .as_ref()
            .filter(|p| p.review.key == k && matches!(p.stage, ReviewStage::Properties))
        else {
            return;
        };
        if !self.stop_current(&p.review)
            || self.poll_reserved(&k.id)
            || kind(raw) != "messageProperties"
            || raw["can_be_edited"] != true
        {
            return self.reject_active(&k, "Telegram did not grant permission to stop this poll.");
        }
        self.polls.stops.active.as_mut().unwrap().stage = ReviewStage::Ready;
        self.stop_ready(&k, Ok(k.token));
    }
    pub(crate) fn confirm_poll_stop(
        &mut self,
        chat: i64,
        message: i64,
        id: String,
        revision: u64,
        generation: u64,
        token: u64,
    ) {
        let k = Key {
            target: Target { chat, message },
            id,
            revision,
            generation,
            token,
            view_generation: self.view.generation,
        };
        if self.polls.stops.pending.get(&k.id).is_some_and(|p| {
            p.review.key.token == token
                && p.review.key.target == k.target
                && p.review.key.generation == generation
        }) {
            return;
        }
        let Some(p) = self
            .polls
            .stops
            .active
            .as_ref()
            .filter(|p| p.review.key == k && matches!(p.stage, ReviewStage::Ready))
        else {
            return self.stop_result(
                &k,
                Outcome::Rejected("This poll stop review is stale.".into()),
            );
        };
        if !self.stop_current(&p.review)
            || self.poll_reserved(&k.id)
            || self.polls.stops.pending.len() >= MAX_STOPS
        {
            return self.reject_active(
                &k,
                "The poll or its stopping permission changed; review again.",
            );
        }
        let p = self.polls.stops.active.take().unwrap();
        self.polls.stops.pending.insert(
            k.id.clone(),
            Pending {
                review: p.review,
                stage: StopStage::Message,
            },
        );
        self.sync_poll_status(&k.id);
        self.request(
            Request::PollStopConfirmMessage(k.clone()),
            json!({"@type":"getMessage","chat_id":chat,"message_id":message}),
        );
    }
    fn pending_matches(&self, k: &Key, step: fn(&StopStage) -> bool) -> bool {
        self.polls
            .stops
            .pending
            .get(&k.id)
            .is_some_and(|p| p.review.key == *k && step(&p.stage))
    }
    fn reject_pending(&mut self, k: &Key, reason: impl Into<String>) {
        if self
            .polls
            .stops
            .pending
            .get(&k.id)
            .is_some_and(|p| p.review.key == *k)
        {
            self.polls.stops.pending.remove(&k.id);
            self.sync_poll_status(&k.id);
            self.stop_result(k, Outcome::Rejected(reason.into()));
        }
    }
    pub(crate) fn poll_stop_confirm_message(&mut self, k: Key, raw: &Value) {
        if !self.pending_matches(&k, |p| matches!(p, StopStage::Message)) {
            return;
        }
        let p = &self.polls.stops.pending[&k.id];
        let fresh = native_snapshot(&k, raw);
        if !self.stop_current(&p.review)
            || !fresh
                .as_ref()
                .is_some_and(|(s, stamp)| p.review.same(s) && stamp == &p.review.source)
        {
            return self.reject_pending(&k, "The reviewed open poll changed before stopping.");
        }
        let (snapshot, _) = fresh.unwrap();
        let out = self.install_committed_poll(k.target, snapshot);
        self.message_poll(k.target, Some(out));
        self.polls.stops.pending.get_mut(&k.id).unwrap().stage = StopStage::Properties;
        self.request(Request::PollStopConfirmProperties(k.clone()),
            json!({"@type":"getMessageProperties","chat_id":k.target.chat,"message_id":k.target.message}));
    }
    pub(crate) fn poll_stop_confirm_properties(&mut self, k: Key, raw: &Value) {
        if !self.pending_matches(&k, |p| matches!(p, StopStage::Properties)) {
            return;
        }
        let p = &self.polls.stops.pending[&k.id];
        if !self.stop_current(&p.review)
            || kind(raw) != "messageProperties"
            || raw["can_be_edited"] != true
        {
            return self.reject_pending(
                &k,
                "Telegram no longer grants permission to stop this poll.",
            );
        }
        self.polls.stops.pending.get_mut(&k.id).unwrap().stage = StopStage::Wire;
        self.request(Request::PollStopSend(k.clone()),
            json!({"@type":"stopPoll","chat_id":k.target.chat,"message_id":k.target.message,"reply_markup":null}));
    }
    fn stop_unverified(&mut self, k: &Key, reason: &str) {
        if let Some(p) = self
            .polls
            .stops
            .pending
            .get_mut(&k.id)
            .filter(|p| p.review.key == *k)
        {
            if matches!(p.stage, StopStage::Unknown) {
                return;
            }
            p.stage = StopStage::Unknown;
            self.sync_poll_status(&k.id);
            self.stop_result(k, Outcome::Unverified(reason.into()));
        }
    }
    pub(crate) fn poll_stop_reply(&mut self, k: Key, raw: &Value) {
        if !self.pending_matches(&k, |p| matches!(p, StopStage::Wire)) {
            return;
        }
        // An error can follow TDLib's optimistic cached closed update; do
        // not trust that local cache as evidence of server closure.
        if kind(raw) != "ok" {
            let reason = if kind(raw) == "error" {
                format!(
                    "Telegram did not confirm closure. {} Do not stop or vote again until the session is reopened.",
                    error(raw)
                )
            } else {
                "Unexpected stop response; closure is unverified. Do not retry.".into()
            };
            return self.stop_unverified(&k, &reason);
        }
        if self.auth != AuthStage::Ready || self.account.signing_out() {
            return self.stop_unverified(
                &k,
                "Authorization changed before poll closure could be verified.",
            );
        }
        let mut targets = vec![k.target];
        for (&message, s) in &self.view.poll_states {
            let t = Target {
                chat: self.view.chat,
                message,
            };
            if s.display.id == k.id && t != k.target && targets.len() < MAX_REFRESH {
                targets.push(t);
            }
        }
        self.polls.stops.pending.get_mut(&k.id).unwrap().stage = StopStage::Refresh {
            remaining: targets.iter().copied().collect(),
            closed: HashMap::new(),
        };
        for t in targets {
            self.request(
                Request::PollStopRefresh {
                    key: k.clone(),
                    target: t,
                },
                json!({"@type":"getMessage","chat_id":t.chat,"message_id":t.message}),
            );
        }
    }
    pub(in crate::state) fn poll_stop_refresh(&mut self, k: Key, t: Target, raw: &Value) {
        let Some(p) = self
            .polls
            .stops
            .pending
            .get_mut(&k.id)
            .filter(|p| p.review.key == k)
        else {
            return;
        };
        let StopStage::Refresh { remaining, closed } = &mut p.stage else {
            return;
        };
        if !remaining.remove(&t) {
            return;
        }
        let snapshot = if t == k.target {
            native_snapshot(&k, raw)
                .filter(|(s, stamp)| p.review.same_closed(s) && p.review.source.same_sender(stamp))
                .map(|(s, _)| s)
        } else {
            // A forwarded copy can have a different sender and visibility.
            (kind(raw) == "message"
                && number(&raw["chat_id"]) == t.chat
                && number(&raw["id"]) == t.message)
                .then(|| Snapshot::from_message(raw))
                .flatten()
                .filter(|s| p.review.same_closed(s))
        };
        if let Some(s) = snapshot {
            closed.insert(t, s);
        } else if t == k.target {
            return self.stop_unverified(
                &k,
                "Telegram acknowledged stop, but the exact closed poll was not verified.",
            );
        }
        if !remaining.is_empty() {
            return;
        }
        if !closed.contains_key(&k.target) {
            return self.stop_unverified(&k, "The original closed poll was not verified.");
        }
        let mut p = self.polls.stops.pending.remove(&k.id).unwrap();
        let StopStage::Refresh { closed, .. } = &mut p.stage else {
            return;
        };
        self.polls.stops.remember_closed(k.id.clone());
        let current = self.view.chat;
        let rows: Vec<_> = self
            .view
            .poll_states
            .iter()
            .filter(|(_, s)| s.display.id == k.id)
            .map(|(&message, s)| {
                (
                    Target {
                        chat: current,
                        message,
                    },
                    s.clone(),
                )
            })
            .collect();
        for (t, mut old) in rows {
            let snapshot = closed.remove(&t).unwrap_or_else(|| {
                // Without fresh visibility for this exact copy, retain only
                // the globally confirmed closure, no results/quiz answers.
                old.identity.closed = true;
                old.display.is_closed = true;
                old.hide_uncertain(
                    "Telegram confirmed closure; results for this copy are not refreshed.",
                );
                old
            });
            let out = self.install_committed_poll(t, snapshot);
            self.message_poll(t, Some(out));
        }
        self.sync_poll_status(&k.id);
        self.stop_result(&k, Outcome::Closed);
    }
    pub(super) fn cancel_stop_preview(&mut self, id: &str) {
        self.cancel_active_stop(
            |k| k.id == id,
            "The poll vote changed before stop confirmation.",
        );
    }
    fn cancel_active_stop(&mut self, matching: impl Fn(&Key) -> bool, reason: &'static str) {
        if let Some(k) = self
            .polls
            .stops
            .active
            .as_ref()
            .map(|p| p.review.key.clone())
            .filter(|k| matching(k))
        {
            self.reject_active(&k, reason);
        }
    }
    fn cancel_stop_checks(&mut self, matching: impl Fn(&Key) -> bool, reason: &'static str) {
        self.cancel_active_stop(&matching, reason);
        let checking: Vec<_> = self
            .polls
            .stops
            .pending
            .values()
            .filter(|p| {
                matches!(p.stage, StopStage::Message | StopStage::Properties)
                    && matching(&p.review.key)
            })
            .map(|p| p.review.key.clone())
            .collect();
        for k in checking {
            self.reject_pending(&k, reason);
        }
        for req in self.take_queued_requests(|q| matches!(q,Request::PollStopSend(k)if matching(k)))
        {
            if let Request::PollStopSend(k) = req {
                self.reject_pending(&k, reason);
            }
        }
    }
    pub(crate) fn cancel_poll_stop(&mut self, chat: i64, generation: u64) {
        self.cancel_stop_checks(
            |k| k.target.chat == chat && k.generation == generation,
            "Poll stop review was canceled before submission.",
        );
    }
    pub(super) fn cancel_stop_scope(&mut self, reason: &'static str) {
        self.cancel_stop_checks(|_| true, reason);
    }
    pub(super) fn recheck_stop_scope(&mut self) {
        let mut invalid: HashSet<u64> = self
            .polls
            .stops
            .pending
            .values()
            .filter(|p| !self.stop_current(&p.review))
            .map(|p| p.review.key.token)
            .collect();
        if let Some(p) = &self.polls.stops.active
            && !self.stop_current(&p.review)
        {
            invalid.insert(p.review.key.token);
        }
        self.cancel_stop_checks(
            |k| invalid.contains(&k.token),
            "The poll or its stopping permission changed before submission.",
        );
    }
    pub(super) fn cancel_stop_target(&mut self, t: Target) {
        self.cancel_stop_checks(
            |k| k.target == t,
            "The reviewed poll changed or was removed before stopping.",
        );
    }
    pub(super) fn cancel_changed_stop(&mut self, t: Target, s: Option<&Snapshot>, live: bool) {
        let changed = |r: &Review| {
            if r.key.target == t {
                !s.is_some_and(|s| r.same(s))
                    || self
                        .view
                        .contexts
                        .get(&t.message)
                        .and_then(|c| c.stop_source.as_ref())
                        != Some(&r.source)
            } else {
                live && s.is_some_and(|s| {
                    s.display.id == r.key.id
                        && (!s.identity.same_poll_definition(&r.identity)
                            || s.transient
                            || s.uncertain)
                })
            }
        };
        let mut invalid: HashSet<_> = self
            .polls
            .stops
            .pending
            .values()
            .filter(|p| changed(&p.review))
            .map(|p| p.review.key.token)
            .collect();
        if let Some(p) = &self.polls.stops.active
            && changed(&p.review)
        {
            invalid.insert(p.review.key.token);
        }
        self.cancel_stop_checks(
            |k| invalid.contains(&k.token),
            "The reviewed poll changed before stopping.",
        );
    }
    pub(super) fn finish_stop_session(&mut self) {
        self.cancel_stop_scope("The session closed before the poll stop was submitted.");
        let pending: Vec<_> = self
            .polls
            .stops
            .pending
            .drain()
            .map(|(_, p)| p.review.key)
            .collect();
        for k in pending {
            self.stop_result(
                &k,
                Outcome::Unverified(
                    "The session closed before Telegram verified poll closure.".into(),
                ),
            );
        }
        self.polls.stops = Stops::default();
    }
}
