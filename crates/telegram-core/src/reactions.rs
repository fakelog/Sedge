//! Standard emoji reactions, with exact native ownership and permission
//! checks. This client never sends a paid/custom reaction or a Saved Messages tag.
use super::{Request, State, error, kind, number};
use crate::{EmojiReaction, Event, ReactionChoice, ReactionOperation};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
};

const MAX_REACTIONS: usize = 128;
const MAX_INT53: u64 = (1 << 53) - 1;
fn valid_id(i: i64) -> bool {
    i != 0 && i.unsigned_abs() <= MAX_INT53
}
fn standard_emoji(v: &Value) -> Option<&str> {
    if kind(v) != "reactionTypeEmoji" {
        return None;
    }
    v["emoji"].as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.chars().count() <= 16
            && !s.chars().any(|c| c.is_control() || c.is_whitespace())
    })
}
pub(super) fn ordinary_content(v: &Value) -> bool {
    matches!(
        kind(v),
        "messageText"
            | "messagePhoto"
            | "messageVideo"
            | "messageDocument"
            | "messageAudio"
            | "messageVoiceNote"
            | "messageVideoNote"
            | "messageAnimation"
            | "messageSticker"
            | "messagePoll"
            | "messageContact"
            | "messageLocation"
            | "messageVenue"
            | "messageDice"
            | "messageStory"
    )
}
pub(super) fn eligible_message(v: &Value) -> bool {
    kind(v) == "message"
        && ordinary_content(&v["content"])
        && v["sending_state"].is_null()
        && crate::media::unavailable_message_reason(v).is_none()
        && v["is_paid_star_suggested_post"] != true
        && v["is_paid_gram_suggested_post"] != true
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReactionSnapshot {
    pub(super) visible: Vec<EmojiReaction>,
    own_count: usize,
}
impl ReactionSnapshot {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        if !eligible_message(v) {
            return None;
        }
        Self::from_interaction(v.get("interaction_info")?)
    }
    pub(super) fn from_interaction(v: &Value) -> Option<Self> {
        let empty = Self {
            visible: vec![],
            own_count: 0,
        };
        // Native docs: interaction_info/reactions can be null if there are none.
        // The exact native boundary canonicalizes documented omitted nullable
        // pointers. Unknown/malformed objects and tags are not inferred empty.
        if v.is_null() {
            return Some(empty);
        }
        if kind(v) != "messageInteractionInfo" {
            return None;
        }
        let r = v.get("reactions")?;
        if r.is_null() {
            return Some(empty);
        }
        if kind(r) != "messageReactions" || r["are_tags"] != false {
            return None;
        }
        let items = r["reactions"].as_array()?.as_slice();
        if items.len() > MAX_REACTIONS {
            return None;
        }
        let mut result = empty;
        let mut unique = HashSet::new();
        for item in items {
            if kind(item) != "messageReaction" {
                return None;
            }
            let chosen = item["is_chosen"].as_bool()?;
            let count = item["total_count"]
                .as_u64()
                .filter(|n| (1..=i32::MAX as u64).contains(n))? as u32;
            let t = &item["type"];
            let identity = match kind(t) {
                "reactionTypeEmoji" => {
                    let emoji = standard_emoji(t)?;
                    result.visible.push(EmojiReaction {
                        emoji: emoji.into(),
                        total_count: count,
                        is_chosen: chosen,
                    });
                    format!("emoji:{emoji}")
                }
                "reactionTypeCustomEmoji" => {
                    let id = t["custom_emoji_id"]
                        .as_str()
                        .and_then(|s| s.parse::<i64>().ok())
                        .or_else(|| t["custom_emoji_id"].as_i64())
                        .filter(|id| *id != 0)?;
                    format!("custom:{id}")
                }
                "reactionTypePaid" => "paid".into(),
                _ => return None,
            };
            if !unique.insert(identity) {
                return None;
            }
            if chosen {
                result.own_count += 1;
            }
        }
        Some(result)
    }
    fn chosen(&self, emoji: &str) -> bool {
        self.visible.iter().any(|r| r.emoji == emoji && r.is_chosen)
    }
    fn removable(&self) -> bool {
        self.visible.iter().any(|r| r.is_chosen)
    }
}

/// Keep only actual non-premium additions, and exact own standard removals.
/// Do not add when any reaction is already chosen: TDLib may enforce a limit by
/// replacing another chosen reaction; changing one requires an explicit remove.
fn catalog(v: &Value, snapshot: &ReactionSnapshot, can_add: bool) -> Option<Vec<ReactionChoice>> {
    if kind(v) != "availableReactions" {
        return None;
    }
    if v["are_tags"].as_bool()? {
        return Some(vec![]);
    }
    let mut result: Vec<_> = snapshot
        .visible
        .iter()
        .filter(|r| r.is_chosen)
        .map(|r| ReactionChoice {
            emoji: r.emoji.clone(),
            operation: ReactionOperation::Remove,
        })
        .collect();
    if !can_add || snapshot.own_count != 0 || !v.get("unavailability_reason")?.is_null() {
        return Some(result);
    }
    let mut seen = HashSet::new();
    for key in ["top_reactions", "recent_reactions", "popular_reactions"] {
        let items = v[key].as_array()?;
        if items.len() > MAX_REACTIONS {
            return None;
        }
        for item in items {
            if kind(item) != "availableReaction" {
                return None;
            }
            if item["needs_premium"] != false {
                continue;
            }
            if let Some(emoji) = standard_emoji(&item["type"]) {
                if seen.insert(emoji) {
                    if result.len() >= MAX_REACTIONS {
                        return None;
                    }
                    result.push(ReactionChoice {
                        emoji: emoji.into(),
                        operation: ReactionOperation::Add,
                    });
                }
            }
        }
    }
    Some(result)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Target {
    chat: i64,
    message: i64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    MessagePick,
    CatalogPick,
    Ready,
    MessageSet,
    CatalogSet,
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Stamp {
    edit: i64,
    kind: String,
    shown: String,
    formatted: Value,
    media: Option<(crate::media::MediaKind, i32, bool)>,
}
struct Bounded(usize);
impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|n| *n <= 131072)
            .ok_or_else(|| io::Error::other("reaction source is too large"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Stamp {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        eligible_message(v).then_some(())?;
        let media = crate::media::MediaAttachment::from_message(v);
        Self::from_content(&v["content"], v["edit_date"].as_i64()?, media.as_ref())
    }
    fn from_content(
        c: &Value,
        edit: i64,
        media: Option<&crate::media::MediaAttachment>,
    ) -> Option<Self> {
        if !ordinary_content(c) || edit < 0 {
            return None;
        }
        let media = Self::media_identity(media);
        if matches!(
            kind(c),
            "messagePhoto"
                | "messageVideo"
                | "messageDocument"
                | "messageAudio"
                | "messageVoiceNote"
                | "messageVideoNote"
                | "messageAnimation"
                | "messageSticker"
        ) && media.is_none()
        {
            return None;
        }
        let (shown, _) = super::content(c);
        let formatted = if kind(c) == "messageText" {
            &c["text"]
        } else {
            &c["caption"]
        };
        // A bounded exact formattedText object, including unsupported/raw
        // entities, is kept only inside the actor. It is not an unmasked UI
        // preview. Match both the original source identity and rendered state.
        if shown.len() > 16384 || serde_json::to_writer(Bounded(0), formatted).is_err() {
            return None;
        }
        Some(Self {
            edit,
            kind: kind(c).into(),
            shown,
            formatted: formatted.clone(),
            media,
        })
    }
    fn media_identity(
        media: Option<&crate::media::MediaAttachment>,
    ) -> Option<(crate::media::MediaKind, i32, bool)> {
        media.map(|m| (m.kind, m.file().id, m.spoiler))
    }
    pub(super) fn with_content(
        self,
        c: &Value,
        media: Option<&crate::media::MediaAttachment>,
    ) -> Option<Self> {
        Self::from_content(c, self.edit, media)
    }
    pub(super) fn with_edit_date(mut self, edit: i64) -> Option<Self> {
        if edit < 0 {
            return None;
        }
        self.edit = edit;
        Some(self)
    }
    fn matches_visible(&self, m: &crate::Message) -> bool {
        self.shown == m.text
            && self.media == Self::media_identity(m.media.as_ref())
            && if self.kind == "messageText" {
                m.is_text && crate::formatting::parse(&self.formatted) == m.formatting
            } else {
                !m.is_text
            }
    }
}

struct Plan {
    token: u64,
    target: Target,
    generation: u64,
    step: Step,
    serial: u64,
    stamp: Option<Stamp>,
    snapshot: Option<ReactionSnapshot>,
    choices: Vec<ReactionChoice>,
    desired: Option<ReactionChoice>,
}
#[derive(Clone)]
pub(super) struct Mutation {
    token: u64,
    target: Target,
    choice: ReactionChoice,
}
struct Pending {
    mutation: Mutation,
    answered: bool,
    observed: bool,
    revision: u64,
    deleted: bool,
}
#[derive(Default)]
pub(super) struct Reactions {
    active: Option<Plan>,
    pending: HashMap<Target, Pending>,
}
impl Reactions {
    pub(super) fn switch_busy(&self) -> bool {
        self.active.is_some() || !self.pending.is_empty()
    }

    pub(super) fn export_scope_blocked(&self) -> bool {
        self.active.is_some()
    }
}
impl State {
    pub(super) fn can_open_reactions(&self, chat: i64, message: i64) -> bool {
        self.ready_for_actions()
            && !self.text_edit.busy(chat)
            && self.view.chat == chat
            && valid_id(chat)
            && message > 0
            && valid_id(message)
            && self.view.rows.contains_key(&message)
            && self.access.reaction_scope(chat)
            && self.view.contexts.get(&message).is_some_and(|c| {
                c.reaction_candidate
                    && c.reaction_identity.is_some()
                    && (self.access.can_add_reaction(chat)
                        || c.reactions.as_ref().is_some_and(|r| r.removable()))
            })
    }
    fn reaction_target_current(&self, p: &Plan) -> bool {
        self.view.generation == p.generation
            && self.can_open_reactions(p.target.chat, p.target.message)
    }
    fn reaction_result(
        &mut self,
        token: u64,
        t: Target,
        emoji: Option<String>,
        result: Result<(), String>,
    ) {
        self.events.push_back(Event::ReactionResult {
            token,
            chat_id: t.chat,
            message_id: t.message,
            emoji,
            result,
        });
    }
    fn reaction_rejected(&mut self, p: Plan, reason: impl Into<String>) {
        self.reaction_result(
            p.token,
            p.target,
            p.desired.map(|c| c.emoji),
            Err(reason.into()),
        )
    }
    pub(super) fn cancel_active_reactions(&mut self, reason: &'static str) {
        if let Some(p) = self.reactions.active.take() {
            self.reaction_rejected(p, reason)
        }
    }
    fn cancel_queued_reactions(
        &mut self,
        matches: impl Fn(&Mutation) -> bool,
        reason: &'static str,
    ) {
        for q in
            self.take_queued_requests(|q| matches!(q, Request::ReactionMutation(m) if matches(m)))
        {
            if let Request::ReactionMutation(m) = q {
                if self
                    .reactions
                    .pending
                    .get(&m.target)
                    .is_some_and(|p| p.mutation.token == m.token)
                {
                    self.reactions.pending.remove(&m.target);
                    self.reaction_result(
                        m.token,
                        m.target,
                        Some(m.choice.emoji),
                        Err(reason.into()),
                    );
                }
            }
        }
    }
    pub(super) fn cancel_reaction_scope(&mut self, reason: &'static str) {
        self.cancel_active_reactions(reason);
        self.cancel_queued_reactions(|_| true, reason);
    }
    pub(super) fn invalidate_reaction_picker(&mut self, chat: Option<i64>, message: Option<i64>) {
        let reason = "Reaction choices changed; open the picker again.";
        if self.reactions.active.as_ref().is_some_and(|p| {
            chat.is_none_or(|c| c == p.target.chat) && message.is_none_or(|m| m == p.target.message)
        }) {
            self.cancel_active_reactions(reason);
        }
        self.cancel_queued_reactions(
            |m| {
                chat.is_none_or(|c| c == m.target.chat)
                    && message.is_none_or(|id| id == m.target.message)
            },
            reason,
        );
    }
    fn take_reaction_plan(&mut self, token: u64) -> Option<Plan> {
        if self
            .reactions
            .active
            .as_ref()
            .is_some_and(|p| p.token == token)
        {
            self.reactions.active.take()
        } else {
            None
        }
    }
    pub(super) fn cancel_reactions(&mut self, token: u64) {
        if let Some(p) = self.take_reaction_plan(token) {
            self.reaction_rejected(p, "Reaction selection cancelled.")
        }
        self.cancel_queued_reactions(
            |m| m.token == token,
            "Reaction selection cancelled before submission.",
        );
    }
    fn reaction_check(&mut self, mut p: Plan, step: Step, request: Value) {
        p.step = step;
        p.serial = self.next + 1;
        self.request(
            Request::ReactionCheck {
                token: p.token,
                serial: p.serial,
                step,
            },
            request,
        );
        self.reactions.active = Some(p);
    }
    fn get_reaction_message(&mut self, p: Plan, step: Step) {
        let t = p.target;
        self.reaction_check(
            p,
            step,
            json!({"@type":"getMessage","chat_id":t.chat,"message_id":t.message}),
        )
    }
    fn get_reaction_catalog(&mut self, p: Plan, step: Step) {
        let t = p.target;
        self.reaction_check(p,step,json!({"@type":"getMessageAvailableReactions","chat_id":t.chat,"message_id":t.message,"row_size":8}))
    }
    pub(super) fn request_reactions(&mut self, chat: i64, message: i64) {
        self.cancel_active_reactions("A new reaction picker was opened.");
        self.next += 1;
        let token = self.next;
        let t = Target { chat, message };
        if !self.can_open_reactions(chat, message) || self.reactions.pending.contains_key(&t) {
            self.reaction_result(token,t,None,Err("This message is unavailable for reactions or still awaiting Telegram's reaction state.".into()));
            return;
        }
        let p = Plan {
            token,
            target: t,
            generation: self.view.generation,
            step: Step::MessagePick,
            serial: 0,
            stamp: None,
            snapshot: None,
            choices: vec![],
            desired: None,
        };
        self.get_reaction_message(p, Step::MessagePick);
    }
    pub(super) fn set_reaction(
        &mut self,
        token: u64,
        chat: i64,
        message: i64,
        emoji: String,
        operation: ReactionOperation,
    ) {
        let choice = ReactionChoice { emoji, operation };
        let target = Target { chat, message };
        let Some(mut p) = self.take_reaction_plan(token) else {
            self.reaction_result(
                token,
                target,
                Some(choice.emoji),
                Err("This reaction selection has expired.".into()),
            );
            return;
        };
        if p.target != target {
            self.reaction_result(
                token,
                target,
                Some(choice.emoji),
                Err("The selected chat or message changed.".into()),
            );
            return;
        }
        let current = self
            .view
            .contexts
            .get(&message)
            .and_then(|c| c.reactions.as_ref());
        if p.target != (Target { chat, message })
            || p.step != Step::Ready
            || !self.reaction_target_current(&p)
            || self.reactions.pending.contains_key(&p.target)
            || !p.choices.contains(&choice)
            || current != p.snapshot.as_ref()
        {
            p.desired = Some(choice);
            return self
                .reaction_rejected(p, "This reaction is no longer one of the reviewed choices.");
        }
        p.desired = Some(choice);
        self.get_reaction_message(p, Step::MessageSet);
    }
    pub(super) fn reaction_checked(&mut self, token: u64, serial: u64, step: Step, v: &Value) {
        if !self
            .reactions
            .active
            .as_ref()
            .is_some_and(|p| p.token == token && p.serial == serial && p.step == step)
        {
            return;
        }
        let mut p = self.reactions.active.take().unwrap();
        if !self.reaction_target_current(&p) {
            return self
                .reaction_rejected(p, "The selected message or reaction permissions changed.");
        }
        if kind(v) == "error" {
            return self.reaction_rejected(p, error(v));
        }
        match step {
            Step::MessagePick | Step::MessageSet => {
                let t = p.target;
                let Some(stamp) = Stamp::from_message(v).filter(|stamp| {
                    number(&v["chat_id"]) == t.chat
                        && number(&v["id"]) == t.message
                        && self
                            .view
                            .rows
                            .get(&t.message)
                            .is_some_and(|m| stamp.matches_visible(m))
                        && self
                            .view
                            .contexts
                            .get(&t.message)
                            .and_then(|c| c.reaction_identity.as_ref())
                            == Some(stamp)
                }) else {
                    return self.reaction_rejected(p, "The selected message changed.");
                };
                let snapshot = ReactionSnapshot::from_message(v);
                // This is a fresh exact native read, not a fabricated local count.
                self.publish_reaction_snapshot(t, snapshot.clone());
                let Some(snapshot) = snapshot else {
                    return self.reaction_rejected(
                        p,
                        "Telegram did not supply a supported reaction state.",
                    );
                };
                if step == Step::MessageSet
                    && (p.stamp.as_ref() != Some(&stamp) || p.snapshot.as_ref() != Some(&snapshot))
                {
                    return self.reaction_rejected(
                        p,
                        "The message or its reactions changed; open the picker again.",
                    );
                }
                p.stamp = Some(stamp);
                p.snapshot = Some(snapshot);
                self.get_reaction_catalog(
                    p,
                    if step == Step::MessagePick {
                        Step::CatalogPick
                    } else {
                        Step::CatalogSet
                    },
                );
            }
            Step::CatalogPick | Step::CatalogSet => {
                let t = p.target;
                let Some(snapshot) = p.snapshot.as_ref() else {
                    return self.reaction_rejected(p, "Reaction state is unavailable.");
                };
                if self
                    .view
                    .contexts
                    .get(&t.message)
                    .and_then(|c| c.reactions.as_ref())
                    != Some(snapshot)
                {
                    return self.reaction_rejected(p, "Reactions changed; open the picker again.");
                }
                let Some(choices) = catalog(v, snapshot, self.access.can_add_reaction(t.chat))
                else {
                    return self.reaction_rejected(
                        p,
                        "Telegram returned an unsupported reaction catalog.",
                    );
                };
                if step == Step::CatalogPick {
                    self.events.push_back(Event::ReactionsReady {
                        token: p.token,
                        chat_id: t.chat,
                        message_id: t.message,
                        choices: choices.clone(),
                    });
                    p.choices = choices;
                    p.step = Step::Ready;
                    self.reactions.active = Some(p);
                } else {
                    let choice = p.desired.as_ref().expect("reviewed choice");
                    if !choices.contains(choice)
                        || self.reactions.pending.contains_key(&t)
                        || self.reactions.pending.len() >= 32
                    {
                        return self.reaction_rejected(p,"The reaction is no longer available or is already awaiting confirmation.");
                    }
                    let mut request = match choice.operation {
                        ReactionOperation::Add => {
                            json!({"@type":"addMessageReaction","is_big":false,"update_recent_reactions":false})
                        }
                        ReactionOperation::Remove => json!({"@type":"removeMessageReaction"}),
                    };
                    request["chat_id"] = json!(t.chat);
                    request["message_id"] = json!(t.message);
                    request["reaction_type"] =
                        json!({"@type":"reactionTypeEmoji","emoji":choice.emoji});
                    let mutation = Mutation {
                        token: p.token,
                        target: t,
                        choice: choice.clone(),
                    };
                    self.reactions.pending.insert(
                        t,
                        Pending {
                            mutation: mutation.clone(),
                            answered: false,
                            observed: false,
                            revision: 0,
                            deleted: false,
                        },
                    );
                    self.request(Request::ReactionMutation(mutation), request);
                }
            }
            Step::Ready => self.reaction_rejected(p, "Unexpected reaction response."),
        }
    }
    fn publish_reaction_snapshot(&mut self, t: Target, snapshot: Option<ReactionSnapshot>) {
        if self.view.chat != t.chat {
            return;
        }
        if self.view.fetching {
            if self.view.reaction_edits.len() < 128
                || self.view.reaction_edits.contains_key(&t.message)
            {
                self.view.reaction_edits.insert(t.message, snapshot.clone());
            } else {
                self.view.reaction_edits_overflow = true;
            }
        }
        if let (Some(m), Some(c)) = (
            self.view.rows.get_mut(&t.message),
            self.view.contexts.get_mut(&t.message),
        ) {
            let snapshot = if c.reaction_candidate { snapshot } else { None };
            let display = snapshot.as_ref().map(|s| s.visible.clone());
            let changed = c.reactions != snapshot || m.reactions != display;
            c.reactions = snapshot;
            m.reactions = display;
            if changed {
                self.events.push_back(Event::Message(m.clone()));
            }
        }
    }
    fn observe_reaction(&mut self, t: Target, snapshot: Option<&ReactionSnapshot>) {
        let Some(p) = self.reactions.pending.get_mut(&t) else {
            return;
        };
        if p.deleted {
            return;
        }
        p.revision += 1;
        p.observed = snapshot.is_some_and(|snapshot| match p.mutation.choice.operation {
            ReactionOperation::Add => snapshot.chosen(&p.mutation.choice.emoji),
            ReactionOperation::Remove => !snapshot.chosen(&p.mutation.choice.emoji),
        });
        if p.answered && p.observed {
            self.reactions.pending.remove(&t);
        }
    }
    pub(super) fn reaction_update(&mut self, chat: i64, message: i64, info: Option<&Value>) {
        let t = Target { chat, message };
        let snapshot = info.and_then(ReactionSnapshot::from_interaction);
        // An interaction update with unchanged reactions (e.g. view count)
        // need not close the picker, but send always fetches fresh availability.
        if self.view.chat == chat
            && self
                .view
                .contexts
                .get(&message)
                .and_then(|c| c.reactions.as_ref())
                != snapshot.as_ref()
        {
            self.invalidate_reaction_picker(Some(chat), Some(message));
        }
        self.observe_reaction(t, snapshot.as_ref());
        self.publish_reaction_snapshot(t, snapshot);
    }
    pub(super) fn observe_history_reactions(
        &mut self,
        chat: i64,
        message: i64,
        snapshot: Option<&ReactionSnapshot>,
    ) {
        self.observe_reaction(Target { chat, message }, snapshot);
    }
    pub(super) fn recheck_reaction_permission(&mut self) {
        let reason = "Reaction permissions changed; open the picker again.";
        if self
            .reactions
            .active
            .as_ref()
            .is_some_and(|p| !self.reaction_target_current(p))
        {
            self.cancel_active_reactions(reason);
        }
        let invalid: Vec<_> = self
            .reactions
            .pending
            .values()
            .filter_map(|p| {
                let m = &p.mutation;
                (!self.can_open_reactions(m.target.chat, m.target.message)
                    || (m.choice.operation == ReactionOperation::Add
                        && !self.access.can_add_reaction(m.target.chat)))
                .then_some(m.token)
            })
            .collect();
        self.cancel_queued_reactions(|m| invalid.contains(&m.token), reason);
    }
    pub(super) fn observe_message_reactions(&mut self, v: &Value) {
        self.observe_reaction(
            Target {
                chat: number(&v["chat_id"]),
                message: number(&v["id"]),
            },
            ReactionSnapshot::from_message(v).as_ref(),
        );
    }
    pub(super) fn reaction_reply(&mut self, m: Mutation, v: &Value) {
        let t = m.target;
        let Some(p) = self
            .reactions
            .pending
            .get_mut(&t)
            .filter(|p| p.mutation.token == m.token)
        else {
            return;
        };
        if kind(v) == "ok" {
            p.answered = true;
            let observed = p.observed || p.deleted;
            let revision = p.revision;
            self.reaction_result(m.token, t, Some(m.choice.emoji.clone()), Ok(()));
            if observed || self.auth != crate::AuthStage::Ready || self.account.signing_out() {
                self.reactions.pending.remove(&t);
            } else {
                // Native ack is not authoritative interaction info. Fetch this
                // exact message once, but never overwrite a newer live update.
                self.request(
                    Request::ReactionRefresh {
                        mutation: m,
                        revision,
                    },
                    json!({"@type":"getMessage","chat_id":t.chat,"message_id":t.message}),
                );
            }
        } else if kind(v) == "error" {
            self.reactions.pending.remove(&t);
            self.reaction_result(m.token, t, Some(m.choice.emoji), Err(error(v)));
        } else {
            // No acknowledged success and no blind retry. Reconcile the exact
            // message even when TDLib returned an unexpected result.
            p.answered = true;
            let revision = p.revision;
            let observed = p.observed || p.deleted;
            self.reaction_result(
                m.token,
                t,
                Some(m.choice.emoji.clone()),
                Err("Unexpected reaction response; state is unverified.".into()),
            );
            if observed || self.auth != crate::AuthStage::Ready || self.account.signing_out() {
                self.reactions.pending.remove(&t);
            } else {
                self.request(
                    Request::ReactionRefresh {
                        mutation: m,
                        revision,
                    },
                    json!({"@type":"getMessage","chat_id":t.chat,"message_id":t.message}),
                );
            }
        }
    }
    pub(super) fn reaction_refresh(&mut self, m: Mutation, revision: u64, v: &Value) {
        let t = m.target;
        if !self
            .reactions
            .pending
            .get(&t)
            .is_some_and(|p| p.mutation.token == m.token && p.revision == revision && p.answered)
        {
            return;
        }
        if eligible_message(v) && number(&v["chat_id"]) == t.chat && number(&v["id"]) == t.message {
            let snapshot = ReactionSnapshot::from_message(v);
            self.observe_reaction(t, snapshot.as_ref());
            self.publish_reaction_snapshot(t, snapshot);
        }
    }
    pub(super) fn reaction_deleted(&mut self, chat: i64, id: i64) {
        self.invalidate_reaction_picker(Some(chat), Some(id));
        let t = Target { chat, message: id };
        if let Some(p) = self.reactions.pending.get_mut(&t) {
            if p.answered {
                self.reactions.pending.remove(&t);
            } else {
                // A dispatched mutation still owns its native acknowledgement.
                // Deletion only means there is no surviving interaction to read.
                p.deleted = true;
            }
        }
    }
    pub(super) fn finish_reaction_session(&mut self) {
        self.cancel_reaction_scope("The session ended before the reaction was submitted.");
        let entries: Vec<_> = self.reactions.pending.drain().map(|(_, p)| p).collect();
        for p in entries {
            if !p.answered {
                let m = p.mutation;
                self.reaction_result(
                    m.token,
                    m.target,
                    Some(m.choice.emoji),
                    Err("The session closed before Telegram acknowledged the reaction.".into()),
                );
            }
        }
    }
}
