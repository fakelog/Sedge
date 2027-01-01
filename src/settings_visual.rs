//! Render actual account/device settings against synthetic metadata only.
use super::{
    Desktop, chat,
    settings_ui_tests::{
        fixture_devices, fixture_profile, fixture_storage_detail, fixture_storage_fast,
    },
};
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
    settings::{ConnectedBot, SettingsEvent},
};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_settings_offscreen() {
    render_cases(&[
        (
            "settings-account-desktop-light-fixture",
            1000,
            720,
            false,
            Tab::Account,
            false,
        ),
        (
            "settings-devices-compact-dark-fixture",
            460,
            620,
            true,
            Tab::Devices,
            false,
        ),
        (
            "settings-terminate-compact-light-fixture",
            460,
            620,
            false,
            Tab::Devices,
            true,
        ),
    ]);
}

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_notifications_offscreen() {
    render_cases(&[(
        "settings-notifications-compact-dark-fixture",
        460,
        620,
        true,
        Tab::Notifications,
        false,
    )]);
}

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_draft_settings_offscreen() {
    render_cases(&[
        (
            "settings-drafts-desktop-light-fixture",
            1000,
            720,
            false,
            Tab::Drafts,
            false,
        ),
        (
            "settings-drafts-compact-dark-fixture",
            460,
            620,
            true,
            Tab::Drafts,
            false,
        ),
    ]);
}
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_self_profile_offscreen() {
    render_cases(&[
        (
            "settings-own-name-review-desktop-light-fixture",
            1000,
            720,
            false,
            Tab::Account,
            false,
        ),
        (
            "settings-own-bio-compact-dark-fixture",
            460,
            620,
            true,
            Tab::Account,
            false,
        ),
    ]);
}
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR; synthetic storage snapshots only"]
fn render_storage_offscreen() {
    render_cases(&[
        (
            "settings-storage-desktop-light-fixture",
            1000,
            850,
            false,
            Tab::Storage,
            false,
        ),
        (
            "settings-storage-compact-dark-fixture",
            460,
            620,
            true,
            Tab::Storage,
            false,
        ),
    ]);
}

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR; synthetic appearance settings only"]
fn render_appearance_offscreen() {
    render_cases(&[
        (
            "settings-appearance-default-wide-light-fixture",
            1000,
            720,
            false,
            Tab::Appearance,
            false,
        ),
        (
            "settings-appearance-large-compact-dark-fixture",
            460,
            620,
            true,
            Tab::Appearance,
            false,
        ),
    ]);
}

fn render_cases(cases: &[(&str, u32, u32, bool, Tab, bool)]) {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for &(name, width, height, dark, tab, review) in cases {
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
                if tab == Tab::Drafts {
                    use telegram_core::drafts::{DraftEvent, DraftSnapshot};
                    ui.receive(
                        Event::PrivateDrafts(DraftEvent::Status {
                            generation: 0,
                            result: Ok(DraftSnapshot {
                                enabled: dark,
                                values: vec![],
                            }),
                        }),
                        w,
                        cx,
                    );
                }
                ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
                ui.open_chat(11, w, cx);
                ui.show_settings(w, cx);
                let devices = fixture_devices();
                let target = devices.sessions[1].id;
                ui.receive(
                    Event::Settings(SettingsEvent::Profile {
                        generation: 1,
                        result: Ok(fixture_profile()),
                    }),
                    w,
                    cx,
                );
                ui.receive(
                    Event::Settings(SettingsEvent::Devices {
                        generation: 1,
                        result: Ok(devices),
                    }),
                    w,
                    cx,
                );
                ui.receive(
                    Event::Settings(SettingsEvent::BusinessBot {
                        generation: 1,
                        result: Ok(Some(ConnectedBot { user_id: 77 })),
                    }),
                    w,
                    cx,
                );
                ui.change_settings_tab(tab, cx);
                if tab == Tab::Storage {
                    use telegram_core::storage_statistics::StorageEvent as U;
                    ui.receive(
                        Event::Settings(SettingsEvent::Storage {
                            generation: 1,
                            event: U::Fast {
                                request: 1,
                                result: Ok(fixture_storage_fast()),
                            },
                        }),
                        w,
                        cx,
                    );
                    ui.receive(
                        Event::Settings(SettingsEvent::Storage {
                            generation: 1,
                            event: U::Detailed {
                                request: 1,
                                result: Ok(fixture_storage_detail()),
                            },
                        }),
                        w,
                        cx,
                    );
                }
                if review {
                    ui.review_device(target, w, cx);
                }
            })
        })
        .unwrap();
        app.run_until_parked();
        if tab == Tab::Appearance && name.contains("-large-") {
            app.update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                w.click(("interface-size", 1u64), cx);
            })
            .unwrap();
            app.run_until_parked();
        }
        if name.starts_with("settings-own-") {
            let name_edit = name.contains("-name-");
            app.update_window(handle,|_,w,cx| {
                use telegram_core::self_profile::{Event as E,Snapshot,Value};
                w.render_frame(cx);
                w.click(if name_edit{"edit-own-name"}else{"edit-own-bio"},cx);
                let value=if name_edit{Value::Name{first:"Linden".into(),last:"Test".into()}}else{Value::Bio("I enjoy building small tools that help people focus on the work they love.".into())};
                view.update(cx,|ui,cx|ui.receive(Event::Settings(SettingsEvent::SelfProfile {generation:1,event:E::Ready{serial:1,field:value.field(),result:Ok(Snapshot{owner:55,value,bio_limit:(!name_edit).then_some(140)})}}),w,cx));
                w.render_frame(cx);
                if name_edit {
                    view.read(cx).self_profile_name_fixture_input().unwrap().update(cx,|s,cx|s.set_value("River",w,cx));
                    w.render_frame(cx);
                    w.click("review-profile-change",cx);
                    w.render_frame(cx);
                    assert!(w.find("confirm-profile-change").visible());
                } else {assert!(w.find("profile-bio").visible());}
            }).unwrap();
            app.run_until_parked();
        }
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            if name.starts_with("settings-own-") {
                assert!(w.try_find("settings-account-tab").is_none());
            } else {
                assert!(w.find("settings-account-tab").visible());
            }
            assert!(w.find("back-settings").visible());
            if review {
                assert!(w.find("confirm-device-termination").visible());
            }
            if tab == Tab::Drafts {
                assert!(w.find("settings-drafts-tab").visible());
                assert!(
                    w.find(if dark {
                        "disable-private-drafts"
                    } else {
                        "enable-private-drafts"
                    })
                    .visible()
                );
            }
            if tab == Tab::Storage {
                assert!(w.find("storage-fast-files").visible());
                assert!(w.try_find("storage-exact-total").is_some());
                assert!(w.try_find("clear-cache").is_none());
            }
            if tab == Tab::Appearance {
                let large = name.contains("-large-");
                assert_eq!(w.rem_size(), px(if large { 20. } else { 16. }));
                assert_eq!(w.find(("interface-size", 0u64)).checked(), Some(!large));
                assert_eq!(w.find(("interface-size", 1u64)).checked(), Some(large));
                assert!(w.find(("interface-size", 0u64)).visible());
                assert!(w.find(("interface-size", 1u64)).visible());
                assert!(w.try_find("refresh-settings").is_none());
            }
            if tab == Tab::Notifications {
                assert!(w.find("settings-privacy-tab").visible());
                assert!(w.find("toggle-notifications").visible());
                assert!(w.find("notification-status").visible());
            }
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("Native frame");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
