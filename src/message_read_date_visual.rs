//! Mesa renderer proof from isolated outgoing-message/read-date fixtures.
use super::{
    Desktop,
    message_read_date_ui_tests::{self as fixture, DATE, MID},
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
use telegram_core::{
    AuthStage, Command, Event,
    message_read_date::{Command as C, Result as R},
};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_message_read_date_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("message-read-date-desktop-light-fixture", 1000, 720, false),
        ("message-read-date-compact-dark-fixture", 460, 620, true),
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
            panic!("Native window not ready")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = super::chat(11, true);
                c.title = "Ari".into();
                c.can_block_user = true;
                c.forum_available = Some(false);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                fixture::source(ui, w, cx, true, true);
            })
        })
        .unwrap();
        let _ = rx.try_recv();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click(("actions", MID as u64), cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::SelectMessage {
                chat_id: 11,
                message_id: MID
            })
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(fixture::grants(true), w, cx));
            w.render_frame(cx);
            assert!(w.find("message-read-date").visible());
            if dark {
                w.click("message-read-date", cx);
            }
        })
        .unwrap();
        if dark {
            let Ok(Command::MessageReadDate(C::Lookup { generation, .. })) = rx.try_recv() else {
                panic!("native read time button")
            };
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| {
                    ui.receive(fixture::result(generation, R::Read(DATE + 50)), w, cx)
                })
            })
            .unwrap();
        }
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(
                w.find(if dark {
                    "message-read-date-result"
                } else {
                    "message-read-date"
                })
                .visible()
            );
        })
        .unwrap();
        let frame = app
            .capture_screenshot(handle)
            .expect("Native fixture frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("save fixture");
    }
}
