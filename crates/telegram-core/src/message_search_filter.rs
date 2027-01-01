//! The ordinary in-chat filters available in signed TDLib 1.8.66.
//! Audio is a music/audio message, not a voice or video note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageSearchFilter {
    #[default]
    All,
    Photos,
    Videos,
    Files,
    Audio,
}
impl MessageSearchFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Photos,
        Self::Videos,
        Self::Files,
        Self::Audio,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All messages",
            Self::Photos => "Photos",
            Self::Videos => "Videos",
            Self::Files => "Files",
            Self::Audio => "Audio",
        }
    }
    pub fn accepts_query(self, query: &str) -> bool {
        let query = query.trim();
        (self != Self::All || !query.is_empty())
            && query.chars().take(257).count() <= 256
            && !query.contains('\0')
    }
    pub(crate) const fn native_type(self) -> &'static str {
        match self {
            Self::All => "searchMessagesFilterEmpty",
            Self::Photos => "searchMessagesFilterPhoto",
            Self::Videos => "searchMessagesFilterVideo",
            Self::Files => "searchMessagesFilterDocument",
            Self::Audio => "searchMessagesFilterAudio",
        }
    }
    pub(crate) fn accepts_content(self, content: &str) -> bool {
        match self {
            Self::All => true,
            Self::Photos => content == "messagePhoto",
            Self::Videos => content == "messageVideo",
            Self::Files => content == "messageDocument",
            Self::Audio => content == "messageAudio",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_only_browse_is_distinct_from_blank_all_search_and_strict_native_types() {
        assert!(!MessageSearchFilter::All.accepts_query("    "));
        for f in MessageSearchFilter::ALL {
            assert!(f.accepts_query("archive"));
            assert!(!f.accepts_query("a\0b"));
            assert!(!f.accepts_query(&"a".repeat(257)));
        }
        for (f, wire, content) in [
            (
                MessageSearchFilter::Photos,
                "searchMessagesFilterPhoto",
                "messagePhoto",
            ),
            (
                MessageSearchFilter::Videos,
                "searchMessagesFilterVideo",
                "messageVideo",
            ),
            (
                MessageSearchFilter::Files,
                "searchMessagesFilterDocument",
                "messageDocument",
            ),
            (
                MessageSearchFilter::Audio,
                "searchMessagesFilterAudio",
                "messageAudio",
            ),
        ] {
            assert!(f.accepts_query(""));
            assert_eq!(f.native_type(), wire);
            assert!(f.accepts_content(content));
            assert!(!f.accepts_content("messageVoiceNote"));
            assert!(!f.accepts_content("messageVideoNote"));
            assert!(!f.accepts_content("messageAnimation"));
            assert!(!f.accepts_content("messageText"));
        }
        assert_eq!(
            MessageSearchFilter::All.native_type(),
            "searchMessagesFilterEmpty"
        );
    }
}
