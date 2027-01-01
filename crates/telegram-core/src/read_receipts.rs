//! Ordinary transcript viewing; no text crosses the native wire.
use crate::{Message, TextFormatting};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

// TDLib 1.8.66 MessageId::is_server: positive, 20 low bits zero,
// signed 31-bit server identifier. Excludes local/scheduled/sponsored IDs.
pub fn server_message_id(id: i64) -> bool {
    id > 0 && id <= (i64::from(i32::MAX) << 20) && id & ((1 << 20) - 1) == 0
}

/// Content stamp for the exact retained text row, not a wire identifier.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp(pub(crate) [u8; 32]);
impl fmt::Debug for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<row stamp>")
    }
}
impl Stamp {
    pub fn text_row(m: &Message) -> Option<Self> {
        Self::viewed_text_row(m, false)
    }
    /// A native manual-unread marker can be cleared by viewing an already-read
    /// or outgoing server text message. Normal inbox receipt reporting remains
    /// limited to incoming text. The marker flag comes only from the actor.
    pub fn viewed_text_row(m: &Message, clears_marker: bool) -> Option<Self> {
        if !server_message_id(m.id)
            || (m.outgoing && !clears_marker)
            || !m.is_text
            || m.text.trim().is_empty()
            || m.channel_post
            || m.media.is_some()
            // Nonzero native media album IDs are defined only for media.
            // A malformed album-tagged text row cannot earn a text receipt.
            || m.album.is_some()
            || m.poll.is_some()
            || matches!(m.formatting, TextFormatting::Invalid)
        {
            return None;
        }
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(&m.chat_id.to_le_bytes());
        digest.update(&m.id.to_le_bytes());
        digest.update(&m.timestamp.to_le_bytes());
        digest.update(&[u8::from(m.outgoing)]);
        digest.update(&(m.text.len() as u64).to_le_bytes());
        digest.update(m.text.as_bytes());
        digest.update(&[u8::from(matches!(m.formatting, TextFormatting::Styled(_)))]);
        for span in m.formatting.spans() {
            digest.update(&(span.range.start as u64).to_le_bytes());
            digest.update(&(span.range.end as u64).to_le_bytes());
            digest.update(&[span.kind as u8]);
        }
        Some(Self(
            digest.finish().as_ref().try_into().expect("SHA-256 length"),
        ))
    }
}

/// A short, one-shot native dispatch authorization. Revocation and dispatch
/// are linearized by the same atomic: a view cannot be submitted after a
/// revoked (or consumed) permit; claimed native operations are irreversible.
#[derive(Clone)]
pub struct Permit {
    state: Arc<AtomicU8>,
    issued: Instant,
}
impl fmt::Debug for Permit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<viewport permit>")
    }
}
impl Permit {
    const LIFE: Duration = Duration::from_millis(240);
    pub fn new() -> Self {
        Self {
            state: Arc::new(AtomicU8::new(0)),
            issued: Instant::now(),
        }
    }
    pub fn revoke(&self) {
        let _ = self
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
    }
    pub fn is_live_at(&self, now: Instant) -> bool {
        self.state.load(Ordering::Acquire) == 0
            && now
                .checked_duration_since(self.issued)
                .is_some_and(|age| age < Self::LIFE)
    }
    pub fn is_live(&self) -> bool {
        self.is_live_at(Instant::now())
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn is_revoked(&self) -> bool {
        self.state.load(Ordering::Acquire) == 1
    }

    pub(crate) fn claim(&self, now: Instant) -> bool {
        self.is_live_at(now)
            && self
                .state
                .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}
impl PartialEq for Permit {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
}
impl Eq for Permit {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub epoch: u64,
    pub chat_id: i64,
    /// Conservative floor: already read OR previously dispatched in this
    /// session. A verified native manual-unread marker uses zero to allow
    /// viewing already-read text; it is not an optimistic read-state claim.
    pub after_message_id: i64,
    /// Exact native marked-unread state without a same-view manual action hold.
    pub clears_marker: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    View {
        scope: Scope,
        message_id: i64,
        stamp: Stamp,
        permit: Permit,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Only the real worker can create a current chat scope. No membership
    /// inference, no stale chat ID reuse, no implicit openChat.
    Context {
        scope: Option<Scope>,
    },
    AttemptFailed,
    Reset,
}
