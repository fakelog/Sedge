//! Actual GPUI controls; exact synthetic native queue snapshots and no account.
use super::{active, delivery_chat};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::date_picker::DateTime as PickerDateTime,
    test::TestWindowExt as _,
};
use jiff::{Timestamp, tz::TimeZone};
use telegram_core::{
    AuthStage, Command, Event, ScheduledList, ScheduledMessage, ScheduledStatus,
    ScheduledTimeEditLimits, ScheduledTimeEditOutcome, ScheduledWhen,
};
const OLD: i64 = 1_800_000_000;
const NEW: i64 = OLD + 3600;
const MSG: i64 = ((OLD - (1 << 30)) << 21) | (313 << 3) | 4;
const NEXT: i64 = ((NEW - (1 << 30)) << 21) | (313 << 3) | 4;
fn row(id: i64, date: i64, editable: bool) -> ScheduledMessage {
    ScheduledMessage {
        message_id: id,
        preview: "Reviewed text [Spoiler]".into(),
        when: ScheduledWhen::AtDate {
            send_date: date,
            repeat_period: 0,
        },
        status: ScheduledStatus::Scheduled,
        may_edit_time: editable,
        may_remove: editable,
    }
}
fn list(generation: u64, messages: Vec<ScheduledMessage>) -> Event {
    Event::ScheduledMessages {
        chat_id: 11,
        generation,
        result: Ok(ScheduledList {
            messages,
            truncated: false,
        }),
    }
}
fn ready(message: i64, generation: u64) -> Event {
    Event::ScheduledTimeEditReady {
        chat_id: 11,
        message_id: message,
        generation,
        result: Ok(ScheduledTimeEditLimits {
            token: 98,
            old_send_date: OLD,
            native_unix_time: OLD - 7200,
            earliest_send_at: OLD - 7000,
            latest_send_at: OLD + 86_400,
        }),
    }
}
fn result(generation: u64, outcome: ScheduledTimeEditOutcome) -> Event {
    Event::ScheduledTimeEditResult {
        chat_id: 11,
        message_id: MSG,
        generation,
        token: 98,
        outcome,
    }
}
fn open(
    cx: &mut TestAppContext,
) -> (
    Entity<super::Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep this exact chat draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![delivery_chat(11, true, Some(true))]),
                w,
                cx,
            );
            v.open_scheduled_list_fixture(11, w, cx);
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
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                list(1, vec![row(MSG, OLD, true), row(777_004, OLD, false)]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("change-scheduled-time", MSG as u64)).visible());
        assert!(w.try_find(("change-scheduled-time", 777_004u64)).is_none());
    });
    (app, visual, rx)
}
fn choose_new(app: &Entity<super::Desktop>, visual: &mut VisualTestContext) {
    visual.update(|w, cx| {
        let civil = Timestamp::from_second(NEW)
            .unwrap()
            .to_zoned(TimeZone::system())
            .datetime();
        let picker = app
            .read(cx)
            .scheduled_retime_date_fixture()
            .expect("native retime date picker");
        picker.update(cx, |s, cx| {
            s.set_date_time(
                PickerDateTime::Single(Some(civil.to_string().parse().unwrap())),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("retime-new-utc").visible());
        assert_ne!(w.find("review-retime").disabled(), Some(true));
        w.click("review-retime", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-retime").visible());
        assert!(w.find("retime-old-utc").visible());
        assert!(w.find("retime-new-utc").visible());
    });
}
#[gpui_kit::test]
fn retime_requires_exact_review_then_native_list_refresh_and_keeps_ordinary_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = open(cx);
    visual.update(|w, cx| {
        w.click(("change-scheduled-time", MSG as u64), cx);
        w.render_frame(cx);
        assert!(w.find("retime-checking").visible());
        app.update(cx, |v, cx| v.receive(ready(777_004, 2), w, cx));
        w.render_frame(cx);
        assert!(w.find("retime-checking").visible());
        app.update(cx, |v, cx| v.receive(ready(MSG, 2), w, cx));
        w.render_frame(cx);
        assert!(w.find("retime-date-picker").visible());
        assert!(w.try_find("confirm-retime").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledTimeEdit {
            chat_id: 11,
            message_id: MSG,
            list_generation: 1,
            generation: 2
        })
    ));
    choose_new(&app, &mut visual);
    assert!(
        rx.try_recv().is_err(),
        "review alone does not change scheduling"
    );
    visual.update(|w, cx| {
        w.click("confirm-retime", cx);
        w.render_frame(cx);
        assert!(w.find("retime-pending").visible());
        assert!(app.read(cx).text_delivery.submitted_in(11));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmScheduledTimeEdit {
            chat_id: 11,
            message_id: MSG,
            generation: 2,
            token: 98,
            new_send_date: NEW
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    2,
                    ScheduledTimeEditOutcome::Rescheduled {
                        message_id: NEXT,
                        send_date: NEW,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("scheduled-list-loading").visible());
        assert!(w.try_find(("scheduled-row", NEXT as u64)).is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this exact chat draft"
        );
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
            v.receive(list(3, vec![row(NEXT, NEW, true)]), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("scheduled-row", NEXT as u64)).visible());
        assert!(w.try_find(("scheduled-row", MSG as u64)).is_none());
        assert!(!app.read(cx).text_delivery.submitted_in(11));
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Keep this exact chat draft"
        );
    });
    assert!(
        rx.try_recv().is_err(),
        "retime never sends, clears, or replays the message"
    );
}
#[gpui_kit::test]
fn prewire_cancel_and_unknown_hidden_retime_never_offer_retry_or_clear_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = open(cx);
    visual.update(|w, cx| {
        w.click(("change-scheduled-time", MSG as u64), cx);
        w.render_frame(cx);
        w.click("cancel-retime", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.receive(ready(MSG, 2), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("retime-date-picker").is_none());
        w.click(("change-scheduled-time", MSG as u64), cx);
        app.update(cx, |v, cx| v.receive(ready(MSG, 3), w, cx));
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledTimeEdit { generation: 2, .. })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelScheduledTimeEdit {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledTimeEdit { generation: 3, .. })
    ));
    choose_new(&app, &mut visual);
    visual.update(|w, cx| {
        w.click("confirm-retime", cx);
        w.render_frame(cx);
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert!(app.read(cx).text_delivery.submitted_in(11));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmScheduledTimeEdit {
            generation: 3,
            token: 98,
            new_send_date: NEW,
            ..
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "hiding a submitted review does not cancel or repeat it"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    2,
                    ScheduledTimeEditOutcome::Rescheduled {
                        message_id: NEXT,
                        send_date: NEW,
                    },
                ),
                w,
                cx,
            );
            v.receive(
                result(
                    3,
                    ScheduledTimeEditOutcome::Unverified("Synthetic ambiguous result".into()),
                ),
                w,
                cx,
            );
            // Unknown is a locked worker outcome. A contradictory late
            // exact success or rejection cannot release the pending owner.
            v.receive(
                result(
                    3,
                    ScheduledTimeEditOutcome::Rescheduled {
                        message_id: NEXT,
                        send_date: NEW,
                    },
                ),
                w,
                cx,
            );
            v.receive(
                result(
                    3,
                    ScheduledTimeEditOutcome::Rejected("Contradictory late terminal".into()),
                ),
                w,
                cx,
            );
            v.open_scheduled_list_fixture(11, w, cx);
        });
        w.render_frame(cx);
        assert!(app.read(cx).text_delivery.submitted_in(11));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages {
            generation: 4,
            chat_id: 11
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(list(4, vec![row(MSG, OLD, true)]), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("scheduled-row", MSG as u64)).visible());
        assert!(w.try_find(("change-scheduled-time", MSG as u64)).is_none());
        assert_ne!(w.find("scheduled-list-refresh").disabled(), Some(true));
        w.click("scheduled-list-refresh", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages { generation: 5, .. })
    ));
    assert!(
        rx.try_recv().is_err(),
        "unverified retime permits only a read-only refresh"
    );
    visual.update(|w, cx| {
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this exact chat draft"
        );
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).text_delivery.submitted_in(11));
        assert!(w.try_find("retime-pending").is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn hidden_exact_retime_keeps_profile_readable_and_edits_locked_until_verified(
    cx: &mut TestAppContext,
) {
    use telegram_core::settings::SettingsEvent as SE;
    let (app, mut visual, rx) = open(cx);
    visual.update(|w, cx| {
        w.click(("change-scheduled-time", MSG as u64), cx);
        app.update(cx, |v, cx| v.receive(ready(MSG, 2), w, cx));
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledTimeEdit { generation: 2, .. })
    ));
    choose_new(&app, &mut visual);
    visual.update(|w, cx| {
        w.click("confirm-retime", cx);
        w.render_frame(cx);
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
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
        Command::ConfirmScheduledTimeEdit {
            generation: 2,
            token: 98,
            new_send_date: NEW,
            ..
        }
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Settings(telegram_core::settings::SettingsCommand::Browse { generation: 1 })
    )));
    assert!(!cmds.iter().any(|c| matches!(
        c,
        Command::Settings(telegram_core::settings::SettingsCommand::SelfProfile { .. })
    )));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    1,
                    ScheduledTimeEditOutcome::Rescheduled {
                        message_id: NEXT,
                        send_date: NEW,
                    },
                ),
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
                    ScheduledTimeEditOutcome::Rescheduled {
                        message_id: NEXT,
                        send_date: NEW,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_ne!(w.find("edit-own-name").disabled(), Some(true));
        assert_ne!(w.find("edit-own-bio").disabled(), Some(true));
        assert!(
            !app.read(cx)
                .text_delivery
                .schedule_edit_native_write_pending()
        );
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this exact chat draft"
        );
    });
    assert!(rx.try_recv().is_err());
}
