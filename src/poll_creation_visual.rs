//! Real GPUI/Kit offscreen form proof, with synthetic local rights and no worker.
use super::{Desktop, message, poll_creation_chat, poll_creation_ready};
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
#[ignore = "Requires an actual offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_poll_creation_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, anonymous_only, quiz) in [
        (
            "poll-create-desktop-light-fixture",
            1000,
            720,
            false,
            false,
            false,
        ),
        (
            "poll-create-compact-dark-fixture",
            460,
            620,
            true,
            true,
            false,
        ),
        (
            "quiz-create-desktop-light-fixture",
            1000,
            800,
            false,
            false,
            true,
        ),
        (
            "quiz-create-compact-dark-fixture",
            460,
            660,
            true,
            true,
            true,
        ),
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
            panic!("No native fixture window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = poll_creation_chat(true, Some(true));
                c.title = if anonymous_only {
                    "Studio announcements"
                } else {
                    "Design review"
                }
                .into();
                c.last_message = "Let's decide on a meeting time.".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.timestamp = 1_798_688_000;
                m.outgoing = false;
                m.sender = "Reviewer".into();
                m.text = "Let's decide on a meeting time.".into();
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
            view.update(cx, |v, cx| v.start_poll_creation(11, w, cx));
            w.render_frame(cx);
            view.update(cx, |v, cx| {
                v.receive(poll_creation_ready(1, 42, 10, anonymous_only), w, cx);
                if quiz {
                    v.quiz_mode_fixture(w, cx);
                    v.quiz_correct_fixture(1, w, cx);
                    v.quiz_correct_fixture(2, w, cx);
                    v.quiz_explanation_fixture().unwrap().update(cx, |s, cx| {
                        s.set_value("Both keep the main task clear.", w, cx)
                    });
                }
                for (id, text) in if quiz {
                    [
                        (0, "What keeps a design focused?"),
                        (1, "One clear primary action"),
                        (2, "Group related controls"),
                    ]
                } else {
                    [
                        (0, "When can we meet?"),
                        (1, "Tuesday morning"),
                        (2, "Thursday afternoon"),
                    ]
                } {
                    v.poll_creation_input(id)
                        .unwrap()
                        .update(cx, |s, cx| s.set_value(text, w, cx));
                }
            });
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("poll-create-question").visible());
            assert!(w.find(("poll-create-option", 1u64)).visible());
            assert!(w.find("poll-create-submit").visible());
            assert_eq!(w.try_find("quiz-explanation").is_some(), quiz);
            assert_eq!(w.try_find(("quiz-correct", 1u64)).is_some(), quiz);
            assert_eq!(w.try_find("poll-anonymous").is_some(), !anonymous_only);
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::RequestPollCreation {
                chat_id: 11,
                generation: 1
            })
        ));
        assert!(rx.try_recv().is_err(), "fixture never creates a poll");
        let frame = app
            .capture_screenshot(handle)
            .expect("Native form fixture frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save poll form fixture");
    }
}
