//! Genuine software-GPU native account/photo-review frames with local fixtures.
use super::super::settings_ui_tests::{fixture_devices, fixture_profile};
use super::ready;
use crate::desktop::Desktop;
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
    self_profile::{Command as C, Field, PhotoIdentity, PhotoSnapshot, Value},
    settings::{SettingsCommand as S, SettingsEvent as E},
};
#[test]
#[ignore = "Requires native software offscreen renderer and SEDGE_VISUAL_DIR; synthetic JPEG only"]
fn render_own_static_profile_photo_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("visual output dir"));
    assert!(out.is_absolute() && out.is_dir());
    let path = out.join("synthetic-profile-source.jpg");
    // Deliberate abstract color blocks, not a real person or downloaded image.
    image::RgbImage::from_fn(320, 320, |x, y| {
        let dx = x as i64 - 160;
        let dy = y as i64 - 160;
        if dx * dx + dy * dy < 95 * 95 {
            image::Rgb([234, 189, 123])
        } else if x + y < 320 {
            image::Rgb([32, 86, 70])
        } else {
            image::Rgb([91, 115, 129])
        }
    })
    .save(&path)
    .unwrap();
    for (name, width, height, dark, large) in [
        ("own-photo-wide-light", 1000, 720, false, false),
        ("own-photo-compact-dark-large", 460, 620, true, true),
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
            panic!("native window");
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                ui.show_settings(w, cx);
                ui.receive(
                    Event::Settings(E::Profile {
                        generation: 1,
                        result: Ok(fixture_profile()),
                    }),
                    w,
                    cx,
                );
                ui.receive(
                    Event::Settings(E::Devices {
                        generation: 1,
                        result: Ok(fixture_devices()),
                    }),
                    w,
                    cx,
                );
                ui.receive(
                    Event::Settings(E::BusinessBot {
                        generation: 1,
                        result: Ok(None),
                    }),
                    w,
                    cx,
                );
            });
            w.activate_window();
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Settings(S::Browse { generation: 1 }))
        ));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("edit-own-photo").visible());
            w.click("edit-own-photo", cx);
            w.render_frame(cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Settings(S::SelfProfile {
                generation: 1,
                action: C::Begin {
                    serial: 1,
                    field: Field::Photo
                }
            }))
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    ready(
                        1,
                        Value::Photo(PhotoSnapshot {
                            main: Some(PhotoIdentity {
                                id: 80,
                                animated: false,
                            }),
                            public: None,
                            sticker: false,
                        }),
                        None,
                    ),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("choose-own-photo").visible());
            assert_eq!(w.find("confirm-own-photo").disabled(), Some(true));
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).unwrap();
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-choose.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.own_photo_visual_fixture(path.clone(), cx).unwrap()
            });
            w.render_frame(cx);
            assert!(w.find("own-photo-preview").visible());
            let area = w.find("settings-scroll").bounds();
            let preview = w.find("own-photo-preview").bounds();
            assert!(preview.origin.y >= area.origin.y && preview.bottom() <= area.bottom());
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).unwrap();
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-review.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            let area = w.find("settings-scroll").bounds();
            let b = w.find("confirm-own-photo").bounds();
            assert!(
                b.bottom() <= area.bottom()
                    && b.origin.y >= area.origin.y
                    && b.right() <= area.right()
            );
            assert_ne!(w.find("confirm-own-photo").disabled(), Some(true));
        })
        .unwrap();
        assert!(rx.try_recv().is_err());
    }
    std::fs::remove_file(path).unwrap();
}
