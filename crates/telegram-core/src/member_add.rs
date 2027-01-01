//! One reviewed addition of a saved contact to the selected basic group.
use crate::contact::Contact;
pub use crate::group_creation::Permit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Added,
    NotAdded,
    Rejected(String),
    Unknown(String),
}

pub enum Command {
    Review {
        generation: u64,
        directory: u64,
        chat: i64,
        title: String,
        contact: Contact,
        permit: Permit,
    },
    Confirm {
        generation: u64,
        permit: Permit,
    },
    Cancel {
        generation: u64,
    },
}

#[derive(Clone)]
pub enum Event {
    Review { generation: u64 },
    Settled { generation: u64, outcome: Outcome },
}
