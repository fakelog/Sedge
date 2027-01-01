//! Signed TDLib 1.8.66 archive behavior. Native get/set aggregate with
//! read-date privacy; Sedge does not move chats or auto-mute unknown users.
use super::*;
use crate::privacy::{ArchiveMode, ArchiveSettings, ArchiveSnapshot};

#[derive(Default)]
pub(super) struct ArchiveState {
    opened: bool,
    revision: u64,
    serial: u64,
    value: Option<(i64, ArchiveSettings)>,
    can_change: bool,
    read: Option<Read>,
    change: Option<Change>,
}
struct Read {
    serial: u64,
    owner: i64,
    deadline: Instant,
    dispatched: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Preflight,
    Write,
    Verify,
}
struct Change {
    serial: u64,
    owner: i64,
    revision: u64,
    previous: ArchiveSettings,
    requested: ArchiveMode,
    phase: Phase,
    deadline: Instant,
    dispatched: bool,
}
impl ArchiveState {
    pub(super) fn busy(&self) -> bool {
        self.change.is_some()
    }
    pub(super) fn opened(&self) -> bool {
        self.opened
    }
    pub(super) fn owns_review(&self, revision: u64, requested: ArchiveMode) -> bool {
        self.change
            .as_ref()
            .is_some_and(|c| c.revision == revision && c.requested == requested)
    }
    fn next(&mut self) -> Option<u64> {
        self.serial = self.serial.checked_add(1)?;
        Some(self.serial)
    }
    fn identity(&self) -> Option<i64> {
        self.change
            .as_ref()
            .map(|c| c.owner)
            .or(self.read.as_ref().map(|r| r.owner))
            .or(self.value.map(|v| v.0))
    }
}
fn native(v: &Value) -> Option<ArchiveSettings> {
    if kind(v) != "archiveChatListSettings"
        || !v.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "@type"
                    | "@extra"
                    | "@client_id"
                    | "archive_and_mute_new_chats_from_unknown_users"
                    | "keep_unmuted_chats_archived"
                    | "keep_chats_from_folders_archived"
            )
        })
    {
        return None;
    }
    Some(ArchiveSettings {
        archive_and_mute_unknown: v["archive_and_mute_new_chats_from_unknown_users"].as_bool()?,
        keep_unmuted: v["keep_unmuted_chats_archived"].as_bool()?,
        keep_folder_chats: v["keep_chats_from_folders_archived"].as_bool()?,
    })
}
fn get() -> Value {
    json!({"@type":"getArchiveChatListSettings"})
}
fn set(settings: ArchiveSettings) -> Value {
    json!({"@type":"setArchiveChatListSettings","settings":{"@type":"archiveChatListSettings","archive_and_mute_new_chats_from_unknown_users":settings.archive_and_mute_unknown,"keep_unmuted_chats_archived":settings.keep_unmuted,"keep_chats_from_folders_archived":settings.keep_folder_chats}})
}
fn serial(op: Operation) -> u64 {
    match op {
        Operation::ArchiveRead(_, s)
        | Operation::ArchivePreflight(_, s)
        | Operation::ArchiveWrite(_, s)
        | Operation::ArchiveVerify(_, s) => s,
        _ => unreachable!(),
    }
}
fn change_op(g: u64, c: &Change) -> Operation {
    match c.phase {
        Phase::Preflight => Operation::ArchivePreflight(g, c.serial),
        Phase::Write => Operation::ArchiveWrite(g, c.serial),
        Phase::Verify => Operation::ArchiveVerify(g, c.serial),
    }
}
impl State {
    fn archive_ref(&self) -> Option<&ArchiveState> {
        self.settings.workspace.as_ref().map(|w| &w.privacy.archive)
    }
    fn archive_state(&mut self) -> &mut ArchiveState {
        &mut self.privacy_for().archive
    }
    fn archive_owner(&self, g: u64) -> Option<i64> {
        (self.settings_active(g)
            && self.settings.workspace.as_ref()?.privacy.opened
            && self.archive_ref()?.opened)
            .then(|| self.native_visibility_identity())
            .flatten()
    }
    fn archive_publish(
        &mut self,
        g: u64,
        value: Option<(i64, ArchiveSettings)>,
        can_change: bool,
        why: &str,
    ) {
        let can_change = can_change && !self.global_privacy_write_pending();
        let a = self.archive_state();
        let revision = a.revision.checked_add(1);
        a.value = value.filter(|_| revision.is_some());
        a.can_change = can_change && a.value.is_some();
        if let Some(revision) = revision {
            a.revision = revision;
        }
        let result = a
            .value
            .map(|(_, settings)| ArchiveSnapshot {
                revision: a.revision,
                settings,
                can_change: a.can_change,
            })
            .ok_or_else(|| why.into());
        self.privacy_event(g, P::ArchiveSnapshot { result });
    }
    fn archive_finish(&mut self, g: u64, outcome: Outcome) {
        if let Some(c) = self.archive_state().change.take() {
            self.privacy_event(
                g,
                P::ArchiveChanged {
                    revision: c.revision,
                    requested: c.requested,
                    outcome,
                },
            );
        }
    }
    fn archive_request(&mut self, op: Operation, wire: Value) {
        self.request(Request::Settings(SettingsOperation::Privacy(op)), wire);
    }
    pub(super) fn archive_begin_read(&mut self, g: u64) {
        if !self.privacy_for().opened {
            self.privacy_event(
                g,
                P::ArchiveSnapshot {
                    result: Err("Open Privacy settings first.".into()),
                },
            );
            return;
        }
        let a = self.archive_state();
        a.opened = true;
        a.value = None;
        a.can_change = false;
        if let Some(r) = a.read.take() {
            self.remove_privacy_request(Operation::ArchiveRead(g, r.serial), false);
        }
        let Some(owner) = self.archive_owner(g) else {
            return self.archive_publish(
                g,
                None,
                false,
                "Connect to Telegram to load archive settings.",
            );
        };
        let Some(serial) = self.archive_state().next() else {
            return self.archive_publish(
                g,
                None,
                false,
                "Archive settings are unavailable in this session.",
            );
        };
        self.archive_state().read = Some(Read {
            serial,
            owner,
            deadline: Instant::now() + TIMEOUT,
            dispatched: false,
        });
        self.archive_request(Operation::ArchiveRead(g, serial), get());
    }
    pub(super) fn archive_apply(
        &mut self,
        g: u64,
        revision: u64,
        previous: ArchiveSettings,
        requested: ArchiveMode,
    ) {
        let owner = self.archive_owner(g);
        let unsettled = self.global_privacy_write_pending();
        let a = self.archive_state();
        let valid = !unsettled
            && owner.is_some()
            && a.read.is_none()
            && a.can_change
            && a.revision == revision
            && a.value == owner.map(|o| (o, previous))
            && previous.mode() != requested;
        let next = valid.then(|| a.next()).flatten();
        let Some(serial) = next else {
            let reason = if unsettled {
                "A previous account privacy change has not settled. Wait for Telegram or reconnect; no change was requested."
            } else {
                "Archive settings changed or could not be verified. Refresh and review again."
            };
            self.privacy_event(
                g,
                P::ArchiveChanged {
                    revision,
                    requested,
                    outcome: Outcome::Rejected(reason.into()),
                },
            );
            return;
        };
        self.archive_state().change = Some(Change {
            serial,
            owner: owner.unwrap(),
            revision,
            previous,
            requested,
            phase: Phase::Preflight,
            deadline: Instant::now() + TIMEOUT,
            dispatched: false,
        });
        self.archive_request(Operation::ArchivePreflight(g, serial), get());
    }
    fn archive_abort(&mut self, g: u64, why: &str) {
        if let Some(r) = self.archive_state().read.take() {
            self.remove_privacy_request(Operation::ArchiveRead(g, r.serial), false);
        }
        let change = self
            .archive_state()
            .change
            .as_ref()
            .map(|c| (change_op(g, c), c.phase, c.dispatched));
        if let Some((op, _, _)) = change {
            self.remove_privacy_request(op, false);
        }
        self.archive_publish(
            g,
            None,
            false,
            &format!("{why} Refresh to check archive settings."),
        );
        if let Some((_, phase, dispatched)) = change {
            self.archive_finish(
                g,
                match (phase, dispatched) {
                    (Phase::Preflight, _) | (Phase::Write, false) => {
                        Outcome::Rejected(format!("{why} No change was requested."))
                    }
                    _ => Outcome::Unverified(format!(
                        "{why} The archive change was not verified; no request was retried."
                    )),
                },
            );
        }
    }
    pub(in crate::state) fn finish_archive_on_close(&mut self) {
        if self
            .archive_ref()
            .is_some_and(|a| a.read.is_some() || a.change.is_some())
        {
            self.archive_abort(self.settings.generation, "Archive settings closed.");
        }
    }
    pub(in crate::state) fn recheck_archive_context(&mut self) {
        let g = self.settings.generation;
        if let Some(owner) = self.archive_ref().and_then(ArchiveState::identity)
            && self.archive_owner(g) != Some(owner)
        {
            self.archive_abort(g, "Telegram account or connection changed.");
        }
    }
    pub(super) fn archive_tick(&mut self, g: u64, now: Instant) {
        if self.archive_ref().is_some_and(|a| {
            a.read.as_ref().is_some_and(|r| now >= r.deadline)
                || a.change.as_ref().is_some_and(|c| now >= c.deadline)
        }) {
            self.archive_abort(g, "Telegram did not return the archive setting in time.");
        }
    }
    pub(in crate::state) fn allow_native_archive_dispatch(
        &mut self,
        raw: &Value,
        now: Instant,
    ) -> bool {
        let native = matches!(
            kind(raw),
            "getArchiveChatListSettings" | "setArchiveChatListSettings"
        );
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let op = tag.and_then(|tag| match self.pending.get(&tag) {
            Some(Request::Settings(SettingsOperation::Privacy(op))) if op.archive() => Some(*op),
            _ => None,
        });
        let Some(op) = op else {
            return !native;
        };
        let g = op.generation();
        let owner = self.archive_owner(g);
        let unsettled = self.global_privacy_write_pending();
        let Some(a) = self.archive_ref() else {
            return false;
        };
        let (matching, dispatched, valid, expected) = match op {
            Operation::ArchiveRead(..) => {
                let r = a.read.as_ref().filter(|r| r.serial == serial(op));
                (
                    r.is_some(),
                    r.is_some_and(|r| r.dispatched),
                    r.is_some_and(|r| owner == Some(r.owner) && now < r.deadline),
                    Some(get()),
                )
            }
            _ => {
                let c = a.change.as_ref().filter(|c| change_op(g, c) == op);
                let valid = c.is_some_and(|c| {
                    owner == Some(c.owner)
                        && now < c.deadline
                        && (c.phase != Phase::Write
                            || (!unsettled
                                && a.can_change
                                && a.revision == c.revision
                                && a.value == Some((c.owner, c.previous))))
                });
                let expected = if matches!(op, Operation::ArchiveWrite(..)) {
                    c.map(|c| set(c.previous.with_mode(c.requested)))
                } else {
                    Some(get())
                };
                (
                    c.is_some(),
                    c.is_some_and(|c| c.dispatched),
                    valid,
                    expected,
                )
            }
        };
        if dispatched {
            return false;
        }
        let exact = expected.is_some_and(|mut v| {
            v["@extra"] = raw["@extra"].clone();
            v == *raw
        });
        if valid && exact {
            let a = self.archive_state();
            if matches!(op, Operation::ArchiveRead(..)) {
                let r = a.read.as_mut().unwrap();
                r.dispatched = true;
                r.deadline = now + TIMEOUT;
            } else {
                let c = a.change.as_mut().unwrap();
                c.dispatched = true;
                c.deadline = now + TIMEOUT;
            }
            return true;
        }
        if matching && self.settings.generation == g {
            self.archive_abort(g, "The reviewed archive setting expired before dispatch.");
        } else if let Some(tag) = tag {
            self.pending.remove(&tag);
        }
        false
    }
    pub(super) fn archive_reply(&mut self, op: Operation, v: &Value) {
        let g = op.generation();
        let now = Instant::now();
        let owner = self.archive_owner(g);
        if matches!(op, Operation::ArchiveRead(..)) {
            let Some(r) = self
                .archive_ref()
                .and_then(|a| a.read.as_ref())
                .filter(|r| r.serial == serial(op) && r.dispatched)
            else {
                return;
            };
            let valid = owner == Some(r.owner) && now < r.deadline;
            let identity = r.owner;
            self.archive_state().read = None;
            let value = valid.then(|| native(v).map(|n| (identity, n))).flatten();
            return self.archive_publish(
                g,
                value,
                valid,
                "Telegram returned unavailable archive settings. Refresh to check.",
            );
        }
        let Some(c) = self
            .archive_ref()
            .and_then(|a| a.change.as_ref())
            .filter(|c| change_op(g, c) == op && c.dispatched)
        else {
            return;
        };
        if owner != Some(c.owner) || now >= c.deadline {
            return self.archive_abort(
                g,
                "The account or archive settings changed before the native reply.",
            );
        }
        let (serial, owner, revision, previous, requested, phase) = (
            c.serial,
            c.owner,
            c.revision,
            c.previous,
            c.requested,
            c.phase,
        );
        match phase {
            Phase::Preflight => {
                let incoming = native(v).map(|n| (owner, n));
                let a = self.archive_state();
                if incoming != Some((owner, previous))
                    || a.revision != revision
                    || !a.can_change
                    || a.value != incoming
                {
                    self.archive_publish(
                        g,
                        incoming,
                        false,
                        "The current archive settings could not be read.",
                    );
                    return self.archive_finish(g,Outcome::Rejected("The current archive settings changed or could not be checked. No change was requested. Refresh and review again.".into()));
                }
                let c = a.change.as_mut().unwrap();
                c.phase = Phase::Write;
                c.dispatched = false;
                c.deadline = now + TIMEOUT;
                self.archive_request(
                    Operation::ArchiveWrite(g, serial),
                    set(previous.with_mode(requested)),
                );
            }
            Phase::Write => {
                if kind(v) != "ok" {
                    self.archive_publish(
                        g,
                        None,
                        false,
                        "Refresh to check the current archive settings.",
                    );
                    return self.archive_finish(
                        g,
                        Outcome::Unverified(
                            "Telegram did not confirm the archive change. No request was retried."
                                .into(),
                        ),
                    );
                }
                let c = self.archive_state().change.as_mut().unwrap();
                c.phase = Phase::Verify;
                c.dispatched = false;
                c.deadline = now + TIMEOUT;
                self.archive_request(Operation::ArchiveVerify(g, serial), get());
            }
            Phase::Verify => {
                let value = native(v).map(|n| (owner, n));
                let verified = value == Some((owner, previous.with_mode(requested)));
                self.archive_publish(
                    g,
                    value,
                    verified,
                    "Telegram returned unavailable archive settings.",
                );
                self.archive_finish(g,if verified{Outcome::Verified}else{Outcome::Unverified("Telegram accepted the change, but the exact current archive settings did not match. Refresh to check; no request was retried.".into())});
            }
        }
    }
}
