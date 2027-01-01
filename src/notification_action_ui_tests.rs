//! Real GPUI controls and synthetic exact native mailbox callbacks. No DBus,
//! session bus, Telegram account, activation token or actual desktop alert.
use super::{Desktop, PaintedTree, active};
use gpui_kit::{
    Entity, ParentElement as _, TestAppContext, VisualTestContext, component::WindowExt as _,
    test::TestWindowExt as _,
};
use std::time::{Duration, Instant};
use telegram_core::{
    AuthStage, Command, Event,
    notification::{Entry, Update},
    settings::SettingsCommand as S,
};
const ACTION: &str = "sedge-open-notification";
pub(super) fn alert(chat: i64, id: i32) -> Event {
    Event::DesktopNotification(Update::Group {
        group_id: 1,
        chat_id: chat,
        settings_chat_id: chat,
        total_count: 1,
        alert: true,
        added: vec![Entry {
            id,
            date: i32::try_from(jiff::Timestamp::now().as_second()).unwrap() + 1,
            message_id: Some(i64::from(id) << 20),
        }],
        removed: vec![],
    })
}
fn enable(app: &Entity<Desktop>, v: &mut VisualTestContext, rx: &async_channel::Receiver<Command>) {
    v.update(|w, cx| {
        w.activate_window();
        app.update(cx, |ui, cx| {
            ui.composer.update(cx, |s, cx| s.focus(w, cx));
            ui.show_settings(w, cx);
        });
        w.render_frame(cx);
    });
    let Ok(Command::Settings(S::Browse {
        generation: settings,
    })) = rx.try_recv()
    else {
        panic!("explicit Settings open")
    };
    v.update(|w, cx| {
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
    });
    let Ok(Command::DesktopNotifications {
        generation,
        enabled: true,
    }) = rx.try_recv()
    else {
        panic!("actual desktop opt-in")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DesktopNotificationConfig {
                    generation,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).settings.visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::Dismiss{generation}))if generation==settings)
    );
    assert!(rx.try_recv().is_err());
}
fn banner(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    chat: i64,
    id: i32,
    ack: bool,
) -> String {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(alert(chat, id), w, cx));
        w.render_frame(cx);
        let ui = app.read(cx);
        assert!(ui.notifications.sent_fixture().is_some());
        if ack {
            ui.notification_fixture_ack().unwrap()
        } else {
            ui.notification_fixture_id().unwrap()
        }
    })
}
fn click(app: &Entity<Desktop>, v: &mut VisualTestContext, id: &str, name: &str, when: Instant) {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.notification_fixture_click(id, name, when, w, cx)
        });
        w.render_frame(cx);
    });
}
fn inactive_click(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    id: &str,
) {
    v.deactivate_window();
    v.update(|w, _| assert!(!w.is_window_active()));
    click(app, v, id, ACTION, Instant::now());
    v.update(|w, cx| {
        assert!(
            !w.is_window_active(),
            "portal callback never activates a window"
        );
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(
        rx.try_recv().is_err(),
        "inactive callback never opens a conversation"
    );
    v.update(|w, cx| {
        w.activate_window();
        w.render_frame(cx);
    });
}
#[gpui_kit::test]
fn actual_notification_action_after_ack_exact_active_chat_one_open_preserves_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    v.simulate_input("Keep this ordinary draft");
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let id = banner(&app, &mut v, 22, 1, false);
    click(&app, &mut v, &id, ACTION, Instant::now());
    assert!(rx.try_recv().is_err(), "Add not acknowledged");
    v.update(|_, cx| {
        assert_eq!(
            app.read(cx).notification_fixture_ack().as_deref(),
            Some(id.as_str())
        )
    });
    click(&app, &mut v, "other-opaque-id", ACTION, Instant::now());
    click(&app, &mut v, &id, "app.open", Instant::now());
    assert!(rx.try_recv().is_err());
    click(&app, &mut v, &id, ACTION, Instant::now());
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    v.update(|w, cx| {
        assert_eq!(app.read(cx).conversation.chat_id, Some(22));
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this ordinary draft"
        );
        assert!(w.try_find("deferred-notification-strip").is_none());
        assert!(app.read(cx).notifications.sent_fixture().is_none());
    });
    click(&app, &mut v, &id, ACTION, Instant::now());
    assert!(rx.try_recv().is_err(), "one-use callback");
}
#[gpui_kit::test]
fn actual_notification_inactive_natural_foreground_requires_explicit_open_or_dismiss(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    v.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    let first = banner(&app, &mut v, 22, 1, true);
    inactive_click(&app, &mut v, &rx, &first);
    cx.run_until_parked();
    v.update(|w, cx| {
        assert!(w.is_window_active());
        w.render_frame(cx);
        assert!(w.find("deferred-notification-strip").visible());
        assert!(w.find("deferred-notification-open").visible());
        assert!(w.find("deferred-notification-dismiss").visible());
        let tree = PaintedTree::capture(w, cx);
        tree.has_action(tree.named("Button", "Open chat from notification"), "Click");
        tree.has_action(
            tree.named("Button", "Dismiss notification request"),
            "Click",
        );
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    assert!(
        rx.try_recv().is_err(),
        "natural activation is never a native Open"
    );
    v.update(|w, cx| {
        w.click("deferred-notification-dismiss", cx);
        w.render_frame(cx);
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(rx.try_recv().is_err());
    let second = banner(&app, &mut v, 22, 2, true);
    inactive_click(&app, &mut v, &rx, &second);
    cx.run_until_parked();
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click("deferred-notification-open", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).conversation.chat_id, Some(22));
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn actual_notification_superseded_unknown_legacy_and_lost_stream_are_inert(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let unknown = banner(&app, &mut v, 999, 1, true);
    click(&app, &mut v, &unknown, ACTION, Instant::now());
    assert!(
        rx.try_recv().is_err(),
        "unknown chat has a plain alert only"
    );
    let old = banner(&app, &mut v, 22, 2, true);
    let new = banner(&app, &mut v, 22, 3, true);
    assert_ne!(old, new);
    click(&app, &mut v, &old, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| ui.notification_fixture_lost(w, cx));
        w.render_frame(cx);
    });
    let fallback = v.update(|_, cx| app.read(cx).notification_fixture_ack().unwrap());
    assert_ne!(
        new, fallback,
        "lost stream withdraws the action-bearing old ID"
    );
    for id in [&new, &fallback] {
        click(&app, &mut v, id, ACTION, Instant::now());
        assert!(rx.try_recv().is_err());
    }
    let legacy = banner(&app, &mut v, 22, 4, false);
    v.update(|_, cx| {
        app.update(cx, |ui, _| ui.notification_fixture_legacy());
        assert_eq!(
            app.read(cx).notification_fixture_ack().as_deref(),
            Some(legacy.as_str())
        );
    });
    click(&app, &mut v, &legacy, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
    assert_eq!(
        v.update(|_, cx| app.read(cx).conversation.chat_id),
        Some(11)
    );
}
#[gpui_kit::test]
fn actual_notification_deferred_removal_expiry_and_session_change_revoke(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let old = banner(&app, &mut v, 22, 1, true);
    inactive_click(&app, &mut v, &rx, &old);
    cx.run_until_parked();
    v.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("deferred-notification-strip").visible());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DesktopNotification(Update::Group {
                    group_id: 1,
                    chat_id: 22,
                    settings_chat_id: 22,
                    total_count: 0,
                    alert: false,
                    added: vec![],
                    removed: vec![1],
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(rx.try_recv().is_err());
    let expired = banner(&app, &mut v, 22, 2, true);
    click(
        &app,
        &mut v,
        &expired,
        ACTION,
        Instant::now() - Duration::from_secs(31),
    );
    assert!(rx.try_recv().is_err());
    let pending = banner(&app, &mut v, 22, 3, true);
    inactive_click(&app, &mut v, &rx, &pending);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(31));
    cx.run_until_parked();
    v.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(rx.try_recv().is_err());
    let next = banner(&app, &mut v, 22, 4, true);
    inactive_click(&app, &mut v, &rx, &next);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(Event::Auth(AuthStage::Closed), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    click(&app, &mut v, &next, ACTION, Instant::now());
    let all: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(
        !all.iter()
            .any(|c| matches!(c, Command::OpenChat(_) | Command::SendText { .. }))
    );
}
#[gpui_kit::test]
fn actual_notification_modal_or_settings_never_interrupted_and_optout_revokes(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let id = banner(&app, &mut v, 22, 1, true);
    v.update(|w, cx| {
        w.open_dialog(cx, |d, _, _| {
            d.title("Synthetic confirmation")
                .child("Keep the current decision")
        });
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
    });
    click(&app, &mut v, &id, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        assert!(w.has_active_dialog(cx));
        assert!(w.try_find("deferred-notification-strip").is_none());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        w.close_dialog(cx);
        app.update(cx, |ui, cx| ui.show_settings(w, cx));
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    v.update(|w, cx| {
        assert!(w.try_find("deferred-notification-strip").is_none());
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
    });
    let Ok(Command::DesktopNotifications {
        generation,
        enabled: false,
    }) = rx.try_recv()
    else {
        panic!("explicit opt out")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DesktopNotificationConfig {
                    generation,
                    enabled: false,
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { .. }))
    ));
    click(&app, &mut v, &id, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn native_notification_cannot_release_a_dispatched_cache_owner_on_dialog_close(
    cx: &mut TestAppContext,
) {
    use super::{
        cache_removal_ui_tests::Fixture,
        message_read_date_ui_tests::{MID, grants},
    };
    use telegram_core::media::cache_removal::{Command as C, Event as E, Review, Status};
    let f = Fixture::new();
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    v.simulate_input("Leave this draft untouched");
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let notification = banner(&app, &mut v, 22, 1, true);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let mut c = super::chat(11, true);
            c.can_send_reviewed_basic = true;
            ui.receive(Event::OpenChatDetails(c), w, cx);
            f.source(ui, w, cx);
        });
        w.render_frame(cx);
        w.click(("actions", MID as u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            message_id: MID,
            ..
        })
    ));
    v.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(grants(false), w, cx));
        w.render_frame(cx);
        w.click("cache-review-open", cx);
    });
    let Ok(Command::CacheRemoval(C::Review(review))) = rx.try_recv() else {
        panic!("native cache review")
    };
    let unrelated = v.update(|w, cx| {
        app.update(cx, |ui, cx| {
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
        assert!(w.find("cache-review-confirm").visible());
        w.click("cache-review-confirm", cx);
        w.render_frame(cx);
        Review::from_message(&app.read(cx).conversation.messages[0]).unwrap()
    });
    let Ok(Command::CacheRemoval(C::Confirm(confirmed))) = rx.try_recv() else {
        panic!("explicit removal confirmation")
    };
    assert!(confirmed.same(&review));
    click(&app, &mut v, &notification, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        assert!(w.has_active_dialog(cx));
        assert!(w.try_find("deferred-notification-strip").is_none());
        w.click("cache-review-back", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx).cache_busy(),
            "closed review retains submitted owner"
        );
        assert!(!app.read(cx).may_contact_card(11, cx));
        assert!(!app.read(cx).may_share_location(11, cx));
        assert!(w.try_find("deferred-notification-strip").is_none());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::CacheRemoval(E {
                    review: unrelated,
                    status: Status::Removed,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            app.read(cx).cache_busy(),
            "an unrelated terminal cannot release owner"
        );
        assert!(w.try_find("deferred-notification-strip").is_none());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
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
        assert!(!app.read(cx).cache_busy());
        assert!(w.find("deferred-notification-strip").visible());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    assert!(
        rx.try_recv().is_err(),
        "terminal completion never auto-opens deferred alert"
    );
    v.update(|w, cx| {
        w.click("deferred-notification-open", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Leave this draft untouched"
        );
        assert_eq!(
            app.read(cx).conversation.chat_id,
            Some(22),
            "deferred Open must receive the actual pointer click"
        );
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(
        rx.try_recv().is_err(),
        "one explicit local Open only, no receipt or second delete"
    );
}

#[gpui_kit::test]
fn exact_notification_action_waits_for_closed_contact_send_owner_and_actual_terminal_before_explicit_open(
    cx: &mut TestAppContext,
) {
    use super::contact_card_ui_tests::{fill, review, select};
    use telegram_core::contact_card::{Command as C, Event as E, Outcome};
    let (app, mut v, rx) = active(cx);
    v.simulate_input("Retain contact-independent text");
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let notification = banner(&app, &mut v, 22, 1, true);
    select(&app, &mut v);
    fill(&mut v);
    let (g, _) = review(&app, &mut v, &rx);
    click(&app, &mut v, &notification, ACTION, Instant::now());
    assert!(
        rx.try_recv().is_err(),
        "portal callback cannot displace review"
    );
    v.update(|w, cx| {
        assert!(w.find("confirm-contact-card").visible());
        assert!(w.try_find("deferred-notification-strip").is_none());
        assert!(
            app.read(cx)
                .notification_fixture_deferred(&notification, 22)
        );
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        w.click("confirm-contact-card", cx);
        w.render_frame(cx);
        w.click("close-contact-card", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ContactCard(C::Confirm{chat_id:11,generation,token:42,..}))if generation==g)
    );
    // Modal close revokes the prewire lease; an already issued native send
    // remains owned and can still return its exact terminal after close.
    assert!(
        matches!(rx.try_recv(),Ok(Command::ContactCard(C::Cancel{chat_id:11,generation}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        assert!(app.read(cx).contact_cards.active_work());
        assert!(w.try_find("deferred-notification-strip").is_none());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Result {
                    chat_id: 11,
                    generation: g,
                    token: 43,
                    outcome: Outcome::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).contact_cards.active_work());
        assert!(w.try_find("deferred-notification-strip").is_none());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Result {
                    chat_id: 11,
                    generation: g,
                    token: 42,
                    outcome: Outcome::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).contact_cards.active_work());
        assert!(w.find("deferred-notification-strip").visible());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    assert!(
        rx.try_recv().is_err(),
        "terminal completion does not automatically navigate"
    );
    v.update(|w, cx| {
        w.click("deferred-notification-open", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retain contact-independent text"
        );
        assert_eq!(app.read(cx).conversation.chat_id, Some(22));
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn exact_notification_action_never_unlocks_unknown_location_or_accepts_contradictory_terminal(
    cx: &mut TestAppContext,
) {
    use telegram_core::location::{Command as C, Event as E, Status};
    let (app, mut v, rx) = active(cx);
    v.simulate_input("Retain location-independent text");
    enable(&app, &mut v, &rx);
    cx.run_until_parked();
    let notification = banner(&app, &mut v, 22, 1, true);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            // Keep the known alert target in the actual inbox; only grant
            // the reviewed basic capability to the current conversation.
            let mut c = super::chat(11, true);
            c.title = "Fixture recipient".into();
            c.can_send_reviewed_basic = true;
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-location", cx);
        w.render_frame(cx);
        app.update(cx, |ui, cx| {
            ui.set_location_fixture("12.123456", "-34.5", w, cx)
        });
        w.render_frame(cx);
        w.click("location-review", cx);
    });
    let Ok(Command::StaticLocation(C::Review(r))) = rx.try_recv() else {
        panic!("actual explicit location review")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::StaticLocation(E {
                    review: r.clone(),
                    status: Status::Ready {
                        recipient: "Fixture recipient".into(),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("location-send", cx);
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::StaticLocation(C::Confirm(ref x)))if x.same(&r)));
    click(&app, &mut v, &notification, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        assert!(
            app.read(cx)
                .notification_fixture_deferred(&notification, 22)
        );
        assert!(w.find("location-close").visible());
        w.click("location-close", cx);
        w.render_frame(cx);
        assert!(app.read(cx).locations.busy());
        assert!(w.try_find("deferred-notification-strip").is_none());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::StaticLocation(E {
                    review: r.clone(),
                    status: Status::Unknown,
                }),
                w,
                cx,
            )
        });
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::StaticLocation(E {
                    review: r,
                    status: Status::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).locations.busy());
        assert!(!app.read(cx).may_contact_card(11, cx));
        assert!(w.try_find("deferred-notification-strip").is_none());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retain location-independent text"
        );
    });
    click(&app, &mut v, &notification, ACTION, Instant::now());
    assert!(
        rx.try_recv().is_err(),
        "replay cannot navigate, resend, or settle unresolved exact owner"
    );
}

// An ordinary private group notification can be eligible under a peer chat's
// settings. These are real GPUI navigation paths, but only synthetic mailbox
// events; no host portal, account, or external delivery.
const MENTION_GROUP: i64 = -77;
const SETTINGS_PEER: i64 = 22;
fn install_mention_group(app: &Entity<Desktop>, v: &mut VisualTestContext) {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let mut group = super::chat(MENTION_GROUP, true);
            group.title = "Project group".into();
            group.member_kind = Some(telegram_core::members::MemberKind::BasicGroup);
            ui.receive(
                Event::Chats(vec![
                    super::chat(11, true),
                    super::chat(SETTINGS_PEER, false),
                    group,
                ]),
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
}
fn mention_banner(app: &Entity<Desktop>, v: &mut VisualTestContext, id: i32) -> String {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let Event::DesktopNotification(Update::Group {
                group_id,
                chat_id,
                total_count,
                alert,
                added,
                removed,
                ..
            }) = alert(MENTION_GROUP, id)
            else {
                unreachable!()
            };
            ui.receive(
                Event::DesktopNotification(Update::Group {
                    group_id,
                    chat_id,
                    settings_chat_id: SETTINGS_PEER,
                    total_count,
                    alert,
                    added,
                    removed,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).notifications.sent_fixture().is_some());
        app.read(cx).notification_fixture_ack().unwrap()
    })
}
fn mute_fixture(app: &Entity<Desktop>, v: &mut VisualTestContext, owner: Option<i64>) {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DesktopNotification(Update::Mute { chat_id: owner }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
}
#[gpui_kit::test]
fn actual_mention_open_targets_group_even_while_governing_peer_is_visible(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    v.simulate_input("Retain the original draft");
    enable(&app, &mut v, &rx);
    install_mention_group(&app, &mut v);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.open_chat(SETTINGS_PEER, w, cx);
            ui.receive(
                Event::HistorySettled {
                    chat_id: SETTINGS_PEER,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenChat(SETTINGS_PEER))
    ));
    cx.run_until_parked();
    let id = mention_banner(&app, &mut v, 1);
    mute_fixture(&app, &mut v, Some(MENTION_GROUP));
    v.update(|_, cx| {
        assert_eq!(
            app.read(cx).notification_fixture_id().as_deref(),
            Some(id.as_str())
        );
        assert!(app.read(cx).notifications.sent_fixture().is_some());
    });
    click(&app, &mut v, &id, ACTION, Instant::now());
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenChat(MENTION_GROUP))
    ));
    v.update(|w, cx| {
        assert_eq!(app.read(cx).conversation.chat_id, Some(MENTION_GROUP));
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retain the original draft"
        );
        assert!(w.try_find("deferred-notification-strip").is_none());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn actual_deferred_mention_survives_group_mute_but_governing_mute_revokes(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    enable(&app, &mut v, &rx);
    install_mention_group(&app, &mut v);
    cx.run_until_parked();
    let first = mention_banner(&app, &mut v, 1);
    inactive_click(&app, &mut v, &rx, &first);
    cx.run_until_parked();
    mute_fixture(&app, &mut v, Some(MENTION_GROUP));
    v.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .notification_fixture_deferred(&first, MENTION_GROUP)
        );
        assert!(w.find("deferred-notification-open").visible());
        w.click("deferred-notification-open", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenChat(MENTION_GROUP))
    ));
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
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
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    let second = mention_banner(&app, &mut v, 2);
    inactive_click(&app, &mut v, &rx, &second);
    cx.run_until_parked();
    mute_fixture(&app, &mut v, Some(SETTINGS_PEER));
    v.update(|w, cx| {
        assert!(
            !app.read(cx)
                .notification_fixture_deferred(&second, MENTION_GROUP)
        );
        assert!(w.try_find("deferred-notification-strip").is_none());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    click(&app, &mut v, &second, ACTION, Instant::now());
    assert!(rx.try_recv().is_err());
}
