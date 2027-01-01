//! One explicit per-chat notification override. Signed TDLib 1.8.66
//! DialogNotificationSettings uses mute_for as remaining seconds and
//! INT32_MAX as absolute indefinite mute_until. setChatNotificationSettings
//! applies local native state and queues server sync, not an independent ack.
use super::*;
use std::time::{Duration, Instant};
const WAIT: Duration = Duration::from_secs(30);
#[derive(Clone, Copy, Eq, PartialEq)]
enum Step {
    Before,
    Write,
    Clock,
    After,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Queued(Step),
    Wire(Step),
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::state) struct Operation {
    target: Target,
    choice: NotificationChoice,
    step: Step,
}
pub(super) struct Work {
    target: Target,
    choice: NotificationChoice,
    owner: i64,
    original: Value,
    expected: Option<Value>,
    phase: Phase,
    deadline: Instant,
    write_at: Option<Instant>,
    accepted: bool,
    clock_at: Option<Instant>,
    clock: Option<i64>,
    read_revision: u64,
}
fn other_settings_match(a: &Value, b: &Value) -> bool {
    let strip = |v: &Value| {
        let mut v = v.clone();
        if let Some(map) = v.as_object_mut() {
            map.remove("mute_for");
            map.remove("use_default_mute_for");
        }
        v
    };
    strip(a) == strip(b)
}
fn unchanged_before(old: &Value, new: &Value) -> bool {
    other_settings_match(old, new)
        && old["use_default_mute_for"] == new["use_default_mute_for"]
        && (old["use_default_mute_for"] == true || {
            let before = number(&old["mute_for"]);
            let now = number(&new["mute_for"]);
            (before == 0 && now == 0) || (before > 0 && now > 0 && now <= before)
        })
}
fn envelope(work: &Work, step: Step) -> Option<Value> {
    Some(match step {
        Step::Before | Step::After => json!({"@type":"getChat","chat_id":work.target.chat}),
        Step::Write => {
            json!({"@type":"setChatNotificationSettings","chat_id":work.target.chat,"notification_settings":work.expected.as_ref()?})
        }
        Step::Clock => json!({"@type":"getOption","name":"unix_time"}),
    })
}
fn elapsed_bound(start: Instant, now: Instant) -> Option<i64> {
    let elapsed = now.checked_duration_since(start)?;
    // Each native step is bounded. Allow integer-second rounding, never an
    // arbitrary shorter or longer mute.
    if elapsed > WAIT * 4 {
        return None;
    }
    Some(i64::try_from(elapsed.as_secs()).ok()? + 2)
}
fn matches_current(work: &Work, raw: &Value, now: Instant) -> bool {
    let Some(settings) = notification_settings(raw) else {
        return false;
    };
    let Some(expected) = &work.expected else {
        return false;
    };
    if !other_settings_match(expected, &settings)
        || expected["use_default_mute_for"] != settings["use_default_mute_for"]
    {
        return false;
    }
    let remaining = number(&settings["mute_for"]);
    match work.choice {
        NotificationChoice::Default | NotificationChoice::Unmute => remaining == 0,
        NotificationChoice::MuteFor(duration) => work
            .write_at
            .and_then(|t| elapsed_bound(t, now))
            .is_some_and(|elapsed| {
                let wanted = i64::from(duration.seconds());
                remaining > 0 && remaining <= wanted && remaining >= wanted - elapsed
            }),
        NotificationChoice::Mute => work.clock.zip(work.clock_at).is_some_and(|(clock, at)| {
            let expected = i64::from(i32::MAX) - clock;
            elapsed_bound(at, now).is_some_and(|elapsed| {
                remaining > 0 && remaining <= expected && remaining >= expected - elapsed
            })
        }),
    }
}
impl State {
    fn chat_notification_context(&self, w: &Work) -> bool {
        self.ready_for_actions()
            && self.access.known_own_user() == Some(w.owner)
            && self.access.notification_settings_allowed(w.target.chat)
    }
    fn chat_notification_before_wire(&self, w: &Work) -> bool {
        self.chat_notification_context(w)
            && self.organization_active(w.target)
            && !self.settings_workspace_open()
            && !self.contacts_workspace_open()
            && !self.person_info_open()
            && !self.search.export_scope_blocked()
            && !self.view.anchored
    }
    pub(in crate::state) fn begin_chat_notification(
        &mut self,
        target: Target,
        choice: NotificationChoice,
    ) {
        let owner = self.access.known_own_user();
        let original = self
            .organization
            .details
            .get(&target.chat)
            .and_then(|d| d.notification.clone());
        let (Some(owner), Some(original)) = (owner, original) else {
            self.organization_result(
                target,
                Action::Notifications(choice),
                Outcome::Failed("Current notification settings are unavailable.".into()),
            );
            return;
        };
        let w = Work {
            target,
            choice,
            owner,
            original,
            expected: None,
            phase: Phase::Queued(Step::Before),
            deadline: Instant::now() + WAIT,
            write_at: None,
            accepted: false,
            clock_at: None,
            clock: None,
            read_revision: 0,
        };
        if !self.chat_notification_before_wire(&w)
            || self.organization.notifications.contains_key(&target.chat)
        {
            self.organization_result(
                target,
                Action::Notifications(choice),
                Outcome::Failed("This notification action is no longer current.".into()),
            );
            return;
        }
        self.organization.notifications.insert(target.chat, w);
        self.request_chat_notification(target.chat, Step::Before);
    }
    fn request_chat_notification(&mut self, chat: i64, step: Step) {
        let Some(w) = self.organization.notifications.get_mut(&chat) else {
            return;
        };
        let Some(raw) = envelope(w, step) else {
            return;
        };
        let op = Operation {
            target: w.target,
            choice: w.choice,
            step,
        };
        w.phase = Phase::Queued(step);
        w.deadline = Instant::now() + WAIT;
        self.request(Request::ChatNotification(op), raw);
    }
    fn finish_chat_notification(&mut self, chat: i64, outcome: Outcome, uncertain: bool) {
        let Some(w) = self.organization.notifications.remove(&chat) else {
            return;
        };
        self.take_queued_requests(|r|matches!(r,Request::ChatNotification(op)if op.target==w.target&&op.choice==w.choice));
        self.pending.retain(|_,r|!matches!(r,Request::ChatNotification(op)if op.target==w.target&&op.choice==w.choice));
        if uncertain {
            self.organization.uncertain.insert(chat);
        }
        self.organization_result(w.target, Action::Notifications(w.choice), outcome);
    }
    fn stop_chat_notification(&mut self, chat: i64) {
        let Some(w) = self.organization.notifications.get(&chat) else {
            return;
        };
        let accepted = w.accepted;
        let uncertain = w.write_at.is_some();
        let outcome = if accepted {
            Outcome::AcceptedNeedsRefresh
        } else if uncertain {
            Outcome::Failed("The notification change was submitted, but its result was not verified. Check before repeating.".into())
        } else {
            Outcome::Failed(
                "The chat or notification setting changed before submission. Reopen chat actions."
                    .into(),
            )
        };
        self.finish_chat_notification(chat, outcome, uncertain);
    }
    pub(in crate::state) fn tick_chat_notifications(&mut self) {
        let now = Instant::now();
        let stale = self
            .organization
            .notifications
            .iter()
            .filter_map(|(&chat, w)| {
                (now >= w.deadline
                    || if w.write_at.is_some() {
                        !self.chat_notification_context(w)
                    } else {
                        !self.chat_notification_before_wire(w)
                    })
                .then_some(chat)
            })
            .collect::<Vec<_>>();
        for chat in stale {
            self.stop_chat_notification(chat);
        }
    }
    pub(in crate::state) fn close_chat_notifications(&mut self) {
        let chats = self
            .organization
            .notifications
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for chat in chats {
            self.stop_chat_notification(chat);
        }
    }
    pub(in crate::state) fn allow_chat_notification_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let Some(Request::ChatNotification(op)) = tag.and_then(|t| self.pending.get(&t)) else {
            return kind(raw) != "setChatNotificationSettings";
        };
        let op = *op;
        let chat = op.target.chat;
        let valid = self.organization.notifications.get(&chat).is_some_and(|w| {
            w.target == op.target
                && w.choice == op.choice
                && w.phase == Phase::Queued(op.step)
                && Instant::now() < w.deadline
                && (if w.write_at.is_some() {
                    self.chat_notification_context(w)
                } else {
                    self.chat_notification_before_wire(w)
                })
                && envelope(w, op.step).is_some_and(|mut expected| {
                    expected["@extra"] = raw["@extra"].clone();
                    expected == *raw
                })
        });
        if !valid {
            self.stop_chat_notification(chat);
            return false;
        }
        let w = self.organization.notifications.get_mut(&chat).unwrap();
        w.phase = Phase::Wire(op.step);
        match op.step {
            Step::Write => w.write_at = Some(Instant::now()),
            Step::Clock => w.clock_at = Some(Instant::now()),
            _ => {}
        }
        true
    }
    pub(in crate::state) fn chat_notification_reply(&mut self, op: Operation, v: &Value) {
        let chat = op.target.chat;
        let Some(w) = self.organization.notifications.get(&chat).filter(|w| {
            w.target == op.target && w.choice == op.choice && w.phase == Phase::Wire(op.step)
        }) else {
            return;
        };
        if !self.chat_notification_context(w)
            || Instant::now() >= w.deadline
            || w.write_at.is_none() && !self.chat_notification_before_wire(w)
        {
            self.stop_chat_notification(chat);
            return;
        }
        match op.step {
            Step::Before => {
                let before = notification_settings(&v["notification_settings"]);
                let current =
                    complete_chat(v, chat) && self.access.notification_chat_matches(chat, v);
                if !current
                    || before
                        .as_ref()
                        .is_none_or(|new| !unchanged_before(&w.original, new))
                {
                    if current {
                        self.ingest_chat(v);
                        if self.ready_for_actions() && self.chats_dirty {
                            self.publish_chats();
                        }
                    }
                    self.finish_chat_notification(
                        chat,
                        Outcome::Failed(
                            "Current notification settings changed. Reopen chat actions.".into(),
                        ),
                        false,
                    );
                    return;
                }
                let mut expected = before.unwrap();
                expected["use_default_mute_for"] = json!(w.choice == NotificationChoice::Default);
                expected["mute_for"] = json!(w.choice.wire_mute_for());
                self.organization
                    .notifications
                    .get_mut(&chat)
                    .unwrap()
                    .expected = Some(expected);
                self.request_chat_notification(chat, Step::Write);
            }
            Step::Write => {
                if kind(v) == "error" && v["code"].as_i64().is_some() {
                    self.finish_chat_notification(chat, Outcome::Failed(error(v)), false);
                    return;
                }
                if kind(v) != "ok" {
                    self.stop_chat_notification(chat);
                    return;
                }
                self.organization
                    .notifications
                    .get_mut(&chat)
                    .unwrap()
                    .accepted = true;
                if op.choice == NotificationChoice::Mute {
                    self.request_chat_notification(chat, Step::Clock);
                } else {
                    let revision = self.organization.revision(chat);
                    self.organization
                        .notifications
                        .get_mut(&chat)
                        .unwrap()
                        .read_revision = revision;
                    self.request_chat_notification(chat, Step::After);
                }
            }
            Step::Clock => {
                let time = number(&v["value"]);
                if kind(v) != "optionValueInteger" || !(1..i64::from(i32::MAX)).contains(&time) {
                    self.stop_chat_notification(chat);
                    return;
                }
                let revision = self.organization.revision(chat);
                let w = self.organization.notifications.get_mut(&chat).unwrap();
                w.clock = Some(time);
                w.read_revision = revision;
                self.request_chat_notification(chat, Step::After);
            }
            Step::After => {
                let current = complete_chat(v, chat)
                    && self.access.notification_chat_matches(chat, v)
                    && w.read_revision == self.organization.revision(chat);
                let matched =
                    current && matches_current(w, &v["notification_settings"], Instant::now());
                // Reconcile the actual newer complete native snapshot even if
                // it differs from the requested setting; never synthesize it.
                if current {
                    self.ingest_chat(v);
                }
                if self.ready_for_actions() && self.chats_dirty {
                    self.publish_chats();
                }
                self.finish_chat_notification(
                    chat,
                    if matched {
                        Outcome::Applied
                    } else {
                        Outcome::AcceptedNeedsRefresh
                    },
                    !matched,
                );
            }
        }
    }
}
