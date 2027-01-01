//! Explicit local H.264 MP4 preview, optionally with a supported AAC track.
//! No Telegram actions, URL, autoplay, external player or file access outside a LocalMedia proof.
use crate::media::{AnimationPreview, LocalMedia, VideoNote};
use async_channel::{Receiver, Sender};

pub const MAX_VIDEO_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;
#[cfg(any(test, all(target_os = "linux", feature = "native-video")))]
const MAX_BYTES: u64 = MAX_VIDEO_UPLOAD_BYTES;
const MAX_DURATION_US: u64 = 600_000_000;
/// Actual MP4 demux metadata for outgoing review, not decoded playback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadMetadata {
    pub width: u32,
    pub height: u32,
    pub duration_us: u64,
    pub has_audio: bool,
}
impl UploadMetadata {
    pub fn duration_seconds(self) -> u32 {
        // Native inputVideo uses whole seconds; round up a fractional final
        // sample. Only positive bounded values can enter SelectedVideo.
        self.duration_us
            .div_ceil(1_000_000)
            .min(u64::from(u32::MAX)) as u32
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    fn valid(self) -> bool {
        (1..=1280).contains(&self.width)
            && (1..=720).contains(&self.height)
            && (1..=MAX_DURATION_US).contains(&self.duration_us)
    }
}
pub(crate) fn inspect_upload(bytes: &[u8]) -> Result<UploadMetadata, &'static str> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_VIDEO_UPLOAD_BYTES {
        return Err("Select an MP4 video up to 8 MiB.");
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        let metadata = native::inspect_upload(bytes)?;
        if !metadata.valid() {
            return Err("The video metadata exceeds supported limits.");
        }
        Ok(metadata)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        Err("MP4 video sending requires the native-video build.")
    }
}

/// Verify every decoded picture before authorizing an already-prepared note.
pub(crate) fn verify_note(
    bytes: Vec<u8>,
    meta: UploadMetadata,
) -> Result<VideoFrame, &'static str> {
    if meta.has_audio
        || meta.width != meta.height
        || !(1..=640).contains(&meta.width)
        || !(1..=60_000_000).contains(&meta.duration_us)
    {
        return Err("Choose a silent square H.264 MP4, up to 640 × 640 and 60 seconds.");
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut decoder =
            native::Decoder::open(bytes).map_err(|_| "Cannot decode this video note.")?;
        let native = decoder.metadata;
        if (
            native.width,
            native.height,
            native.duration_us,
            native.audio_frames,
        ) != (meta.width, meta.height, meta.duration_us, None)
        {
            return Err("The decoded video does not match the selected silent square clip.");
        }
        let side = i64::from(meta.width);
        let mut first = None;
        let mut total = 0u64;
        loop {
            let next = decoder
                .next()
                .map_err(|_| "Cannot verify all frames of this video note.")?;
            if start.elapsed() > Duration::from_secs(8) {
                return Err("This clip exceeds the video note review budget.");
            }
            let Some(mut frame) = next else {
                break;
            };
            total += u64::from(meta.width) * u64::from(meta.height);
            if total > 96_000_000 || Some(frame.pixels.len()) != native.frame_bytes() {
                return Err("This clip exceeds the video note review budget.");
            }
            for (y, row) in frame
                .pixels
                .chunks_exact_mut(meta.width as usize * 4)
                .enumerate()
            {
                let dy = 2 * y as i64 + 1 - side;
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let dx = 2 * x as i64 + 1 - side;
                    if dx * dx + dy * dy > side * side {
                        if pixel[..3] != [0, 0, 0] {
                            return Err(
                                "Every frame must already be black outside the visible circle.",
                            );
                        }
                        if first.is_none() {
                            pixel.fill(0);
                        }
                    }
                }
            }
            if first.is_none() {
                first = Some(frame);
            }
        }
        first.ok_or("The selected video note has no decoded picture.")
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        let _ = bytes;
        Err("Video notes require the native-video build.")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub width: u32,
    pub height: u32,
    pub duration_us: u64,
    /// Exact native 48kHz output frame duration for an audible AAC track.
    /// None is the independently supported silent-video path.
    pub audio_frames: Option<u64>,
}
impl Metadata {
    pub fn frame_bytes(self) -> Option<usize> {
        if self.width == 0
            || self.height == 0
            || self.width > 1280
            || self.height > 720
            || self.duration_us == 0
            || self.duration_us > MAX_DURATION_US
            || self.audio_frames.is_some_and(|frames| {
                frames == 0 || frames > 28_800_000 || frames_to_us(frames) != self.duration_us
            })
        {
            return None;
        }
        (self.width as usize)
            .checked_mul(self.height as usize)?
            .checked_mul(4)
    }
}

pub(crate) fn frames_to_us(frames: u64) -> u64 {
    (frames.saturating_mul(1_000_000).saturating_add(24_000)) / 48_000
}
#[cfg(all(target_os = "linux", feature = "native-video"))]
fn us_to_frames(us: u64) -> u64 {
    us.saturating_mul(48_000).saturating_add(500_000) / 1_000_000
}

pub struct VideoFrame {
    pub position_us: u64,
    /// Native BGRA pixels, tightly packed, length exactly width × height × 4.
    pub pixels: Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Paused,
    Playing,
    Ended,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub metadata: Metadata,
    pub position_us: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Play,
    /// Explicit reviewed received note playback, not a seek/decode request.
    PlayNote(crate::video_content::Binding),
    Pause,
    Seek(u64),
    Stop,
}
pub enum Event {
    /// The frame is actually decoded and contains exactly the supplied metadata's pixels.
    Frame {
        state: Snapshot,
        frame: VideoFrame,
    },
    /// A genuinely progressed playing frame for a deliberate received-note
    /// binding. It is not a viewed proof until native UI paint confirms it.
    NoteFrame {
        state: Snapshot,
        frame: VideoFrame,
        witness: crate::video_content::FrameWitness,
    },
    State(Snapshot),
    Failed(String),
    Closed,
}
pub struct Video {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
}

#[cfg(all(target_os = "linux", feature = "native-video"))]
#[path = "av_playback.rs"]
mod av;
#[cfg(all(target_os = "linux", feature = "native-video"))]
#[path = "video_native.rs"]
mod native;

pub fn available() -> bool {
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        native::available()
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        false
    }
}
pub fn ready_to_open() -> bool {
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        available() && worker::idle()
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        false
    }
}
pub fn start(local: LocalMedia, file_id: i32) -> Result<Video, String> {
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        worker::start(local, file_id)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        let _ = (local, file_id);
        Err("Local MP4 playback is not enabled in this build (native-video).".into())
    }
}
/// A typed received note binds the file ID; callers cannot substitute an
/// arbitrary file ID for the reviewed note dimensions/duration or authority.
pub fn start_note(local: LocalMedia, note: VideoNote) -> Result<Video, String> {
    if !note.playback_allowed() {
        return Err("The received video message is not available for local playback.".into());
    }
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        worker::start_note(local, note)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        let _ = (local, note);
        Err("Local MP4 playback is not enabled in this build (native-video).".into())
    }
}

/// The animation path cannot select an audio output, even if the downloaded
/// bytes contain an unexpected supported AAC track.
pub fn start_animation(local: LocalMedia, preview: AnimationPreview) -> Result<Video, String> {
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        worker::start_animation(local, preview)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        let _ = (local, preview);
        Err("Local silent MP4 animation playback requires the native-video build.".into())
    }
}

#[cfg(all(target_os = "linux", feature = "native-video"))]
mod worker {
    use super::{native::Decoder, *};
    use crate::{pcm::PlaybackLease, video_content::Tracker};
    use std::{
        thread,
        time::{Duration, Instant},
    };
    #[derive(Clone, Copy)]
    pub(super) enum Output {
        Default,
        #[cfg(test)]
        Null,
    }
    pub(super) fn idle() -> bool {
        PlaybackLease::idle()
    }
    // Animation has no output-device choice and cannot reach the audible
    // worker or mint a note witness. All sources share one playback lease.
    #[derive(Clone, Copy)]
    enum Playback {
        Video { file_id: i32, output: Output },
        Note { note: VideoNote, output: Output },
        Animation(AnimationPreview),
    }
    pub(super) fn start(local: LocalMedia, file_id: i32) -> Result<Video, String> {
        spawn(
            local,
            Playback::Video {
                file_id,
                output: Output::Default,
            },
        )
    }
    pub(super) fn start_note(local: LocalMedia, note: VideoNote) -> Result<Video, String> {
        spawn(
            local,
            Playback::Note {
                note,
                output: Output::Default,
            },
        )
    }
    pub(super) fn start_animation(
        local: LocalMedia,
        preview: AnimationPreview,
    ) -> Result<Video, String> {
        spawn(local, Playback::Animation(preview))
    }
    #[cfg(test)]
    pub(super) fn start_null(local: LocalMedia, file_id: i32) -> Result<Video, String> {
        spawn(
            local,
            Playback::Video {
                file_id,
                output: Output::Null,
            },
        )
    }
    fn spawn(local: LocalMedia, playback: Playback) -> Result<Video, String> {
        if !available() {
            return Err("Installed FFmpeg version is incompatible with native-video.".into());
        }
        let active = PlaybackLease::acquire()?;
        let (commands, rx) = async_channel::bounded(8);
        let (tx, events) = async_channel::bounded(2);
        thread::Builder::new()
            .name("sedge-local-video".into())
            .spawn(move || {
                let result = run(local, playback, &rx, &tx);
                // Decoder and its buffers are gone before releasing the gate.
                drop(active);
                // Never publish a successful-looking Closed after a dropped failure.
                if let Err(e) = result {
                    if tx.try_send(Event::Failed(e)).is_err() {
                        return;
                    }
                }
                let _ = tx.try_send(Event::Closed);
            })
            .map_err(|_| "Could not start the local video worker.".to_string())?;
        Ok(Video { commands, events })
    }

    pub(super) fn canceled(rx: &Receiver<Command>, tx: &Sender<Event>) -> bool {
        rx.is_closed() || tx.is_closed()
    }
    pub(super) fn send_event(
        tx: &Sender<Event>,
        rx: &Receiver<Command>,
        mut event: Event,
    ) -> Result<(), String> {
        // One frame per event, two queued maximum. A brief UI stall must
        // backpressure both frames and command outcomes without dropping
        // Pause/Seek/Ended state or accumulating BGRA allocations.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if canceled(rx, tx) {
                return Err("Local video preview was closed.".into());
            }
            match tx.try_send(event) {
                Ok(()) => return Ok(()),
                Err(async_channel::TrySendError::Full(e)) => {
                    if Instant::now() >= deadline {
                        return Err("Local video display could not keep up.".into());
                    }
                    event = e;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(async_channel::TrySendError::Closed(_)) => {
                    return Err("Local video preview was closed.".into());
                }
            }
        }
    }
    pub(super) fn send_frame(
        tx: &Sender<Event>,
        rx: &Receiver<Command>,
        state: Snapshot,
        frame: VideoFrame,
    ) -> Result<(), String> {
        send_event(tx, rx, Event::Frame { state, frame })
    }
    pub(super) fn playing_frame(
        state: Snapshot,
        frame: VideoFrame,
        tracker: &mut Tracker,
    ) -> Event {
        match tracker.witness(state, &frame) {
            Some(witness) => Event::NoteFrame {
                state,
                frame,
                witness,
            },
            None => Event::Frame { state, frame },
        }
    }
    pub(super) fn send_state(
        tx: &Sender<Event>,
        rx: &Receiver<Command>,
        state: Snapshot,
    ) -> Result<(), String> {
        send_event(tx, rx, Event::State(state))
    }
    #[cfg(test)]
    #[test]
    fn bounded_frame_backpressure_preserves_native_pause_state() {
        let (tx, events) = async_channel::bounded(1);
        let (_commands, rx) = async_channel::bounded(1);
        let meta = Metadata {
            width: 160,
            height: 90,
            duration_us: 2_000_000,
            audio_frames: None,
        };
        let playing = Snapshot {
            phase: Phase::Playing,
            metadata: meta,
            position_us: 83_333,
        };
        let paused = Snapshot {
            phase: Phase::Paused,
            ..playing
        };
        tx.try_send(Event::Frame {
            state: playing,
            frame: VideoFrame {
                position_us: 83_333,
                pixels: vec![0; 160 * 90 * 4],
            },
        })
        .ok()
        .unwrap();
        let drain = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            assert!(
                matches!(events.recv_blocking().unwrap(),Event::Frame{state,..} if state==playing)
            );
            assert!(matches!(events.recv_blocking().unwrap(),Event::State(s) if s==paused));
        });
        send_state(&tx, &rx, paused).unwrap();
        drain.join().unwrap();
    }
    #[cfg(test)]
    #[test]
    fn actual_silent_animation_rejects_same_file_note_play_and_never_mints_note_frame() {
        use crate::{
            Message,
            content_open::Scope,
            media::{FileTransfer, MediaAttachment},
            video_content::{Binding, Source},
        };
        use serde_json::json;
        use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).unwrap();
        let dir = Temp(std::env::temp_dir().join(format!(
            "sedge-animation-kind-{:032x}",
            u128::from_le_bytes(random)
        )));
        fs::DirBuilder::new().mode(0o700).create(&dir.0).unwrap();
        let path = dir.0.join("synthetic-square.mp4");
        // Real square silent video deliberately shared by two different
        // media domains. Geometry and file-ID equality are insufficient.
        let bytes = include_bytes!("../tests/fixtures/synthetic-video-note.mp4");
        fs::write(&path, bytes).unwrap();
        let file = json!({"@type":"file","id":77,"size":bytes.len(),"local":{"@type":"localFile","path":path,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}});
        let local =
            LocalMedia::verify(&dir.0, &file, &FileTransfer::from_file(&file).unwrap()).unwrap();
        let mut raw = json!({"@type":"message","id":1048576,"chat_id":11,"is_outgoing":false,"is_channel_post":false,"can_be_saved":true,"media_album_id":"0","paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{"@type":"messageVideoNote","is_secret":false,"is_viewed":false,"video_note":{"@type":"videoNote","length":160,"duration":2,"video":file}}});
        let row = Message {
            id: 1048576,
            chat_id: 11,
            timestamp: 1,
            sender: "Fixture".into(),
            outgoing: false,
            text: "Video message".into(),
            is_text: false,
            formatting: Default::default(),
            reply_to_id: None,
            contact_card: None,
            channel_post: false,
            comment_count: None,
            media: MediaAttachment::from_message(&raw),
            static_location: None,
            local_media: Some(local.clone()),
            album: None,
            reactions: None,
            poll: None,
            bot_keyboard: None,
        };
        let binding = Binding::new(
            Scope {
                epoch: 7,
                chat_id: 11,
            },
            Source::from_message(&row).unwrap(),
        )
        .unwrap();
        raw["id"] = json!(2097152);
        raw["content"] = json!({"@type":"messageAnimation","is_secret":false,"has_spoiler":false,"animation":{"@type":"animation","width":160,"height":160,"duration":2,"mime_type":"video/mp4","animation":file}});
        let preview = MediaAttachment::from_message(&raw)
            .unwrap()
            .animation_preview()
            .unwrap();
        let (commands, rx) = async_channel::bounded(8);
        let (tx, events) = async_channel::bounded(2);
        // Internal worker path only; no output device, native account or
        // competing process-global lease during the already parallel unit lane.
        let worker = thread::spawn(move || run(local, Playback::Animation(preview), &rx, &tx));
        let next = || {
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                if let Ok(event) = events.try_recv() {
                    return event;
                }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(2));
            }
        };
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Paused,
                    position_us: 0,
                    ..
                },
                ..
            }
        ));
        commands
            .try_send(Command::PlayNote(binding.clone()))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while binding.pending() {
            assert!(Instant::now() < until, "wrong-domain note play not revoked");
            thread::sleep(Duration::from_millis(2));
        }
        commands.try_send(Command::Seek(1_000_000)).unwrap();
        assert!(
            matches!(
                next(),
                Event::Frame {
                    state: Snapshot {
                        phase: Phase::Paused,
                        position_us: 1_000_000,
                        ..
                    },
                    ..
                }
            ),
            "wrong-domain play did not begin motion or mint proof"
        );
        commands.try_send(Command::Play).unwrap();
        assert!(matches!(
            next(),
            Event::State(Snapshot {
                phase: Phase::Playing,
                ..
            })
        ));
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Playing,
                    ..
                },
                ..
            }
        ));
        commands.try_send(Command::Stop).unwrap();
        assert!(worker.join().unwrap().is_ok());
    }
    fn seek_frame(
        decoder: &mut Decoder,
        requested: u64,
        rx: &Receiver<Command>,
        tx: &Sender<Event>,
    ) -> Result<(VideoFrame, bool), String> {
        let target = requested.min(decoder.metadata.duration_us - 1);
        decoder.seek(target)?;
        let mut nearest = None;
        // A keyframe may precede the request. Decode actual intervening frames,
        // but bound preroll and never use an invented timestamp.
        for _ in 0..1200 {
            if canceled(rx, tx) {
                return Err("Local video preview was closed.".into());
            }
            match decoder.next()? {
                Some(frame) if frame.position_us >= target => return Ok((frame, false)),
                Some(frame) => nearest = Some(frame),
                None => {
                    return nearest
                        .map(|f| (f, true))
                        .ok_or_else(|| "No decoded frame at that seek position.".into());
                }
            }
        }
        Err("The video requires more than 1200 frames of seek preroll.".into())
    }
    fn run(
        local: LocalMedia,
        playback: Playback,
        rx: &Receiver<Command>,
        tx: &Sender<Event>,
    ) -> Result<(), String> {
        if canceled(rx, tx) {
            return Ok(());
        }
        let file_id = match playback {
            Playback::Video { file_id, .. } => file_id,
            Playback::Note { note, .. } => note.file_id(),
            Playback::Animation(preview) => preview.file_id(),
        };
        let bytes = local.read_verified(file_id, MAX_BYTES)?;
        let decoder = Decoder::open(bytes)?;
        if canceled(rx, tx) {
            return Ok(());
        }
        let mut tracker = Tracker::new(local, file_id);
        let result = match playback {
            Playback::Animation(preview) => {
                if !preview.accepts_decoded(decoder.metadata) {
                    return Err("Only silent H.264 MP4 animations matching the reviewed geometry and duration are supported.".into());
                }
                run_silent(decoder, rx, tx, None, &mut tracker)
            }
            Playback::Note { note, output } => {
                if !note.playback_allowed() || !note.matches_metadata(decoder.metadata) {
                    return Err("The downloaded video message does not match its square dimensions, duration or playback authority.".into());
                }
                run_regular(decoder, output, rx, tx, Some(note), &mut tracker)
            }
            Playback::Video { output, .. } => {
                run_regular(decoder, output, rx, tx, None, &mut tracker)
            }
        };
        tracker.clear();
        result
    }
    fn run_regular(
        decoder: Decoder,
        output: Output,
        rx: &Receiver<Command>,
        tx: &Sender<Event>,
        note: Option<VideoNote>,
        tracker: &mut Tracker,
    ) -> Result<(), String> {
        if decoder.metadata.audio_frames.is_some() {
            super::av::run(decoder, output, rx, tx, note, tracker)
        } else {
            run_silent(decoder, rx, tx, note, tracker)
        }
    }
    fn run_silent(
        mut decoder: Decoder,
        rx: &Receiver<Command>,
        tx: &Sender<Event>,
        note: Option<crate::media::VideoNote>,
        tracker: &mut Tracker,
    ) -> Result<(), String> {
        let first = decoder
            .next()?
            .ok_or("The downloaded video contains no decodable frames.")?;
        let mut state = Snapshot {
            phase: Phase::Paused,
            metadata: decoder.metadata,
            position_us: first.position_us,
        };
        send_frame(tx, rx, state, first)?;
        let mut pending: Option<VideoFrame> = None;
        let mut eof = false;
        let mut anchor = Instant::now();
        let mut anchor_pts = state.position_us;
        loop {
            if canceled(rx, tx) {
                return Ok(());
            }
            let command = if state.phase == Phase::Playing {
                rx.try_recv().ok()
            } else {
                rx.recv_blocking().ok()
            };
            if let Some(command) = command {
                match command {
                    Command::Stop => return Ok(()),
                    Command::Pause if state.phase == Phase::Playing => {
                        tracker.clear();
                        state.phase = Phase::Paused;
                        send_state(tx, rx, state)?;
                    }
                    Command::PlayNote(binding)
                        if note != Some(binding.source().note()) || !binding.can_start() =>
                    {
                        binding.revoke()
                    }
                    play @ (Command::Play | Command::PlayNote(_))
                        if state.phase != Phase::Playing =>
                    {
                        tracker.clear();
                        if state.phase == Phase::Ended {
                            let (frame, at_eof) = seek_frame(&mut decoder, 0, rx, tx)?;
                            state.position_us = frame.position_us;
                            state.phase = Phase::Paused;
                            pending = None;
                            eof = at_eof;
                            send_frame(tx, rx, state, frame)?;
                        }
                        if let Command::PlayNote(binding) = play {
                            if !tracker.begin(binding.clone(), state.position_us, state.metadata) {
                                binding.revoke();
                                continue;
                            }
                        }
                        state.phase = Phase::Playing;
                        anchor = Instant::now();
                        anchor_pts = state.position_us;
                        send_state(tx, rx, state)?;
                    }
                    Command::PlayNote(binding) => binding.revoke(),
                    Command::Play | Command::Pause => tracker.clear(),
                    Command::Seek(position) => {
                        tracker.clear();
                        let (frame, at_eof) = seek_frame(&mut decoder, position, rx, tx)?;
                        pending = None;
                        eof = at_eof;
                        state.position_us = frame.position_us;
                        if state.phase == Phase::Ended {
                            state.phase = Phase::Paused;
                        }
                        anchor = Instant::now();
                        anchor_pts = state.position_us;
                        send_frame(tx, rx, state, frame)?;
                    }
                }
                continue;
            }
            if state.phase != Phase::Playing {
                return Ok(());
            }
            if pending.is_none() && !eof {
                pending = decoder.next()?;
                eof = pending.is_none();
            }
            let next_pts = pending
                .as_ref()
                .map(|f| f.position_us)
                .unwrap_or(state.metadata.duration_us);
            let due = anchor + Duration::from_micros(next_pts.saturating_sub(anchor_pts));
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                if !wait.is_zero() {
                    thread::sleep(wait.min(Duration::from_millis(10)));
                    continue;
                }
            }
            if let Some(frame) = pending.take() {
                state.position_us = frame.position_us;
                // If rendering was delayed, preserve realtime pacing rather
                // than sending an arbitrarily fast burst of overdue frames.
                if Instant::now().saturating_duration_since(due) > Duration::from_millis(100) {
                    anchor = Instant::now();
                    anchor_pts = state.position_us;
                }
                send_event(tx, rx, playing_frame(state, frame, tracker))?;
            } else {
                tracker.clear();
                state.phase = Phase::Ended;
                state.position_us = state.metadata.duration_us;
                send_state(tx, rx, state)?;
            }
        }
    }
}

#[cfg(all(test, target_os = "linux", feature = "native-video"))]
mod native_tests {
    use super::{native::Decoder, *};
    use crate::media::LocalMedia;
    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/synthetic-bars.mp4");
    fn checksum(bytes: &[u8]) -> u64 {
        bytes.iter().fold(14695981039346656037u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(1099511628211)
        })
    }
    #[test]
    fn upload_probe_checks_actual_mp4_metadata_without_decoding_or_playback() {
        assert_eq!(
            inspect_upload(FIXTURE).unwrap(),
            UploadMetadata {
                width: 160,
                height: 90,
                duration_us: 2_000_000,
                has_audio: false
            }
        );
        let a = inspect_upload(include_bytes!("../tests/fixtures/synthetic-av-sync.mp4")).unwrap();
        assert!(a.has_audio);
        assert_eq!((a.width, a.height), (160, 90));
        assert!(a.duration_us > 0);
        assert!(inspect_upload(b"not video").is_err());
        assert!(inspect_upload(&FIXTURE[..FIXTURE.len() / 2]).is_err());
        let mut corrupt = FIXTURE.to_vec();
        let sample = corrupt.windows(4).position(|v| v == b"mdat").unwrap() + 4;
        corrupt[sample..sample + 4].copy_from_slice(&[0xff; 4]);
        assert!(inspect_upload(&corrupt).is_err());
        // The tkhd native display matrix must agree with the reviewed geometry.
        let mut rotated = FIXTURE.to_vec();
        let track = rotated.windows(4).position(|v| v == b"tkhd").unwrap() + 4;
        let matrix = track + if rotated[track] == 1 { 52 } else { 40 };
        for (index, word) in [0i32, 0x10000, 0, -0x10000, 0, 0, 0, 0, 0x40000000]
            .into_iter()
            .enumerate()
        {
            rotated[matrix + 4 * index..matrix + 4 * index + 4]
                .copy_from_slice(&word.to_be_bytes());
        }
        assert!(inspect_upload(&rotated).is_err());
        let mut wrong = FIXTURE.to_vec();
        wrong[8..12].copy_from_slice(b"xxxx");
        assert!(inspect_upload(&wrong).is_err());
    }
    #[test]
    fn actual_square_received_note_metadata_and_bgra_frames_are_native() {
        let mut decoded =
            Decoder::open(include_bytes!("../tests/fixtures/synthetic-video-note.mp4").to_vec())
                .unwrap();
        assert_eq!(
            decoded.metadata,
            Metadata {
                width: 160,
                height: 160,
                duration_us: 2_000_000,
                audio_frames: None
            }
        );
        let first = decoded.next().unwrap().unwrap();
        assert_eq!(first.position_us, 0);
        assert_eq!(first.pixels.len(), 160 * 160 * 4);
        assert!(first.pixels.chunks_exact(4).all(|p| p[3] == 255));
        let second = decoded.next().unwrap().unwrap();
        assert!(second.position_us > first.position_us);
        assert_ne!(checksum(&first.pixels), checksum(&second.pixels));
    }
    #[test]
    fn real_h264_memory_bgra_frames_duration_and_seek() {
        let mut d = Decoder::open(FIXTURE.to_vec()).unwrap();
        assert_eq!(
            d.metadata,
            Metadata {
                width: 160,
                height: 90,
                duration_us: 2_000_000,
                audio_frames: None
            }
        );
        let mut frames = vec![];
        while let Some(frame) = d.next().unwrap() {
            assert_eq!(frame.pixels.len(), 160 * 90 * 4);
            assert!(frame.pixels.chunks_exact(4).all(|p| p[3] == 255));
            if frames.is_empty() {
                let red = &frame.pixels[(45 * 160 + 20) * 4..][..4];
                let blue = &frame.pixels[(45 * 160 + 100) * 4..][..4];
                assert!(red[2] > 200 && red[0] < 50 && red[1] < 50);
                assert!(blue[0] > 200 && blue[1] < 50 && blue[2] < 50);
            }
            frames.push((frame.position_us, checksum(&frame.pixels)));
        }
        assert_eq!(frames.len(), 24);
        assert_eq!(frames[0].0, 0);
        assert_eq!(frames[23].0, 1_916_667);
        assert!(
            frames
                .windows(2)
                .all(|p| p[0].0 < p[1].0 && p[0].1 != p[1].1)
        );
        d.seek(1_000_000).unwrap();
        let mut after = vec![];
        while let Some(frame) = d.next().unwrap() {
            after.push((frame.position_us, checksum(&frame.pixels)));
        }
        assert_eq!(after, frames[12..]);
        assert!(d.seek(2_000_000).is_err());
    }
    #[test]
    fn native_video_rejects_wrong_container_truncation_and_secondary_io() {
        assert!(Decoder::open(b"not media".to_vec()).is_err());
        assert!(Decoder::open(FIXTURE[..32].to_vec()).is_err());
        // The tkhd native display matrix must agree with the reviewed geometry.
        let mut rotated = FIXTURE.to_vec();
        let track = rotated.windows(4).position(|v| v == b"tkhd").unwrap() + 4;
        let matrix = track + if rotated[track] == 1 { 52 } else { 40 };
        for (index, word) in [0i32, 0x10000, 0, -0x10000, 0, 0, 0, 0, 0x40000000]
            .into_iter()
            .enumerate()
        {
            rotated[matrix + 4 * index..matrix + 4 * index + 4]
                .copy_from_slice(&word.to_be_bytes());
        }
        assert!(inspect_upload(&rotated).is_err());
        let mut wrong = FIXTURE.to_vec();
        wrong[8..12].copy_from_slice(b"xxxx");
        assert!(Decoder::open(wrong).is_err());
        let mut corrupt = FIXTURE.to_vec();
        let sample = corrupt.windows(4).position(|v| v == b"mdat").unwrap() + 4;
        // Damage only the synthetic clip's first length-prefixed H.264 NAL.
        corrupt[sample..sample + 4].copy_from_slice(&[0xff; 4]);
        let mut broken = Decoder::open(corrupt).unwrap();
        assert!(broken.next().is_err());
        let mut d = Decoder::open(FIXTURE.to_vec()).unwrap();
        assert!(d.secondary_denied());
        assert!(d.next().is_err());
    }

    #[test]
    fn received_animation_actual_h264_decode_rejects_audio_and_mismatched_geometry() {
        use crate::media::MediaAttachment;
        let raw = serde_json::json!({"@type":"message","chat_id":11,"id":1048576,"is_outgoing":false,"is_channel_post":false,"media_album_id":"0","is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"paid_message_star_count":0,"can_be_saved":true,"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{"@type":"messageAnimation","has_spoiler":false,"is_secret":false,"animation":{"@type":"animation","width":160,"height":90,"duration":2,"mime_type":"video/mp4","animation":{"@type":"file","id":77,"size":FIXTURE.len(),"local":{"@type":"localFile","is_downloading_completed":true},"remote":{"@type":"remoteFile"}}}}});
        let preview = MediaAttachment::from_message(&raw)
            .unwrap()
            .animation_preview()
            .unwrap();
        let mut d = Decoder::open(FIXTURE.to_vec()).unwrap();
        assert!(preview.accepts_decoded(d.metadata));
        let first = d.next().unwrap().unwrap();
        let second = d.next().unwrap().unwrap();
        assert_eq!(first.position_us, 0);
        assert!(second.position_us > 0 && checksum(&first.pixels) != checksum(&second.pixels));
        let with_audio =
            Decoder::open(include_bytes!("../tests/fixtures/synthetic-bars-audio.mp4").to_vec())
                .unwrap();
        assert!(!preview.accepts_decoded(with_audio.metadata));
        let mut incorrect = raw;
        incorrect["content"]["animation"]["width"] = serde_json::json!(161);
        let wrong = MediaAttachment::from_message(&incorrect)
            .unwrap()
            .animation_preview()
            .unwrap();
        assert!(!wrong.accepts_decoded(d.metadata));
        assert!(Decoder::open(b"GIF89a".to_vec()).is_err());
    }
    #[test]
    fn actual_mp4_with_aac_silence_track_is_not_a_silent_video_only_preview() {
        let with_audio = include_bytes!("../tests/fixtures/synthetic-bars-audio.mp4");
        let decoder = Decoder::open(with_audio.to_vec()).unwrap();
        assert!(decoder.metadata.audio_frames.is_some());
    }
    #[test]
    fn actual_av_decode_resample_and_seek_preserve_native_timelines() {
        use super::native::Decoded;
        let mut d =
            Decoder::open(include_bytes!("../tests/fixtures/synthetic-av-sync.mp4").to_vec())
                .unwrap();
        assert_eq!(
            d.metadata,
            Metadata {
                width: 160,
                height: 90,
                duration_us: 1_920_000,
                audio_frames: Some(92_160)
            }
        );
        let mut video = vec![];
        let mut pcm = vec![];
        while let Some(item) = d.next_item().unwrap() {
            match item {
                Decoded::Video(f) => video.push((f.position_us, checksum(&f.pixels))),
                Decoded::Audio(a) => {
                    assert_eq!(a.start_frame, pcm.len() as u64 / 2);
                    assert!(a.samples.chunks_exact(2).all(|p| p[0].abs_diff(p[1]) <= 2));
                    pcm.extend(a.samples);
                }
            }
        }
        assert_eq!(video.len(), 48);
        assert_eq!(pcm.len(), 92_160 * 2);
        assert!(pcm.iter().any(|s| s.unsigned_abs() > 3000));
        assert!(
            video
                .iter()
                .enumerate()
                .all(|(i, v)| v.0 == i as u64 * 40_000)
        );
        d.seek(1_000_000).unwrap();
        let mut after = vec![];
        let mut resumed = vec![];
        let mut origin = None;
        while let Some(item) = d.next_item().unwrap() {
            match item {
                Decoded::Video(f) if f.position_us >= 1_000_000 => {
                    after.push((f.position_us, checksum(&f.pixels)))
                }
                Decoded::Video(_) => {}
                Decoded::Audio(a) => {
                    let first = *origin.get_or_insert(a.start_frame);
                    assert_eq!(a.start_frame, first + resumed.len() as u64 / 2);
                    resumed.extend(a.samples);
                }
            }
        }
        assert_eq!(after, video[25..]);
        let origin = origin.unwrap();
        assert!(origin < 48_000);
        assert_eq!(origin + resumed.len() as u64 / 2, 92_160);
        let (mut dot, mut x2, mut y2) = (0., 0., 0.);
        for i in 52_800usize..92_160 {
            let x = f64::from(pcm[i * 2]);
            let y = f64::from(resumed[(i - origin as usize) * 2]);
            dot += x * y;
            x2 += x * x;
            y2 += y * y;
        }
        assert!(dot / (x2 * y2).sqrt() > 0.98);
    }
    #[test]
    fn real_local_worker_shows_first_frame_paused_and_seeks_then_closes() {
        use std::{
            fs,
            os::unix::fs::DirBuilderExt,
            path::PathBuf,
            time::{Duration, Instant},
        };
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("sedge-video-core-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let dir = Temp(root);
        let path = dir.0.join("bars.mp4");
        fs::write(&path, FIXTURE).unwrap();
        use crate::media::FileTransfer;
        let raw = serde_json::json!({"@type":"file","id":77,"size":FIXTURE.len(),"local":{"@type":"localFile","path":path,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}});
        let transfer = FileTransfer::from_file(&raw).unwrap();
        let local = LocalMedia::verify(&dir.0, &raw, &transfer).unwrap();
        let video = start(local.clone(), 77).unwrap();
        assert!(start(local, 77).is_err());
        let next = || {
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                if let Ok(e) = video.events.try_recv() {
                    return e;
                }
                assert!(Instant::now() < until, "native video event timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Paused,
                    position_us: 0,
                    ..
                },
                ..
            }
        ));
        assert!(video.events.try_recv().is_err());
        video.commands.try_send(Command::Seek(1_000_000)).unwrap();
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Paused,
                    position_us: 1_000_000,
                    ..
                },
                ..
            }
        ));
        video.commands.try_send(Command::Play).unwrap();
        assert!(matches!(
            next(),
            Event::State(Snapshot {
                phase: Phase::Playing,
                position_us: 1_000_000,
                ..
            })
        ));
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Playing,
                    position_us: 1_083_333,
                    ..
                },
                ..
            }
        ));
        video.commands.try_send(Command::Pause).unwrap();
        loop {
            match next() {
                Event::Frame { .. } => {}
                Event::State(Snapshot {
                    phase: Phase::Paused,
                    ..
                }) => break,
                _ => panic!("native pause did not settle"),
            }
        }
        video.commands.try_send(Command::Seek(1_999_999)).unwrap();
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Paused,
                    position_us: 1_916_667,
                    ..
                },
                ..
            }
        ));
        video.commands.try_send(Command::Play).unwrap();
        assert!(matches!(
            next(),
            Event::State(Snapshot {
                phase: Phase::Playing,
                ..
            })
        ));
        assert!(matches!(
            next(),
            Event::State(Snapshot {
                phase: Phase::Ended,
                position_us: 2_000_000,
                ..
            })
        ));
        video.commands.try_send(Command::Play).unwrap();
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Paused,
                    position_us: 0,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            next(),
            Event::State(Snapshot {
                phase: Phase::Playing,
                position_us: 0,
                ..
            })
        ));
        video.commands.try_send(Command::Stop).unwrap();
        loop {
            match next() {
                Event::Frame { .. } => {}
                Event::Closed => break,
                _ => panic!("native video replay did not close"),
            }
        }
    }
    #[test]
    #[ignore = "Real FFmpeg/libswresample and ALSA literal null PCM only; no speakers, account, or network"]
    fn actual_av_worker_null_clock_pause_seek_and_completion_share_media_lease() {
        use std::{
            fs,
            os::unix::fs::DirBuilderExt,
            path::PathBuf,
            time::{Duration, Instant},
        };
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("sedge-av-core-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let dir = Temp(root);
        let path = dir.0.join("synthetic-av-sync.mp4");
        let bytes = include_bytes!("../tests/fixtures/synthetic-av-sync.mp4");
        fs::write(&path, bytes).unwrap();
        let raw = serde_json::json!({"@type":"file","id":82,"size":bytes.len(),"local":{"@type":"localFile","path":path,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}});
        let transfer = crate::media::FileTransfer::from_file(&raw).unwrap();
        let local = LocalMedia::verify(&dir.0, &raw, &transfer).unwrap();
        let video = worker::start_null(local.clone(), 82).unwrap();
        assert!(
            crate::audio::start(local.clone(), 82).is_err(),
            "local Opus and A/V share one lease"
        );
        assert!(start(local, 82).is_err());
        let next = || {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(e) = video.events.try_recv() {
                    return e;
                }
                assert!(Instant::now() < until, "actual A/V worker timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        assert!(matches!(
            next(),
            Event::Frame {
                state: Snapshot {
                    phase: Phase::Paused,
                    position_us: 0,
                    ..
                },
                ..
            }
        ));
        assert!(video.events.try_recv().is_err());
        video.commands.try_send(Command::Play).unwrap();
        video.commands.try_send(Command::Pause).unwrap();
        let mut playing = false;
        loop {
            match next() {
                Event::Frame { state, frame } => {
                    assert!(frame.position_us <= state.position_us);
                    if state.phase == Phase::Playing {
                        playing = true;
                    }
                    if state.phase == Phase::Paused {
                        assert!(playing && state.position_us > 0);
                        break;
                    }
                }
                Event::State(s) if s.phase == Phase::Playing => playing = true,
                Event::Failed(e) => panic!("actual AAC/PCM worker failed: {e}"),
                _ => panic!("unexpected A/V pause sequence"),
            }
        }
        video.commands.try_send(Command::Seek(1_000_000)).unwrap();
        assert!(
            matches!(next(),Event::Frame{state:Snapshot{phase:Phase::Paused,position_us:1_000_000,..},frame} if frame.position_us<=1_000_000)
        );
        video.commands.try_send(Command::Play).unwrap();
        let mut last = 1_000_000;
        let mut advancing = false;
        loop {
            let s = match next() {
                Event::Frame { state, frame } => {
                    assert!(frame.position_us <= state.position_us);
                    state
                }
                Event::State(s) => s,
                Event::NoteFrame { .. } => panic!("ordinary video cannot mint a note-view witness"),
                Event::Failed(e) => panic!("actual AAC/PCM worker failed: {e}"),
                Event::Closed => panic!("A/V worker closed before audible completion"),
            };
            assert!(s.position_us >= last && s.position_us <= 1_920_000);
            last = s.position_us;
            if s.phase == Phase::Playing {
                advancing = true;
            }
            if s.phase == Phase::Ended {
                assert!(advancing && s.position_us == 1_920_000);
                break;
            }
        }
        video.commands.try_send(Command::Stop).unwrap();
        assert!(matches!(next(), Event::Closed));
    }
}

#[cfg(all(test, not(all(target_os = "linux", feature = "native-video"))))]
mod disabled_tests {
    use super::*;
    #[test]
    fn no_feature_never_claims_native_video() {
        assert!(!available());
        assert_eq!(MAX_BYTES, 8 * 1024 * 1024);
    }
}
