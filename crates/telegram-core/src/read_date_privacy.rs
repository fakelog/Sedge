//! Signed TDLib 1.8.66 private-chat read timestamp privacy. This account
//! setting is entirely separate from required normal message read/typing
//! reporting. No local ghost mode or direct global-privacy RPC.
use super::*;
use crate::privacy::ReadDateSnapshot;

#[derive(Default)]
pub(super) struct ReadDateState {
    serial: u64,
    revision: u64,
    value: Option<(i64, bool)>,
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
    previous: bool,
    requested: bool,
    phase: Phase,
    dispatched: bool,
    deadline: Instant,
}
impl ReadDateState {
    pub(super) fn busy(&self) -> bool {
        self.change.is_some()
    }
    pub(super) fn owns_review(&self, revision: u64, requested: bool) -> bool {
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
fn show_date(v: &Value) -> Option<bool> {
    (kind(v) == "readDatePrivacySettings"
        && v.as_object().is_some_and(|o| {
            o.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "@type" | "show_read_date" | "@extra" | "@client_id"
                )
            })
        }))
    .then(|| v["show_read_date"].as_bool())
    .flatten()
}
fn wire_get() -> Value {
    json!({"@type":"getReadDatePrivacySettings"})
}
fn wire_set(requested: bool) -> Value {
    // Never pass a null settings object: signed constructor interprets null
    // as a restriction. Explicit required bool only.
    json!({"@type":"setReadDatePrivacySettings","settings":{"@type":"readDatePrivacySettings","show_read_date":requested}})
}
fn op_serial(op: Operation) -> u64 {
    match op {
        Operation::ReadDateRead(_, s)
        | Operation::ReadDatePreflight(_, s)
        | Operation::ReadDateWrite(_, s)
        | Operation::ReadDateVerify(_, s) => s,
        _ => unreachable!(),
    }
}
fn change_op(g: u64, c: &Change) -> Operation {
    match c.phase {
        Phase::Preflight => Operation::ReadDatePreflight(g, c.serial),
        Phase::Write => Operation::ReadDateWrite(g, c.serial),
        Phase::Verify => Operation::ReadDateVerify(g, c.serial),
    }
}
fn unavailable(v: &Value) -> String {
    if kind(v) == "error" {
        error(v)
    } else {
        "Telegram returned unreadable read timestamp privacy.".into()
    }
}
impl State {
    fn date_privacy(&mut self) -> &mut ReadDateState {
        &mut self.privacy_for().read_date
    }
    fn date_privacy_ref(&self) -> Option<&ReadDateState> {
        self.settings
            .workspace
            .as_ref()
            .map(|w| &w.privacy.read_date)
    }
    fn date_owner(&self, g: u64) -> Option<i64> {
        (self.settings_active(g) && self.settings.workspace.as_ref()?.privacy.opened)
            .then(|| self.native_visibility_identity())
            .flatten()
    }
    fn date_publish(
        &mut self,
        g: u64,
        value: Option<(i64, bool)>,
        can_change: bool,
        why: Option<String>,
    ) {
        let can_change = can_change && !self.global_privacy_write_pending();
        let slot = self.date_privacy();
        let revision = slot.revision.checked_add(1);
        slot.value = value.filter(|_| revision.is_some());
        slot.can_change = can_change && slot.value.is_some();
        if let Some(revision) = revision {
            slot.revision = revision;
        }
        let result = slot
            .value
            .map(|(_, show_read_date)| ReadDateSnapshot {
                revision: slot.revision,
                show_read_date,
                can_change: slot.can_change,
            })
            .ok_or_else(|| why.unwrap_or_else(|| "Read timestamp privacy is unavailable.".into()));
        self.privacy_event(g, P::ReadDateSnapshot { result });
    }
    fn date_finish(&mut self, g: u64, outcome: Outcome) {
        let Some(c) = self.date_privacy().change.take() else {
            return;
        };
        self.privacy_event(
            g,
            P::ReadDateChanged {
                revision: c.revision,
                requested: c.requested,
                outcome,
            },
        );
    }
    fn date_get(&mut self, op: Operation) {
        self.request(
            Request::Settings(SettingsOperation::Privacy(op)),
            wire_get(),
        );
    }
    pub(super) fn read_date_begin_read(&mut self, g: u64) {
        if let Some(r) = self.date_privacy().read.take() {
            self.remove_privacy_request(Operation::ReadDateRead(g, r.serial), false);
        }
        self.date_privacy().value = None;
        self.date_privacy().can_change = false;
        let Some(owner) = self.date_owner(g) else {
            return self.date_publish(
                g,
                None,
                false,
                Some("Connect to Telegram to load read timestamp privacy.".into()),
            );
        };
        let Some(serial) = self.date_privacy().next() else {
            return self.date_publish(
                g,
                None,
                false,
                Some("Read timestamp privacy is unavailable in this session.".into()),
            );
        };
        self.date_privacy().read = Some(Read {
            serial,
            owner,
            deadline: Instant::now() + TIMEOUT,
            dispatched: false,
        });
        self.date_get(Operation::ReadDateRead(g, serial));
    }
    pub(super) fn read_date_apply(
        &mut self,
        g: u64,
        revision: u64,
        previous: bool,
        requested: bool,
    ) {
        let owner = self.date_owner(g);
        if self.global_privacy_write_pending() {
            self.privacy_event(g,P::ReadDateChanged{revision,requested,outcome:Outcome::Rejected("A previous account privacy change has not settled. Wait for Telegram or reconnect; no change was requested.".into())});
            return;
        }
        let s = self.date_privacy();
        if owner.is_none()
            || !s.can_change
            || s.read.is_some()
            || s.revision != revision
            || s.value != owner.map(|owner| (owner, previous))
            || previous == requested
        {
            self.privacy_event(g,P::ReadDateChanged{revision,requested,outcome:Outcome::Rejected("The current read timestamp privacy could not be verified. Refresh and review again.".into())});
            return;
        }
        let Some(serial) = s.next() else {
            self.privacy_event(
                g,
                P::ReadDateChanged {
                    revision,
                    requested,
                    outcome: Outcome::Rejected(
                        "Read timestamp privacy is unavailable in this session.".into(),
                    ),
                },
            );
            return;
        };
        s.change = Some(Change {
            serial,
            owner: owner.unwrap(),
            revision,
            previous,
            requested,
            phase: Phase::Preflight,
            dispatched: false,
            deadline: Instant::now() + TIMEOUT,
        });
        self.date_get(Operation::ReadDatePreflight(g, serial));
    }
    /// A native disconnection, identity loss or expired stage cannot carry
    /// a previously reviewed account setting across a different connection.
    fn date_abort(&mut self, g: u64, why: &str) {
        let read = self.date_privacy().read.take();
        if let Some(r) = read {
            self.remove_privacy_request(Operation::ReadDateRead(g, r.serial), false);
        }
        let change = self
            .date_privacy()
            .change
            .as_ref()
            .map(|c| (change_op(g, c), c.phase, c.dispatched));
        if let Some((op, _, _)) = change {
            self.remove_privacy_request(op, false);
        }
        self.date_publish(
            g,
            None,
            false,
            Some(format!("{why} Refresh to check the current setting.")),
        );
        if let Some((_, phase, dispatched)) = change {
            let outcome = match (phase, dispatched) {
                (Phase::Preflight, _) | (Phase::Write, false) => {
                    Outcome::Rejected(format!("{why} No change was requested."))
                }
                _ => Outcome::Unverified(format!(
                    "{why} The change was not verified. Refresh to check; no request was retried."
                )),
            };
            self.date_finish(g, outcome);
        }
    }
    pub(in crate::state) fn recheck_read_date_context(&mut self) {
        let g = self.settings.generation;
        let Some(owner) = self.date_privacy_ref().and_then(|s| s.identity()) else {
            return;
        };
        if self.date_owner(g) != Some(owner) {
            // Called on each native update/command, not only on a periodic
            // timer; a disconnect/reconnect burst cannot revive an old grant.
            self.date_abort(g, "Telegram account or connection changed.");
        }
    }
    pub(super) fn read_date_tick(&mut self, g: u64, now: Instant) {
        let timed_out = self.date_privacy_ref().is_some_and(|s| {
            s.read.as_ref().is_some_and(|r| now >= r.deadline)
                || s.change.as_ref().is_some_and(|c| now >= c.deadline)
        });
        if timed_out {
            self.date_abort(g, "Telegram did not return the reviewed setting in time.");
        }
    }
    fn date_op_current(&self, op: Operation, now: Instant) -> bool {
        let g = op.generation();
        let Some(owner) = self.date_owner(g) else {
            return false;
        };
        let Some(s) = self.date_privacy_ref() else {
            return false;
        };
        let serial = op_serial(op);
        match op {
            Operation::ReadDateRead(..) => s.read.as_ref().is_some_and(|r| {
                r.serial == serial && r.owner == owner && now < r.deadline && !r.dispatched
            }),
            _ => s.change.as_ref().is_some_and(|c| {
                c.owner == owner
                    && change_op(g, c) == op
                    && now < c.deadline
                    && !c.dispatched
                    && (c.phase != Phase::Write
                        || (!self.global_privacy_write_pending()
                            && s.can_change
                            && s.revision == c.revision
                            && s.value == Some((owner, c.previous))))
            }),
        }
    }
    /// Exact native owner and body check immediately before physically
    /// reaching TDLib. A duplicate cannot consume the original reply owner.
    pub(in crate::state) fn allow_native_read_date_privacy_dispatch(
        &mut self,
        raw: &Value,
        now: Instant,
    ) -> bool {
        let method = kind(raw);
        let native = matches!(
            method,
            "getReadDatePrivacySettings" | "setReadDatePrivacySettings"
        );
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let owned = tag.and_then(|tag| match self.pending.get(&tag) {
            Some(Request::Settings(SettingsOperation::Privacy(op))) if op.read_date() => Some(*op),
            _ => None,
        });
        let Some(op) = owned else {
            return !native;
        };
        let g = op.generation();
        let s = self.date_privacy_ref();
        let already = s.is_some_and(|s| match op {
            Operation::ReadDateRead(..) => s
                .read
                .as_ref()
                .is_some_and(|r| r.serial == op_serial(op) && r.dispatched),
            _ => s
                .change
                .as_ref()
                .is_some_and(|c| change_op(g, c) == op && c.dispatched),
        });
        if already {
            return false;
        }
        let exact = match op {
            Operation::ReadDateWrite(..) => s
                .and_then(|s| s.change.as_ref())
                .map(|c| wire_set(c.requested)),
            _ => Some(wire_get()),
        }
        .is_some_and(|mut expected| {
            expected["@extra"] = raw["@extra"].clone();
            expected == *raw
        });
        if exact && self.date_op_current(op, now) {
            let s = self.date_privacy();
            match op {
                Operation::ReadDateRead(..) => {
                    let r = s.read.as_mut().unwrap();
                    r.dispatched = true;
                    r.deadline = now + TIMEOUT;
                }
                _ => {
                    let c = s.change.as_mut().unwrap();
                    c.dispatched = true;
                    c.deadline = now + TIMEOUT;
                }
            }
            return true;
        }
        // Only abort the matching current owner. A detached stale payload
        // must not cancel another native review.
        let matching = s.is_some_and(|s| match op {
            Operation::ReadDateRead(..) => {
                s.read.as_ref().is_some_and(|r| r.serial == op_serial(op))
            }
            _ => s.change.as_ref().is_some_and(|c| change_op(g, c) == op),
        });
        if self.settings.generation == g && matching {
            self.date_abort(
                g,
                "The reviewed read timestamp setting expired before dispatch.",
            );
        } else if let Some(tag) = tag {
            self.pending.remove(&tag);
        }
        false
    }
    pub(super) fn read_date_privacy_reply(&mut self, op: Operation, v: &Value) {
        let g = op.generation();
        let now = Instant::now();
        let owner = self.date_owner(g);
        if let Operation::ReadDateRead(..) = op {
            let current = self
                .date_privacy_ref()
                .and_then(|s| s.read.as_ref())
                .filter(|r| r.serial == op_serial(op) && r.dispatched);
            let Some(r) = current else {
                return;
            };
            let valid = owner == Some(r.owner) && now < r.deadline;
            let read_owner = r.owner;
            self.date_privacy().read = None;
            if !valid {
                return self.date_publish(
                    g,
                    None,
                    false,
                    Some("Telegram account or connection changed. Refresh to check.".into()),
                );
            }
            let value = show_date(v).map(|b| (read_owner, b));
            return self.date_publish(g, value, true, Some(unavailable(v)));
        }
        let Some(c) = self
            .date_privacy_ref()
            .and_then(|s| s.change.as_ref())
            .filter(|c| change_op(g, c) == op && c.dispatched)
        else {
            return;
        };
        if owner != Some(c.owner) || now >= c.deadline {
            return self.date_abort(
                g,
                "The reviewed read timestamp context changed before the native reply.",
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
                let incoming = show_date(v).map(|b| (owner, b));
                let s = self.date_privacy();
                if incoming != Some((owner, previous))
                    || s.revision != revision
                    || !s.can_change
                    || s.value != incoming
                {
                    self.date_publish(g, incoming, false, Some(unavailable(v)));
                    return self.date_finish(g,Outcome::Rejected("The current read timestamp privacy changed or could not be checked. No change was requested. Refresh and review again.".into()));
                }
                let c = s.change.as_mut().unwrap();
                c.phase = Phase::Write;
                c.dispatched = false;
                c.deadline = now + TIMEOUT;
                self.request(
                    Request::Settings(SettingsOperation::Privacy(Operation::ReadDateWrite(
                        g, serial,
                    ))),
                    wire_set(requested),
                );
            }
            Phase::Write => {
                if kind(v) != "ok" {
                    let why = unavailable(v);
                    self.date_publish(
                        g,
                        None,
                        false,
                        Some("Refresh to check the current read timestamp privacy.".into()),
                    );
                    return self.date_finish(g,Outcome::Unverified(format!("Telegram did not confirm the requested change: {why}. No request was retried.")));
                }
                let c = self.date_privacy().change.as_mut().unwrap();
                c.phase = Phase::Verify;
                c.dispatched = false;
                c.deadline = now + TIMEOUT;
                self.date_get(Operation::ReadDateVerify(g, serial));
            }
            Phase::Verify => {
                let value = show_date(v).map(|b| (owner, b));
                let verified = value == Some((owner, requested));
                self.date_publish(g, value, verified, Some(unavailable(v)));
                self.date_finish(g,if verified {Outcome::Verified} else {Outcome::Unverified("Telegram accepted the change, but the requested read timestamp privacy was not verified. Refresh to check; no request was retried.".into())});
            }
        }
    }
}
