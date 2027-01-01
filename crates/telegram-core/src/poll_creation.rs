//! Explicit, scoped regular poll creation. A native review token binds the
//! selected chat, exact destination kind and option limit; only the user's
//! confirmation reserves delivery. Submitted polls own their native result
//! independently of text/attachment drafts and are never retried automatically.
use super::{Request, State, error, kind, number};
use crate::{
    Event, PollCreationLimits, PollCreationOutcome, PollDraft,
    access::{PollChatProof, PollTarget},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MAX_SENDS: usize = 4;
const MAX_EARLY: usize = 32;
const MAX_OPTIONS: usize = 128; // same bounded projection used by existing polls

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    chat: i64,
    generation: u64,
    token: u64,
    view_generation: u64,
    target: PollTarget,
}
enum Stage {
    Limits,
    Ready { max: usize },
    Confirm { max: usize, draft: PollDraft },
}
struct Review {
    key: Key,
    stage: Stage,
    chat_proof: Option<PollChatProof>,
}
enum Delivery {
    Wire {
        early: HashMap<i64, Result<(), String>>,
        early_uncertain: bool,
    },
    Pending {
        id: i64,
    },
    Unknown {
        id: Option<i64>,
    },
}
struct Submission {
    key: Key,
    max: usize,
    draft: PollDraft,
    delivery: Delivery,
}

#[derive(Default)]
pub(super) struct Creation {
    latest: u64,
    review: Option<Review>,
    sends: HashMap<i64, Submission>,
    option_epoch: u64,
    max_options: Option<usize>,
}

impl Creation {
    pub(super) fn switch_busy(&self) -> bool {
        !self.sends.is_empty() || self.review.is_some()
    }

    pub(super) fn export_scope_blocked(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.review.is_some() || self.sends.contains_key(&chat)
    }
}
fn valid_id(i: i64) -> bool {
    i != 0 && i.unsigned_abs() <= ((1u64 << 53) - 1)
}
fn option_limit(raw: &Value) -> Option<usize> {
    if kind(raw) != "optionValueInteger" {
        return None;
    }
    usize::try_from(
        raw["value"]
            .as_i64()
            .or_else(|| raw["value"].as_str()?.parse().ok())?,
    )
    .ok()
    .filter(|n| (1..=MAX_OPTIONS).contains(n))
}
fn checked_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= limit
        && !text.chars().any(char::is_control)
}
fn validate(d: &PollDraft, max: usize, anonymous_only: bool) -> Result<(), &'static str> {
    if !checked_text(&d.question, 255) {
        return Err(
            "Enter a question of 1–255 characters without surrounding whitespace or control characters.",
        );
    }
    if d.options.is_empty()
        || d.options.len() > max
        || d.options.iter().any(|t| !checked_text(t, 100))
    {
        return Err(
            "Enter the permitted number of nonempty options, each up to 100 characters without surrounding whitespace or control characters.",
        );
    }
    if anonymous_only && !d.is_anonymous {
        return Err("Channel polls must be anonymous.");
    }
    if let Some(quiz) = &d.quiz {
        if quiz.correct_option_ids.is_empty()
            || quiz
                .correct_option_ids
                .iter()
                .any(|i| *i >= d.options.len())
            || quiz.correct_option_ids.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(
                "Select one or more distinct correct answers in the reviewed option order.",
            );
        }
        let text = &quiz.explanation;
        if text.chars().count() > 200
            || text.chars().filter(|c| *c == '\n').count() > 2
            || text.trim() != text
            || text.chars().any(|c| c != '\n' && c.is_control())
        {
            return Err(
                "Quiz explanation must be at most 200 characters and two line breaks, without surrounding whitespace or other control characters.",
            );
        }
    }
    Ok(())
}
fn formatted(s: &str) -> Value {
    json!({"@type":"formattedText","text":s,"entities":[]})
}
fn request_body(k: Key, d: &PollDraft) -> Value {
    json!({
        "@type":"sendMessage","chat_id":k.chat,"topic_id":null,"reply_to":null,"reply_markup":null,
        "options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":false,
            "from_background":false,"protect_content":false,"allow_paid_broadcast":false,
            "paid_message_star_count":0,"update_order_of_installed_sticker_sets":false,
            "scheduling_state":null,"effect_id":"0","sending_id":k.token as i32,"only_preview":false},
        "input_message_content":{
            "@type":"inputMessagePoll","question":formatted(&d.question),
            "options":d.options.iter().map(|s|json!({"@type":"inputPollOption","text":formatted(s),"media":null})).collect::<Vec<_>>(),
            "description":null,"media":null,"is_anonymous":d.is_anonymous,
            "allows_multiple_answers":d.allows_multiple_answers,"allows_revoting":d.allows_revoting,
            "members_only":false,"country_codes":[],"shuffle_options":false,"hide_results_until_closes":false,
            "type":d.quiz.as_ref().map_or_else(
                ||json!({"@type":"inputPollTypeRegular","allow_adding_options":false}),
                |quiz|json!({"@type":"inputPollTypeQuiz","correct_option_ids":quiz.correct_option_ids,
                    "explanation":formatted(&quiz.explanation),"explanation_media":null})),
            "open_period":0,"close_date":0,"is_closed":false
        }
    })
}
fn exact_poll_message(k: Key, draft: &PollDraft, v: &Value) -> bool {
    let c = &v["content"];
    let p = &c["poll"];
    kind(v) == "message"
        && number(&v["chat_id"]) == k.chat
        && valid_id(number(&v["id"]))
        && v["is_outgoing"] == true
        && v.get("topic_id").is_some_and(Value::is_null)
        && kind(c) == "messagePoll"
        && kind(p) == "poll"
        // TDLib deliberately omits the correct positions and explanation
        // from a *local* pending quiz. Verify kind/options and the exact
        // native sending ID; never reconstruct answers from the draft.
        && kind(&p["type"]) == (if draft.quiz.is_some() {"pollTypeQuiz"} else {"pollTypeRegular"})
        && p["question"]["text"] == draft.question
        && p["is_anonymous"] == draft.is_anonymous
        && p["allows_multiple_answers"] == draft.allows_multiple_answers
        && p["allows_revoting"] == draft.allows_revoting
        && p["options"].as_array().is_some_and(|o| {
            o.len() == draft.options.len()
                && o.iter()
                    .zip(&draft.options)
                    .all(|(v, s)| v["text"]["text"] == *s)
        })
}

impl State {
    fn creation_current(&self, k: Key) -> bool {
        self.ready_for_actions()
            && self.view.chat == k.chat
            && self.view.generation == k.view_generation
            && self.access.poll_destination(k.chat) == Some(k.target)
    }
    fn creation_result(&mut self, key: Key, outcome: PollCreationOutcome) {
        self.events.push_back(Event::PollCreationResult {
            chat_id: key.chat,
            generation: key.generation,
            token: key.token,
            outcome,
        });
    }
    fn creation_ready(
        &mut self,
        chat: i64,
        generation: u64,
        result: Result<PollCreationLimits, String>,
    ) {
        self.events.push_back(Event::PollCreationReady {
            chat_id: chat,
            generation,
            result,
        });
    }
    pub(super) fn poll_creation_busy(&self, chat: i64) -> bool {
        self.poll_creation.sends.contains_key(&chat)
            || self
                .poll_creation
                .review
                .as_ref()
                .is_some_and(|r| r.key.chat == chat && matches!(r.stage, Stage::Confirm { .. }))
    }
    fn cancel_creation_review(&mut self, reason: &'static str) {
        if let Some(r) = self.poll_creation.review.take() {
            match r.stage {
                Stage::Limits => {
                    self.creation_ready(r.key.chat, r.key.generation, Err(reason.into()))
                }
                Stage::Confirm { .. } => {
                    self.creation_result(r.key, PollCreationOutcome::Rejected(reason.into()))
                }
                Stage::Ready { .. } => {}
            }
        }
    }
    // A constructed request is not dispatched until the transport drains
    // its exact @extra from State.requests. Revoke only that queued write;
    // a native in-flight delivery is owned by its original generation.
    fn cancel_queued_creations(&mut self, matches: impl Fn(&Key) -> bool, reason: &'static str) {
        for request in
            self.take_queued_requests(|q| matches!(q,Request::PollCreationSend(k) if matches(k)))
        {
            if let Request::PollCreationSend(key) = request
                && self
                    .poll_creation
                    .sends
                    .get(&key.chat)
                    .is_some_and(|s| s.key == key && matches!(s.delivery, Delivery::Wire { .. }))
            {
                self.poll_delivered(key, Err(reason.into()));
            }
        }
    }
    pub(super) fn cancel_poll_creation_scope(&mut self, reason: &'static str) {
        self.cancel_creation_review(reason);
        self.cancel_queued_creations(|_| true, reason);
    }
    pub(super) fn cancel_poll_creation(&mut self, chat: i64, generation: u64) {
        let reason = "Poll creation review was canceled before submission.";
        if self
            .poll_creation
            .review
            .as_ref()
            .is_some_and(|r| r.key.chat == chat && r.key.generation == generation)
        {
            self.cancel_creation_review(reason);
        }
        self.cancel_queued_creations(|k| k.chat == chat && k.generation == generation, reason);
    }
    pub(super) fn poll_creation_rights_changed(&mut self) {
        let reason = "The conversation or poll creation permission changed before submission.";
        if self
            .poll_creation
            .review
            .as_ref()
            .is_some_and(|r| !self.creation_current(r.key))
        {
            self.cancel_creation_review(reason);
        }
        let invalid: HashSet<_> = self
            .poll_creation
            .sends
            .values()
            .filter(|s| !self.creation_current(s.key))
            .map(|s| s.key.token)
            .collect();
        self.cancel_queued_creations(|k| invalid.contains(&k.token), reason);
    }
    pub(super) fn poll_creation_option_update(&mut self, value: &Value) {
        let reason = "Telegram's available poll option limit changed. Review again.";
        self.poll_creation.option_epoch = self.poll_creation.option_epoch.saturating_add(1);
        self.poll_creation.max_options = option_limit(value);
        if self.poll_creation.review.as_ref().is_some_and(|r|
            matches!(r.stage,Stage::Confirm{max,..} if Some(max)!=self.poll_creation.max_options)) {
            self.cancel_creation_review(reason);
        }
        let invalid: HashSet<_> = self
            .poll_creation
            .sends
            .values()
            .filter(|s| Some(s.max) != self.poll_creation.max_options)
            .map(|s| s.key.token)
            .collect();
        self.cancel_queued_creations(|k| invalid.contains(&k.token), reason);
    }
    fn poll_send_is_queued(&self, key: Key) -> bool {
        self.requests.iter().any(|request| {
            request["@extra"]
                .as_str()
                .and_then(|tag| tag.parse::<u64>().ok())
                .and_then(|tag| self.pending.get(&tag))
                .is_some_and(|q| matches!(q,Request::PollCreationSend(k) if *k==key))
        })
    }
    pub(super) fn request_poll_creation(&mut self, chat: i64, generation: u64) {
        if self
            .poll_creation
            .review
            .as_ref()
            .is_some_and(|r| r.key.chat == chat && r.key.generation == generation)
        {
            return;
        }
        if generation == 0 || generation <= self.poll_creation.latest {
            self.creation_ready(chat, generation, Err("This poll review is stale.".into()));
            return;
        }
        if !self.ready_for_actions()
            || self.view.chat != chat
            || !valid_id(chat)
            || self.send_busy(chat)
            || self.poll_creation.sends.len() >= MAX_SENDS
        {
            self.creation_ready(
                chat,
                generation,
                Err("Poll creation is unavailable or another message awaits confirmation.".into()),
            );
            return;
        }
        let Some(target) = self.access.poll_destination(chat) else {
            self.creation_ready(
                chat,
                generation,
                Err("Poll sending permission is unavailable or unverified here.".into()),
            );
            return;
        };
        self.poll_creation.latest = generation;
        self.cancel_creation_review("A newer poll creation review was opened.");
        self.next += 1;
        if self.next > i32::MAX as u64 {
            self.creation_ready(
                chat,
                generation,
                Err("Reconnect before creating another poll.".into()),
            );
            return;
        }
        let key = Key {
            chat,
            generation,
            token: self.next,
            view_generation: self.view.generation,
            target,
        };
        self.poll_creation.review = Some(Review {
            key,
            stage: Stage::Limits,
            chat_proof: None,
        });
        self.request_poll_limit(key);
    }
    fn request_poll_limit(&mut self, key: Key) {
        self.request(
            Request::PollCreationLimit {
                key,
                epoch: self.poll_creation.option_epoch,
            },
            json!({"@type":"getOption","name":"poll_answer_count_max"}),
        );
    }
    fn review_matches(&self, key: Key) -> bool {
        self.poll_creation
            .review
            .as_ref()
            .is_some_and(|r| r.key == key)
    }
    fn reject_review(&mut self, key: Key, reason: impl Into<String>) {
        if !self.review_matches(key) {
            return;
        }
        let reason = reason.into();
        let review = self.poll_creation.review.take().unwrap();
        if matches!(review.stage, Stage::Limits) {
            self.creation_ready(key.chat, key.generation, Err(reason));
        } else {
            self.creation_result(key, PollCreationOutcome::Rejected(reason));
        }
    }
    pub(super) fn poll_creation_limit(&mut self, key: Key, epoch: u64, v: &Value) {
        if !self.review_matches(key) {
            return;
        }
        if !self.creation_current(key) {
            return self
                .reject_review(key, "The conversation or poll creation permission changed.");
        }
        // An update received after this request is newer than its response.
        if self.poll_creation.option_epoch == epoch {
            self.poll_creation.max_options = option_limit(v);
        }
        let Some(max) = self.poll_creation.max_options else {
            return self.reject_review(
                key,
                "Telegram's option limit is unavailable or unsupported.",
            );
        };
        match &self.poll_creation.review.as_ref().unwrap().stage {
            Stage::Limits => {
                self.poll_creation.review.as_mut().unwrap().stage = Stage::Ready { max };
                self.creation_ready(
                    key.chat,
                    key.generation,
                    Ok(PollCreationLimits {
                        token: key.token,
                        max_options: max,
                        anonymous_only: key.target.anonymous_only(),
                    }),
                );
            }
            Stage::Confirm {
                max: reviewed,
                draft,
            } => {
                if *reviewed != max || validate(draft, max, key.target.anonymous_only()).is_err() {
                    return self.reject_review(
                        key,
                        "The reviewed poll or option limit changed. Review it again.",
                    );
                }
                self.request(
                    Request::PollCreationChat(key),
                    json!({"@type":"getChat","chat_id":key.chat}),
                );
            }
            Stage::Ready { .. } => {}
        }
    }
    pub(super) fn create_poll(&mut self, chat: i64, generation: u64, token: u64, draft: PollDraft) {
        // Repeated click for an already submitted or checking token is not
        // a terminal rejection of the original pending request.
        if self
            .poll_creation
            .sends
            .get(&chat)
            .is_some_and(|s| s.key.generation == generation && s.key.token == token)
            || self.poll_creation.review.as_ref().is_some_and(|r| {
                r.key.chat == chat
                    && r.key.generation == generation
                    && r.key.token == token
                    && matches!(r.stage, Stage::Confirm { .. })
            })
        {
            return;
        }
        let Some((key, max)) = self.poll_creation.review.as_ref().and_then(|r| {
            if r.key.chat != chat || r.key.generation != generation || r.key.token != token {
                return None;
            }
            if let Stage::Ready { max } = r.stage {
                Some((r.key, max))
            } else {
                None
            }
        }) else {
            self.events.push_back(Event::PollCreationResult {
                chat_id: chat,
                generation,
                token,
                outcome: PollCreationOutcome::Rejected("This poll review is stale.".into()),
            });
            return;
        };
        if !self.creation_current(key)
            || self.send_busy(chat)
            || self.poll_creation.sends.len() >= MAX_SENDS
        {
            return self.reject_review(key, "Poll creation is no longer available; review again.");
        }
        if self.poll_creation.max_options != Some(max) {
            return self.reject_review(key, "Telegram's poll option limit changed; review again.");
        }
        if let Err(reason) = validate(&draft, max, key.target.anonymous_only()) {
            return self.reject_review(key, reason);
        }
        self.poll_creation.review.as_mut().unwrap().stage = Stage::Confirm { max, draft };
        self.request_poll_limit(key);
    }
    fn checking(&self, key: Key) -> bool {
        self.review_matches(key) && self.poll_creation.review.as_ref().is_some_and(|r|matches!(r.stage,Stage::Confirm{max,..} if Some(max)==self.poll_creation.max_options)) &&
            self.creation_current(key)
    }
    pub(super) fn poll_creation_chat(&mut self, key: Key, v: &Value) {
        if !self.review_matches(key) {
            return;
        }
        if !self.checking(key) {
            return self.reject_review(
                key,
                "Telegram did not verify the reviewed poll destination.",
            );
        }
        let Some(proof) = self.access.poll_fresh_chat(key.chat, key.target, v) else {
            return self.reject_review(
                key,
                "Telegram did not verify the reviewed poll destination.",
            );
        };
        self.poll_creation.review.as_mut().unwrap().chat_proof = Some(proof);
        match key.target {
            PollTarget::Saved(_) => self.send_reviewed_poll(key),
            PollTarget::Bot(user) => self.request(
                Request::PollCreationTarget(key),
                json!({"@type":"getUser","user_id":user}),
            ),
            PollTarget::Basic(i) => self.request(
                Request::PollCreationTarget(key),
                json!({"@type":"getBasicGroup","basic_group_id":i}),
            ),
            PollTarget::Super { id, .. } => self.request(
                Request::PollCreationTarget(key),
                json!({"@type":"getSupergroup","supergroup_id":id}),
            ),
        }
    }
    pub(super) fn poll_creation_target(&mut self, key: Key, v: &Value) {
        if !self.review_matches(key) {
            return;
        }
        if !self.checking(key) {
            return self.reject_review(key, "The poll destination or option limit changed.");
        }
        if let PollTarget::Bot(user) = key.target {
            if !self.access.poll_fresh_bot(user, v) {
                return self.reject_review(
                    key,
                    "Telegram did not verify an ordinary private bot destination.",
                );
            }
            self.request(
                Request::PollCreationPrivate(key),
                json!({"@type":"canSendMessageToUser","user_id":user,"only_local":false}),
            );
        } else if self
            .poll_creation
            .review
            .as_ref()
            .and_then(|r| r.chat_proof.as_ref())
            .is_some_and(|proof| self.access.poll_fresh_group(key.chat, key.target, v, proof))
        {
            self.send_reviewed_poll(key);
        } else {
            self.reject_review(
                key,
                "Telegram did not verify the group's poll sending permission.",
            );
        }
    }
    pub(super) fn poll_creation_private(&mut self, key: Key, v: &Value) {
        if !self.review_matches(key) {
            return;
        }
        if self.checking(key)
            && let PollTarget::Bot(user) = key.target
        {
            self.access.private_verdict(user, v);
            self.video_rights_changed();
            self.album_rights_changed();
            self.chats_dirty = true;
            if kind(v) == "canSendMessageToUserResultOk" {
                return self.send_reviewed_poll(key);
            }
        }
        self.reject_review(
            key,
            "Telegram did not verify that this bot allows free messages.",
        );
    }
    fn send_reviewed_poll(&mut self, key: Key) {
        if !self.checking(key) || self.poll_creation.sends.contains_key(&key.chat) {
            return self.reject_review(key, "The reviewed poll or its destination changed.");
        }
        let review = self.poll_creation.review.take().unwrap();
        let Stage::Confirm { draft, max } = review.stage else {
            return;
        };
        let request = request_body(key, &draft);
        self.poll_creation.sends.insert(
            key.chat,
            Submission {
                key,
                max,
                draft,
                delivery: Delivery::Wire {
                    early: HashMap::new(),
                    early_uncertain: false,
                },
            },
        );
        self.request(Request::PollCreationSend(key), request);
    }
    fn poll_unknown(&mut self, key: Key, id: Option<i64>, reason: &str) {
        if let Some(s) = self
            .poll_creation
            .sends
            .get_mut(&key.chat)
            .filter(|s| s.key == key)
        {
            if matches!(s.delivery, Delivery::Unknown { .. }) {
                return;
            }
            s.delivery = Delivery::Unknown { id };
            self.creation_result(key, PollCreationOutcome::Unverified(reason.into()));
        }
    }
    fn poll_delivered(&mut self, key: Key, result: Result<(), String>) {
        if self
            .poll_creation
            .sends
            .get(&key.chat)
            .is_some_and(|s| s.key == key)
        {
            self.poll_creation.sends.remove(&key.chat);
            self.creation_result(
                key,
                match result {
                    Ok(()) => PollCreationOutcome::Sent,
                    Err(e) => PollCreationOutcome::Rejected(e),
                },
            );
        }
    }
    pub(super) fn poll_creation_sent(&mut self, key: Key, v: &Value) {
        let Some(s) = self
            .poll_creation
            .sends
            .get_mut(&key.chat)
            .filter(|s| s.key == key)
        else {
            return;
        };
        let Delivery::Wire {
            early,
            early_uncertain,
        } = &mut s.delivery
        else {
            return;
        };
        if kind(v) == "error" {
            return self.poll_delivered(key, Err(error(v)));
        }
        if !exact_poll_message(key, &s.draft, v) {
            return self.poll_unknown(
                key,
                None,
                "Unexpected poll send response; delivery is unverified. Do not resend.",
            );
        }
        let id = number(&v["id"]);
        let state = &v["sending_state"];
        match kind(state) {
            "messageSendingStatePending" if number(&state["sending_id"]) == key.token as i64 => {}
            "messageSendingStateFailed" if kind(&state["error"]) == "error" => {
                return self.poll_delivered(key, Err(error(&state["error"])));
            }
            // No native terminal update yet. Never treat a generic null
            // state or an unrelated sending ID as proof of ownership.
            _ => {
                return self.poll_unknown(
                    key,
                    None,
                    "Unexpected poll delivery state; delivery is unverified. Do not resend.",
                );
            }
        }
        if *early_uncertain {
            self.poll_unknown(key,Some(id),"Early poll delivery events were inconsistent or incomplete. Wait for Telegram's exact result.");
        } else if let Some(result) = early.remove(&id) {
            self.poll_delivered(key, result);
        } else {
            s.delivery = Delivery::Pending { id };
        }
    }
    /// Called on actual native terminal updates, before generic send/forward
    /// routing. The per-chat reservation and exact old native ID isolate the
    /// poll draft from text, attachments and unrelated outgoing messages.
    pub(super) fn poll_creation_delivery(
        &mut self,
        chat: i64,
        old: i64,
        m: &Value,
        outcome: Result<(), String>,
        terminal_verified: bool,
    ) -> bool {
        let Some(key) = self.poll_creation.sends.get(&chat).map(|s| s.key) else {
            return false;
        };
        // An unrelated update can arrive during the same native receive
        // burst in which the final preflight enqueued sendMessage. It
        // cannot be proof of delivery before the transport has sent it.
        if self.poll_send_is_queued(key) {
            return false;
        }
        let s = self.poll_creation.sends.get_mut(&chat).unwrap();
        if !valid_id(old)
            || !valid_id(number(&m["id"]))
            || kind(m) != "message"
            || m["is_outgoing"] != true
            || number(&m["chat_id"]) != chat
            || kind(&m["content"]) != "messagePoll"
        {
            return false;
        }
        if !terminal_verified || !m.get("topic_id").is_some_and(Value::is_null) {
            if matches!(s.delivery,Delivery::Pending{id} if id==old) {
                self.poll_unknown(key,Some(old),"Telegram returned an inconsistent poll terminal update. Delivery is unverified.");
                return true;
            }
            return false;
        }
        match &mut s.delivery {
            Delivery::Wire {
                early,
                early_uncertain,
            } => {
                if let Some(previous) = early.get(&old) {
                    if previous != &outcome {
                        *early_uncertain = true;
                        early.remove(&old);
                    }
                } else if early.len() < MAX_EARLY {
                    early.insert(old, outcome);
                } else {
                    *early_uncertain = true;
                }
                true
            }
            Delivery::Pending { id } | Delivery::Unknown { id: Some(id) } if *id == old => {
                self.poll_delivered(key, outcome);
                true
            }
            _ => false,
        }
    }
    pub(super) fn poll_creation_deleted(&mut self, chat: i64, id: i64) {
        if let Some(s) = self.poll_creation.sends.get(&chat)
            && matches!(s.delivery,Delivery::Pending{id:known} if known==id)
        {
            self.poll_unknown(
                s.key,
                Some(id),
                "Telegram removed the pending poll without confirming delivery. Do not resend.",
            );
        }
    }
    pub(super) fn finish_poll_creation_session(&mut self) {
        self.cancel_poll_creation_scope("The authorization session closed before poll creation.");
        let submissions: Vec<_> = self
            .poll_creation
            .sends
            .drain()
            .map(|(_, s)| s.key)
            .collect();
        for key in submissions {
            self.creation_result(
                key,
                PollCreationOutcome::Unverified(
                    "The session closed before Telegram confirmed poll delivery.".into(),
                ),
            );
        }
        self.poll_creation = Creation::default();
    }
}
