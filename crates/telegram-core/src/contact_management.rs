//! Reviewed, single-person Telegram contact changes. In TDLib 1.8.66,
//! getContacts/getUser are current native cache projections, not forced server
//! reads. AddContactQuery/DeleteContactsQuery resolve through UpdatesManager;
//! removeContacts can also return Ok without a query if no input user remains.
//! Thus Ok + cached reads alone never establish a changed contact.
use super::{Request, State, error, kind, number};
use crate::{
    Event,
    contact::{
        ManageCommand as C, ManageEvent as E, ManageOutcome as O, ManageSource, ManagedPerson,
        managed_person,
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_IDS: usize = 100_000;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Chat,
    User,
    Review,
    ConfirmChat,
    PreRoster,
    PreUser,
    Write,
    AwaitUpdate,
    VerifyRoster,
    VerifyUser,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    generation: u64,
    step: Step,
}
struct Plan {
    generation: u64,
    source: ManageSource,
    user: i64,
    owner: i64,
    view_generation: u64,
    person: Option<ManagedPerson>,
    step: Step,
    observed: bool,
    contradicted: bool,
    deadline: Instant,
}
impl Plan {
    fn add(&self) -> bool {
        matches!(self.source, ManageSource::PrivateChat { .. })
    }
    fn initial(&self) -> bool {
        !self.add()
    }
}
#[derive(Default)]
pub(super) struct ContactManagement {
    latest: u64,
    plan: Option<Plan>,
}
fn chat_matches(v: &Value, chat: i64, user: i64) -> bool {
    kind(v) == "chat"
        && v["id"].as_i64() == Some(chat)
        && kind(&v["type"]) == "chatTypePrivate"
        && v["type"]["user_id"].as_i64() == Some(user)
        && v.get("block_list").is_some_and(Value::is_null)
}
fn roster_contains(v: &Value, user: i64) -> Option<bool> {
    let ids = v["user_ids"].as_array()?;
    // getContacts requests the complete hints list. Fail closed if the
    // projected count is truncated, duplicated, malformed or out of bounds.
    if kind(v) != "users"
        || ids.len() > MAX_IDS
        || v["total_count"].as_u64() != Some(ids.len() as u64)
    {
        return None;
    }
    let mut seen = HashSet::new();
    for raw in ids {
        let id = raw
            .as_i64()
            .filter(|n| *n > 0 && n.unsigned_abs() < (1u64 << 53))?;
        if !seen.insert(id) {
            return None;
        }
    }
    Some(seen.contains(&user))
}
fn rejected(s: impl Into<String>) -> O {
    O::Rejected(s.into())
}
fn unverified(s: impl Into<String>) -> O {
    O::Unverified(s.into())
}

impl State {
    pub(super) fn contact_management_busy(&self) -> bool {
        self.contact_management.plan.is_some()
    }
    fn contact_scope_current(&self, p: &Plan) -> bool {
        if self.text_edit.active()
            || self.auth != crate::AuthStage::Ready
            || self.account.signing_out()
            || self.settings_workspace_open()
            || self.person_info_open()
            || self.group_info_open()
            || self.context_block_busy()
            || (self.advanced_text_blocks_person(p.user)
                || self.contact_card_blocks_person(p.user)
                || self.location_blocks_person(p.user)
                || self.video_blocks_person(p.user)
                || self.album_blocks_person(p.user)
                || self.stickers.blocks_person(p.user))
            || self.access.known_own_user() != Some(p.owner)
        {
            return false;
        }
        match &p.source {
            ManageSource::Saved {
                directory_generation,
                contact,
            } => self.saved_contact_management_allowed(*directory_generation, contact),
            ManageSource::PrivateChat { chat_id } => {
                self.ready_for_actions()
                    && !self.contacts_workspace_open()
                    && self.view.chat == *chat_id
                    && self.view.generation == p.view_generation
                    && self.access.add_contact_candidate(*chat_id) == Some(p.user)
            }
        }
    }
    fn contact_management_result(&mut self, generation: u64, source: ManageSource, outcome: O) {
        self.events.push_back(Event::ContactManagement(E::Result {
            generation,
            source,
            outcome,
        }));
    }
    fn contact_write_queued(&self, generation: u64) -> bool {
        self.pending.iter().any(|(tag, q)| {
            matches!(q,Request::ManageContact(op)if op.generation==generation&&op.step==Step::Write)
                && self
                    .requests
                    .iter()
                    .any(|v| v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) == Some(*tag))
        })
    }
    pub(super) fn contact_management_holds(&self, user: i64) -> bool {
        self.contact_management.plan.as_ref().is_some_and(|p| {
            p.user == user
                && match p.step {
                    Step::Write => !self.contact_write_queued(p.generation),
                    Step::AwaitUpdate | Step::VerifyRoster | Step::VerifyUser => true,
                    _ => false,
                }
        })
    }
    fn finish_contact_management(&mut self, outcome: O) {
        let Some(p) = self.contact_management.plan.take() else {
            return;
        };
        let tags: HashSet<_> = self
            .pending
            .iter()
            .filter_map(|(tag, request)| {
                matches!(request,Request::ManageContact(op)if op.generation==p.generation)
                    .then_some(*tag)
            })
            .collect();
        self.requests.retain(|v| {
            v["@extra"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .is_none_or(|tag| !tags.contains(&tag))
        });
        self.pending.retain(|tag, _| !tags.contains(tag));
        if matches!(outcome, O::Verified) {
            let person = p.person.as_ref().expect("reviewed contact");
            self.access.contact_change_verified(person, p.add());
            self.chats_dirty = true;
            if let ManageSource::Saved {
                directory_generation,
                ..
            } = &p.source
            {
                self.verified_contact_removed(*directory_generation, p.user);
            }
        } else if matches!(outcome, O::Unverified(_)) {
            self.access.contact_change_uncertain(p.user);
            self.chats_dirty = true;
            if let ManageSource::Saved {
                directory_generation,
                ..
            } = &p.source
            {
                self.contact_management_list_uncertain(*directory_generation);
            }
        }
        self.contact_management_result(p.generation, p.source, outcome);
    }
    pub(super) fn cancel_contact_management_scope(&mut self, reason: &'static str) {
        let Some((generation, step)) = self
            .contact_management
            .plan
            .as_ref()
            .map(|p| (p.generation, p.step))
        else {
            return;
        };
        let unsent=match step{
            Step::Write=>!self.take_queued_requests(|q|matches!(q,Request::ManageContact(op)if op.generation==generation&&op.step==Step::Write)).is_empty(),
            Step::AwaitUpdate|Step::VerifyRoster|Step::VerifyUser=>false,
            _=>true,
        };
        if unsent {
            self.finish_contact_management(rejected(reason));
        }
    }
    pub(super) fn cancel_saved_contact_scope(&mut self, g: u64) {
        if self.contact_management.plan.as_ref().is_some_and(|p|matches!(&p.source,ManageSource::Saved{directory_generation,..}if *directory_generation==g)){
            self.cancel_contact_management_scope("The saved contact review ended before submission. No change was requested.");
        }
    }
    pub(super) fn cancel_private_contact_scope(&mut self) {
        if self
            .contact_management
            .plan
            .as_ref()
            .is_some_and(|p| p.add())
        {
            self.cancel_contact_management_scope("The private conversation changed before submission. No contact change was requested.");
        }
    }
    pub(super) fn recheck_contact_management_scope(&mut self) {
        if self
            .contact_management
            .plan
            .as_ref()
            .is_some_and(|p| !self.contact_scope_current(p))
        {
            self.cancel_contact_management_scope(
                "The reviewed contact or permission changed. No contact change was requested.",
            );
        }
    }
    pub(super) fn observe_contact_management_owner(&mut self, owner: i64) {
        if self
            .contact_management
            .plan
            .as_ref()
            .is_some_and(|p| p.owner != owner)
        {
            self.finish_contact_management_session();
        }
    }
    pub(super) fn finish_contact_management_session(&mut self) {
        self.cancel_contact_management_scope(
            "The session ended before the contact change was submitted.",
        );
        if self.contact_management.plan.is_some() {
            self.finish_contact_management(unverified("The session ended before the contact change could be confirmed. Check the saved contacts after signing in."));
        }
    }
    fn manage_request(&mut self, step: Step, request: Value) {
        let p = self
            .contact_management
            .plan
            .as_mut()
            .expect("active contact review");
        p.step = step;
        p.deadline = Instant::now() + TIMEOUT;
        let generation = p.generation;
        self.request(
            Request::ManageContact(Operation { generation, step }),
            request,
        );
    }
    fn manage_user(&mut self, step: Step) {
        let user = self.contact_management.plan.as_ref().unwrap().user;
        self.manage_request(step, json!({"@type":"getUser","user_id":user}));
    }
    fn manage_chat(&mut self, step: Step) {
        let ManageSource::PrivateChat { chat_id } =
            self.contact_management.plan.as_ref().unwrap().source
        else {
            unreachable!()
        };
        self.manage_request(step, json!({"@type":"getChat","chat_id":chat_id}));
    }
    fn manage_roster(&mut self, step: Step) {
        self.manage_request(step, json!({"@type":"getContacts"}))
    }
    pub(super) fn contact_management_command(&mut self, cmd: C) {
        match cmd {
            C::Review { generation, source } => {
                if generation <= self.contact_management.latest {
                    return;
                }
                self.contact_management.latest = generation;
                let user = match &source {
                    ManageSource::Saved {
                        directory_generation,
                        contact,
                    } if self.saved_contact_management_allowed(*directory_generation, contact) => {
                        Some(contact.user_id)
                    }
                    ManageSource::PrivateChat { chat_id }
                        if self.ready_for_actions()
                            && !self.settings_workspace_open()
                            && !self.contacts_workspace_open()
                            && self.view.chat == *chat_id =>
                    {
                        self.access.add_contact_candidate(*chat_id)
                    }
                    _ => None,
                };
                if self.contact_management_busy()
                    || self.context_block_busy()
                    || self.person_info_open()
                    || self.group_info_open()
                    || user.is_none()
                    || user.is_some_and(|user| {
                        self.advanced_text_blocks_person(user)
                            || self.contact_card_blocks_person(user)
                            || self.location_blocks_person(user)
                            || self.video_blocks_person(user)
                            || self.album_blocks_person(user)
                            || self.stickers.blocks_person(user)
                    })
                {
                    return self.contact_management_result(
                        generation,
                        source,
                        rejected("This contact is not available for a new review."),
                    );
                }
                let add = matches!(source, ManageSource::PrivateChat { .. });
                self.contact_management.plan = Some(Plan {
                    generation,
                    source,
                    user: user.unwrap(),
                    owner: self
                        .access
                        .known_own_user()
                        .expect("verified account identity"),
                    view_generation: self.view.generation,
                    person: None,
                    step: Step::User,
                    observed: false,
                    contradicted: false,
                    deadline: Instant::now() + TIMEOUT,
                });
                if add {
                    self.manage_chat(Step::Chat)
                } else {
                    self.manage_user(Step::User)
                }
            }
            C::Confirm {
                generation,
                reviewed,
            } => {
                let Some(p) = self
                    .contact_management
                    .plan
                    .as_ref()
                    .filter(|p| p.generation == generation && p.step == Step::Review)
                else {
                    return;
                };
                if !self.contact_scope_current(p) || p.person.as_ref() != Some(&reviewed) {
                    return self.finish_contact_management(rejected(
                        "The reviewed contact changed. Review it again.",
                    ));
                }
                if p.add() {
                    self.manage_chat(Step::ConfirmChat)
                } else {
                    self.manage_roster(Step::PreRoster)
                }
            }
            C::Cancel { generation } => {
                if self
                    .contact_management
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.generation == generation)
                {
                    self.cancel_contact_management_scope(
                        "Contact change cancelled before submission.",
                    );
                }
            }
        }
    }
    /// Only a matching membership transition *after physical dispatch* can
    /// corroborate the native result. Never infer it from a cache read.
    pub(super) fn observe_contact_management_user(&mut self, raw: &Value) {
        let Some(p) = self
            .contact_management
            .plan
            .as_ref()
            .filter(|p| number(&raw["id"]) == p.user)
        else {
            return;
        };
        let current = managed_person(raw);
        let matches_person = current
            .as_ref()
            .is_some_and(|i| i.user_id == p.user && p.person.as_ref().is_none_or(|old| old == i));
        let status = raw["is_contact"].as_bool();
        if !self.contact_management_holds(p.user) {
            if !matches_person || status != Some(p.initial()) {
                self.cancel_contact_management_scope(
                    "The reviewed contact identity or membership changed. No change was requested.",
                );
            }
            return;
        }
        let p = self.contact_management.plan.as_mut().unwrap();
        if !matches_person || status.is_none() || (p.observed && status != Some(p.add())) {
            p.contradicted = true;
        } else if status == Some(p.add()) {
            p.observed = true;
        }
        if p.step != Step::Write && p.contradicted {
            self.finish_contact_management(unverified("The account's contact state changed during verification. Refresh before trying again."));
        } else if p.step == Step::AwaitUpdate && p.observed {
            self.manage_roster(Step::VerifyRoster);
        }
    }
    pub(super) fn contact_management_reply(&mut self, op: Operation, v: &Value) {
        let Some(p) = self
            .contact_management
            .plan
            .as_ref()
            .filter(|p| p.generation == op.generation && p.step == op.step)
        else {
            return;
        };
        let verifying = matches!(
            op.step,
            Step::Write | Step::AwaitUpdate | Step::VerifyRoster | Step::VerifyUser
        );
        if !verifying && !self.contact_scope_current(p) {
            return self.finish_contact_management(rejected(
                "The reviewed contact or scope changed. No change was requested.",
            ));
        }
        match op.step {
            Step::Chat | Step::ConfirmChat => {
                let ManageSource::PrivateChat { chat_id } = p.source else {
                    unreachable!()
                };
                if !chat_matches(v, chat_id, p.user) {
                    return self.finish_contact_management(rejected(
                        "The unblocked private conversation could not be verified.",
                    ));
                }
                if op.step == Step::Chat {
                    self.manage_user(Step::User)
                } else {
                    self.manage_roster(Step::PreRoster)
                }
            }
            Step::User | Step::PreUser => {
                let current = managed_person(v).filter(|person| {
                    person.user_id == p.user && v["is_contact"].as_bool() == Some(p.initial())
                });
                if op.step == Step::User {
                    let Some(person) = current else {
                        return self.finish_contact_management(rejected(
                            "The contact identity or membership could not be checked.",
                        ));
                    };
                    let exact = match &p.source {
                        ManageSource::Saved { contact, .. } => {
                            person.name == contact.name && person.username == contact.username
                        }
                        ManageSource::PrivateChat { .. } => person.supports_add(),
                    };
                    if !exact {
                        return self.finish_contact_management(rejected(
                            "This contact cannot be reviewed with the current identity or name.",
                        ));
                    }
                    let p = self.contact_management.plan.as_mut().unwrap();
                    p.person = Some(person.clone());
                    p.step = Step::Review;
                    self.events.push_back(Event::ContactManagement(E::Review {
                        generation: p.generation,
                        source: p.source.clone(),
                        person,
                    }));
                } else {
                    if current.as_ref() != p.person.as_ref() || current.is_none() {
                        return self.finish_contact_management(rejected(
                            "The contact identity or membership changed. No change was requested.",
                        ));
                    }
                    let person = p.person.as_ref().unwrap();
                    let request = if p.add() {
                        json!({"@type":"addContact","user_id":p.user,"contact":{
                            "@type":"importedContact","phone_number":"","first_name":person.first_name,"last_name":person.last_name,"note":null
                        },"share_phone_number":false})
                    } else {
                        json!({"@type":"removeContacts","user_ids":[p.user]})
                    };
                    self.manage_request(Step::Write, request);
                }
            }
            Step::PreRoster => {
                if roster_contains(v, p.user) != Some(p.initial()) {
                    return self.finish_contact_management(rejected("The current contact list did not match the reviewed membership. No change was requested."));
                }
                self.manage_user(Step::PreUser);
            }
            Step::Write => {
                if kind(v) != "ok" {
                    return self.finish_contact_management(unverified(if kind(v)=="error"{
                        format!("{} Contact change not confirmed; refresh before trying again.",error(v))
                    }else{"Telegram did not acknowledge the contact change. Refresh before trying again.".into()}));
                }
                if p.contradicted {
                    return self.finish_contact_management(unverified(
                        "The contact update differed from the reviewed state. Refresh to check.",
                    ));
                }
                if p.observed {
                    self.manage_roster(Step::VerifyRoster)
                } else {
                    let p = self.contact_management.plan.as_mut().unwrap();
                    p.step = Step::AwaitUpdate;
                    p.deadline = Instant::now() + TIMEOUT;
                }
            }
            Step::VerifyRoster => {
                if !p.observed || p.contradicted || roster_contains(v, p.user) != Some(p.add()) {
                    return self.finish_contact_management(unverified("The current native contact list did not confirm the change. Refresh to check."));
                }
                self.manage_user(Step::VerifyUser);
            }
            Step::VerifyUser => {
                let exact = managed_person(v).as_ref() == p.person.as_ref()
                    && v["is_contact"].as_bool() == Some(p.add());
                if p.observed && !p.contradicted && exact {
                    self.finish_contact_management(O::Verified);
                } else {
                    self.finish_contact_management(unverified("The current native contact status did not confirm the change. Refresh to check."));
                }
            }
            Step::Review | Step::AwaitUpdate => {}
        }
    }
    pub(super) fn tick_contact_management(&mut self, now: Instant) {
        if self
            .contact_management
            .plan
            .as_ref()
            .is_some_and(|p| p.step != Step::Review && now >= p.deadline)
        {
            self.cancel_contact_management_scope("Contact identity or membership could not be checked in time. No change was requested.");
            if self.contact_management.plan.is_some() {
                self.finish_contact_management(unverified("Telegram did not confirm the contact update and current contact state in time. Refresh to check; no request was retried."));
            }
        }
    }
}
