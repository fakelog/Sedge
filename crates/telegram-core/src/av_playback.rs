//! Bounded local H.264/AAC playback. Audio consumption reported by the native
//! PCM device is the only playing clock. No wall-clock silent fallback exists.
use super::{
    native::{AudioChunk, Decoded, Decoder},
    worker::{Output, canceled, playing_frame, send_frame, send_state},
    *,
};
use crate::{pcm::Pcm, video_content::Tracker};
use std::{
    collections::VecDeque,
    thread,
    time::{Duration, Instant},
};

const PRIME: u64 = 3840; // 80 ms of contiguous 48kHz stereo PCM
const PCM_QUEUE_LIMIT: u64 = 12_288;
const VIDEO_QUEUE_LIMIT: usize = 8; // bounded 720p BGRA lookahead
const PREROLL_ITEMS: usize = 4096;

struct Chunk {
    start: u64,
    pcm: Vec<i16>,
    used: usize,
}

struct Pipeline {
    decoder: Decoder,
    metadata: Metadata,
    origin: u64,
    expected: u64,
    queued: u64,
    pcm: VecDeque<Chunk>,
    future: VecDeque<VideoFrame>,
    latest: Option<VideoFrame>,
    eof: bool,
}
impl Pipeline {
    fn new(decoder: Decoder) -> Self {
        Self {
            metadata: decoder.metadata,
            decoder,
            origin: 0,
            expected: 0,
            queued: 0,
            pcm: VecDeque::new(),
            future: VecDeque::new(),
            latest: None,
            eof: false,
        }
    }
    fn total(&self) -> u64 {
        self.metadata.audio_frames.expect("native audible metadata")
    }
    fn ingest(&mut self, item: Decoded, clock: u64) -> Result<(), String> {
        match item {
            Decoded::Video(frame) => {
                if frame.position_us <= frames_to_us(clock) {
                    self.latest = Some(frame);
                } else {
                    if self.future.len() >= VIDEO_QUEUE_LIMIT {
                        return Err(
                            "The MP4 video interleaving exceeds the bounded preview buffer.".into(),
                        );
                    }
                    self.future.push_back(frame);
                }
            }
            Decoded::Audio(chunk) => self.ingest_audio(chunk)?,
        }
        Ok(())
    }
    fn ingest_audio(
        &mut self,
        AudioChunk {
            start_frame,
            samples,
        }: AudioChunk,
    ) -> Result<(), String> {
        if samples.len() % 2 != 0 || samples.is_empty() {
            return Err("Native AAC decoder returned invalid stereo PCM.".into());
        }
        let count = (samples.len() / 2) as u64;
        let end = start_frame
            .checked_add(count)
            .ok_or("AAC position overflow.")?;
        if end <= self.origin {
            return Ok(()); // actual preroll before the requested origin
        }
        let first = start_frame.max(self.origin);
        if first != self.expected || end > self.total() {
            return Err("The AAC timeline has a gap, overlap, or invalid end.".into());
        }
        let retained = end - first;
        if self.queued + retained > PCM_QUEUE_LIMIT {
            return Err("The MP4 audio interleaving exceeds the bounded PCM buffer.".into());
        }
        let used = (first - start_frame) as usize;
        self.pcm.push_back(Chunk {
            start: start_frame,
            pcm: samples,
            used,
        });
        self.queued += retained;
        self.expected = end;
        Ok(())
    }
    fn promote(&mut self, clock: u64) {
        let position = frames_to_us(clock);
        while self
            .future
            .front()
            .is_some_and(|f| f.position_us <= position)
        {
            // Only the newest frame due at the actual consumed PCM time is
            // relevant. Earlier decoded frames are genuinely late, not paced
            // by an invented wall clock.
            self.latest = self.future.pop_front();
        }
    }
    fn next(&mut self, clock: u64) -> Result<(), String> {
        match self.decoder.next_item()? {
            Some(item) => self.ingest(item, clock),
            None => {
                self.eof = true;
                if self.expected != self.total() {
                    return Err("AAC output ended before the declared audible timeline.".into());
                }
                Ok(())
            }
        }
    }
    fn prepare_at(
        &mut self,
        target: u64,
        rx: &Receiver<Command>,
        tx: &Sender<Event>,
    ) -> Result<VideoFrame, String> {
        self.origin = target.min(self.total() - 1);
        self.expected = self.origin;
        self.queued = 0;
        self.pcm.clear();
        self.future.clear();
        self.latest = None;
        self.eof = false;
        self.decoder.seek(frames_to_us(self.origin))?;
        for _ in 0..PREROLL_ITEMS {
            if canceled(rx, tx) {
                return Err("Local video preview was closed.".into());
            }
            // To identify the actual frame at/before the requested sample,
            // decode through the next future frame (or confirmed native EOF),
            // and ensure contiguous PCM is primed before opening the device.
            if self.latest.is_some()
                && (!self.future.is_empty() || self.eof)
                && (self.queued >= PRIME || self.eof)
                && self.queued > 0
            {
                return Ok(self.latest.take().unwrap());
            }
            if self.eof || self.future.len() >= VIDEO_QUEUE_LIMIT {
                return Err(
                    "The requested A/V position cannot be primed within the local playback limits."
                        .into(),
                );
            }
            self.next(self.origin)?;
        }
        Err("A/V seek preroll exceeded the local playback limit.".into())
    }

    fn fill(
        &mut self,
        clock: u64,
        delay: u64,
        rx: &Receiver<Command>,
        tx: &Sender<Event>,
    ) -> Result<(), String> {
        // At most roughly one device-buffer's worth of decoded media ahead.
        // If video lookahead is full, wait for the real audio clock to make
        // those frames due before demuxing any more.
        self.promote(clock);
        let need = PRIME.saturating_sub(delay);
        for _ in 0..64 {
            if canceled(rx, tx) {
                return Err("Local video preview was closed.".into());
            }
            if self.eof || self.queued >= need || self.future.len() >= VIDEO_QUEUE_LIMIT {
                break;
            }
            self.next(clock)?;
        }
        Ok(())
    }
}

struct Device {
    pcm: Pcm,
    origin: u64,
    submitted: u64,
    draining: bool,
}
impl Device {
    fn new(origin: u64, output: Output) -> Result<Self, String> {
        let pcm = match output {
            Output::Default => Pcm::open_default()?,
            #[cfg(test)]
            Output::Null => Pcm::open_null()?,
        };
        Ok(Self {
            pcm,
            origin,
            submitted: 0,
            draining: false,
        })
    }
    fn position(&self) -> Result<(u64, u64), String> {
        let delay = if self.submitted == 0 {
            0
        } else {
            self.pcm.delay()?
        };
        Ok((self.origin + self.submitted.saturating_sub(delay), delay))
    }
    fn absolute_submitted(&self) -> u64 {
        self.origin + self.submitted
    }
    fn write(&mut self, p: &mut Pipeline) -> Result<usize, String> {
        let total = p.total();
        let Some(chunk) = p.pcm.front_mut() else {
            return Ok(0);
        };
        if chunk.start + chunk.used as u64 != self.absolute_submitted() {
            return Err("PCM output did not receive contiguous native AAC frames.".into());
        }
        let n = self.pcm.write(&chunk.pcm[chunk.used * 2..])?;
        chunk.used += n;
        self.submitted += n as u64;
        p.queued -= n as u64;
        if self.absolute_submitted() > total {
            return Err("PCM output exceeded the native audio duration.".into());
        }
        if chunk.used == chunk.pcm.len() / 2 {
            p.pcm.pop_front();
        }
        Ok(n)
    }
}

// UI progress is lossy only during playback, never PCM. A blocked renderer
// must not stall the audio master clock or force an unbounded decoded frame
// queue. Explicit pause/seek/end acknowledgements use the existing bounded
// cancellable event delivery after the device has been dropped/drained.
fn publish(
    p: &mut Pipeline,
    tx: &Sender<Event>,
    snapshot: Snapshot,
    last: &mut Instant,
    force: bool,
    tracker: Option<&mut Tracker>,
) {
    let event = if let Some(frame) = p.latest.take() {
        Some(match tracker {
            Some(tracker) => playing_frame(snapshot, frame, tracker),
            None => Event::Frame {
                state: snapshot,
                frame,
            },
        })
    } else if force || last.elapsed() >= Duration::from_millis(120) {
        Some(Event::State(snapshot))
    } else {
        None
    };
    if let Some(event) = event {
        if tx.try_send(event).is_ok() {
            *last = Instant::now();
        }
    }
}
fn snapshot(p: &Pipeline, phase: Phase, position: u64) -> Snapshot {
    Snapshot {
        phase,
        metadata: p.metadata,
        position_us: frames_to_us(position.min(p.total())),
    }
}
fn stop_device(device: &mut Option<Device>) -> Result<(), String> {
    if let Some(d) = device.take() {
        d.pcm.discard()?;
    }
    Ok(())
}
fn start_device(
    p: &mut Pipeline,
    output: Output,
    rx: &Receiver<Command>,
    tx: &Sender<Event>,
) -> Result<Device, String> {
    if canceled(rx, tx) {
        return Err("Local video preview was closed.".into());
    }
    // This is the only place that opens an audible device, after explicit Play
    // or an explicit seek while already playing. No device at initial preview.
    let mut d = Device::new(p.origin, output)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if canceled(rx, tx) {
            return Err("Local video preview was closed.".into());
        }
        if d.write(p)? > 0 {
            // Pcm::write verifies actual ALSA RUNNING state.
            return Ok(d);
        }
        if Instant::now() >= deadline {
            return Err("ALSA did not accept any native AAC samples.".into());
        }
        d.pcm.wait()?;
        thread::sleep(Duration::from_millis(2));
    }
}

pub(super) fn run(
    decoder: Decoder,
    output: Output,
    rx: &Receiver<Command>,
    tx: &Sender<Event>,
    note: Option<crate::media::VideoNote>,
    tracker: &mut Tracker,
) -> Result<(), String> {
    let mut p = Pipeline::new(decoder);
    let frame = p.prepare_at(0, rx, tx)?;
    let mut phase = Phase::Paused;
    let mut current = p.origin;
    let mut device: Option<Device> = None;
    let mut last = Instant::now();
    send_frame(tx, rx, snapshot(&p, phase, current), frame)?;
    loop {
        if canceled(rx, tx) {
            return Ok(());
        }
        let command = if phase == Phase::Playing {
            rx.try_recv().ok()
        } else {
            rx.recv_blocking().ok()
        };
        if let Some(command) = command {
            match command {
                Command::PlayNote(binding)
                    if note != Some(binding.source().note()) || !binding.can_start() =>
                {
                    // Wrong native source or a repeated/revoked note Play
                    // cannot turn into ordinary video or open an audio device.
                    binding.revoke();
                }
                Command::Stop => return Ok(()),
                Command::Pause if phase == Phase::Playing => {
                    tracker.clear();
                    let d = device.as_ref().ok_or("Missing native audio device.")?;
                    // Read actual consumed sample origin before discarding
                    // queued PCM; seek/flush both decoders and resampler.
                    current = d.position()?.0;
                    stop_device(&mut device)?;
                    if current >= p.total() {
                        current = p.total();
                        p.promote(current);
                        phase = Phase::Ended;
                        let state = snapshot(&p, phase, current);
                        if let Some(frame) = p.latest.take() {
                            send_frame(tx, rx, state, frame)?;
                        } else {
                            send_state(tx, rx, state)?;
                        }
                    } else {
                        let frame = p.prepare_at(current, rx, tx)?;
                        current = p.origin;
                        phase = Phase::Paused;
                        send_frame(tx, rx, snapshot(&p, phase, current), frame)?;
                    }
                }
                play @ (Command::Play | Command::PlayNote(_)) if phase != Phase::Playing => {
                    tracker.clear();
                    if phase == Phase::Ended {
                        let frame = p.prepare_at(0, rx, tx)?;
                        current = p.origin;
                        phase = Phase::Paused;
                        send_frame(tx, rx, snapshot(&p, phase, current), frame)?;
                    }
                    let origin = frames_to_us(current);
                    if let Command::PlayNote(binding) = play {
                        // Revalidate after any native rewind/preroll, before
                        // opening audio or accepting a speculative Play.
                        if note != Some(binding.source().note())
                            || !binding.can_start()
                            || !tracker.begin(binding.clone(), origin, p.metadata)
                        {
                            binding.revoke();
                            continue;
                        }
                    }
                    let d = start_device(&mut p, output, rx, tx)?;
                    current = d.position()?.0;
                    device = Some(d);
                    phase = Phase::Playing;
                    p.promote(current);
                    let state = snapshot(&p, phase, current);
                    // Never attest a frame from the start/prefill callback.
                    publish(&mut p, tx, state, &mut last, true, None);
                }
                Command::PlayNote(binding) => binding.revoke(),
                Command::Play | Command::Pause => tracker.clear(),
                Command::Seek(position) => {
                    tracker.clear();
                    let playing = phase == Phase::Playing;
                    stop_device(&mut device)?;
                    current = us_to_frames(position).min(p.total() - 1);
                    let frame = p.prepare_at(current, rx, tx)?;
                    current = p.origin;
                    phase = Phase::Paused;
                    send_frame(tx, rx, snapshot(&p, phase, current), frame)?;
                    if playing {
                        let d = start_device(&mut p, output, rx, tx)?;
                        current = d.position()?.0;
                        device = Some(d);
                        phase = Phase::Playing;
                        p.promote(current);
                        let state = snapshot(&p, phase, current);
                        publish(&mut p, tx, state, &mut last, true, None);
                    }
                }
            }
            continue;
        }
        if phase != Phase::Playing {
            return Ok(());
        }
        let d = device.as_mut().ok_or("Missing native audio device.")?;
        if d.draining {
            if d.pcm.drain()? {
                tracker.clear();
                current = p.total();
                p.promote(current);
                stop_device(&mut device)?;
                phase = Phase::Ended;
                let state = snapshot(&p, phase, current);
                if let Some(frame) = p.latest.take() {
                    send_frame(tx, rx, state, frame)?;
                } else {
                    send_state(tx, rx, state)?;
                }
            } else {
                // A device can asynchronously leave RUNNING during drain; only
                // the confirmed drain verdict can report the final timeline.
                if let Ok((pos, _)) = d.position() {
                    current = pos;
                    p.promote(current);
                    let state = snapshot(&p, phase, current);
                    publish(&mut p, tx, state, &mut last, false, Some(tracker));
                }
                thread::sleep(Duration::from_millis(5));
            }
            continue;
        }
        let (position, delay) = d.position()?;
        current = position;
        p.promote(current);
        let state = snapshot(&p, phase, current);
        publish(&mut p, tx, state, &mut last, false, Some(tracker));
        p.fill(current, delay, rx, tx)?;
        let written = d.write(&mut p)?;
        if p.eof && p.queued == 0 {
            if d.absolute_submitted() != p.total() {
                return Err("Native AAC playback ended with missing PCM frames.".into());
            }
            d.draining = true;
        } else if written == 0 {
            if delay == 0 && p.queued == 0 && p.future.len() >= VIDEO_QUEUE_LIMIT {
                return Err(
                    "The MP4 interleaving cannot sustain the bounded native audio clock.".into(),
                );
            }
            d.pcm.wait()?;
            thread::sleep(Duration::from_millis(2));
        }
    }
}
