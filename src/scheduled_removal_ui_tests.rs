//! Real native controls against an isolated synthetic actor mailbox. No
//! Telegram account, ordinary message deletion, or scheduled write is sent.
use super::{Desktop, active, delivery_chat};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, test::TestWindowExt as _};
use telegram_core::{
    AuthStage, Command, Event, ScheduledList, ScheduledMessage, ScheduledRemovalGrant,
    ScheduledRemovalOutcome, ScheduledStatus, ScheduledTimeEditOutcome, ScheduledWhen,
};
const OLD: i64 = 1_800_000_000;
const MSG: i64 = ((OLD - (1 << 30)) << 21) | (313 << 3) | 4;
const OTHER: i64 = ((OLD - (1 << 30)) << 21) | (314 << 3) | 4;
const TOKEN: u64 = 77;
const PREVIEW: &str = "Review this exact scheduled text [Spoiler]";
const DRAFT: &str = "Keep this separate ordinary draft";
fn row(id: i64, editable: bool, removable: bool) -> ScheduledMessage {
    ScheduledMessage {
        message_id: id,
        preview: PREVIEW.into(),
        when: ScheduledWhen::AtDate {
            send_date: OLD,
            repeat_period: 0,
        },
        status: ScheduledStatus::Scheduled,
        may_edit_time: editable,
        may_remove: removable,
    }
}
fn listed(generation: u64, messages: Vec<ScheduledMessage>, truncated: bool) -> Event {
    Event::ScheduledMessages {
        chat_id: 11,
        generation,
        result: Ok(ScheduledList {
            messages,
            truncated,
        }),
    }
}
fn grant(message: i64, generation: u64, date: i64, now: i64) -> Event {
    Event::ScheduledRemovalReady {
        chat_id: 11,
        message_id: message,
        generation,
        result: Ok(ScheduledRemovalGrant {
            token: TOKEN,
            old_send_date: date,
            native_unix_time: now,
        }),
    }
}
fn result(generation: u64, token: u64, outcome: ScheduledRemovalOutcome) -> Event {
    Event::ScheduledRemovalResult {
        chat_id: 11,
        message_id: MSG,
        generation,
        token,
        outcome,
    }
}
fn open(
    cx: &mut TestAppContext,
    rows: Vec<ScheduledMessage>,
    truncated: bool,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input(DRAFT);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![delivery_chat(11, true, Some(true))]),
                w,
                cx,
            );
            v.open_scheduled_list_fixture(11, w, cx);
            v.receive(listed(1, rows, truncated), w, cx);
        });
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages {
            chat_id: 11,
            generation: 1
        })
    ));
    (app, visual, rx)
}
fn request(app: &Entity<Desktop>, visual: &mut VisualTestContext, generation: u64) {
    visual.update(|w, cx| {
        w.click(("cancel-scheduled-message", MSG as u64), cx);
        w.render_frame(cx);
        assert!(w.find("scheduled-removal-checking").visible());
        assert!(w.try_find("confirm-scheduled-removal").is_none());
        app.update(cx, |v, cx| {
            v.receive(grant(MSG, generation, OLD, OLD - 7200), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("confirm-scheduled-removal").visible());
    });
}
#[gpui_kit::test]
fn exact_scheduled_removal_requires_real_confirm_then_fresh_list_and_never_clears_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = open(
        cx,
        vec![row(MSG, true, true), row(OTHER, false, false)],
        false,
    );
    visual.update(|w, cx| {
        assert!(w.find(("change-scheduled-time", MSG as u64)).visible());
        assert!(w.find(("cancel-scheduled-message", MSG as u64)).visible());
        assert!(
            w.try_find(("cancel-scheduled-message", OTHER as u64))
                .is_none()
        );
        w.click(("cancel-scheduled-message", MSG as u64), cx);
        w.render_frame(cx);
        assert!(w.find("scheduled-removal-checking").visible());
        assert_eq!(w.find("scheduled-removal-preview").value(), Some(PREVIEW));
        assert!(w.find("scheduled-removal-old-utc").visible());
        assert!(w.try_find("confirm-scheduled-removal").is_none());
        app.update(cx, |v, cx| {
            v.receive(grant(OTHER, 2, OLD, OLD - 7200), w, cx);
            v.receive(grant(MSG, 1, OLD, OLD - 7200), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("scheduled-removal-checking").visible());
        app.update(cx, |v, cx| v.receive(grant(MSG, 2, OLD, OLD - 7200), w, cx));
        w.render_frame(cx);
        assert!(
            w.find("scheduled-removal-warning")
                .value()
                .unwrap()
                .contains("not recalled")
        );
        assert!(w.find("scheduled-removal-old-local").visible());
        assert!(w.find("scheduled-removal-old-utc").visible());
        assert_ne!(w.find("confirm-scheduled-removal").disabled(), Some(true));
        assert!(w.try_find("confirm-retime").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledRemoval {
            chat_id: 11,
            message_id: MSG,
            list_generation: 1,
            generation: 2
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "A native review grant is not a destructive confirmation"
    );
    visual.update(|w, cx| {
        w.click("confirm-scheduled-removal", cx);
        w.render_frame(cx);
        assert!(w.find("scheduled-removal-pending").visible());
        assert!(w.try_find("confirm-scheduled-removal").is_none());
        assert!(
            app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmScheduledRemoval {
            chat_id: 11,
            message_id: MSG,
            generation: 2,
            token: TOKEN
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // A mismatched typed retime owner or stale generation/token
            // cannot settle this same scheduled identity.
            v.receive(
                Event::ScheduledTimeEditResult {
                    chat_id: 11,
                    message_id: MSG,
                    generation: 2,
                    token: TOKEN,
                    outcome: ScheduledTimeEditOutcome::Rejected("Wrong operation".into()),
                },
                w,
                cx,
            );
            v.receive(
                result(1, TOKEN, ScheduledRemovalOutcome::AcknowledgedRemoval),
                w,
                cx,
            );
            v.receive(
                result(2, TOKEN + 1, ScheduledRemovalOutcome::AcknowledgedRemoval),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("scheduled-removal-pending").visible());
        assert!(
            app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
        app.update(cx, |v, cx| {
            v.receive(
                result(2, TOKEN, ScheduledRemovalOutcome::AcknowledgedRemoval),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("scheduled-list-loading").visible());
        assert!(
            w.find("scheduled-list-notice")
                .value()
                .unwrap()
                .contains("may already have been delivered")
        );
        assert!(
            w.try_find("scheduled-list-empty").is_none(),
            "No optimistic empty queue"
        );
        assert!(
            !app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
        assert_eq!(app.read(cx).conversation.draft(11), DRAFT);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages {
            chat_id: 11,
            generation: 3
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(listed(3, vec![row(OTHER, false, false)], false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("scheduled-row", OTHER as u64)).visible());
        assert!(w.try_find(("scheduled-row", MSG as u64)).is_none());
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), DRAFT);
    });
    assert!(
        rx.try_recv().is_err(),
        "No ordinary deletion, resend, retry, or draft mutation"
    );
}

#[gpui_kit::test]
fn hidden_unknown_scheduled_removal_stays_locked_but_list_refresh_is_read_only(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = open(cx, vec![row(MSG, true, true)], false);
    visual.update(|w, cx| {
        w.click(("cancel-scheduled-message", MSG as u64), cx);
        w.render_frame(cx);
        w.click("scheduled-removal-back", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.receive(grant(MSG, 2, OLD, OLD - 7200), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("confirm-scheduled-removal").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledRemoval { generation: 2, .. })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DismissScheduledRemoval {
            chat_id: 11,
            generation: 2
        })
    ));
    request(&app, &mut visual, 3);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledRemoval { generation: 3, .. })
    ));
    visual.update(|w, cx| {
        w.click("confirm-scheduled-removal", cx);
        w.render_frame(cx);
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmScheduledRemoval {
            generation: 3,
            token: TOKEN,
            ..
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "Closing only the submitted review does not dismiss an accepted owner"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    3,
                    TOKEN,
                    ScheduledRemovalOutcome::Unverified("Synthetic ambiguous list".into()),
                ),
                w,
                cx,
            );
            v.receive(
                result(3, TOKEN, ScheduledRemovalOutcome::AcknowledgedRemoval),
                w,
                cx,
            );
            v.receive(
                result(
                    3,
                    TOKEN,
                    ScheduledRemovalOutcome::Rejected("Contradictory late terminal".into()),
                ),
                w,
                cx,
            );
            v.open_scheduled_list_fixture(11, w, cx);
            v.receive(listed(4, vec![row(MSG, true, true)], false), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find(("scheduled-row", MSG as u64)).visible());
        assert!(
            w.find("scheduled-list-notice")
                .value()
                .unwrap()
                .contains("Do not retry")
        );
        assert!(w.try_find(("change-scheduled-time", MSG as u64)).is_none());
        assert!(
            w.try_find(("cancel-scheduled-message", MSG as u64))
                .is_none()
        );
        assert!(w.try_find("confirm-scheduled-removal").is_none());
        assert_ne!(w.find("scheduled-list-refresh").disabled(), Some(true));
        w.click("scheduled-list-refresh", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages { generation: 4, .. })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages { generation: 5, .. })
    ));
    assert!(
        rx.try_recv().is_err(),
        "Unknown permits only a read-only list refresh"
    );
    visual.update(|w, cx| {
        assert_eq!(app.read(cx).conversation.draft(11), DRAFT);
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(
            !app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn removal_list_provenance_truncation_and_native_time_mismatch_cannot_submit(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = open(cx, vec![row(MSG, true, true)], true);
    visual.update(|w, cx| {
        assert!(
            w.try_find(("cancel-scheduled-message", MSG as u64))
                .is_none()
        );
        assert!(w.try_find(("change-scheduled-time", MSG as u64)).is_none());
        w.click("scheduled-list-refresh", cx);
        w.render_frame(cx);
        let mut repeating = row(OTHER, false, true);
        repeating.when = ScheduledWhen::AtDate {
            send_date: OLD,
            repeat_period: 1,
        };
        app.update(cx, |v, cx| {
            v.receive(
                listed(2, vec![row(MSG, false, true), repeating], false),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("cancel-scheduled-message", MSG as u64)).visible());
        assert!(w.try_find(("change-scheduled-time", MSG as u64)).is_none());
        assert!(
            w.try_find(("cancel-scheduled-message", OTHER as u64))
                .is_none()
        );
        w.click(("cancel-scheduled-message", MSG as u64), cx);
        app.update(cx, |v, cx| v.receive(grant(MSG, 3, OLD, OLD - 119), w, cx));
        w.render_frame(cx);
        assert!(w.find("scheduled-removal-error").visible());
        assert!(w.try_find("confirm-scheduled-removal").is_none());
        w.click("scheduled-removal-back", cx);
        w.render_frame(cx);
        assert!(w.find("scheduled-list-error").visible());
        assert!(
            !app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages { generation: 2, .. })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledRemoval {
            generation: 3,
            list_generation: 2,
            message_id: MSG,
            ..
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DismissScheduledRemoval { generation: 3, .. })
    ));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn actual_scope_change_dismisses_only_pre_wire_owner_and_late_matching_result_unlocks_settings(
    cx: &mut TestAppContext,
) {
    use telegram_core::settings::SettingsEvent as SE;
    let (app, mut visual, rx) = open(cx, vec![row(MSG, true, true)], false);
    request(&app, &mut visual, 2);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledRemoval { generation: 2, .. })
    ));
    visual.update(|w, cx| {
        w.click("confirm-scheduled-removal", cx);
        w.render_frame(cx);
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmScheduledRemoval { generation: 2, .. })
    ));
    assert!(
        rx.try_recv().is_err(),
        "Modal close itself must not dismiss the native owner"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.show_settings(w, cx);
            v.receive(
                Event::Settings(SE::Profile {
                    generation: 1,
                    result: Ok(super::settings_ui_tests::fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Devices {
                    generation: 1,
                    result: Ok(super::settings_ui_tests::fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::BusinessBot {
                    generation: 1,
                    result: Ok(None),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        assert_eq!(w.find("edit-own-bio").disabled(), Some(true));
    });
    let cmds: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Settings(telegram_core::settings::SettingsCommand::Browse { generation: 1 })
    )));
    assert_eq!(
        cmds.iter()
            .filter(|c| matches!(
                c,
                Command::DismissScheduledRemoval {
                    chat_id: 11,
                    generation: 2
                }
            ))
            .count(),
        1
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(1, TOKEN, ScheduledRemovalOutcome::AcknowledgedRemoval),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    2,
                    TOKEN,
                    ScheduledRemovalOutcome::Rejected("Native pre-wire review withdrawn".into()),
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_ne!(w.find("edit-own-name").disabled(), Some(true));
        assert!(
            !app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
        assert_eq!(app.read(cx).conversation.draft(11), DRAFT);
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn global_search_hides_scheduled_controls_without_losing_exact_submitted_owner(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = open(cx, vec![row(MSG, true, true)], false);
    request(&app, &mut visual, 2);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledRemoval { generation: 2, .. })
    ));
    visual.update(|w, cx| {
        w.click("confirm-scheduled-removal", cx);
        w.render_frame(cx);
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.begin_search(crate::discovery::SearchScope::GlobalMessages, w, cx)
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(crate::discovery::SearchScope::GlobalMessages)
        );
        app.update(cx, |v, cx| {
            // Hidden callbacks never withdraw the current search or issue
            // a hidden list/second confirmation. The original owner stays.
            assert!(!v.command(
                Command::ConfirmScheduledRemoval {
                    chat_id: 11,
                    message_id: MSG,
                    generation: 2,
                    token: TOKEN,
                },
                cx
            ));
            v.open_scheduled_list_fixture(11, w, cx);
            assert!(v.text_delivery.schedule_edit_native_write_pending());
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-scheduled-removal").is_none());
    });
    visual.simulate_input("fixture");
    visual.simulate_keystrokes("enter");
    let commands: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        commands
            .iter()
            .filter(|c| matches!(c, Command::ConfirmScheduledRemoval { .. }))
            .count(),
        1
    );
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SearchGlobalMessages { .. }))
    );
    assert!(!commands.iter().any(|c| matches!(
        c,
        Command::RequestScheduledMessages { .. } | Command::ClearSearch
    )));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(2, TOKEN, ScheduledRemovalOutcome::AcknowledgedRemoval),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(crate::discovery::SearchScope::GlobalMessages)
        );
        assert!(
            !app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
        assert_eq!(app.read(cx).conversation.draft(11), DRAFT);
    });
    assert!(
        rx.try_recv().is_err(),
        "Actual settlement does not reopen hidden scheduled UI or repeat a search"
    );
}
