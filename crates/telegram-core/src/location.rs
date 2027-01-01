//! Manually reviewed, ordinary static points only. Never request the device's
//! location, invoke map services, inspect hidden coordinates or track a peer.
use serde_json::{Value, json};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Point {
    latitude: i32,
    longitude: i32,
}
impl fmt::Debug for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Point(redacted)")
    }
}
fn parse(value: &str, limit: i32) -> Option<i32> {
    let (sign, body) = if let Some(s) = value.strip_prefix('-') {
        (-1, s)
    } else {
        (1, value)
    };
    if body.is_empty() || body.len() > 12 {
        return None;
    }
    let (whole, fraction) = body
        .split_once('.')
        .map_or((body, None), |(w, f)| (w, Some(f)));
    if whole.is_empty() || whole.len() > 3 || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut n = whole.parse::<i32>().ok()?.checked_mul(1_000_000)?;
    if let Some(f) = fraction {
        if f.is_empty() || f.len() > 6 || !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        n = n.checked_add(
            f.parse::<i32>()
                .ok()?
                .checked_mul(10_i32.pow(6 - f.len() as u32))?,
        )?;
    }
    (n <= limit * 1_000_000).then_some(n * sign)
}
fn decimal(n: i32) -> String {
    let abs = n.abs();
    let mut out = format!(
        "{}{}.{:06}",
        if n < 0 { "-" } else { "" },
        abs / 1_000_000,
        abs % 1_000_000
    );
    while out.ends_with('0') {
        out.pop();
    }
    if out.ends_with('.') {
        out.pop();
    }
    out
}
impl Point {
    pub fn parse(latitude: &str, longitude: &str) -> Option<Self> {
        Some(Self {
            latitude: parse(latitude, 90)?,
            longitude: parse(longitude, 180)?,
        })
    }
    pub fn latitude(self) -> String {
        decimal(self.latitude)
    }
    pub fn longitude(self) -> String {
        decimal(self.longitude)
    }
    pub(crate) fn content(self) -> Value {
        json!({"@type":"inputMessageLocation","location":{"@type":"location",
            "latitude":f64::from(self.latitude)/1_000_000.,"longitude":f64::from(self.longitude)/1_000_000.,"horizontal_accuracy":0.}})
    }
    pub(crate) fn matches(self, r: Received) -> bool {
        r.lat() == f64::from(self.latitude) / 1_000_000.
            && r.lon() == f64::from(self.longitude) / 1_000_000.
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Received {
    latitude: u64,
    longitude: u64,
}
impl fmt::Debug for Received {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Received(static location redacted)")
    }
}
impl Received {
    pub fn labels(self) -> (String, String) {
        (format!("{:?}", self.lat()), format!("{:?}", self.lon()))
    }
    fn lat(self) -> f64 {
        f64::from_bits(self.latitude)
    }
    fn lon(self) -> f64 {
        f64::from_bits(self.longitude)
    }
    fn from_content(v: &Value) -> Option<Self> {
        if v["@type"] != "messageLocation" {
            return None;
        }
        let p = &v["location"];
        if p["@type"] != "location" {
            return None;
        }
        let lat = p["latitude"].as_f64()?;
        let lon = p["longitude"].as_f64()?;
        let accuracy = p["horizontal_accuracy"].as_f64()?;
        ((-90. ..=90.).contains(&lat)
            && (-180. ..=180.).contains(&lon)
            && accuracy.is_finite()
            && accuracy >= 0.)
            .then_some(Self {
                latitude: lat.to_bits(),
                longitude: lon.to_bits(),
            })
    }
    pub(crate) fn from_message(v: &Value) -> Option<Self> {
        if v["@type"] != "message"
            || v["can_be_saved"] != true
            || v["is_channel_post"] != false
            || v["is_outgoing"].as_bool().is_none()
            || v["paid_message_star_count"].as_i64() != Some(0)
            || v["is_paid_star_suggested_post"] != false
            || v["is_paid_gram_suggested_post"] != false
            || [
                "sending_state",
                "scheduling_state",
                "topic_id",
                "restriction_info",
                "suggested_post_info",
            ]
            .iter()
            .any(|k| !v[k].is_null())
            || !crate::media::ordinary_media_lifetime(v)
            || crate::media::unavailable_message_reason(v).is_some()
        {
            return None;
        }
        let id = v["id"].as_i64()?;
        if !crate::read_receipts::server_message_id(id) {
            return None;
        }
        Self::from_content(&v["content"])
    }
    pub(crate) fn outgoing_content(v: &Value) -> Option<Self> {
        Self::from_content(&v["content"])
    }
}
#[derive(Clone)]
pub struct Review {
    chat: i64,
    generation: u64,
    point: Point,
    state: Arc<AtomicU8>,
}
impl fmt::Debug for Review {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Review(static location redacted)")
    }
}
impl Review {
    pub fn new(chat: i64, generation: u64, point: Point) -> Option<Self> {
        (chat != 0 && chat.unsigned_abs() < (1u64 << 53) && generation != 0).then(|| Self {
            chat,
            generation,
            point,
            state: Arc::new(AtomicU8::new(0)),
        })
    }
    pub fn chat(&self) -> i64 {
        self.chat
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn point(&self) -> Point {
        self.point
    }
    pub fn same(&self, r: &Self) -> bool {
        Arc::ptr_eq(&self.state, &r.state)
    }
    pub fn revoke(&self) {
        let _ = self
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
    }
    pub fn live(&self) -> bool {
        self.state.load(Ordering::Acquire) == 0
    }
    pub(crate) fn claim(&self) -> bool {
        self.state
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}
pub enum Command {
    Review(Review),
    Confirm(Review),
}
#[derive(Clone)]
pub enum Status {
    Ready { recipient: String },
    Rejected,
    Sent,
    Unknown,
}
#[derive(Clone)]
pub struct Event {
    pub review: Review,
    pub status: Status,
}
