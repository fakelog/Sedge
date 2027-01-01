//! Actual group form and immutable review; synthetic contacts only. Never
//! submit a group creation command.
use super::{Desktop, chat};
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
    AuthStage, Command, Event,
    contact::{Contact, ContactCommand as DC, ContactEvent as DE},
    group_creation::{Command as C, Event as E, Review},
};
#[test]
#[ignore = "Requires native software offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_private_group_creation_offscreen() {
    let out = PathBuf::from(
        std::env::var_os("SEDGE_VISUAL_DIR").expect("existing absolute visual output"),
    );
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large) in [
        ("group-create-wide-light", 1000, 720, false, false),
        ("group-create-compact-dark-large", 460, 620, true, true),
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
            panic!("native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut first = chat(11, true);
                first.title = "Project planning".into();
                let mut next = chat(22, false);
                next.title = "Design reviews".into();
                let mut third = chat(33, true);
                third.title = "Weekend notes".into();
                ui.receive(Event::Chats(vec![first, next, third]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
            });
            w.activate_window();
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            assert!(w.is_window_active() && w.visibility().is_visible());
            w.render_frame(cx);
            view.update(cx, |ui, cx| ui.show_contacts(w, cx));
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::Contacts(DC::Browse {
            generation: directory,
            query,
        })) = rx.try_recv()
        else {
            panic!("explicit contacts")
        };
        assert!(query.is_empty());
        let contacts = vec![
            Contact {
                user_id: 71,
                name: "Ada Fixture".into(),
                username: Some("ada_fixture".into()),
                can_remove: true,
            },
            Contact {
                user_id: 72,
                name: "Jordan Example".into(),
                username: Some("jordan_example".into()),
                can_remove: true,
            },
            Contact {
                user_id: 73,
                name: "Casey Preview".into(),
                username: None,
                can_remove: true,
            },
        ];
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::Contacts(DE::Page {
                        generation: directory,
                        rows: contacts.clone(),
                        more: false,
                        truncated: false,
                        unavailable: 0,
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("new-private-group").visible());
            w.click("new-private-group", cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::GroupCreation(C::Open {
            generation,
            directory: actual,
            visible,
            permit,
        })) = rx.try_recv()
        else {
            panic!("explicit group review")
        };
        assert_eq!(actual, directory);
        assert!(visible == contacts);
        assert!(permit.active());
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::GroupCreation(E::Ready {
                        generation,
                        result: Ok(Review {
                            directory,
                            chosen_limit: 3,
                            candidates: contacts.clone(),
                        }),
                    }),
                    w,
                    cx,
                )
            });
            let input = view
                .read(cx)
                .group_name_fixture()
                .expect("native group-name input");
            input.update(cx, |s, cx| s.set_value("Design", w, cx));
            w.render_frame(cx);
            w.click(("group-member", 71u64), cx);
            w.click(("group-member", 72u64), cx);
            w.render_frame(cx);
            assert!(w.find("review-group").visible());
            // Kit may omit the ARIA disabled attribute for an enabled button.
            // The actual physical review click below proves it can activate.
            assert_ne!(w.find("review-group").disabled(), Some(true));
            let b = w.find("review-group").bounds();
            assert!(
                b.origin.x + b.size.width <= px(width as f32)
                    && b.origin.y + b.size.height <= px(height as f32)
            );
        })
        .unwrap();
        app.run_until_parked();
        let image = app.capture_screenshot(handle).expect("native group edit");
        assert_eq!(image.dimensions(), (width, height));
        image.save(out.join(format!("{name}-edit.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click("review-group", cx);
            w.render_frame(cx);
            assert!(w.find("create-group-confirm").visible());
            let b = w.find("create-group-confirm").bounds();
            assert!(
                b.origin.x + b.size.width <= px(width as f32)
                    && b.origin.y + b.size.height <= px(height as f32)
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err(), "Review never creates a group");
        let image = app.capture_screenshot(handle).expect("native group review");
        assert_eq!(image.dimensions(), (width, height));
        image.save(out.join(format!("{name}-review.png"))).unwrap();
    }
}
