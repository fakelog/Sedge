//! Device-only text drafts. No TDLib requests are constructed here.
use crate::{
    TextKind, TextSpan,
    forum::{ConversationKey, ConversationScope},
};

#[derive(Clone, PartialEq, Eq)]
pub struct DraftText {
    pub text: String,
    pub spans: Vec<TextSpan>,
}
impl DraftText {
    pub(crate) fn valid(&self, key: ConversationKey) -> bool {
        if !valid_key(key)
            || self.text.is_empty()
            || self.text.chars().count() > 4096
            || self.text.contains('\0')
            || self.spans.len() > 512
            || !self
                .spans
                .iter()
                .all(|s| TextKind::COMPOSABLE.contains(&s.kind))
            || (!matches!(key.scope, ConversationScope::Chat) && !self.spans.is_empty())
        {
            return false;
        }
        // Whitespace is valid retained input, though never a valid send.
        if self.text.trim().is_empty() && self.spans.is_empty() {
            true
        } else {
            crate::validate_draft(&self.text, &self.spans).is_ok()
        }
    }
}
pub(crate) fn valid_key(key: ConversationKey) -> bool {
    key.chat_id != 0
        && key.chat_id.unsigned_abs() < (1u64 << 53)
        && matches!(
            key.scope,
            ConversationScope::Chat | ConversationScope::Forum(1..)
        )
}
#[derive(Clone)]
pub struct DraftSnapshot {
    pub enabled: bool,
    pub values: Vec<(ConversationKey, DraftText)>,
}
pub enum DraftCommand {
    Configure {
        generation: u64,
        enabled: bool,
    },
    Write {
        generation: u64,
        key: ConversationKey,
        revision: u64,
        draft: Option<DraftText>,
    },
}
#[derive(Clone)]
pub enum DraftEvent {
    Status {
        generation: u64,
        result: Result<DraftSnapshot, String>,
    },
    Written {
        generation: u64,
        key: ConversationKey,
        revision: u64,
        result: Result<(), String>,
    },
    LogoutCleanupFailed,
}
