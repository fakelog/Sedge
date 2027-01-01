//! TDLib 1.8.66 sponsored messages. These IDs and visibility permits are
//! deliberately distinct from ordinary history, unread and read receipts.
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
const MIN_ID_EXCLUSIVE: i64 = (i32::MAX as i64) << 20;
const MAX_ID: i64 = 1 << 51;
pub(crate) const MAX_ROWS: usize = 128;
pub(crate) const CACHE_AGE: Duration = Duration::from_secs(300);
const PAINT_AGE: Duration = Duration::from_secs(1);
/// MessageId::is_valid_sponsored in the signed TDLib source uses a disjoint
/// local-ID interval, not ordinary server IDs or scheduled IDs.
pub(crate) fn is_sponsored_id(id: i64) -> bool {
    id > MIN_ID_EXCLUSIVE && id <= MAX_ID && id & 7 == 2
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Target {
    pub chat_id: i64,
    pub view_generation: u64,
    pub ui_generation: u64,
    pub message_id: i64,
}
/// Lifetime of an actual foreground channel surface (or its own reviewed
/// button dialog). Revocation is immediate even if the actor mailbox is full.
#[derive(Clone)]
pub struct BindingPermit {
    chat_id: i64,
    view_generation: u64,
    ui_generation: u64,
    live: Arc<AtomicBool>,
}
impl BindingPermit {
    pub fn new(chat_id: i64, view_generation: u64, ui_generation: u64) -> Self {
        Self {
            chat_id,
            view_generation,
            ui_generation,
            live: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn revoke(&self) {
        self.live.store(false, Ordering::Release);
    }
    /// Lets the UI distinguish an explicitly denied/revoked bind from a
    /// native list failure. This observation cannot restore or claim a lease.
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
    pub(crate) fn current(&self, chat: i64, view: u64, ui: u64) -> bool {
        self.chat_id == chat
            && self.view_generation == view
            && self.ui_generation == ui
            && self.is_live()
    }
}
/// A short-lived, revocable proof supplied only after a full foreground paint.
/// The actor must claim it at the actual one-request transport boundary.
#[derive(Clone)]
pub struct Permit {
    target: Target,
    serial: u64,
    issued: Instant,
    live: Arc<AtomicBool>,
}
impl Permit {
    pub fn new(target: Target, serial: u64) -> Self {
        Self {
            target,
            serial,
            issued: Instant::now(),
            live: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn target(&self) -> Target {
        self.target
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub fn revoke(&self) {
        self.live.store(false, Ordering::Release);
    }
    pub(crate) fn is_live(&self, now: Instant) -> bool {
        self.serial > 0
            && now.saturating_duration_since(self.issued) < PAINT_AGE
            && self.live.load(Ordering::Acquire)
    }
    pub(crate) fn claim(&self, now: Instant) -> bool {
        self.is_live(now) && self.live.swap(false, Ordering::AcqRel)
    }
}

/// Separate revocable one-shot lease minted only by an explicitly confirmed
/// action button, never by a painted body or a fetched native list.
#[derive(Clone)]
pub struct ClickPermit(Permit);
impl ClickPermit {
    pub fn new(target: Target, serial: u64) -> Self {
        Self(Permit::new(target, serial))
    }
    pub fn revoke(&self) {
        self.0.revoke()
    }
    pub(crate) fn matches(&self, t: Target, serial: u64, now: Instant) -> bool {
        self.0.target() == t && self.0.serial() == serial && self.0.is_live(now)
    }
    pub(crate) fn claim(&self, now: Instant) -> bool {
        self.0.claim(now)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TextAd {
    pub title: String,
    pub text: String,
    pub sponsor_info: String,
    pub additional_info: String,
    pub button_text: String,
    /// Canonical, reviewable HTTPS only. Deep links/media and other URL
    /// schemes remain unsupported, not silently passed to a desktop handler.
    pub url: Option<String>,
}
#[derive(Clone, PartialEq, Eq)]
pub enum Content {
    Text(TextAd),
    Unsupported,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Row {
    pub target: Target,
    pub recommended: bool,
    pub can_be_reported: bool,
    pub content: Content,
    pub expires_at: Instant,
}
impl Row {
    pub fn text(&self) -> Option<&TextAd> {
        if let Content::Text(text) = &self.content {
            Some(text)
        } else {
            None
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Feed {
    pub messages_between: usize,
    pub rows: Vec<Row>,
    pub expires_at: Instant,
}
/// Attach ads to ordinary-list row indices (without adding an ordinary
/// Message or changing scroll/history/search identity). Native order begins
/// at the newest boundary; older slots must have at least the native spacing.
pub fn placements(ordinary_count: usize, feed: &Feed) -> Vec<(usize, usize)> {
    if ordinary_count == 0 {
        return Vec::new();
    }
    if feed.messages_between == 0 {
        return (!feed.rows.is_empty())
            .then_some((ordinary_count - 1, 0))
            .into_iter()
            .collect();
    }
    feed.rows
        .iter()
        .enumerate()
        .map_while(|(ad, _)| {
            let distance = ad.checked_mul(feed.messages_between)?;
            Some((ordinary_count.checked_sub(distance.checked_add(1)?)?, ad))
        })
        .collect()
}
pub enum Command {
    Bind {
        chat_id: i64,
        view_generation: u64,
        ui_generation: u64,
        permit: BindingPermit,
    },
    Unbind {
        chat_id: i64,
        view_generation: u64,
        ui_generation: u64,
    },
    Refresh {
        chat_id: i64,
        view_generation: u64,
        ui_generation: u64,
    },
    View {
        target: Target,
        permit: Permit,
    },
    /// A deliberate, reviewed action button activation, not a title, embedded
    /// text link, media click, preview or automatic navigation.
    Click {
        target: Target,
        serial: u64,
        url: String,
        permit: ClickPermit,
    },
}
#[derive(Clone)]
pub enum Event {
    /// Actual native channel-open capability, not an ad request or display.
    Scope { chat_id: i64, view_generation: u64 },
    Feed {
        chat_id: i64,
        view_generation: u64,
        ui_generation: u64,
        feed: Result<Feed, String>,
    },
    ViewDisposition {
        target: Target,
        serial: u64,
        dispatched: bool,
    },
    /// Release only the exact reviewed URL to the requesting UI button after
    /// the native click is physically selected (or was already reported).
    /// This is not a browser-load or server-count acknowledgment.
    LinkDisposition {
        target: Target,
        serial: u64,
        result: Result<String, String>,
    },
}
fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or("")
}
fn bounded(v: &Value, cap: usize) -> Option<String> {
    let v = v.as_str()?;
    (v.len() <= cap && !v.chars().any(|c| c.is_control() && c != '\n' && c != '\t'))
        .then(|| v.to_owned())
}
fn canonical_https(raw: &str) -> Option<String> {
    if raw.len() > 4096
        || !raw.starts_with("https://")
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    let host = match url.host()? {
        url::Host::Domain(host) => host,
        _ => return None,
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !host.contains('.')
        || host.ends_with('.')
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || host == "localhost"
    {
        return None;
    }
    // Normal Telegram links should eventually open through an in-app deep
    // link handler, not through an unrelated browser or custom scheme.
    let telegram = [
        "telegram.org",
        "telegram.me",
        "telegram.dog",
        "t.me",
        "telegra.ph",
        "te.legra.ph",
        "graph.org",
        "fragment.com",
        "telesco.pe",
    ];
    if telegram
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
    {
        return None;
    }
    Some(url.to_string())
}
fn project_text(v: &Value) -> Option<TextAd> {
    let content = &v["content"];
    let sponsor = &v["sponsor"];
    let formatted = &content["text"];
    if kind(content) != "messageText"
        || kind(sponsor) != "advertisementSponsor"
        // Signed TDLib 1.8.66 tl_json_converter.cpp:55–84 omits null
        // custom object pointers; optional native photo/linkPreview fields
        // are legitimately absent or null, unlike primitive fields.
        || !sponsor["photo"].is_null()
        || !content["link_preview"].is_null()
        || kind(formatted) != "formattedText"
        || !formatted["entities"].is_array()
    {
        return None;
    }
    let formatting = crate::formatting::parse(formatted);
    if matches!(formatting, crate::TextFormatting::Invalid) || formatting.has_spoiler() {
        return None;
    }
    let title = bounded(&v["title"], 512)?;
    let text = bounded(&formatted["text"], 8192)?;
    let button_text = bounded(&v["button_text"], 256)?;
    if title.trim().is_empty() || text.trim().is_empty() || button_text.trim().is_empty() {
        return None;
    }
    Some(TextAd {
        title,
        text,
        button_text,
        sponsor_info: bounded(&sponsor["info"], 8192)?,
        additional_info: bounded(&v["additional_info"], 8192)?,
        url: canonical_https(sponsor["url"].as_str()?),
    })
}
pub(crate) fn project(
    chat: i64,
    generation: u64,
    ui_generation: u64,
    v: &Value,
    now: Instant,
    mut expiry: impl FnMut(i64) -> Option<Instant>,
) -> Result<Feed, &'static str> {
    const INVALID: &str = "Telegram returned an unsupported sponsored-message list.";
    if kind(v) != "sponsoredMessages" {
        return Err(INVALID);
    }
    let spacing =
        usize::try_from(v["messages_between"].as_i64().ok_or(INVALID)?).map_err(|_| INVALID)?;
    if spacing > i32::MAX as usize {
        return Err(INVALID);
    }
    let list = v["messages"]
        .as_array()
        .filter(|a| a.len() <= MAX_ROWS)
        .ok_or(INVALID)?;
    let mut seen = HashSet::new();
    let mut rows = Vec::with_capacity(list.len());
    let mut expires_at = now + CACHE_AGE;
    for v in list {
        let id = v["message_id"]
            .as_i64()
            .filter(|id| is_sponsored_id(*id) && seen.insert(*id))
            .ok_or(INVALID)?;
        if kind(v) != "sponsoredMessage" {
            return Err(INVALID);
        }
        let row_expiry = expiry(id).ok_or("The sponsored-message cache limit was reached.")?;
        expires_at = expires_at.min(row_expiry);
        rows.push(Row {
            target: Target {
                chat_id: chat,
                view_generation: generation,
                ui_generation,
                message_id: id,
            },
            recommended: v["is_recommended"].as_bool().ok_or(INVALID)?,
            can_be_reported: v["can_be_reported"].as_bool().ok_or(INVALID)?,
            content: project_text(v)
                .map(Content::Text)
                .unwrap_or(Content::Unsupported),
            expires_at: row_expiry,
        });
    }
    Ok(Feed {
        messages_between: spacing,
        rows,
        expires_at,
    })
}
