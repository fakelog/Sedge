//! Existing polls on TDLib 1.8.66. Vote option IDs are opaque strings;
//! setPollAnswer takes original vector positions, not displayed order.
//! PollManager's pending native projection can decrement counts/clear choices,
//! even with no is_being_chosen flag for retraction. Preserve committed results
//! until a correlated response and subsequent exact native read.
#[path = "poll_stop.rs"]
pub(super) mod stop;
#[path = "poll_voter_state.rs"]
pub(super) mod voters;
use super::{Request, State, error, kind, number};
use crate::{Event, Poll, PollOption};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
};

const MAX_OPTIONS: usize = 128;
const MAX_INT53: u64 = (1 << 53) - 1;
const MAX_REFRESH: usize = 16;
fn valid_message_id(i: i64) -> bool {
    i > 0 && i.unsigned_abs() <= MAX_INT53
}
fn poll_id(v: &Value) -> Option<String> {
    let id = v
        .as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| v.as_i64())?;
    (id != 0).then(|| id.to_string())
}
fn count(v: &Value) -> Option<u32> {
    v.as_u64()
        .filter(|n| *n <= i32::MAX as u64)
        .map(|n| n as u32)
}
struct Bounded(usize);
impl Write for Bounded {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(b.len())
            .filter(|n| *n <= 16384)
            .ok_or_else(|| io::Error::other("poll text too large"))?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn formatted(v: &Value, max: usize, allow_empty: bool) -> Option<(String, Value, bool)> {
    if kind(v) != "formattedText" || serde_json::to_writer(Bounded(0), v).is_err() {
        return None;
    }
    let text = v["text"].as_str()?;
    if text.chars().count() > max || (!allow_empty && text.is_empty()) || text.contains('\0') {
        return None;
    }
    // Poll text can include custom emoji in the protocol; this initial
    // review only permits plain question/option text. Redact hidden entities
    // for all previews, including malformed data.
    let plain = v["entities"].as_array().is_some_and(Vec::is_empty);
    let preview = if text.is_empty() {
        String::new()
    } else {
        crate::formatting::preview_value(v)
    };
    Some((preview, v.clone(), plain))
}
fn restriction(v: Option<&Value>) -> Option<String> {
    let Some(v) = v else {
        return Some("Voting permission is unavailable.".into());
    };
    if v.is_null() {
        return None;
    }
    Some(
        match kind(v) {
            "pollVoteRestrictionReasonClosed" => "Poll is closed.",
            "pollVoteRestrictionReasonYetUnsent" => "Poll has not been sent yet.",
            "pollVoteRestrictionReasonScheduled" => "Poll is scheduled.",
            "pollVoteRestrictionReasonCountryRestricted" => "Voting is restricted by country.",
            "pollVoteRestrictionReasonMembershipRequired" => {
                "Voting requires eligible channel membership."
            }
            _ => "Telegram does not currently permit voting.",
        }
        .into(),
    )
}
#[derive(Clone, PartialEq, Eq)]
struct OptionIdentity {
    id: String,
    text: Value,
    media: bool,
    chosen: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    id: String,
    question: Value,
    description: Option<Value>,
    options: Vec<OptionIdentity>,
    order: Vec<usize>,
    anonymous: bool,
    quiz: bool,
    multiple: bool,
    revoting: bool,
    closed: bool,
    reviewable: bool,
    restriction: Option<String>,
    members_only: bool,
    country_codes: Vec<String>,
}
impl Identity {
    fn same_poll_definition(&self, other: &Self) -> bool {
        self.id == other.id
            && self.question == other.question
            && self.options == other.options
            && self.order == other.order
            && self.anonymous == other.anonymous
            && self.quiz == other.quiz
            && self.multiple == other.multiple
            && self.revoting == other.revoting
            && self.closed == other.closed
            && self.members_only == other.members_only
            && self.country_codes == other.country_codes
    }
}
#[derive(Clone)]
pub(super) struct Snapshot {
    pub(super) display: Poll,
    identity: Identity,
    transient: bool,
    uncertain: bool,
}
impl Snapshot {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        if kind(v) != "message"
            || !v["sending_state"].is_null()
            || !v["self_destruct_type"].is_null()
            || !v["ephemeral_content"].is_null()
            || number(&v["ephemeral_message_id"]) != 0
            || v["self_destruct_in"].as_f64().is_some_and(|n| n > 0.0)
        {
            return None;
        }
        Self::from_content(&v["content"])
    }
    pub(super) fn from_content(c: &Value) -> Option<Self> {
        if kind(c) != "messagePoll" || kind(&c["poll"]) != "poll" {
            return None;
        }
        let p = &c["poll"];
        let id = poll_id(&p["id"])?;
        let (question, question_raw, question_plain) = formatted(&p["question"], 300, false)?;
        let (description, description_raw) = if c["description"].is_null() {
            (None, None)
        } else {
            let (preview, raw, _) = formatted(&c["description"], 4096, true)?;
            ((!preview.is_empty()).then_some(preview), Some(raw))
        };
        let anonymous = p["is_anonymous"].as_bool()?;
        let multiple = p["allows_multiple_answers"].as_bool()?;
        let revoting = p["allows_revoting"].as_bool()?;
        let closed = p["is_closed"].as_bool()?;
        let members_only = p["members_only"].as_bool()?;
        let countries = p["country_codes"].as_array()?;
        if countries.len() > 128 {
            return None;
        }
        let country_codes = countries
            .iter()
            .map(|s| {
                s.as_str()
                    .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>()?;
        let visible = p["can_see_results"].as_bool()?;
        let quiz = match kind(&p["type"]) {
            "pollTypeRegular" => false,
            "pollTypeQuiz" => true,
            _ => return None,
        };
        let native = p["options"].as_array()?;
        if native.is_empty() || native.len() > MAX_OPTIONS {
            return None;
        }
        let native_order = p["option_order"].as_array()?;
        let order: Vec<usize> = if native_order.is_empty() {
            (0..native.len()).collect()
        } else {
            let o = native_order
                .iter()
                .map(|v| {
                    usize::try_from(v.as_i64()?)
                        .ok()
                        .filter(|i| *i < native.len())
                })
                .collect::<Option<Vec<_>>>()?;
            if o.len() != native.len()
                || o.iter().copied().collect::<HashSet<_>>().len() != native.len()
            {
                return None;
            }
            o
        };
        let mut ids = HashSet::new();
        let mut identity_options = Vec::with_capacity(native.len());
        let mut display_options = Vec::with_capacity(native.len());
        let mut transient = false;
        let mut reviewable = question_plain && c["media"].is_null();
        let correct = if quiz && visible {
            p["type"]["correct_option_ids"]
                .as_array()
                .and_then(|items| {
                    if items.is_empty() || items.len() > native.len() {
                        return None;
                    }
                    let values = items
                        .iter()
                        .map(|v| {
                            usize::try_from(v.as_i64()?)
                                .ok()
                                .filter(|i| *i < native.len())
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if values.iter().copied().collect::<HashSet<_>>().len() != values.len() {
                        return None;
                    }
                    Some(values)
                })
        } else {
            None
        };
        for (index, o) in native.iter().enumerate() {
            if kind(o) != "pollOption" {
                return None;
            }
            let oid = o["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512)?
                .to_owned();
            if !ids.insert(oid.clone()) {
                return None;
            }
            let (text, raw, plain) = formatted(&o["text"], 100, false)?;
            let chosen = o["is_chosen"].as_bool()?;
            transient |= o["is_being_chosen"].as_bool()?;
            let media = !o["media"].is_null();
            reviewable &= plain && !media;
            identity_options.push(OptionIdentity {
                id: oid.clone(),
                text: raw,
                media,
                chosen,
            });
            display_options.push(PollOption {
                id: oid,
                text,
                is_chosen: Some(chosen),
                voter_count: if visible {
                    count(&o["voter_count"])
                } else {
                    None
                },
                vote_percentage: if visible {
                    o["vote_percentage"]
                        .as_u64()
                        .filter(|v| *v <= 100)
                        .map(|v| v as u8)
                } else {
                    None
                },
                is_correct: correct.as_ref().map(|ids| ids.contains(&index)),
            });
        }
        if quiz && !p["type"]["explanation_media"].is_null() {
            reviewable = false;
        }
        let explanation = if correct.is_some() && !p["type"]["explanation"].is_null() {
            formatted(&p["type"]["explanation"], 4096, true)
                .and_then(|(s, _, _)| (!s.is_empty()).then_some(s))
        } else {
            None
        };
        let reason = restriction(p.get("vote_restriction_reason"));
        let mut snapshot = Self {
            display: Poll {
                may_request_stop: false,
                id: id.clone(),
                revision: 0,
                question,
                description,
                options: order.iter().map(|i| display_options[*i].clone()).collect(),
                is_anonymous: anonymous,
                is_quiz: quiz,
                allows_multiple_answers: multiple,
                allows_revoting: revoting,
                is_closed: closed,
                pending: transient,
                can_see_results: visible,
                can_get_voters: visible
                    && !anonymous
                    && p["can_get_voters"] == true
                    && reviewable
                    && !transient,
                total_voter_count: count(&p["total_voter_count"]),
                explanation,
                restriction: reason.clone(),
                can_vote: false,
                can_change: false,
                can_retract: false,
            },
            identity: Identity {
                id,
                question: question_raw,
                description: description_raw,
                options: identity_options,
                order,
                anonymous,
                quiz,
                multiple,
                revoting,
                closed,
                reviewable,
                restriction: reason,
                members_only,
                country_codes,
            },
            transient,
            uncertain: false,
        };
        if transient {
            snapshot.hide_uncertain("Telegram is updating this vote.");
        }
        Some(snapshot)
    }
    fn hide_uncertain(&mut self, message: &str) {
        self.uncertain = true;
        self.display.can_see_results = false;
        self.display.can_get_voters = false;
        self.display.total_voter_count = None;
        self.display.explanation = None;
        self.display.restriction = Some(message.into());
        for option in &mut self.display.options {
            option.is_chosen = None;
            option.voter_count = None;
            option.vote_percentage = None;
            option.is_correct = None;
        }
    }
    fn same_review(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.uncertain == other.uncertain
            && self.transient == other.transient
    }
    fn render(&self, eligible: bool, pending: bool) -> Poll {
        let mut out = self.display.clone();
        out.pending = pending || self.transient;
        out.can_get_voters &=
            !out.pending && !self.uncertain && out.can_see_results && !out.is_anonymous;
        if out.is_closed && out.restriction.is_none() {
            out.restriction = Some("Poll is closed.".into());
        }
        if !self.identity.reviewable && out.restriction.is_none() {
            out.restriction = Some(
                "This poll contains media or formatted options that cannot yet be reviewed here."
                    .into(),
            );
        }
        let chosen = self.identity.options.iter().any(|o| o.chosen);
        let allowed = eligible
            && !out.pending
            && !self.uncertain
            && !out.is_closed
            && out.restriction.is_none()
            && self.identity.reviewable;
        out.can_vote = allowed && !chosen;
        out.can_change = allowed && chosen && out.allows_revoting;
        out.can_retract = out.can_change;
        out
    }
    fn positions(&self, selected: &[String], allowed: bool) -> Result<Vec<i32>, &'static str> {
        let visible = self.render(allowed, false);
        if (!selected.is_empty() && !(visible.can_vote || visible.can_change))
            || (selected.is_empty() && !visible.can_retract)
        {
            return Err("Telegram does not currently permit that vote or retraction.");
        }
        if (!visible.allows_multiple_answers && selected.len() > 1)
            || selected.len() > self.identity.options.len()
        {
            return Err("Too many options selected.");
        }
        let mut unique = HashSet::new();
        let mut result = vec![];
        for id in selected {
            if !unique.insert(id) {
                return Err("An answer option was selected twice.");
            }
            let i = self
                .identity
                .options
                .iter()
                .position(|o| o.id == *id)
                .ok_or("An answer option is no longer in this poll.")?;
            result.push(i as i32);
        }
        result.sort_unstable();
        let old: Vec<_> = self
            .identity
            .options
            .iter()
            .enumerate()
            .filter(|(_, o)| o.chosen)
            .map(|(i, _)| i as i32)
            .collect();
        if result == old {
            return Err("This is already your selected answer.");
        }
        Ok(result)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Target {
    chat: i64,
    message: i64,
}
#[derive(Clone)]
pub(super) struct Vote {
    token: u64,
    target: Target,
    id: String,
    revision: u64,
    generation: u64,
    selected: Vec<String>,
}
enum Stage {
    Check,
    Wire,
    Unknown,
    Refresh {
        remaining: HashSet<Target>,
        resolved: HashSet<Target>,
        latest: HashMap<Target, Snapshot>,
    },
}
struct Pending {
    vote: Vote,
    stage: Stage,
    review: Identity,
}
#[derive(Default)]
pub(super) struct Polls {
    pending: HashMap<String, Pending>,
    stops: stop::Stops,
}
impl Polls {
    pub(super) fn switch_busy(&self) -> bool {
        !self.pending.is_empty() || self.stops.switch_busy()
    }

    pub(super) fn stop_review_active(&self) -> bool {
        self.stops.review_active()
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        !self.pending.is_empty() || self.stops.blocks_typing(chat)
    }
}

impl State {
    fn poll_reserved(&self, id: &str) -> bool {
        self.polls.pending.contains_key(id) || self.polls.stops.reserved(id)
    }
    fn render_poll(&self, t: Target, s: &Snapshot, pending: bool) -> Poll {
        let mut sanitized;
        let snapshot = if self.polls.stops.unknown(&s.display.id) {
            sanitized = s.clone();
            sanitized
                .hide_uncertain("Telegram did not verify poll closure; wait for session close.");
            &sanitized
        } else {
            s
        };
        let mut out = snapshot.render(self.poll_scope(t), pending);
        out.may_request_stop = !pending && self.stop_candidate(t, snapshot);
        out.can_get_voters &= self.access.global_search_scope(t.chat) == Some((true, false))
            && crate::read_receipts::server_message_id(t.message)
            && self.view.contexts.get(&t.message).is_some_and(|c| {
                c.ordinary_topic && !c.ephemeral && c.ordinary_media_lifetime && c.can_save
            });
        out
    }
    fn poll_scope(&self, t: Target) -> bool {
        self.ready_for_actions()
            && !self.text_edit.busy(t.chat)
            && self.view.chat == t.chat
            && valid_message_id(t.message)
            && self.access.poll_vote_scope(t.chat)
            && self
                .view
                .contexts
                .get(&t.message)
                .is_some_and(|c| c.ordinary_topic && !c.ephemeral)
    }
    fn poll_result(&mut self, v: &Vote, result: Result<(), String>) {
        self.events.push_back(Event::PollVoteResult {
            chat_id: v.target.chat,
            message_id: v.target.message,
            poll_id: v.id.clone(),
            revision: v.revision,
            result,
        });
    }
    fn poll_current(&self, v: &Vote) -> bool {
        self.poll_scope(v.target)
            && self.view.generation == v.generation
            && self.view.rows.contains_key(&v.target.message)
            && self
                .view
                .contexts
                .get(&v.target.message)
                .is_some_and(|c| c.ordinary_topic && !c.ephemeral)
            && self
                .view
                .poll_states
                .get(&v.target.message)
                .is_some_and(|s| s.display.id == v.id && s.display.revision == v.revision)
    }
    // Upsert an actual committed snapshot (or an explicitly unknown one) only
    // for the current view. Counts-only changes preserve the review revision.
    fn install_committed_poll(&mut self, t: Target, mut snapshot: Snapshot) -> Poll {
        self.polls.stops.apply_confirmed(&mut snapshot);
        let existing = self.view.poll_states.get(&t.message);
        snapshot.display.revision =
            if let Some(old) = existing.filter(|old| old.same_review(&snapshot)) {
                old.display.revision
            } else {
                self.next += 1;
                self.next
            };
        let pending = self.poll_reserved(&snapshot.display.id);
        let out = self.render_poll(t, &snapshot, pending);
        self.view.poll_states.insert(t.message, snapshot);
        out
    }
    fn message_poll(&mut self, t: Target, poll: Option<Poll>) {
        if self.view.chat == t.chat {
            if let Some(m) = self.view.rows.get_mut(&t.message) {
                if m.poll != poll {
                    m.poll = poll;
                    self.events.push_back(Event::Message(m.clone()));
                }
            }
        }
    }
    pub(super) fn sync_all_poll_status(&mut self) {
        let chat = self.view.chat;
        let values: Vec<_> = self
            .view
            .poll_states
            .iter()
            .map(|(&message, s)| {
                let t = Target { chat, message };
                (t, self.render_poll(t, s, self.poll_reserved(&s.display.id)))
            })
            .collect();
        for (target, poll) in values {
            self.message_poll(target, Some(poll));
        }
    }
    fn sync_poll_status(&mut self, id: &str) {
        let pending = self.poll_reserved(id);
        let chat = self.view.chat;
        let values: Vec<_> = self
            .view
            .poll_states
            .iter()
            .filter(|(_, s)| s.display.id == id)
            .map(|(&message, s)| {
                (
                    message,
                    self.render_poll(Target { chat, message }, s, pending),
                )
            })
            .collect();
        for (message, poll) in values {
            self.message_poll(Target { chat, message }, Some(poll));
        }
    }

    fn observe_poll_refresh(&mut self, t: Target, snapshot: &Snapshot) -> bool {
        let id = &snapshot.display.id;
        if self.polls.stops.frozen(id) {
            return true;
        }
        let visible = self.view.chat == t.chat && self.view.rows.contains_key(&t.message);
        match self.polls.pending.get_mut(id).map(|p| &mut p.stage) {
            Some(Stage::Wire | Stage::Unknown) => true,
            Some(Stage::Refresh {
                remaining,
                resolved,
                latest,
            }) => {
                if remaining.contains(&t) && !snapshot.transient {
                    latest.insert(t, snapshot.clone());
                } else if visible
                    && !snapshot.transient
                    && !snapshot.uncertain
                    && resolved.len() < MAX_REFRESH * 2
                {
                    resolved.insert(t);
                }
                !resolved.contains(&t)
            }
            _ => false,
        }
    }
    pub(super) fn note_offview_poll(&mut self, chat: i64, message: i64, content: &Value) {
        let t = Target { chat, message };
        if let Some(snapshot) = Snapshot::from_content(content) {
            self.cancel_changed_stop(t, Some(&snapshot), true);
            self.cancel_changed_queued_poll(t, Some(&snapshot), true);
            self.observe_poll_refresh(t, &snapshot);
        }
    }
    /// Search and raw history projections cannot submit votes. In-flight
    /// native transient snapshots also must not leak through search.
    pub(super) fn read_only_poll(&self, v: &Value) -> Option<Poll> {
        let mut snapshot = Snapshot::from_message(v)?;
        let vote_frozen = self
            .polls
            .pending
            .get(&snapshot.display.id)
            .is_some_and(|p| {
                matches!(
                    p.stage,
                    Stage::Wire | Stage::Unknown | Stage::Refresh { .. }
                )
            });
        let stop_frozen = self.polls.stops.frozen(&snapshot.display.id);
        if vote_frozen || stop_frozen {
            let chat = number(&v["chat_id"]);
            let message = number(&v["id"]);
            if self.view.chat == chat
                && let Some(old) = self
                    .view
                    .poll_states
                    .get(&message)
                    .filter(|s| s.display.id == snapshot.display.id)
            {
                let mut copy = old.clone();
                if self.polls.stops.unknown(&snapshot.display.id) {
                    copy.hide_uncertain("Telegram did not verify poll closure.");
                }
                let mut p = copy.render(false, true);
                p.revision = 0;
                return Some(p);
            }
            if stop_frozen {
                self.polls.stops.freeze_new_copy(&mut snapshot);
            } else {
                snapshot.hide_uncertain("Telegram is updating this vote.");
            }
        }
        self.polls.stops.apply_confirmed(&mut snapshot);
        Some(snapshot.render(false, self.poll_reserved(&snapshot.display.id)))
    }
    pub(super) fn committed_view_poll(&self, chat: i64, message: i64) -> Option<Poll> {
        let s = self.view.poll_states.get(&message)?;
        Some(self.render_poll(
            Target { chat, message },
            s,
            self.poll_reserved(&s.display.id),
        ))
    }

    /// A new native snapshot before the request leaves our queue is evidence
    /// about the reviewed poll, not a projection of our own pending vote.
    fn cancel_changed_queued_poll(
        &mut self,
        t: Target,
        snapshot: Option<&Snapshot>,
        live_update: bool,
    ) {
        let invalid: HashSet<_> = self
            .polls
            .pending
            .values()
            .filter_map(|p| {
                let changed = if p.vote.target == t {
                    !snapshot
                        .is_some_and(|s| s.identity == p.review && !s.transient && !s.uncertain)
                } else {
                    // Copies share poll options and the account's choice, but
                    // their surrounding message and vote restriction can differ.
                    live_update
                        && snapshot.is_some_and(|s| {
                            s.display.id == p.vote.id
                                && (!s.identity.same_poll_definition(&p.review)
                                    || s.transient
                                    || s.uncertain)
                        })
                };
                (matches!(p.stage, Stage::Wire) && changed).then_some(p.vote.token)
            })
            .collect();
        self.cancel_queued_polls(|v| invalid.contains(&v.token),
            "The question, answers, choice or voting permission changed before submission; review again.");
    }

    /// Authoritative message stream can be temporarily pending inside TDLib.
    /// Never install that stream as committed while our setPollAnswer is live.
    pub(super) fn install_message_poll(
        &mut self,
        chat: i64,
        message: i64,
        snapshot: Option<Snapshot>,
        live_update: bool,
    ) -> Option<Poll> {
        let t = Target { chat, message };
        self.cancel_changed_stop(t, snapshot.as_ref(), live_update);
        self.cancel_changed_queued_poll(t, snapshot.as_ref(), live_update);
        let Some(mut snapshot) = snapshot else {
            if self.view.chat == chat {
                self.view.poll_states.remove(&message);
            }
            return None;
        };
        let id = snapshot.display.id.clone();
        let frozen = if self.polls.stops.frozen(&id) {
            true
        } else if live_update {
            self.observe_poll_refresh(t, &snapshot)
        } else {
            match self.polls.pending.get(&id).map(|p| &p.stage) {
                Some(Stage::Wire | Stage::Unknown) => true,
                Some(Stage::Refresh { resolved, .. }) => !resolved.contains(&t),
                _ => false,
            }
        };
        if self.view.chat != chat {
            return None;
        }
        if frozen {
            if let Some(old) = self
                .view
                .poll_states
                .get(&message)
                .filter(|s| s.display.id == id)
            {
                return Some(self.render_poll(t, old, true));
            }
            if self.polls.stops.frozen(&id) {
                self.polls.stops.freeze_new_copy(&mut snapshot);
            } else {
                snapshot.hide_uncertain("Telegram is updating this vote.");
            }
        }
        Some(self.install_committed_poll(t, snapshot))
    }
    pub(super) fn submit_poll_vote(
        &mut self,
        chat: i64,
        message: i64,
        id: String,
        revision: u64,
        selected: Vec<String>,
    ) {
        self.next += 1;
        let v = Vote {
            token: self.next,
            target: Target { chat, message },
            id,
            revision,
            generation: self.view.generation,
            selected,
        };
        let result = (|| {
            if !self.poll_current(&v) {
                return Err("The reviewed poll or conversation changed.");
            }
            if self.poll_reserved(&v.id) || self.polls.pending.len() >= 8 {
                return Err("This poll is already awaiting Telegram's vote state.");
            }
            let s = self
                .view
                .poll_states
                .get(&message)
                .ok_or("Poll is unavailable.")?;
            s.positions(&v.selected, self.poll_scope(v.target))?;
            Ok(s.identity.clone())
        })();
        match result {
            Ok(review) => {
                self.cancel_stop_preview(&v.id);
                self.polls.pending.insert(
                    v.id.clone(),
                    Pending {
                        vote: v.clone(),
                        stage: Stage::Check,
                        review,
                    },
                );
                self.sync_poll_status(&v.id);
                self.request(
                    Request::PollCheck(v.clone()),
                    json!({"@type":"getMessage","chat_id":chat,"message_id":message}),
                );
            }
            Err(reason) => self.poll_result(&v, Err(reason.into())),
        }
    }
    fn check_matches(&self, v: &Vote) -> bool {
        self.polls
            .pending
            .get(&v.id)
            .is_some_and(|p| p.vote.token == v.token && matches!(p.stage, Stage::Check))
    }
    fn reject_check(&mut self, v: Vote, reason: impl Into<String>) {
        if self.check_matches(&v) {
            self.polls.pending.remove(&v.id);
        }
        self.sync_poll_status(&v.id);
        self.poll_result(&v, Err(reason.into()));
    }
    pub(super) fn poll_check(&mut self, v: Vote, raw: &Value) {
        if !self.check_matches(&v) {
            return;
        }
        if !self.poll_current(&v) {
            return self.reject_check(v, "The selected poll changed.");
        }
        if kind(raw) == "error" {
            return self.reject_check(v, error(raw));
        }
        if kind(raw) != "message"
            || number(&raw["chat_id"]) != v.target.chat
            || number(&raw["id"]) != v.target.message
        {
            return self.reject_check(v, "Telegram did not return the reviewed poll message.");
        }
        if !raw.get("topic_id").is_some_and(Value::is_null) {
            if let Some(context) = self.view.contexts.get_mut(&v.target.message) {
                context.ordinary_topic = false;
            }
            return self.reject_check(v, "The poll is not in the ordinary chat scope.");
        }
        let fresh = Snapshot::from_message(raw);
        let Some(snapshot) = fresh else {
            return self.reject_check(v, "The poll is no longer available.");
        };
        if snapshot.display.id != v.id {
            let out =
                self.install_message_poll(v.target.chat, v.target.message, Some(snapshot), false);
            self.message_poll(v.target, out);
            return self.reject_check(v, "The message now contains a different poll.");
        }
        let review = &self.polls.pending[&v.id].review;
        let reviewed = snapshot.identity == *review && !snapshot.transient && !snapshot.uncertain;
        let positions = snapshot.positions(&v.selected, self.poll_scope(v.target));
        // This read preceded the vote RPC, so counts-only updates are actual.
        // Publish changed structural/choice permissions rather than sending an
        // out-of-date review.
        let out = self.install_committed_poll(v.target, snapshot);
        self.message_poll(v.target, Some(out));
        if !reviewed || !self.poll_current(&v) {
            return self.reject_check(
                v,
                "The question, answers, choice or voting permission changed; review again.",
            );
        }
        let positions = match positions {
            Ok(p) => p,
            Err(reason) => return self.reject_check(v, reason),
        };
        self.polls.pending.get_mut(&v.id).unwrap().stage = Stage::Wire;
        self.request(Request::PollSend(v.clone()),json!({"@type":"setPollAnswer","chat_id":v.target.chat,"message_id":v.target.message,"option_ids":positions}));
    }

    pub(super) fn poll_vote_reply(&mut self, v: Vote, raw: &Value) {
        if !self
            .polls
            .pending
            .get(&v.id)
            .is_some_and(|p| p.vote.token == v.token && matches!(p.stage, Stage::Wire))
        {
            return;
        }
        let result = match kind(raw) {
            "ok" => Ok(()),
            "error" => Err(error(raw)),
            _ => {
                // No definite native terminal response: an unvote can have
                // all pending flags false. Do not accept a possibly transient
                // refresh or permit another vote on this poll until close.
                self.polls.pending.get_mut(&v.id).unwrap().stage = Stage::Unknown;
                self.poll_result(
                    &v,
                    Err("Unexpected vote response; result unverified.".into()),
                );
                return;
            }
        };
        self.poll_result(&v, result);
        if self.auth != crate::AuthStage::Ready || self.account.signing_out() {
            // The requested vote already crossed the wire. Scope navigation
            // cannot discard its authoritative reconciliation, but session
            // closure forbids additional native work.
            self.finish_poll_refresh(&v);
            return;
        }
        // TDLib 1.8.66 removes pending_answers_ before resolving the RPC
        // promise. Refresh the original exact message and every currently
        // visible copy within a strict bound, including after a real error.
        let mut targets = vec![v.target];
        for (&message, s) in &self.view.poll_states {
            let t = Target {
                chat: self.view.chat,
                message,
            };
            if s.display.id == v.id && t != v.target && targets.len() < MAX_REFRESH {
                targets.push(t);
            }
        }
        self.polls.pending.get_mut(&v.id).unwrap().stage = Stage::Refresh {
            remaining: targets.iter().copied().collect(),
            resolved: HashSet::new(),
            latest: HashMap::new(),
        };
        for t in targets {
            self.request(
                Request::PollRefresh {
                    vote: v.clone(),
                    target: t,
                },
                json!({"@type":"getMessage","chat_id":t.chat,"message_id":t.message}),
            );
        }
    }
    pub(super) fn poll_refresh_reply(&mut self, v: Vote, t: Target, raw: &Value) {
        let Some(p) = self
            .polls
            .pending
            .get_mut(&v.id)
            .filter(|p| p.vote.token == v.token)
        else {
            return;
        };
        let Stage::Refresh {
            remaining,
            resolved,
            latest,
        } = &mut p.stage
        else {
            return;
        };
        if !remaining.remove(&t) {
            return;
        }
        if self.view.chat == t.chat
            && kind(raw) == "message"
            && number(&raw["chat_id"]) == t.chat
            && number(&raw["id"]) == t.message
            && !raw.get("topic_id").is_some_and(Value::is_null)
            && let Some(context) = self.view.contexts.get_mut(&t.message)
        {
            context.ordinary_topic = false;
        }
        let snapshot = latest.remove(&t).or_else(|| {
            if kind(raw) != "message"
                || number(&raw["chat_id"]) != t.chat
                || number(&raw["id"]) != t.message
            {
                return None;
            }
            Snapshot::from_message(raw)
                .filter(|s| s.display.id == v.id && !s.transient && !s.uncertain)
        });
        let done = remaining.is_empty();
        if let Some(snapshot) = snapshot {
            resolved.insert(t);
            if self.view.chat == t.chat
                && self.view.rows.contains_key(&t.message)
                && self
                    .view
                    .poll_states
                    .get(&t.message)
                    .is_some_and(|old| old.display.id == v.id)
            {
                let out = self.install_committed_poll(t, snapshot);
                self.message_poll(t, Some(out));
            }
        }
        if done {
            self.finish_poll_refresh(&v);
        }
    }
    fn finish_poll_refresh(&mut self, v: &Vote) {
        if !self
            .polls
            .pending
            .get(&v.id)
            .is_some_and(|p| p.vote.token == v.token)
        {
            return;
        }
        let p = self.polls.pending.remove(&v.id).unwrap();
        let resolved = match p.stage {
            Stage::Refresh { resolved, .. } => resolved,
            _ => HashSet::new(),
        };
        let tchat = self.view.chat;
        let uncertain: Vec<_> = self
            .view
            .poll_states
            .iter()
            .filter(|(message, s)| {
                s.display.id == v.id
                    && !resolved.contains(&Target {
                        chat: tchat,
                        message: **message,
                    })
            })
            .map(|(&message, s)| (message, s.clone()))
            .collect();
        for (message, mut snapshot) in uncertain {
            snapshot.hide_uncertain(
                "Poll state was not confirmed; wait for an update or reopen the conversation.",
            );
            let t = Target {
                chat: tchat,
                message,
            };
            let out = self.install_committed_poll(t, snapshot);
            self.message_poll(t, Some(out));
        }
        self.sync_poll_status(&v.id);
    }
    fn cancel_queued_polls(&mut self, matches: impl Fn(&Vote) -> bool, reason: &'static str) {
        for q in self.take_queued_requests(|q| matches!(q, Request::PollSend(v) if matches(v))) {
            if let Request::PollSend(v) = q {
                if self
                    .polls
                    .pending
                    .get(&v.id)
                    .is_some_and(|p| p.vote.token == v.token && matches!(p.stage, Stage::Wire))
                {
                    self.polls.pending.remove(&v.id);
                    self.sync_poll_status(&v.id);
                    self.poll_result(&v, Err(reason.into()));
                }
            }
        }
    }
    fn cancel_poll_checks(&mut self, matches: impl Fn(&Vote) -> bool, reason: &'static str) {
        let checking: Vec<_> = self
            .polls
            .pending
            .values()
            .filter(|p| matches!(p.stage, Stage::Check) && matches(&p.vote))
            .map(|p| p.vote.clone())
            .collect();
        for v in checking {
            self.reject_check(v, reason);
        }
        self.cancel_queued_polls(matches, reason);
    }
    pub(super) fn cancel_poll_preflight(&mut self, reason: &'static str) {
        self.cancel_poll_checks(|_| true, reason);
        self.cancel_stop_scope(
            "The conversation or authorization changed before poll stopping was submitted.",
        );
    }
    pub(super) fn recheck_poll_scope(&mut self) {
        let invalid: HashSet<_> = self
            .polls
            .pending
            .values()
            .filter(|p| !self.poll_current(&p.vote))
            .map(|p| p.vote.token)
            .collect();
        self.cancel_poll_checks(
            |v| invalid.contains(&v.token),
            "The voting scope changed before submission.",
        );
        self.recheck_stop_scope();
        self.sync_all_poll_status();
    }
    pub(super) fn cancel_poll_target(&mut self, chat: i64, message: i64) {
        self.cancel_poll_checks(
            |v| v.target == Target { chat, message },
            "The reviewed poll was removed before submission.",
        );
        self.cancel_stop_target(Target { chat, message });
    }
    pub(super) fn cancel_poll_stop_edit(&mut self, chat: i64, message: i64) {
        self.cancel_stop_target(Target { chat, message });
    }
    pub(super) fn cancel_poll_stop_scope(&mut self, reason: &'static str) {
        self.cancel_stop_scope(reason);
    }
    pub(super) fn finish_poll_session(&mut self) {
        self.cancel_poll_preflight("The session closed before the vote was submitted.");
        self.finish_stop_session();
        let pending: Vec<_> = self.polls.pending.drain().map(|(_, p)| p).collect();
        for p in pending {
            if matches!(p.stage, Stage::Check | Stage::Wire) {
                self.poll_result(
                    &p.vote,
                    Err("The session closed before Telegram acknowledged the vote.".into()),
                );
            }
        }
    }
}
