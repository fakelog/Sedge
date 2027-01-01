//! Received video-note view witnesses. Decoding and elapsed time alone do not
//! open content: an exact progressed native frame must be painted by the
//! active, explicitly played note view first.
#[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
use crate::video::{Metadata, Phase};
use crate::{
    Message,
    content_open::{Scope, Target},
    media::{LocalMedia, MediaKind, VideoNote},
    read_receipts::server_message_id,
    video::{Snapshot, VideoFrame},
};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_AGE: Duration = Duration::from_millis(240);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    target: Target,
    note: VideoNote,
}
impl Source {
    pub fn from_message(message: &Message) -> Option<Self> {
        let media = message.media.as_ref()?;
        let note = media.video_note()?;
        (!message.outgoing
            && !message.channel_post
            && !message.is_text
            && message.album.is_none()
            && server_message_id(message.id)
            && message.local_media.is_some()
            && media.kind == MediaKind::VideoNote
            && !note.viewed()
            && !media.spoiler
            && media.can_save()
            && media.file().id > 0
            && media.file().download_completed
            && !media.file().download_active
            && note.matches_message(message.chat_id, message.id, media.file().id))
        .then_some(Self {
            target: Target {
                chat_id: message.chat_id,
                message_id: message.id,
                file_id: media.file().id,
            },
            note,
        })
    }
    pub fn target(self) -> Target {
        self.target
    }
    pub fn note(self) -> VideoNote {
        self.note
    }
}

/// One deliberate Play, not a reusable note-opening permit. Revocation and
/// physical native dispatch are linearized against the same atomic.
#[derive(Clone)]
pub struct Binding {
    scope: Scope,
    source: Source,
    state: Arc<AtomicU8>, // 0 waiting for actual paint, 1 proof, 2 revoked, 3 dispatched
}
impl fmt::Debug for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<video-note playback binding>")
    }
}
impl PartialEq for Binding {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
}
impl Eq for Binding {}
impl Binding {
    pub fn new(scope: Scope, source: Source) -> Option<Self> {
        (scope.epoch != 0
            && source.target.chat_id == scope.chat_id
            && source.target.file_id > 0
            && server_message_id(source.target.message_id)
            && !source.note.viewed())
        .then_some(Self {
            scope,
            source,
            state: Arc::new(AtomicU8::new(0)),
        })
    }
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn source(&self) -> Source {
        self.source
    }
    pub fn target(&self) -> Target {
        self.source.target
    }
    pub fn pending(&self) -> bool {
        self.state.load(Ordering::Acquire) <= 1
    }
    #[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
    pub(crate) fn can_start(&self) -> bool {
        self.state.load(Ordering::Acquire) == 0
    }
    pub fn revoke(&self) {
        let mut cur = self.state.load(Ordering::Acquire);
        while cur <= 1 {
            match self
                .state
                .compare_exchange_weak(cur, 2, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return,
                Err(got) => cur = got,
            }
        }
    }
}

/// Produced only by the native worker's real progressed playback branch,
/// never by its initial preview, seek/preroll, synthetic UI positions, or
/// generic decoded frames. The UI retains it alongside that exact image.
#[derive(Clone, PartialEq, Eq)]
pub struct FrameWitness {
    binding: Binding,
    local: LocalMedia,
    state: Snapshot,
    frame_position: u64,
    issued: Instant,
}
impl fmt::Debug for FrameWitness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<progressed native video-note frame>")
    }
}
impl FrameWitness {
    pub fn matches(
        &self,
        binding: &Binding,
        local: &LocalMedia,
        state: Snapshot,
        frame: &VideoFrame,
    ) -> bool {
        &self.binding == binding
            && &self.local == local
            && self.state == state
            && self.frame_position == frame.position_us
            && state.metadata.frame_bytes() == Some(frame.pixels.len())
            && self.binding.state.load(Ordering::Acquire) == 0
            && fresh(self.issued, Instant::now())
    }
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
    /// The caller must actually paint this retained frame into the focused
    /// visible modal's native scene; success is not inferred from decode or a
    /// position event. The short-lived worker seal cannot be invented by UI.
    pub fn present(&self) -> Option<Proof> {
        let now = Instant::now();
        if !fresh(self.issued, now) {
            return None;
        }
        self.binding
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(Proof {
            binding: self.binding.clone(),
            local: self.local.clone(),
            issued: now,
        })
    }
}
fn fresh(issued: Instant, now: Instant) -> bool {
    now.checked_duration_since(issued)
        .is_some_and(|elapsed| elapsed < MAX_AGE)
}

/// Only a progressed native frame's witness can yield this one-use proof.
/// Native status is updated solely by TDLib, never by creating this value.
#[derive(Clone, PartialEq, Eq)]
pub struct Proof {
    binding: Binding,
    local: LocalMedia,
    issued: Instant,
}
impl fmt::Debug for Proof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<painted video-note proof>")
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
        self.binding.state.load(Ordering::Acquire) == 1 && fresh(self.issued, now)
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

#[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
struct Playing {
    binding: Binding,
    metadata: Metadata,
    origin: u64,
    last_pts: u64,
    started: Instant,
}
/// Worker-only witness mint. Its caller runs after actual decoder validation
/// and emits witnesses exclusively at the native playback clock's due frames.
#[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
pub(crate) struct Tracker {
    local: LocalMedia,
    file: i32,
    playing: Option<Playing>,
}
#[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
impl Tracker {
    pub(crate) fn new(local: LocalMedia, file: i32) -> Self {
        Self {
            local,
            file,
            playing: None,
        }
    }
    pub(crate) fn begin(&mut self, binding: Binding, origin_us: u64, metadata: Metadata) -> bool {
        self.clear();
        if binding.target().file_id != self.file
            || !binding.can_start()
            || !binding.source().note().matches_metadata(metadata)
            || origin_us >= metadata.duration_us
        {
            binding.revoke();
            return false;
        }
        self.playing = Some(Playing {
            binding,
            metadata,
            origin: origin_us,
            last_pts: origin_us,
            started: Instant::now(),
        });
        true
    }
    pub(crate) fn clear(&mut self) {
        if let Some(playing) = self.playing.take() {
            playing.binding.revoke();
        }
    }
    pub(crate) fn witness(&mut self, state: Snapshot, frame: &VideoFrame) -> Option<FrameWitness> {
        let p = self.playing.as_mut()?;
        if p.binding.state.load(Ordering::Acquire) != 0
            || state.phase != Phase::Playing
            || state.metadata != p.metadata
            || state.position_us <= p.origin
            || state.position_us >= p.metadata.duration_us
            || frame.position_us <= p.last_pts
            || frame.position_us > state.position_us
            || p.metadata.frame_bytes() != Some(frame.pixels.len())
            // Real post-Play elapsed time is necessary but insufficient: both
            // native clock and decoded presentation timestamp must progress.
            || p.started.elapsed() < Duration::from_millis(20)
        {
            return None;
        }
        p.last_pts = frame.position_us;
        Some(FrameWitness {
            binding: p.binding.clone(),
            local: self.local.clone(),
            state,
            frame_position: frame.position_us,
            issued: Instant::now(),
        })
    }
}
#[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
impl Drop for Tracker {
    fn drop(&mut self) {
        self.clear();
    }
}
