//! Actual native GPUI/Mesa frame of the compact received-note card and
//! independently verified circular H.264 picture. Synthetic media only.
use super::{Desktop, chat, video_note_ui_tests::NOTE_ID};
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
#[ignore = "Requires actual native FFmpeg and Mesa offscreen renderer, SEDGE_VISUAL_DIR"]
fn render_received_video_note_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let f = Fixture::note();
    for (appearance, width, height, dark) in [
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
            panic!("native note window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Design review".into();
                c.last_message = "Video message".into();
                c.forum_available = Some(false);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![f.note_message(NOTE_ID, true, false, true)],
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
            w.render_frame(cx);
            assert!(w.find(("view-video-note", NOTE_ID as u64)).visible());
            assert!(!view.read(cx).video_viewer.active());
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(rx.try_recv().is_err());
        let card = app
            .capture_screenshot(handle)
            .expect("actual received note card");
        assert_eq!(card.dimensions(), (width, height));
        card.save(out.join(format!("received-video-note-card-{appearance}-fixture.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click(("view-video-note", NOTE_ID as u64), cx);
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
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
                Instant::now() < deadline,
                "actual note frame did not decode"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                view.read(cx).video_viewer.state().unwrap().phase,
                Phase::Paused
            );
            assert!(w.find("decoded-video").visible());
            assert!(w.find("video-play").visible());
            assert!(w.find("video-stop").visible());
        })
        .unwrap();
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("actual round native H.264 preview");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!(
                "received-video-note-player-{appearance}-fixture.png"
            )))
            .unwrap();
        app.update_window(handle, |_, w, cx| w.click("video-stop", cx))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !video::ready_to_open() {
            app.advance_clock(Duration::from_millis(50));
            app.run_until_parked();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            rx.try_recv().is_err(),
            "native rendered paused note does not mark viewed"
        );
    }
}
