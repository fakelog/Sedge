//! Shared ALSA ABI and one local-media lifetime lease for Opus and video.
//! Native playback uses only literal default; tests use literal null.
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_long, c_ulong, c_void},
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};
const RATE: u32 = 48_000;
type Ptr = *mut c_void;
macro_rules! symbol {
    ($lib:ident,$name:literal,$ty:ty) => {
        *$lib
            .get::<$ty>(concat!($name, "\0").as_bytes())
            .map_err(|_| "Installed audio library lacks a required ABI symbol.".to_string())?
    };
}
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Held by the worker until every native decoder/device has dropped.
pub(crate) struct PlaybackLease;
impl PlaybackLease {
    pub(crate) fn acquire() -> Result<Self, String> {
        ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| "Another local media session is still open. Stop it first.".into())
    }
    #[cfg(feature = "native-video")]
    pub(crate) fn idle() -> bool {
        !ACTIVE.load(Ordering::Acquire)
    }
}
impl Drop for PlaybackLease {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
    }
}

type PcmOpen = unsafe extern "C" fn(*mut Ptr, *const c_char, c_int, c_int) -> c_int;
type PcmInt = unsafe extern "C" fn(Ptr) -> c_int;
type PcmNonblock = unsafe extern "C" fn(Ptr, c_int) -> c_int;
type Format = unsafe extern "C" fn(*const c_char) -> c_int;
type Params = unsafe extern "C" fn(Ptr, c_int, c_int, u32, u32, c_int, u32) -> c_int;
type Write = unsafe extern "C" fn(Ptr, *const c_void, c_ulong) -> c_long;
type Wait = unsafe extern "C" fn(Ptr, c_int) -> c_int;
type Delay = unsafe extern "C" fn(Ptr, *mut c_long) -> c_int;
struct AlsaApi {
    _lib: Library,
    open: PcmOpen,
    params: Params,
    format: Format,
    nonblock: PcmNonblock,
    prepare: PcmInt,
    start: PcmInt,
    state: PcmInt,
    write: Write,
    wait: Wait,
    delay: Delay,
    drop_pcm: PcmInt,
    drain: PcmInt,
    close: PcmInt,
}
impl AlsaApi {
    fn load() -> Result<Self, String> {
        // SAFETY: signatures follow verified ALSA 1.2.14 pcm.h:
        // snd_pcm_uframes_t=unsigned long, snd_pcm_sframes_t=long.
        unsafe {
            let lib = Library::new("libasound.so.2").map_err(|_| {
                "Local playback requires the system ALSA library (libasound.so.2).".to_string()
            })?;
            Ok(Self {
                open: symbol!(lib, "snd_pcm_open", PcmOpen),
                params: symbol!(lib, "snd_pcm_set_params", Params),
                format: symbol!(lib, "snd_pcm_format_value", Format),
                nonblock: symbol!(lib, "snd_pcm_nonblock", PcmNonblock),
                prepare: symbol!(lib, "snd_pcm_prepare", PcmInt),
                start: symbol!(lib, "snd_pcm_start", PcmInt),
                state: symbol!(lib, "snd_pcm_state", PcmInt),
                write: symbol!(lib, "snd_pcm_writei", Write),
                wait: symbol!(lib, "snd_pcm_wait", Wait),
                delay: symbol!(lib, "snd_pcm_delay", Delay),
                drop_pcm: symbol!(lib, "snd_pcm_drop", PcmInt),
                drain: symbol!(lib, "snd_pcm_drain", PcmInt),
                close: symbol!(lib, "snd_pcm_close", PcmInt),
                _lib: lib,
            })
        }
    }
}
// From ALSA pcm.h enum declarations; playback stream=0, interleaved RW=3,
// PREPARED=2 and RUNNING=3, NONBLOCK flag=1.
const PREPARED: c_int = 2;
const RUNNING: c_int = 3;
const SETUP: c_int = 1;
pub(crate) struct Pcm {
    api: AlsaApi,
    handle: NonNull<c_void>,
}
fn checked(code: c_int, operation: &str) -> Result<(), String> {
    if code < 0 {
        Err(format!("Audio device {operation} failed ({code})."))
    } else {
        Ok(())
    }
}
impl Pcm {
    pub(crate) fn open_default() -> Result<Self, String> {
        Self::open(c"default")
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub(crate) fn open_null() -> Result<Self, String> {
        Self::open(c"null")
    }
    fn open(name: &CStr) -> Result<Self, String> {
        let api = AlsaApi::load()?;
        let mut h = std::ptr::null_mut();
        let code = unsafe { (api.open)(&mut h, name.as_ptr(), 0, 1) };
        if code != 0 {
            return Err(format!("No usable ALSA audio output device ({code})."));
        }
        let handle = NonNull::new(h).ok_or("ALSA did not return an audio device.")?;
        let pcm = Self { api, handle };
        let h = pcm.handle.as_ptr();
        #[cfg(target_endian = "little")]
        let sample_format = c"S16_LE";
        #[cfg(target_endian = "big")]
        let sample_format = c"S16_BE";
        let fmt = unsafe { (pcm.api.format)(sample_format.as_ptr()) };
        if fmt < 0 {
            return Err("ALSA does not provide signed 16-bit PCM.".into());
        }
        checked(
            unsafe { (pcm.api.params)(h, fmt, 3, 2, RATE, 1, 100_000) },
            "configuration",
        )?;
        checked(
            unsafe { (pcm.api.nonblock)(h, 1) },
            "nonblocking configuration",
        )?;
        pcm.prepare()?;
        Ok(pcm)
    }
    fn state(&self) -> c_int {
        unsafe { (self.api.state)(self.handle.as_ptr()) }
    }
    pub(crate) fn running(&self) -> bool {
        self.state() == RUNNING
    }
    pub(crate) fn prepare(&self) -> Result<(), String> {
        checked(
            unsafe { (self.api.prepare)(self.handle.as_ptr()) },
            "prepare",
        )
    }
    pub(crate) fn discard(&self) -> Result<(), String> {
        if self.state() == SETUP {
            return Ok(());
        }
        checked(unsafe { (self.api.drop_pcm)(self.handle.as_ptr()) }, "stop")
    }
    pub(crate) fn write(&self, samples: &[i16]) -> Result<usize, String> {
        if samples.is_empty() || samples.len() % 2 != 0 {
            return Err("Invalid stereo PCM write buffer.".into());
        }
        let frames = samples.len() / 2;
        let n = unsafe {
            (self.api.write)(
                self.handle.as_ptr(),
                samples.as_ptr().cast(),
                frames as c_ulong,
            )
        };
        if n == -(libc::EAGAIN as c_long) || n == -(libc::EINTR as c_long) {
            return Ok(0);
        }
        if n < 0 || n as usize > frames {
            return Err(format!("Audio output write failed ({n})."));
        }
        // Very short clips might never reach the configured ALSA start
        // threshold. Start after the first accepted frames, not before.
        if n > 0 && self.state() == PREPARED {
            checked(unsafe { (self.api.start)(self.handle.as_ptr()) }, "start")?
        }
        if n > 0 && !self.running() {
            return Err("Audio output did not enter its running state.".into());
        }
        Ok(n as usize)
    }
    pub(crate) fn wait(&self) -> Result<(), String> {
        let code = unsafe { (self.api.wait)(self.handle.as_ptr(), 20) };
        if code == -libc::EINTR {
            return Ok(());
        }
        checked(code, "wait")
    }
    pub(crate) fn delay(&self) -> Result<u64, String> {
        let mut delay: c_long = 0;
        checked(
            unsafe { (self.api.delay)(self.handle.as_ptr(), &mut delay) },
            "position query",
        )?;
        if delay < 0 {
            return Err("Audio device reported an invalid or overrun position.".into());
        }
        Ok(delay as u64)
    }
    pub(crate) fn drain(&self) -> Result<bool, String> {
        let code = unsafe { (self.api.drain)(self.handle.as_ptr()) };
        if code == -libc::EAGAIN || code == -libc::EINTR {
            return Ok(false);
        }
        checked(code, "drain")?;
        Ok(true)
    }
}
impl Drop for Pcm {
    fn drop(&mut self) {
        // Discard, never block awaiting audible completion on cancellation.
        unsafe {
            (self.api.drop_pcm)(self.handle.as_ptr());
            (self.api.close)(self.handle.as_ptr());
        }
    }
}
