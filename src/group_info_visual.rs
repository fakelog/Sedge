//! Real native group info and before/after review. Synthetic data only, no account.
use super::{
    Desktop, chat,
    group_info_ui_tests::{info, ready, reviewed},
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
    group_info::{Command as C, Field},
    members::MemberKind as K,
};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_group_info_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, kind, edit, review) in [
        (
            "group-info-desktop-light-fixture",
            1000,
            720,
            false,
            K::Supergroup,
            true,
            false,
        ),
        (
            "group-info-review-compact-dark-fixture",
            460,
            620,
            true,
            K::BasicGroup,
            true,
            true,
        ),
        (
            "channel-info-compact-light-fixture",
            460,
            620,
            false,
            K::Channel,
            false,
            false,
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
            panic!("native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.account.api_id.update(cx, |s, cx| s.set_value("", w, cx));
                ui.account
                    .api_hash
                    .update(cx, |s, cx| s.set_value("", w, cx));
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Garden group".into();
                c.member_kind = Some(kind);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![],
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
                ui.open_chat_organization(11, w, cx);
            })
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        let Ok(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation,
        }) = rx.try_recv()
        else {
            panic!("chat actions")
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
            assert!(w.find("open-group-info").visible());
            w.click("open-group-info", cx);
        })
        .unwrap();
        app.run_until_parked();
        let Ok(Command::GroupInfo(C::Browse {
            chat_id: 11,
            generation: g,
        })) = rx.try_recv()
        else {
            panic!("actual group info action")
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(ready(g, info(kind, edit)), w, cx));
            w.render_frame(cx);
            assert!(w.find("group-info-title").visible());
            assert!(w.find("group-info-description").visible());
            assert_eq!(w.try_find("edit-group-title").is_some(), edit);
            if review {
                w.click("edit-group-title", cx);
                w.render_frame(cx);
                let input = view
                    .read(cx)
                    .group_info_title_fixture_input()
                    .expect("actual input");
                input.update(cx, |i, cx| i.set_value("Garden club".to_owned(), w, cx));
                w.render_frame(cx);
                w.click("review-group-change", cx);
                w.render_frame(cx);
                assert!(w.find("group-info-reviewing").visible());
            }
        })
        .unwrap();
        if review {
            assert!(
                matches!(rx.try_recv(),Ok(Command::GroupInfo(C::Review{chat_id:11,generation,field:Field::Title,desired}))if generation==g&&desired=="Garden club")
            );
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| {
                    ui.receive(
                        reviewed(g, Field::Title, "Garden group", "Garden club"),
                        w,
                        cx,
                    )
                });
                w.render_frame(cx);
                assert!(w.find("group-info-before").visible());
                assert!(w.find("group-info-after").visible());
                assert!(w.find("confirm-group-change").visible());
                assert!(w.find("group-info-before").bounds().size.height >= px(16.));
                assert!(w.find("group-info-after").bounds().size.height >= px(16.));
            })
            .unwrap();
        }
        assert!(
            rx.try_recv().is_err(),
            "renderer never sends a group mutation"
        );
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("native group info");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
