//! Actual native cloud draft review, synthetic text only.
use super::{
    Desktop, chat,
    cloud_draft_ui_tests::{native, status},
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
use telegram_core::{
    AuthStage, ChatList, Command, Event,
    cloud_draft::{Command as C, Event as E},
};
#[test]
#[ignore = "Requires CPU Mesa offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_cloud_draft_offscreen() {
    let out =
        PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("existing absolute output"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large) in [
        ("cloud-draft-wide-light", 1000, 720, false, false),
        ("cloud-draft-compact-dark-large", 460, 620, true, true),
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
                person.can_send_reviewed_basic = true;
                ui.receive(status(vec![]), w, cx);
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
                        actions: vec![],
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("view-cloud-draft").visible());
            let b = w.find("view-cloud-draft").bounds();
            assert!(b.origin.y + b.size.height <= px(height as f32));
        })
        .unwrap();
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("contextual cloud draft");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-menu.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click("view-cloud-draft", cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::CloudDraft(C::Review {
            chat: 11,
            generation,
            permit,
        })) = rx.try_recv()
        else {
            panic!("explicit native draft")
        };
        assert!(permit.active());
        // A compact large-font review must keep its footer reachable even
        // when the entire multiline native text needs its own scroll area.
        let text = if large {
            (1..=12)
                .map(|n| format!("Design note {n}: check the layout and spacing."))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            "Plan the next review.\nCheck the layout, keyboard focus and spacing before publishing.\nKeep a separate working copy.".into()
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::CloudDraft(E::Ready {
                        chat: 11,
                        generation,
                        draft: Some(native(&text)),
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            for id in ["close-cloud-draft", "copy-cloud-draft", "cloud-draft-text"] {
                let b = w.find(id).bounds();
                assert!(
                    b.origin.x >= px(0.)
                        && b.origin.y >= px(0.)
                        && b.right() <= px(width as f32)
                        && b.bottom() <= px(height as f32),
                    "{id}: {b:?}"
                );
            }
            assert_ne!(w.find("copy-cloud-draft").disabled(), Some(true));
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err());
        let frame = app
            .capture_screenshot(handle)
            .expect("native draft preview");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-preview.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click("copy-cloud-draft", cx);
            w.render_frame(cx);
        })
        .unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Copy{chat:11,generation:g,..}))if g==generation)
        );
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::CloudDraft(E::Copy {
                        chat: 11,
                        generation,
                        draft: native(&text),
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert_eq!(
                view.read(cx).composer.read(cx).value().as_ref(),
                text.as_str()
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(
            matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Dismiss{generation:g}))if g==generation)
        );
        assert!(rx.try_recv().is_err());
        app.capture_screenshot(handle)
            .unwrap()
            .save(out.join(format!("{name}-local-copy.png")))
            .unwrap();
    }
}
