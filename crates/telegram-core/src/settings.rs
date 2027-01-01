//! Account/session metadata projected for the settings workspace, not login data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnProfile {
    pub name: String,
    pub active_usernames: Vec<String>,
    pub masked_phone: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceSession {
    /// TDLib int64. JSON transport must use its exact decimal string.
    pub id: i64,
    pub current: bool,
    pub unconfirmed: bool,
    pub password_pending: bool,
    pub application: String,
    pub application_version: String,
    pub device: String,
    pub platform: String,
    pub system_version: String,
    pub login_date: i32,
    pub last_active_date: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceList {
    /// Preserve the order returned by TDLib.
    pub sessions: Vec<DeviceSession>,
    pub inactive_ttl_days: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectedBot {
    pub user_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Termination {
    Verified,
    Rejected(String),
    Unverified(String),
}

pub enum SettingsCommand {
    SelfProfile {
        generation: u64,
        action: crate::self_profile::Command,
    },
    Storage {
        generation: u64,
        action: crate::storage_statistics::StorageCommand,
    },
    Blocked {
        generation: u64,
        action: crate::blocked::BlockedCommand,
    },
    Privacy {
        generation: u64,
        action: crate::privacy::PrivacyCommand,
    },
    Browse {
        generation: u64,
    },
    Terminate {
        generation: u64,
        session: DeviceSession,
    },
    Dismiss {
        generation: u64,
    },
}

#[derive(Clone)]
pub enum SettingsEvent {
    SelfProfile {
        generation: u64,
        event: crate::self_profile::Event,
    },
    Storage {
        generation: u64,
        event: crate::storage_statistics::StorageEvent,
    },
    Blocked {
        generation: u64,
        event: crate::blocked::BlockedEvent,
    },
    Privacy {
        generation: u64,
        event: crate::privacy::PrivacyEvent,
    },
    Profile {
        generation: u64,
        result: Result<OwnProfile, String>,
    },
    Devices {
        generation: u64,
        result: Result<DeviceList, String>,
    },
    BusinessBot {
        generation: u64,
        result: Result<Option<ConnectedBot>, String>,
    },
    Termination {
        generation: u64,
        session_id: i64,
        result: Termination,
    },
}
