//! Supported privacy settings. The public projection never discloses exception IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Setting {
    PhoneNumber,
    Status,
    ProfilePhoto,
}
impl Setting {
    pub const ALL: [Self; 3] = [Self::PhoneNumber, Self::Status, Self::ProfilePhoto];
    pub const fn index(self) -> usize {
        match self {
            Self::PhoneNumber => 0,
            Self::Status => 1,
            Self::ProfilePhoto => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Everyone,
    Contacts,
    Nobody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    Everyone,
    Contacts,
    Bots,
    PremiumUsers,
    People(usize),
    GroupMembers(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    Allow(Audience),
    Restrict(Audience),
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CurrentPolicy {
    Simple(Policy),
    /// Original order; identities are deliberately not projected into UI.
    Custom(Vec<Rule>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
    pub policy: CurrentPolicy,
}

/// Current native account setting, not local read receipt behaviour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadDateSnapshot {
    pub revision: u64,
    pub show_read_date: bool,
    /// False after an ambiguous/conflicting native change until a fresh read.
    pub can_change: bool,
}

pub enum PrivacyCommand {
    Read,
    ApplyReadDate {
        revision: u64,
        previous: bool,
        requested: bool,
    },
    Apply {
        setting: Setting,
        revision: u64,
        previous: Policy,
        requested: Policy,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Verified,
    Rejected(String),
    Unverified(String),
}
#[derive(Clone)]
pub enum PrivacyEvent {
    ReadDateSnapshot {
        result: Result<ReadDateSnapshot, String>,
    },
    ReadDateChanged {
        revision: u64,
        requested: bool,
        outcome: Outcome,
    },
    Snapshot {
        setting: Setting,
        result: Result<Snapshot, String>,
    },
    Changed {
        setting: Setting,
        revision: u64,
        requested: Policy,
        outcome: Outcome,
    },
}
