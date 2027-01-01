//! Actual native frame paint for a received video-note witness. A detached
//! geometry probe alone could paint even when image upload failed; this canvas
//! is the image element and only a successful native sprite insertion qualifies.
use crate::desktop::Desktop;
use gpui_kit::*;
use std::sync::Arc;
use telegram_core::video_content::FrameWitness;

pub(crate) fn painted_note_image(
    owner: WeakEntity<Desktop>,
    token: u64,
    witness: FrameWitness,
    image: Arc<RenderImage>,
    dimensions: Size<Pixels>,
    focus: FocusHandle,
) -> AnyElement {
    canvas(
        |bounds, _, _| bounds,
        move |_, bounds, w, cx| {
            let viewport = Bounds {
                origin: point(px(0.), px(0.)),
                size: w.viewport_size(),
            };
            // The rounded note is scaled by the viewer into a square. Require
            // its whole image area in the real native ancestor clip and
            // viewport. A tiny clipped sprite/virtual overdraw is not viewing.
            let entire = bounds.size.width >= px(64.)
                && bounds.size.height >= px(64.)
                && bounds.size.width == bounds.size.height
                && bounds.intersect(&w.content_mask().bounds) == bounds
                && bounds.intersect(&viewport) == bounds;
            let displayed = w
                .paint_image(
                    bounds,
                    bounds,
                    Corners::from(bounds.size.width / 2.),
                    image,
                    0,
                    false,
                )
                .is_ok();
            if displayed
                && entire
                && w.is_window_active()
                && w.visibility().is_visible()
                && focus.contains_focused(w, cx)
            {
                // The modal's owner rechecks the exact installed witness,
                // source, current frame, session, and focus after this paint.
                // A revoked/hidden or changed frame cannot issue native work.
                w.defer(cx, move |w, cx| {
                    let _ = owner.update(cx, |v, cx| v.present_note_frame(token, witness, w, cx));
                });
            }
        },
    )
    .w(dimensions.width)
    .h(dimensions.height)
    .into_any_element()
}
