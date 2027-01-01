//! Actual software-rendered folder form and immutable review; synthetic
//! account/list/grant only. Never submit the native createFolder command.
use super::{Desktop, chat};
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use std::{
    future::Future as _,
    path::PathBuf,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use telegram_core::{
    AuthStage, ChatList, Command, Event,
    folder_creation::{Candidate, Command as C, Event as E, Review},
};
#[test]
#[ignore = "Requires native software offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_simple_folder_creation_offscreen() {
    let out = PathBuf::from(
        std::env::var_os("SEDGE_VISUAL_DIR").expect("existing absolute visual output"),
    );
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large) in [
        ("folder-create-wide-light", 1000, 720, false, false),
        ("folder-create-compact-dark-large", 460, 620, true, true),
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
            w.click("chat-folder", cx);
            w.render_frame(cx);
            let item = w.find_by_label("New folder…");
            assert!(item.visible());
            w.click(item.path().last().unwrap().clone(), cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::FolderCreation(C::Open {
            generation,
            list: ChatList::Main,
            visible,
            permit,
        })) = rx.try_recv()
        else {
            panic!("explicit folder-menu action")
        };
        assert_eq!(visible.len(), 3);
        assert!(permit.active());
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::FolderCreation(E::Ready {
                        generation,
                        result: Ok(Review {
                            generation,
                            list: ChatList::Main,
                            chosen_limit: 3,
                            candidates: vec![
                                Candidate {
                                    chat: 11,
                                    title: "Project planning".into(),
                                },
                                Candidate {
                                    chat: 22,
                                    title: "Design reviews".into(),
                                },
                                Candidate {
                                    chat: 33,
                                    title: "Weekend notes".into(),
                                },
                            ],
                        }),
                    }),
                    w,
                    cx,
                )
            });
            let input = view
                .read(cx)
                .folder_name_fixture()
                .expect("native folder-name input");
            input.update(cx, |s, cx| s.set_value("Design", w, cx));
            w.render_frame(cx);
            w.click(("folder-chat", 11u64), cx);
            w.click(("folder-chat", 22u64), cx);
            w.render_frame(cx);
            assert!(w.find("review-folder").visible());
            // Kit may omit the ARIA disabled attribute for an enabled button.
            // The actual physical review click below proves it can activate.
            assert_ne!(w.find("review-folder").disabled(), Some(true));
            let b = w.find("review-folder").bounds();
            assert!(
                b.origin.x + b.size.width <= px(width as f32)
                    && b.origin.y + b.size.height <= px(height as f32)
            );
        })
        .unwrap();
        app.run_until_parked();
        let image = app.capture_screenshot(handle).expect("native folder edit");
        assert_eq!(image.dimensions(), (width, height));
        image.save(out.join(format!("{name}-edit.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click("review-folder", cx);
            w.render_frame(cx);
            assert!(w.find("create-folder-confirm").visible());
            let b = w.find("create-folder-confirm").bounds();
            assert!(
                b.origin.x + b.size.width <= px(width as f32)
                    && b.origin.y + b.size.height <= px(height as f32)
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err(), "Review never creates a folder");
        let image = app
            .capture_screenshot(handle)
            .expect("native folder review");
        assert_eq!(image.dimensions(), (width, height));
        image.save(out.join(format!("{name}-review.png"))).unwrap();
    }
}
