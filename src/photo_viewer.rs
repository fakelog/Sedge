//! Explicit, local-only photo and regular WebP sticker viewer. One bounded decode at a time,
//! never a remote image source, URI, wallpaper or thumbnail request.
use crate::{attachments::MediaTarget, desktop::Desktop};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::{
    component::{ActiveTheme, button::*, *},
    *,
};
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, Limits};
use std::{io::Cursor, sync::Arc};
use telegram_core::{
    Message,
    media::{
        LocalMedia, MAX_STATIC_STICKER_BYTES, MAX_STATIC_STICKER_DIMENSION, MediaKind,
        StaticSticker,
    },
};

const CONTENT_LIMIT: u64 = 24 * 1024 * 1024;
const MAX_DIMENSION: u32 = 4096;
const MAX_PIXELS: u64 = 12_000_000;
const DECODE_LIMIT: u64 = 64 * 1024 * 1024;

pub(crate) struct DecodedPhoto {
    pub(crate) image: Arc<RenderImage>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}
enum PhotoContent {
    Loading,
    Ready(DecodedPhoto),
    Failed(String),
}
#[derive(Clone, PartialEq, Eq)]
enum StaticKind {
    Photo,
    Sticker(StaticSticker),
}
impl StaticKind {
    fn title(&self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Sticker(_) => "Sticker",
        }
    }
    fn file_limit(&self) -> u64 {
        match self {
            Self::Photo => CONTENT_LIMIT,
            Self::Sticker(_) => MAX_STATIC_STICKER_BYTES,
        }
    }
    fn sticker(&self) -> Option<&StaticSticker> {
        match self {
            Self::Photo => None,
            Self::Sticker(sticker) => Some(sticker),
        }
    }
    fn of(m: &Message, t: MediaTarget) -> Option<Self> {
        if m.chat_id != t.chat || m.id != t.message || m.local_media.is_none() {
            return None;
        }
        let a = m.media.as_ref()?;
        if !a.can_save()
            || a.file().id != t.file
            || !a.file().download_completed
            || a.file().download_active
        {
            return None;
        }
        match a.kind {
            MediaKind::Photo => Some(Self::Photo),
            MediaKind::Sticker if !a.spoiler => Some(Self::Sticker(a.static_sticker()?.clone())),
            _ => None,
        }
    }
}
struct PhotoView {
    token: u64,
    session: u64,
    target: MediaTarget,
    proof: LocalMedia,
    kind: StaticKind,
    spoiler: bool,
    dialog: Option<DialogId>,
    content: PhotoContent,
}
#[derive(Default)]
pub(crate) struct PhotoViewer {
    sequence: u64,
    // A dismissed decode still occupies this slot until the worker settles.
    // Opening and closing several dialogs cannot multiply the memory budget.
    inflight: Option<u64>,
    current: Option<PhotoView>,
}
impl PhotoViewer {
    pub(crate) fn available(&self) -> bool {
        self.inflight.is_none() && self.current.is_none()
    }
    /// One shared decode slot, including a profile image whose view closed
    /// while its bounded decode was still running.
    pub(crate) fn reserve_profile_decode(&mut self) -> Option<u64> {
        if !self.available() {
            return None;
        }
        let token = self.sequence.checked_add(1)?;
        self.sequence = token;
        self.inflight = Some(token);
        Some(token)
    }
    pub(crate) fn release_profile_decode(&mut self, token: u64) {
        if self.inflight == Some(token) {
            self.inflight = None;
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn viewing(&self) -> bool {
        self.current.is_some()
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn failed(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|v| matches!(v.content, PhotoContent::Failed(_)))
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn ready(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|v| matches!(v.content, PhotoContent::Ready(_)))
    }
}
fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(MAX_DIMENSION);
    l.max_image_height = Some(MAX_DIMENSION);
    l.max_alloc = Some(DECODE_LIMIT);
    l
}
fn decode_checked(mut decoder: impl ImageDecoder) -> Result<DecodedPhoto, String> {
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoder.total_bytes() > DECODE_LIMIT
    {
        return Err(
            "Photo dimensions exceed the safe viewer limit (4096 per side, 12 megapixels).".into(),
        );
    }
    decoder
        .set_limits(limits())
        .map_err(|_| "Photo exceeds supported decode limits.")?;
    let mut rgba = DynamicImage::from_decoder(decoder)
        .map_err(|_| "The downloaded photo could not be decoded.")?
        .into_rgba8();
    if rgba.dimensions() != (width, height) {
        return Err("Unexpected decoded photo dimensions.".into());
    }
    // GPUI RenderImage consumes BGRA, not an encoded path or an external URI.
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2)
    }
    Ok(DecodedPhoto {
        image: Arc::new(RenderImage::new(vec![Frame::new(rgba)])),
        width,
        height,
    })
}
fn decode_photo(bytes: &[u8]) -> Result<DecodedPhoto, String> {
    if bytes.is_empty() || bytes.len() as u64 > CONTENT_LIMIT {
        return Err("Photo exceeds the 24 MiB file limit.".into());
    }
    match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg) => {
            let d = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes))
                .map_err(|_| "Invalid JPEG photo.")?;
            decode_checked(d)
        }
        Ok(ImageFormat::Png) => {
            let d = image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), limits())
                .map_err(|_| "Invalid or oversized PNG photo.")?;
            if d.is_apng().map_err(|_| "Invalid PNG photo.")? {
                return Err("Animated photos are not supported by this viewer.".into());
            }
            decode_checked(d)
        }
        Ok(ImageFormat::WebP) => {
            let d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
                .map_err(|_| "Invalid WebP photo.")?;
            if d.has_animation() {
                return Err("Animated photos are not supported by this viewer.".into());
            }
            decode_checked(d)
        }
        _ => Err("Only static JPEG, PNG and WebP photos can be viewed here.".into()),
    }
}
fn decode_sticker(bytes: &[u8], expected: &StaticSticker) -> Result<DecodedPhoto, String> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_STATIC_STICKER_BYTES {
        return Err("Sticker exceeds the 512 KiB local-viewer limit.".into());
    }
    if image::guess_format(bytes).ok() != Some(ImageFormat::WebP) {
        return Err("The downloaded sticker is not a static WebP image.".into());
    }
    let d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
        .map_err(|_| "Invalid WebP sticker.")?;
    if d.has_animation() {
        return Err("Animated WebP stickers are not supported by this viewer.".into());
    }
    let (width, height) = d.dimensions();
    if width == 0
        || height == 0
        || width > MAX_STATIC_STICKER_DIMENSION
        || height > MAX_STATIC_STICKER_DIMENSION
        || (width, height) != (expected.width, expected.height)
    {
        return Err("Sticker dimensions do not match the bounded native metadata.".into());
    }
    // No decoder receives a decoded frame larger than 512 × 512.
    decode_checked(d).map_err(|_| "The downloaded WebP sticker could not be decoded.".into())
}
/// The installed-sticker picker uses the identical bounded static WebP
/// decoder, but only after an explicit request for an exact cached proof.
pub(crate) fn decode_cached_sticker(
    proof: &LocalMedia,
    file_id: i32,
    width: u32,
    height: u32,
) -> Result<DecodedPhoto, String> {
    let bytes = proof.read_verified(file_id, MAX_STATIC_STICKER_BYTES)?;
    decode_sticker(
        &bytes,
        &StaticSticker {
            width,
            height,
            emoji: String::new(),
        },
    )
}
pub(crate) fn decode_profile_photo(
    photo: &telegram_core::profile_photos::ReadyPhoto,
) -> Result<DecodedPhoto, String> {
    let bytes = photo
        .proof
        .read_verified(photo.file_id, telegram_core::profile_photos::MAX_BYTES)?;
    let decoded = decode_photo(&bytes)?;
    if (decoded.width, decoded.height) != (photo.row.width, photo.row.height) {
        return Err("Photo dimensions no longer match the native profile photo.".into());
    }
    Ok(decoded)
}

/// Shared presentation for an exact, bounded local photo or static sticker.
/// Each caller owns the native RenderImage lifetime.
pub(crate) fn render_static_image(
    photo: &DecodedPhoto,
    id: &'static str,
    alt: String,
    caption: String,
    sticker: bool,
    width_cap: f32,
    vertical_margin: f32,
    w: &Window,
    cx: &App,
) -> AnyElement {
    let viewport = w.viewport_size();
    let max_w = (f32::from(viewport.width) - 96.).clamp(120., width_cap);
    let max_h = (f32::from(viewport.height) - vertical_margin)
        .clamp(100., if sticker { 340. } else { 650. });
    let ratio = (max_w / photo.width as f32)
        .min(max_h / photo.height as f32)
        .min(1.);
    let width = (photo.width as f32 * ratio).max(1.);
    let height = (photo.height as f32 * ratio).max(1.);
    v_flex()
        .gap_3()
        .items_center()
        .child(
            div()
                .id(id)
                .role(Role::Image)
                .aria_label(alt)
                .w_full()
                .flex()
                .justify_center()
                .bg(cx.theme().muted)
                .child(
                    img(photo.image.clone())
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Contain),
                )
                .test_support(),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(caption),
        )
        .into_any_element()
}
pub(crate) fn photo_available(m: &Message, t: MediaTarget) -> bool {
    StaticKind::of(m, t) == Some(StaticKind::Photo)
}
pub(crate) fn sticker_available(m: &Message, t: MediaTarget) -> bool {
    matches!(StaticKind::of(m, t), Some(StaticKind::Sticker(_)))
}
impl Desktop {
    fn static_message(&self, target: MediaTarget, w: &Window) -> Option<&Message> {
        if !self.workspace_ready()
            || self.scoped_history_active()
            || self.edit_media_scope_busy(target.chat)
            || self.person_info_active()
            || self.group_info.active()
            || self.attachments.sticker_picker_active()
            || self.attachments.video_review_active()
            || self.attachments.choosing_file()
            || self.voice_recorder.modal_active()
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
            || self.contacts.export_scope_blocked()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.settings.visible()
            || self.discovery.search.is_some()
            || self.forwarding.active()
            || self.reactions.active()
            || (Self::narrow(w) && self.show_inbox)
            || self.attachments.download_pending_file(target.file)
            || self.conversation.chat_id != Some(target.chat)
        {
            return None;
        }
        self.conversation
            .messages
            .iter()
            .find(|m| StaticKind::of(m, target).is_some())
    }
    pub(crate) fn view_photo(&mut self, t: MediaTarget, w: &mut Window, cx: &mut Context<Self>) {
        self.view_static(t, false, w, cx)
    }
    pub(crate) fn view_sticker(&mut self, t: MediaTarget, w: &mut Window, cx: &mut Context<Self>) {
        self.view_static(t, true, w, cx)
    }
    fn view_static(
        &mut self,
        t: MediaTarget,
        sticker: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.photo_viewer.available() || w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some(message) = self.static_message(t, w) else {
            return;
        };
        let Some(kind) = StaticKind::of(message, t).filter(|k| k.sticker().is_some() == sticker)
        else {
            return;
        };
        let Some(proof) = message.local_media.clone() else {
            return;
        };
        let Some(spoiler) = message.media.as_ref().map(|a| a.spoiler) else {
            return;
        };
        // A local viewer opens no native message-content operation. Revoke
        // any already painted text receipt permit before mounting the modal;
        // waiting for the next render could leave that old permit dispatchable.
        self.interrupt_read_receipts();
        self.exports.invalidate();
        self.stop_outgoing_typing();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        let Some(token) = self.photo_viewer.sequence.checked_add(1) else {
            return;
        };
        self.photo_viewer.sequence = token;
        let session = self.session_id();
        self.photo_viewer.inflight = Some(token);
        self.photo_viewer.current = Some(PhotoView {
            token,
            session,
            target: t,
            proof: proof.clone(),
            kind: kind.clone(),
            spoiler,
            dialog: None,
            content: PhotoContent::Loading,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| PhotoPanel {
            owner: owner.downgrade(),
            token,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let title = kind.title();
        let max_width = if sticker { 420. } else { 900. };
        self.suspend_sponsored(cx);
        let dialog = w.open_dialog(cx, move |dialog, w, _| {
            let width = (f32::from(w.viewport_size().width) - 40.).clamp(220., max_width);
            let callback = weak.clone();
            dialog
                .title(title)
                .width(px(width))
                .child(panel.clone())
                .on_close(move |_, w, cx| {
                    let _ = callback.update(cx, |this, cx| this.photo_closed(token, w, cx));
                })
        });
        if let Some(v) = self.photo_viewer.current.as_mut() {
            v.dialog = Some(dialog)
        }
        let executor = cx.background_executor().clone();
        cx.spawn_in(w, async move |view, acx| {
            let read_proof = proof.clone();
            let decode_kind = kind.clone();
            let decoded = executor
                .spawn(async move {
                    let bytes = read_proof.read_verified(t.file, decode_kind.file_limit())?;
                    match decode_kind {
                        StaticKind::Photo => decode_photo(&bytes),
                        StaticKind::Sticker(expected) => decode_sticker(&bytes, &expected),
                    }
                })
                .await;
            let _ = view.update_in(acx, |this, w, cx| {
                if this.photo_viewer.inflight == Some(token) {
                    this.photo_viewer.inflight = None
                }
                let current = this.photo_viewer.current.as_ref().is_some_and(|v| {
                    v.token == token
                        && v.session == session
                        && v.target == t
                        && v.proof == proof
                        && v.kind == kind
                        && v.spoiler == spoiler
                });
                if !current {
                    cx.notify();
                    return;
                }
                if this.session_id() != session
                    || !this.static_message(t, w).is_some_and(|m| {
                        m.local_media.as_ref() == Some(&proof)
                            && StaticKind::of(m, t) == Some(kind.clone())
                            && m.media.as_ref().is_some_and(|a| a.spoiler == spoiler)
                    })
                {
                    this.dismiss_photo(w, cx);
                    return;
                }
                if let Some(v) = this.photo_viewer.current.as_mut() {
                    v.content = match decoded {
                        Ok(photo) => PhotoContent::Ready(photo),
                        Err(reason) => PhotoContent::Failed(reason),
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn photo_closed(&mut self, token: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .photo_viewer
            .current
            .as_ref()
            .is_some_and(|v| v.token == token)
        {
            if let Some(view) = self.photo_viewer.current.take()
                && let PhotoContent::Ready(photo) = view.content
            {
                // The per-view RenderImage owns a native atlas entry. Release
                // it explicitly when the user closes the bounded local viewer.
                cx.drop_image(photo.image, Some(w));
            }
            cx.notify();
        }
    }
    pub(crate) fn dismiss_photo(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self.photo_viewer.current.take() {
            if let PhotoContent::Ready(photo) = v.content {
                cx.drop_image(photo.image, Some(w));
            }
            if let Some(dialog) = v.dialog {
                w.close_dialog_by_id(dialog, cx)
            }
            cx.notify();
        }
    }
    pub(crate) fn reconcile_photo(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let valid = self.photo_viewer.current.as_ref().is_none_or(|v| {
            v.session == self.session_id()
                && self.static_message(v.target, w).is_some_and(|m| {
                    m.local_media.as_ref() == Some(&v.proof)
                        && StaticKind::of(m, v.target) == Some(v.kind.clone())
                        && m.media.as_ref().is_some_and(|a| a.spoiler == v.spoiler)
                })
        });
        if !valid {
            self.dismiss_photo(w, cx)
        }
    }
}
struct PhotoPanel {
    owner: WeakEntity<Desktop>,
    token: u64,
    _updates: Subscription,
}
impl Render for PhotoPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let app = owner.read(cx);
        if !app.workspace_ready() {
            return div().into_any_element();
        }
        let Some(view) = app
            .photo_viewer
            .current
            .as_ref()
            .filter(|v| v.token == self.token)
        else {
            return div().into_any_element();
        };
        let title = view.kind.title().to_ascii_lowercase();
        let sticker = view.kind.sticker();
        let content = match &view.content {
            PhotoContent::Loading => v_flex()
                .min_h(px(112.))
                .justify_center()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .child(format!("Opening downloaded {title}…")),
                )
                .into_any_element(),
            PhotoContent::Failed(reason) => v_flex()
                .gap_2()
                .child(
                    div()
                        .font_semibold()
                        .child(format!("Unable to view this {title}")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(reason.clone()),
                )
                .into_any_element(),
            PhotoContent::Ready(photo) => render_static_image(
                photo,
                if sticker.is_some() {
                    "downloaded-sticker"
                } else {
                    "downloaded-photo"
                },
                format!(
                    "Downloaded {title}{}, {} by {} pixels",
                    sticker
                        .filter(|s| !s.emoji.is_empty())
                        .map(|s| format!(", {}", s.emoji))
                        .unwrap_or_default(),
                    photo.width,
                    photo.height
                ),
                format!("{} × {} · Downloaded {title}", photo.width, photo.height),
                sticker.is_some(),
                if sticker.is_some() { 340. } else { 820. },
                200.,
                w,
                cx,
            ),
        };
        let weak = self.owner.clone();
        let token = self.token;
        v_flex()
            .gap_4()
            .child(content)
            .child(
                h_flex().justify_end().child(
                    Button::new(if sticker.is_some() {
                        "close-sticker"
                    } else {
                        "close-photo"
                    })
                    .label("Close")
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if this
                                .photo_viewer
                                .current
                                .as_ref()
                                .is_some_and(|v| v.token == token)
                            {
                                this.dismiss_photo(w, cx)
                            }
                        });
                    }),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{StaticSticker, decode_photo, decode_sticker};
    use image::{ExtendedColorType, ImageEncoder};
    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                &[225, 35, 13, 255, 20, 40, 240, 255],
                2,
                1,
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        bytes
    }
    #[test]
    fn static_image_decodes_to_actual_bgra_pixels() {
        let photo = decode_photo(&png()).unwrap();
        assert_eq!((photo.width, photo.height), (2, 1));
        assert_eq!(
            photo.image.as_bytes(0).unwrap(),
            &[13, 35, 225, 255, 240, 40, 20, 255]
        );
        assert!(decode_photo(b"https://example.invalid/photo.jpg").is_err());
    }
    #[test]
    fn static_sticker_decoder_checks_actual_webp_alpha_and_rejects_other_or_animated_content() {
        let mut webp = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
            .write_image(
                &[225, 35, 13, 128, 20, 40, 240, 255],
                2,
                1,
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        let expected = StaticSticker {
            width: 2,
            height: 1,
            emoji: "🦊".into(),
        };
        let image = decode_sticker(&webp, &expected).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(
            image.image.as_bytes(0).unwrap(),
            &[13, 35, 225, 128, 240, 40, 20, 255]
        );
        assert!(decode_sticker(&png(), &expected).is_err());
        assert!(decode_sticker(&webp[..12], &expected).is_err());
        assert!(
            decode_sticker(
                &webp,
                &StaticSticker {
                    width: 3,
                    ..expected.clone()
                }
            )
            .is_err()
        );
        let mut large = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut large)
            .write_image(&vec![0; 513 * 4], 513, 1, ExtendedColorType::Rgba8)
            .unwrap();
        let too_wide = StaticSticker {
            width: 513,
            ..expected.clone()
        };
        assert!(decode_sticker(&large, &too_wide).is_err());
        let too_large = vec![0; super::MAX_STATIC_STICKER_BYTES as usize + 1];
        assert!(decode_sticker(&too_large, &expected).is_err());
        let animated = include_bytes!(
            "../crates/telegram-core/tests/fixtures/synthetic-animated-sticker.webp"
        );
        let d = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(animated)).unwrap();
        assert!(d.has_animation(), "fixture is a genuine animated WebP");
        use image::AnimationDecoder;
        let frames = d.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert!(
            decode_sticker(
                animated,
                &StaticSticker {
                    width: 8,
                    height: 8,
                    emoji: String::new()
                }
            )
            .err()
            .unwrap()
            .contains("Animated WebP")
        );
    }
    #[test]
    fn oversized_dimensions_and_corrupt_content_fail_closed() {
        let mut p = png();
        // PNG IHDR width/height with valid chunk CRC; no giant frame is allocated.
        p[16..20].copy_from_slice(&5000u32.to_be_bytes());
        let crc = p[12..29].iter().fold(!0u32, |mut crc, &byte| {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb88320
                } else {
                    crc >> 1
                }
            }
            crc
        });
        p[29..33].copy_from_slice(&(!crc).to_be_bytes());
        assert!(decode_photo(&p).is_err());
        assert!(decode_photo(&png()[..20]).is_err());
    }
}
#[cfg(all(test, feature = "ui-tests", unix))]
pub(crate) mod fixtures {
    use super::*;
    use image::Rgba;
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    pub(crate) struct StickerFixture {
        root: PathBuf,
        path: PathBuf,
    }
    impl StickerFixture {
        pub(crate) fn new() -> Self {
            let mut random = [0; 8];
            getrandom::fill(&mut random).unwrap();
            let root = std::env::temp_dir().join(format!(
                "sedge-sticker-fixture-{}-{}",
                std::process::id(),
                u64::from_ne_bytes(random)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let path = root.join("synthetic-fox.webp");
            // Original synthetic transparent fox face: actual lossless WebP,
            // no outside artwork or Telegram data.
            let img = image::RgbaImage::from_fn(160, 144, |x, y| {
                let x = x as f32;
                let y = y as f32;
                let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32| {
                    ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.
                };
                let left_ear = y >= 9. && y <= 68. && x >= 23. && x <= 23. + (y - 9.) * 0.70;
                let right_ear = y >= 9. && y <= 68. && x <= 136. && x >= 136. - (y - 9.) * 0.70;
                let color = if ellipse(80., 111., 12., 7.)
                    || ellipse(53., 79., 5., 7.)
                    || ellipse(107., 79., 5., 7.)
                {
                    [74, 42, 31, 255]
                } else if ellipse(55., 102., 36., 27.) || ellipse(105., 102., 36., 27.) {
                    if ellipse(80., 83., 64., 47.) {
                        [255, 237, 196, 255]
                    } else {
                        [0, 0, 0, 0]
                    }
                } else if ellipse(80., 83., 64., 47.) || left_ear || right_ear {
                    [224, 104, 44, 255]
                } else {
                    [0, 0, 0, 0]
                };
                Rgba(color)
            });
            img.save_with_format(&path, ImageFormat::WebP).unwrap();
            Self { root, path }
        }
        pub(crate) fn message(
            &self,
            id: i64,
            saving: bool,
            downloaded: bool,
            format: &str,
        ) -> Message {
            let file = fs::metadata(&self.path).unwrap().len();
            let raw = serde_json::json!({"@type":"message","can_be_saved":saving,"self_destruct_in":0.0,"ephemeral_message_id":0,
                "content":{"@type":"messageSticker","is_premium":false,"sticker":{"@type":"sticker",
                "id":"21","set_id":"9","width":160,"height":144,"emoji":"🦊",
                "format":{"@type":format},"full_type":{"@type":"stickerFullTypeRegular","premium_animation":null},
                "thumbnail":null,"sticker":{"@type":"file","id":62,"size":file,
                "local":{"@type":"localFile","can_be_downloaded":!downloaded,"is_downloading_completed":downloaded},"remote":{"@type":"remoteFile"}}}}});
            let media = telegram_core::media::MediaAttachment::from_message(&raw).unwrap();
            Message {
                id,
                chat_id: 11,
                timestamp: 1_800_000_000,
                sender: "Reviewer".into(),
                text: "Sticker".into(),
                outgoing: false,
                is_text: false,
                formatting: Default::default(),
                reply_to_id: None,
                contact_card: None,
                channel_post: false,
                comment_count: None,
                media: Some(media),
                album: None,
                static_location: None,
                local_media: if downloaded && saving {
                    LocalMedia::verified_test_download(&self.root, &self.path, 62)
                } else {
                    None
                },
                reactions: None,
                poll: None,
                bot_keyboard: None,
            }
        }
        pub(crate) fn invalidate(&self) {
            fs::write(&self.path, b"not a WebP").unwrap();
        }
    }
    impl Drop for StickerFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    pub(crate) struct Fixture {
        root: PathBuf,
        path: PathBuf,
    }
    impl Fixture {
        pub(crate) fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "sedge-photo-fixture-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let path = root.join("actual-downloaded-photo.png");
            let frame = image::RgbaImage::from_fn(300, 180, |x, _| {
                Rgba(if x < 100 {
                    [225, 35, 13, 255]
                } else if x < 200 {
                    [22, 178, 73, 255]
                } else {
                    [20, 40, 240, 255]
                })
            });
            frame.save(&path).unwrap();
            Self { root, path }
        }
        pub(crate) fn message(&self, id: i64, saving: bool, spoiler: bool) -> Message {
            let file = fs::metadata(&self.path).unwrap().len();
            let raw = format!(
                r#"{{"@type":"message","can_be_saved":{saving},"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{{"@type":"messagePhoto","is_secret":false,"has_spoiler":{spoiler},"caption":{{"@type":"formattedText","text":"Offline photo fixture","entities":[]}},"photo":{{"@type":"photo","sizes":[{{"@type":"photoSize","width":300,"height":180,"photo":{{"@type":"file","id":61,"size":{file},"local":{{"@type":"localFile","is_downloading_completed":true}},"remote":{{"@type":"remoteFile"}}}}}}]}}}}}}"#
            );
            let media =
                telegram_core::media::MediaAttachment::from_message(&raw.parse().unwrap()).unwrap();
            Message {
                id,
                chat_id: 11,
                timestamp: 1_800_000_000,
                sender: "Reviewer".into(),
                text: "Photo".into(),
                outgoing: false,
                is_text: false,
                formatting: Default::default(),
                reply_to_id: None,
                contact_card: None,
                channel_post: false,
                comment_count: None,
                media: Some(media),
                album: None,
                static_location: None,
                local_media: LocalMedia::verified_test_download(&self.root, &self.path, 61),
                reactions: None,
                poll: None,
                bot_keyboard: None,
            }
        }
        pub(crate) fn jpeg_selection(&self) -> PathBuf {
            let path = self.root.join("selected.jpg");
            let frame = image::RgbImage::from_fn(260, 160, |x, _| {
                image::Rgb(if x < 87 {
                    [225, 35, 13]
                } else if x < 174 {
                    [22, 178, 73]
                } else {
                    [20, 40, 240]
                })
            });
            frame
                .save_with_format(&path, image::ImageFormat::Jpeg)
                .unwrap();
            path
        }
        pub(crate) fn non_jpeg_selection(&self) -> PathBuf {
            self.path.clone()
        }
        pub(crate) fn invalidate(&self) {
            fs::remove_file(&self.path).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
