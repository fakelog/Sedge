//! Decode one bounded, ordinary local AAC-LC/M4A into an owned, seekable
//! buffer. Only the native FFmpeg shim reads encoded bytes; no output device
//! or external provider is opened here.
use super::{M4A_MAX_BYTES, M4A_MAX_SECONDS, SAMPLE_RATE};
use std::{ffi::c_void, ptr::NonNull};
use zeroize::Zeroizing;
const CAPACITY: usize = 8192;

unsafe extern "C" {
    fn sedge_m4a_open(bytes: *const u8, len: usize, out: *mut *mut c_void, frames: *mut u64)
    -> i32;
    fn sedge_m4a_next(
        handle: *mut c_void,
        output: *mut i16,
        capacity: usize,
        start: *mut u64,
        count: *mut u32,
    ) -> i32;
    fn sedge_video_close(handle: *mut c_void);
}
struct Native {
    handle: NonNull<c_void>,
    // C borrows the stable encoded allocation until close.
    _bytes: Zeroizing<Vec<u8>>,
}
impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: the opaque native handle belongs only to this instance.
        unsafe { sedge_video_close(self.handle.as_ptr()) }
    }
}

pub(super) struct Decoded {
    samples: Zeroizing<Vec<i16>>,
    position: u64,
}
impl Decoded {
    pub(super) fn open(bytes: Vec<u8>) -> Result<Self, String> {
        let bytes = Zeroizing::new(bytes);
        if bytes.is_empty() || bytes.len() as u64 > M4A_MAX_BYTES {
            return Err("M4A playback supports files up to 8 MiB.".into());
        }
        let (mut handle, mut total) = (std::ptr::null_mut(), 0u64);
        // SAFETY: encoded bytes and output scalars remain alive and stable.
        let code = unsafe { sedge_m4a_open(bytes.as_ptr(), bytes.len(), &mut handle, &mut total) };
        if code != 0 {
            return Err("Choose an ordinary, single-track AAC-LC M4A up to two minutes.".into());
        }
        let native = Native {
            handle: NonNull::new(handle).ok_or("M4A decoder did not open.")?,
            _bytes: bytes,
        };
        if !(1..=M4A_MAX_SECONDS * SAMPLE_RATE).contains(&total) {
            return Err("M4A duration exceeds the local review limit.".into());
        }
        let mut samples = Zeroizing::new(Vec::new());
        samples
            .try_reserve_exact(total as usize * 2)
            .map_err(|_| "Cannot allocate decoded M4A buffer.")?;
        let mut buffer = Zeroizing::new(vec![0i16; CAPACITY * 2]);
        loop {
            let (mut start, mut count) = (0, 0);
            // SAFETY: the native shim has the exact verified buffer capacity.
            let status = unsafe {
                sedge_m4a_next(
                    native.handle.as_ptr(),
                    buffer.as_mut_ptr(),
                    CAPACITY,
                    &mut start,
                    &mut count,
                )
            };
            if status == 0 {
                if samples.len() == total as usize * 2 {
                    break;
                }
                return Err("M4A ended before its actual declared timeline.".into());
            }
            let count = count as usize;
            if status != 2
                || count == 0
                || count > CAPACITY
                || start != (samples.len() / 2) as u64
                || samples.len() + count * 2 > total as usize * 2
            {
                return Err("M4A cannot be decoded completely and continuously.".into());
            }
            samples.extend_from_slice(&buffer[..count * 2]);
        }
        Ok(Self {
            samples,
            position: 0,
        })
    }
    pub(super) fn total(&self) -> u64 {
        (self.samples.len() / 2) as u64
    }
    pub(super) fn seek(&mut self, frame: u64) -> Result<(), String> {
        if frame >= self.total() {
            return Err("Seek exceeds the decoded M4A duration.".into());
        }
        self.position = frame;
        Ok(())
    }
    pub(super) fn read(&mut self, output: &mut [i16]) -> Result<usize, String> {
        if output.is_empty() || output.len() % 2 != 0 || output.len() > 8192 {
            return Err("Invalid local decode buffer.".into());
        }
        let count = (output.len() / 2).min((self.total() - self.position) as usize);
        let offset = self.position as usize * 2;
        output[..count * 2].copy_from_slice(&self.samples[offset..offset + count * 2]);
        self.position += count as u64;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const M4A: &[u8] = include_bytes!("../tests/fixtures/synthetic-m4a-tone.m4a");
    #[test]
    fn m4a_decode_exact_native_duration_without_audio_output() {
        let mut decoded = Decoded::open(M4A.to_vec()).unwrap();
        assert_eq!(decoded.total(), 48000);
        assert!(decoded.seek(decoded.total()).is_err());
        assert!(decoded.seek(12000).is_ok());
    }
    #[test]
    fn m4a_decode_common_stereo_samplerate_matches_native_duration_without_output() {
        let bytes = include_bytes!("../tests/fixtures/synthetic-m4a-tone-44100.m4a");
        assert_eq!(Decoded::open(bytes.to_vec()).unwrap().total(), 48000);
    }
    #[test]
    fn m4a_decoder_rejects_other_formats_and_incomplete_file_without_output() {
        for bytes in [
            &M4A[..M4A.len() - 100],
            &M4A[..16],
            include_bytes!("../tests/fixtures/synthetic-av-sync.mp4").as_slice(),
            include_bytes!("../tests/fixtures/synthetic-tone.opus").as_slice(),
            b"not an ISO AAC file".as_slice(),
        ] {
            assert!(Decoded::open(bytes.to_vec()).is_err());
        }
    }
}
