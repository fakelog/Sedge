//! Actual offscreen GPUI archive settings path using only synthetic account settings.
use super::super::{
    Desktop,
    settings_ui_tests::{fixture_devices, fixture_profile},
};
use super::{
    archive_settings_ui_tests::{archive, flags},
    rules, value,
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
    privacy::PrivacyCommand as C,
    settings::{SettingsCommand as S, SettingsEvent as E},
};
#[test]
#[ignore = "Requires actual native software offscreen renderer and SEDGE_VISUAL_DIR; synthetic archive settings only"]
fn render_archive_settings_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("visual output"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large) in [
        ("archive-settings-wide-light", 1000, 720, false, false),
        ("archive-settings-compact-dark-large", 460, 620, true, true),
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
            w.click("settings-privacy-tab", cx);
            w.render_frame(cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Settings(S::Privacy {
                generation: 1,
                action: C::Read
            }))
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                rules(ui, 1, w, cx);
                ui.receive(value(1, 4, true, true), w, cx);
            });
            w.render_frame(cx);
            let area = w.find("settings-scroll").bounds();
            if w.find("archive-settings-action").bounds().bottom() > area.bottom() {
                w.scroll(
                    "settings-scroll",
                    ScrollDelta::Pixels(point(px(0.), px(-1600.))),
                    cx,
                );
                w.render_frame(cx);
            }
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            let area = w.find("settings-scroll").bounds();
            let b = w.find("archive-settings-action").bounds();
            assert!(b.origin.y >= area.origin.y && b.bottom() <= area.bottom());
            w.click("archive-settings-action", cx);
            w.render_frame(cx);
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Settings(S::Privacy {
                generation: 1,
                action: C::ReadArchive
            }))
        ));
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(archive(1, 1, flags(true, false, true), true), w, cx)
            });
            w.render_frame(cx);
            assert_eq!(
                w.find("archive-settings-value").value(),
                Some("Keep folder chats archived")
            );
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).unwrap();
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}-row.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("archive-settings-action", cx);
            w.render_frame(cx);
            w.click("archive-keep-all", cx);
            w.render_frame(cx);
            assert_eq!(w.find("archive-keep-all").checked(), Some(true));
            let b = w.find("confirm-archive-settings").bounds();
            assert!(
                b.origin.x >= px(0.)
                    && b.right() <= px(width as f32)
                    && b.origin.y >= px(0.)
                    && b.bottom() <= px(height as f32)
            );
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err());
        let frame = app.capture_screenshot(handle).unwrap();
        frame.save(out.join(format!("{name}-review.png"))).unwrap();
    }
}
