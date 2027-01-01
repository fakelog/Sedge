//! Native group profile information and a single exactly reviewed field write.
//! Keep the physically dispatched owner until its own acknowledgment settles.
use super::{Request, State, kind, number};
use crate::{
    ChatList, Event,
    group_info::{Command as C, Event as E, Field, Info, Outcome, Review},
    members::{MemberKind as K, MemberTarget},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);
const REVIEW_TIME: Duration = Duration::from_secs(180);
const CHANGED: &str =
    "The group information or your permission changed. Refresh before reviewing another change.";
const UNKNOWN: &str = "Telegram did not verify this change. Refresh to inspect the current information; nothing will be retried automatically.";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Owner,
    Admin,
    Member,
    Restricted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Authority {
    role: Role,
    editable: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    info: Info,
    authority: Authority,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Browse,
    Review,
    Confirm,
    Verify,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Chat,
    Group,
    Full,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Read(Phase, Step),
    Ready,
    Reviewed,
    Queued,
    Wire,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    generation: u64,
    stage: Stage,
}
#[derive(Default)]
struct Read {
    title: Option<String>,
    authority: Option<Authority>,
    description: Option<String>,
}
struct Flow {
    chat: i64,
    generation: u64,
    view_generation: u64,
    list: ChatList,
    owner: i64,
    target: MemberTarget,
    stage: Stage,
    deadline: Instant,
    base: Option<Snapshot>,
    review: Option<Review>,
    read: Read,
    observed: Read,
    closed: bool,
    uncertain: bool,
}
#[derive(Default)]
pub(super) struct GroupInfo {
    latest: u64,
    token: u64,
    flow: Option<Flow>,
}

fn text(v: &Value, field: Field) -> Option<String> {
    let text = v.as_str()?;
    field.valid(text).then(|| text.to_owned())
}
fn title(v: &Value, chat: i64, target: MemberTarget) -> Option<String> {
    if kind(v) != "chat" || v["id"].as_i64() != Some(chat) {
        return None;
    }
    let t = &v["type"];
    let same = match target.kind {
        K::BasicGroup => {
            kind(t) == "chatTypeBasicGroup" && t["basic_group_id"].as_i64() == Some(target.group)
        }
        _ => {
            kind(t) == "chatTypeSupergroup"
                && t["supergroup_id"].as_i64() == Some(target.group)
                && t["is_channel"].as_bool() == Some(target.kind == K::Channel)
        }
    };
    same.then(|| text(&v["title"], Field::Title)).flatten()
}
fn authority(v: &Value, target: MemberTarget) -> Option<Authority> {
    if v["id"].as_i64() != Some(target.group) {
        return None;
    }
    let ordinary = match target.kind {
        K::BasicGroup
            if kind(v) == "basicGroup"
                && v["is_active"] == true
                && v["upgraded_to_supergroup_id"].as_i64() == Some(0) =>
        {
            true
        }
        K::Supergroup | K::Channel
            if kind(v) == "supergroup"
                && v["is_channel"].as_bool() == Some(target.kind == K::Channel)
                && v["is_direct_messages_group"] == false =>
        {
            let forum = v["is_forum"].as_bool()?;
            let broadcast = v["is_broadcast_group"].as_bool()?;
            target.kind == K::Supergroup && !forum && !broadcast
        }
        _ => return None,
    };
    let status = &v["status"];
    let (role, change) = match kind(status) {
        "chatMemberStatusCreator" if status["is_member"] == true => {
            let anonymous = status["is_anonymous"].as_bool()?;
            if target.kind == K::BasicGroup && anonymous {
                return None;
            }
            (Role::Owner, true)
        }
        "chatMemberStatusAdministrator" if kind(&status["rights"]) == "chatAdministratorRights" => {
            (Role::Admin, status["rights"]["can_change_info"].as_bool()?)
        }
        "chatMemberStatusMember" => (Role::Member, false),
        "chatMemberStatusRestricted"
            if target.kind == K::Supergroup && status["is_member"] == true =>
        {
            (Role::Restricted, false)
        }
        _ => return None,
    };
    Some(Authority {
        role,
        editable: ordinary && change,
    })
}
fn description(v: &Value, k: K) -> Option<String> {
    let valid = if k == K::BasicGroup {
        kind(v) == "basicGroupFullInfo"
    } else {
        kind(v) == "supergroupFullInfo"
    };
    valid
        .then(|| text(&v["description"], Field::Description))
        .flatten()
}
impl Flow {
    fn expected(&self) -> Option<Snapshot> {
        let mut base = self.base.clone()?;
        if matches!(self.stage, Stage::Read(Phase::Verify, _) | Stage::Wire) {
            let r = self.review.as_ref()?;
            base.info = base.info.with_value(r.field, r.after.clone());
        }
        Some(base)
    }
    fn snapshot(&self) -> Option<Snapshot> {
        let authority = self.read.authority?;
        Some(Snapshot {
            authority,
            info: Info {
                kind: self.target.kind,
                title: self.read.title.clone()?,
                description: self.read.description.clone()?,
                editable: authority.editable,
            },
        })
    }
}
impl State {
    pub(super) fn group_info_open(&self) -> bool {
        self.group_info.flow.is_some()
    }
    fn group_context(&self, chat: i64) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && !self.view.anchored
            && !self.receipt_organization_blocked(chat)
            && !self.settings_workspace_open()
            && !self.contacts_workspace_open()
            && !self.person_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.schedule_edit_native_write_pending()
            && !self.search.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.voice_record.active_work()
            && !self.contact_cards.active()
            && !self.locations.active_review()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.jobs.active_transfers()
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
            && !self.advanced_text_busy(chat)
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
    }
    fn group_info_current(&self, f: &Flow) -> bool {
        !f.closed
            && self.group_context(f.chat)
            && self.access.known_own_user() == Some(f.owner)
            && self.view.chat == f.chat
            && self.view.generation == f.view_generation
            && self.lists.active() == f.list
            && self.access.member_target(f.chat) == Some(f.target)
    }
    fn group_event(&mut self, e: E) {
        self.events.push_back(Event::GroupInfo(e));
    }
    fn group_clear_requests(&mut self, g: u64) {
        self.take_queued_requests(|r| matches!(r,Request::GroupInfo(o)if o.generation==g));
        self.pending
            .retain(|_, r| !matches!(r,Request::GroupInfo(o)if o.generation==g));
    }
    fn group_finish(&mut self, outcome: Outcome) {
        let Some(f) = self.group_info.flow.take() else {
            return;
        };
        self.group_clear_requests(f.generation);
        self.events.retain(|e|!matches!(e,Event::GroupInfo(E::Ready{generation,..}|E::Review{generation,..}|E::Settled{generation,..})if *generation==f.generation));
        if f.closed {
            return;
        }
        if let Stage::Read(Phase::Browse, _) = f.stage {
            let reason = match outcome {
                Outcome::Rejected(s) | Outcome::Unverified(s) => s,
                _ => "Group information could not be loaded.".into(),
            };
            self.group_event(E::Ready {
                chat_id: f.chat,
                generation: f.generation,
                result: Err(reason),
            });
        } else {
            self.group_event(E::Settled {
                chat_id: f.chat,
                generation: f.generation,
                outcome,
            });
        }
    }
    pub(super) fn close_group_info_scope(&mut self) {
        let Some(f) = self.group_info.flow.as_mut() else {
            return;
        };
        if f.stage == Stage::Wire {
            // No more reads or writes after leaving. The old write request
            // retains its exact owner until its reply or deadline.
            f.closed = true;
            f.uncertain = true;
            let g = f.generation;
            self.events.retain(|e|!matches!(e,Event::GroupInfo(E::Ready{generation,..}|E::Review{generation,..}|E::Settled{generation,..})if *generation==g));
            return;
        }
        f.closed = true;
        self.group_finish(Outcome::Rejected(
            "The group information was closed.".into(),
        ));
    }
    pub(super) fn close_group_info_session(&mut self) {
        if let Some(f) = self.group_info.flow.as_mut() {
            f.closed = true;
        }
        self.group_finish(Outcome::Unverified(UNKNOWN.into()));
    }
    pub(super) fn recheck_group_info_scope(&mut self) {
        if self
            .group_info
            .flow
            .as_ref()
            .is_some_and(|f| !f.closed && !self.group_info_current(f))
        {
            self.close_group_info_scope();
        }
    }
    fn group_read(&mut self, phase: Phase) {
        let Some(f) = self.group_info.flow.as_mut() else {
            return;
        };
        f.read = Read::default();
        f.observed = Read::default();
        self.group_request(Stage::Read(phase, Step::Chat));
    }
    fn group_request(&mut self, stage: Stage) {
        let f = self.group_info.flow.as_mut().expect("group info scope");
        f.stage = stage;
        f.deadline = Instant::now() + WAIT;
        let request = match stage {
            Stage::Read(_, Step::Chat) => json!({"@type":"getChat","chat_id":f.chat}),
            Stage::Read(_, Step::Group) if f.target.kind == K::BasicGroup => {
                json!({"@type":"getBasicGroup","basic_group_id":f.target.group})
            }
            Stage::Read(_, Step::Group) => {
                json!({"@type":"getSupergroup","supergroup_id":f.target.group})
            }
            Stage::Read(_, Step::Full) if f.target.kind == K::BasicGroup => {
                json!({"@type":"getBasicGroupFullInfo","basic_group_id":f.target.group})
            }
            Stage::Read(_, Step::Full) => {
                json!({"@type":"getSupergroupFullInfo","supergroup_id":f.target.group})
            }
            Stage::Queued => {
                let r = f.review.as_ref().expect("reviewed field");
                match r.field {
                    Field::Title => {
                        json!({"@type":"setChatTitle","chat_id":f.chat,"title":r.after})
                    }
                    Field::Description => {
                        json!({"@type":"setChatDescription","chat_id":f.chat,"description":r.after})
                    }
                }
            }
            _ => unreachable!(),
        };
        let op = Operation {
            generation: f.generation,
            stage,
        };
        self.request(Request::GroupInfo(op), request);
    }
    pub(super) fn group_info_command(&mut self, c: C) {
        match c {
            C::Browse {
                chat_id,
                generation,
            } => {
                if generation == 0 || generation <= self.group_info.latest {
                    return;
                }
                self.group_info.latest = generation;
                if self
                    .group_info
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.stage == Stage::Wire)
                {
                    self.group_event(E::Ready {
                        chat_id,
                        generation,
                        result: Err("A previous group change is still awaiting Telegram.".into()),
                    });
                    return;
                }
                self.close_group_info_scope();
                let (Some(target), Some(owner)) = (
                    self.access.member_target(chat_id),
                    self.access.known_own_user(),
                ) else {
                    self.group_event(E::Ready {
                        chat_id,
                        generation,
                        result: Err("The group identity is unavailable.".into()),
                    });
                    return;
                };
                if !self.group_context(chat_id) || self.view.chat != chat_id {
                    self.group_event(E::Ready{chat_id,generation,result:Err("Return to the eligible group conversation after current reviewed actions settle.".into())});
                    return;
                }
                self.suspend_sponsored_scope();
                self.revoke_organization_review();
                self.view.selection = None;
                self.view.selection_epoch = self.view.selection_epoch.saturating_add(1);
                self.group_info.flow = Some(Flow {
                    chat: chat_id,
                    generation,
                    view_generation: self.view.generation,
                    list: self.lists.active(),
                    owner,
                    target,
                    stage: Stage::Read(Phase::Browse, Step::Chat),
                    deadline: Instant::now() + WAIT,
                    base: None,
                    review: None,
                    read: Default::default(),
                    observed: Default::default(),
                    closed: false,
                    uncertain: false,
                });
                self.group_read(Phase::Browse);
            }
            C::Review {
                chat_id,
                generation,
                field,
                desired,
            } => {
                let Some(f) = self.group_info.flow.as_ref().filter(|f| {
                    f.chat == chat_id
                        && f.generation == generation
                        && f.stage == Stage::Ready
                        && self.group_info_current(f)
                }) else {
                    return;
                };
                let Some(base) = f.base.as_ref().filter(|s| s.info.editable) else {
                    return;
                };
                if !field.valid(&desired) || base.info.value(field) == desired {
                    return self.group_finish(Outcome::Rejected(
                        "Enter a changed value within the displayed limit.".into(),
                    ));
                }
                let Some(token) = self.group_info.token.checked_add(1) else {
                    return;
                };
                let review = Review {
                    token,
                    field,
                    before: base.info.value(field).to_owned(),
                    after: desired,
                };
                self.group_info.token = token;
                self.group_info.flow.as_mut().unwrap().review = Some(review);
                self.group_read(Phase::Review);
            }
            C::Confirm {
                chat_id,
                generation,
                token,
            } => {
                let Some(f) = self.group_info.flow.as_ref().filter(|f| {
                    f.chat == chat_id
                        && f.generation == generation
                        && f.stage == Stage::Reviewed
                        && f.review.as_ref().is_some_and(|r| r.token == token)
                }) else {
                    return;
                };
                if !self.group_info_current(f) || Instant::now() >= f.deadline {
                    return self.group_finish(Outcome::Rejected(CHANGED.into()));
                }
                self.group_read(Phase::Confirm);
            }
            C::Dismiss {
                chat_id,
                generation,
            } => {
                if self
                    .group_info
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.chat == chat_id && f.generation == generation)
                {
                    self.close_group_info_scope();
                }
            }
        }
    }
    fn group_read_invalid(&mut self, phase: Phase, reason: &str) {
        self.group_finish(if phase == Phase::Verify {
            Outcome::Unverified(UNKNOWN.into())
        } else {
            Outcome::Rejected(reason.into())
        });
    }
    pub(super) fn group_info_reply(&mut self, op: Operation, raw: &Value) {
        let Some(f) = self
            .group_info
            .flow
            .as_ref()
            .filter(|f| f.generation == op.generation)
        else {
            return;
        };
        if op.stage == Stage::Queued {
            // Response to a truly dispatched write, exactly once. A native
            // Ok alone is not a verified profile state.
            if f.stage != Stage::Wire {
                return;
            }
            if f.closed || f.uncertain || !self.group_info_current(f) || kind(raw) != "ok" {
                return self.group_finish(Outcome::Unverified(UNKNOWN.into()));
            }
            return self.group_read(Phase::Verify);
        }
        let Stage::Read(phase, step) = op.stage else {
            return;
        };
        if f.stage != op.stage {
            return;
        }
        if !self.group_info_current(f) || f.uncertain || kind(raw) == "error" {
            return self.group_read_invalid(
                phase,
                "Telegram could not confirm the group information or permission.",
            );
        }
        match step {
            Step::Chat => {
                let Some(value) = title(raw, f.chat, f.target) else {
                    return self
                        .group_read_invalid(phase, "Telegram did not confirm this exact group.");
                };
                if f.observed.title.as_ref().is_some_and(|v| *v != value) {
                    return self.group_read_invalid(phase, CHANGED);
                }
                self.group_info.flow.as_mut().unwrap().read.title = Some(value);
                self.group_request(Stage::Read(phase, Step::Group));
            }
            Step::Group => {
                let Some(value) = authority(raw, f.target) else {
                    return self.group_read_invalid(
                        phase,
                        "Telegram did not confirm current group membership.",
                    );
                };
                if f.observed.authority.is_some_and(|v| v != value) {
                    return self.group_read_invalid(phase, CHANGED);
                }
                self.group_info.flow.as_mut().unwrap().read.authority = Some(value);
                self.group_request(Stage::Read(phase, Step::Full));
            }
            Step::Full => {
                let Some(value) = description(raw, f.target.kind) else {
                    return self.group_read_invalid(
                        phase,
                        "Telegram did not return valid group information.",
                    );
                };
                if f.observed.description.as_ref().is_some_and(|v| *v != value) {
                    return self.group_read_invalid(phase, CHANGED);
                }
                let f = self.group_info.flow.as_mut().unwrap();
                f.read.description = Some(value);
                let snap = f.snapshot().expect("complete native snapshot");
                match phase {
                    Phase::Browse => {
                        f.base = Some(snap.clone());
                        f.stage = Stage::Ready;
                        f.deadline = Instant::now() + REVIEW_TIME;
                        let (chat_id, generation) = (f.chat, f.generation);
                        self.group_event(E::Ready {
                            chat_id,
                            generation,
                            result: Ok(snap.info),
                        });
                    }
                    Phase::Review | Phase::Confirm => {
                        if f.base.as_ref() != Some(&snap) || !snap.info.editable {
                            return self.group_read_invalid(phase, CHANGED);
                        }
                        if phase == Phase::Review {
                            f.stage = Stage::Reviewed;
                            f.deadline = Instant::now() + REVIEW_TIME;
                            let (chat_id, generation, review) =
                                (f.chat, f.generation, f.review.clone().unwrap());
                            self.group_event(E::Review {
                                chat_id,
                                generation,
                                review,
                            });
                        } else {
                            self.group_request(Stage::Queued);
                        }
                    }
                    Phase::Verify => {
                        if f.expected().as_ref() != Some(&snap) {
                            return self.group_read_invalid(phase, UNKNOWN);
                        }
                        self.group_finish(Outcome::Saved(snap.info));
                    }
                }
            }
        }
    }
    /// Checked at the actual native dispatch, not at enqueue alone.
    pub(super) fn allow_group_info_dispatch(&mut self, v: &Value, now: Instant) -> bool {
        let Some(tag) = v["@extra"].as_str().and_then(|t| t.parse::<u64>().ok()) else {
            return true;
        };
        let Some(Request::GroupInfo(op)) = self.pending.get(&tag) else {
            return true;
        };
        let op = *op;
        if op.stage != Stage::Queued {
            return true;
        }
        let valid = self.group_info.flow.as_ref().is_some_and(|f| {
            f.generation == op.generation
                && f.stage == Stage::Queued
                && self.group_info_current(f)
                && now < f.deadline
                && !f.uncertain
        });
        if !valid {
            self.pending.remove(&tag);
            self.group_finish(Outcome::Rejected(CHANGED.into()));
            return false;
        }
        let f = self.group_info.flow.as_mut().unwrap();
        f.stage = Stage::Wire;
        f.deadline = now + WAIT;
        true
    }
    fn group_observed(&mut self, new: Read) {
        let Some(f) = self.group_info.flow.as_ref().filter(|f| !f.closed) else {
            return;
        };
        let expected = f.expected();
        // Prior to actual dispatch, old proof is required. Afterwards the
        // reviewed value may arrive before Ok; an unrelated/contradictory
        // update never becomes a successful write acknowledgement.
        let old = f.base.as_ref();
        let wire = f.stage == Stage::Wire;
        let title_bad = new.title.as_ref().is_some_and(|value| {
            let expected = expected
                .as_ref()
                .map(|s| &s.info.title)
                .or(f.read.title.as_ref());
            expected.is_some_and(|v| v != value)
                && !(wire && old.is_some_and(|s| s.info.title == *value))
        });
        let group_bad = new.authority.is_some_and(|value| {
            expected
                .as_ref()
                .map(|s| s.authority)
                .or(f.read.authority)
                .is_some_and(|v| v != value)
        });
        let desc_bad = new.description.as_ref().is_some_and(|value| {
            let expected = expected
                .as_ref()
                .map(|s| &s.info.description)
                .or(f.read.description.as_ref());
            expected.is_some_and(|v| v != value)
                && !(wire && old.is_some_and(|s| s.info.description == *value))
        });
        if title_bad || group_bad || desc_bad {
            return self.group_drift();
        }
        let f = self.group_info.flow.as_mut().unwrap();
        if let Some(v) = new.title {
            f.observed.title = Some(v);
        }
        if let Some(v) = new.authority {
            f.observed.authority = Some(v);
        }
        if let Some(v) = new.description {
            f.observed.description = Some(v);
        }
    }
    fn group_drift(&mut self) {
        let Some(f) = self.group_info.flow.as_mut() else {
            return;
        };
        if f.stage == Stage::Wire {
            f.uncertain = true;
            return;
        }
        let result = if matches!(f.stage, Stage::Read(Phase::Verify, _)) {
            Outcome::Unverified(UNKNOWN.into())
        } else {
            Outcome::Rejected(CHANGED.into())
        };
        self.group_finish(result);
    }
    pub(super) fn observe_group_info_title(&mut self, chat: i64, v: &Value) {
        if self
            .group_info
            .flow
            .as_ref()
            .is_some_and(|f| f.chat == chat && !f.closed)
        {
            match text(v, Field::Title) {
                Some(title) => self.group_observed(Read {
                    title: Some(title),
                    ..Default::default()
                }),
                None => self.group_drift(),
            }
        }
    }
    pub(super) fn observe_group_info_role(&mut self, v: &Value, basic: bool) {
        let Some(f) = self.group_info.flow.as_ref().filter(|f| {
            !f.closed
                && (f.target.kind == K::BasicGroup) == basic
                && number(&v["id"]) == f.target.group
        }) else {
            return;
        };
        match authority(v, f.target) {
            Some(authority) => self.group_observed(Read {
                authority: Some(authority),
                ..Default::default()
            }),
            None => self.group_drift(),
        }
    }
    pub(super) fn observe_group_info_full(&mut self, group: i64, v: &Value, basic: bool) {
        let Some(f) = self.group_info.flow.as_ref().filter(|f| {
            !f.closed && (f.target.kind == K::BasicGroup) == basic && f.target.group == group
        }) else {
            return;
        };
        match description(v, f.target.kind) {
            Some(description) => self.group_observed(Read {
                description: Some(description),
                ..Default::default()
            }),
            None => self.group_drift(),
        }
    }
    pub(super) fn tick_group_info(&mut self, now: Instant) {
        if let Some(f) = self
            .group_info
            .flow
            .as_ref()
            .filter(|f| now >= f.deadline && f.stage != Stage::Ready)
        {
            let reason = if matches!(f.stage, Stage::Wire | Stage::Read(Phase::Verify, _)) {
                Outcome::Unverified(UNKNOWN.into())
            } else {
                Outcome::Rejected(
                    "The group information review expired. Refresh to try again.".into(),
                )
            };
            self.group_finish(reason);
            // A terminal deadline is not a lasting suppression of ordinary
            // viewport or received-content reporting after the panel closes.
            self.reconcile_receipt_context();
            self.reconcile_content_context();
        }
    }
}
