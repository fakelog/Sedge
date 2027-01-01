//! Actual received voice playback, separate from inbox/mention watermarks.
//! A worker may attest native consumed PCM only for its explicitly bound row.
use crate::{
    Message,
    media::{LocalMedia, MediaKind},
    read_receipts::server_message_id,
};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub epoch: u64,
    pub chat_id: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub chat_id: i64,
    pub message_id: i64,
    pub file_id: i32,
}
impl Target {
    pub fn from_voice(message: &Message) -> Option<Self> {
        let media = message.media.as_ref()?;
        (!message.outgoing
            && !message.channel_post
            && !message.is_text
            // A voice note is not one of TDLib's media album types.
            // A conflicting native album witness cannot earn content-open.
            && message.album.is_none()
            && server_message_id(message.id)
            && message.local_media.is_some()
            && media.kind == MediaKind::VoiceNote
            && media.voice_listened() == Some(false)
            && !media.spoiler
            && media.can_save()
            && media.file().download_completed)
            .then_some(Self {
                chat_id: message.chat_id,
                message_id: message.id,
                file_id: media.file().id,
            })
    }
}

/// The deliberate playback's exact view and message. Revocation by the
/// UI (including before native playback begins) and claiming at the wire
/// are linearized against the same atomic, not separate check/claim flags.
#[derive(Clone)]
pub struct Binding {
    scope: Scope,
    target: Target,
    state: Arc<AtomicU8>, // 0 binding, 1 actual proof, 2 revoked, 3 dispatched
}
impl fmt::Debug for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<voice playback binding>")
    }
}
impl PartialEq for Binding {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
}
impl Eq for Binding {}
impl Binding {
    pub fn new(scope: Scope, target: Target) -> Option<Self> {
        (scope.epoch != 0
            && target.chat_id == scope.chat_id
            && target.file_id > 0
            && server_message_id(target.message_id))
        .then_some(Self {
            scope,
            target,
            state: Arc::new(AtomicU8::new(0)),
        })
    }
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn target(&self) -> Target {
        self.target
    }
    pub fn revoke(&self) {
        let mut current = self.state.load(Ordering::Acquire);
        while current <= 1 {
            match self
                .state
                .compare_exchange_weak(current, 2, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }
    pub fn pending(&self) -> bool {
        self.state.load(Ordering::Acquire) <= 1
    }
    // Only the native playback worker calls this on actual consumed PCM,
    // not on submitted samples, seek snapshots, media metadata or download.
    pub(crate) fn attest(&self, local: &LocalMedia) -> Option<Proof> {
        self.state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(Proof {
            binding: self.clone(),
            local: local.clone(),
            issued: Instant::now(),
        })
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Proof {
    binding: Binding,
    local: LocalMedia,
    issued: Instant,
}
impl fmt::Debug for Proof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<actual voice playback proof>")
    }
}
impl Proof {
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
    pub fn matches_local(&self, local: &LocalMedia) -> bool {
        &self.local == local
    }
    pub fn revoke(&self) {
        self.binding.revoke();
    }
    pub(crate) fn live_at(&self, now: Instant) -> bool {
        self.binding.state.load(Ordering::Acquire) == 1
            && now
                .checked_duration_since(self.issued)
                .is_some_and(|elapsed| elapsed < Duration::from_millis(240))
    }
    pub(crate) fn claim(&self, now: Instant) -> bool {
        self.live_at(now)
            && self
                .binding
                .state
                .compare_exchange(1, 3, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Heard(Proof),
    Viewed(crate::video_content::Proof),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Context {
        scope: Option<Scope>,
    },
    AttemptFailed {
        binding: Binding,
    },
    VideoAttemptFailed {
        binding: crate::video_content::Binding,
    },
    Reset,
}
