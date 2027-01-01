//! Actual software offscreen GPUI birthday form; synthetic native events only.
use super::super::{
    Desktop,
    settings_ui_tests::{fixture_devices, fixture_profile},
};
use super::{
    ready,
    self_birthday_ui_tests::{birthday, unknown_birthday},
};
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, ScrollDelta, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    point, px, size,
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
    privacy::Policy,
    self_profile::{Birthdate, Command as C, Field},
    settings::{SettingsCommand as S, SettingsEvent as E},
};
#[test]
#[ignore = "Requires native software offscreen renderer and SEDGE_VISUAL_DIR; synthetic birthday/visibility only"]
fn render_own_birthday_offscreen() {
    render_birthday(false);
}
#[test]
#[ignore = "Requires native software offscreen renderer and SEDGE_VISUAL_DIR; synthetic birthday removal only"]
fn render_own_birthday_removal_offscreen() {
    render_birthday(true);
}
fn render_birthday(removal: bool) {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("visual output"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large, visibility) in [
        (
            "own-birthday-wide-light",
            1000,
            720,
            false,
            false,
            Policy::Contacts,
        ),
        (
            "own-birthday-compact-dark-large",
            460,
            620,
            true,
            true,
            Policy::Everyone,
        ),
    ] {
        let name = if removal {
            name.replace("own-birthday-", "own-birthday-removal-")
        } else {
            name.to_owned()
        };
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
            let area = w.find("settings-scroll").bounds();
            if w.find("edit-own-birthday").bounds().bottom() > area.bottom() {
                w.scroll(
                    "settings-scroll",
                    ScrollDelta::Pixels(point(px(0.), px(-900.))),
                    cx,
                );
                w.render_frame(cx);
            }
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("edit-own-birthday", cx);
            w.render_frame(cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Settings(S::SelfProfile {
                generation: 1,
                action: C::Begin {
                    serial: 1,
                    field: Field::Birthday
                }
            }))
        ));
        if removal {
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| {
                    let old = Birthdate::new(29, 2, Some(2000));
                    let value = if large {
                        unknown_birthday(old)
                    } else {
                        birthday(old, visibility)
                    };
                    ui.receive(ready(1, value, None), w, cx);
                });
                w.render_frame(cx);
                let b = w.find("review-birthday-removal").bounds();
                assert!(b.right() <= px(width as f32) && b.bottom() <= px(height as f32));
                assert!(w.find("birthday-visibility").visible());
                if large {
                    assert!(w.try_find("birthday-day").is_none());
                }
            })
            .unwrap();
            app.run_until_parked();
            app.capture_screenshot(handle)
                .unwrap()
                .save(out.join(format!("{name}-form.png")))
                .unwrap();
            app.update_window(handle, |_, w, cx| {
                w.click("review-birthday-removal", cx);
                w.render_frame(cx);
                assert!(w.try_find("close-profile-editor").is_none());
                for id in ["confirm-birthday-removal", "keep-birthday"] {
                    let b = w.find(id).bounds();
                    assert!(b.right() <= px(width as f32) && b.bottom() <= px(height as f32));
                }
            })
            .unwrap();
            app.run_until_parked();
            assert!(rx.try_recv().is_err());
            app.capture_screenshot(handle)
                .unwrap()
                .save(out.join(format!("{name}-review.png")))
                .unwrap();
            continue;
        }
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(ready(1, birthday(None, visibility), None), w, cx)
            });
            w.render_frame(cx);
            let (d, m, y) = view.read(cx).self_birthday_fixture_inputs().unwrap();
            assert!(
                d.read(cx).value().is_empty()
                    && m.read(cx).value().is_empty()
                    && y.read(cx).value().is_empty()
            );
            assert_eq!(w.find("review-profile-change").disabled(), Some(true));
            assert!(w.find("birthday-visibility").visible());
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).unwrap();
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-form.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            let (d, m, y) = view.read(cx).self_birthday_fixture_inputs().unwrap();
            d.update(cx, |s, cx| s.set_value("29", w, cx));
            m.update(cx, |s, cx| s.set_value("2", w, cx));
            if !large {
                y.update(cx, |s, cx| s.set_value("2000", w, cx));
            }
            w.render_frame(cx);
            w.click("review-profile-change", cx);
            w.render_frame(cx);
            assert!(w.find("birthday-visibility").visible());
            let b = w.find("confirm-profile-change").bounds();
            assert!(b.right() <= px(width as f32) && b.bottom() <= px(height as f32));
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err());
        let frame = app.capture_screenshot(handle).unwrap();
        frame.save(out.join(format!("{name}-review.png"))).unwrap();
    }
}
