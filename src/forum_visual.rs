//! Topic directory, transcript and scoped text composer in the production GPUI renderer;
//! all data is an in-process fixture, not a Telegram account.
use super::{Desktop, chat, fixture_topic, message};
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
    AuthStage, Event, TextFormatting, TextKind, TextSpan,
    forum::{ConversationKey, ForumEvent},
};
#[test]
#[ignore = "Requires a real offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_forum_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, topic, writable) in [
        (
            "forum-topics-desktop-light-fixture",
            1000,
            720,
            false,
            false,
            false,
        ),
        (
            "forum-topic-compact-dark-fixture",
            460,
            620,
            true,
            true,
            false,
        ),
        (
            "forum-compose-desktop-light-fixture",
            1000,
            720,
            false,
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
        app.update(|cx| cx.set_reduce_motion(true));
        app.update(|cx| {
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                None,
                cx,
            )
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
        let (tx, _rx) = async_channel::bounded(32);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut forum = chat(11, true);
                forum.forum_available = Some(true);
                forum.title = "Studio discussion".into();
                ui.receive(Event::Chats(vec![forum, chat(22, true)]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.browse_topics(11, "".into(), w, cx);
                let mut rows = vec![
                    fixture_topic(11, 1, "General", false, 8),
                    fixture_topic(11, 2, "Completed review", true, 0),
                    fixture_topic(11, 3, "Design details", false, 3),
                ];
                rows[0].last_message = "Welcome to the studio".into();
                rows[1].last_message = "Feedback archived".into();
                rows[2].last_message = "Review the updated composition".into();
                rows[0].pinned = true;
                ui.receive(
                    Event::Forum(ForumEvent::Topics {
                        chat_id: 11,
                        generation: 1,
                        topics: rows,
                        next: None,
                        loading: false,
                        stale: false,
                        truncated: false,
                    }),
                    w,
                    cx,
                );
                if topic {
                    let key = ConversationKey::forum(11, 1);
                    ui.select_topic(key, w, cx);
                    if writable {
                        ui.receive(
                            Event::Forum(ForumEvent::WriteAccess {
                                key,
                                generation: 2,
                                allowed: true,
                            }),
                            w,
                            cx,
                        );
                        let t = ui.forum_view.topic.as_ref().unwrap();
                        t.editor.update(cx, |s, cx| {
                            s.set_value("A separate topic draft", w, cx);
                            s.focus(w, cx);
                        });
                    }
                    let mut one = message();
                    one.id = 100;
                    one.sender = "Ada".into();
                    one.timestamp = 1_798_688_000;
                    one.text =
                        "Review the visual hierarchy before moving to the next section.".into();
                    let mut two = one.clone();
                    two.id = 101;
                    two.timestamp += 60;
                    two.text = "Keep this detail hidden until the spoiler is ready.".into();
                    let start = two.text.find("detail").unwrap();
                    two.formatting = TextFormatting::Styled(vec![TextSpan {
                        range: start..start + "detail".len(),
                        kind: TextKind::Spoiler,
                    }]);
                    ui.receive(
                        Event::Forum(ForumEvent::History {
                            key,
                            generation: 2,
                            messages: vec![one, two],
                            has_more: false,
                            loading: false,
                            failed_from: None,
                        }),
                        w,
                        cx,
                    );
                }
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("send-message").is_none());
            assert!(w.try_find("attach-document").is_none());
            if writable {
                assert!(w.find("send-topic-message").visible());
            } else {
                assert!(w.try_find("send-topic-message").is_none());
            }
            if topic {
                assert!(w.find(("forum-body", 100u64)).visible());
                assert_eq!(
                    w.find(("forum-body", 101u64)).value(),
                    Some("Keep this [Spoiler] hidden until the spoiler is ready.")
                );
            } else {
                assert!(w.find(("forum-topic", 1u64)).visible());
                assert!(w.find(("forum-topic", 2u64)).visible());
            }
        })
        .unwrap();
        let frame = app
            .capture_screenshot(handle)
            .expect("real platform renderer");
        assert_eq!(frame.dimensions(), (width, height));
        assert!(
            frame
                .pixels()
                .filter(|p| *p != frame.get_pixel(0, 0))
                .count()
                > 1000
        );
        frame
            .save(out.join(format!("{name}.png")))
            .expect("save frame");
    }
}
