//! Installed sticker metadata and exact native-file reuse. No thumbnail
//! transfer, local staging, remote URL, automatic send or optimistic result.
use super::{Request, State, error, kind, number};
use crate::{
    Event,
    access::{ReviewedMediaAuthority, ReviewedMediaChatProof, ReviewedMediaTarget as Target},
    media::{
        self, FileTransfer, LocalMedia, MAX_STATIC_STICKER_BYTES, MAX_STATIC_STICKER_DIMENSION,
        MediaKind,
    },
    sticker_picker::{
        Cached, Choice, Command as C, Event as E, Outcome as O, Pack, Page, Permit, Review,
    },
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MEDIA: MediaKind = MediaKind::Sticker;
const MAX_PACKS: usize = 128;
const MAX_STICKERS: usize = 256;
const PACK_PAGE: usize = 12;
const STICKER_PAGE: usize = 24;
const MAX_SENDS: usize = 2;
const MAX_EARLY: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    chat: i64,
    generation: u64,
    view: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Packs,
    Pack(i64),
    ConfirmPacks,
    ConfirmPack,
    Chat,
    Target,
    Private,
}
#[derive(Clone, PartialEq, Eq)]
struct Source {
    file_id: i32,
    remote: String,
    unique: String,
    size: u64,
}
impl Source {
    fn from_file(v: &Value) -> Option<Self> {
        let transfer = FileTransfer::from_file(v)?;
        let size = v["size"]
            .as_u64()
            .filter(|s| (1..=MAX_STATIC_STICKER_BYTES).contains(s))?;
        if v["remote"]["is_uploading_completed"] != true
            || v["remote"]["is_uploading_active"] != false
        {
            return None;
        }
        // A native file ID is sent, never these identifiers or a path. The
        // complete opaque remote identity rules out URL/file-generation paths.
        fn opaque(v: &Value) -> Option<String> {
            v.as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 4096
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_+/=".contains(&b))
                })
                .map(str::to_owned)
        }
        Some(Self {
            file_id: transfer.id,
            remote: opaque(&v["remote"]["id"])?,
            unique: opaque(&v["remote"]["unique_id"])?,
            size,
        })
    }
}
#[derive(Clone)]
struct NativeChoice {
    choice: Choice,
    source: Option<Source>,
    file: Value,
}
struct Catalog {
    packs: Vec<Pack>,
    installed_ids: Vec<i64>,
    native_count: usize,
    limited: bool,
    offset: usize,
}
struct PackData {
    pack: Pack,
    rows: Vec<NativeChoice>,
    native_count: usize,
    limited: bool,
    offset: usize,
}
struct Chosen {
    review: Review,
    source: Option<Source>,
    authority: Option<(Target, ReviewedMediaAuthority)>,
    confirmed: bool,
    chat_proof: Option<ReviewedMediaChatProof>,
}
struct Browse {
    key: Binding,
    permit: Permit,
    serial: u64,
    pending: Option<(Step, u64)>,
    catalog: Option<Catalog>,
    pack: Option<PackData>,
    chosen: Option<Chosen>,
}
enum Phase {
    Queued,
    Wire {
        early: HashMap<i64, O>,
        conflict: bool,
    },
    Pending(i64),
    Unknown(Option<i64>),
}
struct Delivery {
    key: Binding,
    token: u64,
    permit: Permit,
    target: Target,
    authority: ReviewedMediaAuthority,
    pack: Pack,
    choice: Choice,
    source: Source,
    installed_ids: Vec<i64>,
    native_pack_count: usize,
    phase: Phase,
}
#[derive(Default)]
pub(super) struct Stickers {
    latest: u64,
    browse: Option<Browse>,
    sends: HashMap<i64, Delivery>,
}
impl Stickers {
    pub(super) fn active(&self) -> bool {
        self.browse.is_some()
    }
    pub(super) fn active_work(&self) -> bool {
        self.active() || !self.sends.is_empty()
    }
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.browse.as_ref().is_some_and(|b| b.key.chat == chat) || self.sends.contains_key(&chat)
    }
    pub(super) fn blocks_person(&self, user: i64) -> bool {
        self.active()
            || self
                .sends
                .values()
                .any(|d| matches!(d.target,Target::User(i)|Target::Saved(i) if i == user))
    }
}
impl Drop for Stickers {
    fn drop(&mut self) {
        if let Some(b) = &self.browse {
            b.permit.revoke();
        }
        for s in self.sends.values() {
            s.permit.revoke();
        }
    }
}
fn native_id(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|i| *i != 0)
}
fn title(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let title:String=s.chars().filter(|c|!c.is_control()&&!matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(128).collect();
    (!title.trim().is_empty()).then_some(title)
}
fn installed(v: &Value) -> bool {
    v["is_installed"] == true
        && v["is_archived"] == false
        && kind(&v["sticker_type"]) == "stickerTypeRegular"
}
fn parse_catalog(v: &Value) -> Option<Catalog> {
    let sets = v["sets"].as_array()?;
    if kind(v) != "stickerSets" || v["total_count"].as_u64().is_none() {
        return None;
    }
    let mut ids = HashSet::new();
    let mut installed_ids = Vec::new();
    let mut packs = Vec::new();
    for s in sets.iter().take(MAX_PACKS) {
        if kind(s) != "stickerSetInfo" {
            return None;
        }
        let id = native_id(&s["id"])?;
        if !ids.insert(id) {
            return None;
        }
        installed_ids.push(id);
        if !installed(s) {
            continue;
        }
        let (Some(title), Some(count)) = (
            title(&s["title"]),
            s["size"].as_u64().and_then(|n| usize::try_from(n).ok()),
        ) else {
            continue;
        };
        packs.push(Pack { id, title, count });
    }
    let native_count = sets.len();
    let limited = native_count > MAX_PACKS
        || packs.len() != native_count
        || v["total_count"]
            .as_u64()
            .is_some_and(|n| n > native_count as u64);
    Some(Catalog {
        packs,
        installed_ids,
        native_count,
        limited,
        offset: 0,
    })
}
fn sticker_choice(pack_id: i64, ordinal: usize, v: &Value) -> Option<NativeChoice> {
    if kind(v) != "sticker"
        || native_id(&v["set_id"]) != Some(pack_id)
        || kind(&v["format"]) != "stickerFormatWebp"
        || kind(&v["full_type"]) != "stickerFullTypeRegular"
        || !v["full_type"]["premium_animation"].is_null()
    {
        return None;
    }
    let dimension = |v: &Value| {
        v.as_u64()
            .filter(|n| (1..=u64::from(MAX_STATIC_STICKER_DIMENSION)).contains(n))
            .map(|n| n as u32)
    };
    let id = native_id(&v["id"])?;
    let width = dimension(&v["width"])?;
    let height = dimension(&v["height"])?;
    let emoji=v["emoji"].as_str().filter(|s|s.len()<=128 && !s.chars().any(|c|c.is_control()||c.is_whitespace()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))?.to_owned();
    let file = v["sticker"].clone();
    let transfer = FileTransfer::from_file(&file)?;
    let source = Source::from_file(&file);
    let size = transfer.size.or(transfer.expected_size);
    if size.is_some_and(|n| n > MAX_STATIC_STICKER_BYTES) {
        return None;
    }
    Some(NativeChoice {
        choice: Choice {
            id,
            ordinal,
            emoji,
            width,
            height,
            size,
            sendable: source.is_some(),
        },
        source,
        file,
    })
}
fn parse_pack(id: i64, v: &Value) -> Option<PackData> {
    let native = v["stickers"].as_array()?;
    if kind(v) != "stickerSet" || native_id(&v["id"]) != Some(id) || !installed(v) {
        return None;
    }
    let pack = Pack {
        id,
        title: title(&v["title"])?,
        count: native.len(),
    };
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for (ix, s) in native.iter().take(MAX_STICKERS).enumerate() {
        let Some(row) = sticker_choice(id, ix + 1, s) else {
            continue;
        };
        if !seen.insert(row.choice.id) {
            return None;
        }
        rows.push(row);
    }
    let limited = rows.len() != native.len();
    Some(PackData {
        pack,
        rows,
        native_count: native.len(),
        limited,
        offset: 0,
    })
}
fn page<T: Clone>(
    rows: &[T],
    offset: usize,
    step: usize,
    native_count: usize,
    limited: bool,
) -> Option<Page<T>> {
    if offset % step != 0 || offset > 0 && offset >= rows.len() {
        return None;
    }
    let end = offset.saturating_add(step).min(rows.len());
    Some(Page {
        rows: rows[offset..end].to_vec(),
        offset,
        total: rows.len(),
        native_count,
        next: (end < rows.len()).then_some(end),
        previous: offset.checked_sub(step),
        limited,
    })
}
fn on_page<T>(rows: &[T], offset: usize, size: usize) -> &[T] {
    &rows[offset.min(rows.len())..offset.saturating_add(size).min(rows.len())]
}
fn wire(d: &Delivery) -> Value {
    json!({"@type":"sendMessage","chat_id":d.key.chat,"topic_id":null,"reply_to":null,
        "options":{"@type":"messageSendOptions","disable_notification":false,"from_background":false,
            "protect_content":false,"allow_paid_broadcast":false,"paid_message_star_count":0,
            "suggested_post_info":null,"update_order_of_installed_sticker_sets":false,
            "scheduling_state":null,"effect_id":"0","sending_id":d.token as i32,"only_preview":false},
        "input_message_content":{"@type":"inputMessageSticker",
            "sticker":{"@type":"inputSticker","sticker":{"@type":"inputFileId","id":d.source.file_id},
                "thumbnail":null,"width":d.choice.width,"height":d.choice.height},
            "emoji":d.choice.emoji}})
}
fn message_matches(d: &Delivery, m: &Value) -> bool {
    // Signed int64 native media_album_id must identify a singleton. A
    // sticker is never a supported album input in TDLib 1.8.66.
    let album = m["media_album_id"]
        .as_i64()
        .or_else(|| m["media_album_id"].as_str()?.parse::<i64>().ok());
    if album != Some(0)
        || kind(m) != "message"
        || number(&m["chat_id"]) != d.key.chat
        || m["is_outgoing"] != true
        || m["is_channel_post"] != false
        || m["paid_message_star_count"].as_i64() != Some(0)
        || m["is_paid_star_suggested_post"] != false
        || m["is_paid_gram_suggested_post"] != false
        || !m["topic_id"].is_null()
        || !m["scheduling_state"].is_null()
        || !media::ordinary_media_lifetime(m)
        || media::unavailable_message_reason(m).is_some()
        || kind(&m["content"]) != "messageSticker"
        || m["content"]["is_premium"] != false
    {
        return false;
    }
    let Some(row) = sticker_choice(d.pack.id, d.choice.ordinal, &m["content"]["sticker"]) else {
        return false;
    };
    // File references/aliases can be merged after native submission. The
    // stable native sticker/set and unique remote file identity must match.
    row.choice.id == d.choice.id
        && row.choice.emoji == d.choice.emoji
        && row.choice.width == d.choice.width
        && row.choice.height == d.choice.height
        && row
            .source
            .is_some_and(|s| s.unique == d.source.unique && s.size == d.source.size)
}
fn pending_id(id: i64) -> bool {
    id > 0 && id < (i64::from(i32::MAX) << 20) && id & 7 == 1
}
fn terminal(d: &Delivery, v: &Value) -> Option<O> {
    let m = &v["message"];
    if !message_matches(d, m) {
        return None;
    }
    match kind(v) {
        "updateMessageSendSucceeded"
            if m["sending_state"].is_null()
                && crate::read_receipts::server_message_id(number(&m["id"])) =>
        {
            Some(O::Delivered {
                message_id: number(&m["id"]),
            })
        }
        "updateMessageSendFailed"
            if kind(&v["error"]) == "error"
                && kind(&m["sending_state"]) == "messageSendingStateFailed" =>
        {
            Some(O::Rejected(error(&v["error"])))
        }
        _ => None,
    }
}
impl State {
    fn sticker_event(&mut self, e: E) {
        self.events.push_back(Event::StickerPicker(e));
    }
    fn sticker_context(&self, chat: i64) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && self.view.chat == chat
            && !self.view.anchored
            && self.access.sticker_catalog_allowed(chat)
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.receipt_organization_blocked(chat)
            && !self.schedule_edit_native_write_pending()
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.voice_record.review_active()
            && !self.voice_record.busy(chat)
            && !self.video_upload.active()
            && !self.video_upload.busy(chat)
            && !self.album_upload.active()
            && !self.album_upload.busy(chat)
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.busy(chat)
            && !self.search.export_scope_blocked()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.blocks_typing(chat)
    }
    fn sticker_current(&self, k: Binding, p: &Permit) -> bool {
        self.sticker_context(k.chat)
            && self.view.generation == k.view
            && p.binds(k.chat, k.generation)
            && !self.send_busy_without_sticker(k.chat)
    }
    fn sticker_browse_current(&self, k: Binding) -> bool {
        self.stickers
            .browse
            .as_ref()
            .is_some_and(|b| b.key == k && self.sticker_current(k, &b.permit))
    }
    fn sticker_authority(&self, chat: i64) -> Option<(Target, ReviewedMediaAuthority)> {
        Some((
            self.access.reviewed_media_target(chat, MEDIA)?,
            self.access.reviewed_media_authority(chat, MEDIA)?,
        ))
    }
    fn sticker_chosen_current(&self, k: Binding) -> bool {
        self.sticker_browse_current(k)
            && self
                .stickers
                .browse
                .as_ref()
                .and_then(|b| b.chosen.as_ref())
                .is_some_and(|c| {
                    c.confirmed
                        && c.source.is_some()
                        && c.authority.is_some()
                        && self.sticker_authority(k.chat) == c.authority
                })
    }
    fn sticker_closed(&mut self, k: Binding, reason: &str) {
        self.sticker_event(E::Closed {
            chat_id: k.chat,
            generation: k.generation,
            reason: reason.into(),
        });
    }
    fn sticker_result(&mut self, k: Binding, token: u64, outcome: O) {
        self.sticker_event(E::Delivery {
            chat_id: k.chat,
            generation: k.generation,
            token,
            outcome,
        });
    }
    fn finish_sticker_result(&mut self, k: Binding, token: u64, outcome: O) {
        if !self
            .stickers
            .sends
            .get(&k.chat)
            .is_some_and(|d| d.key == k && d.token == token)
        {
            return;
        }
        if outcome.definitive() {
            if let Some(d) = self.stickers.sends.remove(&k.chat) {
                d.permit.revoke();
            }
        } else if matches!(outcome, O::Unverified(_)) {
            if let Some(d) = self.stickers.sends.get_mut(&k.chat) {
                let old = match &d.phase {
                    Phase::Pending(id) | Phase::Unknown(Some(id)) => Some(*id),
                    _ => None,
                };
                d.phase = Phase::Unknown(old);
                d.permit.revoke();
            }
        }
        self.sticker_result(k, token, outcome);
    }
    fn cancel_sticker_where(&mut self, matching: impl Fn(Binding) -> bool, reason: &str) {
        if self
            .stickers
            .browse
            .as_ref()
            .is_some_and(|b| matching(b.key))
        {
            let b = self.stickers.browse.take().unwrap();
            b.permit.revoke();
            self.take_queued_requests(|r| matches!(r,Request::StickerCheck(k,_,_)if *k==b.key));
            if let Some(c) = b.chosen.filter(|c| c.confirmed) {
                self.sticker_result(b.key, c.review.token, O::Rejected(reason.into()));
            }
            self.sticker_closed(b.key, reason);
        }
        for r in self.take_queued_requests(|r| matches!(r,Request::StickerSend(k,_)if matching(*k)))
        {
            if let Request::StickerSend(k, t) = r {
                self.finish_sticker_result(k, t, O::Rejected(reason.into()));
            }
        }
    }
    pub(super) fn cancel_sticker_scope(&mut self, reason: &str) {
        self.cancel_sticker_where(|_| true, reason)
    }
    pub(super) fn finish_sticker_session(&mut self) {
        self.cancel_sticker_scope("The native session closed before sticker dispatch.");
        let pending: Vec<_> = self
            .stickers
            .sends
            .values()
            .map(|d| (d.key, d.token))
            .collect();
        for (k, t) in pending {
            self.finish_sticker_result(k,t,O::Unverified("The native session closed before sticker delivery was verified. Do not resend.".into()));
            self.stickers.sends.remove(&k.chat);
        }
    }
    pub(super) fn sticker_rights_changed(&mut self) {
        if let Some(b) = self.stickers.browse.as_ref() {
            let k = b.key;
            if !self.sticker_browse_current(k)
                || b.chosen
                    .as_ref()
                    .is_some_and(|c| c.confirmed && !self.sticker_chosen_current(k))
            {
                self.cancel_sticker_where(|x| x == k, "Sticker catalog or permission changed.");
            }
        }
        let stale: Vec<_> = self
            .stickers
            .sends
            .values()
            .filter(|d| {
                matches!(d.phase, Phase::Queued)
                    && (!self.sticker_current(d.key, &d.permit)
                        || self.sticker_authority(d.key.chat)
                            != Some((d.target, d.authority.clone())))
            })
            .map(|d| d.key)
            .collect();
        for k in stale {
            self.cancel_sticker_where(|x| x == k, "Sticker permission changed before submission.");
        }
    }
    pub(super) fn sticker_catalog_changed(&mut self, v: &Value) {
        if kind(&v["sticker_type"]) != "stickerTypeRegular" {
            return;
        }
        let same = |ids: &[i64], count: usize| {
            v["sticker_set_ids"].as_array().is_some_and(|a| {
                a.len() == count
                    && a.iter()
                        .take(MAX_PACKS)
                        .map(native_id)
                        .eq(ids.iter().copied().map(Some))
            })
        };
        // Initial getInstalledStickerSets may itself deliver the first
        // updateInstalledStickerSets. Wait for that correlated initial list;
        // never cancel an initial fetch merely because native state loaded.
        if let Some(b) = self.stickers.browse.as_ref() {
            let k = b.key;
            if b.catalog
                .as_ref()
                .is_some_and(|c| !same(&c.installed_ids, c.native_count))
            {
                self.cancel_sticker_where(
                    |x| x == k,
                    "Installed sticker packs changed. Reopen the picker.",
                );
            }
        }
        let keys: Vec<_> = self
            .stickers
            .sends
            .values()
            .filter(|d| {
                matches!(d.phase, Phase::Queued) && !same(&d.installed_ids, d.native_pack_count)
            })
            .map(|d| d.key)
            .collect();
        for k in keys {
            self.cancel_sticker_where(
                |x| x == k,
                "Installed sticker packs changed before submission.",
            );
        }
    }
    pub(super) fn sticker_file_changed(&mut self, v: &Value) {
        let Some(id) = v["id"].as_i64().and_then(|n| i32::try_from(n).ok()) else {
            return;
        };
        let now = Source::from_file(v);
        let bad = |s: &Source| s.file_id == id && now.as_ref() != Some(s);
        if self
            .stickers
            .browse
            .as_ref()
            .and_then(|b| b.chosen.as_ref())
            .and_then(|c| c.source.as_ref())
            .is_some_and(|s| bad(s))
        {
            self.cancel_sticker_scope("The reviewed sticker's remote identity changed.");
            return;
        }
        let stale: Vec<_> = self
            .stickers
            .sends
            .values()
            .filter(|d| matches!(d.phase, Phase::Queued) && bad(&d.source))
            .map(|d| d.key)
            .collect();
        for k in stale {
            self.cancel_sticker_where(
                |x| x == k,
                "The reviewed sticker's remote identity changed.",
            );
        }
    }
    fn sticker_request(&mut self, k: Binding, step: Step, raw: Value) {
        let Some(b) = self.stickers.browse.as_mut().filter(|b| b.key == k) else {
            return;
        };
        let Some(serial) = b.serial.checked_add(1) else {
            self.cancel_sticker_where(|x| x == k, "Reopen the sticker picker.");
            return;
        };
        b.serial = serial;
        b.pending = Some((step, serial));
        self.take_queued_requests(
            |q| matches!(q,Request::StickerCheck(old,_,s)if *old==k&&*s!=serial),
        );
        self.request(Request::StickerCheck(k, step, serial), raw);
    }
    fn sticker_packs_request(&mut self, k: Binding, step: Step) {
        self.sticker_request(k,step,json!({"@type":"getInstalledStickerSets","sticker_type":{"@type":"stickerTypeRegular"}}));
    }
    fn sticker_pack_request(&mut self, k: Binding, step: Step, id: i64) {
        self.sticker_request(
            k,
            step,
            json!({"@type":"getStickerSet","set_id":id.to_string()}),
        );
    }
    fn show_sticker_packs(&mut self, k: Binding, offset: usize) {
        let Some(b) = self.stickers.browse.as_mut().filter(|b| b.key == k) else {
            return;
        };
        if b.chosen.as_ref().is_some_and(|c| c.confirmed) {
            return;
        }
        let Some(c) = b.catalog.as_mut() else {
            return;
        };
        let Some(p) = page(&c.packs, offset, PACK_PAGE, c.native_count, c.limited) else {
            return;
        };
        c.offset = offset;
        b.pack = None;
        b.chosen = None;
        b.pending = None;
        self.sticker_event(E::Packs {
            chat_id: k.chat,
            generation: k.generation,
            result: Ok(p),
        });
    }
    fn show_sticker_rows(&mut self, k: Binding, id: i64, offset: usize) {
        let allowed = self.sticker_authority(k.chat).is_some();
        let Some(b) = self.stickers.browse.as_mut().filter(|b| b.key == k) else {
            return;
        };
        if b.chosen.as_ref().is_some_and(|c| c.confirmed) {
            return;
        }
        let Some(p) = b.pack.as_mut().filter(|p| p.pack.id == id) else {
            return;
        };
        let choices: Vec<_> = p
            .rows
            .iter()
            .map(|r| {
                let mut c = r.choice.clone();
                c.sendable &= allowed;
                c
            })
            .collect();
        let Some(items) = page(&choices, offset, STICKER_PAGE, p.native_count, p.limited) else {
            return;
        };
        p.offset = offset;
        b.chosen = None;
        self.sticker_event(E::Stickers {
            chat_id: k.chat,
            generation: k.generation,
            pack_id: id,
            result: Ok(items),
        });
    }
    pub(super) fn sticker_command(&mut self, cmd: C) {
        let confirmation = match &cmd {
            C::Confirm {
                chat_id,
                generation,
                token,
                ..
            } => Some((*chat_id, *generation, *token)),
            _ => None,
        };
        // A callback already owned by fresh validation or the native send
        // must settle through that original owner, never a duplicate click.
        let duplicate = confirmation.is_some_and(|(chat, generation, token)| {
            self.stickers
                .sends
                .get(&chat)
                .is_some_and(|d| d.key.generation == generation && d.token == token)
                || self.stickers.browse.as_ref().is_some_and(|b| {
                    b.key.chat == chat
                        && b.key.generation == generation
                        && b.chosen
                            .as_ref()
                            .is_some_and(|c| c.confirmed && c.review.token == token)
                })
        });
        self.sticker_rights_changed();
        if duplicate {
            return;
        }
        let (chat, generation) = match &cmd {
            C::Open {
                chat_id,
                generation,
                ..
            }
            | C::PagePacks {
                chat_id,
                generation,
                ..
            }
            | C::OpenPack {
                chat_id,
                generation,
                ..
            }
            | C::PageStickers {
                chat_id,
                generation,
                ..
            }
            | C::Review {
                chat_id,
                generation,
                ..
            }
            | C::Confirm {
                chat_id,
                generation,
                ..
            }
            | C::Close {
                chat_id,
                generation,
            } => (*chat_id, *generation),
        };
        if matches!(&cmd, C::Close { .. }) {
            self.cancel_sticker_where(
                |k| k.chat == chat && k.generation == generation,
                "Sticker picker closed before submission.",
            );
            return;
        }
        if let C::Open { permit, .. } = cmd {
            let k = Binding {
                chat,
                generation,
                view: self.view.generation,
            };
            if generation <= self.stickers.latest
                || !permit.binds(chat, generation)
                || !self.sticker_context(chat)
                || self.send_busy(chat)
                || self.stickers.active()
                || self.stickers.sends.len() >= MAX_SENDS
            {
                permit.revoke();
                self.sticker_closed(k, "Sticker catalog is unavailable in the current context.");
                return;
            }
            self.stickers.latest = generation;
            self.invalidate_receipt_context();
            self.invalidate_content_context();
            self.stop_typing();
            self.clear_incoming_typing();
            self.suspend_sponsored_scope();
            self.export_epoch = self.export_epoch.wrapping_add(1);
            self.stickers.browse = Some(Browse {
                key: k,
                permit,
                serial: 0,
                pending: None,
                catalog: None,
                pack: None,
                chosen: None,
            });
            self.sticker_packs_request(k, Step::Packs);
            return;
        }
        let Some(k) = self.stickers.browse.as_ref().map(|b| b.key).filter(|k| {
            k.chat == chat && k.generation == generation && self.sticker_browse_current(*k)
        }) else {
            if let Some((chat, generation, token)) = confirmation {
                self.sticker_result(
                    Binding {
                        chat,
                        generation,
                        view: self.view.generation,
                    },
                    token,
                    O::Rejected("The reviewed sticker is no longer current.".into()),
                );
            }
            return;
        };
        if self
            .stickers
            .browse
            .as_ref()
            .and_then(|b| b.chosen.as_ref())
            .is_some_and(|c| c.confirmed)
        {
            if let Some((_, _, token)) = confirmation {
                self.sticker_result(
                    k,
                    token,
                    O::Rejected("This sticker confirmation is stale.".into()),
                );
            }
            return;
        }
        match cmd {
            C::PagePacks { offset, .. } => self.show_sticker_packs(k, offset),
            C::OpenPack { pack_id, .. } => {
                if !self
                    .stickers
                    .browse
                    .as_ref()
                    .and_then(|b| b.catalog.as_ref())
                    .is_some_and(|c| {
                        on_page(&c.packs, c.offset, PACK_PAGE)
                            .iter()
                            .any(|p| p.id == pack_id)
                    })
                {
                    return;
                }
                let b = self.stickers.browse.as_mut().unwrap();
                b.pack = None;
                b.chosen = None;
                self.sticker_pack_request(k, Step::Pack(pack_id), pack_id);
            }
            C::PageStickers {
                pack_id, offset, ..
            } => self.show_sticker_rows(k, pack_id, offset),
            C::Review {
                pack_id,
                sticker_id,
                ..
            } => {
                let Some((pack, row)) = self
                    .stickers
                    .browse
                    .as_ref()
                    .and_then(|b| b.pack.as_ref())
                    .filter(|p| p.pack.id == pack_id)
                    .and_then(|p| {
                        on_page(&p.rows, p.offset, STICKER_PAGE)
                            .iter()
                            .find(|r| r.choice.id == sticker_id)
                            .map(|r| (p.pack.clone(), r.clone()))
                    })
                else {
                    return;
                };
                let Some(token) = self.next.checked_add(1).filter(|n| *n <= i32::MAX as u64) else {
                    return;
                };
                self.next = token;
                let authority = self.sticker_authority(chat);
                let mut choice = row.choice;
                choice.sendable &= authority.is_some();
                let cached = FileTransfer::from_file(&row.file).and_then(|t| {
                    (!t.download_active && t.download_completed)
                        .then(|| {
                            LocalMedia::verify(&self.options.data_dir.join("files"), &row.file, &t)
                        })
                        .flatten()
                        .map(|proof| Cached {
                            file_id: t.id,
                            proof,
                        })
                });
                let explanation = if row.source.is_none() {
                    Some("No verified reusable remote sticker file. Sending is unavailable.".into())
                } else if authority.is_none() {
                    Some("Permission to send stickers in this chat is not verified.".into())
                } else {
                    None
                };
                let review = Review {
                    pack,
                    choice,
                    token,
                    cached,
                    explanation,
                };
                self.stickers.browse.as_mut().unwrap().chosen = Some(Chosen {
                    review: review.clone(),
                    source: row.source,
                    authority,
                    confirmed: false,
                    chat_proof: None,
                });
                self.sticker_event(E::Review {
                    chat_id: chat,
                    generation,
                    result: Ok(review),
                });
            }
            C::Confirm { token, permit, .. } => {
                let allowed = self.stickers.browse.as_ref().is_some_and(|b| {
                    b.permit.matches(&permit)
                        && b.chosen.as_ref().is_some_and(|c| {
                            c.review.token == token
                                && c.review.choice.sendable
                                && c.source.is_some()
                                && c.authority.is_some()
                                && c.authority == self.sticker_authority(chat)
                        })
                });
                if !allowed {
                    self.sticker_result(
                        k,
                        token,
                        O::Rejected("Sticker choice or permission is no longer verified.".into()),
                    );
                    return;
                }
                self.stickers
                    .browse
                    .as_mut()
                    .unwrap()
                    .chosen
                    .as_mut()
                    .unwrap()
                    .confirmed = true;
                self.sticker_result(k, token, O::Submitting);
                self.sticker_packs_request(k, Step::ConfirmPacks);
            }
            _ => {}
        }
    }
    pub(super) fn sticker_check_reply(&mut self, k: Binding, step: Step, serial: u64, v: &Value) {
        if !self
            .stickers
            .browse
            .as_ref()
            .is_some_and(|b| b.key == k && b.pending == Some((step, serial)))
        {
            return;
        }
        self.stickers.browse.as_mut().unwrap().pending = None;
        if !self.sticker_browse_current(k) {
            self.cancel_sticker_where(|x| x == k, "Sticker catalog scope changed.");
            return;
        }
        if matches!(step, Step::Packs) {
            if let Some(c) = parse_catalog(v) {
                self.stickers.browse.as_mut().unwrap().catalog = Some(c);
                self.show_sticker_packs(k, 0);
            } else {
                self.sticker_event(E::Packs {
                    chat_id: k.chat,
                    generation: k.generation,
                    result: Err("Installed sticker packs are unavailable.".into()),
                });
            }
            return;
        }
        if let Step::Pack(id) = step {
            if let Some(p) = parse_pack(id, v) {
                self.stickers.browse.as_mut().unwrap().pack = Some(p);
                self.show_sticker_rows(k, id, 0);
            } else {
                self.sticker_event(E::Stickers {
                    chat_id: k.chat,
                    generation: k.generation,
                    pack_id: id,
                    result: Err("The installed regular pack is unavailable.".into()),
                });
            }
            return;
        }
        if !self.sticker_chosen_current(k) || kind(v) == "error" {
            self.cancel_sticker_where(
                |x| x == k,
                "Fresh sticker permission or source could not be verified.",
            );
            return;
        }
        let c = self
            .stickers
            .browse
            .as_ref()
            .unwrap()
            .chosen
            .as_ref()
            .unwrap();
        let pack_id = c.review.pack.id;
        let target = c.authority.as_ref().unwrap().0;
        let reject = |s: &mut Self| {
            s.cancel_sticker_where(
                |x| x == k,
                "The reviewed sticker or native permission changed.",
            )
        };
        match step {
            Step::ConfirmPacks => {
                let Some(catalog) =
                    parse_catalog(v).filter(|c| c.packs.iter().any(|p| p.id == pack_id))
                else {
                    return reject(self);
                };
                self.stickers.browse.as_mut().unwrap().catalog = Some(catalog);
                self.sticker_pack_request(k, Step::ConfirmPack, pack_id);
            }
            Step::ConfirmPack => {
                let same = parse_pack(pack_id, v).is_some_and(|p| {
                    p.pack == c.review.pack
                        && p.rows
                            .iter()
                            .any(|r| r.choice == c.review.choice && r.source == c.source)
                });
                if !same {
                    return reject(self);
                }
                self.sticker_request(k, Step::Chat, json!({"@type":"getChat","chat_id":k.chat}));
            }
            Step::Chat => {
                let Some(proof) = self
                    .access
                    .reviewed_media_fresh_chat(k.chat, target, MEDIA, v)
                else {
                    return reject(self);
                };
                self.stickers
                    .browse
                    .as_mut()
                    .unwrap()
                    .chosen
                    .as_mut()
                    .unwrap()
                    .chat_proof = Some(proof);
                match target {
                    Target::Saved(_) => self.queue_sticker(k),
                    Target::User(i) => self.sticker_request(
                        k,
                        Step::Target,
                        json!({"@type":"getUser","user_id":i}),
                    ),
                    Target::Basic(i) => self.sticker_request(
                        k,
                        Step::Target,
                        json!({"@type":"getBasicGroup","basic_group_id":i}),
                    ),
                    Target::Super(i) => self.sticker_request(
                        k,
                        Step::Target,
                        json!({"@type":"getSupergroup","supergroup_id":i}),
                    ),
                }
            }
            Step::Target => {
                if let Target::User(i) = target {
                    if !self.access.delivery_fresh_user(i, v) {
                        return reject(self);
                    }
                    self.sticker_request(
                        k,
                        Step::Private,
                        json!({"@type":"canSendMessageToUser","user_id":i,"only_local":false}),
                    );
                } else if c.chat_proof.as_ref().is_some_and(|p| {
                    self.access
                        .reviewed_media_fresh_group(k.chat, target, MEDIA, v, p)
                }) {
                    self.queue_sticker(k);
                } else {
                    reject(self);
                }
            }
            Step::Private => {
                if matches!(target, Target::User(_)) && kind(v) == "canSendMessageToUserResultOk" {
                    self.queue_sticker(k)
                } else {
                    reject(self)
                }
            }
            _ => {}
        }
    }
    fn queue_sticker(&mut self, k: Binding) {
        if !self.sticker_chosen_current(k) || self.stickers.sends.contains_key(&k.chat) {
            self.cancel_sticker_where(|x| x == k, "The sticker review expired.");
            return;
        }
        let b = self.stickers.browse.take().unwrap();
        let c = b.chosen.unwrap();
        let (target, authority) = c.authority.unwrap();
        let catalog = b.catalog.unwrap();
        let d = Delivery {
            key: k,
            token: c.review.token,
            permit: b.permit,
            target,
            authority,
            pack: c.review.pack,
            choice: c.review.choice,
            source: c.source.unwrap(),
            installed_ids: catalog.installed_ids,
            native_pack_count: catalog.native_count,
            phase: Phase::Queued,
        };
        let raw = wire(&d);
        let token = d.token;
        self.stickers.sends.insert(k.chat, d);
        self.request(Request::StickerSend(k, token), raw);
    }
    pub(super) fn allow_native_sticker_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let owner = tag.and_then(|t| self.pending.get(&t));
        match owner {
            Some(Request::StickerCheck(k, step, serial)) => {
                let (k, step, serial) = (*k, *step, *serial);
                let allowed = self.sticker_browse_current(k)
                    && self
                        .stickers
                        .browse
                        .as_ref()
                        .is_some_and(|b| b.pending == Some((step, serial)))
                    && match step {
                        Step::Packs | Step::ConfirmPacks => {
                            kind(raw) == "getInstalledStickerSets"
                                && kind(&raw["sticker_type"]) == "stickerTypeRegular"
                        }
                        Step::Pack(id) => {
                            kind(raw) == "getStickerSet" && native_id(&raw["set_id"]) == Some(id)
                        }
                        Step::ConfirmPack => {
                            kind(raw) == "getStickerSet"
                                && self
                                    .stickers
                                    .browse
                                    .as_ref()
                                    .and_then(|b| b.chosen.as_ref())
                                    .is_some_and(|c| {
                                        native_id(&raw["set_id"]) == Some(c.review.pack.id)
                                    })
                        }
                        Step::Chat => {
                            kind(raw) == "getChat" && raw["chat_id"].as_i64() == Some(k.chat)
                        }
                        Step::Target | Step::Private => self
                            .stickers
                            .browse
                            .as_ref()
                            .and_then(|b| b.chosen.as_ref())
                            .and_then(|c| c.authority.as_ref())
                            .is_some_and(|(t, _)| match (step, t) {
                                (Step::Target, Target::User(i)) => {
                                    kind(raw) == "getUser" && raw["user_id"].as_i64() == Some(*i)
                                }
                                (Step::Target, Target::Basic(i)) => {
                                    kind(raw) == "getBasicGroup"
                                        && raw["basic_group_id"].as_i64() == Some(*i)
                                }
                                (Step::Target, Target::Super(i)) => {
                                    kind(raw) == "getSupergroup"
                                        && raw["supergroup_id"].as_i64() == Some(*i)
                                }
                                (Step::Private, Target::User(i)) => {
                                    kind(raw) == "canSendMessageToUser"
                                        && raw["user_id"].as_i64() == Some(*i)
                                        && raw["only_local"] == false
                                }
                                _ => false,
                            }),
                    };
                if !allowed {
                    self.pending.remove(&tag.unwrap());
                    if self
                        .stickers
                        .browse
                        .as_ref()
                        .is_some_and(|b| b.key == k && b.pending == Some((step, serial)))
                    {
                        self.cancel_sticker_where(
                            |x| x == k,
                            "Sticker review changed before native validation.",
                        );
                    }
                }
                allowed
            }
            Some(Request::StickerSend(k, token)) => {
                let (k, token) = (*k, *token);
                let Some(d) =
                    self.stickers.sends.get(&k.chat).filter(|d| {
                        d.key == k && d.token == token && matches!(d.phase, Phase::Queued)
                    })
                else {
                    return false;
                };
                let mut expected = wire(d);
                expected["@extra"] = raw["@extra"].clone();
                let allowed = expected == *raw
                    && self.sticker_current(k, &d.permit)
                    && self.sticker_authority(k.chat) == Some((d.target, d.authority.clone()));
                if allowed {
                    self.stickers.sends.get_mut(&k.chat).unwrap().phase = Phase::Wire {
                        early: HashMap::new(),
                        conflict: false,
                    };
                } else {
                    self.pending.remove(&tag.unwrap());
                    self.finish_sticker_result(
                        k,
                        token,
                        O::Rejected(
                            "Sticker permission or identity changed before native submission."
                                .into(),
                        ),
                    );
                }
                allowed
            }
            _ => {
                !matches!(kind(raw), "getInstalledStickerSets" | "getStickerSet")
                    && !(kind(raw) == "sendMessage"
                        && kind(&raw["input_message_content"]) == "inputMessageSticker")
            }
        }
    }
    pub(super) fn sticker_send_reply(&mut self, k: Binding, token: u64, v: &Value) {
        let Some(d) = self
            .stickers
            .sends
            .get_mut(&k.chat)
            .filter(|d| d.key == k && d.token == token)
        else {
            return;
        };
        let Phase::Wire { early, conflict } = &d.phase else {
            return;
        };
        if kind(v) == "error" {
            if early.is_empty() && !*conflict {
                self.finish_sticker_result(k, token, O::Rejected(error(v)));
            } else {
                self.finish_sticker_result(
                    k,
                    token,
                    O::Unverified("Conflicting native sticker result. Do not resend.".into()),
                );
            }
            return;
        }
        let id = number(&v["id"]);
        if !pending_id(id)
            || !message_matches(d, v)
            || kind(&v["sending_state"]) != "messageSendingStatePending"
            || v["sending_state"]["sending_id"].as_u64() != Some(token)
        {
            self.finish_sticker_result(
                k,
                token,
                O::Unverified("Sticker submission cannot be correlated. Do not resend.".into()),
            );
            return;
        }
        let Phase::Wire { early, conflict } = std::mem::replace(&mut d.phase, Phase::Pending(id))
        else {
            unreachable!()
        };
        if conflict {
            self.finish_sticker_result(
                k,
                token,
                O::Unverified("Conflicting native sticker events. Do not resend.".into()),
            );
        } else if let Some(o) = early.get(&id) {
            self.finish_sticker_result(k, token, o.clone());
        } else {
            self.sticker_result(k, token, O::Pending);
        }
    }
    pub(super) fn sticker_deleted(&mut self, v: &Value) {
        if v["from_cache"] != false || v["is_permanent"] != true {
            return;
        }
        let chat = number(&v["chat_id"]);
        let Some(d) = self.stickers.sends.get(&chat) else {
            return;
        };
        let Phase::Pending(id) = &d.phase else {
            return;
        };
        if v["message_ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|x| number(x) == *id))
        {
            self.finish_sticker_result(d.key,d.token,O::Unverified("The pending sticker disappeared before a verified terminal result. Do not resend.".into()));
        }
    }
    pub(super) fn sticker_delivery(&mut self, v: &Value) -> bool {
        let chat = number(&v["message"]["chat_id"]);
        let old = number(&v["old_message_id"]);
        let Some(d) = self.stickers.sends.get_mut(&chat) else {
            return false;
        };
        let (k, t) = (d.key, d.token);
        let outcome = terminal(d, v);
        match &mut d.phase {
            Phase::Wire { early, conflict } if pending_id(old) && outcome.is_some() => {
                let o = outcome.unwrap();
                if let Some(prev) = early.get(&old) {
                    *conflict |= prev != &o;
                } else if early.len() < MAX_EARLY {
                    early.insert(old, o);
                } else {
                    *conflict = true;
                }
                true
            }
            Phase::Pending(id) | Phase::Unknown(Some(id)) if *id == old => {
                if let Some(o) = outcome {
                    self.finish_sticker_result(k, t, o);
                } else {
                    self.finish_sticker_result(
                        k,
                        t,
                        O::Unverified(
                            "The native sticker terminal identity changed. Do not resend.".into(),
                        ),
                    );
                }
                true
            }
            _ => false,
        }
    }
}
