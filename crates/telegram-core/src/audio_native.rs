//! Narrow verified Linux ABI. Never pass a URI, path, device selector or custom
//! stream callback to libopusfile; only bounded owned verified bytes.
use libloading::Library;
use std::{
    ffi::{c_int, c_void},
    ptr::NonNull,
};
const RATE: u32 = 48_000;
const MAX_FRAMES: u64 = RATE as u64 * 600;
type Ptr = *mut c_void;
type Open = unsafe extern "C" fn(*const u8, usize, *mut c_int) -> Ptr;
type Int = unsafe extern "C" fn(Ptr) -> c_int;
type LinkInt = unsafe extern "C" fn(Ptr, c_int) -> c_int;
type LinkLong = unsafe extern "C" fn(Ptr, c_int) -> i64;
type Tell = unsafe extern "C" fn(Ptr) -> i64;
type Seek = unsafe extern "C" fn(Ptr, i64) -> c_int;
type ReadStereo = unsafe extern "C" fn(Ptr, *mut i16, c_int) -> c_int;
type Dither = unsafe extern "C" fn(Ptr, c_int);
type Free = unsafe extern "C" fn(Ptr);
struct OpusApi {
    _lib: Library,
    open: Open,
    seekable: Int,
    links: Int,
    channels: LinkInt,
    total: LinkLong,
    tell: Tell,
    seek: Seek,
    read: ReadStereo,
    dither: Dither,
    free: Free,
}
macro_rules! symbol {
    ($lib:ident,$name:literal,$ty:ty) => {
        *$lib
            .get::<$ty>(concat!($name, "\0").as_bytes())
            .map_err(|_| "Installed audio library lacks a required ABI symbol.".to_string())?
    };
}
impl OpusApi {
    fn load() -> Result<Self, String> {
        // SAFETY: symbols use the exact stable libopusfile 0.12 header types.
        // Library remains alive through its decoder and all calls.
        unsafe {
            let lib = Library::new("libopusfile.so.0")
                .map_err(|_| "Ogg Opus playback requires libopusfile.so.0.".to_string())?;
            Ok(Self {
                open: symbol!(lib, "op_open_memory", Open),
                seekable: symbol!(lib, "op_seekable", Int),
                links: symbol!(lib, "op_link_count", Int),
                channels: symbol!(lib, "op_channel_count", LinkInt),
                total: symbol!(lib, "op_pcm_total", LinkLong),
                tell: symbol!(lib, "op_pcm_tell", Tell),
                seek: symbol!(lib, "op_pcm_seek", Seek),
                read: symbol!(lib, "op_read_stereo", ReadStereo),
                dither: symbol!(lib, "op_set_dither_enabled", Dither),
                free: symbol!(lib, "op_free", Free),
                _lib: lib,
            })
        }
    }
}
pub(super) struct Decoder {
    api: OpusApi,
    handle: NonNull<c_void>,
    _bytes: Vec<u8>,
    total: u64,
}
impl Decoder {
    pub(super) fn open(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
            return Err("Audio exceeds the 16 MiB local playback limit.".into());
        }
        let api = OpusApi::load()?;
        let mut code = 0;
        // SAFETY: owned bytes remain allocated and immutable until op_free.
        let handle = NonNull::new(unsafe { (api.open)(bytes.as_ptr(), bytes.len(), &mut code) })
            .ok_or_else(|| {
                format!("This downloaded file is not supported Ogg Opus audio (decoder {code}).")
            })?;
        let mut decoder = Self {
            api,
            handle,
            _bytes: bytes,
            total: 0,
        };
        let h = decoder.handle.as_ptr();
        let (seekable, links, channels, total) = unsafe {
            (
                (decoder.api.seekable)(h),
                (decoder.api.links)(h),
                (decoder.api.channels)(h, 0),
                (decoder.api.total)(h, -1),
            )
        };
        if seekable <= 0
            || links != 1
            || !(1..=2).contains(&channels)
            || total <= 0
            || total as u64 > MAX_FRAMES
        {
            return Err("Only a single seekable mono or stereo Ogg Opus stream up to 10 minutes is supported.".into());
        }
        decoder.total = total as u64;
        // Integer PCM proof is deterministic; seek preroll can still change a
        // few lossy predictor samples around the requested frame.
        unsafe { (decoder.api.dither)(h, 0) };
        Ok(decoder)
    }
    #[cfg(feature = "native-voice")]
    pub(super) fn channels(&self) -> i32 {
        unsafe { (self.api.channels)(self.handle.as_ptr(), 0) }
    }
    pub(super) fn total(&self) -> u64 {
        self.total
    }
    pub(super) fn tell(&self) -> Result<u64, String> {
        let pos = unsafe { (self.api.tell)(self.handle.as_ptr()) };
        if pos < 0 || pos as u64 > self.total {
            return Err("Opus decoder returned an invalid PCM position.".into());
        }
        Ok(pos as u64)
    }
    pub(super) fn seek(&mut self, frame: u64) -> Result<(), String> {
        if frame >= self.total {
            return Err("Seek position is outside the audio stream.".into());
        }
        let code = unsafe { (self.api.seek)(self.handle.as_ptr(), frame as i64) };
        if code != 0 || self.tell()? != frame {
            return Err(format!("Opus seek failed ({code})."));
        }
        Ok(())
    }
    pub(super) fn read(&mut self, pcm: &mut [i16]) -> Result<usize, String> {
        if pcm.len() % 2 != 0 || pcm.is_empty() || pcm.len() > 8192 {
            return Err("Invalid PCM decode buffer.".into());
        }
        // libopusfile: _buf_size is samples across both channels, return value
        // is frames per channel. Short positive reads after seeking are normal.
        let before = self.tell()?;
        let frames =
            unsafe { (self.api.read)(self.handle.as_ptr(), pcm.as_mut_ptr(), pcm.len() as c_int) };
        if frames < 0 {
            return Err(format!(
                "The Ogg Opus stream could not be fully decoded ({frames})."
            ));
        }
        let frames = frames as usize;
        if frames > pcm.len() / 2 || self.tell()? != before + frames as u64 {
            return Err("Unexpected decoded PCM frame count.".into());
        }
        if frames == 0 && before != self.total {
            return Err("Opus stream ended before its declared duration.".into());
        }
        Ok(frames)
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { (self.api.free)(self.handle.as_ptr()) };
        zeroize::Zeroize::zeroize(&mut self._bytes);
    }
}
