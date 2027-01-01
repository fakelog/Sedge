//! Explicit local voice recording; permit revocation is shared with capture.
//! No network, TDLib client, path, URL or microphone access before Record.
use crate::media::FileTransfer;
use async_channel::{Receiver, Sender};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroize;
pub const RATE: usize = 48_000;
pub const MAX_FRAMES: usize = RATE * 60;
pub(crate) const MAX_BYTES: usize = 512 * 1024;
const BINS: usize = 100;
const PACKED: usize = (BINS * 5 + 7) / 8;

#[derive(Clone)]
pub struct Permit {
    chat: i64,
    generation: u64,
    live: Arc<PermitState>,
}
struct PermitState {
    live: AtomicBool,
    approved: OnceLock<std::time::Instant>,
    #[cfg(any(test, feature = "native-voice"))]
    started: AtomicBool,
}
impl Permit {
    pub(crate) fn new(chat: i64, generation: u64) -> Self {
        Self {
            chat,
            generation,
            live: Arc::new(PermitState {
                live: AtomicBool::new(true),
                approved: OnceLock::new(),
                #[cfg(any(test, feature = "native-voice"))]
                started: AtomicBool::new(false),
            }),
        }
    }
    pub fn chat_id(&self) -> i64 {
        self.chat
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn valid(&self) -> bool {
        self.live.live.load(Ordering::Acquire)
    }
    pub fn cancel(&self) {
        self.live.live.store(false, Ordering::Release);
    }
    pub(crate) fn authorize(&self) {
        let _ = self.live.approved.set(std::time::Instant::now());
    }
    #[cfg(any(test, feature = "native-voice"))]
    fn begin_capture(&self) -> bool {
        self.valid()
            && self
                .live
                .approved
                .get()
                .is_some_and(|t| t.elapsed() <= std::time::Duration::from_secs(30))
            && self
                .live
                .started
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && self.valid()
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.chat == other.chat
            && self.generation == other.generation
            && Arc::ptr_eq(&self.live, &other.live)
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture(chat: i64, generation: u64) -> Self {
        let p = Self::new(chat, generation);
        p.authorize();
        p
    }
}
#[derive(Clone)]
pub struct Recording(Arc<Recorded>);
struct Recorded {
    permit: Permit,
    bytes: Vec<u8>,
    frames: usize,
    levels: [u8; BINS],
    packed: [u8; PACKED],
}
impl Drop for Recorded {
    fn drop(&mut self) {
        self.bytes.zeroize();
        self.levels.zeroize();
        self.packed.zeroize();
    }
}
impl Recording {
    pub fn frames(&self) -> usize {
        self.0.frames
    }
    pub fn duration_ms(&self) -> usize {
        self.0.frames * 1000 / RATE
    }
    pub fn levels(&self) -> &[u8; BINS] {
        &self.0.levels
    }
    pub(crate) fn duration(&self) -> usize {
        self.0.frames.div_ceil(RATE)
    }
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0.bytes
    }
    pub(crate) fn waveform(&self) -> &[u8; PACKED] {
        &self.0.packed
    }
    pub(crate) fn matches(&self, p: &Permit) -> bool {
        self.0.permit.matches(p) && p.valid()
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture(permit: Permit) -> Self {
        let bytes = include_bytes!("../tests/fixtures/synthetic-voice.ogg").to_vec();
        let packed = *include_bytes!("../tests/fixtures/synthetic-voice-waveform.bin");
        let mut levels = [0; BINS];
        for (i, x) in levels.iter_mut().enumerate() {
            let bit = i * 5;
            let j = bit / 8;
            let v =
                u16::from(packed[j]) | (u16::from(packed.get(j + 1).copied().unwrap_or(0)) << 8);
            *x = ((v >> (bit % 8)) & 31) as u8;
        }
        Self(Arc::new(Recorded {
            permit,
            bytes,
            frames: 49_234,
            levels,
            packed,
        }))
    }
}
#[derive(Clone)]
pub enum Update {
    Permission {
        chat_id: i64,
        generation: u64,
        result: Result<Permit, String>,
    },
    Revoked {
        chat_id: i64,
        generation: u64,
    },
    Transfer {
        chat_id: i64,
        generation: u64,
        transfer: FileTransfer,
    },
    Result {
        chat_id: i64,
        generation: u64,
        result: Result<(), String>,
    },
}
pub enum Intent {
    Check {
        chat_id: i64,
        generation: u64,
    },
    Cancel {
        chat_id: i64,
        generation: u64,
    },
    Send {
        permit: Permit,
        recording: Recording,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureCommand {
    Stop,
    Cancel,
}
pub enum CaptureEvent {
    Recording { frames: usize, peak: u8 },
    Reviewed(Recording),
    Failed(String),
    Closed,
}
pub struct Capture {
    pub commands: Sender<CaptureCommand>,
    pub events: Receiver<CaptureEvent>,
}
pub fn available() -> bool {
    cfg!(all(target_os = "linux", feature = "native-voice"))
}
pub fn record(permit: Permit) -> Result<Capture, String> {
    #[cfg(all(target_os = "linux", feature = "native-voice"))]
    {
        native::start(permit)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-voice")))]
    {
        let _ = permit;
        Err("Voice recording requires the optional native-voice Linux build.".into())
    }
}
/// Explicit review playback uses the same local media lease and actual PCM
/// output as received Opus playback. Immutable recorded bytes only, no files.
pub fn preview(permit: Permit, recording: Recording) -> Result<crate::audio::Playback, String> {
    #[cfg(all(target_os = "linux", feature = "native-voice"))]
    {
        crate::audio::preview_recording(permit, recording)
    }
    #[cfg(not(all(target_os = "linux", feature = "native-voice")))]
    {
        let _ = (permit, recording);
        Err("Voice preview requires native-voice.".into())
    }
}
#[cfg(any(test, feature = "native-voice"))]
fn envelope(pcm: &[i16]) -> ([u8; BINS], [u8; PACKED]) {
    let mut levels = [0; BINS];
    let mut bytes = [0; PACKED];
    for (i, e) in levels.iter_mut().enumerate() {
        let start = pcm.len() * i / BINS;
        let end = pcm.len() * (i + 1) / BINS;
        let peak = pcm[start..end]
            .iter()
            .map(|x| u32::from(x.unsigned_abs()))
            .max()
            .unwrap_or(0);
        *e = ((peak * 31 + 16384) / 32768) as u8;
        let bit = i * 5;
        let b = bit / 8;
        let part = u16::from(*e) << (bit % 8);
        bytes[b] |= part as u8;
        if bit % 8 > 3 {
            bytes[b + 1] |= (part >> 8) as u8;
        }
    }
    (levels, bytes)
}
#[cfg(all(target_os = "linux", feature = "native-voice"))]
mod native {
    use super::*;
    use crate::pcm::PlaybackLease;
    use std::{
        ffi::c_void,
        ptr::NonNull,
        thread,
        time::{Duration, Instant},
    };
    use zeroize::Zeroizing;
    unsafe extern "C" {
        fn sedge_capture_open(null_test: i32, error: *mut i32) -> *mut c_void;
        fn sedge_capture_read(device: *mut c_void, samples: *mut i16, count: usize) -> i32;
        fn sedge_capture_wait(device: *mut c_void) -> i32;
        fn sedge_capture_close(device: *mut c_void);
        fn sedge_voice_encode(
            pcm: *const i16,
            frames: usize,
            serial: u32,
            bytes: *mut u8,
            limit: usize,
            size: *mut usize,
        ) -> i32;
    }
    struct Device(NonNull<c_void>);
    impl Device {
        fn open(null_test: bool) -> Result<Self, String> {
            let mut err = 0;
            let p = unsafe { sedge_capture_open(i32::from(null_test), &mut err) };
            NonNull::new(p)
                .map(Self)
                .ok_or_else(|| format!("Microphone unavailable or not permitted ({err})."))
        }
        fn read(&self, samples: &mut [i16]) -> Result<usize, String> {
            let n =
                unsafe { sedge_capture_read(self.0.as_ptr(), samples.as_mut_ptr(), samples.len()) };
            if n < 0 || n as usize > samples.len() {
                Err(format!("Microphone recording failed ({n})."))
            } else {
                Ok(n as usize)
            }
        }
        fn wait(&self) -> Result<(), String> {
            let v = unsafe { sedge_capture_wait(self.0.as_ptr()) };
            if v < 0 {
                Err(format!("Microphone wait failed ({v})."))
            } else {
                Ok(())
            }
        }
    }
    impl Drop for Device {
        fn drop(&mut self) {
            unsafe { sedge_capture_close(self.0.as_ptr()) }
        }
    }
    fn encode(permit: Permit, pcm: &[i16]) -> Result<Recording, String> {
        if !permit.valid() || pcm.len() < 960 || pcm.len() > MAX_FRAMES {
            return Err("Recording is too short, canceled, or longer than one minute.".into());
        }
        let mut serial = [0u8; 4];
        getrandom::fill(&mut serial).map_err(|_| "Cannot initialize private voice stream.")?;
        let mut bytes = vec![0; MAX_BYTES];
        let mut n = 0;
        let status = unsafe {
            sedge_voice_encode(
                pcm.as_ptr(),
                pcm.len(),
                u32::from_ne_bytes(serial),
                bytes.as_mut_ptr(),
                bytes.len(),
                &mut n,
            )
        };
        if status != 0 || n == 0 || n > bytes.len() || !permit.valid() {
            bytes.zeroize();
            return Err("Voice recording could not be encoded or was canceled.".into());
        }
        bytes.truncate(n);
        let (levels, packed) = envelope(pcm);
        Ok(Recording(Arc::new(Recorded {
            permit,
            bytes,
            frames: pcm.len(),
            levels,
            packed,
        })))
    }
    fn active(p: &Permit, rx: &Receiver<CaptureCommand>, tx: &Sender<CaptureEvent>) -> bool {
        p.valid() && !rx.is_closed() && !tx.is_closed()
    }
    fn run(
        p: &Permit,
        rx: &Receiver<CaptureCommand>,
        tx: &Sender<CaptureEvent>,
    ) -> Result<Option<Recording>, String> {
        if !active(p, rx, tx) || rx.try_recv().is_ok() {
            return Ok(None);
        }
        // Only this explicit Record worker opens production input. Capture
        // tests open literal null independently and never call this function.
        let device = Device::open(false)?;
        let mut samples = Zeroizing::new(Vec::with_capacity(MAX_FRAMES));
        let mut buffer = Zeroizing::new([0i16; 960]);
        let started = Instant::now();
        let mut last = started;
        let _ = tx.try_send(CaptureEvent::Recording { frames: 0, peak: 0 });
        loop {
            if !active(p, rx, tx) {
                return Ok(None);
            }
            match rx.try_recv() {
                Ok(CaptureCommand::Cancel) => return Ok(None),
                Ok(CaptureCommand::Stop) => break,
                _ => {}
            }
            if samples.len() >= MAX_FRAMES || started.elapsed() >= Duration::from_secs(60) {
                break;
            }
            let limit = buffer.len().min(MAX_FRAMES - samples.len());
            let n = device.read(&mut buffer[..limit])?;
            if n == 0 {
                device.wait()?;
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            if !active(p, rx, tx) {
                return Ok(None);
            }
            samples.extend_from_slice(&buffer[..n]);
            if last.elapsed() >= Duration::from_millis(100) {
                let peak = buffer[..n]
                    .iter()
                    .map(|x| x.unsigned_abs())
                    .max()
                    .unwrap_or(0);
                let _ = tx.try_send(CaptureEvent::Recording {
                    frames: samples.len(),
                    peak: ((u32::from(peak) * 31 + 16384) / 32768) as u8,
                });
                last = Instant::now();
            }
        }
        // Stop the actual capture device BEFORE encoding/review or release.
        drop(device);
        if !active(p, rx, tx) || matches!(rx.try_recv(), Ok(CaptureCommand::Cancel)) {
            return Ok(None);
        }
        encode(p.clone(), &samples).map(Some)
    }
    pub(super) fn start(permit: Permit) -> Result<Capture, String> {
        if !permit.begin_capture() {
            return Err(
                "Voice recording permission expired or was already used. Reopen the voice action."
                    .into(),
            );
        }
        let lease = PlaybackLease::acquire()?;
        let (commands, rx) = async_channel::bounded(4);
        let (tx, events) = async_channel::bounded(12);
        thread::Builder::new()
            .name("sedge-voice-record".into())
            .spawn(move || {
                let result = run(&permit, &rx, &tx);
                drop(lease);
                let terminal = match result {
                    Ok(Some(r)) => CaptureEvent::Reviewed(r),
                    Ok(None) => CaptureEvent::Closed,
                    Err(e) => CaptureEvent::Failed(e),
                };
                if permit.valid() && !tx.is_closed() {
                    let mut e = terminal;
                    let deadline = Instant::now() + Duration::from_secs(1);
                    loop {
                        match tx.try_send(e) {
                            Ok(()) => break,
                            Err(async_channel::TrySendError::Full(v))
                                if active(&permit, &rx, &tx) && Instant::now() < deadline =>
                            {
                                e = v;
                                thread::sleep(Duration::from_millis(10));
                            }
                            _ => break,
                        }
                    }
                }
            })
            .map_err(|_| "Could not start the microphone worker.".to_owned())?;
        Ok(Capture { commands, events })
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        #[ignore = "Requires verified native libopus/libogg/libopusfile and literal ALSA null capture; never physical microphone"]
        fn native_null_capture_and_injected_encode() {
            let lease = PlaybackLease::acquire().unwrap();
            let d = Device::open(true).unwrap();
            let mut p = [0i16; 960];
            let mut n = 0;
            for _ in 0..10 {
                n += d.read(&mut p).unwrap();
                if n > 0 {
                    break;
                }
                d.wait().unwrap()
            }
            assert!(n > 0);
            drop(d);
            drop(lease);
            let permit = Permit::new(11, 1);
            let pcm: Vec<i16> = (0..49234)
                .map(|i| {
                    (8000.0 * (std::f64::consts::TAU * 997.0 * i as f64 / RATE as f64).sin()) as i16
                })
                .collect();
            let clip = encode(permit.clone(), &pcm).unwrap();
            assert_eq!(clip.frames(), 49234);
            assert_eq!(clip.duration(), 2);
            assert_eq!(clip.bytes()[..4], *b"OggS");
            assert_eq!(clip.waveform().len(), 63);
            assert!(clip.levels().iter().any(|x| *x > 0));
            crate::audio::verify_voice_duration(clip.bytes(), 49234).unwrap();
            crate::audio::verify_voice_preview(permit.clone(), clip.clone()).unwrap();
            permit.cancel();
            assert!(!clip.matches(&permit));
            assert!(encode(permit, &pcm).is_err());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_envelope_and_permit_identity() {
        let mut pcm = [0i16; 1000];
        pcm[500] = i16::MIN;
        let (levels, b) = envelope(&pcm);
        assert_eq!(levels[50], 31);
        for (i, x) in levels.iter().enumerate() {
            let bit = i * 5;
            let j = bit / 8;
            let v = u16::from(b[j]) | (u16::from(b.get(j + 1).copied().unwrap_or(0)) << 8);
            assert_eq!(((v >> (bit % 8)) & 31) as u8, *x)
        }
        assert_eq!(b[62] & 0xf0, 0);
        let p = Permit::new(1, 1);
        assert!(!p.begin_capture());
        p.authorize();
        assert!(p.begin_capture());
        assert!(!p.begin_capture());
        let r = Recording::fixture(p.clone());
        assert!(r.matches(&p));
        assert!(!r.matches(&Permit::new(1, 1)));
        p.cancel();
        assert!(!r.matches(&p));
    }
}
