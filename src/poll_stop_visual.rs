//! Native review screenshot; actor permissions are fixtures, no actual stop.
use super::{Desktop, chat, stop_poll_fixture, stop_ready_event};
use crate::message_actions::Target;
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
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_poll_stop_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("poll-stop-desktop-light-fixture", 1000, 720, false),
        ("poll-stop-compact-dark-fixture", 460, 620, true),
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
            panic!("Native window did not open")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Design review".into();
                c.last_message = "Quiz".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = stop_poll_fixture(1);
                m.timestamp = 1_798_688_000;
                let p = m.poll.as_mut().unwrap();
                p.question = "What makes a design easier to use?".into();
                p.options[0].text = "A clear primary action".into();
                p.options[1].text = "More competing controls".into();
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
                ui.open_message_actions(
                    Target {
                        chat: 11,
                        message: 1,
                    },
                    w,
                    cx,
                );
                ui.receive(
                    Event::MessageActions {
                        chat_id: 11,
                        message_id: 1,
                        can_reply: false,
                        can_edit: false,
                        can_forward: false,
                        can_react: false,
                        can_comments: false,
                        can_read_date: false,
                        delete_self: false,
                        delete_all: false,
                    },
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            view.update(cx, |ui, cx| {
                ui.request_poll_stop(
                    Target {
                        chat: 11,
                        message: 1,
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            view.update(cx, |ui, cx| {
                ui.receive(stop_ready_event(1, 1, Ok(42)), w, cx)
            });
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("stop-poll-question").value(),
                Some("What makes a design easier to use?")
            );
            assert!(w.find("confirm-stop-poll").visible());
            assert!(w.try_find(("poll-explanation", 1u64)).is_none());
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::SelectMessage {
                chat_id: 11,
                message_id: 1
            })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::RequestPollStop {
                revision: 1,
                generation: 1,
                ..
            })
        ));
        assert!(
            rx.try_recv().is_err(),
            "native fixture never confirms a destructive action"
        );
        let frame = app
            .capture_screenshot(handle)
            .expect("Native fixture frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save fixture");
    }
}
