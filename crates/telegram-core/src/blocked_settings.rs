use super::{E, Operation as SettingsOperation, Request, State, TIMEOUT, error, kind};
use crate::{
    Event,
    blocked::{BlockedCommand as C, BlockedEvent as B, Identity, Outcome, PeerKind, Sender},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

const PAGE: usize = 24;
pub(in crate::state) const SCAN_PAGE: usize = 100;
const MAX_SCAN: usize = 1000;
// Bounding rounds also handles a server returning unusually short pages.
const MAX_SCAN_PAGES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) enum Operation {
    Page(u64, u64, usize),
    Resolve(u64, Purpose, Sender),
    Scan(u64, u64, Step, usize),
    Write(u64, u64),
}
impl Operation {
    pub(super) fn generation(self) -> u64 {
        match self {
            Self::Page(g, ..) | Self::Resolve(g, ..) | Self::Scan(g, ..) | Self::Write(g, ..) => g,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) enum Purpose {
    Directory(u64),
    Review(u64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) enum Step {
    Preflight,
    Review,
    Write,
    VerifyFirst,
    VerifySecond,
}
#[derive(Default)]
pub(super) struct Blocked {
    serial: u64,
    revision: u64,
    directory: Option<Directory>,
    change: Option<Change>,
}
struct Directory {
    epoch: u64,
    keys: Vec<Sender>,
    rows: HashMap<Sender, Identity>,
    pending: HashSet<Sender>,
    total: Option<usize>,
    loading: bool,
    more: bool,
    stale: bool,
    truncated: bool,
    error: Option<String>,
    deadline: Instant,
}
struct Change {
    serial: u64,
    revision: u64,
    reviewed: Identity,
    step: Step,
    scan: Scan,
    first_verified: Option<Vec<Sender>>,
    deadline: Instant,
}
#[derive(Default)]
pub(in crate::state) struct Scan {
    pub(in crate::state) keys: Vec<Sender>,
    pub(in crate::state) seen: HashSet<Sender>,
    total: Option<usize>,
    pages: usize,
}
pub(in crate::state) enum ScanProgress {
    More(usize),
    Complete,
}
impl Scan {
    /// Both block and unblock require the same complete, stable native
    /// roster, including the terminal page and strict identity/count bounds.
    pub(in crate::state) fn ingest(&mut self, offset: usize, v: &Value) -> Option<ScanProgress> {
        if self.keys.len() != offset {
            return None;
        }
        let (total, keys) = page(v, SCAN_PAGE)?;
        self.pages += 1;
        // TDLib can report total_count=0 for the terminal empty response at
        // the already established end of a contacts.blocked slice.
        let terminal_zero = keys.is_empty() && total == 0 && self.total == Some(offset);
        if total > MAX_SCAN
            || self.pages > MAX_SCAN_PAGES
            || (!terminal_zero && self.total.is_some_and(|n| n != total))
            || (!terminal_zero && offset + keys.len() > total)
            || keys.iter().any(|k| self.seen.contains(k))
            || (keys.is_empty() && !terminal_zero && offset != total)
        {
            return None;
        }
        self.total = Some(total);
        if keys.is_empty() {
            Some(ScanProgress::Complete)
        } else {
            self.seen.extend(keys.iter().copied());
            self.keys.extend(keys);
            Some(ScanProgress::More(self.keys.len()))
        }
    }
}
impl Blocked {
    pub(super) fn busy(&self) -> bool {
        self.change.is_some()
    }
}
impl Directory {
    fn new(epoch: u64) -> Self {
        Self {
            epoch,
            keys: vec![],
            rows: HashMap::new(),
            pending: HashSet::new(),
            total: None,
            loading: true,
            more: false,
            stale: false,
            truncated: false,
            error: None,
            deadline: Instant::now() + TIMEOUT,
        }
    }
}
fn id(v: &Value, signed: bool) -> Option<i64> {
    v.as_i64()
        .filter(|n| n.unsigned_abs() < (1u64 << 53) && (if signed { *n != 0 } else { *n > 0 }))
}
fn sender(v: &Value) -> Option<Sender> {
    match kind(v) {
        "messageSenderUser" => Some(Sender::User(id(&v["user_id"], false)?)),
        "messageSenderChat" => Some(Sender::Chat(id(&v["chat_id"], true)?)),
        _ => None,
    }
}
pub(in crate::state) fn wire(s: Sender) -> Value {
    match s {
        Sender::User(user_id) => json!({"@type":"messageSenderUser","user_id":user_id}),
        Sender::Chat(chat_id) => json!({"@type":"messageSenderChat","chat_id":chat_id}),
    }
}
pub(in crate::state) fn main_list() -> Value {
    json!({"@type":"blockListMain"})
}
fn page(v: &Value, limit: usize) -> Option<(usize, Vec<Sender>)> {
    if kind(v) != "messageSenders" {
        return None;
    }
    let total = usize::try_from(v["total_count"].as_i64()?).ok()?;
    let rows = v["senders"].as_array()?;
    if rows.len() > limit {
        return None;
    }
    let mut seen = HashSet::new();
    let mut keys = Vec::with_capacity(rows.len());
    for raw in rows {
        let key = sender(raw)?;
        if !seen.insert(key) {
            return None;
        }
        keys.push(key);
    }
    Some((total, keys))
}
fn clean(s: &Value) -> String {
    s.as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(160)
        .collect::<String>()
        .trim()
        .to_owned()
}
pub(in crate::state) fn project(s: Sender, v: &Value) -> Option<Identity> {
    match s {
        Sender::User(uid) => {
            if kind(v) != "user" || id(&v["id"], false) != Some(uid) || v["have_access"] != true {
                return None;
            }
            let peer = match kind(&v["type"]) {
                "userTypeRegular" => PeerKind::Person,
                "userTypeBot" => PeerKind::Bot,
                _ => return None,
            };
            let username = v["usernames"]["active_usernames"]
                .as_array()
                .and_then(|names| names.first())
                .and_then(Value::as_str)
                .filter(|u| {
                    !u.is_empty()
                        && u.len() <= 64
                        && u.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .map(str::to_owned);
            let name = [clean(&v["first_name"]), clean(&v["last_name"])]
                .into_iter()
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let name = if name.is_empty() {
                username.clone()?
            } else {
                name
            };
            Some(Identity {
                sender: s,
                name,
                username,
                kind: peer,
                supergroup_id: None,
            })
        }
        Sender::Chat(cid) => {
            if kind(v) != "chat"
                || id(&v["id"], true) != Some(cid)
                || kind(&v["type"]) != "chatTypeSupergroup"
            {
                return None;
            }
            let group = id(&v["type"]["supergroup_id"], false)?;
            let peer = if v["type"]["is_channel"].as_bool()? {
                PeerKind::Channel
            } else {
                PeerKind::Group
            };
            let name = clean(&v["title"]);
            if name.is_empty() {
                return None;
            }
            Some(Identity {
                sender: s,
                name,
                username: None,
                kind: peer,
                supergroup_id: Some(group),
            })
        }
    }
}
fn ambiguous(row: &Identity, mut known: impl Iterator<Item = Identity>) -> bool {
    known.any(|other| {
        other.sender != row.sender
            && match (&row.username, &other.username) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, None) => {
                    other.kind == row.kind && other.name.to_lowercase() == row.name.to_lowercase()
                }
                _ => false,
            }
    })
}

fn response_error(v: &Value, message: &str) -> String {
    if kind(v) == "error" {
        error(v)
    } else {
        message.into()
    }
}

impl State {
    fn blocked_for(&mut self) -> &mut Blocked {
        &mut self
            .settings
            .workspace
            .as_mut()
            .expect("settings scope")
            .blocked
    }
    fn blocked_event(&mut self, g: u64, event: B) {
        self.events.push_back(Event::Settings(E::Blocked {
            generation: g,
            event,
        }));
    }
    fn publish_blocked(&mut self, g: u64) {
        let b = self.blocked_for();
        let Some(d) = b.directory.as_ref() else {
            return;
        };
        let rows: Vec<_> = d
            .keys
            .iter()
            .filter_map(|key| d.rows.get(key).cloned())
            .collect();
        let unavailable = d.keys.len().saturating_sub(rows.len() + d.pending.len());
        let event = B::Page {
            revision: b.revision,
            rows,
            loading: d.loading,
            more: d.more,
            unavailable,
            stale: d.stale,
            truncated: d.truncated,
            error: d.error.clone(),
        };
        self.blocked_event(g, event);
    }
    fn stale_blocked(&mut self, g: u64, reason: impl Into<String>) {
        let b = self.blocked_for();
        b.revision += 1;
        if let Some(d) = b.directory.as_mut() {
            d.loading = false;
            d.pending.clear();
            d.stale = true;
            d.more = false;
            d.error = Some(reason.into());
        }
        self.publish_blocked(g);
    }
    /// A contextual write may settle while the retained Settings tab is open.
    /// Its previous read is no longer a trustworthy current roster; neither
    /// insert nor remove a local row based on a mutation acknowledgement.
    pub(in crate::state) fn invalidate_blocked_directory_after_context_change(&mut self) {
        let g = self.settings.generation;
        if self.settings_active(g)
            && self
                .settings
                .workspace
                .as_ref()
                .is_some_and(|w| w.blocked.directory.is_some() && !w.blocked.busy())
        {
            self.remove_blocked_requests(g, true);
            self.stale_blocked(
                g,
                "The main block list may have changed. Refresh to check the current list.",
            );
        }
    }
    fn remove_blocked_requests(&mut self, g: u64, only_reads: bool) {
        let tags: HashSet<_> = self
            .pending
            .iter()
            .filter_map(|(tag, r)| match r {
                Request::Settings(SettingsOperation::Blocked(op))
                    if op.generation() == g
                        && (!only_reads || !matches!(op, Operation::Write(..))) =>
                {
                    Some(*tag)
                }
                _ => None,
            })
            .collect();
        self.requests.retain(|r| {
            r["@extra"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .is_none_or(|tag| !tags.contains(&tag))
        });
        self.pending.retain(|tag, _| !tags.contains(tag));
    }
    fn cancel_unsent_write(&mut self, g: u64, serial: u64) -> bool {
        let tag=self.pending.iter().find_map(|(tag,r)|matches!(r,Request::Settings(SettingsOperation::Blocked(Operation::Write(n,s)))if (*n,*s)==(g,serial)).then_some(*tag));
        let Some(tag) = tag else { return false };
        let label = tag.to_string();
        let Some(i) = self
            .requests
            .iter()
            .position(|r| r["@extra"].as_str() == Some(&label))
        else {
            return false;
        };
        self.requests.remove(i);
        self.pending.remove(&tag);
        true
    }
    /// An explicit Settings dismissal can revoke only a preflight or an
    /// exact still-queued write. Once dispatched, the original review must
    /// retain ownership of its server-list verification.
    pub(super) fn cancel_blocked_before_leave(&mut self, g: u64) -> bool {
        let Some((step, serial)) = self
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.blocked.change.as_ref())
            .map(|c| (c.step, c.serial))
        else {
            return true;
        };
        if matches!(step, Step::Preflight | Step::Review)
            || (step == Step::Write && self.cancel_unsent_write(g, serial))
        {
            self.finish_blocked(
                g,
                Outcome::Rejected(
                    "The review ended before submission. No unblock was requested.".into(),
                ),
                None,
            );
            true
        } else {
            false
        }
    }
    pub(in crate::state) fn finish_blocked_session(&mut self) {
        let g = self.settings.generation;
        if !self.cancel_blocked_before_leave(g) {
            self.finish_blocked(g, Outcome::Unverified(
                "The session ended before Telegram confirmed the current block list. Check it again after signing in.".into()), None);
        }
        self.remove_blocked_requests(g, false);
    }
    fn blocked_get_page(&mut self, op: Operation, offset: usize, limit: usize) {
        self.request(Request::Settings(SettingsOperation::Blocked(op)),json!({"@type":"getBlockedMessageSenders","block_list":main_list(),"offset":offset,"limit":limit}));
    }
    fn blocked_resolve(&mut self, g: u64, purpose: Purpose, key: Sender) {
        let request = match key {
            Sender::User(user_id) => json!({"@type":"getUser","user_id":user_id}),
            Sender::Chat(chat_id) => json!({"@type":"getChat","chat_id":chat_id}),
        };
        self.request(
            Request::Settings(SettingsOperation::Blocked(Operation::Resolve(
                g, purpose, key,
            ))),
            request,
        );
    }
    fn begin_blocked_browse(&mut self, g: u64) {
        self.remove_blocked_requests(g, true);
        let b = self.blocked_for();
        b.serial += 1;
        b.revision += 1;
        let epoch = b.serial;
        b.directory = Some(Directory::new(epoch));
        self.publish_blocked(g);
        self.blocked_get_page(Operation::Page(g, epoch, 0), 0, PAGE);
    }
    fn finish_blocked(&mut self, g: u64, outcome: Outcome, verified: Option<Vec<Sender>>) {
        let b = self.blocked_for();
        let Some(c) = b.change.take() else { return };
        self.remove_blocked_requests(g, false);
        self.blocked_event(
            g,
            B::Changed {
                revision: c.revision,
                sender: c.reviewed.sender,
                outcome: outcome.clone(),
            },
        );
        if let Some(keys) = verified {
            // Reuse the authoritative verified roster's first page rather than
            // displaying an optimistic remove or issuing another mutation.
            let b = self.blocked_for();
            b.serial += 1;
            b.revision += 1;
            let epoch = b.serial;
            let mut d = Directory::new(epoch);
            let total = keys.len();
            let page = keys.into_iter().take(PAGE).collect::<Vec<_>>();
            d.total = Some(total);
            d.more = page.len() < total;
            d.keys = page.clone();
            d.pending.extend(page.iter().copied());
            d.loading = !page.is_empty();
            b.directory = Some(d);
            self.publish_blocked(g);
            for key in page {
                self.blocked_resolve(g, Purpose::Directory(epoch), key);
            }
        } else {
            self.stale_blocked(g, "Refresh the main block list before another change.");
        }
    }
    fn start_scan(&mut self, g: u64, step: Step) {
        let c = self.blocked_for().change.as_mut().expect("change");
        c.step = step;
        c.scan = Scan::default();
        c.deadline = Instant::now() + TIMEOUT;
        let serial = c.serial;
        self.blocked_get_page(Operation::Scan(g, serial, step, 0), 0, SCAN_PAGE);
    }
    pub(super) fn blocked_command(&mut self, g: u64, cmd: C) {
        if !self.settings_active(g) {
            return;
        }
        let w = self.settings.workspace.as_ref().unwrap();
        if w.phase.is_some() || w.privacy.busy() || w.blocked.busy() || w.self_profile.busy() {
            return;
        }
        match cmd {
            C::Browse => self.begin_blocked_browse(g),
            C::More { revision } => {
                let b = self.blocked_for();
                let Some(d) = b.directory.as_mut().filter(|d| {
                    b.revision == revision
                        && !d.loading
                        && !d.stale
                        && d.more
                        && d.pending.is_empty()
                }) else {
                    return;
                };
                let offset = d.keys.len();
                let epoch = d.epoch;
                d.loading = true;
                d.deadline = Instant::now() + TIMEOUT;
                self.publish_blocked(g);
                self.blocked_get_page(Operation::Page(g, epoch, offset), offset, PAGE);
            }
            C::Unblock { revision, reviewed } => {
                if self.context_block_busy() {
                    return self.blocked_event(
                        g,
                        B::Changed {
                            revision,
                            sender: reviewed.sender,
                            outcome: Outcome::Rejected(
                                "Another block-list change is still awaiting confirmation.".into(),
                            ),
                        },
                    );
                }
                let b = self.blocked_for();
                let valid = b.directory.as_ref().is_some_and(|d| {
                    b.revision == revision
                        && !d.loading
                        && !d.stale
                        && !d.truncated
                        && d.rows.get(&reviewed.sender) == Some(&reviewed)
                        && !ambiguous(&reviewed, d.rows.values().cloned())
                });
                if !valid {
                    return self.blocked_event(g,B::Changed{revision,sender:reviewed.sender,outcome:Outcome::Rejected("The account could not be matched to your review. Refresh the list.".into())});
                }
                b.serial += 1;
                b.change = Some(Change {
                    serial: b.serial,
                    revision,
                    reviewed,
                    step: Step::Preflight,
                    scan: Scan::default(),
                    first_verified: None,
                    deadline: Instant::now() + TIMEOUT,
                });
                self.start_scan(g, Step::Preflight);
            }
        }
    }
    pub(super) fn blocked_reply(&mut self, op: Operation, v: &Value) {
        let g = op.generation();
        if !self.settings_active(g) || self.blocked_for().directory.is_none() {
            return;
        }
        match op {
            Operation::Page(_, epoch, offset) => {
                let b = self.blocked_for();
                let Some(d) = b.directory.as_mut().filter(|d| {
                    d.epoch == epoch && d.loading && d.pending.is_empty() && d.keys.len() == offset
                }) else {
                    return;
                };
                let Some((total, keys)) = page(v, PAGE) else {
                    return self.stale_blocked(
                        g,
                        response_error(v, "Telegram returned an unreadable block list."),
                    );
                };
                if d.total.is_some_and(|n| n != total)
                    || keys.iter().any(|k| d.keys.contains(k))
                    || offset + keys.len() > total
                    || (keys.is_empty() && offset != total)
                {
                    return self.stale_blocked(g,"The block list changed during pagination. Refresh to see the current list.");
                }
                d.total = Some(total);
                if keys.is_empty() {
                    d.more = false;
                    d.loading = false;
                    b.revision += 1;
                    return self.publish_blocked(g);
                }
                if offset + keys.len() > MAX_SCAN {
                    d.truncated = true;
                    d.more = false;
                    d.loading = false;
                    return self.publish_blocked(g);
                }
                d.keys.extend(keys.iter().copied());
                d.pending.extend(keys.iter().copied());
                d.truncated = total > MAX_SCAN;
                d.more = d.keys.len() < total && d.keys.len() < MAX_SCAN;
                d.deadline = Instant::now() + TIMEOUT;
                for key in keys {
                    self.blocked_resolve(g, Purpose::Directory(epoch), key);
                }
            }
            Operation::Resolve(_, Purpose::Directory(epoch), key) => {
                let b = self.blocked_for();
                let Some(d) = b
                    .directory
                    .as_mut()
                    .filter(|d| d.epoch == epoch && d.loading)
                else {
                    return;
                };
                if !d.pending.remove(&key) {
                    return;
                }
                if let Some(row) = project(key, v) {
                    d.rows.insert(key, row);
                }
                if d.pending.is_empty() {
                    d.loading = false;
                    b.revision += 1;
                    self.publish_blocked(g);
                }
            }
            Operation::Resolve(_, Purpose::Review(serial), key) => {
                let b = self.blocked_for();
                let Some(c) = b.change.as_mut().filter(|c| {
                    c.serial == serial && c.step == Step::Review && c.reviewed.sender == key
                }) else {
                    return;
                };
                if project(key, v).as_ref() != Some(&c.reviewed) {
                    return self.finish_blocked(g,Outcome::Rejected("The account's identity changed or could not be rechecked. No unblock was requested.".into()),None);
                }
                c.step = Step::Write;
                c.deadline = Instant::now() + TIMEOUT;
                self.request(Request::Settings(SettingsOperation::Blocked(Operation::Write(g,serial))),json!({"@type":"setMessageSenderBlockList","sender_id":wire(key),"block_list":null}));
            }
            Operation::Scan(_, serial, step, offset) => {
                self.scan_blocked(g, serial, step, offset, v)
            }
            Operation::Write(_, serial) => {
                let b = self.blocked_for();
                if !b
                    .change
                    .as_ref()
                    .is_some_and(|c| c.serial == serial && c.step == Step::Write)
                {
                    return;
                }
                if kind(v) == "ok" {
                    // TDLib's Ok is local/optimistic; only server list reads
                    // after the request can establish the sender is absent.
                    self.start_scan(g, Step::VerifyFirst);
                } else {
                    self.finish_blocked(g,if kind(v)=="error"{Outcome::Rejected(error(v))}else{Outcome::Unverified("Telegram did not acknowledge the request. Refresh to check the current list.".into())},None);
                }
            }
        }
    }
    fn scan_blocked(&mut self, g: u64, serial: u64, step: Step, offset: usize, v: &Value) {
        let c = self.blocked_for().change.as_mut();
        let Some(c) =
            c.filter(|c| c.serial == serial && c.step == step && c.scan.keys.len() == offset)
        else {
            return;
        };
        let invalid = || {
            if step == Step::Preflight {
                Outcome::Rejected("The current block list could not be checked completely. No unblock was requested.".into())
            } else {
                Outcome::Unverified("Telegram accepted the request, but removal could not be verified from a stable server list. Refresh to check.".into())
            }
        };
        let scan = &mut c.scan;
        match scan.ingest(offset, v) {
            None => return self.finish_blocked(g, invalid(), None),
            Some(ScanProgress::More(next)) => {
                self.blocked_get_page(Operation::Scan(g, serial, step, next), next, SCAN_PAGE);
                return;
            }
            Some(ScanProgress::Complete) => {}
        }
        let present = scan.seen.contains(&c.reviewed.sender);
        match step {
            Step::Preflight => {
                if !present {
                    return self.finish_blocked(g,Outcome::Rejected("This account is no longer on the main block list. No unblock was requested.".into()),None);
                }
                let key = c.reviewed.sender;
                c.step = Step::Review;
                c.deadline = Instant::now() + TIMEOUT;
                self.blocked_resolve(g, Purpose::Review(serial), key);
            }
            Step::VerifyFirst => {
                if present {
                    return self.finish_blocked(g,Outcome::Unverified("Telegram acknowledged the request, but this account is still on the server block list. Refresh to check.".into()),None);
                }
                c.first_verified = Some(std::mem::take(&mut scan.keys));
                self.start_scan(g, Step::VerifySecond);
            }
            Step::VerifySecond => {
                if present || c.first_verified.as_ref() != Some(&scan.keys) {
                    return self.finish_blocked(g, invalid(), None);
                }
                let keys = std::mem::take(&mut scan.keys);
                self.finish_blocked(g, Outcome::Verified, Some(keys));
            }
            _ => {}
        }
    }
    /// Live local updates may invalidate a review, but can never prove server removal.
    fn blocked_identity_changed(&mut self, g: u64, key: Sender) {
        let b = self.blocked_for();
        let change = b
            .change
            .as_ref()
            .filter(|c| c.reviewed.sender == key)
            .map(|c| (c.step, c.serial));
        if let Some((step, serial)) = change {
            if matches!(step, Step::Preflight | Step::Review)
                || (step == Step::Write && self.cancel_unsent_write(g, serial))
            {
                return self.finish_blocked(
                    g,
                    Outcome::Rejected(
                        "The reviewed account changed. No unblock was requested.".into(),
                    ),
                    None,
                );
            }
            return;
        }
        // Do not let another row change retarget a pending exact operation.
        if self.blocked_for().change.is_some() {
            return;
        }
        if self
            .blocked_for()
            .directory
            .as_ref()
            .is_some_and(|d| d.keys.contains(&key) && !d.stale && !d.loading)
        {
            self.stale_blocked(
                g,
                "The block list or an account changed. Refresh to review the current list.",
            );
        }
    }
    pub(super) fn blocked_user_update(&mut self, v: &Value) {
        let g = self.settings.generation;
        if !self.settings_active(g) || self.blocked_for().directory.is_none() {
            return;
        }
        let Some(uid) = id(&v["id"], false) else {
            return;
        };
        let key = Sender::User(uid);
        let b = self.blocked_for();
        let old = b
            .change
            .as_ref()
            .filter(|c| c.reviewed.sender == key)
            .map(|c| c.reviewed.clone())
            .or_else(|| b.directory.as_ref()?.rows.get(&key).cloned());
        if old.is_some() && project(key, v) != old {
            self.blocked_identity_changed(g, key);
        }
    }
    pub(super) fn blocked_chat_update(&mut self, v: &Value) {
        let g = self.settings.generation;
        if !self.settings_active(g) || self.blocked_for().directory.is_none() {
            return;
        }
        let Some(cid) = id(&v["id"], true) else {
            return;
        };
        let key = Sender::Chat(cid);
        let b = self.blocked_for();
        let old = b
            .change
            .as_ref()
            .filter(|c| c.reviewed.sender == key)
            .map(|c| c.reviewed.clone())
            .or_else(|| b.directory.as_ref()?.rows.get(&key).cloned());
        if old.is_some() && project(key, v) != old {
            self.blocked_identity_changed(g, key);
        }
    }
    pub(super) fn blocked_group_update(&mut self, v: &Value) {
        let g = self.settings.generation;
        if !self.settings_active(g) || self.blocked_for().directory.is_none() {
            return;
        }
        let Some(group) = id(&v["id"], false) else {
            return;
        };
        let Some(channel) = v["is_channel"].as_bool() else {
            return;
        };
        let peer = if channel {
            PeerKind::Channel
        } else {
            PeerKind::Group
        };
        let b = self.blocked_for();
        let key = b
            .change
            .as_ref()
            .map(|c| &c.reviewed)
            .filter(|r| r.supergroup_id == Some(group) && r.kind != peer)
            .map(|r| r.sender)
            .or_else(|| {
                b.directory
                    .as_ref()?
                    .rows
                    .values()
                    .find(|r| r.supergroup_id == Some(group) && r.kind != peer)
                    .map(|r| r.sender)
            });
        if let Some(key) = key {
            self.blocked_identity_changed(g, key);
        }
    }
    pub(super) fn blocked_title_update(&mut self, cid: i64, title: &Value) {
        let g = self.settings.generation;
        if !self.settings_active(g) || self.blocked_for().directory.is_none() {
            return;
        }
        let key = Sender::Chat(cid);
        let b = self.blocked_for();
        let old = b
            .change
            .as_ref()
            .filter(|c| c.reviewed.sender == key)
            .map(|c| &c.reviewed)
            .or_else(|| b.directory.as_ref()?.rows.get(&key));
        if old.is_some_and(|r| r.name != clean(title)) {
            self.blocked_identity_changed(g, key);
        }
    }
    pub(super) fn blocked_list_update(&mut self, cid: i64, is_main: bool) {
        if is_main {
            return;
        }
        let g = self.settings.generation;
        if !self.settings_active(g) || self.blocked_for().directory.is_none() {
            return;
        }
        let key = self
            .access
            .private_user(cid)
            .map(Sender::User)
            .unwrap_or(Sender::Chat(cid));
        let b = self.blocked_for();
        if let Some((step, serial)) = b
            .change
            .as_ref()
            .filter(|c| {
                c.reviewed.sender != key
                    && (c.scan.seen.contains(&key)
                        || b.directory.as_ref().is_some_and(|d| d.keys.contains(&key)))
            })
            .map(|c| (c.step, c.serial))
        {
            if matches!(step, Step::Preflight | Step::Review)
                || (step == Step::Write && self.cancel_unsent_write(g, serial))
            {
                return self.finish_blocked(
                    g,
                    Outcome::Rejected(
                        "The block list changed during review. No unblock was requested.".into(),
                    ),
                    None,
                );
            }
            return self.finish_blocked(
                g,
                Outcome::Unverified(
                    "The server block list changed during verification. Refresh to check.".into(),
                ),
                None,
            );
        }
        self.blocked_identity_changed(g, key);
    }
    pub(super) fn tick_blocked(&mut self, g: u64, now: Instant) {
        if !self.settings_active(g) {
            return;
        }
        let b = self.blocked_for();
        if let Some(c) = b.change.as_ref().filter(|c| now >= c.deadline) {
            let step = c.step;
            let serial = c.serial;
            let unsent = matches!(step, Step::Preflight | Step::Review)
                || (step == Step::Write && self.cancel_unsent_write(g, serial));
            let outcome = if unsent {
                Outcome::Rejected(
                    "The account could not be rechecked in time. No unblock was requested.".into(),
                )
            } else {
                Outcome::Unverified("Telegram did not confirm the current server block list. Refresh to check; no request was retried.".into())
            };
            return self.finish_blocked(g, outcome, None);
        }
        if self
            .blocked_for()
            .directory
            .as_ref()
            .is_some_and(|d| d.loading && now >= d.deadline)
        {
            self.remove_blocked_requests(g, true);
            self.stale_blocked(
                g,
                "Telegram did not return the complete block-list page. Refresh to try again.",
            );
        }
    }
}
