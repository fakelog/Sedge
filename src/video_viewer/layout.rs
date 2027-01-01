//! Keep the dialog stable across decoding and never magnify decoded samples.
#[derive(Clone, Copy)]
pub(super) struct Preview {
    pub(super) dialog_width: f32,
    max_width: f32,
    max_height: f32,
}
impl Preview {
    pub(super) fn for_window(
        viewport: (f32, f32),
        rem: f32,
        hint: Option<(u32, u32)>,
        note: bool,
    ) -> Self {
        // Metadata here is a layout hint, never a decoder or access proof.
        let available = (viewport.0 - 2. * rem).max(1.);
        let inset = 2. * rem + 4.; // dialog padding and border
        let cap = if note { 340. } else { 820. };
        let max_width = (available - inset).max(1.).min(cap);
        let max_height = (viewport.1 - if note { 17.5 } else { 16.25 } * rem)
            .max(1.)
            .min(if note { 340. } else { 600. });
        let sizing = Self {
            dialog_width: available,
            max_width,
            max_height,
        };
        let natural_width = hint
            .filter(|(w, h)| *w != 0 && *h != 0)
            .map(|(w, h)| sizing.frame(w, h).0 + inset)
            .unwrap_or(28. * rem);
        let dialog_width = natural_width.max(20. * rem).min(available);
        Self {
            dialog_width,
            max_width: max_width.min((dialog_width - inset).max(1.)),
            max_height,
        }
    }
    pub(super) fn frame(self, width: u32, height: u32) -> (f32, f32) {
        let (w, h) = (width as f32, height as f32);
        let scale = (self.max_width / w).min(self.max_height / h).min(1.);
        (w * scale, h * scale)
    }
}
/// Audio/video seeks use microseconds; the last seekable instant is before EOF.
pub(super) fn seek_target(position: u64, duration: u64, delta: i64) -> Option<u64> {
    if duration == 0 || position > duration || delta == 0 {
        return None;
    }
    let step = delta.unsigned_abs().saturating_mul(1_000_000);
    if delta < 0 {
        let target = position.saturating_sub(step);
        (target < position).then_some(target)
    } else {
        let target = position.saturating_add(step).min(duration - 1);
        (target > position).then_some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_media_uses_control_width_without_enlarging_or_reopening() {
        let s = Preview::for_window((1200., 800.), 16., Some((64, 36)), false);
        assert_eq!(s.dialog_width, 320.);
        assert_eq!(s.frame(64, 36), (64., 36.));
        assert!(s.frame(1920, 1080).0 <= s.dialog_width - 36.);
        let note = Preview::for_window((1200., 800.), 16., Some((320, 320)), true);
        assert_eq!(note.frame(320, 320), (320., 320.));
        assert!(note.dialog_width < 460.);
    }
    #[test]
    fn compact_and_portrait_media_fit_both_axes_without_distortion() {
        let s = Preview::for_window((360., 600.), 16., Some((1920, 1080)), false);
        let (w, h) = s.frame(1920, 1080);
        assert!(s.dialog_width <= 328. && w <= 292. && h <= 340.);
        assert!((w / h - 1920. / 1080_f32).abs() < 0.001);
        let s = Preview::for_window((1280., 720.), 16., Some((720, 1280)), false);
        assert_eq!(s.frame(720, 1280).1, 460.);
        assert_eq!(s.dialog_width, 320.);
        let fallback = Preview::for_window((1024., 720.), 20., None, false);
        assert_eq!(fallback.dialog_width, 560.);
        let narrow = Preview::for_window((200., 240.), 20., None, false);
        assert!(narrow.dialog_width <= 160.);
    }
    #[test]
    fn directional_seek_never_rewinds_on_forward_at_end_or_submits_a_no_op() {
        assert_eq!(seek_target(0, 1_000_000, -10), None);
        assert_eq!(seek_target(0, 1_000_000, 10), Some(999_999));
        assert_eq!(seek_target(999_999, 1_000_000, 10), None);
        assert_eq!(seek_target(1_000_000, 1_000_000, 10), None);
        assert_eq!(seek_target(1_000_000, 1_000_000, -10), Some(0));
        assert_eq!(seek_target(0, 0, 10), None);
        assert_eq!(seek_target(7, 10, 0), None);
    }
}
