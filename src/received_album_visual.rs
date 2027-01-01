//! Actual offscreen GPUI render of the received album's compact native rows.
//! All JPEGs are synthetic; no content is opened automatically.
use super::{
    Desktop, chat,
    received_album_ui_tests::{AlbumFixture, IDS},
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
fn render_received_album_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let f = AlbumFixture::new();
    for (name, width, height, dark) in [
        (
            "received-photo-album-desktop-light-fixture",
            1000,
            720,
            false,
        ),
        ("received-photo-album-compact-dark-fixture", 460, 620, true),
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
                let mut c = chat(11, true);
                c.title = "Design review".into();
                c.last_message = "Photo album".into();
                c.forum_available = Some(false);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![
                            f.row(0, false, true, false),
                            f.row(1, true, true, false),
                            f.row(2, false, true, false),
                        ],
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
            assert_eq!(
                w.find(("received-album", IDS[0] as u64)).value().unwrap(),
                "Photo album · 3 loaded photos"
            );
            assert!(w.find(("view-photo", IDS[1] as u64)).visible());
            assert!(w.find(("media-action", IDS[2] as u64)).visible());
            assert!(!view.read(cx).photo_viewer.viewing());
            assert_eq!(view.read(cx).history.read(cx).item_count(), 3);
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(
            rx.try_recv().is_err(),
            "rendering must not fetch/open the album"
        );
        let png = app
            .capture_screenshot(handle)
            .expect("actual native fixture frame");
        assert_eq!(png.dimensions(), (width, height));
        png.save(out.join(format!("{name}.png"))).unwrap();
    }
}
