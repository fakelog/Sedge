//! Main block list only. Sender identities are typed, never inferred from a title.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sender {
    User(i64),
    Chat(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerKind {
    Person,
    Bot,
    Group,
    Channel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub sender: Sender,
    pub name: String,
    pub username: Option<String>,
    pub kind: PeerKind,
    /// For matching the exact supergroup identity; not shown in the UI.
    pub supergroup_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Verified,
    Rejected(String),
    Unverified(String),
}

pub enum BlockedCommand {
    Browse,
    More { revision: u64 },
    Unblock { revision: u64, reviewed: Identity },
}

#[derive(Clone)]
pub enum BlockedEvent {
    Page {
        revision: u64,
        rows: Vec<Identity>,
        loading: bool,
        more: bool,
        unavailable: usize,
        stale: bool,
        truncated: bool,
        error: Option<String>,
    },
    Changed {
        revision: u64,
        sender: Sender,
        outcome: Outcome,
    },
}

// Contextual main-list block of a native-verified ordinary private user.
pub enum BlockUserCommand {
    Review {
        chat_id: i64,
        generation: u64,
    },
    Confirm {
        chat_id: i64,
        generation: u64,
        reviewed: Identity,
    },
    Cancel {
        chat_id: i64,
        generation: u64,
    },
}
#[derive(Clone)]
pub enum BlockUserEvent {
    Review {
        chat_id: i64,
        generation: u64,
        identity: Identity,
    },
    Result {
        chat_id: i64,
        generation: u64,
        outcome: Outcome,
    },
}
