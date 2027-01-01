//! Real Mesa renderer proof of compact bot buttons and separate review.
use super::{Desktop, bot_keyboard_ui_tests as fixture};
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
use telegram_core::{AuthStage, Command, Event, bot_keyboard::Command as C};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_bot_keyboard_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("bot-keyboard-desktop-light-fixture", 1000, 720, false),
        ("bot-review-compact-dark-fixture", 460, 620, true),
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
        let opened = app.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(width as f32), px(height as f32)),
                    })),
                    focus: true,
                    show: true,
                    ..Default::default()
                },
                cx,
                |w, cx| cx.new(|cx| Desktop::new(w, cx)),
            )
        });
        app.run_until_parked();
        let mut opened = std::pin::pin!(opened);
        let Poll::Ready(Ok((handle, view))) = opened
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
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
                c.title = "Fixture Bot".into();
                c.forum_available = Some(false);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                fixture::source(ui, w, cx, 1);
            })
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.run_until_parked();
        app.update_window(handle, |_, w, _| w.activate_window())
            .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            assert!(
                w.is_window_active() && w.visibility().is_visible(),
                "actual native bot fixture foreground"
            );
            w.render_frame(cx);
            assert!(w.find(fixture::BUTTON).visible());
            assert_eq!(w.find(fixture::OTHER).disabled(), Some(true));
            if dark {
                w.click(fixture::BUTTON, cx);
            }
        })
        .unwrap();
        if dark {
            let Ok(Command::BotKeyboard(C::Review {
                target, generation, ..
            })) = rx.try_recv()
            else {
                panic!("explicit bot review")
            };
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| {
                    ui.receive(fixture::ready(target, generation), w, cx)
                })
            })
            .unwrap();
        }
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(
                w.find(if dark {
                    "confirm-bot-action"
                } else {
                    fixture::BUTTON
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
