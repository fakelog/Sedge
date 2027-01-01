//! Explicit, individually reviewed native group profile information.
use crate::members::MemberKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Title,
    Description,
}
impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Description => "Description",
        }
    }
    pub fn limit(self) -> usize {
        match self {
            Self::Title => 128,
            Self::Description => 255,
        }
    }
    /// Keep the preview and requested value identical. TDLib may normalize
    /// other input; an unexpected readback is never a verified change.
    pub fn valid(self, value: &str) -> bool {
        value.chars().count() <= self.limit()
            && (value.is_empty() || value.trim() == value)
            && (self != Self::Title || !value.is_empty())
            && !value.chars().any(|c| {
                (c.is_control() && !(c == '\n' && self == Self::Description))
                    || matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
            })
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Info {
    pub kind: MemberKind,
    pub title: String,
    pub description: String,
    pub editable: bool,
}
impl Info {
    pub fn value(&self, field: Field) -> &str {
        match field {
            Field::Title => &self.title,
            Field::Description => &self.description,
        }
    }
    pub(crate) fn with_value(&self, field: Field, value: String) -> Self {
        let mut next = self.clone();
        match field {
            Field::Title => next.title = value,
            Field::Description => next.description = value,
        }
        next
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    pub token: u64,
    pub field: Field,
    pub before: String,
    pub after: String,
}
#[derive(Clone, PartialEq, Eq)]
pub enum Outcome {
    Saved(Info),
    Rejected(String),
    Unverified(String),
}
pub enum Command {
    Browse {
        chat_id: i64,
        generation: u64,
    },
    Review {
        chat_id: i64,
        generation: u64,
        field: Field,
        desired: String,
    },
    Confirm {
        chat_id: i64,
        generation: u64,
        token: u64,
    },
    Dismiss {
        chat_id: i64,
        generation: u64,
    },
}
#[derive(Clone)]
pub enum Event {
    Ready {
        chat_id: i64,
        generation: u64,
        result: Result<Info, String>,
    },
    Review {
        chat_id: i64,
        generation: u64,
        review: Review,
    },
    Settled {
        chat_id: i64,
        generation: u64,
        outcome: Outcome,
    },
}
