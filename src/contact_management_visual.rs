//! Native Mesa render of reviewed contact management; only fixture identities.
use super::{
    Desktop, chat,
    contact_management_ui_tests::{contact, page, review},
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
use telegram_core::{AuthStage, ChatList, Event, contact::ManageSource};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_contact_management_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, add, reviewing) in [
        (
            "contacts-manage-desktop-light-fixture",
            1000,
            720,
            false,
            false,
            false,
        ),
        (
            "contacts-remove-review-compact-dark-fixture",
            460,
            620,
            true,
            false,
            true,
        ),
        (
            "contacts-add-review-desktop-light-fixture",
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
            panic!("Window unavailable")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.account
                    .api_id
                    .update(cx, |input, cx| input.set_value("", w, cx));
                ui.account
                    .api_hash
                    .update(cx, |input, cx| input.set_value("", w, cx));
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Ada Fixture".into();
                c.can_add_contact = add;
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![super::message()],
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
                if add {
                    ui.open_chat_organization(11, w, cx);
                    ui.receive(
                        Event::ChatOrganization {
                            chat_id: 11,
                            list: ChatList::Main,
                            generation: 1,
                            actions: vec![],
                        },
                        w,
                        cx,
                    );
                } else {
                    ui.show_contacts(w, cx);
                    let mut second = contact();
                    second.user_id = 7712;
                    second.name = "Mira Fixture".into();
                    second.username = Some("mira_fixture".into());
                    ui.receive(page(1, vec![contact(), second]), w, cx);
                }
            });
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            if add {
                assert!(w.find("add-contact-action").visible());
                w.click("add-contact-action", cx);
            } else {
                w.click("toggle-contact-management", cx);
            }
        })
        .unwrap();
        app.run_until_parked();
        if !add {
            app.update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.find(("contact-row", 7711u64)).visible());
                if reviewing {
                    w.click(("contact-row", 7711u64), cx);
                }
            })
            .unwrap();
            app.run_until_parked();
        }
        if reviewing {
            let source = if add {
                ManageSource::PrivateChat { chat_id: 11 }
            } else {
                ManageSource::Saved {
                    directory_generation: 1,
                    contact: contact(),
                }
            };
            use telegram_core::{Command, contact::ManageCommand};
            let mut received = false;
            while let Ok(command) = rx.try_recv() {
                if matches!(command, Command::ManageContact(ManageCommand::Review { generation: 1, source: s }) if s == source)
                {
                    received = true;
                }
            }
            assert!(
                received,
                "{name}: actual contextual control must request the exact review"
            );
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| ui.receive(review(1, source), w, cx));
                w.render_frame(cx);
                assert!(w.find("confirm-contact-management").visible());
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
