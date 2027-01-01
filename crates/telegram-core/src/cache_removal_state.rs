//! One reviewed TDLib cache operation. Queued requests are not authority until
//! the last native dispatch guard; losing the response never causes a retry.
use super::{Request, State, kind};
use crate::{
    Command, Event,
    media::cache_removal::{Command as C, Event as E, Pinned, Review, Status},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    ReviewMessage,
    ReviewFile,
    Ready,
    ConfirmMessage,
    ConfirmFile,
    Remove,
    Readback,
}
impl Step {
    fn request(self, r: &Review) -> Option<Value> {
        Some(match self {
            Self::ReviewMessage | Self::ConfirmMessage => {
                json!({"@type":"getMessage","chat_id":r.chat(),"message_id":r.message()})
            }
            Self::ReviewFile | Self::ConfirmFile | Self::Readback => {
                json!({"@type":"getFile","file_id":r.file()})
            }
            Self::Remove => json!({"@type":"deleteFile","file_id":r.file()}),
            Self::Ready => return None,
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    owner: i64,
    view: u64,
    selection: u64,
    export: u64,
}
struct Job {
    review: Review,
    scope: Scope,
    pin: Pinned,
    step: Step,
    sent: bool,
    mutation: bool,
    deadline: Instant,
}
#[derive(Default)]
pub(super) struct Removals {
    job: Option<Job>,
    unknown: Vec<Review>,
}
impl Removals {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn active_review(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.mutation)
    }
    pub(super) fn busy_in(&self, chat: i64) -> bool {
        self.job.as_ref().is_some_and(|j| j.review.chat() == chat)
    }
}
impl State {
    /// Settle the requesting UI owner as well: dropping its command silently
    /// would leave the download or Save as picker spinning indefinitely.
    pub(super) fn reject_conflicting_cache_access(&mut self, cmd: &Command) -> bool {
        let (chat, message, file) = match cmd {
            Command::DownloadMedia {
                chat_id,
                message_id,
                file_id,
                ..
            }
            | Command::PrepareMediaExport {
                chat_id,
                message_id,
                file_id,
                ..
            } => (*chat_id, *message_id, *file_id),
            _ => return false,
        };
        let row = (self.view.chat == chat)
            .then(|| self.view.rows.get(&message))
            .flatten();
        let conflict = |r: &Review| r.file() == file || row.is_some_and(|m| r.aliases(m));
        let reviewing = self.cache_removal.active_review();
        if !reviewing
            && !self
                .cache_removal
                .job
                .as_ref()
                .is_some_and(|j| j.mutation && conflict(&j.review))
            && !self.cache_removal.unknown.iter().any(conflict)
        {
            return false;
        }
        let reason = if reviewing {
            "Close the current cache review before accessing another downloaded copy."
        } else {
            "A previous removal of this downloaded copy has not been verified."
        };
        match cmd {
            Command::DownloadMedia { generation, .. } => {
                self.events.push_back(Event::MediaFailed {
                    chat_id: chat,
                    message_id: message,
                    file_id: file,
                    generation: *generation,
                    cancel: false,
                    reason: reason.to_owned(),
                })
            }
            Command::PrepareMediaExport { ticket, .. } => {
                self.events.push_back(Event::MediaExportPermission {
                    ticket: *ticket,
                    chat_id: chat,
                    message_id: message,
                    file_id: file,
                    result: Err(reason.to_owned()),
                })
            }
            _ => unreachable!(),
        }
        true
    }
    fn cache_scope(&self, r: &Review) -> Option<Scope> {
        let (chat, view, owner) = self.content_native_context()?;
        if chat != r.chat()
            || self.contact_cards.active_work()
            || self.locations.active()
            || self.view.selection.as_ref()?.0 != r.message()
            || self
                .view
                .rows
                .get(&r.message())
                .is_none_or(|m| !r.matches(m))
            || self
                .view
                .rows
                .iter()
                .any(|(id, m)| *id != r.message() && r.aliases(m))
            || self.receipt_organization_blocked(chat)
            || self.text_delivery.export_scope_blocked()
            || self.poll_creation.export_scope_blocked()
            || self.polls.stop_review_active()
            || self.send_busy_without_cache(chat)
            || self.pending.values().any(|p| {
                matches!(
                    p,
                    Request::MediaExport(_)
                        | Request::ContentOpened(_)
                        | Request::MediaTransfer { .. }
                        | Request::Mutation { .. }
                )
            })
        {
            return None;
        }
        Some(Scope {
            owner,
            view,
            selection: self.view.selection_epoch,
            export: self.export_epoch,
        })
    }
    fn cache_status(&mut self, review: Review, status: Status) {
        self.events
            .push_back(Event::CacheRemoval(E { review, status }));
    }
    pub(super) fn end_cache(&mut self, status: Status) {
        let Some(j) = self.cache_removal.job.take() else {
            return;
        };
        j.review.cancel();
        self.take_queued_requests(|q| matches!(q,Request::CacheRemoval(r,_) if r.same(&j.review)));
        // These reads/writes can no longer chain anything even if a late
        // reply arrives; the unresolved file itself still has an owner.
        self.pending
            .retain(|_, q| !matches!(q,Request::CacheRemoval(r,_) if r.same(&j.review)));
        let status = if j.mutation && status != Status::Removed {
            Status::Unknown
        } else {
            status
        };
        if status == Status::Unknown {
            self.cache_removal.unknown.push(j.review.clone());
        }
        self.cache_status(j.review, status);
    }
    pub(super) fn cache_removal_command(&mut self, c: C) {
        self.tick_cache(Instant::now());
        match c {
            C::Review(r) => {
                if self
                    .cache_removal
                    .job
                    .as_ref()
                    .is_some_and(|j| j.review.same(&r))
                {
                    return;
                }
                if self.cache_removal.unknown.iter().any(|u| u.overlaps(&r)) {
                    r.cancel();
                    self.cache_status(r, Status::Unknown);
                    return;
                }
                let validated = self
                    .cache_scope(&r)
                    .filter(|_| {
                        !self.cache_removal.busy()
                            && self.cache_removal.unknown.len() < 128
                            && r.live(Instant::now())
                    })
                    .and_then(|scope| {
                        r.pin()
                            .filter(|pin| pin.check(&r, false))
                            .map(|pin| (scope, pin))
                    });
                let Some((scope, pin)) = validated else {
                    r.cancel();
                    self.cache_status(r, Status::Unavailable);
                    return;
                };
                // A review is not a transcript observation or outgoing typing.
                // Revoke the queued proofs without sending any read/open command.
                self.invalidate_receipt_context();
                self.invalidate_content_context();
                self.stop_typing();
                self.clear_incoming_typing();
                self.suspend_sponsored_scope();
                self.cache_removal.job = Some(Job {
                    review: r,
                    scope,
                    pin,
                    step: Step::ReviewMessage,
                    sent: false,
                    mutation: false,
                    deadline: Instant::now() + Duration::from_secs(45),
                });
                self.cache_queue(Step::ReviewMessage);
            }
            C::Confirm(r) => {
                if self
                    .cache_removal
                    .job
                    .as_ref()
                    .is_some_and(|j| j.review.same(&r) && j.step == Step::Ready)
                {
                    if !self
                        .cache_removal
                        .job
                        .as_ref()
                        .is_some_and(|j| j.pin.check(&r, false))
                    {
                        self.end_cache(Status::Unavailable);
                        return;
                    }
                    self.cache_queue(Step::ConfirmMessage);
                }
            }
        }
    }
    fn cache_queue(&mut self, step: Step) {
        let Some(j) = &mut self.cache_removal.job else {
            return;
        };
        j.step = step;
        j.sent = false;
        let r = j.review.clone();
        if let Some(v) = step.request(&r) {
            self.request(Request::CacheRemoval(r, step), v);
        }
    }
    pub(super) fn tick_cache(&mut self, now: Instant) {
        let stale = self.cache_removal.job.as_ref().is_some_and(|j| {
            now >= j.deadline
                || if j.mutation {
                    self.native_visibility_identity() != Some(j.scope.owner)
                } else {
                    !j.review.live(now) || self.cache_scope(&j.review) != Some(j.scope)
                }
        });
        if stale {
            self.end_cache(Status::Unavailable);
        }
    }
    pub(super) fn allow_cache_dispatch(&mut self, v: &Value) -> bool {
        let id = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let Some((r, step)) = id
            .and_then(|id| self.pending.get(&id))
            .and_then(|q| match q {
                Request::CacheRemoval(r, s) => Some((r.clone(), *s)),
                _ => None,
            })
        else {
            return kind(v) != "deleteFile";
        };
        if self
            .cache_removal
            .job
            .as_ref()
            .is_none_or(|j| !j.review.same(&r) || j.step != step || j.sent)
        {
            return false;
        }
        let mut expected = step.request(&r).expect("ready has no native request");
        expected["@extra"] = json!(
            id.expect("owned cache request has a numeric tag")
                .to_string()
        );
        let valid = self.cache_removal.job.as_ref().is_some_and(|j| {
            expected == *v
                && Instant::now() < j.deadline
                && if j.mutation {
                    step == Step::Readback
                        && self.native_visibility_identity() == Some(j.scope.owner)
                } else {
                    self.cache_scope(&r) == Some(j.scope)
                        && r.live(Instant::now())
                        && j.pin.check(&r, false)
                }
        });
        if !valid || (step == Step::Remove && !r.claim(Instant::now())) {
            self.end_cache(Status::Unavailable);
            return false;
        }
        let j = self.cache_removal.job.as_mut().unwrap();
        j.sent = true;
        if step == Step::Remove {
            j.mutation = true;
            j.deadline = Instant::now() + Duration::from_secs(30);
        }
        true
    }
    pub(super) fn cache_reply(&mut self, r: Review, step: Step, v: &Value) {
        let Some(j) = self
            .cache_removal
            .job
            .as_ref()
            .filter(|j| j.review.same(&r) && j.step == step && j.sent)
        else {
            return;
        };
        let now = Instant::now();
        if now >= j.deadline
            || if j.mutation {
                self.native_visibility_identity() != Some(j.scope.owner)
            } else {
                !r.live(now) || self.cache_scope(&r) != Some(j.scope) || !j.pin.check(&r, false)
            }
        {
            self.end_cache(Status::Unavailable);
            return;
        }
        match step {
            Step::ReviewMessage if r.agrees_message(v) => self.cache_queue(Step::ReviewFile),
            Step::ReviewFile if r.agrees_file(v) => {
                self.cache_queue(Step::Ready);
                self.cache_status(r, Status::Ready);
            }
            Step::ConfirmMessage if r.agrees_message(v) => self.cache_queue(Step::ConfirmFile),
            Step::ConfirmFile if r.agrees_file(v) => self.cache_queue(Step::Remove),
            Step::Remove if kind(v) == "ok" => self.cache_queue(Step::Readback),
            Step::Readback if r.native_absent(v) && j.pin.check(&r, true) => {
                self.apply_file(v);
                self.end_cache(Status::Removed);
            }
            _ => self.end_cache(Status::Unavailable),
        }
    }
}
