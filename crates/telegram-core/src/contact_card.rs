//! A manually reviewed basic Contact payload. No device contacts, TDLib user
//! IDs, vCards, phone actions, lookup, import, or privacy changes enter it.
use serde_json::{Value, json};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    first: String,
    last: String,
    phone: String,
}
impl fmt::Debug for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactCard(redacted)")
    }
}
fn safe_name(value: &str, optional: bool) -> bool {
    (optional||!value.is_empty())&&value.trim()==value&&value.chars().count()<=64
        && !value.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}
fn phone(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('+') else {
        return false;
    };
    (7..=15).contains(&digits.len())
        && digits.as_bytes()[0] != b'0'
        && digits.bytes().all(|b| b.is_ascii_digit())
}
impl Card {
    pub fn manual(first: &str, last: &str, number: &str) -> Option<Self> {
        if !safe_name(first, false) || !safe_name(last, true) || !phone(number) {
            return None;
        }
        Some(Self {
            first: first.into(),
            last: last.into(),
            phone: number.into(),
        })
    }
    pub fn first_name(&self) -> &str {
        &self.first
    }
    pub fn last_name(&self) -> &str {
        &self.last
    }
    pub fn phone_number(&self) -> &str {
        &self.phone
    }
    pub(crate) fn input(&self) -> Value {
        json!({"@type":"inputMessageContact","contact":{"@type":"contact","phone_number":self.phone,"first_name":self.first,"last_name":self.last,"vcard":"","user_id":0}})
    }
    fn native(raw: &Value) -> Option<Self> {
        if raw["@type"] != "contact" {
            return None;
        }
        let number = raw["phone_number"].as_str()?;
        // TDLib transports international digits with or without the
        // presentation plus. Never infer a local country, prefix or identity.
        let normalized = if number.starts_with('+') {
            number.to_owned()
        } else {
            format!("+{number}")
        };
        Self::manual(
            raw["first_name"].as_str()?,
            raw["last_name"].as_str()?,
            &normalized,
        )
    }
    pub(crate) fn matches_native(&self, content: &Value) -> bool {
        content["@type"] == "messageContact"
            && content["contact"]["vcard"].as_str() == Some("")
            && Self::native(&content["contact"]).as_ref() == Some(self)
        // Telegram may associate a native result with a user. It never
        // changes the locally reviewed input user_id:0 or becomes an action.
    }
}

/// Current loaded ordinary contact display only. Extra native vCard or user
/// identity is never projected, even if it exists in a received Contact.
#[derive(Clone, PartialEq, Eq)]
pub struct Received(Card);
impl fmt::Debug for Received {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReceivedContactCard(redacted)")
    }
}
impl Received {
    pub fn card(&self) -> &Card {
        &self.0
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture(raw: &Value) -> Option<Self> {
        Self::from_message(raw)
    }
    pub(crate) fn from_message(raw: &Value) -> Option<Self> {
        let id = raw["id"].as_i64()?;
        if raw["@type"] != "message"
            || !crate::read_receipts::server_message_id(id)
            || crate::sponsored::is_sponsored_id(id)
            || raw["is_channel_post"] != false
            || raw["is_outgoing"].as_bool().is_none()
            || raw["can_be_saved"] != true
            || !raw["topic_id"].is_null()
            || !raw["sending_state"].is_null()
            || !raw["scheduling_state"].is_null()
            || !raw["restriction_info"].is_null()
            || !raw["suggested_post_info"].is_null()
            || !crate::media::ordinary_media_lifetime(raw)
            || crate::media::unavailable_message_reason(raw).is_some()
            || raw["paid_message_star_count"].as_i64() != Some(0)
            || raw["is_paid_star_suggested_post"] != false
            || raw["is_paid_gram_suggested_post"] != false
            || raw["content"]["@type"] != "messageContact"
        {
            return None;
        }
        Some(Self(Card::native(&raw["content"]["contact"])?))
    }
}
struct Lease {
    visible: AtomicBool,
    claim: AtomicU8,
}
#[derive(Clone)]
pub struct Permit {
    chat: i64,
    generation: u64,
    lease: Arc<Lease>,
}
impl Permit {
    pub fn new(chat: i64, generation: u64) -> Self {
        Self {
            chat,
            generation,
            lease: Arc::new(Lease {
                visible: AtomicBool::new(chat != 0 && generation != 0),
                claim: AtomicU8::new(0),
            }),
        }
    }
    pub fn active(&self) -> bool {
        self.lease.visible.load(Ordering::Acquire)
    }
    pub fn revoke(&self) {
        self.lease.visible.store(false, Ordering::Release);
        self.lease.claim.store(2, Ordering::Release);
    }
    pub(crate) fn binds(&self, chat: i64, generation: u64) -> bool {
        self.chat == chat && self.generation == generation && self.active()
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.chat == other.chat
            && self.generation == other.generation
            && Arc::ptr_eq(&self.lease, &other.lease)
    }
    pub(crate) fn unclaimed(&self) -> bool {
        self.lease.claim.load(Ordering::Acquire) == 0
    }
    pub(crate) fn claim(&self, chat: i64, generation: u64) -> bool {
        self.binds(chat, generation)
            && self
                .lease
                .claim
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && self.active()
    }
}
pub enum Command {
    Review {
        chat_id: i64,
        generation: u64,
        permit: Permit,
        card: Card,
    },
    Confirm {
        chat_id: i64,
        generation: u64,
        token: u64,
        permit: Permit,
    },
    Cancel {
        chat_id: i64,
        generation: u64,
    },
}
#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    pub token: u64,
    pub recipient: String,
    pub card: Card,
}
impl fmt::Debug for Review {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactCardReview(redacted)")
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    Rejected(String),
    Unverified(String),
}
#[derive(Clone)]
pub enum Event {
    Ready {
        chat_id: i64,
        generation: u64,
        result: Result<Review, String>,
    },
    Result {
        chat_id: i64,
        generation: u64,
        token: u64,
        outcome: Outcome,
    },
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_card_manual_strict_native_only_no_identity_vcard_or_debug_leak() {
        let card = Card::manual("Synthetic", "Gardener", "+12025550123").unwrap();
        assert_eq!(
            card.input(),
            json!({"@type":"inputMessageContact","contact":{"@type":"contact","first_name":"Synthetic","last_name":"Gardener","phone_number":"+12025550123","vcard":"","user_id":0}})
        );
        assert!(!format!("{card:?}").contains("12025550123"));
        for bad in [
            "012025550123",
            "12025550123",
            "+01234567890",
            "+123",
            "+1202 5550123",
            "+1202-5550123",
            "+1234567890123456",
            "+１２３４５６７",
        ] {
            assert!(Card::manual("Synthetic", "", bad).is_none(), "{bad}");
        }
        assert!(Card::manual("", "Synthetic", "+12025550123").is_none());
        assert!(Card::manual(" A", "", "+12025550123").is_none());
        assert!(Card::manual("A\u{202e}B", "", "+12025550123").is_none());
        assert!(Card::manual("Synthetic", "", "+12025550123").is_some());
    }
}
