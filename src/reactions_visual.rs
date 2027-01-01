//! Local fixture renders of the real Sedge reaction controls, no account or network.
use super::{Desktop, chat, message};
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
use telegram_core::{AuthStage, EmojiReaction, Event, ReactionChoice, ReactionOperation};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_reactions_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, removing) in [
        (
            "reaction-add-desktop-light-fixture",
            1000,
            720,
            false,
            false,
        ),
        ("reaction-remove-compact-dark-fixture", 460, 620, true, true),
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
        let (tx, _commands) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Interface notes".into();
                c.last_message = "Ready for review.".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.timestamp = 1_798_688_000;
                m.text = "The new conversation layout is ready for review.".into();
                m.reactions = Some(vec![
                    EmojiReaction {
                        emoji: "👍".into(),
                        total_count: 4,
                        is_chosen: removing,
                    },
                    EmojiReaction {
                        emoji: "❤️".into(),
                        total_count: 2,
                        is_chosen: false,
                    },
                ]);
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
                let target = Target {
                    chat: 11,
                    message: 1,
                };
                ui.open_message_actions(target, w, cx);
                ui.receive(
                    Event::MessageActions {
                        chat_id: 11,
                        message_id: 1,
                        can_reply: true,
                        can_edit: true,
                        can_forward: true,
                        can_react: true,
                        can_comments: false,
                        can_read_date: false,
                        delete_self: true,
                        delete_all: false,
                    },
                    w,
                    cx,
                );
                ui.open_reactions(target, w, cx);
                let choices = if removing {
                    vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: ReactionOperation::Remove,
                    }]
                } else {
                    ["👍", "❤️", "🔥", "🥰", "👏", "😂", "😮", "😢", "🤔"]
                        .into_iter()
                        .map(|e| ReactionChoice {
                            emoji: e.into(),
                            operation: ReactionOperation::Add,
                        })
                        .collect()
                };
                ui.receive(
                    Event::ReactionsReady {
                        token: 9,
                        chat_id: 11,
                        message_id: 1,
                        choices,
                    },
                    w,
                    cx,
                );
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("reaction-summary", 1u64)).visible());
            assert!(w.find("close-reactions").visible());
            assert!(
                w.find(if removing {
                    "reaction-Remove-👍"
                } else {
                    "reaction-Add-👍"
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
            .expect("Save reaction fixture");
    }
}
