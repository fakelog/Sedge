//! Actual GPUI Kit offscreen sticker catalog, metadata review and explicit cached preview.
use super::{
    Desktop, message,
    sticker_picker_ui_tests::{choice, pack, reviewed, sticker_chat},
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
    AuthStage, Command, Event,
    sticker_picker::{Cached, Command as C, Event as E, Page},
};
#[cfg(unix)]
#[test]
#[ignore = "Requires actual GPUI offscreen Vulkan renderer, SEDGE_VISUAL_DIR"]
fn render_installed_sticker_picker_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = crate::photo_viewer::fixtures::StickerFixture::new();
    let cached = Cached {
        file_id: 62,
        proof: fixture
            .message(1, true, true, "stickerFormatWebp")
            .local_media
            .expect("actual original cached WebP proof"),
    };
    for (suffix, width, height, dark) in [
        ("desktop-light", 1000, 720, false),
        ("compact-dark", 460, 620, true),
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
                    show: true,
                    focus: true,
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
            panic!("native sticker fixture window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = sticker_chat(11, Some(!dark));
                c.title = "Design review".into();
                c.last_message = "That looks great!".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.text = "That looks great!".into();
                m.timestamp = 1_798_688_000;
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
            });
            w.activate_window();
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            w.click("choose-stickers", cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::StickerPicker(C::Open {
            chat_id: 11,
            generation,
            permit,
        })) = rx.try_recv()
        else {
            panic!("explicit native installed pack query")
        };
        assert!(permit.is_allowed());
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::StickerPicker(E::Packs {
                        chat_id: 11,
                        generation,
                        result: Ok(Page {
                            rows: vec![pack(101), pack(102)],
                            offset: 0,
                            total: 2,
                            native_count: 2,
                            next: None,
                            previous: None,
                            limited: false,
                        }),
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find(("sticker-pack", 101u64)).visible());
            w.click(("sticker-pack", 101u64), cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::StickerPicker(C::OpenPack { pack_id: 101, .. }))
        ));
        let choice_page = Event::StickerPicker(E::Stickers {
            chat_id: 11,
            generation,
            pack_id: 101,
            result: Ok(Page {
                rows: [choice(501, 1), choice(502, 2), choice(503, 3)]
                    .into_iter()
                    .map(|mut c| {
                        c.sendable = !dark;
                        c
                    })
                    .collect(),
                offset: 0,
                total: 3,
                native_count: 12,
                next: None,
                previous: None,
                limited: true,
            }),
        });
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(choice_page.clone(), w, cx));
            w.render_frame(cx);
            assert!(w.find(("sticker-choice", 501u64)).visible());
            assert!(w.try_find("sticker-cached-image").is_none());
            if dark {
                assert!(w.find("sticker-read-only").visible());
            }
        })
        .unwrap();
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("actual sticker choice renderer");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("sticker-catalog-{suffix}-fixture.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| w.click(("sticker-choice", 501u64), cx))
            .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::StickerPicker(C::Review {
                pack_id: 101,
                sticker_id: 501,
                ..
            }))
        ));
        let review_event = |token, cache| {
            let mut event = reviewed(generation, token, cache);
            if dark && let Event::StickerPicker(E::Review { result: Ok(r), .. }) = &mut event {
                r.choice.sendable = false;
                r.explanation = Some("Permission to send stickers is not verified.".into());
            }
            event
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(review_event(77, None), w, cx));
            w.render_frame(cx);
            assert!(w.find("sticker-review-label").visible());
            assert!(w.find("sticker-send").visible());
            if dark {
                assert_eq!(w.find("sticker-send").disabled(), Some(true));
            } else {
                assert_ne!(w.find("sticker-send").disabled(), Some(true));
            }
            assert!(w.try_find("sticker-cached-image").is_none());
        })
        .unwrap();
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("actual sticker review renderer");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("sticker-review-{suffix}-fixture.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| w.click("sticker-back-choices", cx))
            .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::StickerPicker(C::PageStickers {
                pack_id: 101,
                offset: 0,
                ..
            }))
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| ui.receive(choice_page.clone(), w, cx));
            w.render_frame(cx);
            w.click(("sticker-choice", 501u64), cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::StickerPicker(C::Review {
                pack_id: 101,
                sticker_id: 501,
                ..
            }))
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(review_event(78, Some(cached.clone())), w, cx)
            });
            w.render_frame(cx);
            assert!(w.try_find("sticker-cached-image").is_none());
            assert!(w.find("sticker-cached-preview").visible());
            w.click("sticker-cached-preview", cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("sticker-cached-image").visible());
            if dark {
                assert_eq!(w.find("sticker-send").disabled(), Some(true));
            } else {
                assert_ne!(w.find("sticker-send").disabled(), Some(true));
            }
        })
        .unwrap();
        let frame = app
            .capture_screenshot(handle)
            .expect("actual decoded cached sticker renderer");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("sticker-cached-{suffix}-fixture.png")))
            .unwrap();
        assert!(permit.is_allowed());
        assert!(
            rx.try_recv().is_err(),
            "visual fixture never sends, downloads, or reports viewed content"
        );
    }
}
