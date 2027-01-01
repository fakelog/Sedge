//! Offscreen proof of the contextual native quote selection and independent reply.
use super::{
    Desktop,
    quote_ui_tests::{self as fixture, MID},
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
use telegram_core::{AuthStage, Command, Event, quote::Command as C};

#[test]
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_selected_quote_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("selected-quote-desktop-light-fixture", 1000, 720, false),
        ("selected-quote-compact-dark-fixture", 460, 620, true),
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
                    show: true,
                    focus: true,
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
            panic!("No actual offscreen native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = super::chat(11, true);
                c.can_send_with_options = Some(true);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.open_chat(11, w, cx);
                fixture::seed(ui, w, cx);
            });
            w.activate_window();
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            assert!(w.is_window_active() && w.visibility().is_visible());
            w.render_frame(cx);
            w.click(("actions", MID as u64), cx);
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::SelectMessage {
                message_id: MID,
                ..
            })
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(fixture::grants(), w, cx));
            w.render_frame(cx);
            w.click("quote-action", cx);
        })
        .unwrap();
        let Ok(Command::Quote(C::Open { target: k, permit })) = rx.try_recv() else {
            panic!("quote owner")
        };
        assert!(permit.active());
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(fixture::ready(k), w, cx));
            w.render_frame(cx);
            let (source, reply) = view.read(cx).quote_editors().expect("native quote editors");
            source.update(cx, |s, cx| s.set_selected_range(8..11, cx));
            reply.update(cx, |s, cx| {
                s.set_value("Let's use the second occurrence.", w, cx)
            });
            w.render_frame(cx);
            w.click("review-quote", cx);
            w.render_frame(cx);
            assert!(w.find("send-quote").visible());
            assert_eq!(
                view.read(cx).conversation.draft(11),
                "Separate ordinary draft"
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err(), "Review is not approval to send.");
        let frame = app
            .capture_screenshot(handle)
            .expect("Native quote approval fixture");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save fixture");
    }
}
