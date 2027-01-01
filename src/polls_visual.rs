//! Real GPUI renderer fixture of inline poll voting and disclosed quiz results.
//! Entirely local events and data; no Telegram account or worker.
use super::{Desktop, chat, poll_fixture};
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
use telegram_core::{AuthStage, Event, PollOption};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_polls_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, results) in [
        ("poll-vote-desktop-light-fixture", 1000, 720, false, false),
        ("poll-quiz-compact-dark-fixture", 460, 620, true, true),
    ] {
        let mut app = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(crate::attachments::SedgeAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        app.update(gpui_kit::init);
        app.update(crate::theme::init);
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
                c.last_message = "Poll".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = poll_fixture(!results, 1);
                m.timestamp = 1_798_688_000;
                m.outgoing = false;
                m.sender = "Reviewer".into();
                let p = m.poll.as_mut().unwrap();
                if results {
                    p.question = "Which layout makes the conversation easiest to read?".into();
                    p.is_quiz = true;
                    p.is_closed = true;
                    p.can_vote = false;
                    p.can_see_results = true;
                    p.total_voter_count = Some(10);
                    p.options = vec![
                        PollOption {
                            id: "one".into(),
                            text: "One clear focal point".into(),
                            is_chosen: Some(true),
                            voter_count: Some(6),
                            vote_percentage: Some(60),
                            is_correct: Some(true),
                        },
                        PollOption {
                            id: "two".into(),
                            text: "A toolbar on every message".into(),
                            is_chosen: Some(false),
                            voter_count: Some(3),
                            vote_percentage: Some(30),
                            is_correct: Some(false),
                        },
                        PollOption {
                            id: "three".into(),
                            text: "Competing primary actions".into(),
                            is_chosen: Some(false),
                            voter_count: Some(1),
                            vote_percentage: Some(10),
                            is_correct: Some(false),
                        },
                    ];
                    p.explanation = Some("One clear action keeps the content in focus.".into());
                } else {
                    p.question = "When can we meet for the design review?".into();
                    p.options = vec![
                        PollOption {
                            id: "morning".into(),
                            text: "Tuesday morning".into(),
                            is_chosen: Some(false),
                            voter_count: None,
                            vote_percentage: None,
                            is_correct: None,
                        },
                        PollOption {
                            id: "evening".into(),
                            text: "Wednesday afternoon".into(),
                            is_chosen: Some(false),
                            voter_count: None,
                            vote_percentage: None,
                            is_correct: None,
                        },
                        PollOption {
                            id: "friday".into(),
                            text: "Friday evening".into(),
                            is_chosen: Some(false),
                            voter_count: None,
                            vote_percentage: None,
                            is_correct: None,
                        },
                    ];
                    p.total_voter_count = Some(3);
                }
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
                if !results {
                    let t = Target {
                        chat: 11,
                        message: 1,
                    };
                    ui.select_poll_visual_fixture(t, "morning", w, cx);
                    ui.select_poll_visual_fixture(t, "friday", w, cx);
                }
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("poll-question", 1u64)).visible());
            if results {
                assert!(w.find("poll-result-1-one").visible());
                assert!(w.find(("poll-explanation", 1u64)).visible());
                assert!(w.try_find(("poll-vote", 1u64)).is_none());
            } else {
                assert!(w.find("poll-option-1-morning").visible());
                assert!(w.find(("poll-vote", 1u64)).visible());
            }
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(telegram_core::Command::OpenChat(11))
        ));
        assert!(rx.try_recv().is_err());
        let frame = app
            .capture_screenshot(handle)
            .expect("Native fixture frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save fixture");
    }
}
