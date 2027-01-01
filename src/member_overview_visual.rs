//! Actual native offscreen member overview, only fixture data, no account.
use super::{
    Desktop, chat,
    member_overview_ui_tests::{page, rows},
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
    members::{MemberCommand as C, MemberEvent as E, MemberKind as K},
};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_member_overview_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, kind, limited, denied) in [
        (
            "members-desktop-light-fixture",
            1000,
            720,
            false,
            K::Supergroup,
            false,
            false,
        ),
        (
            "members-limited-compact-dark-fixture",
            460,
            620,
            true,
            K::Supergroup,
            true,
            false,
        ),
        (
            "subscribers-denied-compact-light-fixture",
            460,
            620,
            false,
            K::Channel,
            false,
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
                c.title = "Community Fixture".into();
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
            assert!(w.find("open-member-overview").visible());
            w.click("open-member-overview", cx);
        })
        .unwrap();
        app.run_until_parked();
        let Ok(Command::Members(C::Browse {
            chat_id: 11,
            generation: g,
        })) = rx.try_recv()
        else {
            panic!("actual member action")
        };
        app.update_window(handle,|_,w,cx|{
            view.update(cx,|ui,cx|ui.receive(if denied{
                Event::Members(E::Unavailable{chat_id:11,generation:g,reason:"Telegram permits the subscriber list only to channel administrators.".into()})
            }else{page(g,kind,rows(),limited,!limited)},w,cx));
            w.render_frame(cx);
            let title=w.find("member-chat-title");
            assert!(title.visible() && title.bounds().size.height>=px(16.),"conversation identity is not vertically clipped");
            if denied{assert!(w.find("members-unavailable").visible());assert!(w.try_find(("member-row",0u64)).is_none());}
            else{assert!(w.find(("member-row",0u64)).visible());assert_eq!(w.try_find("members-more").is_some(),!limited);}
        }).unwrap();
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("native member overview");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
