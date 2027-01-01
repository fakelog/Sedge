//! Account-local Telegram contacts and deliberately reviewed contact management.
#[derive(Clone, PartialEq, Eq)]
pub struct Contact {
    pub user_id: i64,
    pub name: String,
    pub username: Option<String>,
    /// Native verified regular person, never inferred from a displayed name.
    pub can_remove: bool,
}

pub enum ContactCommand {
    Browse { generation: u64, query: String },
    More { generation: u64 },
    Open { generation: u64, contact: Contact },
    Dismiss { generation: u64 },
}

#[derive(Clone)]
pub enum ContactEvent {
    Page {
        generation: u64,
        rows: Vec<Contact>,
        more: bool,
        truncated: bool,
        unavailable: usize,
    },
    Opened {
        generation: u64,
        user_id: i64,
        chat: super::Chat,
    },
    Failed {
        generation: u64,
        reason: String,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub struct ManagedPerson {
    pub user_id: i64,
    pub first_name: String,
    pub last_name: String,
    pub name: String,
    pub username: Option<String>,
}
impl ManagedPerson {
    pub(super) fn supports_add(&self) -> bool {
        !self.first_name.trim().is_empty()
            && self.first_name.chars().count() <= 64
            && self.last_name.chars().count() <= 64
    }
}
#[derive(Clone, PartialEq, Eq)]
pub enum ManageSource {
    Saved {
        directory_generation: u64,
        contact: Contact,
    },
    PrivateChat {
        chat_id: i64,
    },
}
pub enum ManageCommand {
    Review {
        generation: u64,
        source: ManageSource,
    },
    Confirm {
        generation: u64,
        reviewed: ManagedPerson,
    },
    Cancel {
        generation: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManageOutcome {
    Verified,
    Rejected(String),
    Unverified(String),
}
#[derive(Clone)]
pub enum ManageEvent {
    Review {
        generation: u64,
        source: ManageSource,
        person: ManagedPerson,
    },
    Result {
        generation: u64,
        source: ManageSource,
        outcome: ManageOutcome,
    },
}

/// Native ordinary personal identity. Reserved TDLib 1.8.66 service IDs
/// cannot participate in either reviewed contact or contextual block operations.
pub(super) fn regular_person_id(v: &serde_json::Value) -> Option<i64> {
    let uid = v["id"].as_i64()?;
    (v["@type"] == "user"
        && uid > 0
        && uid.unsigned_abs() < (1u64 << 53)
        && !matches!(
            uid,
            777000
                | 489000
                | 708513
                | 1271266957
                | 552888
                | 1087968824
                | 936174
                | 136817688
                | 2200583762
                | 5434988373
        )
        && v["type"]["@type"] == "userTypeRegular"
        && v["is_support"] == false
        && v["have_access"] == true)
        .then_some(uid)
}
pub(super) fn managed_person(v: &serde_json::Value) -> Option<ManagedPerson> {
    let uid = regular_person_id(v)?;
    let name_part = |v: &serde_json::Value| -> Option<String> {
        let s = v.as_str()?;
        (s.chars().count() <= 128
            && !s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            }))
        .then(|| s.to_owned())
    };
    let first_name = name_part(&v["first_name"])?;
    let last_name = name_part(&v["last_name"])?;
    let username = if v["usernames"].is_null() {
        None
    } else {
        match v["usernames"]["active_usernames"].as_array()?.first() {
            None => None,
            Some(u) => Some(
                u.as_str()
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= 64
                            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })?
                    .to_owned(),
            ),
        }
    };
    let name = [first_name.trim(), last_name.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let name = if name.is_empty() {
        username.clone()?
    } else {
        name
    };
    Some(ManagedPerson {
        user_id: uid,
        first_name,
        last_name,
        name,
        username,
    })
}
