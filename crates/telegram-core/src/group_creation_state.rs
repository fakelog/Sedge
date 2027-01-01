//! One createNewBasicGroupChat. The signed 1.8.66 CreateChatQuery reports
//! missing invitees separately and applies native updates; success must not
//! imply everybody joined. Never publish/read/open/reorder the new chat here.
use super::{Request, State, kind};
use crate::{
    Event,
    contact::Contact,
    group_creation::{self as gc, Command as C, Event as E, Outcome, Permit, Review},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(30);
// Signed TDLib 1.8.66 ChatId.h / DialogId.cpp: basic-group dialogs are -ChatId.
const BASIC_GROUP_ID_MAX: i64 = 999_999_999_999;
#[derive(Clone, Copy, Eq, PartialEq)]
enum Step {
    Person(usize),
    Create,
    Chat(i64),
    Roster(i64),
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Op {
    generation: u64,
    step: Step,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Ready,
    Queued(Step),
    Wire(Step),
}
struct Spec {
    title: String,
    selected: Vec<Contact>,
}
struct Flow {
    generation: u64,
    directory: u64,
    owner: i64,
    permit: Permit,
    candidates: Vec<Contact>,
    spec: Option<Spec>,
    phase: Phase,
    dispatched: bool,
    deadline: Instant,
    existing: HashSet<i64>,
    failed: Vec<i64>,
}
#[derive(Default)]
pub(super) struct Creating {
    latest: u64,
    flow: Option<Flow>,
    locked: bool,
}
impl Creating {
    pub(super) fn active(&self) -> bool {
        self.flow.is_some()
    }
    fn busy(&self) -> bool {
        self.active() || self.locked
    }
}
fn valid_id(id: i64) -> bool {
    id > 0 && id < (1i64 << 53)
}
fn body(f: &Flow, step: Step) -> Option<Value> {
    let spec = f.spec.as_ref()?;
    Some(match step {
        Step::Person(i) => json!({"@type":"getUser","user_id":spec.selected.get(i)?.user_id}),
        Step::Create => json!({"@type":"createNewBasicGroupChat","title":spec.title,
            "user_ids":spec.selected.iter().map(|c| c.user_id).collect::<Vec<_>>(),"message_auto_delete_time":0}),
        Step::Chat(id) => json!({"@type":"getChat","chat_id":id}),
        Step::Roster(id) => json!({"@type":"getBasicGroupFullInfo","basic_group_id":id}),
    })
}
fn created(f: &Flow, v: &Value) -> Option<(i64, Vec<i64>)> {
    if kind(v) != "createdBasicGroupChat"
        || kind(&v["failed_to_add_members"]) != "failedToAddMembers"
    {
        return None;
    }
    let id = v["chat_id"]
        .as_i64()
        .filter(|id| (-BASIC_GROUP_ID_MAX..=-1).contains(id) && !f.existing.contains(id))?;
    let selected = &f.spec.as_ref()?.selected;
    let mut seen = HashSet::new();
    let mut failed = Vec::new();
    for row in v["failed_to_add_members"]["failed_to_add_members"].as_array()? {
        let user = row["user_id"].as_i64()?;
        if kind(row) != "failedToAddMember"
            || !row["premium_would_allow_invite"].is_boolean()
            || !row["premium_required_to_send_messages"].is_boolean()
            || !selected.iter().any(|c| c.user_id == user)
            || !seen.insert(user)
        {
            return None;
        }
        failed.push(user);
    }
    Some((id, failed))
}
fn group_id(f: &Flow, id: i64, v: &Value) -> Option<i64> {
    if kind(v) != "chat"
        || v["id"].as_i64() != Some(id)
        || kind(&v["type"]) != "chatTypeBasicGroup"
        || v["title"].as_str() != Some(f.spec.as_ref()?.title.as_str())
        || v["message_auto_delete_time"].as_i64() != Some(0)
    {
        return None;
    }
    v["type"]["basic_group_id"].as_i64().filter(|group| {
        (1..=BASIC_GROUP_ID_MAX).contains(group) && id.checked_neg() == Some(*group)
    })
}
fn roster_verified(f: &Flow, v: &Value) -> bool {
    let Some(spec) = &f.spec else {
        return false;
    };
    if kind(v) != "basicGroupFullInfo" || v["creator_user_id"].as_i64() != Some(f.owner) {
        return false;
    }
    let Some(members) = v["members"].as_array() else {
        return false;
    };
    let expected = spec
        .selected
        .iter()
        .filter(|c| !f.failed.contains(&c.user_id))
        .map(|c| c.user_id)
        .chain([f.owner])
        .collect::<HashSet<_>>();
    let mut actual = HashSet::new();
    for row in members {
        let Some(person) = row["member_id"]["user_id"]
            .as_i64()
            .filter(|id| valid_id(*id))
        else {
            return false;
        };
        if kind(row) != "chatMember"
            || kind(&row["member_id"]) != "messageSenderUser"
            || !actual.insert(person)
        {
            return false;
        }
        let status = &row["status"];
        if person == f.owner {
            if kind(status) != "chatMemberStatusCreator"
                || status["is_member"] != true
                || status["is_anonymous"] != false
            {
                return false;
            }
        } else if kind(status) != "chatMemberStatusMember"
            || status["member_until_date"].as_i64() != Some(0)
        {
            return false;
        }
    }
    actual == expected
}
impl State {
    pub(super) fn contact_group_scope(&self) -> bool {
        self.ready_for_actions()
            && self.native_visibility_identity().is_some()
            && !self.search.export_scope_blocked()
            && !self.settings.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.folder_creation.active()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.text_edit.active()
            && !self.text_delivery.switch_busy()
            && !self.poll_voters.active()
            && !self.poll_creation.switch_busy()
            && !self.polls.switch_busy()
            && !self.forwarding.switch_busy()
            && !self.reactions.switch_busy()
            && !self.organization.switch_busy()
            && !self.scoped_sends.switch_busy()
            && !self.jobs.active_transfers()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.voice_record.active_work()
            && !self.locations.active()
            && !self.contact_cards.active_work()
            && !self.cache_removal.busy()
    }
    fn group_creation_current(&self, f: &Flow) -> bool {
        f.permit.current(f.generation)
            && self.contact_group_scope()
            && !self.member_add.active()
            && self.native_visibility_identity() == Some(f.owner)
            && self.group_contacts_current(
                f.directory,
                f.spec.as_ref().map_or(&f.candidates, |s| &s.selected),
            )
    }
    fn finish_group_creation(&mut self, outcome: Outcome) {
        let Some(f) = self.group_creation.flow.take() else {
            return;
        };
        f.permit.revoke();
        let generation = f.generation;
        self.take_queued_requests(
            |r| matches!(r,Request::GroupCreate(op) if op.generation==generation),
        );
        self.pending
            .retain(|_, r| !matches!(r, Request::GroupCreate(op) if op.generation==generation));
        if matches!(outcome, Outcome::Unknown(_)) {
            self.group_creation.locked = true;
        }
        self.events.push_back(Event::GroupCreation(E::Result {
            generation,
            outcome,
        }));
    }
    pub(super) fn close_group_creation_session(&mut self) {
        if let Some(f) = &self.group_creation.flow {
            self.finish_group_creation(if f.dispatched { Outcome::Unknown("Session closed before group creation was verified. Inspect Telegram before another attempt.".into()) }
            else { Outcome::Rejected("Session closed before submission.".into()) });
        }
    }
    pub(super) fn tick_group_creation(&mut self) {
        let Some(f) = &self.group_creation.flow else {
            return;
        };
        if f.dispatched {
            if self.native_visibility_identity() != Some(f.owner) || Instant::now() >= f.deadline {
                self.finish_group_creation(Outcome::Unknown("Telegram did not verify group creation. Inspect the chat list; do not repeat this request.".into()));
            }
        } else if !self.group_creation_current(f)
            || (f.phase != Phase::Ready && Instant::now() >= f.deadline)
        {
            self.finish_group_creation(Outcome::Rejected(
                "The group review changed or expired before submission.".into(),
            ));
        }
    }
    pub(super) fn group_creation_competing(&mut self, cmd: &crate::Command) {
        if self
            .group_creation
            .flow
            .as_ref()
            .is_some_and(|f| !f.dispatched)
            && !matches!(
                cmd,
                crate::Command::Typing(_)
                    | crate::Command::ReadReceipts(_)
                    | crate::Command::ContentOpen(_)
            )
            && (cmd.requires_chat_scope()
                || cmd.invalidates_media_export()
                || matches!(
                    cmd,
                    crate::Command::Shutdown
                        | crate::Command::SignOut
                        | crate::Command::CloseForProfileSwitch { .. }
                ))
        {
            self.finish_group_creation(Outcome::Rejected(
                "Group creation cancelled before submission.".into(),
            ));
        }
    }
    fn group_creation_request(&mut self, step: Step) {
        let Some(f) = self.group_creation.flow.as_mut() else {
            return;
        };
        let Some(raw) = body(f, step) else {
            return;
        };
        let generation = f.generation;
        f.phase = Phase::Queued(step);
        f.deadline = Instant::now() + TIMEOUT;
        self.request(Request::GroupCreate(Op { generation, step }), raw);
    }
    pub(super) fn group_creation_command(&mut self, c: C) {
        self.tick_group_creation();
        match c {
            C::Open {
                generation,
                directory,
                visible,
                permit,
            } => {
                if let Some(f) = self
                    .group_creation
                    .flow
                    .as_ref()
                    .filter(|f| f.generation == generation)
                {
                    if !f.permit.same(&permit) {
                        permit.revoke();
                    }
                    return;
                }
                let deny = |this: &mut State| {
                    permit.revoke();
                    this.events.push_back(Event::GroupCreation(E::Ready {
                        generation,
                        result: Err(
                            "Choose from currently loaded, identifiable saved contacts.".into()
                        ),
                    }));
                };
                if generation == 0
                    || generation <= self.group_creation.latest
                    || self.group_creation.busy()
                    || !permit.current(generation)
                    || !self.contact_group_scope()
                    || self.member_add.active()
                    || visible.is_empty()
                    || visible.len() > gc::MAX_CANDIDATES
                    || visible
                        .iter()
                        .map(|c| c.user_id)
                        .collect::<HashSet<_>>()
                        .len()
                        != visible.len()
                {
                    deny(self);
                    return;
                }
                let candidates = visible
                    .into_iter()
                    .filter(|c| self.group_contacts_current(directory, std::slice::from_ref(c)))
                    .collect::<Vec<_>>();
                if candidates.is_empty() {
                    deny(self);
                    return;
                }
                self.group_creation.latest = generation;
                self.group_creation.flow = Some(Flow {
                    generation,
                    directory,
                    owner: self.native_visibility_identity().unwrap(),
                    permit,
                    candidates: candidates.clone(),
                    spec: None,
                    phase: Phase::Ready,
                    dispatched: false,
                    deadline: Instant::now(),
                    existing: HashSet::new(),
                    failed: vec![],
                });
                self.stop_typing();
                self.events.push_back(Event::GroupCreation(E::Ready {
                    generation,
                    result: Ok(Review {
                        directory,
                        chosen_limit: gc::MAX_SELECTED.min(candidates.len()),
                        candidates,
                    }),
                }));
            }
            C::Confirm {
                generation,
                permit,
                title,
                selected,
            } => {
                let Some(f) = self.group_creation.flow.as_ref().filter(|f| {
                    f.generation == generation && f.phase == Phase::Ready && f.permit.same(&permit)
                }) else {
                    return;
                };
                if !self.group_creation_current(f)
                    || !gc::valid_title(&title)
                    || selected.is_empty()
                    || selected.len() > gc::MAX_SELECTED
                    || selected
                        .iter()
                        .map(|c| c.user_id)
                        .collect::<HashSet<_>>()
                        .len()
                        != selected.len()
                    || selected.iter().any(|c| !f.candidates.contains(c))
                {
                    self.finish_group_creation(Outcome::Rejected(
                        "The group title or selected people no longer match the review.".into(),
                    ));
                    return;
                }
                let selected = f
                    .candidates
                    .iter()
                    .filter(|c| selected.contains(c))
                    .cloned()
                    .collect();
                self.group_creation.flow.as_mut().unwrap().spec = Some(Spec { title, selected });
                self.group_creation_request(Step::Person(0));
            }
            C::Cancel { generation } => {
                if self
                    .group_creation
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.generation == generation && !f.dispatched)
                {
                    self.finish_group_creation(Outcome::Rejected(
                        "Group creation cancelled before submission.".into(),
                    ));
                }
            }
        }
    }
    pub(super) fn allow_group_creation_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|v| v.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::GroupCreate(op)) = self.pending.get(&tag) else {
            return false;
        };
        let op = *op;
        let allowed = self.group_creation.flow.as_ref().is_some_and(|f| {
            if f.generation != op.generation || f.phase != Phase::Queued(op.step) {
                return false;
            }
            let Some(mut expected) = body(f, op.step) else {
                return false;
            };
            expected["@extra"] = raw["@extra"].clone();
            if &expected != raw {
                return false;
            }
            if f.dispatched {
                self.native_visibility_identity() == Some(f.owner)
            } else {
                self.group_creation_current(f)
                    && (op.step != Step::Create || f.permit.claim(f.generation))
            }
        });
        if !allowed {
            let outcome = if self
                .group_creation
                .flow
                .as_ref()
                .is_some_and(|f| f.dispatched)
            {
                Outcome::Unknown("The new group could not be verified.".into())
            } else {
                Outcome::Rejected("The current review no longer authorizes group creation.".into())
            };
            self.finish_group_creation(outcome);
            self.pending.remove(&tag);
            return false;
        }
        let f = self.group_creation.flow.as_mut().unwrap();
        f.phase = Phase::Wire(op.step);
        if op.step == Step::Create {
            f.dispatched = true;
            f.existing = self.chats.keys().copied().collect();
        }
        true
    }
    pub(super) fn group_creation_reply(&mut self, op: Op, v: &Value) {
        let Some(f) = self
            .group_creation
            .flow
            .as_ref()
            .filter(|f| f.generation == op.generation && f.phase == Phase::Wire(op.step))
        else {
            return;
        };
        match op.step {
            Step::Person(i) => {
                let Some(c) = f.spec.as_ref().and_then(|s| s.selected.get(i)) else {
                    return;
                };
                if !self.group_creation_current(f) || !self.group_contact_matches(c, v) {
                    self.finish_group_creation(Outcome::Rejected(
                        "A selected contact changed; no group was requested.".into(),
                    ));
                    return;
                }
                self.group_creation_request(if i + 1 == f.spec.as_ref().unwrap().selected.len() {
                    Step::Create
                } else {
                    Step::Person(i + 1)
                });
            }
            Step::Create => {
                if kind(v) == "error"
                    && matches!(v["code"].as_i64(), Some(400 | 403))
                    && v["message"].is_string()
                {
                    self.finish_group_creation(Outcome::Rejected(
                        "Telegram rejected group creation.".into(),
                    ));
                    return;
                }
                let Some((chat, failed)) = created(f, v) else {
                    self.finish_group_creation(Outcome::Unknown(
                        "Telegram did not return a verified new group identity. Do not repeat."
                            .into(),
                    ));
                    return;
                };
                self.group_creation.flow.as_mut().unwrap().failed = failed;
                self.group_creation_request(Step::Chat(chat));
            }
            Step::Chat(chat) => {
                let Some(id) = group_id(f, chat, v) else {
                    self.finish_group_creation(Outcome::Unknown(
                        "The created group title or identity could not be verified.".into(),
                    ));
                    return;
                };
                self.group_creation_request(Step::Roster(id));
            }
            Step::Roster(_) => {
                if !roster_verified(f, v) {
                    self.finish_group_creation(Outcome::Unknown("A group may have been created, but Telegram did not verify its membership. Check the chat list.".into()));
                    return;
                }
                let s = f.spec.as_ref().unwrap();
                let not_added = s
                    .selected
                    .iter()
                    .filter(|c| f.failed.contains(&c.user_id))
                    .map(gc::label)
                    .collect::<Vec<_>>();
                self.finish_group_creation(Outcome::Created {
                    title: s.title.clone(),
                    added: s.selected.len() - not_added.len(),
                    not_added,
                });
            }
        }
    }
}
