//! The native settings actor owns all edit proofs and dispatch boundaries.
#[path = "self_birthdate_native.rs"]
mod birthday_native;
#[path = "self_photo_native.rs"]
mod photo_native;
use super::{Operation as SettingsOperation, State, profile};
use crate::state::{Request, kind, number};
use crate::{
    Event as CoreEvent,
    self_profile::{
        Birthdate, BirthdaySnapshot, Command, Event, Field, Outcome, PhotoIdentity, PhotoSnapshot,
        Snapshot, Value,
    },
    settings::{OwnProfile, SettingsEvent},
};
use crate::{media::SelectedProfilePhoto, staging::Stage as UploadStage};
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
    PhotoFull,
    BirthdayFull,
    BirthdayVisibility,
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
    photo: Option<SelectedProfilePhoto>,
    staged_photo: Option<UploadStage>,
    photo_terminal: bool,
    photo_user_seen: Option<Option<PhotoIdentity>>,
    photo_full_seen: Option<PhotoSnapshot>,
    photo_wait: Option<PhotoIdentity>,
    photo_rechecked: bool,
    birthday_removal: bool,
    birthday_base_visibility: Option<birthday_native::Visibility>,
    birthday_date_seen: Option<Option<Birthdate>>,
    // Outer Some is an observation; inner None means custom/unavailable.
    birthday_visibility_seen: Option<Option<birthday_native::Visibility>>,
}
#[derive(Default)]
struct Read {
    value: Option<Value>,
    limit: Option<u32>,
    summary: Option<OwnProfile>,
    photo_user: Option<Option<PhotoIdentity>>,
    photo_full: Option<PhotoSnapshot>,
    birthday_dispatched: u8,
    birthday_user_ok: bool,
    birthday_date: Option<Option<Birthdate>>,
    birthday_visibility: Option<Option<birthday_native::Visibility>>,
}
fn birthday_read_bit(part: Part) -> Option<u8> {
    match part {
        Part::Current => Some(1),
        Part::BirthdayFull => Some(2),
        Part::BirthdayVisibility => Some(4),
        _ => None,
    }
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
fn write_json(desired: &Value) -> Option<Json> {
    Some(match desired {
        Value::Name { first, last } => {
            json!({"@type":"setName","first_name":first,"last_name":last})
        }
        Value::Username(candidate) => json!({"@type":"setUsername","username":candidate}),
        Value::Bio(text) => json!({"@type":"setBio","bio":text}),
        Value::Photo(_) => return None,
        Value::Birthday(p) => return p.date.and_then(birthday_native::write),
    })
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
            .filter(|p| {
                p.serial == serial
                    && self.profile_owner() == Some(p.owner)
                    && (p.field != Field::Birthday
                        || self.native_visibility_identity() == Some(p.owner))
            })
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
        let birthday_removal = flow.birthday_removal;
        let current = match field {
            Field::Name | Field::Username | Field::Photo | Field::Birthday => {
                json!({"@type":"getMe"})
            }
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
        if field == Field::Photo {
            self.profile_req(
                Operation {
                    generation,
                    serial,
                    stage,
                    part: Part::PhotoFull,
                },
                json!({"@type":"getUserFullInfo","user_id":owner}),
            );
        }
        if field == Field::Birthday {
            self.profile_req(
                Operation {
                    generation,
                    serial,
                    stage,
                    part: Part::BirthdayFull,
                },
                json!({"@type":"getUserFullInfo","user_id":owner}),
            );
            // A removal cannot disclose the date and never writes privacy.
            // Check only exact own identity/date and matching absence after OK.
            if !birthday_removal {
                self.profile_req(
                    Operation {
                        generation,
                        serial,
                        stage,
                        part: Part::BirthdayVisibility,
                    },
                    birthday_native::visibility_get(),
                );
            }
        }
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
    fn finish_profile(&mut self, generation: u64, serial: u64, mut result: Outcome) {
        let flow = self.settings.workspace.as_mut().and_then(|w| {
            (w.self_profile.flow.as_ref()?.serial == serial
                && self.settings.generation == generation)
                .then(|| w.self_profile.flow.take().unwrap())
        });
        let Some(mut flow) = flow else {
            return;
        };
        if flow.field == Field::Photo
            && matches!(flow.stage, Stage::Wire | Stage::Verify)
            && !flow.photo_terminal
        {
            // A timeout or closed workspace isn't a native upload terminal.
            // Retain the file and prevent another photo mutation until Closed.
            if let Some(stage) = flow.staged_photo.take() {
                self.settings.unsettled_photo = Some(stage);
                result = Outcome::Unverified("The photo request has not settled. Close and reopen your Telegram session before changing the photo again. Nothing will be retried automatically.".into());
            }
        } else if flow.field == Field::Photo
            && flow.stage == Stage::Verify
            && matches!(&result, Outcome::Unverified(_))
        {
            result = Outcome::Unverified("Telegram confirmed the upload, but the current main profile photo could not be verified. Refresh before reviewing another change.".into());
        }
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
                if field == Field::Photo && self.settings.unsettled_photo.is_some() {
                    self.profile_event(generation, Event::Ready { serial, field, result: Err("A previous photo request did not settle. Close and reopen your Telegram session before changing the photo again.".into()) });
                    return;
                }
                if field == Field::Birthday
                    && (owner.is_none() || self.native_visibility_identity() != owner)
                {
                    self.profile_event(generation,Event::Ready{serial,field,result:Err("Connect to your verified Telegram account to review birthday and visibility.".into())});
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
                    photo: None,
                    staged_photo: None,
                    photo_terminal: false,
                    photo_user_seen: None,
                    photo_full_seen: None,
                    photo_wait: None,
                    photo_rechecked: false,
                    birthday_removal: false,
                    birthday_base_visibility: None,
                    birthday_date_seen: None,
                    birthday_visibility_seen: None,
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
            Command::ConfirmBirthdayRemoval { serial, base } => {
                let Some(flow) = self.own_profile_active(generation, serial) else {
                    if self.settings.generation == generation
                        && self
                            .settings
                            .workspace
                            .as_ref()
                            .and_then(|w| w.self_profile.flow.as_ref())
                            .is_some_and(|p| {
                                p.serial == serial
                                    && p.field == Field::Birthday
                                    && p.stage == Stage::Review
                            })
                    {
                        self.finish_profile(generation,serial,Outcome::Rejected("The account or person review changed. No birthday change was requested.".into()));
                    }
                    return;
                };
                if flow.field != Field::Birthday || flow.stage != Stage::Review {
                    return;
                }
                if flow.base.as_ref() != Some(&base)
                    || !base.can_remove_birthday()
                    || Instant::now() >= flow.deadline
                {
                    self.finish_profile(generation, serial, Outcome::Rejected(CHANGED.into()));
                    return;
                }
                let flow = self.own_profile_mut().flow.as_mut().unwrap();
                flow.birthday_removal = true;
                // We do not claim a verified current visibility after removal.
                flow.desired = Some(Value::Birthday(BirthdaySnapshot {
                    date: None,
                    visibility: None,
                }));
                flow.read = Read::default();
                flow.stage = Stage::Check;
                flow.deadline = Instant::now() + WAIT;
                self.profile_read(generation, serial, Stage::Check);
            }
            Command::ConfirmPhoto {
                serial,
                base,
                photo,
            } => {
                let Some(flow) = self.own_profile_active(generation, serial) else {
                    return;
                };
                if flow.field != Field::Photo || flow.stage != Stage::Review {
                    return;
                }
                if flow.base.as_ref() != Some(&base)
                    || !matches!(&base.value, Value::Photo(_))
                    || Instant::now() >= flow.deadline
                {
                    self.finish_profile(generation, serial, Outcome::Rejected(CHANGED.into()));
                    return;
                }
                let flow = self.own_profile_mut().flow.as_mut().unwrap();
                flow.photo = Some(photo);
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
            if flow.field == Field::Photo && matches!(kind(v), "ok" | "error") {
                let p = self.own_profile_mut().flow.as_mut().unwrap();
                p.photo_terminal = true;
                p.staged_photo = None;
                p.photo = None;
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
        if flow.field == Field::Photo {
            self.profile_photo_read_reply(op, v);
            return;
        }
        if flow.field == Field::Birthday {
            self.profile_birthday_read_reply(op, v);
            return;
        }
        let value = match op.part {
            Part::Current => match flow.field {
                Field::Name => name(v, flow.owner),
                Field::Username => username(v, flow.owner),
                Field::Bio => bio(v),
                Field::Photo | Field::Birthday => unreachable!("handled above"),
            },
            Part::Limit => None,
            Part::Availability
            | Part::Write
            | Part::PhotoFull
            | Part::BirthdayFull
            | Part::BirthdayVisibility => unreachable!(),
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
    fn profile_birthday_read_reply(&mut self, op: Operation, v: &Json) {
        let (g, s) = (op.generation, op.serial);
        let Some(flow) = self.own_profile_active(g, s) else {
            return;
        };
        let Some(bit) = birthday_read_bit(op.part) else {
            return;
        };
        if flow.read.birthday_dispatched & bit == 0 {
            return;
        }
        let owner = flow.owner;
        let failure = match op.part {
            Part::Current if birthday_native::user(v, owner) => {
                let p = self.own_profile_mut().flow.as_mut().unwrap();
                p.read.birthday_user_ok = true;
                p.read.summary = profile(v);
                None
            }
            Part::BirthdayFull => match birthday_native::date(v) {
                Some(date) => {
                    self.own_profile_mut()
                        .flow
                        .as_mut()
                        .unwrap()
                        .read
                        .birthday_date = Some(date);
                    None
                }
                None => Some("Telegram did not return a readable birthday."),
            },
            Part::BirthdayVisibility if !flow.birthday_removal => {
                let visibility = birthday_native::visibility(v);
                self.own_profile_mut()
                    .flow
                    .as_mut()
                    .unwrap()
                    .read
                    .birthday_visibility = Some(visibility);
                None
            }
            _ => Some("The current own Telegram account could not be verified."),
        };
        if let Some(reason) = failure {
            self.finish_profile(
                g,
                s,
                if op.stage == Stage::Verify {
                    Outcome::Unverified(UNKNOWN.into())
                } else {
                    Outcome::Rejected(reason.into())
                },
            );
            return;
        }
        self.profile_birthday_read_done(g, s, op.stage);
    }
    fn profile_birthday_read_done(&mut self, g: u64, s: u64, stage: Stage) {
        let Some(flow) = self.own_profile_active(g, s).filter(|p| p.stage == stage) else {
            return;
        };
        let (true, Some(date)) = (flow.read.birthday_user_ok, flow.read.birthday_date) else {
            return;
        };
        let visibility = if flow.birthday_removal {
            // Preserve the reviewed presentation snapshot at preflight only.
            // No audience claim in the terminal removal result.
            None
        } else {
            let Some(visibility) = flow.read.birthday_visibility.as_ref() else {
                return;
            };
            visibility.as_ref()
        };
        let visibility_matches = flow.birthday_removal
            || (flow
                .birthday_base_visibility
                .as_ref()
                .is_none_or(|old| Some(old) == visibility)
                && flow
                    .birthday_visibility_seen
                    .as_ref()
                    .is_none_or(|seen| seen.as_ref() == visibility)
                && (visibility.is_some() || (stage == Stage::Read && date.is_some())));
        let dates_same = if stage == Stage::Verify {
            let old = match flow.base.as_ref().map(|b| &b.value) {
                Some(Value::Birthday(b)) => b.date,
                _ => return,
            };
            flow.birthday_date_seen
                .is_none_or(|seen| seen == old || seen == date)
        } else {
            flow.birthday_date_seen.is_none_or(|seen| seen == date)
        };
        if !visibility_matches || !dates_same {
            let reason = if stage == Stage::Read && visibility.is_none() {
                "The birthday has custom or unavailable visibility rules. Sedge cannot verify who may see it; review birthday privacy in Telegram first."
            } else {
                "The birthday or its visibility changed during review. No change was requested. Reopen the editor."
            };
            self.finish_profile(
                g,
                s,
                if stage == Stage::Verify {
                    Outcome::Unverified(UNKNOWN.into())
                } else {
                    Outcome::Rejected(reason.into())
                },
            );
            return;
        }
        let visibility = visibility.cloned();
        let policy = if flow.birthday_removal && stage == Stage::Check {
            match flow.base.as_ref().map(|b| &b.value) {
                Some(Value::Birthday(b)) => b.visibility,
                _ => return,
            }
        } else {
            visibility.as_ref().map(|v| v.policy)
        };
        let flow = self.own_profile_mut().flow.as_mut().unwrap();
        if stage == Stage::Read {
            flow.birthday_base_visibility = visibility.clone();
            flow.birthday_visibility_seen = Some(visibility);
            flow.birthday_date_seen = Some(date);
        }
        flow.read.value = Some(Value::Birthday(BirthdaySnapshot {
            date,
            visibility: policy,
        }));
        self.profile_read_done(g, s, stage);
    }
    fn profile_photo_read_reply(&mut self, op: Operation, v: &Json) {
        let (g, s) = (op.generation, op.serial);
        let Some(flow) = self.own_profile_active(g, s) else {
            return;
        };
        let parsed = match op.part {
            Part::Current => photo_native::user(v, flow.owner).map(|value| (Some(value), None)),
            Part::PhotoFull => photo_native::full(v).map(|value| (None, Some(value))),
            _ => None,
        };
        let Some((user, full)) = parsed else {
            self.finish_profile(g, s, if op.stage == Stage::Verify { Outcome::Unverified(UNKNOWN.into()) } else { Outcome::Rejected("The current main profile photo could not be verified. No change was requested.".into()) });
            return;
        };
        let flow = self.own_profile_mut().flow.as_mut().unwrap();
        if let Some(user) = user {
            flow.read.photo_user = Some(user);
            flow.read.summary = profile(v);
        }
        if let Some(full) = full {
            flow.read.photo_full = Some(full);
        }
        let (Some(user), Some(full)) = (flow.read.photo_user, flow.read.photo_full.as_ref()) else {
            return;
        };
        // Signed UserManager may publish the new User.profile_photo before
        // UserFull is refreshed, especially when setting a first-ever photo.
        // Wait only on this exact candidate/old full-cache pair. No duplicate
        // mutation, polling or deadline extension; one correlated re-read on
        // the matching ordinary native full-info update is permitted.
        if op.stage == Stage::Verify && !flow.photo_rechecked && !flow.changed_after_wire {
            if let (Some(candidate), Some(Value::Photo(base))) =
                (user, flow.base.as_ref().map(|b| &b.value))
            {
                if full == base
                    && !candidate.animated
                    && base.main.is_none_or(|old| old.id != candidate.id)
                    && flow
                        .photo_user_seen
                        .is_none_or(|seen| seen == base.main || seen == Some(candidate))
                    && flow.photo_full_seen.as_ref().is_none_or(|seen| {
                        seen == base
                            || (seen.main == Some(candidate) && photo_native::verified(base, seen))
                    })
                {
                    flow.photo_wait = Some(candidate);
                    flow.photo_user_seen = Some(Some(candidate));
                    self.continue_photo_readback(g, s);
                    return;
                }
            }
        }
        let coherent = photo_native::same_current(user, full);
        let coherent = coherent
            && if op.stage == Stage::Verify {
                let Some(Value::Photo(base)) = flow.base.as_ref().map(|b| &b.value) else {
                    return;
                };
                // Old observations during the native write may lag behind. A
                // changed observation must agree with the final exact readback.
                flow.photo_user_seen
                    .is_none_or(|seen| seen == base.main || seen == user)
                    && flow
                        .photo_full_seen
                        .as_ref()
                        .is_none_or(|seen| seen == base || seen == full)
            } else {
                flow.photo_user_seen.is_none_or(|seen| seen == user)
                    && flow
                        .photo_full_seen
                        .as_ref()
                        .is_none_or(|seen| seen == full)
            };
        if !coherent {
            self.finish_profile(
                g,
                s,
                if op.stage == Stage::Verify {
                    Outcome::Unverified(UNKNOWN.into())
                } else {
                    Outcome::Rejected(CHANGED.into())
                },
            );
            return;
        }
        flow.read.value = Some(Value::Photo(full.clone()));
        self.profile_read_done(g, s, op.stage);
    }
    fn continue_photo_readback(&mut self, g: u64, s: u64) {
        let Some(flow) = self
            .own_profile_active(g, s)
            .filter(|p| p.stage == Stage::Verify && !p.photo_rechecked)
        else {
            return;
        };
        let Some(candidate) = flow.photo_wait else {
            return;
        };
        if flow.changed_after_wire || Instant::now() >= flow.deadline {
            self.finish_profile(g, s, Outcome::Unverified(UNKNOWN.into()));
            return;
        }
        let Some(Value::Photo(base)) = flow.base.as_ref().map(|b| &b.value) else {
            return;
        };
        if flow
            .photo_full_seen
            .as_ref()
            .is_some_and(|seen| seen.main == Some(candidate) && photo_native::verified(base, seen))
        {
            let flow = self.own_profile_mut().flow.as_mut().unwrap();
            flow.photo_rechecked = true;
            flow.read = Read::default();
            self.profile_read(g, s, Stage::Verify);
        }
    }
    fn profile_read_done(&mut self, g: u64, s: u64, stage: Stage) {
        let Some(flow) = self.own_profile_active(g, s).filter(|p| p.stage == stage) else {
            return;
        };
        let value = flow.read.value.clone().unwrap();
        if stage == Stage::Verify {
            let matches = !flow.changed_after_wire
                && match (&value, flow.base.as_ref().map(|b| &b.value)) {
                    (Value::Photo(actual), Some(Value::Photo(base))) => {
                        flow.photo_terminal
                            && photo_native::verified(base, actual)
                            && flow
                                .photo_wait
                                .is_none_or(|candidate| actual.main == Some(candidate))
                    }
                    _ => flow.desired.as_ref() == Some(&value),
                };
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
            let request = if flow.field == Field::Photo {
                let Some(photo) = flow.photo.as_ref() else {
                    return;
                };
                let stage = match UploadStage::prepare_profile_photo(&self.options.data_dir, photo)
                {
                    Ok(stage) => stage,
                    Err(reason) => {
                        self.finish_profile(g, s, Outcome::Rejected(reason.into()));
                        return;
                    }
                };
                let Some(request) = photo_native::write(stage.path()) else {
                    self.finish_profile(
                        g,
                        s,
                        Outcome::Rejected("Cannot prepare the selected photo.".into()),
                    );
                    return;
                };
                self.own_profile_mut().flow.as_mut().unwrap().staged_photo = Some(stage);
                request
            } else if flow.birthday_removal {
                birthday_native::remove()
            } else {
                let Some(request) = flow.desired.as_ref().and_then(write_json) else {
                    return;
                };
                request
            };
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
                request,
            );
        }
    }
    pub(crate) fn allow_native_profile_dispatch(&mut self, v: &Json, now: Instant) -> bool {
        if kind(v) == "setUserPrivacySettingRules"
            && kind(&v["setting"]) == "userPrivacySettingShowBirthdate"
        {
            return false;
        }
        let tag = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let owned = tag.and_then(|tag| match self.pending.get(&tag) {
            Some(Request::Settings(SettingsOperation::SelfProfile(op))) => Some(*op),
            _ => None,
        });
        let Some(op) = owned else {
            return !matches!(
                kind(v),
                "checkChatUsername"
                    | "setName"
                    | "setBio"
                    | "setUsername"
                    | "setProfilePhoto"
                    | "deleteProfilePhoto"
                    | "setUserProfilePhoto"
                    | "setBirthdate"
            ) && !(kind(v) == "getUserPrivacySettingRules"
                && kind(&v["setting"]) == "userPrivacySettingShowBirthdate");
        };
        let tag = tag.expect("owned operation has a tag");
        if matches!(
            op.part,
            Part::Current
                | Part::PhotoFull
                | Part::BirthdayFull
                | Part::BirthdayVisibility
                | Part::Limit
        ) {
            let allowed = self
                .own_profile_active(op.generation, op.serial)
                .is_some_and(|p| {
                    if p.stage != op.stage
                        || now >= p.deadline
                        || (p.field == Field::Birthday
                            && birthday_read_bit(op.part)
                                .is_none_or(|bit| p.read.birthday_dispatched & bit != 0))
                    {
                        return false;
                    }
                    let mut exact = match (op.part, p.field) {
                        (Part::Current, Field::Bio)
                        | (Part::PhotoFull, Field::Photo)
                        | (Part::BirthdayFull, Field::Birthday) => {
                            json!({"@type":"getUserFullInfo","user_id":p.owner})
                        }
                        (
                            Part::Current,
                            Field::Name | Field::Username | Field::Photo | Field::Birthday,
                        ) => {
                            json!({"@type":"getMe"})
                        }
                        (Part::BirthdayVisibility, Field::Birthday) if !p.birthday_removal => {
                            birthday_native::visibility_get()
                        }
                        (Part::Limit, Field::Bio) => {
                            json!({"@type":"getOption","name":"bio_length_max"})
                        }
                        _ => return false,
                    };
                    exact["@extra"] = v["@extra"].clone();
                    exact == *v
                });
            if allowed
                && self
                    .own_profile_active(op.generation, op.serial)
                    .is_some_and(|p| p.field == Field::Birthday)
            {
                self.own_profile_mut()
                    .flow
                    .as_mut()
                    .unwrap()
                    .read
                    .birthday_dispatched |= birthday_read_bit(op.part).unwrap();
            }
            return allowed;
        }
        if op.part == Part::Availability {
            let allowed = op.stage == Stage::Availability && self.own_profile_active(op.generation, op.serial).is_some_and(|p| {
                p.stage == Stage::AvailabilityQueued && now < p.deadline
                    && matches!(p.desired.as_ref(), Some(Value::Username(candidate)) if { let mut exact=availability_json(p.owner,candidate); exact["@extra"]=v["@extra"].clone(); exact==*v })
            });
            if allowed {
                let p = self.own_profile_mut().flow.as_mut().unwrap();
                p.stage = Stage::Availability;
                p.deadline = now + WAIT;
            }
            return allowed;
        }
        let allowed = op.stage == Stage::Wire
            && op.part == Part::Write
            && self
                .own_profile_active(op.generation, op.serial)
                .is_some_and(|p| {
                    p.stage == Stage::Queued && now < p.deadline && {
                        let expected = if p.field == Field::Photo {
                            p.staged_photo
                                .as_ref()
                                .zip(p.photo.as_ref())
                                .filter(|(stage, photo)| photo.matches_stage(stage.path()))
                                .and_then(|(stage, _)| photo_native::write(stage.path()))
                        } else if p.birthday_removal && p.field == Field::Birthday {
                            Some(birthday_native::remove())
                        } else {
                            p.desired.as_ref().and_then(write_json)
                        };
                        expected.is_some_and(|mut exact| {
                            exact["@extra"] = v["@extra"].clone();
                            exact == *v
                        })
                    }
                });
        if allowed {
            let p = self.own_profile_mut().flow.as_mut().unwrap();
            p.stage = Stage::Wire;
            p.deadline = now
                + if p.field == Field::Photo {
                    Duration::from_secs(180)
                } else {
                    WAIT
                };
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
        if field == Field::Photo {
            self.observe_own_photo(g, s, owner, v);
            return;
        }
        if field == Field::Birthday {
            self.observe_own_birthday(g, s, owner, v);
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
    fn observe_own_birthday(&mut self, g: u64, s: u64, owner: i64, v: &Json) {
        let Some(flow) = self.own_profile_active(g, s) else {
            return;
        };
        let wire = matches!(flow.stage, Stage::Wire | Stage::Verify);
        let base = flow.base.as_ref().and_then(|b| match &b.value {
            Value::Birthday(b) => Some(*b),
            _ => None,
        });
        let desired = flow.desired.as_ref().and_then(|b| match b {
            Value::Birthday(b) => Some(*b),
            _ => None,
        });
        let mut conflict;
        if birthday_native::visibility_update(v) {
            // Removal cannot reveal the date. A visibility-only change after
            // its separate confirmation is unrelated to exact date absence.
            if flow.birthday_removal {
                return;
            }
            let current = (v["setting"] == json!({"@type":"userPrivacySettingShowBirthdate"}))
                .then(|| birthday_native::visibility(&v["rules"]))
                .flatten();
            if base.is_some_and(|b| b.visibility.is_none()) {
                // A removal-only review never gains write permission merely
                // from a later visibility update. Reopen to edit the date.
                return;
            }
            let expected = flow
                .birthday_visibility_seen
                .as_ref()
                .or(flow.read.birthday_visibility.as_ref());
            conflict = expected.is_some_and(|old| old != &current)
                || (base.is_some() && current.is_none());
            self.own_profile_mut()
                .flow
                .as_mut()
                .unwrap()
                .birthday_visibility_seen = Some(current);
        } else if kind(v) == "updateUserFullInfo" && v["user_id"].as_i64() == Some(owner) {
            let current = birthday_native::date(&v["user_full_info"]);
            conflict = current.is_none();
            if wire {
                let base = base.map(|b| b.date);
                let desired = desired.map(|b| b.date);
                let already_desired = flow.birthday_date_seen == desired;
                conflict |= (already_desired && current != desired)
                    || (current != desired && current != base);
            } else {
                let expected = base
                    .map(|b| b.date)
                    .or(flow.read.birthday_date)
                    .or(flow.birthday_date_seen);
                conflict |= expected.is_some_and(|old| current != Some(old));
            }
            self.own_profile_mut()
                .flow
                .as_mut()
                .unwrap()
                .birthday_date_seen = current;
        } else {
            return;
        }
        if conflict {
            if wire {
                self.own_profile_mut()
                    .flow
                    .as_mut()
                    .unwrap()
                    .changed_after_wire = true;
            } else {
                self.finish_profile(g,s,Outcome::Rejected("Your birthday or its visibility changed during review. No change was requested. Reopen the editor.".into()));
            }
        }
    }
    fn observe_own_photo(&mut self, g: u64, s: u64, owner: i64, v: &Json) {
        let parsed = match kind(v) {
            "updateUser" if v["user"]["id"].as_i64() == Some(owner) => {
                photo_native::user(&v["user"], owner).map(|user| (Some(user), None))
            }
            "updateUserFullInfo" if v["user_id"].as_i64() == Some(owner) => {
                photo_native::full(&v["user_full_info"]).map(|full| (None, Some(full)))
            }
            _ => return,
        };
        let Some(p) = self.own_profile_active(g, s) else {
            return;
        };
        let wire = matches!(p.stage, Stage::Wire | Stage::Verify);
        let base = match p.base.as_ref().map(|b| &b.value) {
            Some(Value::Photo(base)) => Some(base),
            _ => None,
        };
        let mut conflict = parsed.is_none();
        if let Some((user, full)) = &parsed {
            if let Some(user) = user {
                if wire {
                    if let Some(base) = base {
                        // Old then one new static candidate is the normal update
                        // sequence; another candidate or reversion is ambiguous.
                        conflict |= if *user == base.main {
                            p.photo_user_seen.is_some_and(|seen| seen != base.main)
                        } else {
                            user.is_none_or(|q| {
                                q.animated || base.main.is_some_and(|old| old.id == q.id)
                            }) || p
                                .photo_user_seen
                                .is_some_and(|seen| seen != base.main && seen != *user)
                        };
                    } else {
                        conflict = true;
                    }
                } else {
                    let expected = base
                        .map(|b| b.main)
                        .or(p.read.photo_user)
                        .or(p.photo_user_seen);
                    conflict |= expected.is_some_and(|old| old != *user);
                }
            }
            if let Some(full) = full {
                if wire {
                    if let Some(base) = base {
                        conflict |= if full == base {
                            p.photo_full_seen.as_ref().is_some_and(|seen| seen != base)
                        } else {
                            !photo_native::verified(base, full)
                                || p.photo_full_seen
                                    .as_ref()
                                    .is_some_and(|seen| seen != base && seen != full)
                        };
                    } else {
                        conflict = true;
                    }
                } else {
                    let expected = base
                        .or(p.read.photo_full.as_ref())
                        .or(p.photo_full_seen.as_ref());
                    conflict |= expected.is_some_and(|old| old != full);
                }
            }
        }
        if conflict && !wire {
            self.finish_profile(g, s, Outcome::Rejected(CHANGED.into()));
            return;
        }
        let p = self.own_profile_mut().flow.as_mut().unwrap();
        p.changed_after_wire |= conflict;
        if let Some((user, full)) = parsed {
            if let Some(user) = user {
                p.photo_user_seen = Some(user);
            }
            if let Some(full) = full {
                p.photo_full_seen = Some(full);
            }
        }
        self.continue_photo_readback(g, s);
    }
    pub(in crate::state) fn recheck_birthday_profile_context(&mut self) {
        let g = self.settings.generation;
        let Some(p) = self
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.self_profile.flow.as_ref())
            .filter(|p| p.field == Field::Birthday)
        else {
            return;
        };
        if self.native_visibility_identity() != Some(p.owner)
            || self.profile_owner() != Some(p.owner)
        {
            let (serial, stage) = (p.serial, p.stage);
            self.finish_profile(g,serial,if matches!(stage,Stage::Wire|Stage::Verify){Outcome::Unverified("Telegram account or connection changed before the birthday was verified. Refresh before reviewing another change.".into())}else{Outcome::Rejected("Telegram account or connection changed. No birthday change was requested.".into())});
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
            // If only privacy failed to return in the bounded initial read,
            // allow removal-only after an exact dispatched self/date proof.
            if p.field == Field::Birthday
                && stage == Stage::Read
                && p.read.birthday_user_ok
                && p.read.birthday_date.is_some_and(|date| date.is_some())
                && p.read.birthday_visibility.is_none()
                && p.read.birthday_dispatched == 7
                && self.own_profile_active(g, s).is_some()
            {
                let p = self.own_profile_mut().flow.as_mut().unwrap();
                p.read.birthday_visibility = Some(None);
                p.birthday_visibility_seen = Some(None);
                self.profile_birthday_read_done(g, s, Stage::Read);
                return;
            }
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
