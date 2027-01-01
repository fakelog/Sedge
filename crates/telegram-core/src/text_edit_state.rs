//! Reviewed edit of one own, ordinary server text message. This is not a
//! general message replacement or a rich-message conversion. Only the six
//! entity constructors already supported by our formatter round-trip.
use super::{Request, State, kind};
use crate::{
    AuthStage, Event, TextEditGrant as Grant, TextEditOutcome as Outcome, TextFormatting, TextSpan,
    formatting::{json_entities, parse, validate_draft},
    read_receipts::server_message_id,
};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(20);
const WIRE_DEADLINE: Duration = Duration::from_secs(45);
const MAX_META_BYTES: usize = 32_768;

struct Bounded(usize);
impl Write for Bounded {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(b.len())
            .filter(|n| *n <= MAX_META_BYTES)
            .ok_or_else(|| io::Error::other("Native message metadata too large"))?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn typed_fields(v: &Value, typ: &str, allowed: &[&str]) -> bool {
    kind(v) == typ
        && v.as_object().is_some_and(|m| {
            m.keys()
                .all(|k| k == "@type" || allowed.contains(&k.as_str()))
        })
}
fn canonical_spans(mut spans: Vec<TextSpan>) -> Vec<TextSpan> {
    spans.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end), s.kind as u8));
    spans
}

/// Exact supported plain/formatted text body, with the original supported
/// link-preview policy preserved, not silently replaced with another default.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Body {
    text: String,
    spans: Vec<TextSpan>,
    preview_options: Value,
}
impl Body {
    pub(super) fn read(c: &Value) -> Option<Self> {
        if !typed_fields(
            c,
            "messageText",
            &["text", "link_preview", "link_preview_options"],
        ) || !c["link_preview"].is_null()
        {
            return None;
        }
        let formatted = &c["text"];
        if !typed_fields(formatted, "formattedText", &["text", "entities"]) {
            return None;
        }
        let text = formatted["text"].as_str()?;
        // The signed converter always emits vectors. Missing entities are
        // NOT plain text for a mutation, unlike a read-only preview.
        let entities = formatted["entities"].as_array()?;
        if !entities.iter().all(|e| {
            typed_fields(e, "textEntity", &["offset", "length", "type"])
                && e["type"].as_object().is_some_and(|t| t.len() == 1)
                && matches!(
                    kind(&e["type"]),
                    "textEntityTypeBold"
                        | "textEntityTypeItalic"
                        | "textEntityTypeUnderline"
                        | "textEntityTypeStrikethrough"
                        | "textEntityTypeSpoiler"
                        | "textEntityTypeCode"
                )
        }) {
            return None;
        }
        let spans = match parse(formatted) {
            TextFormatting::Plain if entities.is_empty() => Vec::new(),
            TextFormatting::Styled(spans) => canonical_spans(spans),
            _ => return None,
        };
        validate_draft(text, &spans).ok()?;
        let options = &c["link_preview_options"];
        // Only documented nullable pointers and the exact ordinary default
        // or disabled-preview options. Preserve explicitly disabled previews.
        let preview_options = if options.is_null() {
            Value::Null
        } else {
            if !typed_fields(
                options,
                "linkPreviewOptions",
                &[
                    "is_disabled",
                    "url",
                    "force_small_media",
                    "force_large_media",
                    "show_above_text",
                ],
            ) || options["url"].as_str() != Some("")
                || options["force_small_media"] != false
                || options["force_large_media"] != false
                || options["show_above_text"] != false
            {
                return None;
            }
            match options["is_disabled"].as_bool()? {
                true => options.clone(),
                // The signed projection omits the default options object.
                false => Value::Null,
            }
        };
        Some(Self {
            text: text.into(),
            spans,
            preview_options,
        })
    }
    #[cfg(test)]
    pub(super) fn is_plain(&self) -> bool {
        self.spans.is_empty()
    }
    fn draft(&self, text: String, spans: Vec<TextSpan>) -> Option<Self> {
        validate_draft(&text, &spans).ok()?;
        Some(Self {
            text,
            spans: canonical_spans(spans),
            preview_options: self.preview_options.clone(),
        })
    }
    fn matches_projection(&self, m: &crate::Message) -> bool {
        m.is_text
            && m.text == self.text
            && match &m.formatting {
                TextFormatting::Plain => self.spans.is_empty(),
                TextFormatting::Styled(spans) => canonical_spans(spans.clone()) == self.spans,
                TextFormatting::Invalid => false,
            }
    }
    fn input(&self) -> Option<Value> {
        let entities = json_entities(&self.text, &self.spans).ok()?;
        Some(
            json!({"@type":"inputMessageText","text":{"@type":"formattedText","text":self.text,"entities":entities},
            "link_preview_options":self.preview_options,"clear_draft":false}),
        )
    }
}
fn ordinary_reply(v: &Value, chat: i64) -> Option<Value> {
    if v.is_null() {
        return Some(Value::Null);
    }
    // Ordinary same-chat replies keep their native reply identity. Don't
    // interpret or replace external/story/checklist/poll quote metadata.
    if !typed_fields(
        v,
        "messageReplyToMessage",
        &[
            "chat_id",
            "message_id",
            "quote",
            "checklist_task_id",
            "poll_option_id",
            "origin",
            "origin_send_date",
            "content",
        ],
    ) || v["chat_id"].as_i64() != Some(chat)
        || !v["message_id"].as_i64().is_some_and(server_message_id)
        || v["checklist_task_id"].as_i64() != Some(0)
        || v["poll_option_id"].as_str() != Some("")
        || v["origin_send_date"].as_i64() != Some(0)
        || !v["origin"].is_null()
        || !v["content"].is_null()
        || (!v["quote"].is_null() && kind(&v["quote"]) != "textQuote")
        || serde_json::to_writer(Bounded(0), v).is_err()
    {
        return None;
    }
    let mut result = v.clone();
    let fields = result.as_object_mut()?;
    // Equivalence of omitted/null custom pointers, not required primitives.
    for f in ["quote", "origin", "content"] {
        if v[f].is_null() {
            fields.remove(f);
        }
    }
    Some(result)
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    chat: i64,
    message: i64,
    sender: i64,
    date: i64,
    edit_date: i64,
    reply: Value,
    body: Body,
}
impl Source {
    pub(super) fn from_message(v: &Value) -> Option<Self> {
        let chat = v["chat_id"]
            .as_i64()
            .filter(|i| *i != 0 && i.unsigned_abs() < (1u64 << 53))?;
        let message = v["id"].as_i64().filter(|i| server_message_id(*i))?;
        if kind(v) != "message"
            || v["is_outgoing"] != true
            || v["is_channel_post"] != false
            || !v["sending_state"].is_null()
            || !v["scheduling_state"].is_null()
            || !v["topic_id"].is_null()
            || !crate::media::ordinary_media_lifetime(v)
            || v["auto_delete_in"].as_f64() != Some(0.0)
            || v["can_be_saved"] != true
            || !v["restriction_info"].is_null()
            || !v["forward_info"].is_null()
            || !v["import_info"].is_null()
            || !v["fact_check"].is_null()
            || !v["reply_markup"].is_null()
            || !v["receiver_id"].is_null()
            || !v["suggested_post_info"].is_null()
            || !v["guest_bot_caller_id"].is_null()
            || v["via_bot_user_id"].as_i64() != Some(0)
            || v["sender_business_bot_user_id"].as_i64() != Some(0)
            || v["paid_message_star_count"].as_i64() != Some(0)
            || v["is_paid_star_suggested_post"] != false
            || v["is_paid_gram_suggested_post"] != false
            || v["media_album_id"].as_str() != Some("0")
            || v["effect_id"].as_str() != Some("0")
            || kind(&v["sender_id"]) != "messageSenderUser"
        {
            return None;
        }
        let sender = v["sender_id"]["user_id"]
            .as_i64()
            .filter(|i| (1..(1i64 << 53)).contains(i))?;
        let date = v["date"]
            .as_i64()
            .filter(|i| (1..=i64::from(i32::MAX)).contains(i))?;
        let edit_date = v["edit_date"]
            .as_i64()
            .filter(|i| *i == 0 || (date..=i64::from(i32::MAX)).contains(i))?;
        Some(Self {
            chat,
            message,
            sender,
            date,
            edit_date,
            reply: ordinary_reply(&v["reply_to"], chat)?,
            body: Body::read(&v["content"])?,
        })
    }
    pub(super) fn with_content(mut self, c: &Value) -> Option<Self> {
        self.body = Body::read(c)?;
        Some(self)
    }
    pub(super) fn with_edit(mut self, raw: &Value) -> Option<Self> {
        if !raw["reply_markup"].is_null() {
            return None;
        }
        self.edit_date = raw["edit_date"].as_i64().filter(|i| {
            (*i >= self.date || *i == 0) && *i >= self.edit_date && *i <= i64::from(i32::MAX)
        })?;
        Some(self)
    }
    fn same_identity(&self, s: &Self) -> bool {
        self.chat == s.chat
            && self.message == s.message
            && self.sender == s.sender
            && self.date == s.date
            && self.reply == s.reply
    }
    fn edited_to(&self, s: &Self, desired: &Body) -> bool {
        self.same_identity(s)
            && s.edit_date > 0
            && s.edit_date >= self.edit_date
            && s.body == *desired
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    chat: i64,
    message: i64,
    owner: i64,
    view: u64,
    selection: u64,
    generation: u64,
    token: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Message { save: bool },
    Properties { save: bool },
    Wire,
}
enum Phase {
    Checking(Step),
    Ready,
    Queued,
    Wire,
    Unknown,
}
struct Edit {
    key: Key,
    source: Source,
    desired: Option<Body>,
    phase: Phase,
    deadline: Instant,
    dispatched_step: Option<Step>,
    observed_desired: bool,
    observed_edit_date: i64,
}
#[derive(Default)]
pub(super) struct TextEdit {
    latest: u64,
    edit: Option<Edit>,
}
impl TextEdit {
    pub(super) fn active(&self) -> bool {
        self.edit.is_some()
    }
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.edit.as_ref().is_some_and(|p| p.key.chat == chat)
    }
}
impl State {
    fn text_edit_context(&self, chat: i64, message: i64) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && self.native_visibility_identity().is_some()
            && self.native_current_open_view()
            && self.view.chat == chat
            && !self.view.anchored
            && self
                .view
                .selection
                .as_ref()
                .is_some_and(|(id, _)| *id == message)
            && self.access.delivery_target(chat).is_some()
            && self.access.permits_media_download(chat)
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action.callback_busy()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.search.export_scope_blocked()
            && !self.voice_record.active_work()
            && !self.jobs.active_transfers()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
            && !self.text_delivery.export_scope_blocked()
            && !self.send_busy_without_edit(chat)
            && !self.pending.values().any(|q| matches!(q,Request::Mutation{i,..} if *i==chat)
                || matches!(q,Request::Properties{i,intent,..} if *i==chat && !matches!(intent,super::Intent::Read)))
    }
    fn cached_text_source(&self, chat: i64, message: i64) -> Option<&Source> {
        let owner = self.native_visibility_identity()?;
        let m = self.view.rows.get(&message)?;
        let c = self.view.contexts.get(&message)?;
        let s = c.edit_source.as_ref()?;
        (m.chat_id == chat
            && m.outgoing
            && m.is_text
            && m.album.is_none()
            && !m.channel_post
            && !c.ephemeral
            && c.unavailable_reason.is_none()
            && s.chat == chat
            && s.message == message
            && s.sender == owner
            && s.body.matches_projection(m))
        .then_some(s)
    }
    pub(super) fn can_offer_text_edit(&self, chat: i64, message: i64) -> bool {
        !self.text_edit.active()
            && self.text_edit_context(chat, message)
            && self.cached_text_source(chat, message).is_some()
    }
    pub(super) fn can_request_text_edit(&self, chat: i64, message: i64, generation: u64) -> bool {
        generation > self.text_edit.latest && self.can_offer_text_edit(chat, message)
    }
    fn text_edit_current(&self, p: &Edit) -> bool {
        let k = p.key;
        self.text_edit_context(k.chat, k.message)
            && self.view.generation == k.view
            && self.view.selection_epoch == k.selection
            && self.native_visibility_identity() == Some(k.owner)
            && self.cached_text_source(k.chat, k.message) == Some(&p.source)
    }
    fn text_edit_ready_event(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        result: Result<Grant, String>,
    ) {
        self.events.push_back(Event::TextEditReady {
            chat_id: chat,
            message_id: message,
            generation,
            result,
        });
    }
    fn text_edit_result_event(&mut self, k: Key, outcome: Outcome) {
        self.events.push_back(Event::TextEditResult {
            chat_id: k.chat,
            message_id: k.message,
            generation: k.generation,
            token: k.token,
            outcome,
        });
    }
    fn text_edit_step(&mut self, k: Key, step: Step) {
        let Some(p) = self.text_edit.edit.as_mut().filter(|p| p.key == k) else {
            return;
        };
        let req = match step {
            Step::Message { .. } => {
                json!({"@type":"getMessage","chat_id":k.chat,"message_id":k.message})
            }
            Step::Properties { .. } => {
                json!({"@type":"getMessageProperties","chat_id":k.chat,"message_id":k.message})
            }
            Step::Wire => {
                let Some(input) = p.desired.as_ref().and_then(Body::input) else {
                    return self.reject_text_edit(k, "The reviewed edit is no longer valid.");
                };
                json!({"@type":"editMessageText","chat_id":k.chat,"message_id":k.message,
                    "reply_markup":null,"input_message_content":input})
            }
        };
        p.dispatched_step = None;
        p.phase = if step == Step::Wire {
            Phase::Queued
        } else {
            Phase::Checking(step)
        };
        self.request(Request::TextEdit(k, step), req);
    }
    pub(super) fn request_text_edit(&mut self, chat: i64, message: i64, generation: u64) {
        if !self.can_request_text_edit(chat, message, generation) {
            return self.text_edit_ready_event(
                chat,
                message,
                generation,
                Err("This text is no longer an eligible native edit.".into()),
            );
        }
        let source = self.cached_text_source(chat, message).unwrap().clone();
        let owner = source.sender;
        self.text_edit.latest = generation;
        self.next += 1;
        let k = Key {
            chat,
            message,
            owner,
            view: self.view.generation,
            selection: self.view.selection_epoch,
            generation,
            token: self.next,
        };
        self.text_edit.edit = Some(Edit {
            key: k,
            source,
            desired: None,
            phase: Phase::Checking(Step::Message { save: false }),
            deadline: Instant::now() + DEADLINE,
            dispatched_step: None,
            observed_desired: false,
            observed_edit_date: 0,
        });
        self.text_edit_step(k, Step::Message { save: false });
    }
    pub(super) fn save_text_edit(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
        text: String,
        spans: Vec<TextSpan>,
    ) {
        let Some(p) = self.text_edit.edit.as_ref().filter(|p| {
            p.key.chat == chat
                && p.key.message == message
                && p.key.generation == generation
                && p.key.token == token
        }) else {
            // Never emit a successful/unknown result for a different owner.
            self.events.push_back(Event::TextEditResult {
                chat_id: chat,
                message_id: message,
                generation,
                token,
                outcome: Outcome::Rejected("This text edit review is no longer current.".into()),
            });
            return;
        };
        if !matches!(p.phase, Phase::Ready) {
            // Duplicate confirms cannot settle a real pending native owner.
            return;
        }
        let k = p.key;
        let valid = self.text_edit_current(p);
        let desired = p
            .source
            .body
            .draft(text, spans)
            .filter(|d| *d != p.source.body);
        let Some(desired) = desired.filter(|_| valid) else {
            return self.reject_text_edit(
                k,
                "The original message changed or the proposed formatting is invalid.",
            );
        };
        let p = self.text_edit.edit.as_mut().unwrap();
        p.desired = Some(desired);
        p.deadline = Instant::now() + DEADLINE;
        self.text_edit_step(k, Step::Message { save: true });
    }
    fn reject_text_edit(&mut self, k: Key, reason: &str) {
        let Some(p) = self
            .text_edit
            .edit
            .as_ref()
            .filter(|p| p.key == k && !matches!(p.phase, Phase::Wire | Phase::Unknown))
        else {
            return;
        };
        let initial = p.desired.is_none() && !matches!(p.phase, Phase::Ready);
        self.take_queued_requests(|r| matches!(r,Request::TextEdit(key,_) if *key==k));
        self.text_edit.edit = None;
        if initial {
            self.text_edit_ready_event(k.chat, k.message, k.generation, Err(reason.into()));
        } else {
            self.text_edit_result_event(k, Outcome::Rejected(reason.into()));
        }
    }
    fn unknown_text_edit(&mut self, k: Key, reason: &str) {
        let Some(p) = self
            .text_edit
            .edit
            .as_mut()
            .filter(|p| p.key == k && matches!(p.phase, Phase::Wire))
        else {
            return;
        };
        p.phase = Phase::Unknown;
        self.text_edit_result_event(k, Outcome::Unverified(reason.into()));
    }
    pub(super) fn cancel_text_edit(&mut self, chat: i64, generation: u64) {
        if let Some(k) = self
            .text_edit
            .edit
            .as_ref()
            .map(|p| p.key)
            .filter(|k| k.chat == chat && k.generation == generation)
        {
            self.reject_text_edit(k, "The edit review was withdrawn before native submission.");
        }
    }
    pub(super) fn cancel_text_edit_scope(&mut self, reason: &str) {
        if let Some(k) = self.text_edit.edit.as_ref().map(|p| p.key) {
            self.reject_text_edit(k, reason);
        }
    }
    pub(super) fn recheck_text_edit_scope(&mut self) {
        if let Some(p) = self
            .text_edit
            .edit
            .as_ref()
            .filter(|p| !matches!(p.phase, Phase::Wire | Phase::Unknown))
        {
            if !self.text_edit_current(p)
                || (!matches!(p.phase, Phase::Ready) && Instant::now() >= p.deadline)
            {
                self.reject_text_edit(
                    p.key,
                    "The edit review or native message changed before submission.",
                );
            }
        }
    }
    pub(super) fn text_edit_reply(&mut self, k: Key, step: Step, raw: &Value) {
        if step == Step::Wire {
            return self.text_edit_wire_reply(k, raw);
        }
        let Some(p) = self
            .text_edit
            .edit
            .as_ref()
            .filter(|p| p.key == k && matches!(p.phase,Phase::Checking(s) if s==step))
        else {
            return;
        };
        if p.dispatched_step != Some(step) {
            // No physically dispatched owner consumed this reply. Even if
            // the correlation was prematurely removed, withdraw its still
            // queued read by the exact @extra, never another request.
            if let Some(tag) = raw["@extra"].as_str() {
                self.requests.retain(|q| q["@extra"].as_str() != Some(tag));
            }
            return self.reject_text_edit(
                k,
                "The native edit review response arrived before dispatch.",
            );
        }
        if !self.text_edit_current(p) || Instant::now() >= p.deadline {
            return self.reject_text_edit(k, "The native edit review changed.");
        }
        match step {
            Step::Message { save } => {
                if Source::from_message(raw).as_ref() != Some(&p.source) {
                    return self.reject_text_edit(
                        k,
                        "Telegram did not return the unchanged reviewed text and formatting.",
                    );
                }
                self.text_edit_step(k, Step::Properties { save });
            }
            Step::Properties { save } => {
                if kind(raw) != "messageProperties"
                    || raw["can_be_edited"] != true
                    || raw["can_be_saved"] != true
                    || raw["has_protected_content_by_current_user"] != false
                    || raw["has_protected_content_by_other_user"] != false
                {
                    return self.reject_text_edit(
                        k,
                        "Telegram did not grant current native edit permission.",
                    );
                }
                if save {
                    self.text_edit_step(k, Step::Wire);
                } else {
                    let grant = Grant {
                        token: k.token,
                        text: p.source.body.text.clone(),
                        spans: p.source.body.spans.clone(),
                    };
                    self.text_edit.edit.as_mut().unwrap().phase = Phase::Ready;
                    self.text_edit_ready_event(k.chat, k.message, k.generation, Ok(grant));
                }
            }
            Step::Wire => unreachable!(),
        }
    }
    pub(super) fn allow_text_edit_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        let tag = raw["@extra"].as_str().and_then(|v| v.parse::<u64>().ok());
        let owner = tag.and_then(|tag| match self.pending.get(&tag) {
            Some(Request::TextEdit(k, s)) => Some((*k, *s)),
            _ => None,
        });
        let Some((k, step)) = owner else {
            if kind(raw) == "editMessageText" {
                // An early malformed/stale reply must never release a real
                // owner. Reject only the exact still-unsubmitted plan.
                let stale = self
                    .text_edit
                    .edit
                    .as_ref()
                    .filter(|p| {
                        matches!(p.phase, Phase::Queued)
                            && raw["chat_id"].as_i64() == Some(p.key.chat)
                            && raw["message_id"].as_i64() == Some(p.key.message)
                    })
                    .map(|p| p.key);
                if let Some(k) = stale {
                    self.reject_text_edit(
                        k,
                        "The exact native edit request lost its owner before submission.",
                    );
                }
                return false;
            }
            return true;
        };
        let Some(p) = self.text_edit.edit.as_ref().filter(|p| p.key == k) else {
            if let Some(tag) = tag {
                self.pending.remove(&tag);
            }
            return false;
        };
        if matches!(p.phase, Phase::Wire | Phase::Unknown) {
            // A detached duplicate cannot consume the actual reply owner.
            return false;
        }
        let mut body=match step {
            Step::Message {..}=>json!({"@type":"getMessage","chat_id":k.chat,"message_id":k.message}),
            Step::Properties {..}=>json!({"@type":"getMessageProperties","chat_id":k.chat,"message_id":k.message}),
            Step::Wire=>p.desired.as_ref().and_then(Body::input).map(|input|
                json!({"@type":"editMessageText","chat_id":k.chat,"message_id":k.message,"reply_markup":null,"input_message_content":input})).unwrap_or(Value::Null),
        };
        if body.is_object() {
            body["@extra"] = raw["@extra"].clone();
        }
        let phase_ok = match step {
            Step::Wire => matches!(p.phase, Phase::Queued),
            _ => matches!(p.phase,Phase::Checking(s)if s==step),
        };
        if p.dispatched_step == Some(step) {
            // A copied read request cannot replace the physically dispatched
            // correlation or trigger another actual send.
            return false;
        }
        if body != *raw || !phase_ok || now >= p.deadline || !self.text_edit_current(p) {
            if let Some(tag) = tag {
                self.pending.remove(&tag);
            }
            self.reject_text_edit(
                k,
                "The exact native edit changed before dispatch. Nothing was submitted.",
            );
            return false;
        }
        true
    }
    pub(super) fn mark_text_edit_dispatch(&mut self, raw: &Value) {
        let Some((k, step)) = raw["@extra"]
            .as_str()
            .and_then(|x| x.parse::<u64>().ok())
            .and_then(|tag| match self.pending.get(&tag) {
                Some(Request::TextEdit(k, step)) => Some((*k, *step)),
                _ => None,
            })
        else {
            return;
        };
        if let Some(p) = self.text_edit.edit.as_mut().filter(|p| p.key == k) {
            match step {
                Step::Wire if matches!(p.phase, Phase::Queued) => {
                    p.dispatched_step = Some(step);
                    p.phase = Phase::Wire;
                    p.deadline = Instant::now() + WIRE_DEADLINE;
                    p.observed_edit_date = p.source.edit_date;
                }
                step if matches!(p.phase,Phase::Checking(s) if s==step) => {
                    p.dispatched_step = Some(step);
                }
                _ => {}
            }
        }
    }
    pub(super) fn tick_text_edit(&mut self, now: Instant) {
        if let Some(p) = self
            .text_edit
            .edit
            .as_ref()
            .filter(|p| matches!(p.phase, Phase::Wire) && now >= p.deadline)
        {
            self.unknown_text_edit(p.key,"Telegram has not verified the submitted edit. It may already have changed; do not retry automatically.");
        }
        self.recheck_text_edit_scope();
    }
    fn text_edit_wire_reply(&mut self, k: Key, raw: &Value) {
        let Some(p) = self
            .text_edit
            .edit
            .as_ref()
            .filter(|p| p.key == k && matches!(p.phase, Phase::Wire))
        else {
            return;
        };
        let verified = self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && !self.profile_identity_blocked()
            && self.access.known_own_user() == Some(k.owner)
            && self.access.is_own_user(k.owner)
            && Source::from_message(raw).is_some_and(|s| {
                s.edit_date >= p.observed_edit_date
                    && p.desired
                        .as_ref()
                        .is_some_and(|d| p.source.edited_to(&s, d))
            });
        if !verified {
            return self.unknown_text_edit(k,"Telegram did not return the exact reviewed edit. It may already have changed; do not retry automatically.");
        }
        // Exact native Message is the server-completed edit. No optimistic
        // row or draft mutation, and no hidden outcome retargeting.
        self.text_edit.edit = None;
        self.live(raw);
        // Exact returned native projection must also win over an older
        // in-flight history page when no content update preceded the reply.
        if self.view.chat == k.chat && self.view.fetching {
            if let (Some(m), Some(context)) = (
                self.view.rows.get(&k.message),
                self.view.contexts.get(&k.message),
            ) {
                self.view.edits.insert(
                    k.message,
                    (
                        m.text.clone(),
                        m.is_text,
                        context.edit_source.clone(),
                        super::MediaSnapshot {
                            media: m.media.clone(),
                            local: m.local_media.clone(),
                            unavailable_reason: context.unavailable_reason,
                        },
                        m.formatting.clone(),
                    ),
                );
            }
        }
        self.text_edit_result_event(k, Outcome::Saved);
    }
    pub(super) fn observe_text_edit_update(&mut self, v: &Value) {
        let Some(p) = self.text_edit.edit.as_ref() else {
            return;
        };
        if matches!(p.phase, Phase::Unknown) {
            return;
        }
        let k = p.key;
        let wire = matches!(p.phase, Phase::Wire);
        let mut valid = true;
        let mut desired_seen = false;
        let mut observed_date = None;
        match kind(v) {
            "updateNewMessage" => {
                let m = &v["message"];
                if m["chat_id"].as_i64() != Some(k.chat) || m["id"].as_i64() != Some(k.message) {
                    return;
                }
                let source = Source::from_message(m);
                valid = source.as_ref().is_some_and(|s| {
                    if !wire {
                        return s == &p.source;
                    }
                    if p.desired.as_ref().is_some_and(|d| p.source.edited_to(s, d))
                        && s.edit_date >= p.observed_edit_date
                    {
                        desired_seen = true;
                        observed_date = Some(s.edit_date);
                        true
                    } else {
                        !p.observed_desired && s == &p.source && s.edit_date >= p.observed_edit_date
                    }
                });
            }
            "updateMessageContent"
                if v["chat_id"].as_i64() == Some(k.chat)
                    && v["message_id"].as_i64() == Some(k.message) =>
            {
                let body = Body::read(&v["new_content"]);
                if wire && p.desired.as_ref().is_some_and(|d| body.as_ref() == Some(d)) {
                    desired_seen = true;
                } else {
                    valid = !p.observed_desired && body.as_ref() == Some(&p.source.body);
                }
            }
            "updateMessageEdited"
                if v["chat_id"].as_i64() == Some(k.chat)
                    && v["message_id"].as_i64() == Some(k.message) =>
            {
                let date = v["edit_date"].as_i64();
                valid = v["reply_markup"].is_null()
                    && date.is_some_and(|d| {
                        if wire {
                            d >= p.observed_edit_date
                                && d >= p.source.edit_date
                                && d <= i64::from(i32::MAX)
                        } else {
                            d == p.source.edit_date
                        }
                    });
                if wire {
                    observed_date = date;
                }
            }
            "updateDeleteMessages"
                if v["chat_id"].as_i64() == Some(k.chat)
                    && v["from_cache"] != true
                    && v["message_ids"]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|id| id.as_i64() == Some(k.message))) =>
            {
                valid = false
            }
            "updateChatHasProtectedContent"
                if v["chat_id"].as_i64() == Some(k.chat) && v["has_protected_content"] != false =>
            {
                valid = false
            }
            _ => return,
        }
        if !valid {
            if wire {
                self.unknown_text_edit(k,"The native message changed while its edit was awaiting confirmation. Do not retry automatically.");
            } else {
                self.reject_text_edit(
                    k,
                    "The original native text or formatting changed. Open a fresh review.",
                );
            }
        } else if wire {
            if let Some(p) = self.text_edit.edit.as_mut().filter(|p| p.key == k) {
                p.observed_desired |= desired_seen;
                if let Some(date) = observed_date {
                    p.observed_edit_date = p.observed_edit_date.max(date);
                }
            }
        }
    }
    pub(super) fn finish_text_edit_session(&mut self) {
        self.cancel_text_edit_scope("The session closed before native text edit submission.");
        if let Some(p) = self
            .text_edit
            .edit
            .take()
            .filter(|p| matches!(p.phase, Phase::Wire))
        {
            self.text_edit_result_event(p.key,Outcome::Unverified("The session closed before Telegram verified the text edit. Do not retry automatically.".into()));
        }
        self.text_edit = TextEdit::default();
    }
}
