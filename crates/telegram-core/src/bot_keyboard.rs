//! Display-only bot keyboard labels and a single explicit callback review.
//! Callback bytes remain in the native actor, never in UI events or commands.
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub callback: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyboard {
    pub revision: u64,
    /// Prior native callback outcome was ambiguous. No automatic retry.
    pub uncertain: bool,
    pub rows: Vec<Vec<Button>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub chat_id: i64,
    pub message_id: i64,
    pub revision: u64,
    pub row: u16,
    pub column: u16,
}
impl Keyboard {
    pub fn button(&self, target: Target) -> Option<&Button> {
        (self.revision == target.revision)
            .then(|| {
                self.rows
                    .get(usize::from(target.row))?
                    .get(usize::from(target.column))
            })
            .flatten()
    }
}

/// A UI-owned revocation gate, including when the command channel is full.
#[derive(Clone)]
pub struct Permit(Arc<AtomicU8>);
impl Permit {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU8::new(0)))
    }
    pub fn revoke(&self) {
        self.0.store(1, Ordering::Release);
    }
    pub(crate) fn allowed(&self) -> bool {
        self.0.load(Ordering::Acquire) != 1
    }
    pub(crate) fn claim(&self) -> bool {
        self.0
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}
impl Default for Permit {
    fn default() -> Self {
        Self::new()
    }
}

pub enum Command {
    Review {
        target: Target,
        generation: u64,
        permit: Permit,
    },
    Confirm {
        target: Target,
        generation: u64,
    },
    Dismiss {
        target: Target,
        generation: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A real answer, not evidence that a bot's external action succeeded.
    Answer {
        text: String,
        alert: bool,
        link_omitted: bool,
    },
    /// No trustworthy answer; the bot may have acted.
    Unverified,
    /// No callback dispatched by Sedge.
    Changed,
}
/// Content-free settlement of an exact approved callback. This also reaches
/// a hidden owner; it never exposes a bot answer, alert, or link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    NotDispatched,
    Answered,
    Unverified,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Review {
        target: Target,
        generation: u64,
        bot: String,
        label: String,
    },
    Finished {
        target: Target,
        generation: u64,
        outcome: Outcome,
    },
    Settled {
        target: Target,
        generation: u64,
        settlement: Settlement,
    },
}
