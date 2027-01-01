//! Real GPUI renderer fixtures of verified comments, without a Telegram account.
use super::{Desktop, channel_post_fixture, chat, comment_grants, comment_message};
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
use telegram_core::{
    AuthStage, Event,
    forum::ConversationKey,
    thread::{ThreadEvent, ThreadSource},
};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_comments_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, writable) in [
        ("comments-desktop-light-fixture", 1000, 720, false, false),
        ("comments-compact-dark-fixture", 460, 620, true, false),
        (
            "comment-compose-desktop-light-fixture",
            1000,
            720,
            false,
            true,
        ),
        ("comment-compose-compact-dark-fixture", 460, 620, true, true),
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
            panic!("native window did not open");
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, _rx) = async_channel::bounded(32);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, false);
                c.title = "Design notebook".into();
                ui.receive(Event::Chats(vec![c, chat(22, true)]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![channel_post_fixture(11, 1, Some(2))],
                        replace: true,
                        has_more: false,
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
                ui.receive(comment_grants(11, 1, true), w, cx);
                ui.open_comments(
                    Target {
                        chat: 11,
                        message: 1,
                    },
                    w,
                    cx,
                );
                let mut root = comment_message(
                    77,
                    700,
                    "The next release prioritizes accessibility and readable layouts.",
                );
                root.sender = "Design notebook".into();
                root.timestamp = 1_798_688_000;
                let mut one = comment_message(
                    77,
                    810,
                    "The restrained toolbar makes the conversation easier to follow.",
                );
                one.sender = "Ada".into();
                one.timestamp = 1_798_688_080;
                one.reply_to_id = Some(700);
                let mut two = comment_message(
                    77,
                    820,
                    "Let's keep the primary action clear in compact windows too.",
                );
                two.sender = "Mika".into();
                two.timestamp = 1_798_688_160;
                two.reply_to_id = Some(810);
                ui.receive(
                    Event::Thread(ThreadEvent::History {
                        source: ThreadSource {
                            chat_id: 11,
                            message_id: 1,
                        },
                        key: ConversationKey::thread(77, 700),
                        generation: 1,
                        discussion_title: "Design notebook discussion".into(),
                        comment_count: Some(2),
                        roots: vec![root],
                        messages: vec![one, two],
                        next_from: None,
                        loading: false,
                        failed_from: None,
                    }),
                    w,
                    cx,
                );
                if writable {
                    let source = ThreadSource {
                        chat_id: 11,
                        message_id: 1,
                    };
                    let key = ConversationKey::thread(77, 700);
                    ui.receive(
                        Event::Thread(ThreadEvent::WriteAccess {
                            source,
                            key,
                            generation: 1,
                            allowed: true,
                        }),
                        w,
                        cx,
                    );
                    let target = crate::thread_view::CommentDraftKey { source, key };
                    ui.thread_view
                        .editor(target, 1)
                        .unwrap()
                        .update(cx, |s, cx| {
                            s.set_value("That keeps the discussion easy to follow.", w, cx)
                        });
                }
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("thread-pane").visible());
            if !writable {
                assert!(w.find(("thread-body", 700u64)).visible());
                assert!(w.find(("discussion-root-label", 700u64)).visible());
            }
            assert!(w.find(("thread-body", 820u64)).visible());
            assert!(w.find("thread-refresh").visible());
            assert!(w.try_find("send-message").is_none());
            assert!(w.try_find("send-topic-message").is_none());
            if writable {
                assert!(w.find("send-comment").visible());
                assert_ne!(w.find("send-comment").disabled(), Some(true));
            } else {
                assert!(w.try_find("send-comment").is_none());
            }
            assert!(w.try_find(("actions", 820u64)).is_none());
        })
        .unwrap();
        let image = app
            .capture_screenshot(handle)
            .expect("real platform renderer");
        assert_eq!(image.dimensions(), (width, height));
        assert!(
            image
                .pixels()
                .filter(|p| *p != image.get_pixel(0, 0))
                .count()
                > 1000
        );
        image.save(out.join(format!("{name}.png"))).unwrap();
    }
}
