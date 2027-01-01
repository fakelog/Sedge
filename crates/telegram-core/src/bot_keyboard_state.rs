//! Narrow, ordinary private bot callback path. Actor-only base64 bytes, fresh
//! native preflight before review AND after confirmation, exact wire ownership.
use super::{Request, State, kind};
use crate::{
    Event, Message,
    bot_keyboard::{
        Button, Command as C, Event as E, Keyboard, Outcome, Permit, Settlement, Target,
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use zeroize::Zeroize;

const MAX_ROWS: usize = 16;
const MAX_COLUMNS: usize = 8;
const MAX_BUTTONS: usize = 64;
const MAX_UNCERTAIN: usize = 1024;

#[derive(Clone, PartialEq, Eq)]
struct Data(String);
impl Drop for Data {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
#[derive(Clone, PartialEq, Eq)]
struct NativeButton {
    label: String,
    data: Option<Data>,
}
type Rows = Vec<Vec<NativeButton>>;

fn safe_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= max
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
fn callback_data(s: &str) -> Option<Data> {
    // Signed JSON bytes use canonical padded base64, not UTF-8 text. Enforce
    // Telegram's ordinary 1..64-byte button payload bound without decoding or
    // re-encoding opaque bytes. Reject malformed padding and nonzero pad bits.
    let n = s.len();
    if n == 0 || n > 88 || n % 4 != 0 {
        return None;
    }
    let digits = s.trim_end_matches('=');
    let pad = n - digits.len();
    let sextet = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    if pad > 2
        || digits.is_empty()
        || !(1..=64).contains(&(n / 4 * 3 - pad))
        || !digits.bytes().all(|c| sextet(c).is_some())
    {
        return None;
    }
    let last = sextet(*digits.as_bytes().last()?)?;
    if (pad == 1 && last & 3 != 0) || (pad == 2 && last & 15 != 0) {
        return None;
    }
    Some(Data(s.to_owned()))
}
fn markup(v: &Value) -> Option<Rows> {
    if kind(v) != "replyMarkupInlineKeyboard" {
        return None;
    }
    let rows = v["rows"].as_array()?;
    if rows.is_empty() || rows.len() > MAX_ROWS {
        return None;
    }
    let mut count = 0;
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let cols = row.as_array()?;
        if cols.is_empty() || cols.len() > MAX_COLUMNS {
            return None;
        }
        count += cols.len();
        if count > MAX_BUTTONS {
            return None;
        }
        let mut buttons = Vec::with_capacity(cols.len());
        for b in cols {
            if kind(b) != "inlineKeyboardButton" {
                return None;
            }
            let label = b["text"].as_str()?.to_owned();
            if !safe_text(&label, 128) {
                return None;
            }
            let data = if kind(&b["type"]) == "inlineKeyboardButtonTypeCallback" {
                b["type"]["data"].as_str().and_then(callback_data)
            } else {
                None
            };
            buttons.push(NativeButton { label, data });
        }
        result.push(buttons);
    }
    Some(result)
}
fn hash_content(v: &Value) -> Option<[u8; 32]> {
    let encoded = serde_json::to_vec(v).ok()?;
    if encoded.len() > 65536 {
        return None;
    }
    ring::digest::digest(&ring::digest::SHA256, &encoded)
        .as_ref()
        .try_into()
        .ok()
}
fn content_stamp(v: &Value) -> Option<[u8; 32]> {
    // Text/caption are exact native formatted objects; attachment identity is
    // a native file ID, not mutable local download fields or a file path.
    let k = ordinary_content(v)?;
    if k == "messageText" {
        let text = &v["text"];
        if kind(text) != "formattedText"
            || text["text"].as_str()?.len() > 16384
            || text["entities"].as_array()?.len() > 1024
        {
            return None;
        }
        return hash_content(text);
    }
    let (field, native) = match k {
        "messagePhoto" => ("photo", "photo"),
        "messageVideo" => ("video", "video"),
        "messageDocument" => ("document", "document"),
        "messageAudio" => ("audio", "audio"),
        "messageAnimation" => ("animation", "animation"),
        "messageSticker" => ("sticker", "sticker"),
        _ => return None,
    };
    let files = if k == "messagePhoto" {
        v[field]["sizes"]
            .as_array()?
            .iter()
            .map(|s| s["photo"]["id"].as_i64().filter(|i| *i > 0))
            .collect::<Option<Vec<_>>>()?
    } else {
        vec![v[field][native]["id"].as_i64().filter(|i| *i > 0)?]
    };
    if files.is_empty() || files.len() > 64 {
        return None;
    }
    let caption = &v["caption"];
    if !caption.is_null()
        && (kind(caption) != "formattedText"
            || caption["text"].as_str()?.len() > 16384
            || caption["entities"].as_array()?.len() > 1024)
    {
        return None;
    }
    hash_content(&json!({"files":files,"caption":caption}))
}
fn ordinary_content(v: &Value) -> Option<&'static str> {
    Some(match kind(v) {
        "messageText" => "messageText",
        "messagePhoto" => "messagePhoto",
        "messageVideo" => "messageVideo",
        "messageDocument" => "messageDocument",
        "messageAudio" => "messageAudio",
        "messageAnimation" => "messageAnimation",
        "messageSticker" => "messageSticker",
        _ => return None,
    })
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) sender: i64,
    date: i64,
    edit: i64,
    content: &'static str,
    visible_content: [u8; 32],
    rows: Option<Rows>,
}
impl Source {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        if kind(v) != "message"
            || !crate::read_receipts::server_message_id(v["id"].as_i64()?)
            || v["is_outgoing"] != false
            || v["is_channel_post"] != false
            || !v.get("topic_id").is_some_and(Value::is_null)
            || !v.get("sending_state").is_some_and(Value::is_null)
            || !v.get("scheduling_state").is_some_and(Value::is_null)
            || !v.get("forward_info").is_some_and(Value::is_null)
            || !v["import_info"].is_null()
            || !v["guest_bot_caller_id"].is_null()
            || v["via_bot_user_id"].as_i64() != Some(0)
            || v["sender_business_bot_user_id"].as_i64() != Some(0)
            || v["paid_message_star_count"].as_i64() != Some(0)
            || v["is_paid_star_suggested_post"] != false
            || v["is_paid_gram_suggested_post"] != false
            || v["media_album_id"]
                .as_str()
                .and_then(|n| n.parse::<i64>().ok())
                .or_else(|| v["media_album_id"].as_i64())
                != Some(0)
            || !crate::media::ordinary_media_lifetime(v)
            || crate::media::unavailable_message_reason(v).is_some()
            || !v.get("restriction_info").is_some_and(Value::is_null)
            || v["auto_delete_in"].as_f64() != Some(0.0)
            || v["can_be_saved"] != true
            || kind(&v["sender_id"]) != "messageSenderUser"
        {
            return None;
        }
        Some(Self {
            sender: v["sender_id"]["user_id"]
                .as_i64()
                .filter(|n| (1..(1i64 << 53)).contains(n))?,
            date: v["date"]
                .as_i64()
                .filter(|n| (1..=i64::from(i32::MAX)).contains(n))?,
            edit: v["edit_date"]
                .as_i64()
                .filter(|n| (0..=i64::from(i32::MAX)).contains(n))?,
            content: ordinary_content(&v["content"])?,
            visible_content: content_stamp(&v["content"])?,
            rows: markup(&v["reply_markup"]),
        })
    }
    fn button(&self, target: Target) -> Option<&NativeButton> {
        self.rows
            .as_ref()?
            .get(usize::from(target.row))?
            .get(usize::from(target.column))
    }
    fn projection(&self, revision: u64) -> Option<Keyboard> {
        Some(Keyboard {
            revision,
            uncertain: false,
            rows: self
                .rows
                .as_ref()?
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|b| Button {
                            label: b.label.clone(),
                            callback: b.data.is_some(),
                        })
                        .collect()
                })
                .collect(),
        })
    }
    fn edited(&mut self, date: &Value, markup_value: &Value) -> bool {
        let Some(date) = date
            .as_i64()
            .filter(|n| (self.edit..=i64::from(i32::MAX)).contains(n))
        else {
            return false;
        };
        self.edit = date;
        self.rows = markup(markup_value);
        true
    }
    fn content_changed(&mut self, content: &Value) -> bool {
        let Some(k) = ordinary_content(content) else {
            return false;
        };
        let Some(stamp) = content_stamp(content) else {
            return false;
        };
        self.content = k;
        self.visible_content = stamp;
        true
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Scope {
    target: Target,
    view: u64,
    own: i64,
    source: Source,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Chat,
    User,
    Message,
    Callback,
}
impl Step {
    fn method(self) -> &'static str {
        match self {
            Self::Chat => "getChat",
            Self::User => "getUser",
            Self::Message => "getMessage",
            Self::Callback => "getCallbackQueryAnswer",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    generation: u64,
    step: Step,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Checking,
    Review,
    Confirmed,
    Answered,
}
struct Active {
    scope: Scope,
    generation: u64,
    permit: Permit,
    bot: Option<String>,
    phase: Phase,
    step: Option<Step>,
    dispatched: bool,
    deadline: Instant,
}
struct Wire {
    target: Target,
    generation: u64,
    view: u64,
    own: i64,
    deadline: Instant,
}
#[derive(Default)]
pub(super) struct BotAction {
    revision: u64,
    latest: u64,
    active: Option<Active>,
    wire: Option<Wire>,
    uncertain: HashSet<(i64, i64)>,
    saturated: bool,
    projection_peer: Option<i64>,
}
impl BotAction {
    pub(super) fn callback_busy(&self) -> bool {
        self.active.is_some() || self.wire.is_some()
    }
    pub(super) fn switch_busy(&self) -> bool {
        self.active.is_some() || self.wire.is_some() || self.saturated || !self.uncertain.is_empty()
    }
}
impl State {
    /// Only while a real review owns this foreground modal, not after a user
    /// closes it while a native callback is still settling.
    pub(super) fn bot_action_active(&self) -> bool {
        self.bot_action.active.is_some()
    }
    fn bot_view(&self, chat: i64) -> Option<(i64, i64)> {
        if !self.ready_for_actions()
            || self.view.chat != chat
            || self.view.anchored
            || self.view.fetching
            || !self.bot_native_view_open(chat)
            || self.settings.export_scope_blocked()
            || self.contacts.export_scope_blocked()
            || self.search.export_scope_blocked()
            || self.person_info_open()
            || self.group_info_open()
            || self.read_date_active()
            || self.text_edit.busy(chat)
            || self.contact_management_busy()
            || self.context_block_busy()
            || self.voice_record.active_work()
            || self.video_upload.active_work()
            || self.album_upload.active_work()
            || self.stickers.active_work()
            || self.jobs.active_transfers()
            || self.forwarding.export_scope_blocked()
            || self.reactions.export_scope_blocked()
            || self.text_delivery.export_scope_blocked()
            || self.schedule_edit_native_write_pending()
            || self.advanced_text_busy(chat)
            || self.poll_creation.export_scope_blocked()
            || self.polls.blocks_typing(chat)
            || self.receipt_organization_blocked(chat)
        {
            return None;
        }
        let own = self.native_visibility_identity()?;
        let bot = self.access.callback_peer(chat)?;
        (own != bot).then_some((own, bot))
    }
    fn bot_scope(&self, t: Target) -> Option<Scope> {
        let (own, bot) = self.bot_view(t.chat_id)?;
        if self.bot_action.saturated
            || self
                .bot_action
                .uncertain
                .contains(&(t.chat_id, t.message_id))
        {
            return None;
        }
        let row = self.view.rows.get(&t.message_id)?;
        if row.chat_id != t.chat_id
            || row.outgoing
            || row.album.is_some()
            || !row.bot_keyboard.as_ref()?.button(t)?.callback
        {
            return None;
        }
        let context = self.view.contexts.get(&t.message_id)?;
        if context.ephemeral || !context.ordinary_media_lifetime || !context.can_save {
            return None;
        }
        let source = context.bot_source.as_ref()?;
        if source.sender != bot || source.button(t)?.data.is_none() {
            return None;
        }
        Some(Scope {
            target: t,
            view: self.view.generation,
            own,
            source: source.clone(),
        })
    }
    fn bot_projection_peer(&self) -> Option<i64> {
        (!self.view.anchored
            && self.ready_for_actions()
            && self.bot_native_view_open(self.view.chat)
            && self.native_visibility_identity().is_some())
        .then(|| self.access.callback_peer(self.view.chat))
        .flatten()
    }
    pub(super) fn project_bot_keyboard(&mut self, m: &mut Message) {
        m.bot_keyboard = None;
        if m.album.is_some() || self.bot_projection_peer().is_none() {
            return;
        }
        let Some(source) = self
            .view
            .contexts
            .get(&m.id)
            .and_then(|c| c.bot_source.as_ref())
        else {
            return;
        };
        if self.bot_projection_peer() != Some(source.sender) || m.chat_id != self.view.chat {
            return;
        }
        let Some(rev) = self.bot_action.revision.checked_add(1) else {
            return;
        };
        if let Some(mut keyboard) = source.projection(rev) {
            if self.bot_action.saturated || self.bot_action.uncertain.contains(&(m.chat_id, m.id)) {
                keyboard.uncertain = true;
                for b in keyboard.rows.iter_mut().flatten() {
                    b.callback = false;
                }
            }
            self.bot_action.revision = rev;
            m.bot_keyboard = Some(keyboard);
        }
    }
    fn refresh_bot_keyboard(&mut self, id: i64) {
        if let Some(mut row) = self.view.rows.remove(&id) {
            let before = row.bot_keyboard.clone();
            self.project_bot_keyboard(&mut row);
            if before != row.bot_keyboard {
                self.events.push_back(Event::Message(row.clone()));
            }
            self.view.rows.insert(id, row);
        }
    }
    pub(super) fn refresh_bot_access(&mut self) {
        let peer = self.bot_projection_peer();
        if self.bot_action.projection_peer == peer {
            return;
        }
        self.bot_action.projection_peer = peer;
        if !self.ready_for_actions() {
            for row in self.view.rows.values_mut() {
                row.bot_keyboard = None;
            }
            return;
        }
        let ids: Vec<_> = self.view.rows.keys().copied().collect();
        for id in ids {
            self.refresh_bot_keyboard(id);
        }
    }
    pub(super) fn bot_message_edit(&mut self, chat: i64, id: i64, raw: &Value) {
        if self.view.chat != chat {
            return;
        }
        self.bot_note_edit(id);
        if let Some(c) = self.view.contexts.get_mut(&id) {
            if c.bot_source
                .as_mut()
                .is_some_and(|s| !s.edited(&raw["edit_date"], &raw["reply_markup"]))
            {
                c.bot_source = None;
            }
        }
        self.refresh_bot_keyboard(id);
    }
    pub(super) fn bot_content_edit(&mut self, chat: i64, id: i64, raw: &Value) {
        if self.view.chat != chat {
            return;
        }
        self.bot_note_edit(id);
        if let Some(c) = self.view.contexts.get_mut(&id) {
            if c.bot_source
                .as_mut()
                .is_some_and(|s| !s.content_changed(raw))
            {
                c.bot_source = None;
            }
        }
        self.refresh_bot_keyboard(id);
    }
    fn bot_note_edit(&mut self, id: i64) {
        if self.view.fetching {
            if self.view.bot_edits.len() < 4096 {
                self.view.bot_edits.insert(id);
            } else {
                self.view.bot_edits_overflow = true;
            }
        }
    }
    fn bot_finished_event(&mut self, t: Target, generation: u64, outcome: Outcome) {
        self.events.push_back(Event::BotKeyboard(E::Finished {
            target: t,
            generation,
            outcome,
        }));
    }
    fn bot_settlement(&mut self, t: Target, generation: u64, settlement: Settlement) {
        self.events.push_back(Event::BotKeyboard(E::Settled {
            target: t,
            generation,
            settlement,
        }));
    }
    fn bot_stop(&mut self, visible: bool, outcome: Outcome) {
        let Some(a) = self.bot_action.active.take() else {
            return;
        };
        a.permit.revoke();
        self.take_queued_requests(
            |r| matches!(r, Request::BotKeyboard(op) if op.generation == a.generation),
        );
        self.pending.retain(|_,r|!matches!(r,Request::BotKeyboard(op) if op.generation==a.generation && op.step!=Step::Callback));
        self.events.retain(|e| !matches!(e, Event::BotKeyboard(E::Review { generation, .. } | E::Finished { generation, .. }) if *generation == a.generation));
        // A dropped review is not proof of a dropped wire owner. Only a
        // review which never handed off its callback can report NotDispatched.
        let wire = self
            .bot_action
            .wire
            .as_ref()
            .is_some_and(|w| w.generation == a.generation);
        let already_dispatched = a.phase == Phase::Answered
            || (a.phase == Phase::Confirmed && a.step == Some(Step::Callback) && a.dispatched);
        if !wire && !already_dispatched {
            self.bot_settlement(a.scope.target, a.generation, Settlement::NotDispatched);
        }
        if visible {
            self.bot_finished_event(a.scope.target, a.generation, outcome);
        }
    }
    pub(super) fn close_bot_action(&mut self) {
        self.bot_stop(false, Outcome::Changed);
    }
    pub(super) fn finish_bot_session(&mut self) {
        self.close_bot_action();
        self.bot_action.wire = None;
        self.bot_action.uncertain.clear();
        self.bot_action.saturated = false;
        self.bot_action.projection_peer = None;
    }
    pub(super) fn recheck_bot_action(&mut self) {
        let Some(a) = self.bot_action.active.as_ref() else {
            return;
        };
        let owner = self.bot_view(a.scope.target.chat_id);
        let visible = a.permit.allowed()
            && owner == Some((a.scope.own, a.scope.source.sender))
            && self.view.generation == a.scope.view;
        let submitted = self
            .bot_action
            .wire
            .as_ref()
            .is_some_and(|w| w.generation == a.generation);
        if !visible {
            self.close_bot_action();
        } else if !submitted
            && a.phase != Phase::Answered
            && self.bot_scope(a.scope.target).as_ref() != Some(&a.scope)
        {
            self.bot_stop(true, Outcome::Changed);
        }
    }
    fn request_bot_step(&mut self, step: Step) {
        let Some(a) = self.bot_action.active.as_mut() else {
            return;
        };
        let s = &a.scope;
        let t = s.target;
        let raw = match step {
            Step::Chat => json!({"@type":"getChat","chat_id":t.chat_id}),
            Step::User => json!({"@type":"getUser","user_id":s.source.sender}),
            Step::Message => {
                json!({"@type":"getMessage","chat_id":t.chat_id,"message_id":t.message_id})
            }
            Step::Callback => {
                let Some(data) = s.source.button(t).and_then(|b| b.data.as_ref()) else {
                    return;
                };
                json!({"@type":"getCallbackQueryAnswer","chat_id":t.chat_id,"message_id":t.message_id,
                    "payload":{"@type":"callbackQueryPayloadData","data":data.0}})
            }
        };
        a.step = Some(step);
        a.dispatched = false;
        let op = Operation {
            generation: a.generation,
            step,
        };
        self.request(Request::BotKeyboard(op), raw);
    }
    pub(super) fn bot_command(&mut self, c: C) {
        match c {
            C::Review {
                target,
                generation,
                permit,
            } => {
                if generation == 0 || generation <= self.bot_action.latest {
                    return;
                }
                self.bot_action.latest = generation;
                if self.bot_action.active.is_some()
                    || self.bot_action.wire.is_some()
                    || !permit.allowed()
                {
                    self.bot_finished_event(target, generation, Outcome::Changed);
                    return;
                }
                let Some(scope) = self.bot_scope(target) else {
                    self.bot_finished_event(target, generation, Outcome::Changed);
                    return;
                };
                self.invalidate_receipt_context();
                self.invalidate_content_context();
                self.stop_typing();
                self.revoke_organization_review();
                self.bot_action.active = Some(Active {
                    scope,
                    generation,
                    permit,
                    bot: None,
                    phase: Phase::Checking,
                    step: None,
                    dispatched: false,
                    deadline: Instant::now() + Duration::from_secs(30),
                });
                self.request_bot_step(Step::Chat);
            }
            C::Confirm { target, generation } => {
                self.recheck_bot_action();
                let Some(a) = self.bot_action.active.as_mut().filter(|a| {
                    a.scope.target == target
                        && a.generation == generation
                        && a.phase == Phase::Review
                        && a.step.is_none()
                        && a.permit.allowed()
                        && Instant::now() < a.deadline
                }) else {
                    return;
                };
                a.phase = Phase::Confirmed;
                a.deadline = Instant::now() + Duration::from_secs(30);
                self.request_bot_step(Step::Chat);
            }
            C::Dismiss { target, generation } => {
                if self
                    .bot_action
                    .active
                    .as_ref()
                    .is_some_and(|a| a.scope.target == target && a.generation == generation)
                {
                    self.close_bot_action();
                }
            }
        }
    }
    fn bot_name(raw: &Value) -> Option<String> {
        let first = raw["first_name"].as_str()?;
        let last = raw["last_name"].as_str()?;
        let name = format!("{first} {last}").trim().to_owned();
        if !safe_text(&name, 128) {
            return None;
        }
        let username = raw["usernames"]["active_usernames"]
            .as_array()
            .and_then(|names| {
                names.iter().filter_map(Value::as_str).find(|n| {
                    (1..=32).contains(&n.len())
                        && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                })
            });
        Some(match username {
            Some(handle) => format!("{name} (@{handle})"),
            None => name,
        })
    }
    fn mark_bot_uncertain(&mut self, t: Target) {
        if self.bot_action.uncertain.len() >= MAX_UNCERTAIN {
            self.bot_action.saturated = true;
            for id in self.view.rows.keys().copied().collect::<Vec<_>>() {
                self.refresh_bot_keyboard(id);
            }
        } else {
            self.bot_action.uncertain.insert((t.chat_id, t.message_id));
        }
        if self.view.chat == t.chat_id {
            self.refresh_bot_keyboard(t.message_id);
        }
    }
    pub(super) fn bot_reply(&mut self, op: Operation, raw: &Value) {
        let now = Instant::now();
        self.recheck_bot_action();
        if op.step == Step::Callback {
            if !self
                .bot_action
                .wire
                .as_ref()
                .is_some_and(|w| w.generation == op.generation)
            {
                return;
            }
            let w = self.bot_action.wire.take().unwrap();
            let outcome = if now < w.deadline && kind(raw) == "callbackQueryAnswer" {
                match (raw["text"].as_str(), raw["show_alert"].as_bool(), raw["url"].as_str()) {
                    (Some(text),Some(alert),Some(url)) if text.chars().count()<=4096 && url.len()<=4096 && (!text.is_empty() || !url.is_empty()) =>
                        Outcome::Answer { text: text.chars().map(|c| if (c.is_control() && !matches!(c,'\n'|'\t')) || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {'�'} else {c}).collect(), alert, link_omitted:!url.is_empty() },
                    _ => Outcome::Unverified,
                }
            } else {
                Outcome::Unverified
            };
            if outcome == Outcome::Unverified {
                self.mark_bot_uncertain(w.target);
                self.bot_settlement(w.target, w.generation, Settlement::Unverified);
            } else {
                self.bot_settlement(w.target, w.generation, Settlement::Answered);
            }
            if self.bot_action.active.as_ref().is_some_and(|a| {
                a.generation == w.generation
                    && a.scope.target == w.target
                    && a.scope.view == w.view
                    && a.scope.own == w.own
                    && a.permit.allowed()
            }) {
                let a = self.bot_action.active.as_mut().unwrap();
                a.phase = Phase::Answered;
                a.step = None;
                a.dispatched = false;
                a.deadline = now + Duration::from_secs(60);
                self.bot_finished_event(w.target, w.generation, outcome);
            }
            return;
        }
        let Some(a) =
            self.bot_action.active.as_ref().filter(|a| {
                a.generation == op.generation && a.step == Some(op.step) && a.dispatched
            })
        else {
            return;
        };
        if now >= a.deadline {
            self.bot_stop(true, Outcome::Changed);
            return;
        }
        let t = a.scope.target;
        match op.step {
            Step::Chat
                if self
                    .access
                    .callback_fresh_chat(t.chat_id, a.scope.source.sender, raw) =>
            {
                self.request_bot_step(Step::User)
            }
            Step::User if self.access.callback_fresh_bot(a.scope.source.sender, raw) => {
                let Some(bot) = Self::bot_name(raw) else {
                    self.bot_stop(true, Outcome::Changed);
                    return;
                };
                if a.bot.as_ref().is_some_and(|old| old != &bot) {
                    self.bot_stop(true, Outcome::Changed);
                    return;
                }
                self.bot_action.active.as_mut().unwrap().bot = Some(bot);
                self.request_bot_step(Step::Message);
            }
            Step::Message
                if raw["chat_id"].as_i64() == Some(t.chat_id)
                    && raw["id"].as_i64() == Some(t.message_id)
                    && Source::from_message(raw).as_ref() == Some(&a.scope.source) =>
            {
                if a.phase == Phase::Confirmed {
                    self.request_bot_step(Step::Callback);
                } else if a.phase == Phase::Checking {
                    let bot = a.bot.clone().unwrap();
                    let label = a.scope.source.button(t).unwrap().label.clone();
                    let a = self.bot_action.active.as_mut().unwrap();
                    a.phase = Phase::Review;
                    a.step = None;
                    a.dispatched = false;
                    a.deadline = now + Duration::from_secs(120);
                    self.events.push_back(Event::BotKeyboard(E::Review {
                        target: t,
                        generation: op.generation,
                        bot,
                        label,
                    }));
                } else {
                    self.bot_stop(true, Outcome::Changed);
                }
            }
            _ => self.bot_stop(true, Outcome::Changed),
        }
    }
    pub(super) fn allow_bot_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return kind(raw) != "getCallbackQueryAnswer";
        };
        let Some(Request::BotKeyboard(op)) = self.pending.get(&tag) else {
            return kind(raw) != "getCallbackQueryAnswer";
        };
        let op = *op;
        self.recheck_bot_action();
        let valid = self.bot_action.active.as_ref().is_some_and(|a| {
            let t = a.scope.target;
            if a.generation != op.generation
                || a.step != Some(op.step)
                || a.dispatched
                || now >= a.deadline
                || !a.permit.allowed()
                || kind(raw) != op.step.method()
            {
                return false;
            }
            match op.step {
                Step::Chat => raw["chat_id"].as_i64() == Some(t.chat_id),
                Step::User => raw["user_id"].as_i64() == Some(a.scope.source.sender),
                Step::Message | Step::Callback => {
                    raw["chat_id"].as_i64() == Some(t.chat_id)
                        && raw["message_id"].as_i64() == Some(t.message_id)
                        && (op.step != Step::Callback
                            || (a.phase == Phase::Confirmed
                                && self.bot_action.wire.is_none()
                                && kind(&raw["payload"]) == "callbackQueryPayloadData"
                                && raw["payload"]["data"].as_str()
                                    == a.scope
                                        .source
                                        .button(t)
                                        .and_then(|b| b.data.as_ref())
                                        .map(|d| d.0.as_str())))
                }
            }
        });
        let valid = valid
            && (op.step != Step::Callback
                || self
                    .bot_action
                    .active
                    .as_ref()
                    .is_some_and(|a| a.permit.claim()));
        if valid {
            let a = self.bot_action.active.as_mut().unwrap();
            a.dispatched = true;
            if op.step == Step::Callback {
                self.bot_action.wire = Some(Wire {
                    target: a.scope.target,
                    generation: a.generation,
                    view: a.scope.view,
                    own: a.scope.own,
                    deadline: a.deadline,
                });
            }
        } else if !self.bot_action.active.as_ref().is_some_and(|a| {
            a.generation == op.generation && a.step == Some(op.step) && a.dispatched
        }) && !self
            .bot_action
            .wire
            .as_ref()
            .is_some_and(|w| w.generation == op.generation && op.step == Step::Callback)
        {
            self.pending.remove(&tag);
        }
        valid
    }
    pub(super) fn tick_bot_action(&mut self, now: Instant) {
        if self.bot_action.active.is_none() && self.bot_action.wire.is_none() {
            return;
        }
        self.recheck_bot_action();
        if self
            .bot_action
            .wire
            .as_ref()
            .is_some_and(|w| now >= w.deadline)
        {
            let w = self.bot_action.wire.take().unwrap();
            self.pending.retain(|_,r| !matches!(r,Request::BotKeyboard(op) if op.generation==w.generation && op.step==Step::Callback));
            self.mark_bot_uncertain(w.target);
            self.bot_settlement(w.target, w.generation, Settlement::Unverified);
            if self
                .bot_action
                .active
                .as_ref()
                .is_some_and(|a| a.generation == w.generation)
            {
                self.bot_stop(true, Outcome::Unverified);
            }
        } else if self
            .bot_action
            .active
            .as_ref()
            .is_some_and(|a| now >= a.deadline)
        {
            let report = self
                .bot_action
                .active
                .as_ref()
                .is_some_and(|a| a.phase != Phase::Answered);
            self.bot_stop(report, Outcome::Changed);
        }
        // A missing native reply expires its exact owner; never retry it.
        self.reconcile_receipt_context();
        self.reconcile_content_context();
    }
}
