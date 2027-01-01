//! Actual TDLib chat activity. No text or message content is carried here.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Normal typing is a session behavior, not a user preference. The native
/// connection epoch and exact lease distinguish subsequent activity.
pub const NORMAL_GENERATION: u64 = 1;

/// A local-only shared lease. Revocation crosses the bounded worker mailbox
/// immediately; a stale command cannot become a native typing start.
#[derive(Clone, Debug)]
pub struct Permit(Arc<AtomicBool>);
impl Permit {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }
    pub fn revoke(&self) {
        self.0.store(false, Ordering::Release)
    }
    pub fn is_allowed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
impl PartialEq for Permit {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Permit {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sender {
    User(i64),
    Chat(i64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Typing,
    RecordingVoice,
    RecordingVideo,
    RecordingVideoNote,
    UploadingPhoto,
    UploadingVideo,
    UploadingVoice,
    UploadingVideoNote,
    UploadingDocument,
    ChoosingSticker,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// A committed user edit in the ordinary composer, not a periodic heartbeat.
    Pulse {
        generation: u64,
        chat_id: i64,
        lease: u64,
        connection: u64,
        permit: Permit,
    },
    Stop {
        generation: u64,
        chat_id: i64,
        lease: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Reset,
    Connection {
        generation: u64,
        connected: bool,
    },
    Activity {
        chat_id: i64,
        sender: Sender,
        name: Option<String>,
        activity: Option<Activity>,
    },
    Clear,
}
