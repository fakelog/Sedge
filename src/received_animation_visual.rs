//! Actual FFmpeg frame + GPUI Mesa render, original silent synthetic clip.
use super::{Desktop, chat};
use crate::video_viewer::fixtures::Fixture;
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, size,
    test::TestWindowExt as _,
};
use std::{
    future::Future as _,
    path::PathBuf,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
use telegram_core::{
    AuthStage, Command, Event,
    video::{self, Phase},
};
#[test]
#[ignore = "Requires actual native-video FFmpeg and offscreen GPUI Mesa; original silent synthetic bars only"]
fn render_received_animation_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = Fixture::new();
    let id = 1i64 << 20;
    for (name, width, height, dark) in [
        ("desktop-light", 1000, 720, false),
        ("compact-dark", 460, 620, true),
    ] {
        let mut app = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(crate::attachments::SedgeAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        app.update(gpui_kit::init);
        app.update(crate::theme::init);
        app.update(crate::navigation::init);
        app.update(crate::reactions::init);
        app.update(|cx| {
            cx.set_reduce_motion(true);
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                None,
                cx,
            );
        });
        let open = app.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(width as f32), px(height as f32)),
                    })),
                    show: false,
                    focus: false,
                    ..Default::default()
                },
                cx,
                |w, cx| cx.new(|cx| Desktop::new(w, cx)),
            )
        });
        app.run_until_parked();
        let mut open = std::pin::pin!(open);
        let Poll::Ready(Ok((handle, view))) =
            open.as_mut().poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("native fixture window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![fixture.animation_message(
                            id,
                            true,
                            true,
                            "video/mp4",
                            false,
                        )],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                );
                ui.receive(
                    Event::HistorySettled {
                        chat_id: 11,
                        from_message_id: 0,
                    },
                    w,
                    cx,
                );
            });
            w.activate_window();
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("view-animation", id as u64)).visible());
            assert!(!view.read(cx).video_viewer.active());
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(rx.try_recv().is_err());
        let row = app
            .capture_screenshot(handle)
            .expect("native animation message row");
        assert_eq!(row.dimensions(), (width, height));
        row.save(out.join(format!("received-animation-{name}-row.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click(("view-animation", id as u64), cx)
        })
        .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            app.advance_clock(Duration::from_millis(50));
            app.run_until_parked();
            if app
                .update_window(handle, |_, _, cx| view.read(cx).video_viewer.ready())
                .unwrap()
            {
                break;
            }
            assert!(
                Instant::now() < until,
                "real silent animation first frame not ready"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        app.advance_clock(Duration::from_millis(350));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            let s = view.read(cx).video_viewer.state().unwrap();
            assert_eq!(
                (s.phase, s.position_us, s.metadata.audio_frames),
                (Phase::Paused, 0, None)
            );
            w.render_frame(cx);
            assert!(w.find("decoded-video").visible());
            assert!(w.find("video-play").visible());
            assert!(w.find("video-stop").visible());
        })
        .unwrap();
        let frame = app
            .capture_screenshot(handle)
            .expect("native decoded animation frame");
        assert_eq!(frame.dimensions(), (width, height));
        for target in [[255i16, 0, 0], [0, 255, 0], [0, 0, 255]] {
            assert!(
                frame
                    .pixels()
                    .filter(|p| target
                        .iter()
                        .zip(p.0)
                        .take(3)
                        .all(|(a, b)| (*a - i16::from(b)).abs() < 45))
                    .count()
                    > 500,
                "real decoded color band absent"
            );
        }
        frame
            .save(out.join(format!("received-animation-{name}-paused.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| w.click("video-stop", cx))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !video::ready_to_open() {
            app.advance_clock(Duration::from_millis(50));
            app.run_until_parked();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(rx.try_recv().is_err());
    }
}
