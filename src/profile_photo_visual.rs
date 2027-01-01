//! Offscreen software renderer proof of explicit profile history and local image.
use super::{
    Desktop, chat,
    profile_photo_ui_tests::{page, row},
};
use crate::photo_viewer::fixtures::Fixture;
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
    profile_photos::{Command as C, Event as E, ReadyPhoto},
};
#[cfg(unix)]
#[test]
#[ignore = "Requires CPU Mesa offscreen renderer and SEDGE_VISUAL_DIR; static synthetic PNG only"]
fn render_profile_photo_history_offscreen() {
    let out =
        PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("existing absolute output"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = Fixture::new();
    for (name, width, height, dark, large) in [
        ("profile-photos-wide-light", 1000, 720, false, false),
        ("profile-photos-compact-dark-large", 460, 620, true, true),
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
                person.title = "Ada Fixture".into();
                person.can_view_profile_photos = true;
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
            w.click("open-profile-photos", cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::ProfilePhotos(C::Browse {
            chat: 11,
            generation,
            permit,
        })) = rx.try_recv()
        else {
            panic!("explicit profile history");
        };
        assert!(permit.active());
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    page(generation, vec![row(1), row(2), row(3)], 3, false),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find(("profile-photo-row", 1u64)).visible());
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err());
        let image = app.capture_screenshot(handle).expect("profile history");
        assert_eq!(image.dimensions(), (width, height));
        image.save(out.join(format!("{name}-history.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.click(("profile-photo-row", 2u64), cx);
            w.render_frame(cx);
        })
        .unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Command::ProfilePhotos(C::View{generation:g,ordinal:2}))if g==generation)
        );
        let result = ReadyPhoto {
            row: row(2),
            file_id: 61,
            proof: fixture.message(1, true, false).local_media.unwrap(),
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::ProfilePhotos(E::Photo {
                        generation,
                        ordinal: 2,
                        result: Ok(result),
                    }),
                    w,
                    cx,
                )
            })
        })
        .unwrap();
        app.run_until_parked();
        app.advance_clock(std::time::Duration::from_millis(500));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("profile-photo-image").visible());
            assert!(w.find("back-profile-photos").visible());
            let b = w.find("back-profile-photos").bounds();
            assert!(
                b.origin.y + b.size.height <= px(height as f32)
                    && b.origin.x + b.size.width <= px(width as f32)
            );
        })
        .unwrap();
        let image = app
            .capture_screenshot(handle)
            .expect("actual decoded profile photo");
        assert_eq!(image.dimensions(), (width, height));
        for target in [[225i16, 35, 13], [22, 178, 73], [20, 40, 240]] {
            assert!(
                image
                    .pixels()
                    .filter(|p| target
                        .iter()
                        .zip(p.0)
                        .take(3)
                        .all(|(a, b)| (*a - i16::from(b)).abs() < 18))
                    .count()
                    > 1000,
                "decoded color band missing"
            );
        }
        image.save(out.join(format!("{name}-image.png"))).unwrap();
        assert!(rx.try_recv().is_err());
    }
}
