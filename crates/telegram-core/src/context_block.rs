//! One explicit contextual block of a verified ordinary private user.
//! Shares the main block-list scan protocol with Settings unblocking.
use super::{
    Request, State,
    account_settings::blocked_settings::{SCAN_PAGE, Scan, ScanProgress, main_list, project, wire},
    error, kind, number,
};
use crate::{
    Event,
    access::block_person,
    blocked::{BlockUserCommand as C, BlockUserEvent as E, Identity, Outcome, Sender},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Chat,
    User,
    Review,
    ConfirmChat,
    Preflight,
    ConfirmUser,
    Write,
    VerifyFirst,
    VerifySecond,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    generation: u64,
    step: Step,
    offset: usize,
}
struct Plan {
    chat: i64,
    view_generation: u64,
    generation: u64,
    user: i64,
    owner: i64,
    step: Step,
    reviewed: Option<Identity>,
    scan: Scan,
    first_verified: Option<Vec<Sender>>,
    deadline: Instant,
}
#[derive(Default)]
pub(super) struct ContextBlock {
    latest: u64,
    plan: Option<Plan>,
}
fn private_chat_matches(v: &Value, chat: i64, user: i64) -> bool {
    kind(v) == "chat"
        && number(&v["id"]) == chat
        && kind(&v["type"]) == "chatTypePrivate"
        && v["type"]["user_id"].as_i64() == Some(user)
        && v.get("block_list").is_some_and(Value::is_null)
}
fn rejected(reason: impl Into<String>) -> Outcome {
    Outcome::Rejected(reason.into())
}
fn unverified(reason: impl Into<String>) -> Outcome {
    Outcome::Unverified(reason.into())
}

impl State {
    pub(super) fn context_block_busy(&self) -> bool {
        self.context_block.plan.is_some()
    }
    fn context_block_current(&self, p: &Plan) -> bool {
        self.ready_for_actions()
            && !self.text_edit.active()
            && !self.settings_workspace_open()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.contacts_workspace_open()
            && !self.contact_management_busy()
            && !(self.advanced_text_blocks_person(p.user)
                || self.contact_card_blocks_person(p.user)
                || self.location_blocks_person(p.user)
                || self.video_blocks_person(p.user)
                || self.album_blocks_person(p.user)
                || self.stickers.blocks_person(p.user))
            && self.access.known_own_user() == Some(p.owner)
            && self.view.chat == p.chat
            && self.view.generation == p.view_generation
            && self.access.block_user_candidate(p.chat) == Some(p.user)
    }
    fn context_block_result(&mut self, chat_id: i64, generation: u64, outcome: Outcome) {
        self.events.push_back(Event::BlockUser(E::Result {
            chat_id,
            generation,
            outcome,
        }));
    }
    fn finish_context_block(&mut self, outcome: Outcome) {
        let Some(p) = self.context_block.plan.take() else {
            return;
        };
        let tags: HashSet<_> = self
            .pending
            .iter()
            .filter_map(|(tag, request)| {
                matches!(request, Request::BlockUser(op) if op.generation == p.generation)
                    .then_some(*tag)
            })
            .collect();
        self.requests.retain(|v| {
            v["@extra"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .is_none_or(|tag| !tags.contains(&tag))
        });
        self.pending.retain(|tag, _| !tags.contains(tag));
        if matches!(outcome, Outcome::Verified | Outcome::Unverified(_)) {
            self.invalidate_blocked_directory_after_context_change();
        }
        self.context_block_result(p.chat, p.generation, outcome);
    }
    fn context_block_write_queued(&mut self, generation: u64) -> bool {
        !self
            .take_queued_requests(|q| {
                matches!(q, Request::BlockUser(op)
            if op.generation == generation && op.step == Step::Write)
            })
            .is_empty()
    }
    /// A wire-owned write/verification cannot be retracted or retargeted by
    /// ordinary workspace navigation. Until dispatch, exact @extra is removable.
    pub(super) fn cancel_context_block_scope(&mut self, reason: &'static str) {
        let Some((generation, step)) = self
            .context_block
            .plan
            .as_ref()
            .map(|p| (p.generation, p.step))
        else {
            return;
        };
        let unsent = match step {
            Step::Write => self.context_block_write_queued(generation),
            Step::VerifyFirst | Step::VerifySecond => false,
            _ => true,
        };
        if unsent {
            self.finish_context_block(rejected(reason));
        }
    }
    pub(super) fn observe_context_block_owner(&mut self, owner: i64) {
        if self
            .context_block
            .plan
            .as_ref()
            .is_some_and(|p| p.owner != owner)
        {
            self.finish_context_block_session();
        }
    }
    pub(super) fn finish_context_block_session(&mut self) {
        self.cancel_context_block_scope("The session ended before the block was submitted.");
        if self.context_block.plan.is_some() {
            self.finish_context_block(unverified("The session ended before the main block list could be verified. Check it again after signing in."));
        }
    }
    pub(super) fn recheck_context_block(&mut self) {
        if self
            .context_block
            .plan
            .as_ref()
            .is_some_and(|p| !self.context_block_current(p))
        {
            self.cancel_context_block_scope(
                "The reviewed chat or block permission changed. No block was requested.",
            );
        }
    }
    pub(super) fn context_block_user_update(&mut self, raw: &Value) {
        if self.context_block.plan.as_ref().is_some_and(|p| {
            number(&raw["id"]) == p.user
                && (block_person(raw) != Some(p.user)
                    || p.reviewed.as_ref().is_some_and(|old| {
                        project(Sender::User(p.user), raw).as_ref() != Some(old)
                    }))
        }) {
            self.cancel_context_block_scope(
                "The reviewed user's identity changed. No block was requested.",
            );
        }
        self.recheck_context_block();
    }
    fn context_block_request(&mut self, step: Step, offset: usize, request: Value) {
        let p = self
            .context_block
            .plan
            .as_mut()
            .expect("active block review");
        p.step = step;
        p.deadline = Instant::now() + TIMEOUT;
        let generation = p.generation;
        self.request(
            Request::BlockUser(Operation {
                generation,
                step,
                offset,
            }),
            request,
        );
    }
    fn context_block_chat(&mut self, step: Step) {
        let chat = self.context_block.plan.as_ref().unwrap().chat;
        self.context_block_request(step, 0, json!({"@type":"getChat","chat_id":chat}));
    }
    fn context_block_user(&mut self, step: Step) {
        let user = self.context_block.plan.as_ref().unwrap().user;
        self.context_block_request(step, 0, json!({"@type":"getUser","user_id":user}));
    }
    fn context_block_scan_page(&mut self, step: Step, offset: usize) {
        self.context_block_request(step,offset,json!({"@type":"getBlockedMessageSenders","block_list":main_list(),"offset":offset,"limit":SCAN_PAGE}));
    }
    fn start_context_block_scan(&mut self, step: Step) {
        self.context_block.plan.as_mut().unwrap().scan = Scan::default();
        self.context_block_scan_page(step, 0);
    }
    pub(super) fn block_user_command(&mut self, cmd: C) {
        match cmd {
            C::Review {
                chat_id,
                generation,
            } => {
                if generation <= self.context_block.latest {
                    return;
                }
                self.context_block.latest = generation;
                let user = self.access.block_user_candidate(chat_id);
                if self.context_block_busy()
                    || !self.ready_for_actions()
                    || self.settings_workspace_open()
                    || self.person_info_open()
                    || self.group_info_open()
                    || self.contacts_workspace_open()
                    || self.contact_management_busy()
                    || self.view.chat != chat_id
                    || user.is_none()
                    || user.is_some_and(|user| {
                        self.advanced_text_blocks_person(user)
                            || self.contact_card_blocks_person(user)
                            || self.location_blocks_person(user)
                            || self.video_blocks_person(user)
                            || self.album_blocks_person(user)
                            || self.stickers.blocks_person(user)
                    })
                {
                    return self.context_block_result(
                        chat_id,
                        generation,
                        rejected("A new block review is not available for this conversation."),
                    );
                }
                self.context_block.plan = Some(Plan {
                    chat: chat_id,
                    view_generation: self.view.generation,
                    generation,
                    user: user.unwrap(),
                    owner: self
                        .access
                        .known_own_user()
                        .expect("verified account identity"),
                    step: Step::Chat,
                    reviewed: None,
                    scan: Scan::default(),
                    first_verified: None,
                    deadline: Instant::now() + TIMEOUT,
                });
                self.context_block_chat(Step::Chat);
            }
            C::Confirm {
                chat_id,
                generation,
                reviewed,
            } => {
                let Some(p) = self.context_block.plan.as_ref().filter(|p| {
                    p.chat == chat_id && p.generation == generation && p.step == Step::Review
                }) else {
                    return;
                };
                if !self.context_block_current(p) || p.reviewed.as_ref() != Some(&reviewed) {
                    return self.finish_context_block(rejected(
                        "The reviewed account or conversation changed. Review it again.",
                    ));
                }
                self.context_block_chat(Step::ConfirmChat);
            }
            C::Cancel {
                chat_id,
                generation,
            } => {
                if self
                    .context_block
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.chat == chat_id && p.generation == generation)
                {
                    self.cancel_context_block_scope("Block request cancelled before submission.");
                }
            }
        }
    }
    pub(super) fn context_block_reply(&mut self, op: Operation, v: &Value) {
        let Some(p) = self
            .context_block
            .plan
            .as_ref()
            .filter(|p| p.generation == op.generation && p.step == op.step)
        else {
            return;
        };
        if !matches!(
            op.step,
            Step::Write | Step::VerifyFirst | Step::VerifySecond
        ) && !self.context_block_current(p)
        {
            return self.finish_context_block(rejected(
                "The reviewed conversation changed. No block was requested.",
            ));
        }
        match op.step {
            Step::Chat | Step::ConfirmChat => {
                if !private_chat_matches(v, p.chat, p.user) {
                    return self.finish_context_block(rejected("The private chat or its block status could not be verified. No block was requested."));
                }
                if op.step == Step::Chat {
                    self.context_block_user(Step::User);
                } else {
                    self.start_context_block_scan(Step::Preflight);
                }
            }
            Step::User | Step::ConfirmUser => {
                let identity = block_person(v)
                    .filter(|u| *u == p.user)
                    .and_then(|u| project(Sender::User(u), v));
                if op.step == Step::User {
                    let Some(identity) = identity else {
                        return self.finish_context_block(rejected(
                            "The user's identity could not be verified.",
                        ));
                    };
                    let p = self.context_block.plan.as_mut().unwrap();
                    p.reviewed = Some(identity.clone());
                    p.step = Step::Review;
                    self.events.push_back(Event::BlockUser(E::Review {
                        chat_id: p.chat,
                        generation: p.generation,
                        identity,
                    }));
                } else {
                    if identity.as_ref() != p.reviewed.as_ref() || identity.is_none() {
                        return self.finish_context_block(rejected(
                            "The user's identity changed. No block was requested.",
                        ));
                    }
                    let user = p.user;
                    self.context_block_request(Step::Write,0,json!({"@type":"setMessageSenderBlockList","sender_id":wire(Sender::User(user)),"block_list":main_list()}));
                }
            }
            Step::Preflight | Step::VerifyFirst | Step::VerifySecond => {
                self.context_block_scan_reply(op, v)
            }
            Step::Write => {
                if kind(v) == "ok" {
                    self.start_context_block_scan(Step::VerifyFirst);
                } else if kind(v) == "error" {
                    self.finish_context_block(rejected(error(v)));
                } else {
                    self.finish_context_block(unverified("Telegram did not acknowledge the block request. Check the main block list before trying again."));
                }
            }
            Step::Review => {}
        }
    }
    fn context_block_scan_reply(&mut self, op: Operation, v: &Value) {
        let p = self.context_block.plan.as_mut().unwrap();
        if p.scan.keys.len() != op.offset {
            return;
        }
        let invalid = || {
            if op.step == Step::Preflight {
                rejected(
                    "The current main block list could not be checked completely. No block was requested.",
                )
            } else {
                unverified(
                    "Telegram accepted the request, but the main block list could not be verified. Check it before trying again.",
                )
            }
        };
        match p.scan.ingest(op.offset, v) {
            None => return self.finish_context_block(invalid()),
            Some(ScanProgress::More(next)) => return self.context_block_scan_page(op.step, next),
            Some(ScanProgress::Complete) => {}
        }
        let present = p.scan.seen.contains(&Sender::User(p.user));
        // A private chat cannot stand in for a user sender in the roster.
        if p.scan.seen.contains(&Sender::Chat(p.chat)) {
            return self.finish_context_block(invalid());
        }
        match op.step {
            Step::Preflight => {
                if present {
                    return self.finish_context_block(rejected("This user is already on the server main block list. No block was requested."));
                }
                self.context_block_user(Step::ConfirmUser);
            }
            Step::VerifyFirst => {
                if !present {
                    return self.finish_context_block(unverified("Telegram acknowledged the request, but the user is not on the server main block list. Check it before trying again."));
                }
                p.first_verified = Some(std::mem::take(&mut p.scan.keys));
                self.start_context_block_scan(Step::VerifySecond);
            }
            Step::VerifySecond => {
                if !present || p.first_verified.as_ref() != Some(&p.scan.keys) {
                    return self.finish_context_block(invalid());
                }
                let (chat, user) = (p.chat, p.user);
                // This is a server-verified fact, not the optimistic local Ok.
                if self.access.private_user(chat) == Some(user) {
                    self.access.blocked(chat, true);
                    self.access.poll_block_observed(chat, Some(&main_list()));
                    self.video_rights_changed();
                    self.album_rights_changed();
                    self.invalidate_reaction_picker(Some(chat), None);
                    self.recheck_queued_forward_access();
                    self.recheck_poll_scope();
                    self.poll_creation_rights_changed();
                    self.chats_dirty = true;
                }
                self.finish_context_block(Outcome::Verified);
            }
            _ => {}
        }
    }
    pub(super) fn tick_context_block(&mut self, now: Instant) {
        if self
            .context_block
            .plan
            .as_ref()
            .is_some_and(|p| p.step != Step::Review && now >= p.deadline)
        {
            self.cancel_context_block_scope("The user's identity or main block list could not be checked in time. No block was requested.");
            if self.context_block.plan.is_some() {
                self.finish_context_block(unverified("The block request was not verified in time. Check the server main block list before trying again."));
            }
        }
    }
}
