//! Actual headless GPUI/Mesa fixture for the compact deferred action strip.
//! Only synthetic app events; never a desktop portal or Telegram account.
use super::{Desktop, chat, notification_action_ui_tests::alert};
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
    time::Instant,
};
use telegram_core::{AuthStage, Command, Event, settings::SettingsCommand as S};

#[test]
#[ignore = "Requires actual native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_deferred_notification_offscreen() {
    let output = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(output.is_absolute() && output.is_dir());
    for (name, width, height, dark) in [
        ("notification-request-wide-light", 1000, 720, false),
        ("notification-request-compact-dark", 460, 620, true),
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
        let bounds = Bounds {
            origin: Default::default(),
            size: size(px(width as f32), px(height as f32)),
        };
        let open = app.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    focus: true,
                    show: true,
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
            panic!("actual native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                ui.receive(Event::Chats(vec![chat(11, true), chat(22, false)]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![],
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
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.update_window(handle, |_, w, _| w.activate_window())
            .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            assert!(w.is_window_active() && w.visibility().is_visible());
            view.update(cx, |ui, cx| ui.show_settings(w, cx));
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::Settings(S::Browse {
            generation: settings,
        })) = rx.try_recv()
        else {
            panic!("actual Settings entry")
        };
        app.update_window(handle, |_, w, cx| {
            w.click("settings-notifications-tab", cx);
            w.render_frame(cx);
            w.click("toggle-notifications", cx);
            w.render_frame(cx);
        })
        .unwrap();
        let Ok(Command::DesktopNotifications {
            generation,
            enabled: true,
        }) = rx.try_recv()
        else {
            panic!("explicit notification opt-in")
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::DesktopNotificationConfig {
                        generation,
                        enabled: true,
                        result: Ok(()),
                    },
                    w,
                    cx,
                );
                ui.receive(alert(22, 1), w, cx);
                let id = ui
                    .notification_fixture_ack()
                    .expect("exact synthetic Add ACK");
                // The current Settings review owns the foreground. A genuine
                // synthetic action callback must defer without moving focus.
                ui.notification_fixture_click(
                    &id,
                    "sedge-open-notification",
                    Instant::now(),
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            assert!(view.read(cx).settings.visible());
            assert!(w.try_find("deferred-notification-strip").is_none());
        })
        .unwrap();
        assert!(rx.try_recv().is_err());
        app.update_window(handle, |_, w, cx| {
            w.click("back-settings", cx);
            w.render_frame(cx);
            assert_eq!(view.read(cx).conversation.chat_id, Some(11));
            assert!(w.find("deferred-notification-strip").visible());
            let strip = w.find("deferred-notification-strip").bounds();
            assert_eq!(strip.intersect(&bounds), strip);
            for id in [
                "deferred-notification-description",
                "deferred-notification-open",
                "deferred-notification-dismiss",
            ] {
                let e = w.find(id);
                assert!(e.visible(), "{id}");
                assert_eq!(
                    e.bounds().intersect(&strip),
                    e.bounds(),
                    "{id} fits native strip"
                );
            }
        })
        .unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Command::Settings(S::Dismiss{generation}))if generation==settings)
        );
        assert!(
            rx.try_recv().is_err(),
            "returning foreground never automatically opens"
        );
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("native deferred strip");
        assert_eq!(frame.dimensions(), (width, height));
        assert!(
            frame
                .pixels()
                .filter(|p| *p != frame.get_pixel(0, 0))
                .count()
                > 1000
        );
        frame.save(output.join(format!("{name}.png"))).unwrap();

        #[cfg(unix)]
        {
            // Actual cache action flow and the native GPUI status overlay must
            // coexist without intercepting the pending notification decision.
            use super::{
                cache_removal_ui_tests::Fixture,
                message_read_date_ui_tests::{MID, grants},
            };
            use telegram_core::media::cache_removal::{Command as C, Event as E, Status};
            let fixture = Fixture::new();
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| fixture.source(ui, w, cx));
                w.render_frame(cx);
                w.click(("actions", MID as u64), cx);
            })
            .unwrap();
            assert!(matches!(
                rx.try_recv(),
                Ok(Command::SelectMessage {
                    message_id: MID,
                    ..
                })
            ));
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| ui.receive(grants(false), w, cx));
                w.render_frame(cx);
                w.click("cache-review-open", cx);
            })
            .unwrap();
            let Ok(Command::CacheRemoval(C::Review(review))) = rx.try_recv() else {
                panic!("native contextual cache review")
            };
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| {
                    ui.receive(
                        Event::CacheRemoval(E {
                            review: review.clone(),
                            status: Status::Ready,
                        }),
                        w,
                        cx,
                    )
                });
                w.render_frame(cx);
                w.click("cache-review-confirm", cx);
                w.render_frame(cx);
            })
            .unwrap();
            assert!(
                matches!(rx.try_recv(),Ok(Command::CacheRemoval(C::Confirm(ref r)))if r.same(&review))
            );
            app.update_window(handle, |_, w, cx| {
                w.click("cache-review-back", cx);
                w.render_frame(cx);
                assert!(view.read(cx).cache_busy());
                assert!(w.try_find("deferred-notification-strip").is_none());
                view.update(cx, |ui, cx| {
                    ui.receive(
                        Event::CacheRemoval(E {
                            review,
                            status: Status::Unknown,
                        }),
                        w,
                        cx,
                    )
                });
                w.render_frame(cx);
                assert!(w.find("deferred-notification-strip").visible());
            })
            .unwrap();
            assert!(rx.try_recv().is_err());
            app.run_until_parked();
            let both = app
                .capture_screenshot(handle)
                .expect("native cache status and deferred strip");
            assert_eq!(both.dimensions(), (width, height));
            both.save(output.join(format!("{name}-with-cache-status.png")))
                .unwrap();
        }
        app.update_window(handle, |_, w, cx| {
            w.click("deferred-notification-dismiss", cx);
            w.render_frame(cx);
            assert!(w.try_find("deferred-notification-strip").is_none());
            assert_eq!(view.read(cx).conversation.chat_id, Some(11));
        })
        .unwrap();
        app.run_until_parked();
        let dismissed = app
            .capture_screenshot(handle)
            .expect("native dismissed strip");
        assert_eq!(dismissed.dimensions(), (width, height));
        dismissed
            .save(output.join(format!("{name}-dismissed.png")))
            .unwrap();
        assert!(rx.try_recv().is_err());
    }
}
