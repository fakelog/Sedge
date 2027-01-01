//! A single explicit native permission check per requested bounded page.
//! Native identities remain inside the actor and are used only to find names
//! TDLib already delivered in this session. No follow-up person queries.
use super::*;
use crate::poll_voters::{Command as C, Event as E, Page, Permit, Target as PublicTarget};

const LIMIT: u32 = 20;
const MAX: u32 = 200;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Fresh,
    Page,
    Ready,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) struct Op {
    generation: u64,
    offset: u32,
    phase: Phase,
}
struct Flow {
    target: PublicTarget,
    option: String,
    index: i32,
    identity: Identity,
    view: u64,
    owner: i64,
    permit: Permit,
    generation: u64,
    offset: u32,
    phase: Phase,
    next: Option<u32>,
}
#[derive(Default)]
pub(in crate::state) struct Voters {
    latest: u64,
    flow: Option<Flow>,
}
impl Voters {
    pub(in crate::state) fn active(&self) -> bool {
        self.flow.as_ref().is_some_and(|f| f.permit.active())
    }
}
fn sender(v: &Value) -> Option<(bool, i64)> {
    let (chat, id) = match kind(v) {
        "messageSenderUser" => (false, v["user_id"].as_i64()?),
        "messageSenderChat" => (true, v["chat_id"].as_i64()?),
        _ => return None,
    };
    (id != 0 && (chat || id > 0) && id.unsigned_abs() <= (1 << 53) - 1).then_some((chat, id))
}
fn label(s: &str) -> Option<String> {
    (!s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .then(|| s.to_owned())
}
fn page_request(f: &Flow, phase: Phase) -> Value {
    if phase == Phase::Fresh {
        json!({"@type":"getMessage","chat_id":f.target.chat,"message_id":f.target.message})
    } else {
        json!({"@type":"getPollVoters","chat_id":f.target.chat,"message_id":f.target.message,"option_id":f.index,"offset":f.offset,"limit":LIMIT.min(MAX-f.offset)})
    }
}
fn fresh_message(v: &Value, f: &Flow) -> bool {
    kind(v) == "message"
        && v["chat_id"].as_i64() == Some(f.target.chat)
        && v["id"].as_i64() == Some(f.target.message)
        && v["topic_id"].is_null()
        && v["sending_state"].is_null()
        && v["scheduling_state"].is_null()
        && v["can_be_saved"] == true
        && v["restriction_info"].is_null()
        && v["paid_message_star_count"].as_i64() == Some(0)
        && v["is_paid_star_suggested_post"] == false
        && v["is_paid_gram_suggested_post"] == false
        && crate::media::ordinary_media_lifetime(v)
        && crate::media::unavailable_message_reason(v).is_none()
        && Snapshot::from_message(v).is_some_and(|s| {
            s.display.can_get_voters
                && !s.display.pending
                && !s.display.is_anonymous
                && s.display.can_see_results
                && s.identity == f.identity
        })
}
impl State {
    fn voters_scope(&self, t: &PublicTarget) -> bool {
        self.ready_for_actions()
            && self.native_visibility_identity().is_some()
            && self.native_current_open_view()
            && self.view.chat == t.chat
            && crate::read_receipts::server_message_id(t.message)
            && !self.view.anchored
            && !self.view.fetching
            && self.access.global_search_scope(t.chat) == Some((true, false))
            && self
                .view
                .rows
                .get(&t.message)
                .and_then(|m| m.poll.as_ref())
                .is_some_and(|p| {
                    p.id == t.poll
                        && p.revision == t.revision
                        && t.revision != 0
                        && p.can_get_voters
                        && p.can_see_results
                        && !p.is_anonymous
                        && !p.pending
                })
            && self.view.contexts.get(&t.message).is_some_and(|c| {
                c.ordinary_topic && c.ordinary_media_lifetime && c.can_save && !c.ephemeral
            })
            && !self.search.export_scope_blocked()
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.text_edit.active()
            && !self.text_delivery.switch_busy()
            && !self.polls.switch_busy()
            && !self.poll_creation.switch_busy()
            && !self.forwarding.switch_busy()
            && !self.reactions.switch_busy()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.voice_record.active_work()
            && !self.jobs.active_transfers()
            && !self.locations.active_review()
            && !self.contact_cards.active()
            && !self.cache_removal.active_review()
    }
    fn voters_current(&self, f: &Flow) -> bool {
        f.permit.valid(f.generation)
            && self.view.generation == f.view
            && self.native_visibility_identity() == Some(f.owner)
            && self.voters_scope(&f.target)
            && self
                .view
                .poll_states
                .get(&f.target.message)
                .is_some_and(|s| {
                    s.identity == f.identity
                        && s.display.can_get_voters
                        && s.display.can_see_results
                })
    }
    pub(in crate::state) fn finish_poll_voters(&mut self, reason: &str) {
        if let Some(f) = self.poll_voters.flow.take() {
            f.permit.revoke();
            let g = f.generation;
            self.take_queued_requests(|r| matches!(r,Request::PollVoters(op) if op.generation==g));
            self.pending
                .retain(|_, r| !matches!(r,Request::PollVoters(op) if op.generation==g));
            self.events.push_back(Event::PollVoters(E::Closed {
                generation: g,
                reason: reason.into(),
            }));
        }
    }
    pub(in crate::state) fn recheck_poll_voters(&mut self) {
        if self
            .poll_voters
            .flow
            .as_ref()
            .is_some_and(|f| !self.voters_current(f))
        {
            self.finish_poll_voters("The poll or conversation changed. Voter results were closed.");
        }
    }
    pub(in crate::state) fn poll_voters_competing(&mut self, c: &crate::Command) {
        if !matches!(
            c,
            crate::Command::Typing(_)
                | crate::Command::ReadReceipts(_)
                | crate::Command::ContentOpen(_)
        ) && (c.requires_chat_scope()
            || c.invalidates_media_export()
            || matches!(
                c,
                crate::Command::SignOut
                    | crate::Command::Shutdown
                    | crate::Command::CloseForProfileSwitch { .. }
            ))
        {
            self.finish_poll_voters("The conversation changed.");
        }
    }
    fn send_voter_read(&mut self, phase: Phase) {
        let Some(f) = self.poll_voters.flow.as_mut() else {
            return;
        };
        f.phase = phase;
        let op = Op {
            generation: f.generation,
            offset: f.offset,
            phase,
        };
        let body = page_request(f, phase);
        self.request(Request::PollVoters(op), body);
    }
    pub(in crate::state) fn poll_voters_command(&mut self, c: C) {
        self.recheck_poll_voters();
        match c {
            C::Open {
                target,
                option,
                generation,
                permit,
            } => {
                if let Some(existing) = self
                    .poll_voters
                    .flow
                    .as_ref()
                    .filter(|f| f.generation == generation)
                {
                    if !existing.permit.same(&permit) {
                        permit.revoke();
                    }
                    return;
                }
                if !permit.valid(generation)
                    || generation == 0
                    || generation <= self.poll_voters.latest
                    || self.poll_voters.flow.is_some()
                    || !self.voters_scope(&target)
                {
                    permit.revoke();
                    self.events.push_back(Event::PollVoters(E::Closed {
                        generation,
                        reason: "Voter results are unavailable here.".into(),
                    }));
                    return;
                }
                let Some(snapshot) = self
                    .view
                    .poll_states
                    .get(&target.message)
                    .filter(|s| s.display.can_get_voters)
                else {
                    permit.revoke();
                    self.events.push_back(Event::PollVoters(E::Closed {
                        generation,
                        reason: "The poll changed.".into(),
                    }));
                    return;
                };
                let Some(index) = snapshot
                    .identity
                    .options
                    .iter()
                    .position(|o| o.id == option)
                    .and_then(|n| i32::try_from(n).ok())
                else {
                    permit.revoke();
                    self.events.push_back(Event::PollVoters(E::Closed {
                        generation,
                        reason: "The answer option changed.".into(),
                    }));
                    return;
                };
                self.poll_voters.latest = generation;
                self.poll_voters.flow = Some(Flow {
                    target,
                    option,
                    index,
                    identity: snapshot.identity.clone(),
                    view: self.view.generation,
                    owner: self.native_visibility_identity().unwrap(),
                    permit,
                    generation,
                    offset: 0,
                    phase: Phase::Fresh,
                    next: None,
                });
                self.stop_typing();
                self.send_voter_read(Phase::Fresh);
            }
            C::Next {
                generation,
                offset,
                permit,
            } => {
                let Some(f) = self.poll_voters.flow.as_mut().filter(|f| {
                    f.generation == generation
                        && f.permit.same(&permit)
                        && permit.valid(generation)
                        && f.phase == Phase::Ready
                        && f.next == Some(offset)
                        && offset < MAX
                }) else {
                    return;
                };
                f.offset = offset;
                f.next = None;
                self.send_voter_read(Phase::Fresh);
            }
            C::Close { generation } => {
                if self
                    .poll_voters
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.generation == generation)
                {
                    self.finish_poll_voters("Voter results closed.");
                }
            }
        }
    }
    pub(in crate::state) fn allow_poll_voters_dispatch(&mut self, v: &Value) -> bool {
        let is_voter = kind(v) == "getPollVoters";
        let Some(tag) = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return !is_voter;
        };
        let Some(Request::PollVoters(op)) = self.pending.get(&tag) else {
            return !is_voter;
        };
        let op = *op;
        let ok = self.poll_voters.flow.as_ref().is_some_and(|f| {
            let mut expected = page_request(f, op.phase);
            expected["@extra"] = v["@extra"].clone();
            self.voters_current(f)
                && (f.generation, f.offset, f.phase) == (op.generation, op.offset, op.phase)
                && op.phase != Phase::Ready
                && &expected == v
        });
        if !ok {
            self.pending.remove(&tag);
            self.finish_poll_voters("The reviewed poll no longer matches the native request.");
        }
        ok
    }
    pub(in crate::state) fn poll_voters_reply(&mut self, op: Op, v: &Value) {
        if !self.poll_voters.flow.as_ref().is_some_and(|f| {
            (f.generation, f.offset, f.phase) == (op.generation, op.offset, op.phase)
        }) {
            return;
        }
        self.recheck_poll_voters();
        let Some(f) = self.poll_voters.flow.as_ref() else {
            return;
        };
        if op.phase == Phase::Fresh {
            if fresh_message(v, f) {
                self.send_voter_read(Phase::Page)
            } else {
                self.finish_poll_voters(
                    "Telegram did not verify this non-anonymous poll's current voter permission.",
                );
            }
            return;
        }
        if op.phase != Phase::Page {
            return;
        }
        let parsed = (|| {
            if kind(v) != "pollVoters" {
                return None;
            }
            let total = count(&v["total_count"])?;
            let voters = v["voters"].as_array()?;
            if voters.len() > LIMIT.min(MAX - op.offset) as usize {
                return None;
            }
            let mut seen = HashSet::new();
            let mut names = Vec::with_capacity(voters.len());
            for row in voters {
                if kind(row) != "pollVoter"
                    || row["date"]
                        .as_i64()
                        .filter(|n| *n >= 0 && *n <= i32::MAX as i64)
                        .is_none()
                {
                    return None;
                }
                let (chat, id) = sender(&row["voter_id"])?;
                if !seen.insert((chat, id)) {
                    return None;
                }
                let name = if chat {
                    self.chats.get(&id).and_then(|c| label(&c.title))
                } else {
                    self.names.get(&id).and_then(|s| label(s))
                };
                names.push(name);
            }
            let end = op.offset.checked_add(u32::try_from(names.len()).ok()?)?;
            // A short nonempty native page need not be the end. Follow the
            // approximate total only with another explicit user action.
            let next = (!names.is_empty() && end < total && end < MAX).then_some(end);
            Some(Page {
                offset: op.offset,
                approximate_count: total,
                names,
                next,
                bounded: end >= MAX && end < total,
            })
        })();
        let Some(page) = parsed else {
            self.finish_poll_voters("Telegram returned an unavailable or invalid voter page.");
            return;
        };
        let f = self.poll_voters.flow.as_mut().unwrap();
        f.phase = Phase::Ready;
        f.next = page.next;
        self.events.push_back(Event::PollVoters(E::Page {
            target: f.target.clone(),
            option: f.option.clone(),
            generation: f.generation,
            result: Ok(page),
        }));
    }
}
