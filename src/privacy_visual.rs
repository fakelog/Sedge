//! Native offscreen Privacy fixtures; no Telegram session or exception identities.
use super::{Desktop, chat, privacy_ui_tests::privacy_fixture};
use crate::settings_workspace::Tab;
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
    AuthStage, Event,
    privacy::{Policy, PrivacyEvent, ReadDateSnapshot, Setting},
    settings::SettingsEvent,
};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_privacy_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, review) in [
        ("privacy-desktop-light-fixture", 1000, 720, false, 0),
        ("privacy-compact-dark-fixture", 460, 620, true, 0),
        ("privacy-activity-desktop-dark-fixture", 1000, 1100, true, 0),
        ("privacy-review-compact-light-fixture", 460, 620, false, 1),
        (
            "read-date-privacy-review-compact-dark-fixture",
            460,
            620,
            true,
            2,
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
        app.simulate_window_scale_factor_change(handle, 1.0);
        let (tx, _rx) = async_channel::bounded(16);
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
                ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
                ui.open_chat(11, w, cx);
                ui.show_settings(w, cx);
                ui.change_settings_tab(Tab::Privacy, cx);
                for s in Setting::ALL {
                    ui.receive(
                        Event::Settings(SettingsEvent::Privacy {
                            generation: 1,
                            event: PrivacyEvent::Snapshot {
                                setting: s,
                                result: Ok(privacy_fixture(s)),
                            },
                        }),
                        w,
                        cx,
                    );
                }
                ui.receive(
                    Event::Settings(SettingsEvent::Privacy {
                        generation: 1,
                        event: PrivacyEvent::ReadDateSnapshot {
                            result: Ok(ReadDateSnapshot {
                                revision: 4,
                                show_read_date: false,
                                can_change: true,
                            }),
                        },
                    }),
                    w,
                    cx,
                );
                if review == 2 {
                    ui.open_read_date_review(w, cx);
                }
                if review == 1 {
                    ui.open_privacy_review(Setting::PhoneNumber, w, cx);
                    ui.select_privacy_policy(1, 1, Policy::Nobody, cx);
                }
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("settings-privacy-tab").visible());
            assert!(w.find(("change-privacy", 0u64)).visible());
            if name.starts_with("privacy-activity") {
                assert!(w.find("typing-status-info").visible());
                assert_eq!(
                    w.find("read-date-privacy-value").value(),
                    Some("Restrict read timestamps")
                );
                assert!(w.find("read-receipts-info").visible());
                assert!(w.try_find("typing-sharing-toggle").is_none());
                assert!(w.try_find("read-receipts-toggle").is_none());
            }
            assert!(w.try_find(("change-privacy", 2u64)).is_none());
            if review == 1 {
                assert!(w.find("confirm-privacy").visible());
                assert_ne!(w.find("confirm-privacy").disabled(), Some(true));
            }
            if review == 2 {
                assert!(w.find("read-date-online-caveat").visible());
                assert!(w.find("read-date-premium-caveat").visible());
                assert!(w.find("read-date-no-ghost").visible());
                assert_eq!(w.find("confirm-read-date-privacy").disabled(), Some(true));
                w.click("read-date-show", cx);
                w.render_frame(cx);
                assert_ne!(w.find("confirm-read-date-privacy").disabled(), Some(true));
            }
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("native frame");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
