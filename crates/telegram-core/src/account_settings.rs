#[path = "blocked_settings.rs"]
pub(super) mod blocked_settings;
#[path = "privacy_settings.rs"]
mod privacy_settings;
#[path = "self_profile_state.rs"]
mod self_profile_state;
#[path = "storage_settings.rs"]
mod storage_settings;
use super::{Request, State, error, kind, number};
use crate::{
    AuthStage, Event,
    settings::{
        ConnectedBot, DeviceList, DeviceSession, OwnProfile, SettingsCommand as C,
        SettingsEvent as E, Termination,
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_SESSIONS: usize = 10000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Operation {
    SelfProfile(self_profile_state::Operation),
    Storage(storage_settings::Operation),
    Blocked(blocked_settings::Operation),
    Privacy(privacy_settings::Operation),
    Profile(u64),
    Devices(u64),
    BusinessBot(u64),
    Preflight(u64, u64),
    Terminate(u64, u64),
    Verify(u64, u64),
}
impl Operation {
    fn generation(self) -> u64 {
        match self {
            Self::SelfProfile(op) => op.generation(),
            Self::Blocked(op) => op.generation(),
            Self::Privacy(p) => p.generation(),
            Self::Storage(p) => p.generation(),
            Self::Profile(g)
            | Self::Devices(g)
            | Self::BusinessBot(g)
            | Self::Preflight(g, _)
            | Self::Terminate(g, _)
            | Self::Verify(g, _) => g,
        }
    }
}

#[derive(Default)]
pub(super) struct Settings {
    generation: u64,
    workspace: Option<Workspace>,
    // On a missing terminal reply, TDLib may still own the upload path.
    unsettled_photo: Option<crate::staging::Stage>,
    // TDLib archive and read-date setters both read/replace the same complete
    // server globalPrivacySettings object. A physically sent request can
    // outlive a UI timeout; release only on its exact native terminal or Closed.
    global_privacy_wire: Option<u64>,
}
struct Workspace {
    self_profile: self_profile_state::SelfProfile,
    storage: storage_settings::Storage,
    blocked: blocked_settings::Blocked,
    privacy: privacy_settings::Privacy,
    loading: [bool; 3],
    initial_deadline: Instant,
    devices: Option<DeviceList>,
    serial: u64,
    phase: Option<Phase>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Preflight,
    Terminate,
    Verify,
}
struct Phase {
    step: Step,
    reviewed: DeviceSession,
    current_id: i64,
    deadline: Instant,
}
impl Settings {
    pub(super) fn switch_busy(&self) -> bool {
        self.unsettled_photo.is_some()
            || self.global_privacy_wire.is_some()
            || self.workspace.as_ref().is_some_and(|w| {
                w.phase.is_some()
                    || w.self_profile.switch_busy()
                    || w.blocked.busy()
                    || w.privacy.busy()
            })
    }

    pub(super) fn export_scope_blocked(&self) -> bool {
        self.workspace.is_some()
    }
    pub(super) fn close(&mut self) {
        self.workspace = None;
    }
}
fn field(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    // Names from other applications may contain misleading control characters.
    // Preserve readable text but never pass newlines or bidi overrides to the UI.
    Some(
        s.chars()
            .filter(|c| {
                !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(160)
            .collect::<String>()
            .trim()
            .to_owned(),
    )
}
fn profile(v: &Value) -> Option<OwnProfile> {
    if kind(v) != "user" || !(1..=(1i64 << 53) - 1).contains(&number(&v["id"])) {
        return None;
    }
    let name = [field(&v["first_name"])?, field(&v["last_name"])?]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut active_usernames = Vec::new();
    if let Some(names) = v["usernames"]["active_usernames"].as_array() {
        for raw in names.iter().take(32) {
            if let Some(u) = raw.as_str().filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }) {
                active_usernames.push(u.to_owned());
            }
        }
    }
    let masked_phone = v["phone_number"].as_str().and_then(|s| {
        // Never retain the full phone number in the projected state or events.
        let n = s.strip_prefix('+').unwrap_or(s);
        if n.len() > 4 && n.len() <= 32 && n.bytes().all(|c| c.is_ascii_digit()) {
            Some(format!("•••• {}", &n[n.len() - 2..]))
        } else {
            None
        }
    });
    Some(OwnProfile {
        name,
        active_usernames,
        masked_phone,
    })
}
fn parse_id(v: &Value) -> Option<i64> {
    let raw = v.as_str()?;
    let parsed: i64 = raw.parse().ok()?;
    // Do not round an int64 through a JSON float/JavaScript safe integer.
    (parsed != 0 && parsed.to_string() == raw).then_some(parsed)
}
fn date(v: &Value) -> Option<i32> {
    i32::try_from(v.as_i64()?).ok().filter(|n| *n >= 0)
}
fn device(v: &Value) -> Option<DeviceSession> {
    if kind(v) != "session" {
        return None;
    }
    Some(DeviceSession {
        id: parse_id(&v["id"])?,
        current: v["is_current"].as_bool()?,
        unconfirmed: v["is_unconfirmed"].as_bool()?,
        password_pending: v["is_password_pending"].as_bool()?,
        application: field(&v["application_name"])?,
        application_version: field(&v["application_version"])?,
        device: field(&v["device_model"])?,
        platform: field(&v["platform"])?,
        system_version: field(&v["system_version"])?,
        login_date: date(&v["log_in_date"])?,
        last_active_date: date(&v["last_active_date"])?,
    })
}
fn devices(v: &Value) -> Option<DeviceList> {
    if kind(v) != "sessions" {
        return None;
    }
    let ttl = i32::try_from(v["inactive_session_ttl_days"].as_i64()?).ok()?;
    let rows = v["sessions"].as_array()?;
    if !(1..=366).contains(&ttl) || rows.len() > MAX_SESSIONS {
        return None;
    }
    let mut sessions = Vec::with_capacity(rows.len());
    let mut seen = HashSet::new();
    for row in rows {
        let row = device(row)?;
        if !seen.insert(row.id) {
            return None;
        }
        sessions.push(row);
    }
    // A malformed, truncated, or foreign roster cannot establish absence.
    if sessions.iter().filter(|s| s.current).count() != 1 {
        return None;
    }
    Some(DeviceList {
        sessions,
        inactive_ttl_days: ttl,
    })
}
fn current_id(list: &DeviceList) -> Option<i64> {
    list.sessions.iter().find(|s| s.current).map(|s| s.id)
}
fn reviewed_matches(a: &DeviceSession, b: &DeviceSession) -> bool {
    let mut a = a.clone();
    // Last active is expected to advance while a review dialog is open.
    a.last_active_date = b.last_active_date;
    !a.current && !b.current && &a == b
}
fn failure(v: &Value, message: &str) -> String {
    if kind(v) == "error" {
        error(v)
    } else {
        message.into()
    }
}
fn bot(v: &Value) -> Result<Option<ConnectedBot>, String> {
    if kind(v) == "error" && v["code"] == 404 {
        return Ok(None);
    }
    let id = number(&v["bot"]["bot_user_id"]);
    if kind(v) == "businessConnectedBotInfo"
        && kind(&v["bot"]) == "businessConnectedBot"
        && (1..=(1i64 << 53) - 1).contains(&id)
    {
        return Ok(Some(ConnectedBot { user_id: id }));
    }
    Err(failure(v, "Connected business bot status is unavailable."))
}

impl State {
    pub(super) fn settings_workspace_open(&self) -> bool {
        self.settings.workspace.is_some()
    }
    pub(super) fn self_profile_edit_active(&self) -> bool {
        self.settings
            .workspace
            .as_ref()
            .is_some_and(|w| w.self_profile.busy())
    }
    fn settings_active(&self, g: u64) -> bool {
        self.auth == AuthStage::Ready
            && !self.profile_identity_blocked()
            && !self.account.signing_out()
            && self.settings.generation == g
            && self.settings.workspace.is_some()
    }
    pub(super) fn global_privacy_write_pending(&self) -> bool {
        self.settings.global_privacy_wire.is_some()
    }
    pub(super) fn mark_global_privacy_dispatch(&mut self, v: &Value) {
        // Only called after every exact send gate has succeeded.
        if matches!(
            kind(v),
            "setArchiveChatListSettings" | "setReadDatePrivacySettings"
        ) {
            let tag = v["@extra"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .expect("owned global privacy write");
            debug_assert!(self.settings.global_privacy_wire.is_none());
            self.settings.global_privacy_wire = Some(tag);
        }
    }
    pub(super) fn settle_global_privacy_dispatch(&mut self, v: &Value) {
        let tag = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let terminal = kind(v) == "ok"
            || (kind(v) == "error"
                && v["code"]
                    .as_i64()
                    .is_some_and(|code| i32::try_from(code).is_ok())
                && v["message"].is_string());
        if terminal && tag.is_some() && tag == self.settings.global_privacy_wire {
            self.settings.global_privacy_wire = None;
        }
    }
    pub(super) fn release_closed_global_privacy(&mut self) {
        self.settings.global_privacy_wire = None;
    }
    pub(super) fn release_closed_profile_photo(&mut self) {
        self.settings.unsettled_photo = None;
    }
    pub(super) fn close_settings(&mut self) {
        self.finish_self_profile_on_close();
        self.finish_archive_on_close();
        self.close_storage_reads();
        self.finish_blocked_session();
        // An authorization transition can arrive in the same receive burst as
        // a successful preflight. Never dispatch a queued settings mutation
        // after the workspace/account is invalidated. Read-date reads also
        // require the exact current Privacy workspace and account owner.
        let writes: HashSet<_> = self
            .pending
            .iter()
            .filter_map(|(tag, r)| {
                matches!(
                    r,
                    Request::Settings(
                        Operation::Terminate(..)
                            | Operation::Privacy(
                                privacy_settings::Operation::Write(..)
                                    | privacy_settings::Operation::ReadDateRead(..)
                                    | privacy_settings::Operation::ReadDatePreflight(..)
                                    | privacy_settings::Operation::ReadDateWrite(..)
                                    | privacy_settings::Operation::ReadDateVerify(..)
                                    | privacy_settings::Operation::ArchiveRead(..)
                                    | privacy_settings::Operation::ArchivePreflight(..)
                                    | privacy_settings::Operation::ArchiveWrite(..)
                                    | privacy_settings::Operation::ArchiveVerify(..)
                            )
                            | Operation::Blocked(blocked_settings::Operation::Write(..))
                    )
                )
                .then(|| tag.to_string())
            })
            .collect();
        self.requests
            .retain(|r| !r["@extra"].as_str().is_some_and(|tag| writes.contains(tag)));
        self.settings.close();
        self.pending
            .retain(|_, r| !matches!(r, Request::Settings(_)));
    }
    fn settings_result(&mut self, g: u64, id: i64, result: Termination) {
        if let Some(w) = self.settings.workspace.as_mut() {
            w.phase = None;
        }
        self.events.push_back(Event::Settings(E::Termination {
            generation: g,
            session_id: id,
            result,
        }));
    }
    fn settings_devices(&mut self, g: u64, result: Result<DeviceList, String>) {
        if let Some(w) = self.settings.workspace.as_mut() {
            w.devices = result.as_ref().ok().cloned();
        }
        self.events.push_back(Event::Settings(E::Devices {
            generation: g,
            result,
        }))
    }
    pub(super) fn settings_command(&mut self, cmd: C) {
        match cmd {
            C::SelfProfile { generation, action } => self.self_profile_command(generation, action),
            C::Storage { generation, action } => self.storage_command(generation, action),
            C::Privacy { generation, action } => self.privacy_command(generation, action),
            C::Blocked { generation, action } => self.blocked_command(generation, action),
            C::Browse { generation: g } => {
                if g == 0
                    || g <= self.settings.generation
                    || self.settings.workspace.as_ref().is_some_and(|w| {
                        w.phase.is_some()
                            || w.privacy.busy()
                            || w.blocked.busy()
                            || w.self_profile.busy()
                    })
                {
                    return;
                }
                self.close_members_scope();
                self.close_group_info_scope();
                self.cancel_contact_management_scope(
                    "Settings opened before the contact change was submitted.",
                );
                self.cancel_context_block_scope("Settings opened before the block was submitted.");
                self.close_settings();
                self.settings.generation = g;
                if self.auth != AuthStage::Ready || self.account.signing_out() {
                    return;
                }
                self.settings.workspace = Some(Workspace {
                    storage: Default::default(),
                    loading: [true; 3],
                    privacy: Default::default(),
                    blocked: Default::default(),
                    self_profile: Default::default(),
                    initial_deadline: Instant::now() + TIMEOUT,
                    devices: None,
                    serial: 0,
                    phase: None,
                });
                for (op, method) in [
                    (Operation::Profile(g), "getMe"),
                    (Operation::Devices(g), "getActiveSessions"),
                    (Operation::BusinessBot(g), "getBusinessConnectedBot"),
                ] {
                    self.request(Request::Settings(op), json!({"@type":method}));
                }
            }
            C::Dismiss { generation: g } if self.settings.generation == g => {
                if self.settings.workspace.as_ref().is_none_or(|w| {
                    w.phase.is_none() && !w.privacy.busy() && !w.self_profile.busy()
                }) && self.cancel_blocked_before_leave(g)
                {
                    self.close_settings();
                }
            }
            C::Terminate {
                generation: g,
                session,
            } if self.settings_active(g) => {
                let w = self.settings.workspace.as_mut().unwrap();
                // One outstanding mutation; never queue another or automatically retry.
                if w.phase.is_some()
                    || w.privacy.busy()
                    || w.blocked.busy()
                    || w.self_profile.busy()
                {
                    return;
                }
                let current = w.devices.as_ref().and_then(current_id);
                if w.loading.iter().any(|b| *b)
                    || current.is_none()
                    || session.current
                    || !w
                        .devices
                        .as_ref()
                        .is_some_and(|l| l.sessions.contains(&session))
                {
                    return self.settings_result(
                        g,
                        session.id,
                        Termination::Rejected(
                            "Device changed. Refresh and review it again.".into(),
                        ),
                    );
                }
                w.serial += 1;
                let serial = w.serial;
                w.phase = Some(Phase {
                    step: Step::Preflight,
                    reviewed: session,
                    current_id: current.unwrap(),
                    deadline: Instant::now() + TIMEOUT,
                });
                self.request(
                    Request::Settings(Operation::Preflight(g, serial)),
                    json!({"@type":"getActiveSessions"}),
                );
            }
            _ => {}
        }
    }
    pub(super) fn settings_reply(&mut self, op: Operation, v: &Value) {
        if let Operation::SelfProfile(p) = op {
            self.self_profile_reply(p, v);
            return;
        }
        if let Operation::Storage(p) = op {
            self.storage_reply(p, v);
            return;
        }
        if let Operation::Blocked(p) = op {
            self.blocked_reply(p, v);
            return;
        }
        if let Operation::Privacy(p) = op {
            self.privacy_reply(p, v);
            return;
        }
        let g = op.generation();
        if !self.settings_active(g) {
            return;
        }
        let w = self.settings.workspace.as_mut().unwrap();
        match op {
            Operation::Profile(_) if w.loading[0] => {
                w.loading[0] = false;
                self.events.push_back(Event::Settings(E::Profile {
                    generation: g,
                    result: profile(v)
                        .ok_or_else(|| failure(v, "Account details are unavailable.")),
                }));
            }
            Operation::Devices(_) if w.loading[1] => {
                w.loading[1] = false;
                self.settings_devices(
                    g,
                    devices(v).ok_or_else(|| failure(v, "The active device list is unavailable.")),
                );
            }
            Operation::BusinessBot(_) if w.loading[2] => {
                w.loading[2] = false;
                self.events.push_back(Event::Settings(E::BusinessBot {
                    generation: g,
                    result: bot(v),
                }));
            }
            Operation::Preflight(_, serial)
                if w.serial == serial
                    && w.phase.as_ref().is_some_and(|p| p.step == Step::Preflight) =>
            {
                let p = w.phase.as_ref().unwrap();
                let id = p.reviewed.id;
                let fresh = devices(v);
                let same = fresh.as_ref().is_some_and(|list| {
                    current_id(list) == Some(p.current_id)
                        && list
                            .sessions
                            .iter()
                            .any(|s| reviewed_matches(&p.reviewed, s))
                });
                if !same {
                    let result = fresh
                        .filter(|list| current_id(list) == Some(p.current_id))
                        .ok_or_else(|| failure(v, "Unable to verify the selected device."));
                    self.settings_devices(g, result);
                    return self.settings_result(g, id, Termination::Rejected("The device could not be matched to your review. No termination was requested.".into()));
                }
                w.devices = fresh;
                let p = w.phase.as_mut().unwrap();
                p.step = Step::Terminate;
                p.deadline = Instant::now() + TIMEOUT;
                self.request(
                    Request::Settings(Operation::Terminate(g, serial)),
                    json!({"@type":"terminateSession","session_id":id.to_string()}),
                );
            }
            Operation::Terminate(_, serial)
                if w.serial == serial
                    && w.phase.as_ref().is_some_and(|p| p.step == Step::Terminate) =>
            {
                let p = w.phase.as_mut().unwrap();
                let id = p.reviewed.id;
                if kind(v) == "ok" {
                    p.step = Step::Verify;
                    p.deadline = Instant::now() + TIMEOUT;
                    self.request(
                        Request::Settings(Operation::Verify(g, serial)),
                        json!({"@type":"getActiveSessions"}),
                    );
                } else {
                    self.settings_devices(
                        g,
                        Err("Refresh devices before another termination attempt.".into()),
                    );
                    let outcome = if kind(v) == "error" {
                        Termination::Rejected(error(v))
                    } else {
                        Termination::Unverified("Telegram did not confirm the termination request. Refresh devices to verify.".into())
                    };
                    self.settings_result(g, id, outcome);
                }
            }
            Operation::Verify(_, serial)
                if w.serial == serial
                    && w.phase.as_ref().is_some_and(|p| p.step == Step::Verify) =>
            {
                let p = w.phase.as_ref().unwrap();
                let id = p.reviewed.id;
                let fresh = devices(v);
                let same = fresh
                    .as_ref()
                    .is_some_and(|list| current_id(list) == Some(p.current_id));
                let absent = same
                    && fresh
                        .as_ref()
                        .is_some_and(|l| !l.sessions.iter().any(|s| s.id == id));
                let result = if absent {
                    Termination::Verified
                } else {
                    Termination::Unverified("Telegram accepted the request, but the device's removal was not verified. Refresh the list; no request was retried.".into())
                };
                // If account/current device changed, don't present that roster as the active account.
                let list = if same {
                    fresh.unwrap()
                } else {
                    self.settings_devices(
                        g,
                        Err("Unable to verify the active device list.".into()),
                    );
                    return self.settings_result(g, id, result);
                };
                self.settings_devices(g, Ok(list));
                self.settings_result(g, id, result);
            }
            _ => {}
        }
    }

    pub(crate) fn tick_settings(&mut self, now: Instant) {
        self.tick_members(now);
        self.tick_group_info(now);
        self.tick_read_date(now);
        self.tick_bot_action(now);
        self.tick_contact_management(now);
        self.tick_context_block(now);
        let g = self.settings.generation;
        if !self.settings_active(g) {
            return;
        }
        let w = self.settings.workspace.as_mut().unwrap();
        if now >= w.initial_deadline && w.loading.iter().any(|b| *b) {
            let expired = std::mem::replace(&mut w.loading, [false; 3]);
            let why = || "Telegram did not return these details. Refresh to try again.".to_owned();
            for (done, event) in expired.into_iter().zip([
                E::Profile {
                    generation: g,
                    result: Err(why()),
                },
                E::Devices {
                    generation: g,
                    result: Err(why()),
                },
                E::BusinessBot {
                    generation: g,
                    result: Err(why()),
                },
            ]) {
                if done {
                    self.events.push_back(Event::Settings(event));
                }
            }
            self.pending.retain(|_, r| !matches!(r, Request::Settings(Operation::Profile(n) | Operation::Devices(n) | Operation::BusinessBot(n)) if *n == g));
        }
        if let Some(p) = w.phase.as_ref().filter(|p| now >= p.deadline) {
            let step = p.step;
            let id = p.reviewed.id;
            let serial = w.serial;
            self.pending.retain(|_, r| !matches!(r, Request::Settings(Operation::Preflight(n,s)|Operation::Terminate(n,s)|Operation::Verify(n,s)) if (*n,*s)==(g,serial)));
            self.settings_devices(g, Err("The active device list needs refreshing.".into()));
            let result = match step {
                Step::Preflight => Termination::Rejected("Could not recheck the device. No termination was requested.".into()),
                Step::Terminate => Termination::Unverified("Telegram did not confirm whether the device was terminated. Refresh devices to verify.".into()),
                Step::Verify => Termination::Unverified("Telegram accepted the request, but removal was not verified. Refresh devices to verify.".into()),
            };
            self.settings_result(g, id, result);
        }
        self.tick_profile(g, now);
        self.tick_storage(g, now);
        self.tick_privacy(g, now);
        self.tick_blocked(g, now);
    }
    pub(super) fn consume_block_list_update(&mut self, cid: i64, is_main: bool) {
        self.blocked_list_update(cid, is_main);
    }
    pub(super) fn consume_blocked_user_update(&mut self, v: &Value) {
        self.blocked_user_update(v);
    }
    pub(super) fn consume_blocked_chat_update(&mut self, v: &Value) {
        self.blocked_chat_update(v);
    }
    pub(super) fn consume_blocked_group_update(&mut self, v: &Value) {
        self.blocked_group_update(v);
    }
    pub(super) fn consume_blocked_title_update(&mut self, cid: i64, title: &Value) {
        self.blocked_title_update(cid, title);
    }
    pub(super) fn consume_privacy_update(&mut self, v: &Value) {
        self.privacy_update(v);
    }
}
