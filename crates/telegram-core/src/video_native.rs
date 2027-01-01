//! All FFmpeg structure layouts and native calls live in the actual C header
//! shim. The Rust boundary is an opaque handle, fixed-width scalars and bytes.
use super::{MAX_BYTES, Metadata, UploadMetadata, VideoFrame};
use std::{ffi::c_void, ptr::NonNull};

unsafe extern "C" {
    fn sedge_video_available() -> i32;
    fn sedge_video_inspect(
        bytes: *const u8,
        size: usize,
        width: *mut u32,
        height: *mut u32,
        duration: *mut u64,
        has_audio: *mut u32,
    ) -> i32;
    fn sedge_video_open(
        bytes: *const u8,
        size: usize,
        out: *mut *mut c_void,
        width: *mut u32,
        height: *mut u32,
        duration: *mut u64,
        audio_frames: *mut u64,
    ) -> i32;
    fn sedge_video_next(
        handle: *mut c_void,
        out: *mut u8,
        len: usize,
        pts: *mut u64,
        pcm: *mut i16,
        capacity: usize,
        audio_start: *mut u64,
        audio_count: *mut u32,
    ) -> i32;
    fn sedge_video_seek(handle: *mut c_void, position: u64) -> i32;
    fn sedge_video_close(handle: *mut c_void);
    #[cfg(test)]
    fn sedge_video_test_secondary_denied(handle: *mut c_void) -> i32;
}

pub(super) fn available() -> bool {
    // SAFETY: pure native version query; no decoder/client or external IO.
    unsafe { sedge_video_available() == 1 }
}

pub(super) fn inspect_upload(bytes: &[u8]) -> Result<UploadMetadata, &'static str> {
    let (mut width, mut height, mut duration_us, mut has_audio) = (0, 0, 0, 0);
    // SAFETY: synchronous native memory demux; the borrowed data and fixed
    // width outputs remain valid until it returns. No decoder or device.
    let code = unsafe {
        sedge_video_inspect(
            bytes.as_ptr(),
            bytes.len(),
            &mut width,
            &mut height,
            &mut duration_us,
            &mut has_audio,
        )
    };
    match code {
        0 if has_audio <= 1 => Ok(UploadMetadata {
            width,
            height,
            duration_us,
            has_audio: has_audio == 1,
        }),
        -1 => Err("Choose a standalone ISO MP4 file."),
        -2 => Err(
            "Only H.264 MP4 with no audio or one supported AAC track and ordinary geometry is supported.",
        ),
        -3 => Err("The MP4 exceeds supported size, duration, sample or geometry limits."),
        -6 => Err("Installed FFmpeg does not match the supported native-video ABI."),
        _ => Err("The MP4 container or sample framing could not be verified."),
    }
}
fn error(code: i32) -> String {
    match code {
        -1 => "Only local ISO MP4 files are supported for video playback.",
        -2 => "Only H.264 MP4 with no audio or one aligned mono/stereo AAC track is supported.",
        -3 => "Video exceeds the safe preview size, dimensions, duration or frame limits.",
        -4 => "The downloaded video could not be decoded safely.",
        -5 => "The video could not be seeked safely.",
        -6 => "Installed FFmpeg libraries have incompatible native-video ABIs.",
        _ => "Unexpected native video decoder failure.",
    }
    .into()
}

const PCM_CAPACITY: usize = 8192;
pub(super) struct AudioChunk {
    pub(super) start_frame: u64,
    pub(super) samples: Vec<i16>,
}
pub(super) enum Decoded {
    Video(VideoFrame),
    Audio(AudioChunk),
}
pub(super) struct Decoder {
    handle: NonNull<c_void>,
    // The C shim borrows these stable, immutable bytes until close.
    _bytes: Vec<u8>,
    pub(super) metadata: Metadata,
    pixels: Vec<u8>,
    pcm: Vec<i16>,
}

impl Decoder {
    pub(super) fn open(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
            return Err("Video exceeds the 8 MiB local preview limit.".into());
        }
        let mut handle = std::ptr::null_mut();
        let (mut width, mut height, mut duration_us, mut audio_frames) = (0, 0, 0, 0);
        // SAFETY: handle remains owned by this decoder; memory is not moved
        // out of the immutable Vec allocation before the native close.
        let code = unsafe {
            sedge_video_open(
                bytes.as_ptr(),
                bytes.len(),
                &mut handle,
                &mut width,
                &mut height,
                &mut duration_us,
                &mut audio_frames,
            )
        };
        if code != 0 {
            return Err(error(code));
        }
        let handle = NonNull::new(handle).ok_or("Native video decoder did not return a handle.")?;
        let mut decoder = Self {
            handle,
            _bytes: bytes,
            metadata: Metadata {
                width,
                height,
                duration_us,
                audio_frames: (audio_frames != 0).then_some(audio_frames),
            },
            pixels: Vec::new(),
            pcm: vec![0; PCM_CAPACITY * 2],
        };
        decoder.pixels = vec![
            0;
            decoder
                .metadata
                .frame_bytes()
                .ok_or("Invalid native video dimensions or duration.")?
        ];
        Ok(decoder)
    }

    pub(super) fn next_item(&mut self) -> Result<Option<Decoded>, String> {
        let mut position_us = 0;
        let mut audio_start = 0;
        let mut audio_count = 0;
        let code = unsafe {
            sedge_video_next(
                self.handle.as_ptr(),
                self.pixels.as_mut_ptr(),
                self.pixels.len(),
                &mut position_us,
                self.pcm.as_mut_ptr(),
                PCM_CAPACITY,
                &mut audio_start,
                &mut audio_count,
            )
        };
        match code {
            1 if position_us < self.metadata.duration_us => {
                let pixels = std::mem::replace(
                    &mut self.pixels,
                    vec![0; self.metadata.frame_bytes().unwrap()],
                );
                Ok(Some(Decoded::Video(VideoFrame {
                    position_us,
                    pixels,
                })))
            }
            2 if self.metadata.audio_frames.is_some_and(|total| {
                audio_count > 0
                    && audio_count as usize <= PCM_CAPACITY
                    && audio_start
                        .checked_add(u64::from(audio_count))
                        .is_some_and(|end| end <= total)
            }) =>
            {
                Ok(Some(Decoded::Audio(AudioChunk {
                    start_frame: audio_start,
                    samples: self.pcm[..audio_count as usize * 2].to_vec(),
                })))
            }
            0 => Ok(None),
            1 | 2 => Err("Invalid native video or audio timestamp/buffer.".into()),
            code => Err(error(code)),
        }
    }
    pub(super) fn next(&mut self) -> Result<Option<VideoFrame>, String> {
        match self.next_item()? {
            Some(Decoded::Video(frame)) => Ok(Some(frame)),
            Some(Decoded::Audio(_)) => {
                Err("Audible video requires the synchronized AAC playback path.".into())
            }
            None => Ok(None),
        }
    }

    pub(super) fn seek(&mut self, position_us: u64) -> Result<(), String> {
        if position_us >= self.metadata.duration_us {
            return Err("Seek position exceeds the video duration.".into());
        }
        let code = unsafe { sedge_video_seek(self.handle.as_ptr(), position_us) };
        if code == 0 { Ok(()) } else { Err(error(code)) }
    }

    #[cfg(test)]
    pub(super) fn secondary_denied(&mut self) -> bool {
        unsafe { sedge_video_test_secondary_denied(self.handle.as_ptr()) == 1 }
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { sedge_video_close(self.handle.as_ptr()) };
    }
}
