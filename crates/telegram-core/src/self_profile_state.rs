//! The native settings actor owns all edit proofs and dispatch boundaries.
use super::{Operation as SettingsOperation, State, profile};
use crate::state::{Request, kind, number};
use crate::{
    Event as CoreEvent,
    self_profile::{Command, Event, Field, Outcome, Snapshot, Value},
    settings::{OwnProfile, SettingsEvent},
};
use serde_json::{Value as Json, json};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);
const REVIEW: Duration = Duration::from_secs(180);
const CHANGED: &str = "Your profile changed while you were reviewing it. No change was requested. Open the editor again.";
const UNKNOWN: &str = "Telegram did not verify the profile change. Refresh before reviewing another change. Nothing will be retried automatically.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Read,
    Review,
    AvailabilityQueued,
    Availability,
    Checked,
    Check,
    Queued,
    Wire,
    Verify,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Current,
    Availability,
    Limit,
    Write,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) struct Operation {
    generation: u64,
    serial: u64,
    stage: Stage,
    part: Part,
}
impl Operation {
    pub(super) fn generation(self) -> u64 {
        self.generation
    }
    fn same(self, generation: u64, serial: u64) -> bool {
        self.generation == generation && self.serial == serial
    }
}
#[derive(Default)]
pub(super) struct SelfProfile {
    latest: u64,
    requires_refresh: bool,
    flow: Option<Flow>,
}
impl SelfProfile {
    pub(super) fn switch_busy(&self) -> bool {
        self.requires_refresh || self.flow.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.flow.is_some()
    }
}
struct Flow {
    serial: u64,
    owner: i64,
    field: Field,
    stage: Stage,
    deadline: Instant,
    base: Option<Snapshot>,
    desired: Option<Value>,
    read: Read,
    observed: Option<Value>,
    observed_limit: Option<u32>,
    changed_after_wire: bool,
}
#[derive(Default)]
struct Read {
    value: Option<Value>,
    limit: Option<u32>,
    summary: Option<OwnProfile>,
}
fn name(v: &Json, owner: i64) -> Option<Value> {
    if kind(v) != "user" || number(&v["id"]) != owner || kind(&v["type"]) != "userTypeRegular" {
        return None;
    }
    let value = Value::Name {
        first: v["first_name"].as_str()?.to_owned(),
        last: v["last_name"].as_str()?.to_owned(),
    };
    value.valid(None).then_some(value)
}
// TDLib emits null for no usernames. Never treat a malformed or complex list
// as an empty username: setUsername would change the account's editable name.
fn username(v: &Json, owner: i64) -> Option<Value> {
    if kind(v) != "user" || v["id"].as_i64() != Some(owner) || kind(&v["type"]) != "userTypeRegular"
    {
        return None;
    }
    let names = v.get("usernames")?;
    if names.is_null() {
        return Some(Value::Username(String::new()));
    }
    if kind(names) != "usernames"
        || !names["disabled_usernames"].as_array()?.is_empty()
        || !names["collectible_usernames"].as_array()?.is_empty()
    {
        return None;
    }
    let [active] = names["active_usernames"].as_array()?.as_slice() else {
        return None;
    };
    let editable = names["editable_username"].as_str()?;
    let value = Value::Username(editable.to_owned());
    (active.as_str() == Some(editable) && value.valid(None)).then_some(value)
}
fn availability_error(v: &Json) -> Option<&'static str> {
    match kind(v) {
        "checkChatUsernameResultOk" => None,
        "checkChatUsernameResultUsernameOccupied" => Some("That username is taken."),
        "checkChatUsernameResultUsernameInvalid" => Some("Telegram does not accept that username."),
        "checkChatUsernameResultUsernamePurchasable" => {
            Some("This is a collectible username. Sedge does not buy usernames.")
        }
        _ => Some("Telegram could not confirm availability. Your username has not changed."),
    }
}
fn availability_json(owner: i64, candidate: &str) -> Json {
    // A positive verified own user ID is the self private chat ID. Zero would
    // ask about a new channel instead, not the current account.
    json!({"@type":"checkChatUsername","chat_id":owner,"username":candidate})
}
fn bio(v: &Json) -> Option<Value> {
    if kind(v) != "userFullInfo"
        || kind(&v["bio"]) != "formattedText"
        || v["bio"]["entities"].as_array()?.len() > 512
    {
        return None;
    }
    // TDLib generates implicit entities from the stored bio string. Never
    // open a link or attempt to reconstruct styled text as a name/bio.
    let value = Value::Bio(v["bio"]["text"].as_str()?.to_owned());
    value.valid(Some(4096)).then_some(value)
}
fn limit(v: &Json) -> Option<u32> {
    if kind(v) != "optionValueInteger" {
        return None;
    }
    u32::try_from(number(&v["value"]))
        .ok()
        .filter(|n| (1..=4096).contains(n))
}
fn write_json(desired: &Value) -> Json {
    match desired {
        Value::Name { first, last } => {
            json!({"@type":"setName","first_name":first,"last_name":last})
        }
        Value::Username(candidate) => json!({"@type":"setUsername","username":candidate}),
        Value::Bio(text) => json!({"@type":"setBio","bio":text}),
    }
}
impl State {
    fn profile_owner(&self) -> Option<i64> {
        self.access
            .known_own_user()
            .filter(|id| self.access.is_own_user(*id))
    }
    fn profile_media_busy(&self) -> bool {
        self.voice_record.active_work()
            || self.video_upload.active_work()
            || self.album_upload.active_work()
            || self.stickers.active_work()
            || self.jobs.active_transfers()
            || self.schedule_edit_native_write_pending()
            || self.text_edit.active()
    }
    fn own_profile_active(&self, generation: u64, serial: u64) -> Option<&Flow> {
        if !self.settings_active(generation)
            || self.profile_identity_blocked()
            || self.contact_management_busy()
            || self.context_block_busy()
            || self.group_info_open()
            || self.profile_media_busy()
        {
            return None;
        }
        self.settings
            .workspace
            .as_ref()?
            .self_profile
            .flow
            .as_ref()
            .filter(|p| p.serial == serial && self.profile_owner() == Some(p.owner))
    }
    fn own_profile_mut(&mut self) -> &mut SelfProfile {
        &mut self.settings.workspace.as_mut().unwrap().self_profile
    }
    fn profile_event(&mut self, generation: u64, event: Event) {
        self.events
            .push_back(CoreEvent::Settings(SettingsEvent::SelfProfile {
                generation,
                event,
            }));
    }
    fn profile_req(&mut self, op: Operation, v: Json) {
        self.request(Request::Settings(SettingsOperation::SelfProfile(op)), v)
    }
    fn profile_read(&mut self, generation: u64, serial: u64, stage: Stage) {
        let Some(flow) = self.own_profile_active(generation, serial) else {
            return;
        };
        let field = flow.field;
        let owner = flow.owner;
        let current = match field {
            Field::Name | Field::Username => json!({"@type":"getMe"}),
            Field::Bio => json!({"@type":"getUserFullInfo","user_id":owner}),
        };
        self.profile_req(
            Operation {
                generation: generation,
                serial,
                stage,
                part: Part::Current,
            },
            current,
        );
        if field == Field::Bio && stage != Stage::Verify {
            self.profile_req(
                Operation {
                    generation: generation,
                    serial,
                    stage,
                    part: Part::Limit,
                },
                json!({"@type":"getOption","name":"bio_length_max"}),
            );
        }
    }
    fn finish_profile(&mut self, generation: u64, serial: u64, result: Outcome) {
        let flow = self.settings.workspace.as_mut().and_then(|w| {
            (w.self_profile.flow.as_ref()?.serial == serial
                && self.settings.generation == generation)
                .then(|| w.self_profile.flow.take().unwrap())
        });
        let Some(flow) = flow else {
            return;
        };
        if matches!(&result, Outcome::Unverified(_)) {
            self.own_profile_mut().requires_refresh = true;
        }
        self.take_queued_requests(|r| matches!(r,Request::Settings(SettingsOperation::SelfProfile(op)) if op.same(generation,serial)));
        self.pending.retain(|_,r| !matches!(r,Request::Settings(SettingsOperation::SelfProfile(op)) if op.same(generation,serial)));
        if flow.stage == Stage::Read
            && let Outcome::Rejected(reason) = result
        {
            self.profile_event(
                generation,
                Event::Ready {
                    serial,
                    field: flow.field,
                    result: Err(reason),
                },
            );
        } else {
            self.profile_event(
                generation,
                Event::Settled {
                    serial,
                    outcome: result,
                },
            );
        }
    }
    pub(super) fn self_profile_command(&mut self, generation: u64, cmd: Command) {
        match cmd {
            Command::Begin { serial, field } => {
                let owner = self.profile_owner();
                if !self.settings_active(generation) || serial == 0 {
                    return;
                }
                // A replay of an earlier Begin must not replace the live
                // editor or become a fresh grant when identity arrives later.
                if serial <= self.own_profile_mut().latest {
                    return;
                }
                self.own_profile_mut().latest = serial;
                if self.contact_management_busy()
                    || self.context_block_busy()
                    || self.group_info_open()
                {
                    self.profile_event(
                        generation,
                        Event::Ready {
                            serial,
                            field,
                            result: Err(
                                "Finish the pending person or group change before editing your profile."
                                    .into(),
                            ),
                        },
                    );
                    return;
                }
                if self.profile_media_busy() {
                    self.profile_event(generation, Event::Ready { serial, field, result: Err("Finish the active recording, attachment transfer or scheduled time change before editing your profile.".into()) });
                    return;
                }
                if self.own_profile_mut().requires_refresh {
                    self.profile_event(
                        generation,
                        Event::Ready {
                            serial,
                            field,
                            result: Err(
                                "Refresh account details before reviewing another profile change."
                                    .into(),
                            ),
                        },
                    );
                    return;
                }
                let ready = self.settings_active(generation)
                    && !self.profile_identity_blocked()
                    && owner.is_some()
                    && self.settings.workspace.as_ref().is_some_and(|w| {
                        w.phase.is_none()
                            && !w.privacy.busy()
                            && !w.blocked.busy()
                            && !w.self_profile.busy()
                    });
                if !ready {
                    self.profile_event(
                        generation,
                        Event::Ready {
                            serial,
                            field,
                            result: Err(
                                "An active, verified own account is required to edit your profile."
                                    .into(),
                            ),
                        },
                    );
                    return;
                }
                let p = self.own_profile_mut();
                p.flow = Some(Flow {
                    serial,
                    owner: owner.unwrap(),
                    field,
                    stage: Stage::Read,
                    deadline: Instant::now() + WAIT,
                    base: None,
                    desired: None,
                    read: Read::default(),
                    observed: None,
                    observed_limit: None,
                    changed_after_wire: false,
                });
                self.profile_read(generation, serial, Stage::Read);
            }
            Command::CheckUsername {
                serial,
                base,
                candidate,
            } => {
                let Some(p) = self.own_profile_active(generation, serial) else {
                    return;
                };
                if !matches!(p.stage, Stage::Review | Stage::Checked) || p.field != Field::Username
                {
                    return;
                }
                let desired = Value::Username(candidate.clone());
                if Instant::now() >= p.deadline
                    || p.base.as_ref() != Some(&base)
                    || !base.accepts(&desired)
                {
                    self.finish_profile(generation, serial, Outcome::Rejected(CHANGED.into()));
                    return;
                }
                let owner = p.owner;
                let p = self.own_profile_mut().flow.as_mut().unwrap();
                p.stage = Stage::AvailabilityQueued;
                p.desired = Some(desired);
                p.deadline = Instant::now() + WAIT;
                self.profile_req(
                    Operation {
                        generation,
                        serial,
                        stage: Stage::Availability,
                        part: Part::Availability,
                    },
                    availability_json(owner, &candidate),
                );
            }
            Command::Confirm {
                serial,
                base,
                desired,
            } => {
                let Some(flow) = self.own_profile_active(generation, serial) else {
                    if self.settings.generation == generation
                        && self
                            .settings
                            .workspace
                            .as_ref()
                            .and_then(|w| w.self_profile.flow.as_ref())
                            .is_some_and(|p| {
                                p.serial == serial
                                    && matches!(p.stage, Stage::Review | Stage::Checked)
                            })
                    {
                        self.finish_profile(generation,serial,Outcome::Rejected("The account or person review changed. No profile change was requested.".into()));
                    }
                    return;
                };
                let can_confirm = if flow.field == Field::Username {
                    flow.stage == Stage::Checked && flow.desired.as_ref() == Some(&desired)
                } else {
                    flow.stage == Stage::Review
                };
                if !can_confirm {
                    return;
                }
                if flow.base.as_ref() != Some(&base)
                    || !base.accepts(&desired)
                    || Instant::now() >= flow.deadline
                {
                    self.finish_profile(generation,serial,Outcome::Rejected("The reviewed profile change is not current or valid. No change was requested.".into()));
                    return;
                }
                let flow = self.own_profile_mut().flow.as_mut().unwrap();
                flow.desired = Some(desired);
                flow.read = Read::default();
                flow.stage = Stage::Check;
                flow.deadline = Instant::now() + WAIT;
                self.profile_read(generation, serial, Stage::Check);
            }
            Command::Cancel { serial } => {
                if self
                    .own_profile_active(generation, serial)
                    .is_some_and(|p| !matches!(p.stage, Stage::Wire | Stage::Verify))
                {
                    self.finish_profile(
                        generation,
                        serial,
                        Outcome::Rejected("Review cancelled. No change was requested.".into()),
                    );
                }
            }
        }
    }
    pub(super) fn self_profile_reply(&mut self, op: Operation, v: &Json) {
        let (g, s) = (op.generation, op.serial);
        let Some(flow) = self
            .own_profile_active(g, s)
            .filter(|p| p.stage == op.stage)
        else {
            return;
        };
        if Instant::now() >= flow.deadline {
            self.tick_profile(g, Instant::now());
            return;
        }
        if op.part == Part::Availability {
            if op.stage != Stage::Availability {
                return;
            }
            let Some(Value::Username(candidate)) = flow.desired.clone() else {
                return;
            };
            let result = availability_error(v).map_or(Ok(()), |e| Err(e.to_owned()));
            let p = self.own_profile_mut().flow.as_mut().unwrap();
            if result.is_ok() {
                p.stage = Stage::Checked;
            } else {
                p.desired = None;
                p.stage = Stage::Review;
            }
            p.deadline = Instant::now() + REVIEW;
            self.profile_event(
                g,
                Event::UsernameChecked {
                    serial: s,
                    candidate,
                    result,
                },
            );
            return;
        }
        if op.part == Part::Write {
            if op.stage != Stage::Wire {
                return;
            }
            if kind(v) != "ok" {
                let outcome = if kind(v) == "error" && matches!(number(&v["code"]), 400 | 403) {
                    Outcome::Rejected("Telegram rejected this profile change.".into())
                } else {
                    Outcome::Unverified(UNKNOWN.into())
                };
                self.finish_profile(g, s, outcome);
                return;
            }
            let flow = self.own_profile_mut().flow.as_mut().unwrap();
            flow.stage = Stage::Verify;
            flow.deadline = Instant::now() + WAIT;
            flow.read = Read::default();
            self.profile_read(g, s, Stage::Verify);
            return;
        }
        let value = match op.part {
            Part::Current => match flow.field {
                Field::Name => name(v, flow.owner),
                Field::Username => username(v, flow.owner),
                Field::Bio => bio(v),
            },
            Part::Limit => None,
            Part::Availability | Part::Write => unreachable!(),
        };
        let max = (op.part == Part::Limit).then(|| limit(v)).flatten();
        if (op.part == Part::Current && value.is_none())
            || (op.part == Part::Limit && max.is_none())
        {
            let outcome = if op.stage == Stage::Verify {
                Outcome::Unverified(UNKNOWN.into())
            } else {
                Outcome::Rejected(if flow.field == Field::Username {
                    "Sedge can only edit an ordinary primary username, without additional or collectible usernames. No change was requested."
                } else {
                    "The current profile or its edit limit could not be verified. No change was requested."
                }.into())
            };
            self.finish_profile(g, s, outcome);
            return;
        }
        let flow = self.own_profile_mut().flow.as_mut().unwrap();
        if op.part == Part::Current {
            flow.read.value = value;
            if matches!(flow.field, Field::Name | Field::Username) {
                flow.read.summary = profile(v);
            }
        } else {
            flow.read.limit = max;
        }
        if flow.read.value.is_none()
            || (flow.field == Field::Bio && op.stage != Stage::Verify && flow.read.limit.is_none())
        {
            return;
        }
        self.profile_read_done(g, s, op.stage);
    }
    fn profile_read_done(&mut self, g: u64, s: u64, stage: Stage) {
        let Some(flow) = self.own_profile_active(g, s).filter(|p| p.stage == stage) else {
            return;
        };
        let value = flow.read.value.clone().unwrap();
        if stage == Stage::Verify {
            let matches = flow.desired.as_ref() == Some(&value) && !flow.changed_after_wire;
            let summary = flow.read.summary.clone();
            if let Some(current) = summary {
                self.events
                    .push_back(CoreEvent::Settings(SettingsEvent::Profile {
                        generation: g,
                        result: Ok(current),
                    }));
            }
            self.finish_profile(
                g,
                s,
                if matches {
                    Outcome::Verified(value)
                } else {
                    Outcome::Unverified(UNKNOWN.into())
                },
            );
            return;
        }
        let current = Snapshot {
            owner: flow.owner,
            value,
            bio_limit: flow.read.limit,
        };
        if flow.observed.as_ref().is_some_and(|v| v != &current.value)
            || flow
                .observed_limit
                .is_some_and(|v| Some(v) != current.bio_limit)
        {
            self.finish_profile(g, s, Outcome::Rejected(CHANGED.into()));
            return;
        }
        if stage == Stage::Read {
            let flow = self.own_profile_mut().flow.as_mut().unwrap();
            flow.base = Some(current.clone());
            flow.observed = Some(current.value.clone());
            flow.observed_limit = current.bio_limit;
            flow.stage = Stage::Review;
            flow.deadline = Instant::now() + REVIEW;
            self.profile_event(
                g,
                Event::Ready {
                    serial: s,
                    field: current.value.field(),
                    result: Ok(current),
                },
            );
        } else if stage == Stage::Check {
            if flow.base.as_ref() != Some(&current) {
                self.finish_profile(g, s, Outcome::Rejected(CHANGED.into()));
                return;
            }
            let desired = flow.desired.clone().unwrap();
            let flow = self.own_profile_mut().flow.as_mut().unwrap();
            flow.stage = Stage::Queued;
            flow.deadline = Instant::now() + WAIT;
            // The transport changes this request's phase to Wire, not the
            // preflight response. A queued mutation is not a native submission.
            self.profile_req(
                Operation {
                    generation: g,
                    serial: s,
                    stage: Stage::Wire,
                    part: Part::Write,
                },
                write_json(&desired),
            );
        }
    }
    pub(crate) fn allow_native_profile_dispatch(&mut self, v: &Json, now: Instant) -> bool {
        if kind(v) == "checkChatUsername" {
            let Some(tag) = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
                return false;
            };
            let Some(Request::Settings(SettingsOperation::SelfProfile(op))) =
                self.pending.get(&tag)
            else {
                return false;
            };
            let op = *op;
            if op.part != Part::Availability || op.stage != Stage::Availability {
                return false;
            }
            let allowed = self
                .own_profile_active(op.generation, op.serial)
                .is_some_and(|p| {
                    p.stage == Stage::AvailabilityQueued
                        && now < p.deadline
                        && matches!(p.desired.as_ref(), Some(Value::Username(candidate)) if {
                            let mut exact = availability_json(p.owner, candidate);
                            exact["@extra"] = v["@extra"].clone();
                            exact == *v
                        })
                });
            if allowed {
                let p = self.own_profile_mut().flow.as_mut().unwrap();
                p.stage = Stage::Availability;
                p.deadline = now + WAIT;
            }
            return allowed;
        }
        if !matches!(kind(v), "setName" | "setBio" | "setUsername") {
            return true;
        }
        let Some(tag) = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::Settings(SettingsOperation::SelfProfile(op))) = self.pending.get(&tag)
        else {
            return false;
        };
        let op = *op;
        let allowed = op.stage == Stage::Wire
            && op.part == Part::Write
            && self
                .own_profile_active(op.generation, op.serial)
                .is_some_and(|p| {
                    p.stage == Stage::Queued
                        && now < p.deadline
                        && p.desired.as_ref().is_some_and(|d| {
                            let mut exact = write_json(d);
                            exact["@extra"] = v["@extra"].clone();
                            exact == *v
                        })
                });
        if allowed {
            let p = self.own_profile_mut().flow.as_mut().unwrap();
            p.stage = Stage::Wire;
            p.deadline = now + WAIT;
        } else if self.settings.generation == op.generation
            && self
                .settings
                .workspace
                .as_ref()
                .and_then(|w| w.self_profile.flow.as_ref())
                .is_some_and(|p| p.serial == op.serial && p.stage == Stage::Queued)
        {
            self.pending.remove(&tag);
            self.finish_profile(
                op.generation,
                op.serial,
                Outcome::Rejected(
                    "The profile review expired before submission. No change was requested.".into(),
                ),
            );
        }
        allowed
    }
    pub(in crate::state) fn observe_self_profile_update(&mut self, v: &Json) {
        let g = self.settings.generation;
        let Some(flow) = self
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.self_profile.flow.as_ref())
        else {
            return;
        };
        let (s, owner, field, stage) = (flow.serial, flow.owner, flow.field, flow.stage);
        if self.own_profile_active(g, s).is_none() {
            return;
        }
        let value = match kind(v) {
            "updateUser" if field == Field::Name && number(&v["user"]["id"]) == owner => {
                name(&v["user"], owner)
            }
            "updateUser" if field == Field::Username && number(&v["user"]["id"]) == owner => {
                username(&v["user"], owner)
            }
            "updateUserFullInfo" if field == Field::Bio && number(&v["user_id"]) == owner => {
                bio(&v["user_full_info"])
            }
            "updateOption" if field == Field::Bio && v["name"] == "bio_length_max" => {
                let new = limit(&v["value"]);
                let old = flow
                    .base
                    .as_ref()
                    .and_then(|b| b.bio_limit)
                    .or(flow.read.limit);
                if new.is_none() || old.is_some_and(|n| Some(n) != new) {
                    if matches!(stage, Stage::Wire | Stage::Verify) {
                        self.own_profile_mut()
                            .flow
                            .as_mut()
                            .unwrap()
                            .changed_after_wire = true;
                    } else {
                        self.finish_profile(g, s, Outcome::Rejected(CHANGED.into()));
                    }
                } else {
                    self.own_profile_mut().flow.as_mut().unwrap().observed_limit = new;
                }
                return;
            }
            _ => return,
        };
        if matches!(stage, Stage::Wire | Stage::Verify) {
            let conflict = value.as_ref().is_none_or(|v| {
                let already_desired = flow.observed.as_ref() == flow.desired.as_ref();
                (already_desired && Some(v) != flow.desired.as_ref())
                    || (Some(v) != flow.desired.as_ref()
                        && Some(v) != flow.base.as_ref().map(|b| &b.value))
            });
            let flow = self.own_profile_mut().flow.as_mut().unwrap();
            flow.changed_after_wire |= conflict;
            flow.observed = value;
        } else {
            let expected = flow
                .base
                .as_ref()
                .map(|b| &b.value)
                .or(flow.read.value.as_ref());
            if value.is_none() || expected.is_some_and(|v| Some(v) != value.as_ref()) {
                self.finish_profile(g, s, Outcome::Rejected(CHANGED.into()));
            } else {
                self.own_profile_mut().flow.as_mut().unwrap().observed = value;
            }
        }
    }
    pub(super) fn tick_profile(&mut self, g: u64, now: Instant) {
        let Some(p) = self
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.self_profile.flow.as_ref())
        else {
            return;
        };
        if now >= p.deadline {
            let (s, stage) = (p.serial, p.stage);
            self.finish_profile(
                g,
                s,
                if matches!(stage, Stage::Wire | Stage::Verify) {
                    Outcome::Unverified(UNKNOWN.into())
                } else {
                    Outcome::Rejected("The profile review expired. No change was requested.".into())
                },
            );
        }
    }
    pub(super) fn finish_self_profile_on_close(&mut self) {
        let g = self.settings.generation;
        if let Some(p) = self
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.self_profile.flow.as_ref())
        {
            let (s, stage) = (p.serial, p.stage);
            self.finish_profile(
                g,
                s,
                if matches!(stage, Stage::Wire | Stage::Verify) {
                    Outcome::Unverified(UNKNOWN.into())
                } else {
                    Outcome::Rejected("Profile review closed. No change was requested.".into())
                },
            );
        }
    }
}
