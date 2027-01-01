//! Real GPUI Privacy controls, isolated account-setting fixtures only.
//! There is no native Telegram account or actual privacy change in these tests.
use super::{
    Desktop, active,
    privacy_ui_tests::privacy_fixture,
    settings_ui_tests::{fixture_devices, fixture_profile},
};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, px, size, test::TestWindowExt as _};
use telegram_core::{
    AuthStage, Command, Event,
    privacy::{Outcome, PrivacyCommand as C, PrivacyEvent as E, ReadDateSnapshot, Setting},
    settings::{SettingsCommand as SC, SettingsEvent as SE},
};
const DRAFT: &str = "Keep this separate conversation draft";
fn value(g: u64, revision: u64, show: bool, can_change: bool) -> Event {
    Event::Settings(SE::Privacy {
        generation: g,
        event: E::ReadDateSnapshot {
            result: Ok(ReadDateSnapshot {
                revision,
                show_read_date: show,
                can_change,
            }),
        },
    })
}
fn changed(g: u64, revision: u64, requested: bool, outcome: Outcome) -> Event {
    Event::Settings(SE::Privacy {
        generation: g,
        event: E::ReadDateChanged {
            revision,
            requested,
            outcome,
        },
    })
}
fn rules(v: &mut Desktop, g: u64, w: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Desktop>) {
    for s in Setting::ALL {
        v.receive(
            Event::Settings(SE::Privacy {
                generation: g,
                event: E::Snapshot {
                    setting: s,
                    result: Ok(privacy_fixture(s)),
                },
            }),
            w,
            cx,
        );
    }
}
fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
    u64,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input(DRAFT);
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(1100.)));
    cx.run_until_parked();
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("Explicit settings browse");
    };
    assert!(
        rx.try_recv().is_err(),
        "No privacy request until the user opens Privacy"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Profile {
                    generation: g,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Devices {
                    generation: g,
                    result: Ok(fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::BusinessBot {
                    generation: g,
                    result: Ok(None),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::Read})) if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            rules(v, g, w, cx);
            v.receive(value(g, 4, true, true), w, cx);
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Show read timestamps")
        );
        assert!(w.find("change-read-date-privacy").visible());
        assert!(w.find("read-receipts-info").visible());
        assert!(w.find("typing-status-info").visible());
        assert!(w.try_find("read-receipts-toggle").is_none());
        assert!(w.try_find("typing-sharing-toggle").is_none());
    });
    (app, visual, rx, g)
}
fn review(visual: &mut VisualTestContext) {
    visual.update(|w, cx| {
        w.click("change-read-date-privacy", cx);
        w.render_frame(cx);
        assert_eq!(w.find("confirm-read-date-privacy").disabled(), Some(true));
        assert!(w.find("read-date-online-caveat").visible());
        assert!(w.find("read-date-premium-caveat").visible());
        assert!(w.find("read-date-no-ghost").visible());
        w.click("read-date-restrict", cx);
        w.render_frame(cx);
        assert_ne!(w.find("confirm-read-date-privacy").disabled(), Some(true));
    });
}
#[gpui_kit::test]
fn read_date_ui_explicit_account_review_and_exact_current_readback_only(cx: &mut TestAppContext) {
    let (app, mut visual, rx, g) = setup(cx);
    review(&mut visual);
    assert!(
        rx.try_recv().is_err(),
        "Radio selection is not an account write"
    );
    visual.update(|w, cx| {
        w.click("confirm-read-date-privacy", cx);
        w.render_frame(cx);
        assert!(w.find("read-date-privacy-pending").visible());
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Show read timestamps")
        );
        assert_eq!(w.find("change-read-date-privacy").disabled(), Some(true));
        assert_eq!(w.find(("change-privacy", 0u64)).disabled(), Some(true));
        assert!(w.try_find("read-date-privacy-result").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::ApplyReadDate{revision:4,previous:true,requested:false}})) if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(changed(g + 1, 4, false, Outcome::Verified), w, cx);
            v.receive(changed(g, 3, false, Outcome::Verified), w, cx);
            v.receive(changed(g, 4, true, Outcome::Verified), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("read-date-privacy-pending").visible());
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Show read timestamps")
        );
        app.update(cx, |v, cx| v.receive(value(g, 5, false, true), w, cx));
        w.render_frame(cx);
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Restrict read timestamps")
        );
        assert!(w.find("read-date-privacy-pending").visible());
        app.update(cx, |v, cx| {
            v.receive(changed(g, 4, false, Outcome::Verified), w, cx)
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("read-date-privacy-result").value(),
            Some("Read timestamp privacy verified.")
        );
        assert!(w.try_find("read-date-privacy-pending").is_none());
        assert!(w.find("read-receipts-info").visible());
        assert!(w.find("typing-status-info").visible());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), DRAFT);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation})) if generation==g)
    );
    assert!(
        rx.try_recv().is_err(),
        "Changing timestamp privacy neither sends read nor typing status nor clears draft"
    );
}
#[gpui_kit::test]
fn read_date_ui_cancel_current_snapshot_change_and_closed_generation_do_not_write(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx, g) = setup(cx);
    review(&mut visual);
    visual.update(|w, cx| w.click("cancel-read-date-privacy", cx));
    assert!(rx.try_recv().is_err());
    review(&mut visual);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(value(g, 5, false, true), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("confirm-read-date-privacy").is_none());
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Restrict read timestamps")
        );
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.receive(changed(g, 4, false, Outcome::Verified), w, cx)
        });
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn read_date_ui_unverified_or_missing_readback_requires_explicit_refresh(cx: &mut TestAppContext) {
    let (app, mut visual, rx, g) = setup(cx);
    review(&mut visual);
    visual.update(|w, cx| {
        w.click("confirm-read-date-privacy", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Privacy {
            action: C::ApplyReadDate { revision: 4, .. },
            ..
        }))
    ));
    visual.update(|w, cx| {
        // A matching apparent success without a real current readback is
        // not accepted by the UI and cannot unlock a blind second write.
        app.update(cx, |v, cx| {
            v.receive(changed(g, 4, false, Outcome::Verified), w, cx)
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Show read timestamps")
        );
        assert!(
            w.find("read-date-privacy-result")
                .value()
                .unwrap()
                .contains("Refresh")
        );
        assert_eq!(w.find("change-read-date-privacy").disabled(), Some(true));
        assert!(w.find("refresh-settings").visible());
        // A subsequent contradictory terminal cannot silently verify.
        app.update(cx, |v, cx| {
            v.receive(
                changed(g, 4, false, Outcome::Rejected("late terminal".into())),
                w,
                cx,
            )
        });
        app.update(cx, |v, cx| {
            v.receive(value(g, 3, false, true), w, cx);
            v.receive(value(g, 5, false, true), w, cx);
        });
        w.render_frame(cx);
        assert_eq!(w.find("change-read-date-privacy").disabled(), Some(true));
    });
    assert!(
        rx.try_recv().is_err(),
        "Unknown does not automatically retry"
    );
    visual.update(|w, cx| {
        w.click("refresh-settings", cx);
        w.render_frame(cx);
        assert_eq!(w.find("read-date-privacy-value").value(), Some("Loading…"));
        app.update(cx, |v, cx| {
            rules(v, g, w, cx);
            v.receive(value(g, 6, false, true), w, cx);
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("read-date-privacy-value").value(),
            Some("Restrict read timestamps")
        );
        assert_ne!(w.find("change-read-date-privacy").disabled(), Some(true));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::Read})) if generation==g)
    );
    assert!(rx.try_recv().is_err(), "Refresh is a read, not a mutation");
}

#[path = "archive_settings_ui_tests.rs"]
mod archive_settings_ui_tests;
#[path = "archive_settings_visual.rs"]
mod archive_settings_visual;
