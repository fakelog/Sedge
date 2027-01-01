#[path = "archive_settings.rs"]
mod archive;
#[path = "read_date_privacy.rs"]
mod read_date;
use super::{E, Operation as SettingsOperation, Request, State, TIMEOUT, error, kind};
use crate::{
    Event,
    privacy::{
        Audience, CurrentPolicy, Outcome, Policy, PrivacyCommand as C, PrivacyEvent as P, Rule,
        Setting, Snapshot,
    },
};
use serde_json::{Value, json};
use std::time::Instant;

const MAX_RULES: usize = 1100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) enum Operation {
    Read(u64, Setting, u64),
    Preflight(u64, Setting, u64),
    Write(u64, Setting, u64),
    Verify(u64, Setting, u64),
    ReadDateRead(u64, u64),
    ReadDatePreflight(u64, u64),
    ReadDateWrite(u64, u64),
    ReadDateVerify(u64, u64),
    ArchiveRead(u64, u64),
    ArchivePreflight(u64, u64),
    ArchiveWrite(u64, u64),
    ArchiveVerify(u64, u64),
}
impl Operation {
    pub(super) fn generation(self) -> u64 {
        match self {
            Self::Read(g, _, _)
            | Self::Preflight(g, _, _)
            | Self::Write(g, _, _)
            | Self::Verify(g, _, _)
            | Self::ReadDateRead(g, _)
            | Self::ReadDatePreflight(g, _)
            | Self::ReadDateWrite(g, _)
            | Self::ReadDateVerify(g, _)
            | Self::ArchiveRead(g, _)
            | Self::ArchivePreflight(g, _)
            | Self::ArchiveWrite(g, _)
            | Self::ArchiveVerify(g, _) => g,
        }
    }
    fn archive(self) -> bool {
        matches!(
            self,
            Self::ArchiveRead(..)
                | Self::ArchivePreflight(..)
                | Self::ArchiveWrite(..)
                | Self::ArchiveVerify(..)
        )
    }
    fn read_date(self) -> bool {
        matches!(
            self,
            Self::ReadDateRead(..)
                | Self::ReadDatePreflight(..)
                | Self::ReadDateWrite(..)
                | Self::ReadDateVerify(..)
        )
    }
}
#[derive(Default)]
pub(super) struct Privacy {
    opened: bool,
    slots: [Slot; 3],
    serial: u64,
    change: Option<Change>,
    read_date: read_date::ReadDateState,
    archive: archive::ArchiveState,
}
#[derive(Default)]
struct Slot {
    revision: u64,
    raw: Option<Vec<Value>>,
    read: Option<(u64, Instant)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Preflight,
    Write,
    Verify,
}
struct Change {
    serial: u64,
    setting: Setting,
    revision: u64,
    reviewed: Vec<Value>,
    requested: Policy,
    step: Step,
    deadline: Instant,
    conflict: bool,
    verify_revision: u64,
}
impl Privacy {
    pub(super) fn busy(&self) -> bool {
        self.change.is_some() || self.read_date.busy() || self.archive.busy()
    }
}
fn setting_name(s: Setting) -> &'static str {
    match s {
        Setting::PhoneNumber => "userPrivacySettingShowPhoneNumber",
        Setting::Status => "userPrivacySettingShowStatus",
        Setting::ProfilePhoto => "userPrivacySettingShowProfilePhoto",
    }
}
fn setting_from(v: &Value) -> Option<Setting> {
    Setting::ALL.into_iter().find(|s| bare(v, setting_name(*s)))
}
fn setting_wire(s: Setting) -> Value {
    json!({"@type":setting_name(s)})
}
pub(super) fn rules(v: &Value) -> Option<Vec<Value>> {
    if kind(v) != "userPrivacySettingRules" {
        return None;
    }
    let r = v["rules"].as_array()?;
    (r.len() <= MAX_RULES && r.iter().all(Value::is_object)).then(|| r.clone())
}
const ALL: &str = "userPrivacySettingRuleAllowAll";
const CONTACTS: &str = "userPrivacySettingRuleAllowContacts";
const DENY: &str = "userPrivacySettingRuleRestrictAll";
fn bare(v: &Value, t: &str) -> bool {
    kind(v) == t && v.as_object().is_some_and(|o| o.len() == 1)
}
pub(super) fn simple(r: &[Value]) -> Option<Policy> {
    // First-match semantics. Do not simplify any extra/exception rule, even if
    // shadowed by an earlier global rule: the exact original vector stays read-only.
    match r {
        [] => Some(Policy::Nobody),
        [v] if bare(v, ALL) => Some(Policy::Everyone),
        [v] if bare(v, CONTACTS) => Some(Policy::Contacts),
        [v] if bare(v, DENY) => Some(Policy::Nobody),
        [a, b] if bare(a, CONTACTS) && bare(b, DENY) => Some(Policy::Contacts),
        _ => None,
    }
}
fn summary(v: &Value) -> Rule {
    let known = |audience, allow| {
        if allow {
            Rule::Allow(audience)
        } else {
            Rule::Restrict(audience)
        }
    };
    let plain = |audience, allow| {
        if v.as_object().is_some_and(|o| o.len() == 1) {
            known(audience, allow)
        } else {
            Rule::Unknown
        }
    };
    let persons = |field: &str, group, allow| {
        let Some(ids) = v[field].as_array().filter(|a| {
            a.iter().all(|id| {
                id.as_i64().is_some_and(|n| {
                    (if group { n != 0 } else { n > 0 }) && n.unsigned_abs() < (1u64 << 53)
                })
            })
        }) else {
            return Rule::Unknown;
        };
        if !v.as_object().is_some_and(|o| o.len() == 2) {
            return Rule::Unknown;
        }
        known(
            if group {
                Audience::GroupMembers(ids.len())
            } else {
                Audience::People(ids.len())
            },
            allow,
        )
    };
    match kind(v) {
        ALL => plain(Audience::Everyone, true),
        CONTACTS => plain(Audience::Contacts, true),
        DENY => plain(Audience::Everyone, false),
        "userPrivacySettingRuleRestrictContacts" => plain(Audience::Contacts, false),
        "userPrivacySettingRuleAllowBots" => plain(Audience::Bots, true),
        "userPrivacySettingRuleRestrictBots" => plain(Audience::Bots, false),
        "userPrivacySettingRuleAllowPremiumUsers" => plain(Audience::PremiumUsers, true),
        "userPrivacySettingRuleAllowUsers" => persons("user_ids", false, true),
        "userPrivacySettingRuleRestrictUsers" => persons("user_ids", false, false),
        "userPrivacySettingRuleAllowChatMembers" => persons("chat_ids", true, true),
        "userPrivacySettingRuleRestrictChatMembers" => persons("chat_ids", true, false),
        _ => Rule::Unknown,
    }
}
fn snapshot(slot: &Slot) -> Option<Snapshot> {
    let r = slot.raw.as_ref()?;
    Some(Snapshot {
        revision: slot.revision,
        policy: simple(r)
            .map(CurrentPolicy::Simple)
            .unwrap_or_else(|| CurrentPolicy::Custom(r.iter().map(summary).collect())),
    })
}
fn wire_policy(v: Policy) -> Value {
    // TDLib 1.8.66 strips a trailing RestrictAll before serializing to Telegram;
    // unmatched audiences are denied by the TL contract.
    json!({"@type":"userPrivacySettingRules","rules":[{"@type":match v{
        Policy::Everyone=>ALL,Policy::Contacts=>CONTACTS,Policy::Nobody=>DENY
    }}]})
}
fn unavailable(v: &Value) -> String {
    if kind(v) == "error" {
        error(v)
    } else {
        "Telegram returned unreadable privacy rules.".into()
    }
}
impl State {
    fn privacy_event(&mut self, g: u64, event: P) {
        self.events.push_back(Event::Settings(E::Privacy {
            generation: g,
            event,
        }));
    }
    fn privacy_for(&mut self) -> &mut Privacy {
        &mut self
            .settings
            .workspace
            .as_mut()
            .expect("settings scope")
            .privacy
    }
    fn privacy_publish(
        &mut self,
        g: u64,
        setting: Setting,
        raw: Option<Vec<Value>>,
        error: Option<String>,
    ) {
        let slot = &mut self.privacy_for().slots[setting.index()];
        if slot.raw != raw || raw.is_none() {
            slot.revision += 1;
        }
        slot.raw = raw;
        let result = snapshot(slot)
            .ok_or_else(|| error.unwrap_or_else(|| "Privacy rules are unavailable.".into()));
        self.privacy_event(g, P::Snapshot { setting, result });
    }
    fn finish_privacy(&mut self, g: u64, outcome: Outcome) {
        let Some(c) = self.privacy_for().change.take() else {
            return;
        };
        self.privacy_event(
            g,
            P::Changed {
                setting: c.setting,
                revision: c.revision,
                requested: c.requested,
                outcome,
            },
        );
    }
    fn get_privacy(&mut self, op: Operation, s: Setting) {
        self.request(
            Request::Settings(SettingsOperation::Privacy(op)),
            json!({"@type":"getUserPrivacySettingRules","setting":setting_wire(s)}),
        );
    }
    /// Cancel a queued set before it is handed to TDLib. A sent mutation cannot
    /// be canceled by forgetting its response.
    fn remove_privacy_request(&mut self, op: Operation, only_unsent: bool) -> bool {
        let tag = self.pending.iter().find_map(|(tag, q)| {
            matches!(q,Request::Settings(SettingsOperation::Privacy(p)) if *p==op).then_some(*tag)
        });
        let Some(tag) = tag else { return false };
        let text = tag.to_string();
        let queued = self
            .requests
            .iter()
            .position(|r| r["@extra"].as_str() == Some(&text));
        if only_unsent && queued.is_none() {
            return false;
        }
        if let Some(i) = queued {
            self.requests.remove(i);
        }
        self.pending.remove(&tag);
        true
    }
    pub(super) fn privacy_command(&mut self, g: u64, cmd: C) {
        if !self.settings_active(g) {
            return;
        }
        let w = self.settings.workspace.as_ref().unwrap();
        if w.phase.is_some() || w.privacy.busy() || w.blocked.busy() || w.self_profile.busy() {
            // Another account operation may already have claimed the
            // shared gate before its event reached the UI. Settle a new
            // read-date review as rejected; never contradict an identical
            // read-date owner already in progress.
            match cmd {
                C::ApplyReadDate { revision, requested, .. } if !w.privacy.read_date.owns_review(revision,requested) => self.privacy_event(g,P::ReadDateChanged{revision,requested,outcome:Outcome::Rejected("Another account change is pending. No read timestamp change was requested.".into())}),
                C::ApplyArchive { revision, requested, .. } if !w.privacy.archive.owns_review(revision,requested) => self.privacy_event(g,P::ArchiveChanged{revision,requested,outcome:Outcome::Rejected("Another account change is pending. No archive change was requested.".into())}),
                C::ReadArchive => self.privacy_event(g,P::ArchiveSnapshot{result:Err("Finish the pending account change before loading archive settings.".into())}),
                _ => {}
            }
            return;
        }
        match cmd {
            C::Read => {
                self.privacy_for().opened = true;
                for s in Setting::ALL {
                    let old = self.privacy_for().slots[s.index()].read.take();
                    if let Some((serial, _)) = old {
                        self.remove_privacy_request(Operation::Read(g, s, serial), false);
                    }
                    let p = self.privacy_for();
                    p.serial += 1;
                    let serial = p.serial;
                    let slot = &mut p.slots[s.index()];
                    slot.raw = None;
                    slot.revision += 1;
                    slot.read = Some((serial, Instant::now() + TIMEOUT));
                    self.get_privacy(Operation::Read(g, s, serial), s);
                }
                self.read_date_begin_read(g);
                if self.privacy_for().archive.opened() {
                    self.archive_begin_read(g);
                }
            }
            C::ReadArchive => self.archive_begin_read(g),
            C::ApplyArchive {
                revision,
                previous,
                requested,
            } => self.archive_apply(g, revision, previous, requested),
            C::ApplyReadDate {
                revision,
                previous,
                requested,
            } => self.read_date_apply(g, revision, previous, requested),
            C::Apply {
                setting,
                revision,
                previous,
                requested,
            } => {
                let p = self.privacy_for();
                let slot = &p.slots[setting.index()];
                let raw = slot
                    .raw
                    .as_ref()
                    .filter(|r| {
                        p.opened
                            && slot.read.is_none()
                            && slot.revision == revision
                            && simple(r) == Some(previous)
                            && previous != requested
                    })
                    .cloned();
                let Some(reviewed) = raw else {
                    self.privacy_event(g,P::Changed{setting,revision,requested,outcome:Outcome::Rejected("Privacy rules changed or cannot be safely edited. Refresh and review again.".into())});
                    return;
                };
                p.serial += 1;
                let serial = p.serial;
                p.change = Some(Change {
                    serial,
                    setting,
                    revision,
                    reviewed,
                    requested,
                    step: Step::Preflight,
                    deadline: Instant::now() + TIMEOUT,
                    conflict: false,
                    verify_revision: 0,
                });
                self.get_privacy(Operation::Preflight(g, setting, serial), setting);
            }
        }
    }
    pub(super) fn privacy_reply(&mut self, op: Operation, v: &Value) {
        let g = op.generation();
        if !self.settings_active(g) || !self.privacy_for().opened {
            return;
        }
        if op.read_date() {
            self.read_date_privacy_reply(op, v);
            return;
        }
        if op.archive() {
            self.archive_reply(op, v);
            return;
        }
        let raw = rules(v);
        match op {
            Operation::Read(_, s, serial) => {
                let slot = &mut self.privacy_for().slots[s.index()];
                if !slot.read.is_some_and(|(n, _)| n == serial) {
                    return;
                }
                slot.read = None;
                self.privacy_publish(g, s, raw, Some(unavailable(v)));
            }
            Operation::Preflight(_, s, serial) => {
                let p = self.privacy_for();
                let Some(change) = p
                    .change
                    .as_mut()
                    .filter(|c| c.step == Step::Preflight && c.setting == s && c.serial == serial)
                else {
                    return;
                };
                let slot = &p.slots[s.index()];
                if raw.as_ref() != Some(&change.reviewed)
                    || slot.revision != change.revision
                    || slot.raw.as_ref() != Some(&change.reviewed)
                {
                    self.privacy_publish(g, s, raw, Some(unavailable(v)));
                    return self.finish_privacy(g,Outcome::Rejected("Privacy rules changed or could not be checked. No change was requested.".into()));
                }
                let requested = change.requested;
                change.step = Step::Write;
                change.deadline = Instant::now() + TIMEOUT;
                self.request(Request::Settings(SettingsOperation::Privacy(Operation::Write(g,s,serial))),json!({"@type":"setUserPrivacySettingRules","setting":setting_wire(s),"rules":wire_policy(requested)}));
            }
            Operation::Write(_, s, serial) => {
                let p = self.privacy_for();
                let Some(change) = p
                    .change
                    .as_mut()
                    .filter(|c| c.step == Step::Write && c.setting == s && c.serial == serial)
                else {
                    return;
                };
                if kind(v) == "ok" {
                    change.step = Step::Verify;
                    change.deadline = Instant::now() + TIMEOUT;
                    change.verify_revision = p.slots[s.index()].revision;
                    self.get_privacy(Operation::Verify(g, s, serial), s);
                } else {
                    self.privacy_publish(
                        g,
                        s,
                        None,
                        Some("Refresh this privacy setting before changing it again.".into()),
                    );
                    self.finish_privacy(g,if kind(v)=="error"{Outcome::Rejected(error(v))}else{Outcome::Unverified("Telegram did not confirm this change. Refresh to check the current rules.".into())});
                }
            }
            Operation::Verify(_, s, serial) => {
                let p = self.privacy_for();
                let Some(change) = p
                    .change
                    .as_ref()
                    .filter(|c| c.step == Step::Verify && c.setting == s && c.serial == serial)
                else {
                    return;
                };
                let slot = &p.slots[s.index()];
                // A later update is never overwritten by a stale correlated read.
                let latest = slot.revision == change.verify_revision || slot.raw == raw;
                let verified = latest
                    && !change.conflict
                    && raw.as_ref().and_then(|r| simple(r)) == Some(change.requested);
                if latest {
                    self.privacy_publish(g, s, raw, Some(unavailable(v)));
                }
                self.finish_privacy(g,if verified{Outcome::Verified}else{Outcome::Unverified("Telegram accepted the change, but the requested rules could not be verified. Refresh to check; no request was retried.".into())});
            }
            Operation::ReadDateRead(..)
            | Operation::ReadDatePreflight(..)
            | Operation::ReadDateWrite(..)
            | Operation::ReadDateVerify(..)
            | Operation::ArchiveRead(..)
            | Operation::ArchivePreflight(..)
            | Operation::ArchiveWrite(..)
            | Operation::ArchiveVerify(..) => unreachable!("global privacy handled separately"),
        }
    }
    pub(super) fn privacy_update(&mut self, v: &Value) {
        let g = self.settings.generation;
        if !self.settings_active(g) || !self.privacy_for().opened {
            return;
        }
        let Some(s) = setting_from(&v["setting"]) else {
            return;
        };
        let incoming = rules(&v["rules"]);
        let p = self.privacy_for();
        let slot = &mut p.slots[s.index()];
        let read = slot.read.take();
        let changed = slot.raw != incoming;
        if let Some((serial, _)) = read {
            self.remove_privacy_request(Operation::Read(g, s, serial), false);
        }
        if !changed && read.is_none() {
            return;
        }
        let transaction = self
            .privacy_for()
            .change
            .as_ref()
            .filter(|c| c.setting == s)
            .map(|c| (c.step, c.serial, c.requested));
        let mut rejected = false;
        if let Some((step, serial, requested)) = transaction {
            match step {
                Step::Preflight => {
                    self.remove_privacy_request(Operation::Preflight(g, s, serial), false);
                    rejected = true;
                }
                Step::Write
                    if self.remove_privacy_request(Operation::Write(g, s, serial), true) =>
                {
                    rejected = true;
                }
                Step::Write | Step::Verify => {
                    if incoming.as_ref().and_then(|r| simple(r)) != Some(requested) {
                        self.privacy_for().change.as_mut().unwrap().conflict = true;
                    }
                }
            }
        }
        self.privacy_publish(
            g,
            s,
            incoming,
            Some("Telegram reported unreadable privacy rules.".into()),
        );
        if rejected {
            self.finish_privacy(
                g,
                Outcome::Rejected(
                    "Privacy rules changed during review. No change was requested.".into(),
                ),
            );
        }
    }
    pub(super) fn tick_privacy(&mut self, g: u64, now: Instant) {
        if !self.settings_active(g) || !self.privacy_for().opened {
            return;
        }
        self.read_date_tick(g, now);
        self.archive_tick(g, now);
        for s in Setting::ALL {
            if let Some((serial, _)) = self.privacy_for().slots[s.index()]
                .read
                .filter(|(_, t)| now >= *t)
            {
                self.privacy_for().slots[s.index()].read = None;
                self.remove_privacy_request(Operation::Read(g, s, serial), false);
                self.privacy_publish(
                    g,
                    s,
                    None,
                    Some("Telegram did not return these rules. Refresh to try again.".into()),
                );
            }
        }
        if let Some((step, s, serial)) = self
            .privacy_for()
            .change
            .as_ref()
            .filter(|c| now >= c.deadline)
            .map(|c| (c.step, c.setting, c.serial))
        {
            let op = match step {
                Step::Preflight => Operation::Preflight(g, s, serial),
                Step::Write => Operation::Write(g, s, serial),
                Step::Verify => Operation::Verify(g, s, serial),
            };
            self.remove_privacy_request(op, false);
            self.privacy_publish(
                g,
                s,
                None,
                Some("Refresh to check the current privacy rules.".into()),
            );
            self.finish_privacy(g,match step{
                Step::Preflight=>Outcome::Rejected("Privacy rules could not be checked. No change was requested.".into()),
                Step::Write=>Outcome::Unverified("Telegram did not confirm this change. Refresh to check the current rules.".into()),
                Step::Verify=>Outcome::Unverified("Telegram accepted the change, but the requested rules could not be verified. Refresh to check.".into()),
            });
        }
    }
}
