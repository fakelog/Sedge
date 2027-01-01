//! Real native rendering of the contextual entry and separately reviewed block.
use super::{Desktop, block_user_ui_tests::person, chat};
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
    blocked::{BlockUserCommand as C, BlockUserEvent as E},
};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_context_block_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, phase) in [
        ("block-action-desktop-light-fixture", 1000, 720, false, 0),
        ("block-review-compact-dark-fixture", 460, 620, true, 1),
        ("block-pending-compact-light-fixture", 460, 620, false, 2),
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
        app.simulate_window_scale_factor_change(handle, 1.0);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.account.api_id.update(cx, |i, cx| i.set_value("", w, cx));
                v.account
                    .api_hash
                    .update(cx, |i, cx| i.set_value("", w, cx));
                v.commands = Some(tx);
                v.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Ada Birch".into();
                c.can_block_user = true;
                v.receive(Event::Chats(vec![c]), w, cx);
                v.open_chat(11, w, cx);
            });
            w.render_frame(cx);
            w.click("chat-actions", cx);
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        let Ok(Command::InspectChatOrganization { generation, .. }) = rx.try_recv() else {
            panic!("chat actions")
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.receive(
                    Event::ChatOrganization {
                        chat_id: 11,
                        list: ChatList::Main,
                        generation,
                        actions: vec![telegram_core::ChatOrganizationAction::MarkUnread],
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("block-user-action").visible());
            if phase > 0 {
                w.click("block-user-action", cx);
            }
        })
        .unwrap();
        if phase > 0 {
            let Ok(Command::BlockUser(C::Review {
                chat_id: 11,
                generation: g,
            })) = rx.try_recv()
            else {
                panic!("review")
            };
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |v, cx| {
                    v.receive(
                        Event::BlockUser(E::Review {
                            chat_id: 11,
                            generation: g,
                            identity: person(),
                        }),
                        w,
                        cx,
                    )
                });
                w.render_frame(cx);
                assert!(w.find("confirm-block-user").visible());
                if phase == 2 {
                    w.click("confirm-block-user", cx);
                    w.render_frame(cx);
                    assert!(w.find("block-user-pending").visible());
                }
            })
            .unwrap();
        }
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("native frame");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
