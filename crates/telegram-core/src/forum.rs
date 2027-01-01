//! Typed conversations and scoped forum browsing/text sending.
use crate::Message;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConversationScope {
    Chat,
    Forum(i32),
    Thread(i64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConversationKey {
    pub chat_id: i64,
    pub scope: ConversationScope,
}
impl ConversationKey {
    pub fn forum(chat_id: i64, topic: i32) -> Self {
        Self {
            chat_id,
            scope: ConversationScope::Forum(topic),
        }
    }
    pub fn thread(chat_id: i64, thread_id: i64) -> Self {
        Self {
            chat_id,
            scope: ConversationScope::Thread(thread_id),
        }
    }
    pub fn thread_id(self) -> Option<i64> {
        match self.scope {
            ConversationScope::Thread(id) if id > 0 => Some(id),
            _ => None,
        }
    }
    pub fn topic(self) -> Option<i32> {
        match self.scope {
            ConversationScope::Forum(id) if id > 0 => Some(id),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ForumCursor {
    pub date: i32,
    pub message_id: i64,
    pub topic_id: i32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForumTopic {
    pub key: ConversationKey,
    pub title: String,
    pub order: i64,
    pub is_general: bool,
    pub closed: bool,
    pub hidden: bool,
    pub pinned: bool,
    pub unread_count: i32,
    pub last_message: String,
}
pub enum ForumCommand {
    Browse {
        chat_id: i64,
        generation: u64,
        query: String,
    },
    More {
        chat_id: i64,
        generation: u64,
        cursor: ForumCursor,
    },
    Select {
        key: ConversationKey,
        directory_generation: u64,
        generation: u64,
    },
    Earlier {
        key: ConversationKey,
        generation: u64,
        from_message_id: i64,
    },
    SendText {
        key: ConversationKey,
        generation: u64,
        operation: u64,
        draft_revision: u64,
        text: String,
    },
    BackToTopics {
        key: ConversationKey,
        generation: u64,
    },
    Close {
        chat_id: i64,
        directory_generation: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopicSendOutcome {
    Delivered {
        message_id: i64,
    },
    Failed(String),
    /// A submitted message may have been sent. Hold the chat reservation; do not retry.
    Unverified(String),
}

#[derive(Clone)]
pub enum ForumEvent {
    WriteAccess {
        key: ConversationKey,
        generation: u64,
        allowed: bool,
    },
    SendResult {
        key: ConversationKey,
        operation: u64,
        draft_revision: u64,
        outcome: TopicSendOutcome,
    },
    Topics {
        chat_id: i64,
        generation: u64,
        topics: Vec<ForumTopic>,
        next: Option<ForumCursor>,
        loading: bool,
        stale: bool,
        truncated: bool,
    },
    TopicsFailed {
        chat_id: i64,
        generation: u64,
        reason: String,
    },
    History {
        key: ConversationKey,
        generation: u64,
        messages: Vec<Message>,
        has_more: bool,
        loading: bool,
        failed_from: Option<i64>,
    },
    HistoryFailed {
        key: ConversationKey,
        generation: u64,
        from_message_id: i64,
        retryable: bool,
        reason: String,
    },
}
