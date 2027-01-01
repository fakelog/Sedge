//! Reviewed changes to the current account’s personal profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Bio,
    Username,
    Photo,
    Birthday,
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
    Birthday(BirthdaySnapshot),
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
/// The signed native calendar permits an omitted year (TDLib uses zero).
/// This value is never initialized from a guessed/default birthday.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Birthdate {
    pub day: u8,
    pub month: u8,
    pub year: Option<u16>,
}
impl std::fmt::Debug for Birthdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Birthdate(..)")
    }
}
fn days_in_month(year: u16, month: u8) -> Option<u8> {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if leap { 29 } else { 28 }),
        _ => None,
    }
}
impl Birthdate {
    pub fn new(day: u8, month: u8, year: Option<u16>) -> Option<Self> {
        let value = Self { day, month, year };
        value.valid_calendar().then_some(value)
    }
    pub fn valid_calendar(self) -> bool {
        self.year.is_none_or(|y| (1800..=3000).contains(&y))
            && days_in_month(self.year.unwrap_or(0), self.month)
                .is_some_and(|max| (1..=max).contains(&self.day))
    }
    pub fn valid_candidate(self) -> bool {
        if !self.valid_calendar() {
            return false;
        }
        let Some(year) = self.year else {
            return true;
        };
        // UTC today is used only to reject future dates, not to choose a date.
        // No operating-system locale, timezone conversion or new dependency.
        let y = i64::from(year);
        let leaps_before = |n: i64| (n - 1) / 4 - (n - 1) / 100 + (n - 1) / 400;
        let days = 365 * (y - 1970) + leaps_before(y) - leaps_before(1970)
            + (1..self.month)
                .map(|m| i64::from(days_in_month(year, m).unwrap()))
                .sum::<i64>()
            + i64::from(self.day)
            - 1;
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|t| i64::try_from(t.as_secs() / 86_400).ok())
            .is_some_and(|today| days <= today)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BirthdaySnapshot {
    pub date: Option<Birthdate>,
    /// None means the audience could not be represented as an exact simple rule.
    pub visibility: Option<crate::privacy::Policy>,
}
impl Value {
    pub fn field(&self) -> Field {
        match self {
            Self::Name { .. } => Field::Name,
            Self::Bio(_) => Field::Bio,
            Self::Username(_) => Field::Username,
            Self::Photo(_) => Field::Photo,
            Self::Birthday(_) => Field::Birthday,
        }
    }
    pub fn valid(&self, bio_limit: Option<u32>) -> bool {
        match self {
            Self::Name { first, last } => plain(first, 64, false) && plain(last, 64, true),
            Self::Username(s) => ordinary_username(s),
            // Photo mutations use a private immutable JPEG proof, never a user-supplied ID.
            Self::Photo(_) => false,
            Self::Birthday(p) => {
                p.visibility.is_some() && p.date.is_some_and(Birthdate::valid_candidate)
            }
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
    pub fn can_remove_birthday(&self) -> bool {
        matches!(&self.value, Value::Birthday(b) if b.date.is_some_and(Birthdate::valid_calendar))
    }
    pub fn accepts(&self, candidate: &Value) -> bool {
        if candidate.field() != self.value.field() || !candidate.valid(self.bio_limit) {
            return false;
        }
        match (&self.value, candidate) {
            (Value::Username(old), Value::Username(new)) => !old.eq_ignore_ascii_case(new),
            (Value::Birthday(old), Value::Birthday(new)) => {
                old.visibility == new.visibility && old.date != new.date
            }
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
    /// A distinct deliberate removal, never an empty birthday edit.
    ConfirmBirthdayRemoval {
        serial: u64,
        base: Snapshot,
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
