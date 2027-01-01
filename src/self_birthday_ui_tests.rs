//! Actual native own-birthday form with synthetic dates and privacy policies.
use super::*;
use gpui_kit::{ScrollDelta, point, px, size};
use telegram_core::{
    privacy::Policy,
    self_profile::{Birthdate as B, BirthdaySnapshot},
};
pub(super) fn birthday(date: Option<B>, visibility: Policy) -> Value {
    Value::Birthday(BirthdaySnapshot {
        date,
        visibility: Some(visibility),
    })
}
fn expose(v: &mut VisualTestContext, cx: &mut TestAppContext) {
    v.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let b = w.find("edit-own-birthday").bounds();
        if b.bottom() > area.bottom() {
            w.scroll(
                "settings-scroll",
                ScrollDelta::Pixels(point(px(0.), px(-700.))),
                cx,
            );
            w.render_frame(cx);
        }
    });
    cx.run_until_parked();
    v.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let b = w.find("edit-own-birthday").bounds();
        assert!(b.origin.y >= area.origin.y && b.bottom() <= area.bottom());
    });
}
fn begin(
    app: &Entity<super::super::Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    date: Option<B>,
    policy: Policy,
) {
    begin_value(app, v, rx, birthday(date, policy));
}
pub(super) fn unknown_birthday(date: Option<B>) -> Value {
    Value::Birthday(BirthdaySnapshot {
        date,
        visibility: None,
    })
}
fn begin_value(
    app: &Entity<super::super::Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    value: Value,
) {
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click("edit-own-birthday", cx);
        w.render_frame(cx);
    });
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
    v.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(ready(1, value, None), w, cx));
        w.render_frame(cx);
    });
}
fn fill(v: &mut VisualTestContext, id: &'static str, text: &str) {
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    });
    v.simulate_keystrokes("ctrl-a");
    if text.is_empty() {
        v.simulate_keystrokes("backspace");
    } else {
        v.simulate_input(text);
    }
}
#[gpui_kit::test]
fn birthday_ui_no_default_invalid_calendar_then_explicit_visibility_review_and_save(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = start(cx);
    expose(&mut v, cx);
    begin(&app, &mut v, &rx, None, Policy::Contacts);
    v.update(|w, cx| {
        w.render_frame(cx);
        let (d, m, y) = app
            .read(cx)
            .self_birthday_fixture_inputs()
            .expect("birthday fields");
        assert!(
            d.read(cx).value().is_empty()
                && m.read(cx).value().is_empty()
                && y.read(cx).value().is_empty()
        );
        assert_eq!(
            w.find("birthday-visibility").value(),
            Some("Your Telegram contacts")
        );
        assert_eq!(w.find("review-profile-change").disabled(), Some(true));
    });
    fill(&mut v, "birthday-day", "31");
    fill(&mut v, "birthday-month", "4");
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("review-profile-change").disabled(), Some(true));
    });
    fill(&mut v, "birthday-day", "29");
    fill(&mut v, "birthday-month", "2");
    fill(&mut v, "birthday-year", "1900");
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("review-profile-change").disabled(), Some(true));
    });
    fill(&mut v, "birthday-year", "");
    v.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("review-profile-change").disabled(), Some(true));
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-profile-change").visible());
        assert_eq!(
            w.find("birthday-visibility").value(),
            Some("Your Telegram contacts")
        );
    });
    assert!(
        rx.try_recv().is_err(),
        "explicit before/after review is not a native write"
    );
    v.update(|w, cx| {
        w.click("confirm-profile-change", cx);
        w.render_frame(cx);
    });
    let (expected, base) = (
        birthday(B::new(29, 2, None), Policy::Contacts),
        birthday(None, Policy::Contacts),
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{generation:1,action:C::Confirm{serial:1,base:b,desired}}))if b.owner==55&&b.value==base&&desired==expected)
    );
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(settled(1, Outcome::Verified(expected)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).conversation.draft(11), "Retained chat draft");
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn birthday_ui_unknown_visibility_and_native_rule_change_never_offer_unreviewed_save(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = start(cx);
    expose(&mut v, cx);
    v.update(|w, cx| {
        w.click("edit-own-birthday", cx);
        w.render_frame(cx);
    });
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
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Settings(SE::SelfProfile {
                    generation: 1,
                    event: E::Ready {
                        serial: 1,
                        field: Field::Birthday,
                        result: Err(
                            "Custom birthday visibility can't be verified in this editor.".into(),
                        ),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        assert!(w.try_find("birthday-day").is_none());
        assert!(w.try_find("confirm-profile-change").is_none());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
    });
    assert!(rx.try_recv().is_err());
    expose(&mut v, cx);
    v.update(|w, cx| {
        w.click("edit-own-birthday", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 2,
                field: Field::Birthday
            }
        }))
    ));
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                ready(2, birthday(B::new(2, 3, Some(2000)), Policy::Nobody), None),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.find("birthday-visibility").value(), Some("Nobody else"));
    });
    fill(&mut v, "birthday-day", "3");
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-profile-change").visible());
        app.update(cx, |ui, cx| {
            ui.receive(
                settled(
                    2,
                    Outcome::Rejected(
                        "Birthday visibility changed. No change was requested.".into(),
                    ),
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-profile-change").is_none());
        assert!(w.find("profile-change-result").visible());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn compact_large_birthday_form_and_visibility_review_keep_controls_reachable(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = start(cx);
    v.update(|w, cx| {
        w.activate_window();
        crate::theme::InterfaceScale::Large.apply(cx);
    });
    cx.run_until_parked();
    v.simulate_resize(size(px(460.), px(620.)));
    v.simulate_accessibility_activation();
    expose(&mut v, cx);
    begin(&app, &mut v, &rx, None, Policy::Everyone);
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("birthday-visibility").value(), Some("Everyone"));
        for id in [
            "birthday-day",
            "birthday-month",
            "birthday-year",
            "review-profile-change",
        ] {
            let b = w.find(id).bounds();
            assert!(
                b.bottom() <= px(620.) && b.right() <= px(460.),
                "{id}: {b:?}"
            );
        }
    });
    fill(&mut v, "birthday-day", "29");
    fill(&mut v, "birthday-month", "2");
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        for id in [
            "birthday-visibility",
            "confirm-profile-change",
            "close-profile-editor",
        ] {
            let b = w.find(id).bounds();
            assert!(
                b.bottom() <= px(620.) && b.right() <= px(460.),
                "{id}: {b:?}"
            );
        }
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn birthday_removal_ui_requires_distinct_review_and_exact_current_base(cx: &mut TestAppContext) {
    let (app, mut v, rx) = start(cx);
    expose(&mut v, cx);
    let old = B::new(29, 2, Some(2000));
    begin(&app, &mut v, &rx, old, Policy::Contacts);
    fill(&mut v, "birthday-day", "");
    fill(&mut v, "birthday-year", "");
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("review-profile-change").disabled(), Some(true));
        assert!(w.find("review-birthday-removal").visible());
        w.click("review-birthday-removal", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-birthday-removal").visible());
        assert!(w.try_find("confirm-profile-change").is_none());
        w.click("keep-birthday", cx);
        w.render_frame(cx);
        assert!(w.try_find("confirm-birthday-removal").is_none());
        assert!(w.find("review-birthday-removal").visible());
    });
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        w.click("review-birthday-removal", cx);
        w.render_frame(cx);
    });
    assert!(rx.try_recv().is_err(), "review never changes Telegram");
    v.update(|w, cx| {
        w.click("confirm-birthday-removal", cx);
        w.render_frame(cx);
        assert!(w.try_find("confirm-birthday-removal").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{generation:1,action:C::ConfirmBirthdayRemoval{serial:1,base}})) if base.owner==55&&base.value==birthday(old,Policy::Contacts))
    );
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(settled(1, Outcome::Verified(unknown_birthday(None))), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        assert!(w.try_find("review-birthday-removal").is_none());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn birthday_removal_ui_unknown_visibility_is_removal_only_and_requires_own_absence(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = start(cx);
    expose(&mut v, cx);
    let old = B::new(29, 2, None);
    begin_value(&app, &mut v, &rx, unknown_birthday(old));
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("birthday-visibility").value(),
            Some("Unknown or custom rules")
        );
        assert!(w.try_find("birthday-day").is_none());
        assert!(w.try_find("review-profile-change").is_none());
        w.click("review-birthday-removal", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-birthday-removal").visible());
    });
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        w.click("confirm-birthday-removal", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{generation:1,action:C::ConfirmBirthdayRemoval{serial:1,base}})) if base.value==unknown_birthday(old))
    );
    // A malformed success event with a still-existing birthday is uncertain.
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(settled(1, Outcome::Verified(unknown_birthday(old))), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-birthday").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn compact_large_existing_birthday_removal_review_keeps_controls_reachable(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = start(cx);
    v.update(|w, cx| {
        w.activate_window();
        crate::theme::InterfaceScale::Large.apply(cx);
    });
    cx.run_until_parked();
    v.simulate_resize(size(px(460.), px(620.)));
    v.simulate_accessibility_activation();
    expose(&mut v, cx);
    begin(
        &app,
        &mut v,
        &rx,
        B::new(29, 2, Some(2000)),
        Policy::Everyone,
    );
    v.update(|w, cx| {
        w.render_frame(cx);
        for id in [
            "birthday-day",
            "birthday-month",
            "birthday-year",
            "review-profile-change",
            "review-birthday-removal",
        ] {
            let b = w.find(id).bounds();
            assert!(
                b.right() <= px(460.) && b.bottom() <= px(620.),
                "{id}: {b:?}"
            );
        }
        w.click("review-birthday-removal", cx);
        w.render_frame(cx);
        for id in ["confirm-birthday-removal", "keep-birthday"] {
            let b = w.find(id).bounds();
            assert!(
                b.right() <= px(460.) && b.bottom() <= px(620.),
                "{id}: {b:?}"
            );
        }
        w.click("keep-birthday", cx);
        w.render_frame(cx);
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Cancel { serial: 1 }
        }))
    ));
    assert!(rx.try_recv().is_err());
}
