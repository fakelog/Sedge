//! Native 1.8.66 getChat/getBasicGroup/getChatMember may use TDLib's current
//! cache, not a forced remote refresh. The server still checks invitation rights
//! when handling addChatMember. Never report success from acknowledgement alone.
use super::{Request, State, kind};
use crate::{
    ChatList, Event,
    contact::Contact,
    member_add::{Command as C, Event as E, Outcome, Permit},
    members::{MemberKind, MemberTarget},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);
#[derive(Clone, Copy, Eq, PartialEq)]
enum Step {
    Chat,
    Group,
    Own,
    Target,
    Contact,
    Add,
    VerifyChat,
    VerifyGroup,
    VerifyOwn,
    VerifyTarget,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Queue(Step),
    Wire(Step),
    Review,
}
#[derive(Clone, Copy)]
pub(super) struct Op {
    generation: u64,
    step: Step,
}
struct Flow {
    g: u64,
    directory: u64,
    chat: i64,
    title: String,
    group: i64,
    owner: i64,
    view: u64,
    list: ChatList,
    contact: Contact,
    permit: Permit,
    phase: Phase,
    deadline: Instant,
    rights: Option<Value>,
    default_invite: bool,
    confirmed: bool,
    sent: bool,
}
#[derive(Default)]
pub(super) struct MemberAdding {
    latest: u64,
    flow: Option<Flow>,
    locked: bool,
}
impl MemberAdding {
    pub(super) fn active(&self) -> bool {
        self.flow.is_some()
    }
}
fn authority(status: &Value, default_invite: bool) -> bool {
    match kind(status) {
        "chatMemberStatusCreator" => status["is_member"] == true && status["is_anonymous"] == false,
        "chatMemberStatusAdministrator" => {
            kind(&status["rights"]) == "chatAdministratorRights"
                && status["rights"]["can_invite_users"] == true
                && status["rights"]["is_anonymous"] == false
        }
        "chatMemberStatusMember" => {
            status["member_until_date"].as_i64() == Some(0) && default_invite
        }
        _ => false,
    }
}
fn member(v: &Value, id: i64) -> Option<&Value> {
    (kind(v) == "chatMember"
        && kind(&v["member_id"]) == "messageSenderUser"
        && v["member_id"]["user_id"].as_i64() == Some(id))
    .then_some(&v["status"])
}
fn chat_valid(f: &Flow, v: &Value) -> bool {
    kind(v) == "chat"
        && v["id"].as_i64() == Some(f.chat)
        && kind(&v["type"]) == "chatTypeBasicGroup"
        && v["type"]["basic_group_id"].as_i64() == Some(f.group)
        && v["title"].as_str() == Some(f.title.as_str())
        && kind(&v["permissions"]) == "chatPermissions"
        && v["permissions"]["can_invite_users"].is_boolean()
}
fn body(f: &Flow, step: Step) -> Value {
    match step {
        Step::Chat | Step::VerifyChat => json!({"@type":"getChat","chat_id":f.chat}),
        Step::Group | Step::VerifyGroup => {
            json!({"@type":"getBasicGroup","basic_group_id":f.group})
        }
        Step::Own | Step::VerifyOwn => json!({"@type":"getChatMember","chat_id":f.chat,
            "member_id":{"@type":"messageSenderUser","user_id":f.owner}}),
        Step::Target | Step::VerifyTarget => json!({"@type":"getChatMember","chat_id":f.chat,
            "member_id":{"@type":"messageSenderUser","user_id":f.contact.user_id}}),
        Step::Contact => json!({"@type":"getUser","user_id":f.contact.user_id}),
        Step::Add => {
            json!({"@type":"addChatMember","chat_id":f.chat,"user_id":f.contact.user_id,"forward_limit":0})
        }
    }
}
impl State {
    fn member_add_current(&self, f: &Flow) -> bool {
        self.contact_group_scope()
            && !self.group_creation.active()
            && self.native_visibility_identity() == Some(f.owner)
            && self.view.chat == f.chat
            && self.view.generation == f.view
            && self.lists.active() == f.list
            && !self.view.anchored
            && self.access.member_target(f.chat)
                == Some(MemberTarget {
                    kind: MemberKind::BasicGroup,
                    group: f.group,
                })
            && self.chats.get(&f.chat).is_some_and(|c| c.title == f.title)
            && self.group_contacts_current(f.directory, std::slice::from_ref(&f.contact))
            && f.permit.current(f.g)
    }
    fn finish_member_add(&mut self, outcome: Outcome) {
        let Some(f) = self.member_add.flow.take() else {
            return;
        };
        f.permit.revoke();
        self.take_queued_requests(|r| matches!(r,Request::MemberAdd(op)if op.generation==f.g));
        self.pending
            .retain(|_, r| !matches!(r,Request::MemberAdd(op)if op.generation==f.g));
        if matches!(outcome, Outcome::Unknown(_)) {
            self.member_add.locked = true;
        }
        self.events.push_back(Event::MemberAdd(E::Settled {
            generation: f.g,
            outcome,
        }));
    }
    fn reject_member_add(&mut self) {
        self.finish_member_add(Outcome::Rejected(
            "The group, selected contact or permission changed. No addition was requested.".into(),
        ));
    }
    fn unknown_member_add(&mut self) {
        self.finish_member_add(Outcome::Unknown(
            "Telegram did not verify this addition. Inspect the group members; do not repeat it."
                .into(),
        ));
    }
    pub(super) fn close_member_add_session(&mut self) {
        if let Some(f) = &self.member_add.flow {
            if f.sent {
                self.unknown_member_add();
            } else {
                self.reject_member_add();
            }
        }
    }
    pub(super) fn tick_member_add(&mut self) {
        if let Some(f) = &self.member_add.flow {
            if f.sent {
                if self.native_visibility_identity() != Some(f.owner)
                    || Instant::now() >= f.deadline
                {
                    self.unknown_member_add();
                }
            } else if !self.member_add_current(f) || Instant::now() >= f.deadline {
                self.reject_member_add();
            }
        }
    }
    pub(super) fn member_add_competing(&mut self, c: &crate::Command) {
        if self.member_add.flow.as_ref().is_some_and(|f| !f.sent)
            && !matches!(
                c,
                crate::Command::MemberAdd(_)
                    | crate::Command::Typing(_)
                    | crate::Command::ReadReceipts(_)
                    | crate::Command::ContentOpen(_)
            )
            && (c.requires_chat_scope()
                || c.invalidates_media_export()
                || matches!(
                    c,
                    crate::Command::Shutdown
                        | crate::Command::SignOut
                        | crate::Command::CloseForProfileSwitch { .. }
                ))
        {
            self.reject_member_add();
        }
    }
    /// After the reviewed native permissions are displayed, an intervening
    /// relevant update requires a new explicit review, not an automatic retry.
    pub(super) fn observe_member_add(&mut self, v: &Value) {
        let Some(f) = self
            .member_add
            .flow
            .as_ref()
            .filter(|f| !f.sent && (f.confirmed || f.phase == Phase::Review))
        else {
            return;
        };
        let changed = match kind(v) {
            "updateBasicGroup" => v["basic_group"]["id"].as_i64() == Some(f.group),
            "updateBasicGroupFullInfo" => v["basic_group_id"].as_i64() == Some(f.group),
            "updateChatPermissions" | "updateChatTitle" => v["chat_id"].as_i64() == Some(f.chat),
            "updateChatMember" => v["chat_id"].as_i64() == Some(f.chat),
            _ => false,
        };
        if changed {
            self.reject_member_add();
        }
    }
    fn member_add_request(&mut self, step: Step) {
        let Some(f) = self.member_add.flow.as_mut() else {
            return;
        };
        let generation = f.g;
        let raw = body(f, step);
        f.phase = Phase::Queue(step);
        f.deadline = Instant::now() + WAIT;
        self.request(Request::MemberAdd(Op { generation, step }), raw);
    }
    pub(super) fn member_add_command(&mut self, c: C) {
        self.tick_member_add();
        match c {
            C::Review {
                generation,
                directory,
                chat,
                title,
                contact,
                permit,
            } => {
                if self
                    .member_add
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.permit.same(&permit))
                {
                    return;
                }
                let Some(owner) = self.native_visibility_identity() else {
                    permit.revoke();
                    self.events.push_back(Event::MemberAdd(E::Settled {
                        generation,
                        outcome: Outcome::Rejected("Current account not available.".into()),
                    }));
                    return;
                };
                let group = chat.checked_neg().unwrap_or(0);
                let f = Flow {
                    g: generation,
                    directory,
                    chat,
                    title,
                    group,
                    owner,
                    view: self.view.generation,
                    list: self.lists.active(),
                    contact,
                    permit: permit.clone(),
                    phase: Phase::Queue(Step::Chat),
                    deadline: Instant::now() + WAIT,
                    rights: None,
                    default_invite: false,
                    confirmed: false,
                    sent: false,
                };
                if generation == 0
                    || generation <= self.member_add.latest
                    || self.member_add.active()
                    || self.member_add.locked
                    || !(1..=999_999_999_999).contains(&group)
                    || !self.member_add_current(&f)
                {
                    permit.revoke();
                    self.events.push_back(Event::MemberAdd(E::Settled {
                        generation,
                        outcome: Outcome::Rejected(
                            "Select one saved contact in the current basic group.".into(),
                        ),
                    }));
                    return;
                }
                self.member_add.latest = generation;
                self.member_add.flow = Some(f);
                self.stop_typing();
                self.member_add_request(Step::Chat);
            }
            C::Confirm { generation, permit } => {
                if let Some(f) = self.member_add.flow.as_mut().filter(|f| {
                    f.g == generation && f.phase == Phase::Review && f.permit.same(&permit)
                }) {
                    f.confirmed = true;
                    self.member_add_request(Step::Chat);
                }
            }
            C::Cancel { generation } => {
                if self
                    .member_add
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.g == generation && !f.sent)
                {
                    self.reject_member_add();
                }
            }
        }
    }
    pub(super) fn allow_member_add_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::MemberAdd(op)) = self.pending.get(&tag) else {
            return false;
        };
        let op = *op;
        let allowed = self.member_add.flow.as_ref().is_some_and(|f| {
            let mut expected = body(f, op.step);
            expected["@extra"] = raw["@extra"].clone();
            f.g == op.generation
                && f.phase == Phase::Queue(op.step)
                && &expected == raw
                && (if f.sent {
                    self.native_visibility_identity() == Some(f.owner)
                } else {
                    self.member_add_current(f)
                        && (op.step != Step::Add || f.confirmed && f.permit.claim(f.g))
                })
        });
        if !allowed {
            if self.member_add.flow.as_ref().is_some_and(|f| f.sent) {
                self.unknown_member_add();
            } else {
                self.reject_member_add();
            }
            return false;
        }
        let f = self.member_add.flow.as_mut().unwrap();
        f.phase = Phase::Wire(op.step);
        if op.step == Step::Add {
            f.sent = true;
        }
        true
    }
    pub(super) fn member_add_reply(&mut self, op: Op, v: &Value) {
        let Some(f) = self
            .member_add
            .flow
            .as_ref()
            .filter(|f| f.g == op.generation && f.phase == Phase::Wire(op.step))
        else {
            return;
        };
        if !f.sent && !self.member_add_current(f) {
            self.reject_member_add();
            return;
        }
        if f.sent && self.native_visibility_identity() != Some(f.owner) {
            self.unknown_member_add();
            return;
        }
        match op.step {
            Step::Chat => {
                if !chat_valid(f, v) {
                    self.reject_member_add();
                    return;
                }
                let right = v["permissions"]["can_invite_users"] == true;
                if f.confirmed && right != f.default_invite {
                    self.reject_member_add();
                    return;
                }
                self.member_add.flow.as_mut().unwrap().default_invite = right;
                self.member_add_request(Step::Group);
            }
            Step::Group => {
                let status = &v["status"];
                if kind(v) != "basicGroup"
                    || v["id"].as_i64() != Some(f.group)
                    || v["is_active"] != true
                    || v["upgraded_to_supergroup_id"].as_i64() != Some(0)
                    || !v["member_count"]
                        .as_i64()
                        .is_some_and(|n| (1..200).contains(&n))
                    || !authority(status, f.default_invite)
                    || (f.confirmed && f.rights.as_ref() != Some(status))
                {
                    self.reject_member_add();
                    return;
                }
                self.member_add.flow.as_mut().unwrap().rights = Some(status.clone());
                self.member_add_request(Step::Own);
            }
            Step::Own => {
                if member(v, f.owner) != f.rights.as_ref() {
                    self.reject_member_add();
                    return;
                }
                self.member_add_request(Step::Target);
            }
            Step::Target => {
                if member(v, f.contact.user_id).is_none_or(|s| kind(s) != "chatMemberStatusLeft") {
                    self.finish_member_add(Outcome::Rejected(
                        "Telegram did not verify that this contact can be added as a new member."
                            .into(),
                    ));
                    return;
                }
                self.member_add_request(Step::Contact);
            }
            Step::Contact => {
                if !self.group_contact_matches(&f.contact, v) {
                    self.reject_member_add();
                    return;
                }
                if f.confirmed {
                    self.member_add_request(Step::Add);
                } else {
                    let f = self.member_add.flow.as_mut().unwrap();
                    f.phase = Phase::Review;
                    f.deadline = Instant::now() + Duration::from_secs(180);
                    self.events.push_back(Event::MemberAdd(E::Review {
                        generation: op.generation,
                    }));
                }
            }
            Step::Add => {
                if kind(v) == "error"
                    && matches!(v["code"].as_i64(), Some(400 | 403))
                    && v["message"].is_string()
                {
                    self.finish_member_add(Outcome::Rejected(
                        "Telegram rejected the addition.".into(),
                    ));
                    return;
                }
                if kind(v) != "failedToAddMembers" {
                    self.unknown_member_add();
                    return;
                }
                let Some(fail) = v["failed_to_add_members"].as_array() else {
                    self.unknown_member_add();
                    return;
                };
                if fail.is_empty() {
                    self.member_add_request(Step::VerifyChat);
                } else if fail.len() == 1
                    && kind(&fail[0]) == "failedToAddMember"
                    && fail[0]["user_id"].as_i64() == Some(f.contact.user_id)
                    && fail[0]["premium_would_allow_invite"].is_boolean()
                    && fail[0]["premium_required_to_send_messages"].is_boolean()
                {
                    self.finish_member_add(Outcome::NotAdded);
                } else {
                    self.unknown_member_add();
                }
            }
            Step::VerifyChat => {
                if !chat_valid(f, v)
                    || (v["permissions"]["can_invite_users"] == true) != f.default_invite
                {
                    self.unknown_member_add();
                    return;
                }
                self.member_add_request(Step::VerifyGroup);
            }
            Step::VerifyGroup => {
                if kind(v) != "basicGroup"
                    || v["id"].as_i64() != Some(f.group)
                    || v["is_active"] != true
                    || v["upgraded_to_supergroup_id"].as_i64() != Some(0)
                    || !v["member_count"]
                        .as_i64()
                        .is_some_and(|n| (2..=200).contains(&n))
                    || Some(&v["status"]) != f.rights.as_ref()
                {
                    self.unknown_member_add();
                    return;
                }
                self.member_add_request(Step::VerifyOwn);
            }
            Step::VerifyOwn => {
                if member(v, f.owner) != f.rights.as_ref() {
                    self.unknown_member_add();
                    return;
                }
                self.member_add_request(Step::VerifyTarget);
            }
            Step::VerifyTarget => {
                if member(v, f.contact.user_id).is_some_and(|s| {
                    kind(s) == "chatMemberStatusMember"
                        && s["member_until_date"].as_i64() == Some(0)
                }) {
                    self.finish_member_add(Outcome::Added);
                } else {
                    self.unknown_member_add();
                }
            }
        }
    }
}
