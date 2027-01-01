//! One exact native ordinary reviewed basic-content delivery owner. Contact
//! card acknowledgments can never settle text, media, polls or another scope.
use super::{Request, State, kind};
use crate::{
    Event,
    access::{BasicDeliveryAuthority, DeliveryChatProof, DeliveryTarget},
    contact_card::{Card, Command as C, Event as E, Outcome, Permit, Review},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
const REVIEW_TTL: Duration = Duration::from_secs(180);
const WAIT: Duration = Duration::from_secs(60);
const MAX_EARLY: usize = 32;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Chat,
    Target,
    Private,
    Ready,
    Wire,
    Pending,
    Unknown,
}
struct Job {
    chat: i64,
    generation: u64,
    token: u64,
    owner: i64,
    view: u64,
    epoch: u64,
    target: DeliveryTarget,
    authority: BasicDeliveryAuthority,
    recipient: Option<String>,
    permit: Permit,
    card: Card,
    proof: Option<DeliveryChatProof>,
    step: Step,
    confirming: bool,
    issued: bool,
    deadline: Instant,
    old: Option<i64>,
    early: HashMap<i64, Value>,
    overflow: bool,
}
#[derive(Default)]
pub(super) struct Cards {
    job: Option<Job>,
    latest: u64,
}
impl Cards {
    pub(super) fn active(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !Self::submitted(j))
    }
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.job.as_ref().is_some_and(|j| j.chat == chat)
    }
    pub(super) fn active_work(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn blocks_typing(&self, chat: i64) -> bool {
        self.active() || self.busy(chat)
    }
    fn submitted(j: &Job) -> bool {
        matches!(j.step, Step::Pending | Step::Unknown) || j.step == Step::Wire && j.issued
    }
    fn blocks_person(&self, user: i64) -> bool {
        self.active()
            || self.job.as_ref().is_some_and(
                |j| matches!(j.target,DeliveryTarget::User(i)|DeliveryTarget::Saved(i) if i==user),
            )
    }
}
fn title(raw: &Value) -> Option<String> {
    let t = raw.as_str()?;
    (!t.is_empty()&&t.trim()==t&&t.chars().count()<=256&&!t.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))).then(||t.to_owned())
}
fn pending_id(id: i64) -> bool {
    id > 0 && (id as u64) < (1u64 << 53) && id & 7 == 1 && !crate::sponsored::is_sponsored_id(id)
}
fn body(j: &Job) -> Value {
    json!({"@type":"sendMessage","chat_id":j.chat,"topic_id":null,"reply_to":null,"reply_markup":null,
        "options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":false,
        "from_background":false,"protect_content":false,"allow_paid_broadcast":false,"paid_message_star_count":0,
        "update_order_of_installed_sticker_sets":false,"scheduling_state":null,"effect_id":"0","sending_id":j.token as i32,"only_preview":false},
        "input_message_content":j.card.input()})
}
fn expected(j: &Job, step: Step) -> Option<Value> {
    Some(match step {
        Step::Chat => json!({"@type":"getChat","chat_id":j.chat}),
        Step::Target => match j.target {
            DeliveryTarget::User(i) => json!({"@type":"getUser","user_id":i}),
            DeliveryTarget::Basic(i) => json!({"@type":"getBasicGroup","basic_group_id":i}),
            DeliveryTarget::Super(i) => json!({"@type":"getSupergroup","supergroup_id":i}),
            _ => return None,
        },
        Step::Private => {
            if let DeliveryTarget::User(i) = j.target {
                json!({"@type":"canSendMessageToUser","user_id":i,"only_local":false})
            } else {
                return None;
            }
        }
        Step::Wire => body(j),
        _ => return None,
    })
}
fn matches_message(j: &Job, raw: &Value) -> bool {
    kind(raw) == "message"
        && raw["chat_id"].as_i64() == Some(j.chat)
        && raw["id"].as_i64().is_some_and(|id| {
            id > 0 && (id as u64) < (1u64 << 53) && !crate::sponsored::is_sponsored_id(id)
        })
        && raw["is_outgoing"] == true
        && raw["is_channel_post"] == false
        && raw["topic_id"].is_null()
        && raw["reply_to"].is_null()
        && raw["scheduling_state"].is_null()
        && raw["paid_message_star_count"].as_i64() == Some(0)
        && raw["is_paid_star_suggested_post"] == false
        && raw["is_paid_gram_suggested_post"] == false
        && crate::media::ordinary_media_lifetime(raw)
        && j.card.matches_native(&raw["content"])
}
impl State {
    pub(super) fn contact_card_blocks_person(&self, user: i64) -> bool {
        self.contact_cards.blocks_person(user)
    }
    pub(super) fn restrict_reviewed_basic_rows(&mut self) {
        if self.scoped_history_active() || !self.access.reviewed_basic_readable(self.view.chat) {
            let mut changed = false;
            for row in self.view.rows.values_mut() {
                changed |= row.contact_card.take().is_some();
                changed |= row.static_location.take().is_some();
            }
            if changed {
                self.events.push_back(self.view.event());
            }
        }
    }
    /// Both reviewed basic payloads use the same native foreground/view and
    /// other-action predicate. Each type still owns its own typed request and
    /// terminal correlation. No review may erase another review or unknown.
    pub(super) fn reviewed_basic_context(&self, chat: i64) -> bool {
        self.ready_for_actions()
            && self.native_visibility_identity().is_some()
            && self.native_current_open_view()
            && self.view.chat == chat
            && !self.view.anchored
            && !self.view.fetching
            && !self.scoped_history_active()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.cache_removal.busy()
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.search.export_scope_blocked()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
            && !self.text_edit.active()
            && !self.text_delivery.export_scope_blocked()
            && !self.voice_record.active_work()
            && !self.jobs.active_transfers()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.bot_action_active()
            && !self.read_date_active()
            && !self.receipt_organization_blocked(chat)
            && !self.pending.values().any(|q| {
                matches!(
                    q,
                    Request::MediaExport(_) | Request::ContentOpened(_) | Request::Mutation { .. }
                )
            })
    }
    fn card_context(&self, chat: i64) -> bool {
        self.reviewed_basic_context(chat)
            && !self.locations.active()
            && !self.send_busy_without_contact_card(chat)
    }
    fn card_current(&self, j: &Job) -> bool {
        j.permit.binds(j.chat, j.generation)
            && j.permit.unclaimed()
            && self.card_context(j.chat)
            && self.native_visibility_identity() == Some(j.owner)
            && self.view.generation == j.view
            && self.export_epoch == j.epoch
            && self.access.reviewed_basic_target(j.chat) == Some(j.target)
            && self.access.reviewed_basic_authority(j.chat).as_ref() == Some(&j.authority)
            && j.recipient
                .as_ref()
                .is_none_or(|t| self.chats.get(&j.chat).is_some_and(|c| &c.title == t))
    }
    fn card_ready(&mut self, chat: i64, generation: u64, result: Result<Review, String>) {
        self.events.push_back(Event::ContactCard(E::Ready {
            chat_id: chat,
            generation,
            result,
        }));
    }
    fn card_finish(&mut self, outcome: Outcome) {
        let Some(mut j) = self.contact_cards.job.take() else {
            return;
        };
        self.take_queued_requests(|q| matches!(q,Request::ContactCard(t,_)if *t==j.token));
        self.pending
            .retain(|_, q| !matches!(q,Request::ContactCard(t,_)if *t==j.token));
        let (chat_id, generation, token) = (j.chat, j.generation, j.token);
        let was_review = !j.confirming && !Cards::submitted(&j) && j.step != Step::Ready;
        j.permit.revoke();
        if matches!(outcome, Outcome::Unverified(_)) {
            j.step = Step::Unknown;
            self.contact_cards.job = Some(j);
        }
        if was_review {
            let reason = match outcome {
                Outcome::Rejected(reason) | Outcome::Unverified(reason) => reason,
                _ => "Contact review unavailable.".into(),
            };
            self.card_ready(chat_id, generation, Err(reason));
        } else {
            self.events.push_back(Event::ContactCard(E::Result {
                chat_id,
                generation,
                token,
                outcome,
            }));
        }
    }
    fn reject_card(&mut self) {
        self.card_finish(Outcome::Rejected(
            "The contact review or permission changed. No contact was sent.".into(),
        ));
    }
    pub(super) fn cancel_contact_card_scope(&mut self, _reason: &str) {
        if self
            .contact_cards
            .job
            .as_ref()
            .is_some_and(|j| !Cards::submitted(j))
        {
            self.reject_card();
        }
    }
    pub(super) fn recheck_contact_card_scope(&mut self) {
        self.tick_contact_cards(Instant::now());
    }
    pub(super) fn tick_contact_cards(&mut self, now: Instant) {
        if let Some(j) = self.contact_cards.job.as_ref() {
            if j.step == Step::Unknown {
                return;
            }
            if Cards::submitted(j) {
                if now >= j.deadline || self.native_visibility_identity() != Some(j.owner) {
                    self.card_finish(Outcome::Unverified(
                        "Telegram did not verify contact delivery. Do not resend in this session."
                            .into(),
                    ));
                }
            } else if now >= j.deadline || !self.card_current(j) {
                self.reject_card();
            }
        }
    }
    pub(super) fn finish_contact_card_session(&mut self) {
        if self
            .contact_cards
            .job
            .as_ref()
            .is_some_and(Cards::submitted)
        {
            if self
                .contact_cards
                .job
                .as_ref()
                .is_some_and(|j| j.step != Step::Unknown)
            {
                self.card_finish(Outcome::Unverified(
                    "The session closed before Telegram verified contact delivery.".into(),
                ));
            }
        } else {
            self.cancel_contact_card_scope("Session closed.");
        }
        self.contact_cards.job = None;
    }
    pub(super) fn contact_card_command(&mut self, command: C) {
        self.recheck_contact_card_scope();
        match command {
            C::Review {
                chat_id: chat,
                generation,
                permit,
                card,
            } => {
                if self.contact_cards.job.as_ref().is_some_and(|j| {
                    j.chat == chat && j.generation == generation && j.permit.matches(&permit)
                }) {
                    return;
                }
                let owner = self.native_visibility_identity();
                let target = self.access.reviewed_basic_target(chat);
                let authority = self.access.reviewed_basic_authority(chat);
                if generation == 0
                    || generation <= self.contact_cards.latest
                    || !permit.binds(chat, generation)
                    || !permit.unclaimed()
                    || self.contact_cards.job.is_some()
                    || !self.card_context(chat)
                    || self.send_busy(chat)
                    || owner.is_none()
                    || target.is_none()
                    || authority.is_none()
                {
                    permit.revoke();
                    self.card_ready(
                        chat,
                        generation,
                        Err(
                            "Contact review is unavailable or obsolete in this conversation."
                                .into(),
                        ),
                    );
                    return;
                }
                let Some(token) = self.next.checked_add(1).filter(|t| *t <= i32::MAX as u64) else {
                    permit.revoke();
                    self.card_ready(
                        chat,
                        generation,
                        Err("Contact review identity unavailable.".into()),
                    );
                    return;
                };
                self.next = token;
                self.contact_cards.latest = generation;
                // Retire previous save-permission grants only after a valid
                // explicit review; an obsolete callback cannot alter scope.
                self.export_epoch = self.export_epoch.wrapping_add(1);
                self.invalidate_receipt_context();
                self.invalidate_content_context();
                self.stop_typing();
                self.clear_incoming_typing();
                self.suspend_sponsored_scope();
                self.contact_cards.job = Some(Job {
                    chat,
                    generation,
                    token,
                    owner: owner.unwrap(),
                    view: self.view.generation,
                    epoch: self.export_epoch,
                    target: target.unwrap(),
                    authority: authority.unwrap(),
                    recipient: None,
                    permit,
                    card,
                    proof: None,
                    step: Step::Chat,
                    confirming: false,
                    issued: false,
                    deadline: Instant::now() + WAIT,
                    old: None,
                    early: HashMap::new(),
                    overflow: false,
                });
                self.card_queue(Step::Chat);
            }
            C::Confirm {
                chat_id,
                generation,
                token,
                permit,
            } => {
                let exact = self.contact_cards.job.as_ref().is_some_and(|j| {
                    j.chat == chat_id
                        && j.generation == generation
                        && j.token == token
                        && j.permit.matches(&permit)
                });
                if !exact {
                    if !self
                        .contact_cards
                        .job
                        .as_ref()
                        .is_some_and(|j| j.permit.matches(&permit))
                    {
                        permit.revoke();
                    }
                    return;
                }
                if !self
                    .contact_cards
                    .job
                    .as_ref()
                    .is_some_and(|j| j.step == Step::Ready && self.card_current(j))
                {
                    return;
                }
                let j = self.contact_cards.job.as_mut().unwrap();
                j.confirming = true;
                j.proof = None;
                j.deadline = Instant::now() + WAIT;
                self.card_queue(Step::Chat);
            }
            C::Cancel {
                chat_id,
                generation,
            } => {
                if self.contact_cards.job.as_ref().is_some_and(|j| {
                    j.chat == chat_id && j.generation == generation && !Cards::submitted(j)
                }) {
                    self.reject_card();
                }
            }
        }
    }
    fn card_queue(&mut self, step: Step) {
        let Some(j) = self.contact_cards.job.as_mut() else {
            return;
        };
        j.step = step;
        j.issued = false;
        let token = j.token;
        if let Some(raw) = expected(j, step) {
            self.request(Request::ContactCard(token, step), raw);
        }
    }
    fn card_checked(&mut self) {
        let j = self.contact_cards.job.as_ref().unwrap();
        if j.confirming {
            self.card_queue(Step::Wire);
        } else {
            let (chat, generation, review) = (
                j.chat,
                j.generation,
                Review {
                    token: j.token,
                    recipient: j.recipient.clone().unwrap(),
                    card: j.card.clone(),
                },
            );
            let j = self.contact_cards.job.as_mut().unwrap();
            j.deadline = Instant::now() + REVIEW_TTL;
            self.card_queue(Step::Ready);
            self.card_ready(chat, generation, Ok(review));
        }
    }
    /// Final physical-dispatch guard. The typed request owner, not a raw
    /// content discriminator, decides which immutable reviewed payload may
    /// claim. A forged cross-kind body is rejected by its original owner.
    pub(super) fn allow_reviewed_basic_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        match tag.and_then(|n| self.pending.get(&n)) {
            Some(Request::ContactCard(..)) => self.allow_contact_card_dispatch(raw),
            Some(Request::StaticLocation(..)) => self.allow_location_dispatch(raw),
            _ => !matches!(
                kind(&raw["input_message_content"]),
                "inputMessageContact" | "inputMessageLocation"
            ),
        }
    }
    pub(crate) fn allow_contact_card_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let is_card = kind(&raw["input_message_content"]) == "inputMessageContact";
        let Some((token, step)) = tag
            .and_then(|n| self.pending.get(&n))
            .and_then(|q| match q {
                Request::ContactCard(t, s) => Some((*t, *s)),
                _ => None,
            })
        else {
            return !is_card;
        };
        let Some(j) = self
            .contact_cards
            .job
            .as_ref()
            .filter(|j| j.token == token && j.step == step && !j.issued)
        else {
            return false;
        };
        let Some(mut expected) = expected(j, step) else {
            return false;
        };
        expected["@extra"] = json!(tag.unwrap().to_string());
        if &expected != raw
            || !self.card_current(j)
            || Instant::now() >= j.deadline
            || (step == Step::Wire && !j.permit.claim(j.chat, j.generation))
        {
            self.reject_card();
            return false;
        }
        let j = self.contact_cards.job.as_mut().unwrap();
        j.issued = true;
        if step == Step::Wire {
            j.deadline = Instant::now() + WAIT;
        }
        true
    }
    fn unknown_card(&mut self) {
        self.card_finish(Outcome::Unverified(
            "Telegram did not verify contact delivery. Do not resend in this session.".into(),
        ));
    }
    pub(super) fn contact_card_reply(&mut self, token: u64, step: Step, raw: &Value) {
        let Some(j) = self
            .contact_cards
            .job
            .as_ref()
            .filter(|j| j.token == token && j.step == step && j.issued)
        else {
            return;
        };
        if step == Step::Wire {
            if self.native_visibility_identity() != Some(j.owner) || Instant::now() >= j.deadline {
                self.unknown_card();
                return;
            }
            if kind(raw) == "error" {
                if j.early.is_empty() && !j.overflow {
                    self.card_finish(Outcome::Rejected(
                        "Telegram rejected the reviewed contact send.".into(),
                    ));
                } else {
                    self.unknown_card();
                }
                return;
            }
            if !matches_message(j, raw) {
                self.unknown_card();
                return;
            }
            let id = raw["id"].as_i64().unwrap_or(0);
            let sending = &raw["sending_state"];
            if sending.is_null()
                && crate::read_receipts::server_message_id(id)
                && j.early.is_empty()
                && !j.overflow
            {
                self.card_finish(Outcome::Sent);
                return;
            }
            if !pending_id(id)
                || kind(sending) != "messageSendingStatePending"
                || sending["sending_id"].as_u64() != Some(token)
                || j.overflow
            {
                self.unknown_card();
                return;
            }
            let j = self.contact_cards.job.as_mut().unwrap();
            j.old = Some(id);
            j.step = Step::Pending;
            let early = j.early.remove(&id);
            j.early.clear();
            if let Some(event) = early {
                self.contact_card_delivery(&event);
            }
            return;
        }
        if !self.card_current(j) || kind(raw) == "error" || Instant::now() >= j.deadline {
            self.reject_card();
            return;
        }
        match step {
            Step::Chat => {
                let chat = j.chat;
                let Some(proof) = self.access.delivery_fresh_chat(chat, j.target, raw) else {
                    self.reject_card();
                    return;
                };
                if raw["permissions"]["can_send_basic_messages"] != true {
                    self.reject_card();
                    return;
                }
                let Some(recipient) = title(&raw["title"]).filter(|t| {
                    self.chats.get(&chat).is_some_and(|c| &c.title == t)
                        && j.recipient.as_ref().is_none_or(|old| old == t)
                }) else {
                    self.reject_card();
                    return;
                };
                let j = self.contact_cards.job.as_mut().unwrap();
                j.recipient = Some(recipient);
                j.proof = Some(proof);
                if matches!(j.target, DeliveryTarget::Saved(_)) {
                    self.card_checked();
                } else {
                    self.card_queue(Step::Target);
                }
            }
            Step::Target => match j.target {
                DeliveryTarget::User(i)
                    if self.access.delivery_fresh_user(i, raw)
                        && kind(&raw["type"]) == "userTypeRegular" =>
                {
                    self.card_queue(Step::Private)
                }
                DeliveryTarget::Basic(_) | DeliveryTarget::Super(_)
                    if j.proof.as_ref().is_some_and(|p| {
                        self.access.delivery_fresh_group(j.chat, j.target, raw, p)
                    }) =>
                {
                    if matches!(j.target, DeliveryTarget::Super(_))
                        && (raw["is_channel"] != false
                            || raw["is_broadcast_group"] != false
                            || raw["is_forum"] != false
                            || raw["is_direct_messages_group"] != false
                            || raw["paid_message_star_count"].as_i64() != Some(0))
                    {
                        self.reject_card();
                    } else if matches!(j.target, DeliveryTarget::Basic(_))
                        && (raw["is_active"] != true
                            || raw["upgraded_to_supergroup_id"].as_i64() != Some(0))
                    {
                        self.reject_card();
                    } else {
                        self.card_checked();
                    }
                }
                _ => self.reject_card(),
            },
            Step::Private => {
                if kind(raw) == "canSendMessageToUserResultOk" {
                    self.card_checked();
                } else {
                    self.reject_card();
                }
            }
            _ => self.reject_card(),
        }
    }
    pub(super) fn contact_card_delivery(&mut self, event: &Value) -> bool {
        let owner = self.native_visibility_identity();
        let Some(j) = self.contact_cards.job.as_mut() else {
            return false;
        };
        let raw = &event["message"];
        let old = event["old_message_id"].as_i64().unwrap_or(0);
        if !Cards::submitted(j) || raw["chat_id"].as_i64() != Some(j.chat) || !pending_id(old) {
            return false;
        }
        if owner != Some(j.owner) || Instant::now() >= j.deadline {
            let owned = j.old == Some(old) || j.step == Step::Wire && matches_message(j, raw);
            if owned && j.step != Step::Unknown {
                self.unknown_card();
            }
            return owned;
        }
        if j.step == Step::Wire {
            if !matches_message(j, raw) {
                return false;
            }
            if j.early.len() >= MAX_EARLY && !j.early.contains_key(&old) {
                j.overflow = true;
            } else if j.early.insert(old, event.clone()).is_some() {
                j.overflow = true;
            }
            return true;
        }
        if j.old != Some(old) {
            return false;
        }
        if j.step == Step::Unknown {
            return true;
        }
        let status = if !matches_message(j, raw) {
            None
        } else if kind(event) == "updateMessageSendSucceeded"
            && raw["sending_state"].is_null()
            && raw["id"]
                .as_i64()
                .is_some_and(crate::read_receipts::server_message_id)
        {
            Some(Outcome::Sent)
        } else if kind(event) == "updateMessageSendFailed"
            && kind(&event["error"]) == "error"
            && kind(&raw["sending_state"]) == "messageSendingStateFailed"
        {
            Some(Outcome::Rejected(
                "Telegram rejected the reviewed contact send.".into(),
            ))
        } else {
            None
        };
        if let Some(status) = status {
            self.card_finish(status);
        } else {
            self.unknown_card();
        }
        true
    }
}
