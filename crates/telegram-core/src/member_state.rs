//! Native group membership overview. No background crawling, search, mutation,
//! export or persistent member cache. Explicit pages are scoped to one exact
//! conversation and typed account identity.
use super::{Request, State, kind, number};
use crate::{
    ChatList, Event,
    members::{
        MemberCommand as C, MemberEvent as E, MemberKind as K, MemberRole as R, MemberRow,
        MemberTarget,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const PAGE: usize = 40;
const MAX_ROWS: usize = 200;
const TIMEOUT: Duration = Duration::from_secs(30);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Chat,
    Group,
    Full,
    Recent,
    People,
    Shown,
    Failed,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    generation: u64,
    step: Stage,
    offset: usize,
    user: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GroupProof {
    role: R,
    count: Option<u32>,
}
impl GroupProof {
    fn admin(self) -> bool {
        matches!(self.role, R::Owner | R::Administrator)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FullProof {
    allowed: bool,
    hidden: bool,
    count: Option<u32>,
}
impl FullProof {
    fn visibility(self) -> (bool, bool) {
        (self.allowed, self.hidden)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Person {
    user: i64,
    role: R,
    anonymous: bool,
}
#[derive(Clone, PartialEq, Eq)]
enum Projected {
    Known(MemberRow),
    Missing,
    Forbidden,
}
struct View {
    chat: i64,
    generation: u64,
    view_generation: u64,
    list: ChatList,
    owner: i64,
    target: MemberTarget,
    stage: Stage,
    deadline: Instant,
    group: Option<GroupProof>,
    full: Option<FullProof>,
    basic: Option<Vec<Person>>,
    observed_group: Option<GroupProof>,
    observed_full: Option<FullProof>,
    observed_basic: Option<Vec<Person>>,
    page: Vec<Person>,
    pending: HashSet<i64>,
    updates: HashMap<i64, Projected>,
    resolved: HashMap<i64, Projected>,
    rows: Vec<MemberRow>,
    shown: HashMap<i64, (Person, Projected)>,
    seen: HashSet<i64>,
    offset: usize,
    unavailable: usize,
    limited: bool,
    more: bool,
    capped: bool,
}
#[derive(Default)]
pub(super) struct Members {
    latest: u64,
    view: Option<View>,
}
fn valid_id(v: &Value) -> Option<i64> {
    v.as_i64().filter(|n| (1..(1i64 << 53)).contains(n))
}
fn count(v: &Value) -> Option<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n <= i32::MAX as u32)
}
fn role(v: &Value, target: K) -> Option<(R, bool)> {
    match kind(v) {
        "chatMemberStatusCreator" if v["is_member"] == true => {
            Some((R::Owner, v["is_anonymous"].as_bool()?))
        }
        "chatMemberStatusAdministrator" if kind(&v["rights"]) == "chatAdministratorRights" => {
            Some((R::Administrator, v["rights"]["is_anonymous"].as_bool()?))
        }
        "chatMemberStatusMember" => Some((R::Member, false)),
        "chatMemberStatusRestricted" if target == K::Supergroup && v["is_member"] == true => {
            Some((R::Restricted, false))
        }
        // Left/banned/nonmember/unknown are not a list of current members.
        _ => None,
    }
}
fn group_proof(v: &Value, target: MemberTarget) -> Option<GroupProof> {
    if valid_id(&v["id"]) != Some(target.group) {
        return None;
    }
    match target.kind {
        K::BasicGroup
            if kind(v) == "basicGroup"
                && v["is_active"] == true
                && v["upgraded_to_supergroup_id"].as_i64() == Some(0) => {}
        K::Supergroup | K::Channel
            if kind(v) == "supergroup"
                && v["is_channel"].as_bool() == Some(target.kind == K::Channel)
                && v["is_direct_messages_group"] == false => {}
        _ => return None,
    }
    let (role, anonymous) = role(&v["status"], target.kind)?;
    if target.kind == K::BasicGroup && anonymous {
        return None;
    }
    let count = count(&v["member_count"])?;
    if target.kind == K::BasicGroup && !(1..=MAX_ROWS as u32).contains(&count) {
        return None;
    }
    Some(GroupProof {
        role,
        count: (count > 0).then_some(count),
    })
}
fn full_proof(v: &Value) -> Option<FullProof> {
    (kind(v) == "supergroupFullInfo").then_some(())?;
    let count = count(&v["member_count"])?;
    Some(FullProof {
        allowed: v["can_get_members"].as_bool()?,
        hidden: v["has_hidden_members"].as_bool()?,
        count: (count > 0).then_some(count),
    })
}
fn chat_proof(v: &Value, chat: i64, target: MemberTarget) -> bool {
    kind(v) == "chat"
        && v["id"].as_i64() == Some(chat)
        && match target.kind {
            K::BasicGroup => {
                kind(&v["type"]) == "chatTypeBasicGroup"
                    && valid_id(&v["type"]["basic_group_id"]) == Some(target.group)
            }
            K::Supergroup | K::Channel => {
                kind(&v["type"]) == "chatTypeSupergroup"
                    && valid_id(&v["type"]["supergroup_id"]) == Some(target.group)
                    && v["type"]["is_channel"].as_bool() == Some(target.kind == K::Channel)
            }
        }
}
fn people(v: &Value, target: K, maximum: usize) -> Option<Vec<Person>> {
    let raw = v.as_array()?;
    if raw.len() > maximum {
        return None;
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        if kind(item) != "chatMember" || kind(&item["member_id"]) != "messageSenderUser" {
            return None;
        }
        let user = valid_id(&item["member_id"]["user_id"])?;
        if !seen.insert(user) {
            return None;
        }
        let (role, anonymous) = role(&item["status"], target)?;
        if target == K::BasicGroup && anonymous {
            return None;
        }
        out.push(Person {
            user,
            role,
            anonymous,
        });
    }
    Some(out)
}
fn name_part(v: &Value) -> Option<&str> {
    let s = v.as_str()?.trim();
    (s.chars().count() <= 128
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
    .then_some(s)
}
fn project(raw: &Value, p: Person, owner: i64, limited: bool, viewer_admin: bool) -> Projected {
    if kind(raw) != "user" || valid_id(&raw["id"]) != Some(p.user) || raw["have_access"] != true {
        return Projected::Missing;
    }
    let bot = match kind(&raw["type"]) {
        "userTypeRegular" => false,
        "userTypeBot" => true,
        _ => return Projected::Missing,
    };
    if limited && !matches!(p.role, R::Owner | R::Administrator) && !bot {
        // Do not display a regular member the native hidden-members grant
        // expressly excludes, even when an inconsistent response contains one.
        return Projected::Forbidden;
    }
    if p.anonymous && !viewer_admin && p.user != owner {
        return Projected::Missing;
    }
    let (Some(first), Some(last)) = (name_part(&raw["first_name"]), name_part(&raw["last_name"]))
    else {
        return Projected::Missing;
    };
    let name = [first, last]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        return Projected::Missing;
    }
    Projected::Known(MemberRow {
        name,
        role: p.role,
        bot,
        is_self: p.user == owner,
    })
}
fn native_reason(v: &Value) -> String {
    match v["message"].as_str() {
        Some("Member list is inaccessible" | "CHAT_ADMIN_REQUIRED") => {
            "Telegram does not let this account view the member list.".into()
        }
        Some("CHANNEL_PRIVATE" | "CHANNEL_INVALID" | "CHAT_ID_INVALID") => {
            "Telegram no longer permits access to this group or channel.".into()
        }
        _ => super::error(v),
    }
}

impl State {
    pub(super) fn members_open(&self) -> bool {
        self.members.view.is_some()
    }
    fn member_context_available(&self, chat: i64) -> bool {
        !self.profile_identity_blocked()
            && self.ready_for_actions()
            && !self.group_info_open()
            && !self.profile_photos_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.settings_workspace_open()
            && !self.contacts_workspace_open()
            && !self.search.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
            && !self.voice_record.active_work()
            && !self.contact_cards.active()
            && !self.locations.active_review()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
            && !self.advanced_text_busy(chat)
    }
    fn member_scope_current(&self, v: &View) -> bool {
        self.member_context_available(v.chat)
            && self.access.known_own_user() == Some(v.owner)
            && self.view.chat == v.chat
            && self.view.generation == v.view_generation
            && self.lists.active() == v.list
            && self.access.member_target(v.chat) == Some(v.target)
    }
    fn clear_member_requests(&mut self, g: u64) {
        self.take_queued_requests(|q| matches!(q,Request::Members(op)if op.generation==g));
        self.pending
            .retain(|_, q| !matches!(q,Request::Members(op)if op.generation==g));
        self.events.retain(|e|!matches!(e,Event::Members(E::Page{generation,..}|E::Unavailable{generation,..})if *generation==g));
    }
    fn discard_members(&mut self, scope_changed: bool) {
        if let Some(v) = self.members.view.take() {
            self.clear_member_requests(v.generation);
            if scope_changed {
                self.events.push_back(Event::Members(E::Unavailable {
                    chat_id: v.chat,
                    generation: v.generation,
                    reason: "The member overview is no longer current. Open it again.".into(),
                }));
            }
        }
    }
    pub(super) fn close_members_scope(&mut self) {
        self.discard_members(true);
    }
    fn member_unavailable(&mut self, reason: impl Into<String>) {
        let Some((chat, g)) = self.members.view.as_ref().map(|v| (v.chat, v.generation)) else {
            return;
        };
        self.clear_member_requests(g);
        let v = self.members.view.as_mut().unwrap();
        v.stage = Stage::Failed;
        v.group = None;
        v.full = None;
        v.basic = None;
        v.observed_group = None;
        v.observed_full = None;
        v.observed_basic = None;
        v.page.clear();
        v.pending.clear();
        v.updates.clear();
        v.resolved.clear();
        v.rows.clear();
        v.shown.clear();
        v.seen.clear();
        v.more = false;
        self.events.push_back(Event::Members(E::Unavailable {
            chat_id: chat,
            generation: g,
            reason: reason.into(),
        }));
    }
    pub(super) fn recheck_members_scope(&mut self) {
        if self
            .members
            .view
            .as_ref()
            .is_some_and(|v| v.stage != Stage::Failed && !self.member_scope_current(v))
        {
            self.member_unavailable(
                "The conversation or account changed. Close this member overview.",
            );
        }
    }
    fn member_request(&mut self, step: Stage, user: i64, request: Value) {
        let v = self.members.view.as_mut().expect("member request scope");
        v.stage = step;
        v.deadline = Instant::now() + TIMEOUT;
        let op = Operation {
            generation: v.generation,
            step,
            offset: v.offset,
            user,
        };
        self.request(Request::Members(op), request)
    }
    fn member_chat(&mut self) {
        let chat = self.members.view.as_ref().unwrap().chat;
        self.member_request(Stage::Chat, 0, json!({"@type":"getChat","chat_id":chat}));
    }
    fn member_group(&mut self) {
        let target = self.members.view.as_ref().unwrap().target;
        let req = if target.kind == K::BasicGroup {
            json!({"@type":"getBasicGroup","basic_group_id":target.group})
        } else {
            json!({"@type":"getSupergroup","supergroup_id":target.group})
        };
        self.member_request(Stage::Group, 0, req);
    }
    fn member_full(&mut self) {
        let target = self.members.view.as_ref().unwrap().target;
        let req = if target.kind == K::BasicGroup {
            json!({"@type":"getBasicGroupFullInfo","basic_group_id":target.group})
        } else {
            json!({"@type":"getSupergroupFullInfo","supergroup_id":target.group})
        };
        self.member_request(Stage::Full, 0, req);
    }
    fn member_recent(&mut self) {
        let v = self.members.view.as_ref().unwrap();
        let limit = PAGE.min(MAX_ROWS - v.offset);
        self.member_request(Stage::Recent,0,json!({"@type":"getSupergroupMembers","supergroup_id":v.target.group,"filter":{"@type":"supergroupMembersFilterRecent"},"offset":v.offset,"limit":limit}));
    }
    pub(super) fn member_command(&mut self, cmd: C) {
        match cmd {
            C::Browse {
                chat_id,
                generation,
            } => {
                if generation == 0 || generation <= self.members.latest {
                    return;
                }
                self.members.latest = generation;
                self.discard_members(false);
                let target = self.access.member_target(chat_id);
                let owner = self.access.known_own_user();
                if !self.member_context_available(chat_id)
                    || chat_id != self.view.chat
                    || target.is_none()
                    || owner.is_none()
                {
                    self.events.push_back(Event::Members(E::Unavailable {
                        chat_id,
                        generation,
                        reason:
                            "Open an eligible group or channel conversation before viewing members."
                                .into(),
                    }));
                    return;
                }
                self.suspend_sponsored_scope();
                self.members.view = Some(View {
                    chat: chat_id,
                    generation,
                    view_generation: self.view.generation,
                    list: self.lists.active(),
                    owner: owner.unwrap(),
                    target: target.unwrap(),
                    stage: Stage::Chat,
                    deadline: Instant::now() + TIMEOUT,
                    group: None,
                    full: None,
                    basic: None,
                    observed_group: None,
                    observed_full: None,
                    observed_basic: None,
                    page: Vec::new(),
                    pending: HashSet::new(),
                    updates: HashMap::new(),
                    resolved: HashMap::new(),
                    rows: Vec::new(),
                    shown: HashMap::new(),
                    seen: HashSet::new(),
                    offset: 0,
                    unavailable: 0,
                    limited: false,
                    more: false,
                    capped: false,
                });
                self.member_chat();
            }
            C::More {
                chat_id,
                generation,
            } => {
                if let Some(v) = self.members.view.as_ref().filter(|v| {
                    v.chat == chat_id
                        && v.generation == generation
                        && v.stage == Stage::Shown
                        && v.more
                }) {
                    if self.member_scope_current(v) {
                        self.member_chat(); // fresh exact conversation, own role and native permission before each explicit page
                    } else {
                        self.member_unavailable(
                            "The member overview is no longer current. Open it again.",
                        );
                    }
                }
            }
            C::Dismiss {
                chat_id,
                generation,
            } => {
                if self
                    .members
                    .view
                    .as_ref()
                    .is_some_and(|v| v.chat == chat_id && v.generation == generation)
                {
                    self.discard_members(false);
                }
            }
        }
    }
    fn accept_member_page(&mut self, entries: Vec<Person>, more: bool) {
        let v = self.members.view.as_mut().unwrap();
        if entries.iter().any(|p| v.seen.contains(&p.user)) {
            return self.member_unavailable(
                "The member list changed while paging. Refresh to view it again.",
            );
        }
        if entries
            .iter()
            .any(|p| p.user == v.owner && v.group.is_some_and(|g| g.role != p.role))
        {
            return self.member_unavailable(
                "Telegram returned a changed membership role. Refresh to view this list.",
            );
        }
        v.more = more;
        v.page = entries;
        v.pending = v.page.iter().map(|p| p.user).collect();
        v.updates.clear();
        v.resolved.clear();
        let users: Vec<_> = v.page.iter().map(|p| p.user).collect();
        if users.is_empty() {
            self.complete_member_page();
            return;
        }
        for user in users {
            self.member_request(
                Stage::People,
                user,
                json!({"@type":"getUser","user_id":user}),
            );
        }
    }
    fn complete_member_page(&mut self) {
        let v = self.members.view.as_mut().unwrap();
        if !v.pending.is_empty() {
            return;
        }
        if v.resolved.values().any(|r| *r == Projected::Forbidden) {
            return self.member_unavailable("Telegram returned an inconsistent restricted member list. Refresh before viewing it.");
        }
        let page = std::mem::take(&mut v.page);
        v.offset += page.len();
        for person in page {
            let projected = v
                .resolved
                .remove(&person.user)
                .unwrap_or(Projected::Missing);
            v.seen.insert(person.user);
            if let Projected::Known(row) = &projected {
                v.rows.push(row.clone());
            } else {
                v.unavailable += 1;
            }
            v.shown.insert(person.user, (person, projected));
        }
        v.capped = v.more && v.offset >= MAX_ROWS;
        v.more = v.more && v.offset < MAX_ROWS;
        v.stage = Stage::Shown;
        let count = v
            .full
            .and_then(|f| f.count)
            .or_else(|| v.group.and_then(|g| g.count));
        self.events.retain(
            |e| !matches!(e,Event::Members(E::Page{generation,..})if *generation==v.generation),
        );
        self.events.push_back(Event::Members(E::Page {
            chat_id: v.chat,
            generation: v.generation,
            kind: v.target.kind,
            count,
            rows: v.rows.clone(),
            loaded: v.offset,
            unavailable: v.unavailable,
            limited: v.limited,
            more: v.more,
            capped: v.capped,
        }));
    }
    pub(super) fn member_reply(&mut self, op: Operation, raw: &Value) {
        let Some(v) = self.members.view.as_ref().filter(|v| {
            v.generation == op.generation && v.stage == op.step && v.offset == op.offset
        }) else {
            return;
        };
        if !self.member_scope_current(v) {
            return self.member_unavailable(
                "The conversation or account changed. Close this member overview.",
            );
        }
        if kind(raw) == "error" && op.step != Stage::People {
            return self.member_unavailable(native_reason(raw));
        }
        match op.step {
            Stage::Chat => {
                if !chat_proof(raw, v.chat, v.target) {
                    return self.member_unavailable(
                        "The current group or channel identity could not be verified.",
                    );
                }
                self.member_group();
            }
            Stage::Group => {
                let Some(group) = group_proof(raw, v.target) else {
                    return self.member_unavailable(
                        "Telegram did not confirm current membership in this group or channel.",
                    );
                };
                if v.group.is_some_and(|g| g.role != group.role)
                    || v.observed_group.is_some_and(|g| {
                        g.role != group.role
                            || (v.target.kind == K::BasicGroup && g.count != group.count)
                    })
                {
                    return self.member_unavailable("Your membership or administrator status changed. Refresh before viewing the list.");
                }
                if v.target.kind == K::Channel && !group.admin() {
                    return self.member_unavailable(
                        "Telegram permits the subscriber list only to channel administrators.",
                    );
                }
                let v = self.members.view.as_mut().unwrap();
                v.group = Some(group);
                v.observed_group = None;
                self.member_full();
            }
            Stage::Full if v.target.kind == K::BasicGroup => {
                let Some(entries) = (kind(raw) == "basicGroupFullInfo")
                    .then(|| people(&raw["members"], K::BasicGroup, MAX_ROWS))
                    .flatten()
                else {
                    return self.member_unavailable(
                        "Telegram did not return a valid basic-group member list.",
                    );
                };
                let Some(group) = v.group else { unreachable!() };
                if group.count != Some(entries.len() as u32)
                    || !entries
                        .iter()
                        .any(|p| p.user == v.owner && p.role == group.role)
                {
                    return self.member_unavailable("Telegram did not confirm the current basic-group member list. Refresh to check.");
                }
                if v.basic.as_ref().is_some_and(|before| *before != entries)
                    || v.observed_basic
                        .as_ref()
                        .is_some_and(|before| *before != entries)
                {
                    return self.member_unavailable(
                        "The basic-group member list changed. Refresh before loading more.",
                    );
                }
                let end = (v.offset + PAGE).min(entries.len());
                if v.offset > entries.len() {
                    return self.member_unavailable(
                        "The basic-group member list changed. Refresh before loading more.",
                    );
                }
                let slice = entries[v.offset..end].to_vec();
                let more = end < entries.len();
                let v = self.members.view.as_mut().unwrap();
                v.basic = Some(entries);
                v.observed_basic = None;
                self.accept_member_page(slice, more);
            }
            Stage::Full => {
                let Some(full) = full_proof(raw) else {
                    return self.member_unavailable(
                        "Telegram did not confirm the current member-list permission.",
                    );
                };
                if !full.allowed {
                    return self.member_unavailable(
                        "Telegram does not let this account view the member list.",
                    );
                }
                if v.full.is_some_and(|f| f.visibility() != full.visibility())
                    || v.observed_full
                        .is_some_and(|f| f.visibility() != full.visibility())
                {
                    return self.member_unavailable(
                        "Telegram changed the member-list visibility. Refresh before viewing it.",
                    );
                }
                let v = self.members.view.as_mut().unwrap();
                v.limited = full.hidden && !v.group.is_some_and(GroupProof::admin);
                v.full = Some(full);
                v.observed_full = None;
                self.member_recent();
            }
            Stage::Recent => {
                let maximum = PAGE.min(MAX_ROWS - v.offset);
                let Some(entries) = (kind(raw) == "chatMembers"
                    && count(&raw["total_count"]).is_some())
                .then(|| people(&raw["members"], v.target.kind, maximum))
                .flatten() else {
                    return self.member_unavailable(
                        "Telegram returned an inconsistent recent member page. Refresh to check.",
                    );
                };
                // total_count is approximate and recent order is unstable.
                // Never claim a complete membership directory or scan ahead.
                let more = entries.len() == maximum;
                self.accept_member_page(entries, more);
            }
            Stage::People => {
                if !v.pending.contains(&op.user) {
                    return;
                }
                let p = *v
                    .page
                    .iter()
                    .find(|p| p.user == op.user)
                    .expect("requested page identity");
                let projected = v.updates.get(&op.user).cloned().unwrap_or_else(|| {
                    project(
                        raw,
                        p,
                        v.owner,
                        v.limited,
                        v.group.is_some_and(GroupProof::admin),
                    )
                });
                let v = self.members.view.as_mut().unwrap();
                v.pending.remove(&op.user);
                v.updates.remove(&op.user);
                v.resolved.insert(op.user, projected);
                if v.pending.is_empty() {
                    self.complete_member_page();
                }
            }
            Stage::Shown | Stage::Failed => {}
        }
    }
    pub(super) fn observe_member_group(&mut self, raw: &Value, basic: bool) {
        let Some(v) = self.members.view.as_ref().filter(|v| {
            v.stage != Stage::Failed
                && (v.target.kind == K::BasicGroup) == basic
                && raw["id"].as_i64() == Some(v.target.group)
        }) else {
            return;
        };
        let Some(group) = group_proof(raw, v.target) else {
            return self.member_unavailable("Telegram no longer confirms access to these members.");
        };
        if v.target.kind == K::Channel && !group.admin() {
            return self.member_unavailable(
                "Telegram permits the subscriber list only to channel administrators.",
            );
        }
        if v.group.is_some_and(|before| {
            before.role != group.role || (basic && before.count != group.count)
        }) {
            return self.member_unavailable(
                "Your member-list access or basic-group membership changed. Refresh to view it.",
            );
        }
        self.members.view.as_mut().unwrap().observed_group = Some(group);
    }
    pub(super) fn observe_member_full(&mut self, group: i64, raw: &Value, basic: bool) {
        let Some(v) = self.members.view.as_ref().filter(|v| {
            v.stage != Stage::Failed
                && v.target.group == group
                && (v.target.kind == K::BasicGroup) == basic
        }) else {
            return;
        };
        if basic {
            let Some(entries) = (kind(raw) == "basicGroupFullInfo")
                .then(|| people(&raw["members"], K::BasicGroup, MAX_ROWS))
                .flatten()
            else {
                return self.member_unavailable(
                    "Telegram no longer confirms the basic-group member list.",
                );
            };
            if v.basic.as_ref().is_some_and(|before| *before != entries) {
                return self.member_unavailable(
                    "The basic-group member list changed. Refresh before viewing it.",
                );
            }
            self.members.view.as_mut().unwrap().observed_basic = Some(entries);
        } else {
            let Some(full) = full_proof(raw) else {
                return self
                    .member_unavailable("Telegram no longer confirms the member-list permission.");
            };
            if !full.allowed {
                return self.member_unavailable(
                    "Telegram does not let this account view the member list.",
                );
            }
            if v.full
                .is_some_and(|before| before.visibility() != full.visibility())
            {
                return self.member_unavailable(
                    "Telegram changed the member-list visibility. Refresh before viewing it.",
                );
            }
            self.members.view.as_mut().unwrap().observed_full = Some(full);
        }
    }
    pub(super) fn observe_member_user(&mut self, raw: &Value) {
        let user = number(&raw["id"]);
        let Some(v) = self
            .members
            .view
            .as_ref()
            .filter(|v| v.stage != Stage::Failed)
        else {
            return;
        };
        if let Some((person, before)) = v.shown.get(&user) {
            if project(
                raw,
                *person,
                v.owner,
                v.limited,
                v.group.is_some_and(GroupProof::admin),
            ) != *before
            {
                return self.member_unavailable(
                    "Member details changed. Refresh to view current identities.",
                );
            }
        }
        if let Some(&person) = v.page.iter().find(|p| p.user == user) {
            let projected = project(
                raw,
                person,
                v.owner,
                v.limited,
                v.group.is_some_and(GroupProof::admin),
            );
            let v = self.members.view.as_mut().unwrap();
            if v.pending.contains(&user) {
                v.updates.insert(user, projected);
            } else if v.resolved.contains_key(&user) {
                v.resolved.insert(user, projected);
            }
        }
    }
    pub(super) fn observe_roster_mutation(&mut self, chat: i64) {
        if self
            .members
            .view
            .as_ref()
            .is_some_and(|v| v.stage != Stage::Failed && v.chat == chat)
        {
            self.member_unavailable(
                "Telegram reported a membership change. Refresh the member list.",
            );
        }
    }
    pub(super) fn tick_members(&mut self, now: Instant) {
        if self
            .members
            .view
            .as_ref()
            .is_some_and(|v| !matches!(v.stage, Stage::Shown | Stage::Failed) && now >= v.deadline)
        {
            self.member_unavailable(
                "Telegram did not return the member page in time. Refresh to try again.",
            );
        }
    }
}
