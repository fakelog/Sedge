//! Native UI fixtures: no actual Telegram account, download or receipt.
use super::{Desktop, active};
use crate::{attachments::MediaTarget, video_viewer::fixtures::Fixture};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::WindowExt as _, test::TestWindowExt as _,
};
use telegram_core::{Event, Message};
const ID: i64 = 1 << 20;
const TARGET: MediaTarget = MediaTarget {
    chat: 11,
    message: ID,
    file: 81,
};
fn update(app: &Entity<Desktop>, visual: &mut VisualTestContext, message: Message) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![message],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
}
#[cfg(not(feature = "native-video"))]
#[gpui_kit::test]
fn default_received_animation_explicit_unavailable_no_fake_control(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    update(
        &app,
        &mut visual,
        fixture.animation_message(ID, true, true, "video/mp4", false),
    );
    visual.update(|w, cx| {
        assert!(w.find(("animation-unavailable", ID as u64)).visible());
        assert!(w.try_find(("view-animation", ID as u64)).is_none());
        app.update(cx, |v, cx| v.view_video(TARGET, w, cx));
        assert!(!app.read(cx).video_viewer.active());
        assert!(!w.has_active_dialog(cx));
    });
    assert!(rx.try_recv().is_err());
}
#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn received_animation_exact_download_and_explicit_silent_play_revoked_by_scope(
    cx: &mut TestAppContext,
) {
    use super::await_video;
    use gpui_kit::WindowVisibility;
    use std::time::{Duration, Instant};
    use telegram_core::{
        Command,
        video::{self, Phase},
    };
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    let handle = visual.update(|w, _| {
        w.activate_window();
        w.window_handle()
    });
    cx.run_until_parked();
    // An actual unsupported native GIF MIME, spoiler and protected projection
    // must not display the animation action even with a local-file fixture.
    for (saving, mime, spoiler) in [
        (true, "image/gif", false),
        (true, "video/mp4", true),
        (false, "video/mp4", false),
    ] {
        update(
            &app,
            &mut visual,
            fixture.animation_message(ID, saving, true, mime, spoiler),
        );
        visual.update(|w, cx| {
            assert!(w.try_find(("view-animation", ID as u64)).is_none());
            app.update(cx, |v, cx| v.view_video(TARGET, w, cx));
            assert!(!app.read(cx).video_viewer.active());
        });
    }
    update(
        &app,
        &mut visual,
        fixture.animation_message(ID, true, false, "video/mp4", false),
    );
    visual.update(|w, cx| {
        assert!(w.is_window_active() && w.visibility().is_visible());
        assert!(w.try_find(("view-animation", ID as u64)).is_none());
        assert!(w.find(("media-action", ID as u64)).visible());
        assert!(rx.try_recv().is_err(), "no automatic media request");
        w.click(("media-action", ID as u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: ID,
            file_id: 81,
            generation: 1
        })
    ));
    update(
        &app,
        &mut visual,
        fixture.animation_message(ID, true, true, "video/mp4", false),
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: ID,
                    file_id: 81,
                    generation: 2,
                },
                w,
                cx,
            );
            v.view_video(TARGET, w, cx);
            assert!(!v.video_viewer.active());
        });
        w.render_frame(cx);
        assert!(w.try_find(("view-animation", ID as u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: ID,
                    file_id: 81,
                    generation: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("view-animation", ID as u64)).visible());
        assert!(!app.read(cx).video_viewer.active());
        w.click(("view-animation", ID as u64), cx);
    });
    await_video(cx, &mut visual, &app, "animation first frame", |p| {
        p.ready()
    });
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    visual.update(|w, cx| {
        let s = app.read(cx).video_viewer.state().unwrap();
        assert_eq!(
            (s.phase, s.position_us, s.metadata.audio_frames),
            (Phase::Paused, 0, None)
        );
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
        assert_eq!(w.find("video-back").disabled(), Some(true));
        let bounds = w.find("decoded-video").bounds().size;
        assert_eq!(bounds.width, gpui_kit::px(160.));
        assert_eq!(bounds.height, gpui_kit::px(90.));
        assert!(w.find("video-play").visible());
        assert!(w.find("video-stop").visible());
        assert!(w.has_active_dialog(cx));
        assert!(
            rx.try_recv().is_err(),
            "local preview has no content-open/read activity"
        );
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "animation playback", |p| {
        p.state().is_some_and(|s| {
            s.phase == Phase::Playing && s.position_us > 0 && s.metadata.audio_frames.is_none()
        })
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "animation pause", |p| {
        p.state().is_some_and(|s| s.phase == Phase::Paused)
    });
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(!app.read(cx).video_viewer.active());
        app.update(cx, |v, cx| v.view_video(TARGET, w, cx));
        assert!(
            !app.read(cx).video_viewer.active(),
            "hidden stale click cannot reopen"
        );
    });
    let wait_idle = |cx: &mut TestAppContext| {
        let until = Instant::now() + Duration::from_secs(5);
        while !video::ready_to_open() {
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_idle(cx);
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.activate_window();
        w.render_frame(cx);
        w.click(("view-animation", ID as u64), cx);
    });
    await_video(cx, &mut visual, &app, "reopened animation", |p| p.ready());
    // A same-file source change (not just a new file ID) invalidates the
    // reviewed native animation witness and closes the modal immediately.
    update(
        &app,
        &mut visual,
        fixture.animation_message(ID, true, true, "image/gif", false),
    );
    visual.update(|w, cx| {
        assert!(!app.read(cx).video_viewer.active());
        assert!(w.try_find(("view-animation", ID as u64)).is_none());
    });
    wait_idle(cx);
    let audible = Fixture::audible();
    update(
        &app,
        &mut visual,
        audible.animation_message(ID, true, true, "video/mp4", false),
    );
    visual.update(|w, cx| w.click(("view-animation", ID as u64), cx));
    await_video(cx, &mut visual, &app, "audio-track rejection", |p| {
        p.error().is_some()
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .video_viewer
                .error()
                .unwrap()
                .contains("Only silent H.264")
        );
        assert!(w.try_find("video-play").is_none());
        assert!(w.try_find("decoded-video").is_none());
        w.click("video-stop", cx);
    });
    wait_idle(cx);
    assert!(
        rx.try_recv().is_err(),
        "no network, receipts, or hidden play from the entire fixture"
    );
}
