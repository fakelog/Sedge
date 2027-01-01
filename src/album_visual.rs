use super::{
    Desktop,
    album_ui_tests::{Photos, album_chat},
    message,
};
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
};
use telegram_core::{AuthStage, Command, Event};

#[test]
#[ignore = "Requires actual GPUI offscreen Vulkan renderer, SEDGE_VISUAL_DIR"]
fn render_album_review_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let photos = Photos::new();
    for (name, width, height, dark) in [
        ("album-desktop-light-fixture", 1000, 720, false),
        ("album-compact-dark-fixture", 460, 620, true),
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
                let mut c = album_chat(11, true);
                c.title = "Design review".into();
                c.last_message = "Could you share the three images?".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.timestamp = 1_798_688_000;
                m.outgoing = false;
                m.sender = "Reviewer".into();
                m.text = "Could you share the three images?".into();
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![m],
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
            view.update(cx, |ui, cx| {
                ui.review_album_fixture(11, photos.paths.clone(), w, cx)
                    .unwrap();
                ui.album_caption_fixture(11).unwrap().update(cx, |s, cx| {
                    s.set_value("A few color studies from today.", w, cx)
                });
            });
            w.render_frame(cx);
            assert!(w.find("album-status").visible());
            assert!(w.find(("album-item-status", 0u64)).visible());
            assert!(w.find("review-album").visible());
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(rx.try_recv().is_err(), "visual fixture sends nothing");
        app.capture_screenshot(handle)
            .expect("actual native offscreen fixture")
            .save(out.join(format!("{name}.png")))
            .unwrap();
    }
}
