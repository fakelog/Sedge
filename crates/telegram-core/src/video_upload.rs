//! Local reviewed MP4 send contract. Revoking a UI permit prevents queued
//! dispatch, but never pretends to cancel a request already owned by TDLib.
use crate::media::{FileTransfer, SelectedVideo};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
pub struct Permit {
    chat: i64,
    generation: u64,
    allowed: Arc<AtomicBool>,
}
impl Permit {
    pub fn new(chat: i64, generation: u64) -> Self {
        Self {
            chat,
            generation,
            allowed: Arc::new(AtomicBool::new(chat != 0 && generation != 0)),
        }
    }
    pub fn revoke(&self) {
        self.allowed.store(false, Ordering::Release);
    }
    pub fn is_allowed(&self) -> bool {
        self.allowed.load(Ordering::Acquire)
    }
    pub(crate) fn binds(&self, chat: i64, generation: u64) -> bool {
        self.chat == chat && self.generation == generation && self.is_allowed()
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.chat == other.chat
            && self.generation == other.generation
            && Arc::ptr_eq(&self.allowed, &other.allowed)
            && self.is_allowed()
    }
}

pub enum Command {
    Review {
        chat_id: i64,
        generation: u64,
        permit: Permit,
        video: SelectedVideo,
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
#[derive(Clone, PartialEq, Eq)]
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
        result: Result<u64, String>,
    },
    Transfer {
        chat_id: i64,
        generation: u64,
        token: u64,
        transfer: FileTransfer,
    },
    Result {
        chat_id: i64,
        generation: u64,
        token: u64,
        outcome: Outcome,
    },
}
