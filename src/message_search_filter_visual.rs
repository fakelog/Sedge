use super::{Desktop, chat, message_search_filter_ui_tests as fixture};
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use std::{
    future::Future as _,
    path::PathBuf,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use telegram_core::{AuthStage, Command, Event};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_chat_media_filter_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, label) in [
        (
            "chat-media-filter-desktop-light",
            1000,
            720,
            false,
            "Photos",
        ),
        ("chat-media-filter-compact-dark", 460, 620, true, "Files"),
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
                    focus: false,
                    show: false,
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
            panic!("Native window unavailable")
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
            })
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("find-messages", cx);
            w.render_frame(cx);
            fixture::choose(w, cx, label);
            assert!(
                w.find_by_label(format!("Media type: {label}").as_str())
                    .visible()
            );
            assert!(w.find("submit-search").visible());
            assert_ne!(w.find("submit-search").disabled(), Some(true));
        })
        .unwrap();
        app.run_until_parked();
        assert!(
            rx.try_recv().is_err(),
            "filter browsing is not a native query until submission"
        );
        let frame = app
            .capture_screenshot(handle)
            .expect("Native fixture frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
