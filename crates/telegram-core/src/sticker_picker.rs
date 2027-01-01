//! Explicit installed regular static sticker catalog and reviewed native send.
//! Metadata is not a substitute for a cached decoded sticker image.
use crate::media::LocalMedia;

#[derive(Clone)]
pub struct Permit(crate::video_upload::Permit);
impl Permit {
    pub fn new(chat_id: i64, generation: u64) -> Self {
        Self(crate::video_upload::Permit::new(chat_id, generation))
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    pub id: i64,
    pub title: String,
    pub count: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: i64,
    /// One-based position in the real native pack, not a generated sticker name.
    pub ordinal: usize,
    pub emoji: String,
    pub width: u32,
    pub height: u32,
    pub size: Option<u64>,
    /// Current native scope/remote identity makes this candidate reviewable;
    /// sending still requires fresh independent native checks.
    pub sendable: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub rows: Vec<T>,
    pub offset: usize,
    pub total: usize,
    pub native_count: usize,
    pub next: Option<usize>,
    pub previous: Option<usize>,
    pub limited: bool,
}
#[derive(Clone)]
pub struct Cached {
    pub file_id: i32,
    pub proof: LocalMedia,
}
#[derive(Clone)]
pub struct Review {
    pub pack: Pack,
    pub choice: Choice,
    pub token: u64,
    pub cached: Option<Cached>,
    pub explanation: Option<String>,
}
pub enum Command {
    Open {
        chat_id: i64,
        generation: u64,
        permit: Permit,
    },
    PagePacks {
        chat_id: i64,
        generation: u64,
        offset: usize,
    },
    OpenPack {
        chat_id: i64,
        generation: u64,
        pack_id: i64,
    },
    PageStickers {
        chat_id: i64,
        generation: u64,
        pack_id: i64,
        offset: usize,
    },
    Review {
        chat_id: i64,
        generation: u64,
        pack_id: i64,
        sticker_id: i64,
    },
    Confirm {
        chat_id: i64,
        generation: u64,
        token: u64,
        permit: Permit,
    },
    Close {
        chat_id: i64,
        generation: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Submitting,
    Pending,
    Delivered {
        message_id: i64,
    },
    Rejected(String),
    /// Native outcome cannot be correlated. Retain owner; never retry.
    Unverified(String),
}
impl Outcome {
    pub fn definitive(&self) -> bool {
        matches!(self, Self::Delivered { .. } | Self::Rejected(_))
    }
}
#[derive(Clone)]
pub enum Event {
    Packs {
        chat_id: i64,
        generation: u64,
        result: Result<Page<Pack>, String>,
    },
    Stickers {
        chat_id: i64,
        generation: u64,
        pack_id: i64,
        result: Result<Page<Choice>, String>,
    },
    Review {
        chat_id: i64,
        generation: u64,
        result: Result<Review, String>,
    },
    Delivery {
        chat_id: i64,
        generation: u64,
        token: u64,
        outcome: Outcome,
    },
    Closed {
        chat_id: i64,
        generation: u64,
        reason: String,
    },
}
