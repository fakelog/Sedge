//! Source channel post identity is distinct from its canonical discussion scope.
use crate::{Message, forum::ConversationKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThreadSource {
    pub chat_id: i64,
    pub message_id: i64,
}
pub enum ThreadCommand {
    Open {
        source: ThreadSource,
        generation: u64,
    },
    Earlier {
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
        from_message_id: i64,
    },
    Refresh {
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
    },
    SendText {
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
        operation: u64,
        draft_revision: u64,
        text: String,
    },
    Close {
        source: ThreadSource,
        generation: u64,
    },
}
#[derive(Clone)]
pub enum ThreadEvent {
    WriteAccess {
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
        allowed: bool,
    },
    SendResult {
        source: ThreadSource,
        key: ConversationKey,
        operation: u64,
        draft_revision: u64,
        outcome: crate::forum::TopicSendOutcome,
    },
    History {
        source: ThreadSource,
        key: ConversationKey,
        generation: u64,
        discussion_title: String,
        comment_count: Option<u32>,
        roots: Vec<Message>,
        messages: Vec<Message>,
        next_from: Option<i64>,
        loading: bool,
        failed_from: Option<i64>,
    },
    Failed {
        source: ThreadSource,
        key: Option<ConversationKey>,
        generation: u64,
        from_message_id: i64,
        retryable: bool,
        reason: String,
    },
}
