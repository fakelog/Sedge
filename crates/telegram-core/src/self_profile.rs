//! Reviewed changes to the current account’s personal profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Bio,
    Username,
    Photo,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Name {
        first: String,
        last: String,
    },
    Bio(String),
    /// An empty string represents a verified account without usernames, never a removal request.
    Username(String),
    Photo(PhotoSnapshot),
}
/// Exact TDLib photo ID (int64), not a file ID, and animation state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhotoIdentity {
    pub id: i64,
    pub animated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhotoSnapshot {
    pub main: Option<PhotoIdentity>,
    /// Only a native known fallback ID; null is not proof there is no fallback.
    pub public: Option<i64>,
    pub sticker: bool,
}
impl Value {
    pub fn field(&self) -> Field {
        match self {
            Self::Name { .. } => Field::Name,
            Self::Bio(_) => Field::Bio,
            Self::Username(_) => Field::Username,
            Self::Photo(_) => Field::Photo,
        }
    }
    pub fn valid(&self, bio_limit: Option<u32>) -> bool {
        match self {
            Self::Name { first, last } => plain(first, 64, false) && plain(last, 64, true),
            Self::Username(s) => ordinary_username(s),
            // Photo mutations use a private immutable JPEG proof, never a user-supplied ID.
            Self::Photo(_) => false,
            Self::Bio(text) => {
                bio_limit.is_some_and(|n| (1..=4096).contains(&n) && plain(text, n as usize, true))
            }
        }
    }
}
/// Only ordinary, non-collectible candidates. TDLib remains authoritative on availability.
fn ordinary_username(s: &str) -> bool {
    (5..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.ends_with('_')
        && !s.contains("__")
}
impl Snapshot {
    pub fn accepts(&self, candidate: &Value) -> bool {
        if candidate.field() != self.value.field() || !candidate.valid(self.bio_limit) {
            return false;
        }
        match (&self.value, candidate) {
            (Value::Username(old), Value::Username(new)) => !old.eq_ignore_ascii_case(new),
            (old, new) => old != new,
        }
    }
}
fn plain(s: &str, max: usize, allow_empty: bool) -> bool {
    (allow_empty || !s.is_empty())
        && s == s.trim()
        && s.chars().take(max + 1).count() <= max
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub owner: i64,
    pub value: Value,
    /// Actual TDLib option, never a guessed premium/default limit.
    pub bio_limit: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Verified(Value),
    Rejected(String),
    Unverified(String),
}
pub enum Command {
    Begin {
        serial: u64,
        field: Field,
    },
    CheckUsername {
        serial: u64,
        base: Snapshot,
        candidate: String,
    },
    Confirm {
        serial: u64,
        base: Snapshot,
        desired: Value,
    },
    ConfirmPhoto {
        serial: u64,
        base: Snapshot,
        photo: crate::media::SelectedProfilePhoto,
    },
    Cancel {
        serial: u64,
    },
}
#[derive(Clone)]
pub enum Event {
    Ready {
        serial: u64,
        field: Field,
        result: Result<Snapshot, String>,
    },
    UsernameChecked {
        serial: u64,
        candidate: String,
        result: Result<(), String>,
    },
    Settled {
        serial: u64,
        outcome: Outcome,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn username_no_removal_case_only_change_leading_number_or_silent_normalisation() {
        let base = Snapshot {
            owner: 55,
            bio_limit: None,
            value: Value::Username("old_name".into()),
        };
        for invalid in [
            "",
            "OLD_NAME",
            "ab",
            "new user",
            "_first",
            "end_",
            "dou__ble",
            "5first",
            "[name]",
            "@valid_name",
            " leading",
            "новый",
        ] {
            assert!(!base.accepts(&Value::Username(invalid.into())), "{invalid}");
        }
        assert!(base.accepts(&Value::Username("Good_123".into())));
    }
}
