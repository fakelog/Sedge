//! Public-peer advertising is a separate TDLib ID domain, not history or an
//! ordinary search result. A search lease and a short, one-use action lease
//! are checked again at physical dispatch, after the actor mailbox.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub generation: u64,
    pub unique_id: i64,
    pub chat_id: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpenKey {
    pub target: Target,
    pub serial: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub target: Target,
    pub title: String,
    pub sponsor_info: String,
    pub additional_info: String,
    pub expires_at: Instant,
}
#[derive(Clone)]
pub struct QueryLease {
    generation: u64,
    live: Arc<AtomicBool>,
}
impl QueryLease {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            live: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn revoke(&self) {
        self.live.store(false, Ordering::Release);
    }
    pub fn current(&self, generation: u64) -> bool {
        generation != 0 && self.generation == generation && self.live.load(Ordering::Acquire)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Paint,
    Open,
}
#[derive(Clone)]
pub struct Permit {
    target: Target,
    purpose: Purpose,
    serial: u64,
    deadline: Instant,
    state: Arc<AtomicU8>,
}
impl Permit {
    pub fn painted(target: Target) -> Self {
        Self::new(target, Purpose::Paint, 0, Duration::from_secs(1))
    }
    pub fn confirmed(key: OpenKey) -> Self {
        Self::new(
            key.target,
            Purpose::Open,
            key.serial,
            Duration::from_secs(15),
        )
    }
    fn new(target: Target, purpose: Purpose, serial: u64, duration: Duration) -> Self {
        Self {
            target,
            purpose,
            serial,
            deadline: Instant::now() + duration,
            state: Arc::new(AtomicU8::new(0)),
        }
    }
    pub fn revoke(&self) {
        self.state.store(2, Ordering::Release);
    }
    pub(crate) fn current(&self, target: Target, open: bool, serial: u64, now: Instant) -> bool {
        self.target == target
            && self.serial == serial
            && (!open || serial > 0)
            && self.purpose == (if open { Purpose::Open } else { Purpose::Paint })
            && now < self.deadline
            && self.state.load(Ordering::Acquire) != 2
    }
    pub(crate) fn claim(&self, target: Target, open: bool, serial: u64, now: Instant) -> bool {
        self.current(target, open, serial, now)
            && self
                .state
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}
pub enum Command {
    View {
        target: Target,
        permit: Permit,
    },
    Open {
        key: OpenKey,
        title: String,
        permit: Permit,
    },
}
#[derive(Clone)]
pub enum Event {
    Results {
        generation: u64,
        query: String,
        result: Result<Vec<Peer>, String>,
    },
    /// The reviewed peer may now be opened by the still-current UI. This
    /// is not a verified ad count or evidence of a loaded conversation.
    OpenReady {
        key: OpenKey,
    },
    OpenUnavailable {
        key: OpenKey,
        reason: String,
    },
}
