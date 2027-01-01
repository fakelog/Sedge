//! Explicit private folder of selected, already loaded ordinary chats.
use crate::ChatList;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
pub const MAX_CANDIDATES: usize = 256;
pub fn valid_name(name: &str) -> bool {
    (1..=12).contains(&name.chars().count())
        && name.trim() == name
        && !name.chars().any(char::is_control)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub chat: i64,
    pub title: String,
}
#[derive(Clone)]
pub struct Permit {
    generation: u64,
    state: Arc<AtomicU8>,
}
impl Permit {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            state: Arc::new(AtomicU8::new(0)),
        }
    }
    pub fn revoke(&self) {
        self.state.store(2, Ordering::Release)
    }
    pub fn active(&self) -> bool {
        self.state.load(Ordering::Acquire) != 2
    }
    pub(crate) fn current(&self, g: u64) -> bool {
        self.generation == g && self.state.load(Ordering::Acquire) == 0
    }
    pub(crate) fn same(&self, p: &Self) -> bool {
        self.generation == p.generation && Arc::ptr_eq(&self.state, &p.state)
    }
    pub(crate) fn claim(&self, g: u64) -> bool {
        self.generation == g
            && self
                .state
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}
pub enum Command {
    Open {
        generation: u64,
        list: ChatList,
        visible: Vec<i64>,
        permit: Permit,
    },
    Confirm {
        generation: u64,
        permit: Permit,
        name: String,
        included: Vec<i64>,
    },
    Cancel {
        generation: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub generation: u64,
    pub list: ChatList,
    pub chosen_limit: usize,
    pub candidates: Vec<Candidate>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Created { folder_id: i32, name: String },
    Rejected(String),
    Unknown(String),
}
#[derive(Clone, Debug)]
pub enum Event {
    Ready {
        generation: u64,
        result: Result<Review, String>,
    },
    Result {
        generation: u64,
        outcome: Outcome,
    },
}
