//! Read-only, one explicitly requested bounded page of a non-anonymous poll.
//! The projection carries names already supplied by Telegram; not IDs,
//! contacts, phone numbers, profile records, voting times, or export data.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub chat: i64,
    pub message: i64,
    pub poll: String,
    pub revision: u64,
}
#[derive(Clone)]
pub struct Permit {
    generation: u64,
    alive: Arc<AtomicBool>,
}
impl Permit {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            alive: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn active(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    pub fn revoke(&self) {
        self.alive.store(false, Ordering::Release)
    }
    pub(crate) fn valid(&self, g: u64) -> bool {
        self.generation == g && self.active()
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.generation == other.generation && Arc::ptr_eq(&self.alive, &other.alive)
    }
}
pub enum Command {
    Open {
        target: Target,
        option: String,
        generation: u64,
        permit: Permit,
    },
    Next {
        generation: u64,
        offset: u32,
        permit: Permit,
    },
    Close {
        generation: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub offset: u32,
    pub approximate_count: u32,
    /// None: TDLib returned the voter identity, but supplied no usable name
    /// in the native session cache. Never guess or substitute an identifier.
    pub names: Vec<Option<String>>,
    pub next: Option<u32>,
    pub bounded: bool,
}
#[derive(Clone, Debug)]
pub enum Event {
    Page {
        target: Target,
        option: String,
        generation: u64,
        result: Result<Page, String>,
    },
    Closed {
        generation: u64,
        reason: String,
    },
}
