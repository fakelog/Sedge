//! Actual offscreen Vulkan proof of the reviewed editor and isolated draft.
//! All actor events/mailbox are fixtures; no native account or edit dispatch.
use super::{Desktop, chat, message};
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
use telegram_core::{AuthStage, Command, Event, TextEditGrant, TextFormatting, TextKind, TextSpan};

#[test]
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_rich_edit_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    const TEXT: &str = "Please review the refreshed layouts.";
    let spans = vec![
        TextSpan {
            range: 7..13,
            kind: TextKind::Bold,
        },
        TextSpan {
            range: 18..27,
            kind: TextKind::Italic,
        },
    ];
    for (name, width, height, dark) in [
        ("rich-edit-desktop-light-fixture", 1000, 720, false),
        ("rich-edit-compact-dark-fixture", 460, 620, true),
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
                    show: false,
                    focus: false,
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
                let mut c = chat(11, true);
                c.title = "Design review".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.outgoing = true;
                m.text = TEXT.into();
                m.timestamp = 1_798_688_000;
                m.formatting = TextFormatting::Styled(spans.clone());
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
                ui.conversation
                    .set_draft(11, "Separate ordinary draft".into());
                ui.composer
                    .update(cx, |s, cx| s.set_value("Separate ordinary draft", w, cx));
            });
            w.render_frame(cx);
            w.click(("actions", 1u64), cx);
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
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::MessageActions {
                        chat_id: 11,
                        message_id: 1,
                        can_reply: true,
                        can_edit: true,
                        can_forward: false,
                        can_react: false,
                        can_comments: false,
                        can_read_date: false,
                        delete_self: false,
                        delete_all: false,
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            w.click("edit-action", cx);
        })
        .unwrap();
        let Ok(Command::RequestTextEdit {
            chat_id: 11,
            message_id: 1,
            generation,
        }) = rx.try_recv()
        else {
            panic!("Expected explicit reviewed editor")
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::TextEditReady {
                        chat_id: 11,
                        message_id: 1,
                        generation,
                        result: Ok(TextEditGrant {
                            token: 73,
                            text: TEXT.into(),
                            spans: spans.clone(),
                        }),
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert_eq!(view.read(cx).composer.read(cx).value().as_ref(), TEXT);
            assert_eq!(
                view.read(cx).conversation.draft(11),
                "Separate ordinary draft"
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(
            rx.try_recv().is_err(),
            "Opening edit review must not emit a Save or Send."
        );
        let frame = app
            .capture_screenshot(handle)
            .expect("Native rich editor fixture");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save fixture");
    }
}
