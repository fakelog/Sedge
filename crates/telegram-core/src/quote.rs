//! Manually selected, same-conversation text replies. Selection offsets from
//! the native editor are UTF-8 bytes; the Telegram wire is UTF-16.
use serde_json::{Value, json};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target {
    pub chat: i64,
    pub message: i64,
    pub generation: u64,
}
/// The mounted quote owns this exact lease. Closing the view revokes
/// even a still-queued command when the bounded command channel is full.
#[derive(Clone)]
pub struct Permit {
    target: Target,
    state: Arc<AtomicU8>,
}
impl Permit {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            state: Arc::new(AtomicU8::new(0)),
        }
    }
    pub fn active(&self) -> bool {
        self.state.load(Ordering::Acquire) != 2
    }
    pub fn revoke(&self) {
        self.state.store(2, Ordering::Release);
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.target == other.target && Arc::ptr_eq(&self.state, &other.state)
    }
    pub(crate) fn unclaimed_for(&self, target: Target) -> bool {
        self.target == target && self.state.load(Ordering::Acquire) == 0
    }
    pub(crate) fn claim(&self, target: Target) -> bool {
        self.target == target
            && self
                .state
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}
pub enum Command {
    Open {
        target: Target,
        permit: Permit,
    },
    Confirm {
        target: Target,
        token: u64,
        range: Range<usize>,
        reply: String,
    },
    Cancel(Target),
}
#[derive(Clone, Debug)]
pub enum Event {
    Ready {
        target: Target,
        token: u64,
        text: String,
        max: usize,
    },
    Result {
        target: Target,
        outcome: crate::TextDeliveryOutcome,
    },
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Source {
    text: String,
    spans: Vec<crate::TextSpan>,
    sender: Value,
    date: i64,
    edit: i64,
    outgoing: bool,
}
impl Source {
    pub(crate) fn read(v: &Value) -> Option<Self> {
        let content = &v["content"];
        let f = &content["text"];
        if v["@type"] != "message"
            || content["@type"] != "messageText"
            || f["@type"] != "formattedText"
            || !v["topic_id"].is_null()
            || !v["sending_state"].is_null()
            || !v["scheduling_state"].is_null()
            || !v["restriction_info"].is_null()
            || !v["suggested_post_info"].is_null()
            || v["can_be_saved"] != true
            || v["is_channel_post"] != false
            || !crate::media::ordinary_media_lifetime(v)
            || crate::media::unavailable_message_reason(v).is_some()
            || v["paid_message_star_count"].as_i64() != Some(0)
            || v["is_paid_star_suggested_post"] != false
            || v["is_paid_gram_suggested_post"] != false
        {
            return None;
        }
        let text = f["text"].as_str()?;
        if text.is_empty() || text.len() > 4 * 4096 || text.contains('\0') {
            return None;
        }
        // Never expose hidden spoilers, links or custom entities whose
        // presentation the plain selectable editor cannot reproduce.
        let entities = f["entities"].as_array()?;
        if entities.iter().any(|e| {
            e["@type"] != "textEntity"
                || !matches!(
                    e["type"]["@type"].as_str(),
                    Some(
                        "textEntityTypeBold"
                            | "textEntityTypeItalic"
                            | "textEntityTypeUnderline"
                            | "textEntityTypeStrikethrough"
                    )
                )
        }) {
            return None;
        }
        let format = crate::formatting::parse(f);
        if matches!(format, crate::TextFormatting::Invalid) {
            return None;
        }
        let sender = &v["sender_id"];
        let id = match sender["@type"].as_str()? {
            "messageSenderUser" => sender["user_id"].as_i64().filter(|i| *i > 0)?,
            "messageSenderChat" => sender["chat_id"].as_i64()?,
            _ => return None,
        };
        if id == 0 || id.unsigned_abs() > ((1 << 53) - 1) {
            return None;
        }
        Some(Self {
            text: text.to_owned(),
            spans: format.spans().to_vec(),
            sender: sender.clone(),
            date: v["date"].as_i64().filter(|i| *i > 0)?,
            edit: v["edit_date"].as_i64().filter(|i| *i >= 0)?,
            outgoing: v["is_outgoing"].as_bool()?,
        })
    }
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
    pub(crate) fn selected(&self, range: Range<usize>, max: usize) -> Option<Value> {
        let text = self.text.get(range.clone())?;
        if text.trim() != text || text.is_empty() || text.chars().count() > max {
            return None;
        }
        let position = i32::try_from(self.text.get(..range.start)?.encode_utf16().count()).ok()?;
        let spans = self
            .spans
            .iter()
            .filter_map(|s| {
                let lo = s.range.start.max(range.start);
                let hi = s.range.end.min(range.end);
                (lo < hi).then(|| crate::TextSpan {
                    range: (lo - range.start)..(hi - range.start),
                    kind: s.kind,
                })
            })
            .collect::<Vec<_>>();
        let entities = crate::formatting::json_entities(text, &spans).ok()?;
        Some(
            json!({"@type":"inputTextQuote","text":{"@type":"formattedText","text":text,"entities":entities},"position":position}),
        )
    }
}
