//! One ordered, reviewed JPEG album. Native item outcomes are not atomic.
use crate::media::SelectedAlbum;

/// A distinct media-lane permit over the same revocable lease mechanism.
#[derive(Clone)]
pub struct Permit(crate::video_upload::Permit);
impl Permit {
    pub fn new(chat: i64, generation: u64) -> Self {
        Self(crate::video_upload::Permit::new(chat, generation))
    }
    pub fn revoke(&self) {
        self.0.revoke();
    }
    pub fn is_allowed(&self) -> bool {
        self.0.is_allowed()
    }
    pub(crate) fn binds(&self, chat: i64, generation: u64) -> bool {
        self.0.binds(chat, generation)
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.0.matches(&other.0)
    }
}
pub enum Command {
    Review {
        chat_id: i64,
        generation: u64,
        permit: Permit,
        album: SelectedAlbum,
    },
    Confirm {
        chat_id: i64,
        generation: u64,
        token: u64,
        permit: Permit,
        caption: String,
    },
    Cancel {
        chat_id: i64,
        generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemStatus {
    AwaitingResponse,
    Pending,
    Delivered {
        message_id: i64,
        album_id: Option<i64>,
    },
    Failed(String),
    Unverified(String),
}
impl ItemStatus {
    pub fn definitive(&self) -> bool {
        matches!(self, Self::Delivered { .. } | Self::Failed(_))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    // Only before physical submission or an exact native error response.
    Rejected(String),
    Items {
        items: Vec<ItemStatus>,
        settled: bool,
        /// All items delivered with the same nonzero native final group id.
        grouped: bool,
    },
}
#[derive(Clone)]
pub enum Event {
    Ready {
        chat_id: i64,
        generation: u64,
        result: Result<u64, String>,
    },
    Result {
        chat_id: i64,
        generation: u64,
        token: u64,
        outcome: Outcome,
    },
}
