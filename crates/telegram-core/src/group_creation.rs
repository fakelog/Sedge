//! Reviewed creation of an ordinary private basic group.
use crate::contact::Contact;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
pub const MAX_CANDIDATES: usize = 256;
pub const MAX_SELECTED: usize = 32;
pub fn valid_title(title: &str) -> bool {
    // TDLib 1.8.66 misc.cpp clean_input_string/clean_name replaces certain
    // characters and collapses spaces. Reject those, not a silently changed title.
    (1..=128).contains(&title.chars().count())
        && title.trim() == title
        && !title.contains("  ")
        && title.chars().any(|c| !matches!(c, ' ' | '\u{200c}' | '\u{200d}'))
        && !title.chars().any(|c| c.is_control() || (c.is_whitespace() && c != ' ')
            || matches!(c, '\u{180e}' | '\u{2000}'..='\u{200b}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2800}' | '\u{fffc}' | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}' | '\u{0333}' | '\u{033f}' | '\u{030a}'))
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
        self.state.store(2, Ordering::Release);
    }
    pub fn active(&self) -> bool {
        self.state.load(Ordering::Acquire) != 2
    }
    pub(crate) fn current(&self, g: u64) -> bool {
        self.generation == g && self.state.load(Ordering::Acquire) == 0
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.generation == other.generation && Arc::ptr_eq(&self.state, &other.state)
    }
    pub(crate) fn claim(&self, g: u64) -> bool {
        self.generation == g
            && self
                .state
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}
pub fn label(contact: &Contact) -> String {
    match &contact.username {
        Some(username) => format!("{} (@{})", contact.name, username),
        None => contact.name.clone(),
    }
}
pub enum Command {
    Open {
        generation: u64,
        directory: u64,
        visible: Vec<Contact>,
        permit: Permit,
    },
    Confirm {
        generation: u64,
        permit: Permit,
        title: String,
        selected: Vec<Contact>,
    },
    Cancel {
        generation: u64,
    },
}
#[derive(Clone)]
pub struct Review {
    pub directory: u64,
    pub candidates: Vec<Contact>,
    pub chosen_limit: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Created {
        title: String,
        added: usize,
        not_added: Vec<String>,
    },
    Rejected(String),
    Unknown(String),
}
#[derive(Clone)]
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
