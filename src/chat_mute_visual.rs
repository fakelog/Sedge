//! Actual native offscreen controls; synthetic notification choices only.
use super::{Desktop, chat, chat_mute_ui_tests::actions};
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
use telegram_core::{AuthStage, ChatList, Command, Event};
#[test]
#[ignore = "Requires CPU Mesa offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_timed_chat_mute_offscreen() {
    let out =
        PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("existing absolute output"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large) in [
        ("chat-mute-wide-light", 1000, 720, false, false),
        ("chat-mute-compact-dark-large", 460, 620, true, true),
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
            if large {
                crate::theme::InterfaceScale::Large.apply(cx);
            }
        });
        let opened = app.update(|cx| {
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
        let mut opened = std::pin::pin!(opened);
        let Poll::Ready(Ok((handle, view))) = opened
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("native window");
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut person = chat(11, true);
                person.title = "Design planning".into();
                ui.receive(Event::Chats(vec![person]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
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
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("chat-actions", cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation,
        }) = rx.try_recv()
        else {
            panic!("actions");
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::ChatOrganization {
                        chat_id: 11,
                        list: ChatList::Main,
                        generation,
                        actions: actions(),
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("choose-mute-duration").visible());
            let b = w.find("choose-mute-duration").bounds();
            assert!(b.origin.y + b.size.height <= px(height as f32));
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("contextual mute");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-menu.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click("choose-mute-duration", cx);
            w.render_frame(cx);
            w.click("mute-for-eight-hours", cx);
            w.render_frame(cx);
            let b = w.find("confirm-mute-duration").bounds();
            assert!(
                w.find("confirm-mute-duration").visible()
                    && b.origin.y + b.size.height <= px(height as f32)
                    && b.origin.x + b.size.width <= px(width as f32)
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err(), "selection is not a mutation");
        let frame = app.capture_screenshot(handle).expect("duration choice");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-review.png"))).unwrap();
    }
}
