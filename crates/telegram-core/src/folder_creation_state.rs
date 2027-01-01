//! Native one-shot create; Telegram remains the only source of folder order.
//! Never add/move/pin chats or publish an optimistic list entry.
use super::{Request, State, kind};
use crate::{
    ChatList, Event,
    folder_creation::{self, Candidate, Command as C, Event as E, Outcome, Permit, Review},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Count(bool),
    Chosen(bool),
    Create,
    Verify(i32),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Op {
    generation: u64,
    step: Step,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Read(Step),
    Ready,
    Queued,
    Wire,
    VerifyQueued(i32),
    Verify(i32),
}
struct Specification {
    name: String,
    ids: Vec<i64>,
}
struct Flow {
    generation: u64,
    permit: Permit,
    list: ChatList,
    owner: i64,
    stamp: (u64, u64, Vec<i32>),
    candidates: Vec<Candidate>,
    chosen_limit: usize,
    spec: Option<Specification>,
    phase: Phase,
    deadline: Instant,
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
    pub(super) fn busy(&self) -> bool {
        self.locked || self.flow.is_some()
    }
    fn dispatched(f: &Flow) -> bool {
        matches!(
            f.phase,
            Phase::Wire | Phase::VerifyQueued(_) | Phase::Verify(_)
        )
    }
}
fn option(v: &Value) -> Option<usize> {
    if kind(v) != "optionValueInteger" {
        return None;
    }
    v["value"]
        .as_i64()
        .or_else(|| v["value"].as_str()?.parse().ok())
        .filter(|i| (1..=i32::MAX as i64).contains(i))
        .and_then(|i| usize::try_from(i).ok())
}
fn name_wire(name: &str) -> Value {
    json!({"@type":"chatFolderName","text":{"@type":"formattedText","text":name,"entities":[]},"animate_custom_emoji":false})
}
fn simple_body(s: &Specification) -> Value {
    json!({"@type":"chatFolder","name":name_wire(&s.name),"icon":null,"color_id":-1,
    "is_shareable":false,"pinned_chat_ids":[],"included_chat_ids":s.ids,"excluded_chat_ids":[],
    "exclude_muted":false,"exclude_read":false,"exclude_archived":false,
    "include_contacts":false,"include_non_contacts":false,"include_bots":false,"include_groups":false,"include_channels":false})
}
fn body(f: &Flow, step: Step) -> Option<Value> {
    Some(match step {
        Step::Count(_) => json!({"@type":"getOption","name":"chat_folder_count_max"}),
        Step::Chosen(_) => json!({"@type":"getOption","name":"chat_folder_chosen_chat_count_max"}),
        Step::Create => json!({"@type":"createChatFolder","folder":simple_body(f.spec.as_ref()?)}),
        Step::Verify(id) => json!({"@type":"getChatFolder","chat_folder_id":id}),
    })
}
fn returned_id(f: &Flow, v: &Value) -> Option<i32> {
    let spec = f.spec.as_ref()?;
    let id = i32::try_from(v["id"].as_i64()?)
        .ok()
        .filter(|i| *i > 0 && !f.stamp.2.contains(i))?;
    (kind(v) == "chatFolderInfo"
        && v["name"] == name_wire(&spec.name)
        && v["color_id"].as_i64() == Some(-1)
        && v["is_shareable"] == false
        && v["has_my_invite_links"] == false)
        .then_some(id)
}
fn verified(s: &Specification, v: &Value) -> bool {
    if kind(v) != "chatFolder"
        || v["name"] != name_wire(&s.name)
        || v["color_id"].as_i64() != Some(-1)
        || v["is_shareable"] != false
    {
        return false;
    }
    let Some(ids) = v["included_chat_ids"]
        .as_array()
        .and_then(|a| a.iter().map(Value::as_i64).collect::<Option<Vec<_>>>())
    else {
        return false;
    };
    let distinct = ids.iter().copied().collect::<HashSet<_>>();
    ids.len() == s.ids.len()
        && distinct.len() == ids.len()
        && distinct == s.ids.iter().copied().collect()
        && ["pinned_chat_ids", "excluded_chat_ids"]
            .iter()
            .all(|k| v[*k].as_array().is_some_and(Vec::is_empty))
        && [
            "exclude_muted",
            "exclude_read",
            "exclude_archived",
            "include_contacts",
            "include_non_contacts",
            "include_bots",
            "include_groups",
            "include_channels",
        ]
        .iter()
        .all(|k| v[*k] == false)
}
impl State {
    fn folder_scope(&self, list: ChatList) -> bool {
        self.ready_for_actions()
            && !self.group_creation.active()
            && !self.member_add.active()
            && self.native_visibility_identity().is_some()
            && self.lists.folder_creation_stamp(list).is_some()
            && !self.search.export_scope_blocked()
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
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
    fn folder_candidate(&self, list: ChatList, chat: i64) -> Option<Candidate> {
        if chat == 0
            || chat.unsigned_abs() > ((1u64 << 53) - 1)
            || self.lists.forward_stamp(list, chat).is_none()
            || self.access.global_search_scope(chat) != Some((true, false))
        {
            return None;
        }
        let title = &self.chats.get(&chat)?.title;
        (!title.trim().is_empty() && title.len() <= 4096 && !title.chars().any(char::is_control))
            .then(|| Candidate {
                chat,
                title: title.clone(),
            })
    }
    fn folder_current(&self, f: &Flow) -> bool {
        f.permit.current(f.generation)
            && self.folder_scope(f.list)
            && self.native_visibility_identity() == Some(f.owner)
            && self.lists.folder_creation_stamp(f.list).as_ref() == Some(&f.stamp)
            && f.candidates
                .iter()
                .filter(|c| f.spec.as_ref().is_none_or(|s| s.ids.contains(&c.chat)))
                .all(|c| self.folder_candidate(f.list, c.chat).as_ref() == Some(c))
    }
    fn folder_finish(&mut self, outcome: Outcome) {
        let Some(f) = self.folder_creation.flow.take() else {
            return;
        };
        f.permit.revoke();
        let generation = f.generation;
        self.take_queued_requests(
            |r| matches!(r,Request::FolderCreate(op) if op.generation==generation),
        );
        self.pending
            .retain(|_, r| !matches!(r,Request::FolderCreate(op) if op.generation==generation));
        if matches!(outcome, Outcome::Unknown(_)) {
            self.folder_creation.locked = true;
        }
        self.events.push_back(Event::FolderCreation(E::Result {
            generation,
            outcome,
        }));
    }
    pub(super) fn close_folder_creation_session(&mut self) {
        if let Some(f) = &self.folder_creation.flow {
            self.folder_finish(if Creating::dispatched(f){Outcome::Unknown("Session closed before folder creation could be verified. Do not repeat automatically.".into())}else{Outcome::Rejected("Session closed before submission.".into())});
        }
    }
    pub(super) fn tick_folder_creation(&mut self) {
        let Some(f) = self.folder_creation.flow.as_ref() else {
            return;
        };
        if Creating::dispatched(f) {
            if Instant::now() >= f.deadline || self.native_visibility_identity() != Some(f.owner) {
                self.folder_finish(Outcome::Unknown("Telegram did not verify the created folder. Inspect the folder list before retrying.".into()));
            }
        } else if !self.folder_current(f)
            || (f.phase != Phase::Ready && Instant::now() >= f.deadline)
        {
            self.folder_finish(Outcome::Rejected(
                "The folder review changed or expired before submission.".into(),
            ));
        }
    }
    pub(super) fn folder_creation_competing(&mut self, c: &crate::Command) {
        if self
            .folder_creation
            .flow
            .as_ref()
            .is_some_and(|f| !Creating::dispatched(f))
            && !matches!(
                c,
                crate::Command::Typing(_)
                    | crate::Command::ReadReceipts(_)
                    | crate::Command::ContentOpen(_)
            )
            && (c.requires_chat_scope()
                || c.invalidates_media_export()
                || matches!(
                    c,
                    crate::Command::SignOut
                        | crate::Command::Shutdown
                        | crate::Command::CloseForProfileSwitch { .. }
                ))
        {
            self.folder_finish(Outcome::Rejected(
                "Folder review dismissed before submission.".into(),
            ));
        }
    }
    fn folder_request(&mut self, step: Step) {
        let Some(f) = self.folder_creation.flow.as_mut() else {
            return;
        };
        f.deadline = Instant::now() + Duration::from_secs(30);
        f.phase = match step {
            Step::Create => Phase::Queued,
            Step::Verify(id) => Phase::VerifyQueued(id),
            _ => Phase::Read(step),
        };
        let op = Op {
            generation: f.generation,
            step,
        };
        if let Some(v) = body(f, step) {
            self.request(Request::FolderCreate(op), v);
        }
    }
    pub(super) fn folder_creation_command(&mut self, c: C) {
        self.tick_folder_creation();
        match c {
            C::Open {
                generation,
                list,
                visible,
                permit,
            } => {
                if let Some(old) = self
                    .folder_creation
                    .flow
                    .as_ref()
                    .filter(|f| f.generation == generation)
                {
                    if !old.permit.same(&permit) {
                        permit.revoke();
                    }
                    return;
                }
                let deny = |this: &mut State, reason: &str| {
                    permit.revoke();
                    this.events.push_back(Event::FolderCreation(E::Ready {
                        generation,
                        result: Err(reason.into()),
                    }));
                };
                if generation == 0
                    || generation <= self.folder_creation.latest
                    || !permit.current(generation)
                    || self.folder_creation.busy()
                    || !self.folder_scope(list)
                    || visible.is_empty()
                    || visible.len() > folder_creation::MAX_CANDIDATES
                    || visible.iter().copied().collect::<HashSet<_>>().len() != visible.len()
                {
                    deny(self, "Folder creation is unavailable here.");
                    return;
                }
                let candidates = visible
                    .into_iter()
                    .filter_map(|chat| self.folder_candidate(list, chat))
                    .collect::<Vec<_>>();
                if candidates.is_empty() {
                    deny(self, "No already loaded ordinary chats are available.");
                    return;
                }
                self.folder_creation.latest = generation;
                self.folder_creation.flow = Some(Flow {
                    generation,
                    permit,
                    list,
                    owner: self.native_visibility_identity().unwrap(),
                    stamp: self.lists.folder_creation_stamp(list).unwrap(),
                    candidates,
                    chosen_limit: 0,
                    spec: None,
                    phase: Phase::Ready,
                    deadline: Instant::now(),
                });
                self.stop_typing();
                self.folder_request(Step::Count(false));
            }
            C::Confirm {
                generation,
                permit,
                name,
                included,
            } => {
                let Some(f) = self.folder_creation.flow.as_ref().filter(|f| {
                    f.generation == generation && f.phase == Phase::Ready && f.permit.same(&permit)
                }) else {
                    return;
                };
                if !self.folder_current(f)
                    || !folder_creation::valid_name(&name)
                    || included.is_empty()
                    || included.len() > f.chosen_limit
                    || included.iter().copied().collect::<HashSet<_>>().len() != included.len()
                    || included
                        .iter()
                        .any(|id| !f.candidates.iter().any(|c| c.chat == *id))
                {
                    self.folder_finish(Outcome::Rejected(
                        "The folder name or selected chats no longer match the review.".into(),
                    ));
                    return;
                }
                // Stable reviewed display order, not guessed native rank.
                let ids = f
                    .candidates
                    .iter()
                    .filter(|c| included.contains(&c.chat))
                    .map(|c| c.chat)
                    .collect();
                self.folder_creation.flow.as_mut().unwrap().spec =
                    Some(Specification { name, ids });
                self.folder_request(Step::Count(true));
            }
            C::Cancel { generation } => {
                if self
                    .folder_creation
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.generation == generation && !Creating::dispatched(f))
                {
                    self.folder_finish(Outcome::Rejected(
                        "Folder creation cancelled before submission.".into(),
                    ));
                }
            }
        }
    }
    pub(super) fn allow_folder_creation_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::FolderCreate(op)) = self.pending.get(&tag) else {
            return false;
        };
        let op = *op;
        let allowed = self.folder_creation.flow.as_ref().is_some_and(|f| {
            if f.generation != op.generation {
                return false;
            }
            let Some(mut expected) = body(f, op.step) else {
                return false;
            };
            expected["@extra"] = raw["@extra"].clone();
            if &expected != raw {
                return false;
            }
            match op.step {
                Step::Create => {
                    f.phase == Phase::Queued
                        && self.folder_current(f)
                        && f.permit.claim(f.generation)
                }
                Step::Verify(id) => {
                    f.phase == Phase::VerifyQueued(id)
                        && self.native_visibility_identity() == Some(f.owner)
                }
                _ => f.phase == Phase::Read(op.step) && self.folder_current(f),
            }
        });
        if !allowed {
            let outcome = if self
                .folder_creation
                .flow
                .as_ref()
                .is_some_and(Creating::dispatched)
            {
                Outcome::Unknown("The created folder could not be verified.".into())
            } else {
                Outcome::Rejected("Folder review no longer owns the native request.".into())
            };
            self.folder_finish(outcome);
            self.pending.remove(&tag);
            return false;
        }
        if let Some(f) = self.folder_creation.flow.as_mut() {
            match op.step {
                Step::Create => f.phase = Phase::Wire,
                Step::Verify(id) => f.phase = Phase::Verify(id),
                _ => {}
            }
        }
        true
    }
    pub(super) fn folder_creation_reply(&mut self, op: Op, v: &Value) {
        let Some(f) = self
            .folder_creation
            .flow
            .as_ref()
            .filter(|f| f.generation == op.generation)
        else {
            return;
        };
        match op.step {
            Step::Count(confirm) if f.phase == Phase::Read(op.step) => {
                if !self.folder_current(f) || !option(v).is_some_and(|max| f.stamp.2.len() < max) {
                    self.folder_finish(Outcome::Rejected(
                        "Telegram could not verify another folder is available.".into(),
                    ));
                    return;
                }
                self.folder_request(Step::Chosen(confirm));
            }
            Step::Chosen(confirm) if f.phase == Phase::Read(op.step) => {
                let Some(max) = option(v).filter(|_| self.folder_current(f)) else {
                    self.folder_finish(Outcome::Rejected(
                        "Telegram did not verify its chosen-chat limit.".into(),
                    ));
                    return;
                };
                if confirm {
                    if !f
                        .spec
                        .as_ref()
                        .is_some_and(|s| !s.ids.is_empty() && s.ids.len() <= max)
                    {
                        self.folder_finish(Outcome::Rejected(
                            "The chosen-chat limit changed.".into(),
                        ));
                        return;
                    }
                    self.folder_request(Step::Create)
                } else {
                    let f = self.folder_creation.flow.as_mut().unwrap();
                    f.phase = Phase::Ready;
                    f.chosen_limit = max.min(f.candidates.len());
                    self.events.push_back(Event::FolderCreation(E::Ready {
                        generation: f.generation,
                        result: Ok(Review {
                            generation: f.generation,
                            list: f.list,
                            chosen_limit: f.chosen_limit,
                            candidates: f.candidates.clone(),
                        }),
                    }));
                }
            }
            Step::Create if f.phase == Phase::Wire => {
                if kind(v) == "error"
                    && matches!(v["code"].as_i64(), Some(400 | 403))
                    && v["message"].is_string()
                {
                    self.folder_finish(Outcome::Rejected(
                        "Telegram rejected folder creation.".into(),
                    ));
                    return;
                }
                if let Some(id) = returned_id(f, v) {
                    self.folder_request(Step::Verify(id))
                } else {
                    self.folder_finish(Outcome::Unknown("Telegram did not verify the created folder identity. Do not repeat automatically.".into()));
                }
            }
            Step::Verify(id) if f.phase == Phase::Verify(id) => {
                if let Some(s) = f.spec.as_ref().filter(|s| verified(s, v)) {
                    self.folder_finish(Outcome::Created {
                        folder_id: id,
                        name: s.name.clone(),
                    });
                } else {
                    self.folder_finish(Outcome::Unknown("Folder creation may have succeeded, but the selected chats were not verified.".into()));
                }
            }
            _ => {}
        }
    }
}
