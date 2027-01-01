//! One explicitly requested local Ogg Opus or AAC/M4A playback worker. No TDLib requests,
//! stream URLs, subprocesses or remote providers. Only a bound received voice
//! can attest that its actual local native PCM advanced.
use crate::{
    content_open::{Binding, Proof},
    media::{LocalMedia, M4aPreview},
};
use async_channel::{Receiver, Sender};
pub const SAMPLE_RATE: u64 = 48_000;
pub const M4A_MAX_BYTES: u64 = 8 * 1024 * 1024;
pub const M4A_MAX_SECONDS: u64 = 120;
const MAX_COMPRESSED: u64 = 16 * 1024 * 1024;
const CHUNK_FRAMES: usize = 3840;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackPhase {
    Buffering,
    Playing,
    Paused,
    Ended,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackSnapshot {
    pub phase: PlaybackPhase,
    pub position_frames: u64,
    pub total_frames: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackCommand {
    Pause,
    Resume,
    Seek(u64),
    Stop,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackEvent {
    State(PlaybackSnapshot),
    Heard(Proof),
    Failed(String),
    Closed,
}
pub struct Playback {
    pub commands: Sender<PlaybackCommand>,
    pub events: Receiver<PlaybackEvent>,
}
#[cfg(target_os = "linux")]
#[path = "audio_native.rs"]
mod native;

#[cfg(all(target_os = "linux", feature = "native-video"))]
#[path = "m4a_native.rs"]
mod m4a;
/// M4A shares the pinned native-video FFmpeg provider, not a second output.
pub fn m4a_available() -> bool {
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        crate::video::available()
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        false
    }
}
#[cfg(target_os = "linux")]
mod worker {
    use super::{native::Decoder as OpusDecoder, *};
    use crate::pcm::{Pcm, PlaybackLease};
    use std::{
        thread,
        time::{Duration, Instant},
    };
    #[derive(Clone, Copy)]
    enum Output {
        Default,
        #[cfg(any(test, feature = "test-fixtures"))]
        Null,
    }
    pub(super) enum Decoder {
        Opus(OpusDecoder),
        #[cfg(feature = "native-video")]
        M4a(m4a::Decoded),
    }
    impl From<OpusDecoder> for Decoder {
        fn from(d: OpusDecoder) -> Self {
            Self::Opus(d)
        }
    }
    impl Decoder {
        fn total(&self) -> u64 {
            match self {
                Self::Opus(d) => d.total(),
                #[cfg(feature = "native-video")]
                Self::M4a(d) => d.total(),
            }
        }
        fn seek(&mut self, frame: u64) -> Result<(), String> {
            match self {
                Self::Opus(d) => d.seek(frame),
                #[cfg(feature = "native-video")]
                Self::M4a(d) => d.seek(frame),
            }
        }
        fn read(&mut self, output: &mut [i16]) -> Result<usize, String> {
            match self {
                Self::Opus(d) => d.read(output),
                #[cfg(feature = "native-video")]
                Self::M4a(d) => d.read(output),
            }
        }
        #[cfg(feature = "native-voice")]
        fn recording_matches(&self, frames: u64) -> bool {
            match self {
                Self::Opus(d) => d.total() == frames && d.channels() == 1,
                #[cfg(feature = "native-video")]
                Self::M4a(_) => false,
            }
        }
    }
    enum Source {
        Local(LocalMedia, i32, Option<Binding>),
        #[cfg(feature = "native-video")]
        M4a(LocalMedia, M4aPreview),
        #[cfg(feature = "native-voice")]
        Voice(crate::voice::Permit, crate::voice::Recording),
    }
    impl Source {
        fn valid(&self) -> bool {
            match self {
                Self::Local(_, _, _) => true,
                #[cfg(feature = "native-video")]
                Self::M4a(_, _) => m4a_available(),
                #[cfg(feature = "native-voice")]
                Self::Voice(p, r) => r.matches(p),
            }
        }
        fn decoder(&self) -> Result<Decoder, String> {
            match self {
                Self::Local(local, id, _) => {
                    OpusDecoder::open(local.read_verified(*id, MAX_COMPRESSED)?).map(Decoder::Opus)
                }
                #[cfg(feature = "native-video")]
                Self::M4a(local, binding) => {
                    let bytes = local.read_verified(binding.file_id(), M4A_MAX_BYTES)?;
                    if bytes.len() as u64 != binding.size() {
                        return Err("Downloaded M4A no longer matches the message.".into());
                    }
                    let decoder = m4a::Decoded::open(bytes)?;
                    if !binding.accepts_duration(decoder.total()) {
                        return Err("Actual M4A duration does not match the message.".into());
                    }
                    Ok(Decoder::M4a(decoder))
                }
                #[cfg(feature = "native-voice")]
                Self::Voice(p, r) if r.matches(p) => {
                    OpusDecoder::open(r.bytes().to_vec()).map(Decoder::Opus)
                }
                #[cfg(feature = "native-voice")]
                _ => Err("Voice review expired.".into()),
            }
        }
        fn attest(&self) -> Option<Proof> {
            match self {
                Self::Local(local, _, Some(binding)) => binding.attest(local),
                _ => None,
            }
        }
        fn review(&self) -> Option<u64> {
            match self {
                Self::Local(_, _, _) => None,
                #[cfg(feature = "native-video")]
                Self::M4a(_, _) => None,
                #[cfg(feature = "native-voice")]
                Self::Voice(_, r) => Some(r.frames() as u64),
            }
        }
    }
    pub(super) fn start(local: LocalMedia, file_id: i32) -> Result<Playback, String> {
        spawn(Source::Local(local, file_id, None), Output::Default)
    }
    #[cfg(feature = "native-video")]
    pub(super) fn start_m4a(local: LocalMedia, preview: M4aPreview) -> Result<Playback, String> {
        spawn(Source::M4a(local, preview), Output::Default)
    }
    #[cfg(test)]
    pub(super) fn start_null(local: LocalMedia, file_id: i32) -> Result<Playback, String> {
        spawn(Source::Local(local, file_id, None), Output::Null)
    }
    pub(super) fn start_bound(
        local: LocalMedia,
        file_id: i32,
        binding: Binding,
    ) -> Result<Playback, String> {
        if binding.target().file_id != file_id {
            binding.revoke();
            return Err("Voice playback binding changed.".into());
        }
        spawn(
            Source::Local(local, file_id, Some(binding)),
            Output::Default,
        )
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub(super) fn start_bound_null(
        local: LocalMedia,
        file_id: i32,
        binding: Binding,
    ) -> Result<Playback, String> {
        if binding.target().file_id != file_id {
            binding.revoke();
            return Err("Voice playback binding changed.".into());
        }
        spawn(Source::Local(local, file_id, Some(binding)), Output::Null)
    }
    #[cfg(feature = "native-voice")]
    pub(super) fn start_voice(
        p: crate::voice::Permit,
        r: crate::voice::Recording,
    ) -> Result<Playback, String> {
        spawn(Source::Voice(p, r), Output::Default)
    }
    #[cfg(all(test, feature = "native-voice"))]
    pub(super) fn start_voice_null(
        p: crate::voice::Permit,
        r: crate::voice::Recording,
    ) -> Result<Playback, String> {
        spawn(Source::Voice(p, r), Output::Null)
    }
    fn spawn(source: Source, output: Output) -> Result<Playback, String> {
        if !source.valid() {
            return Err("Voice review expired.".into());
        }
        let guard = PlaybackLease::acquire()?;
        let (commands, rx) = async_channel::bounded(8);
        let (tx, events) = async_channel::bounded(24);
        thread::Builder::new()
            .name("sedge-local-audio".into())
            .spawn(move || {
                let result = run(source, output, &rx, &tx);
                // run() has returned and its decoder/device are already dropped.
                drop(guard);
                finish(&tx, result);
            })
            .map_err(|_| "Could not start the local audio worker.".to_string())?;
        Ok(Playback { commands, events })
    }
    pub(super) fn finish(tx: &Sender<PlaybackEvent>, result: Result<(), String>) {
        // If a saturated/closed channel cannot carry the failure, it must not
        // subsequently carry a successful-looking Closed acknowledgement.
        // Consumers then observe an unconfirmed channel closure instead.
        if let Err(reason) = result {
            if tx.try_send(PlaybackEvent::Failed(reason)).is_err() {
                return;
            }
        }
        let _ = tx.try_send(PlaybackEvent::Closed);
    }
    fn run(
        source: Source,
        output: Output,
        rx: &Receiver<PlaybackCommand>,
        tx: &Sender<PlaybackEvent>,
    ) -> Result<(), String> {
        // Cancellation is checked before opening the output; reading this proof
        // cannot open any unrelated path, URL or partially downloaded file.
        if rx.is_closed() || tx.is_closed() || !source.valid() {
            return Ok(());
        }
        let decoder = source.decoder()?;
        #[cfg(feature = "native-voice")]
        if source
            .review()
            .is_some_and(|frames| !decoder.recording_matches(frames))
        {
            return Err("Recorded voice metadata differs from the native decoder.".into());
        }
        let pending = rx.try_recv().ok();
        if rx.is_closed()
            || tx.is_closed()
            || !source.valid()
            || pending == Some(PlaybackCommand::Stop)
        {
            return Ok(());
        }
        let pcm = match output {
            Output::Default => Pcm::open_default()?,
            #[cfg(any(test, feature = "test-fixtures"))]
            Output::Null => Pcm::open_null()?,
        };
        let mut player = Player::new(decoder, pcm);
        if let Some(command) = pending {
            player.command(command)?;
        }

        let mut last = player.snapshot()?;
        if tx.try_send(PlaybackEvent::State(last)).is_err() {
            return Ok(());
        }
        let mut last_report = Instant::now();
        loop {
            if rx.is_closed()
                || tx.is_closed()
                || !source.valid()
                || (source.review().is_some() && player.phase == PlaybackPhase::Ended)
            {
                return Ok(());
            }
            let cmd = if player.waiting() && source.review().is_none() {
                rx.recv_blocking().ok()
            } else {
                rx.try_recv().ok()
            };
            if let Some(cmd) = cmd {
                if cmd == PlaybackCommand::Stop {
                    player.pcm.discard()?;
                    return Ok(());
                }
                player.command(cmd)?;
                let next = player.snapshot()?;
                if next != last {
                    if tx.try_send(PlaybackEvent::State(next)).is_err() {
                        return Ok(());
                    }
                    last = next;
                    last_report = Instant::now();
                }
                // Drain queued pause/seek/stop requests before allowing another
                // PCM write. The next loop observes the final explicit command.
                continue;
            }
            if player.waiting() {
                if source.review().is_some() {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                return Ok(());
            }
            player.tick()?;
            // A nonblocking native drain may finish asynchronously between
            // delay queries. Hold the last actual position until ALSA confirms
            // drain, rather than inventing progress or misreporting completion.
            if player.draining {
                continue;
            }
            let next = player.snapshot()?;
            if player.consumed
                && let Some(proof) = source.attest()
            {
                if tx.try_send(PlaybackEvent::Heard(proof.clone())).is_err() {
                    // Loss/saturation can't create a successful-looking
                    // receipt. Keep playback working, never retry the proof.
                    proof.revoke();
                }
            }
            let transition = next.phase != last.phase;
            if transition || last_report.elapsed() >= Duration::from_millis(120) {
                if next != last {
                    match tx.try_send(PlaybackEvent::State(next)) {
                        Ok(()) => {
                            last = next;
                            last_report = Instant::now()
                        }
                        Err(async_channel::TrySendError::Full(_)) if !transition => {}
                        Err(_) => return Ok(()),
                    }
                }
            }
        }
    }
    pub(super) struct Player {
        decoder: Decoder,
        pub(super) pcm: Pcm,
        pub(super) phase: PlaybackPhase,
        origin: u64,
        submitted: u64,
        buffer: Vec<i16>,
        valid: usize,
        offset: usize,
        eof: bool,
        draining: bool,
        pub(super) consumed: bool,
    }
    impl Player {
        pub(super) fn new(decoder: impl Into<Decoder>, pcm: Pcm) -> Self {
            Self {
                decoder: decoder.into(),
                pcm,
                phase: PlaybackPhase::Buffering,
                origin: 0,
                submitted: 0,
                buffer: vec![0; CHUNK_FRAMES * 2],
                valid: 0,
                offset: 0,
                eof: false,
                draining: false,
                consumed: false,
            }
        }
        pub(super) fn waiting(&self) -> bool {
            matches!(self.phase, PlaybackPhase::Paused | PlaybackPhase::Ended)
        }
        pub(super) fn snapshot(&mut self) -> Result<PlaybackSnapshot, String> {
            let total = self.decoder.total();
            let position = if self.waiting() || self.submitted == 0 {
                self.origin
            } else {
                let queued = self.pcm.delay()?;
                // Some PCM plugins include startup latency in delay. A negative
                // consumed-frame count means nothing from this origin played yet.
                let consumed = self.submitted.saturating_sub(queued);
                self.consumed |= consumed > 0;
                self.origin + consumed
            };
            if position > total {
                return Err("Audio device position exceeded the actual decoded duration.".into());
            }
            Ok(PlaybackSnapshot {
                phase: self.phase,
                position_frames: position,
                total_frames: total,
            })
        }
        fn reposition(&mut self, frame: u64) -> Result<(), String> {
            if frame > self.decoder.total() {
                return Err("Seek position exceeds the audio duration.".into());
            }
            self.pcm.discard()?;
            if frame < self.decoder.total() {
                self.decoder.seek(frame)?
            }
            self.origin = frame;
            self.submitted = 0;
            self.offset = 0;
            self.valid = 0;
            self.eof = false;
            self.draining = false;
            Ok(())
        }
        pub(super) fn command(&mut self, cmd: PlaybackCommand) -> Result<(), String> {
            match cmd {
                PlaybackCommand::Pause if !self.waiting() => {
                    let consumed = self.snapshot()?.position_frames;
                    self.reposition(consumed)?;
                    self.phase = PlaybackPhase::Paused;
                }
                PlaybackCommand::Resume if self.waiting() => {
                    let from = if self.origin == self.decoder.total() {
                        0
                    } else {
                        self.origin
                    };
                    self.reposition(from)?;
                    self.pcm.prepare()?;
                    self.phase = PlaybackPhase::Buffering;
                }
                PlaybackCommand::Seek(frame) => {
                    let was_playing = !self.waiting();
                    self.reposition(frame)?;
                    if was_playing && frame < self.decoder.total() {
                        self.pcm.prepare()?;
                        self.phase = PlaybackPhase::Buffering;
                    } else {
                        self.phase = PlaybackPhase::Paused
                    }
                }
                PlaybackCommand::Stop => self.pcm.discard()?,
                _ => {}
            }
            Ok(())
        }
        pub(super) fn tick(&mut self) -> Result<(), String> {
            if self.waiting() {
                return Ok(());
            }
            if self.offset == self.valid && !self.eof {
                self.offset = 0;
                self.valid = 0;
                // Accumulate at most 80 ms PCM, including short decoder reads.
                // The initial ALSA write carries enough real frames to avoid
                // waiting for a large default start threshold.
                while self.valid < self.buffer.len() {
                    let n = self.decoder.read(&mut self.buffer[self.valid..])?;
                    if n == 0 {
                        self.eof = true;
                        break;
                    }
                    self.valid += n * 2;
                }
            }
            if self.offset < self.valid {
                let frames = self.pcm.write(&self.buffer[self.offset..self.valid])?;
                if frames == 0 {
                    self.pcm.wait()?;
                    return Ok(());
                }
                self.offset += frames * 2;
                self.submitted += frames as u64;
                if self.origin + self.submitted > self.decoder.total() {
                    return Err("Audio output frame count exceeded decoded duration.".into());
                }
                self.phase = PlaybackPhase::Playing;
                return Ok(());
            }
            if self.eof {
                if self.origin + self.submitted != self.decoder.total() {
                    return Err("Audio output did not receive the complete decoded stream.".into());
                }
                if self.pcm.drain()? {
                    self.draining = false;
                    self.consumed |= self.submitted > 0;
                    self.origin = self.decoder.total();
                    self.submitted = 0;
                    self.phase = PlaybackPhase::Ended;
                } else {
                    self.draining = true;
                    thread::sleep(Duration::from_millis(10));
                }
            }
            Ok(())
        }
    }
}
/// Start playback only after an explicit user action. The local proof is
/// revalidated by the worker, and unsupported format/device failures are events,
/// never simulated playback.
pub fn start(local: LocalMedia, file_id: i32) -> Result<Playback, String> {
    #[cfg(target_os = "linux")]
    {
        worker::start(local, file_id)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (local, file_id);
        Err("Local Ogg Opus playback is currently available on Linux only.".into())
    }
}

/// Explicit ordinary M4A playback. Metadata and downloaded file identity are
/// rechecked before native decoding; this source never mints a listened proof.
pub fn start_m4a(local: LocalMedia, preview: M4aPreview) -> Result<Playback, String> {
    #[cfg(all(target_os = "linux", feature = "native-video"))]
    {
        worker::start_m4a(local, preview)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-video")))]
    {
        let _ = (local, preview);
        Err("M4A playback requires the Linux native-video FFmpeg build.".into())
    }
}
/// Playback with a receipt binding is exclusively for a received voice row.
pub fn start_received_voice(local: LocalMedia, binding: Binding) -> Result<Playback, String> {
    #[cfg(target_os = "linux")]
    {
        worker::start_bound(local, binding.target().file_id, binding)
    }
    #[cfg(not(target_os = "linux"))]
    {
        binding.revoke();
        let _ = local;
        Err("Local Ogg Opus playback is currently available on Linux only.".into())
    }
}
/// Test-only literal ALSA null sink; never a speaker or a simulated worker.
#[cfg(all(target_os = "linux", feature = "test-fixtures"))]
pub fn start_received_voice_null(local: LocalMedia, binding: Binding) -> Result<Playback, String> {
    worker::start_bound_null(local, binding.target().file_id, binding)
}
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{native::Decoder, worker::Player, *};
    use crate::pcm::Pcm;
    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/synthetic-tone.opus");
    #[test]
    #[ignore = "Actual libopusfile ABI with locally synthesized Ogg Opus tone"]
    fn real_opus_decode_exact_frames_seek_and_corrupt_rejection() {
        let mut decoder = Decoder::open(FIXTURE.to_vec()).unwrap();
        assert_eq!(decoder.total(), 48000);
        let mut pcm = [0i16; 1920];
        let mut samples = vec![];
        loop {
            let n = decoder.read(&mut pcm).unwrap();
            if n == 0 {
                break;
            }
            samples.extend_from_slice(&pcm[..n * 2]);
        }
        assert_eq!(samples.len(), 96000);
        assert!(samples.iter().any(|v| v.unsigned_abs() > 1000));
        assert_eq!(decoder.tell().unwrap(), 48000);
        decoder.seek(16000).unwrap();
        assert_eq!(decoder.tell().unwrap(), 16000);
        let mut got = 0;
        let (mut dot, mut a, mut b) = (0., 0., 0.);
        while got < 2880 {
            let n = decoder.read(&mut pcm).unwrap();
            assert!(n > 0);
            for i in 0..n * 2 {
                if got + i / 2 >= 960 {
                    let x = f64::from(pcm[i]);
                    let y = f64::from(samples[(16000 + got) * 2 + i]);
                    dot += x * y;
                    a += x * x;
                    b += y * y;
                }
            }
            got += n;
            assert_eq!(decoder.tell().unwrap(), 16000 + got as u64);
        }
        assert!(dot / (a * b).sqrt() > 0.8);
        assert!(decoder.seek(48000).is_err());
        assert!(Decoder::open(b"not an audio file".to_vec()).is_err());
        assert!(Decoder::open(FIXTURE[..12].to_vec()).is_err());
    }
    #[test]
    #[ignore = "Actual libopusfile and ALSA literal null PCM; NOT an audible hardware test"]
    fn real_null_pcm_play_pause_seek_resume_and_native_drain() {
        let decoder = Decoder::open(FIXTURE.to_vec()).unwrap();
        let pcm = Pcm::open_null().unwrap();
        let mut player = Player::new(decoder, pcm);
        assert_eq!(player.snapshot().unwrap().phase, PlaybackPhase::Buffering);
        player.command(PlaybackCommand::Pause).unwrap();
        player.command(PlaybackCommand::Seek(24000)).unwrap();
        assert_eq!(player.snapshot().unwrap().position_frames, 24000);
        assert!(!player.consumed, "Seeked position is not listened PCM");
        player.command(PlaybackCommand::Seek(0)).unwrap();
        player.command(PlaybackCommand::Resume).unwrap();
        player.tick().unwrap();
        let playing = player.snapshot().unwrap();
        assert_eq!(playing.phase, PlaybackPhase::Playing);
        assert!(playing.position_frames > 0);
        player.command(PlaybackCommand::Pause).unwrap();
        let paused = player.snapshot().unwrap();
        assert_eq!(paused.phase, PlaybackPhase::Paused);
        assert!(paused.position_frames >= playing.position_frames);
        player.command(PlaybackCommand::Seek(24000)).unwrap();
        assert_eq!(
            player.snapshot().unwrap(),
            PlaybackSnapshot {
                phase: PlaybackPhase::Paused,
                position_frames: 24000,
                total_frames: 48000
            }
        );
        player.command(PlaybackCommand::Resume).unwrap();
        player.tick().unwrap();
        assert_eq!(player.snapshot().unwrap().phase, PlaybackPhase::Playing);
        for _ in 0..200 {
            if player.phase == PlaybackPhase::Ended {
                break;
            }
            player.tick().unwrap()
        }
        assert_eq!(
            player.snapshot().unwrap(),
            PlaybackSnapshot {
                phase: PlaybackPhase::Ended,
                position_frames: 48000,
                total_frames: 48000
            }
        );
        player.command(PlaybackCommand::Resume).unwrap();
        player.tick().unwrap();
        assert_eq!(player.snapshot().unwrap().phase, PlaybackPhase::Playing);
        player.command(PlaybackCommand::Stop).unwrap();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod worker_tests {
    use super::*;
    use crate::media::FileTransfer;
    use serde_json::json;
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        time::{Duration, Instant},
    };
    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/synthetic-tone.opus");
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn proof() -> (Temp, LocalMedia) {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "sedge-local-audio-{}",
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path = dir.join("synthetic.opus");
        fs::write(&path, FIXTURE).unwrap();
        let raw = json!({"@type":"file","id":77,"size":FIXTURE.len(),"local":{"@type":"localFile","path":path,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}});
        let transfer = FileTransfer::from_file(&raw).unwrap();
        let local = LocalMedia::verify(&dir, &raw, &transfer).unwrap();
        (Temp(dir), local)
    }
    fn next(playback: &Playback) -> PlaybackEvent {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(e) = playback.events.try_recv() {
                return e;
            }
            assert!(Instant::now() < until, "real native worker timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn terminal_failure_never_becomes_a_successful_close_on_saturated_events() {
        let (tx, rx) = async_channel::bounded(1);
        let state = PlaybackEvent::State(PlaybackSnapshot {
            phase: PlaybackPhase::Buffering,
            position_frames: 0,
            total_frames: 48000,
        });
        tx.try_send(state.clone()).unwrap();
        worker::finish(&tx, Err("Native stop failed".into()));
        drop(tx);
        assert_eq!(rx.try_recv().unwrap(), state);
        assert_eq!(rx.try_recv(), Err(async_channel::TryRecvError::Closed));

        let (tx, rx) = async_channel::bounded(2);
        worker::finish(&tx, Err("Native stop failed".into()));
        assert_eq!(
            rx.try_recv().unwrap(),
            PlaybackEvent::Failed("Native stop failed".into())
        );
        assert_eq!(rx.try_recv().unwrap(), PlaybackEvent::Closed);
    }
    #[test]
    #[ignore = "Actual signed native libopusfile and ALSA literal null sink, synthetic voice only"]
    fn received_voice_real_null_worker_mints_one_exact_heard_proof_only_after_consumed_pcm() {
        use crate::content_open::{Binding, Scope, Target};
        let (_temp, local) = proof();
        let target = Target {
            chat_id: 11,
            message_id: 5 << 20,
            file_id: 77,
        };
        let binding = Binding::new(
            Scope {
                epoch: 1,
                chat_id: 11,
            },
            target,
        )
        .unwrap();
        let playback = worker::start_bound_null(local.clone(), 77, binding.clone()).unwrap();
        let mut proofs = 0;
        loop {
            match next(&playback) {
                PlaybackEvent::Heard(p) => {
                    proofs += 1;
                    assert_eq!(p.binding(), &binding);
                    assert!(p.matches_local(&local));
                    assert!(p.claim(Instant::now()));
                    assert!(!p.claim(Instant::now()));
                }
                PlaybackEvent::State(s) if s.phase == PlaybackPhase::Ended => break,
                PlaybackEvent::State(_) => {}
                other => panic!("Unexpected native playback event {other:?}"),
            }
        }
        assert_eq!(proofs, 1);
        playback.commands.try_send(PlaybackCommand::Stop).unwrap();
        assert_eq!(next(&playback), PlaybackEvent::Closed);
        let revoked = Binding::new(
            Scope {
                epoch: 2,
                chat_id: 11,
            },
            target,
        )
        .unwrap();
        revoked.revoke();
        let playback = worker::start_bound_null(local, 77, revoked).unwrap();
        loop {
            match next(&playback) {
                PlaybackEvent::State(s) if s.phase == PlaybackPhase::Ended => break,
                PlaybackEvent::State(_) => {}
                other => panic!("Revoked worker issued content proof {other:?}"),
            }
        }
        playback.commands.try_send(PlaybackCommand::Stop).unwrap();
        assert_eq!(next(&playback), PlaybackEvent::Closed);
    }

    #[test]
    #[ignore = "Actual in-process libopusfile and ALSA literal null worker; synthetic bytes only, no speakers"]
    fn real_worker_owns_verified_local_proof_and_has_one_terminal_lifecycle() {
        let (_temp, local) = proof();
        let playback = worker::start_null(local.clone(), 77).unwrap();
        assert!(worker::start_null(local, 77).is_err());
        let mut playing = false;
        loop {
            match next(&playback) {
                PlaybackEvent::State(s) => {
                    assert_eq!(s.total_frames, 48000);
                    if s.phase == PlaybackPhase::Playing {
                        playing = true
                    }
                    if s.phase == PlaybackPhase::Ended {
                        assert_eq!(s.position_frames, 48000);
                        break;
                    }
                }
                e => panic!("native worker did not reach end: {e:?}"),
            }
        }
        assert!(playing);
        playback.commands.try_send(PlaybackCommand::Stop).unwrap();
        assert!(matches!(next(&playback), PlaybackEvent::Closed));
    }
}

#[cfg(all(test, target_os = "linux", feature = "native-voice"))]
pub(crate) fn verify_voice_duration(bytes: &[u8], frames: u64) -> Result<(), String> {
    let mut d = native::Decoder::open(bytes.to_vec())?;
    if d.total() != frames || d.channels() != 1 {
        return Err("The decoded recording duration differed.".into());
    }
    let mut pcm = [0i16; 1920];
    let mut count = 0;
    let mut signal = false;
    loop {
        let n = d.read(&mut pcm)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        signal |= pcm[..2 * n].iter().any(|v| v.unsigned_abs() > 1000);
    }
    if count != frames || !signal {
        return Err("Encoded voice proof did not decode actual samples.".into());
    }
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "native-voice"))]
pub(crate) fn preview_recording(
    p: crate::voice::Permit,
    r: crate::voice::Recording,
) -> Result<Playback, String> {
    worker::start_voice(p, r)
}
#[cfg(all(test, target_os = "linux", feature = "native-voice"))]
pub(crate) fn verify_voice_preview(
    p: crate::voice::Permit,
    r: crate::voice::Recording,
) -> Result<(), String> {
    let total = r.frames() as u64;
    let play = worker::start_voice_null(p, r)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut ended = false;
    while std::time::Instant::now() < deadline {
        match play.events.try_recv() {
            Ok(PlaybackEvent::State(s)) if s.phase == PlaybackPhase::Ended => {
                if s.position_frames != total || s.total_frames != total {
                    return Err("Wrong native preview duration.".into());
                }
                ended = true;
            }
            Ok(PlaybackEvent::Heard(_)) => {
                return Err("Unsent recording preview produced an invalid message receipt.".into());
            }
            Ok(PlaybackEvent::Failed(e)) => return Err(e),
            Ok(PlaybackEvent::Closed) => {
                return if ended {
                    Ok(())
                } else {
                    Err("Native preview did not drain.".into())
                };
            }
            _ => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    Err("Native preview timed out.".into())
}
