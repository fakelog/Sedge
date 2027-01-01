//! Production settings controls, with a synthetic account and isolated command channel.
use super::active;
use gpui_kit::{
    TestAppContext,
    component::WindowExt as _,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use telegram_core::{
    AuthStage, Command, Event,
    settings::{
        ConnectedBot, DeviceList, DeviceSession, OwnProfile, SettingsCommand as C,
        SettingsEvent as E, Termination,
    },
};

const OTHER: i64 = i64::MIN + 5;
pub(super) fn fixture_profile() -> OwnProfile {
    OwnProfile {
        name: "Linden Test".into(),
        active_usernames: vec!["linden_fixture".into()],
        masked_phone: Some("•••• 01".into()),
    }
}
pub(super) fn fixture_devices() -> DeviceList {
    DeviceList {
        sessions: vec![
            DeviceSession {
                id: i64::MAX,
                current: true,
                unconfirmed: false,
                password_pending: false,
                application: "Sedge".into(),
                application_version: "0.1".into(),
                device: "Workstation".into(),
                platform: "Linux".into(),
                system_version: "6".into(),
                login_date: 1_798_652_400,
                last_active_date: 1_798_688_000,
            },
            DeviceSession {
                id: OTHER,
                current: false,
                unconfirmed: true,
                password_pending: false,
                application: "Telegram Desktop".into(),
                application_version: "7".into(),
                device: "Laptop".into(),
                platform: "Linux".into(),
                system_version: "6".into(),
                login_date: 1_798_560_000,
                last_active_date: 1_798_620_000,
            },
        ],
        inactive_ttl_days: 60,
    }
}

#[gpui_kit::test]
fn account_menu_opens_actual_settings_and_back_keeps_draft(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep this draft");
    visual.update(|w, cx| {
        w.click("account-menu", cx);
        w.render_frame(cx);
        let item = w.find_by_label("Settings…");
        assert!(item.visible());
        w.click(item.path().last().unwrap().clone(), cx);
        w.render_frame(cx);
        assert!(w.find("settings-account-tab").visible());
        assert!(w.try_find("send-message").is_none());
    });
    let Ok(Command::Settings(C::Browse { generation: g })) = rx.try_recv() else {
        panic!("expected explicit account request")
    };
    let expected = fixture_devices();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Profile {
                    generation: g,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::Devices {
                    generation: g,
                    result: Ok(expected),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::BusinessBot {
                    generation: g,
                    result: Ok(Some(ConnectedBot { user_id: 77 })),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click("settings-devices-tab", cx);
        w.render_frame(cx);
        assert!(w.find(("terminate-device", OTHER as u64)).visible());
        assert!(w.try_find(("terminate-device", i64::MAX as u64)).is_none());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.find("send-message").visible());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Keep this draft"
        );
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(C::Dismiss{generation})) if generation==g));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn device_termination_is_separately_confirmed_and_waits_for_exact_result(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(C::Browse { generation: g })) = rx.try_recv() else {
        panic!("expected settings")
    };
    let expected = fixture_devices();
    let target = expected.sessions[1].clone();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Profile {
                    generation: g,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::Devices {
                    generation: g,
                    result: Ok(expected.clone()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::BusinessBot {
                    generation: g,
                    result: Ok(None),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click("settings-devices-tab", cx);
        w.render_frame(cx);
        w.click(("terminate-device", OTHER as u64), cx);
        w.render_frame(cx);
        assert!(w.find("confirm-device-termination").visible());
    });
    assert!(rx.try_recv().is_err(), "review alone cannot terminate");
    visual.update(|w, cx| w.click("cancel-device-termination", cx));
    assert!(rx.try_recv().is_err(), "cancel cannot terminate");
    visual.update(|w, cx| {
        w.click(("terminate-device", OTHER as u64), cx);
        w.render_frame(cx);
        w.click("confirm-device-termination", cx);
        w.render_frame(cx);
        assert!(w.find("device-termination-pending").visible());
        assert!(w.try_find("device-termination-result").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(C::Terminate{generation,session}))if generation==g&&session==target)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Termination {
                    generation: g + 1,
                    session_id: OTHER,
                    result: Termination::Verified,
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::Termination {
                    generation: g,
                    session_id: 123,
                    result: Termination::Verified,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("device-termination-pending").visible());
        assert!(w.try_find("device-termination-result").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Termination {
                    generation: g,
                    session_id: OTHER,
                    result: Termination::Unverified("Removal not confirmed".into()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("device-termination-result").visible());
        assert!(w.try_find("device-termination-pending").is_none());
    });
    assert!(
        rx.try_recv().is_err(),
        "unknown outcome must not automatically retry"
    );
}
#[gpui_kit::test]
fn stale_settings_results_cannot_reopen_the_workspace_after_session_closes(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(C::Browse { generation: g })) = rx.try_recv() else {
        panic!("expected settings")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            v.receive(
                Event::Settings(E::Profile {
                    generation: g,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::Devices {
                    generation: g,
                    result: Ok(fixture_devices()),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!app.read(cx).settings.visible());
        assert!(w.try_find("settings-devices-tab").is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn settings_never_covers_an_existing_message_dialog_or_sends_hidden_drafts(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.click(("actions", 1u64), cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.show_settings(w, cx));
        assert!(!app.read(cx).settings.visible());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.close_dialog(cx);
        w.render_frame(cx);
    });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer
                .update(cx, |s, cx| s.set_value("Hidden draft", w, cx))
        });
        app.update(cx, |v, cx| v.show_settings(w, cx));
        assert!(app.read(cx).settings.visible());
        app.update(cx, |v, cx| v.send_text(cx));
        w.render_frame(cx);
        assert!(w.find("settings-account-tab").visible());
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Hidden draft"
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Browse { .. }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "a hidden composer may not submit its draft"
    );
}

#[gpui_kit::test]
fn settings_shortcuts_never_route_to_hidden_chat_or_terminate_device(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;
    let modifier = super::primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Preserve my draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(app.read(cx).settings.visible());
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        assert!(w.try_find("send-message").is_none());
    });
    let Ok(Command::Settings(C::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings request")
    };
    visual.simulate_keystrokes(&format!(
        "{modifier}-f {modifier}-shift-f {modifier}-n f6 enter"
    ));
    assert!(
        rx.try_recv().is_err(),
        "Settings owns keyboard; no hidden chat actions"
    );
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.settings.visible());
        assert!(v.discovery.search.is_none());
        assert_eq!(v.conversation.draft(11), "Preserve my draft");
        assert!(v.navigation.settings.contains_focused(w, cx));
    });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Profile {
                    generation: g,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::Devices {
                    generation: g,
                    result: Ok(fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::BusinessBot {
                    generation: g,
                    result: Ok(None),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click("settings-devices-tab", cx);
        w.render_frame(cx);
        w.click(("terminate-device", OTHER as u64), cx);
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes(&format!(
        "{modifier}-n {modifier}-f {modifier}-shift-f f6 enter"
    ));
    assert!(
        rx.try_recv().is_err(),
        "Navigation keys and implicit Enter cannot terminate"
    );
    visual.update(|w, cx| {
        if !w.has_active_dialog(cx) {
            // Native dialog may use Cancel as its initial focus. Re-open to
            // prove that Escape itself is scoped to the modal only.
            w.render_frame(cx);
            w.click(("terminate-device", OTHER as u64), cx);
        }
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
        assert!(app.read(cx).settings.visible());
    });
    visual.simulate_keystrokes("escape");
    assert!(
        rx.try_recv().is_err(),
        "Escape cancels only native device review"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        assert!(app.read(cx).settings.visible());
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(C::Dismiss{generation})) if generation==g));
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(!v.settings.visible());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "Preserve my draft");
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn settings_back_restores_retained_search_without_resubmitting_or_discarding(
    cx: &mut TestAppContext,
) {
    use crate::discovery::SearchScope;
    use gpui_kit::Focusable as _;
    let modifier = super::primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep draft");
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.simulate_input("retained query");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(app.read(cx).settings.visible());
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    let Ok(Command::Settings(C::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings request")
    };
    visual.simulate_keystrokes(&format!("{modifier}-shift-f {modifier}-n"));
    assert!(rx.try_recv().is_err(), "Hidden search stays retained");
    visual.update(|w, cx| w.click("back-settings", cx));
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(C::Dismiss{generation})) if generation==g));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(!v.settings.visible());
        assert!(v.discovery.searching(SearchScope::Messages(11)));
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.search_input.read(cx).value().as_ref(), "retained query");
    });
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.search.is_none());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "Keep draft");
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn desktop_alerts_are_opt_in_generic_session_scoped_and_withdrawn(cx: &mut TestAppContext) {
    use telegram_core::notification::{Entry, Update};
    let (app, mut visual, rx) = active(cx);
    fn delta(id: i32, chat: i64, date: i32, alert: bool) -> Event {
        Event::DesktopNotification(Update::Group {
            group_id: 5,
            chat_id: chat,
            settings_chat_id: chat,
            total_count: 1,
            alert,
            added: vec![Entry {
                id,
                date,
                message_id: Some(i64::from(id) * 100),
            }],
            removed: vec![],
        })
    }
    let date = i32::try_from(jiff::Timestamp::now().as_second()).unwrap();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(delta(1, 22, date, true), w, cx);
            assert!(v.notifications.sent_fixture().is_none());
            v.show_settings(w, cx);
        })
    });
    let Ok(Command::Settings(C::Browse { generation: _ })) = rx.try_recv() else {
        panic!("expected settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        assert!(w.find("notification-status").visible());
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.receive(delta(2, 22, date, true), w, cx);
            assert!(
                v.notifications.sent_fixture().is_none(),
                "pending opt-in cannot alert"
            );
        });
    });
    let Ok(Command::DesktopNotifications {
        generation,
        enabled: true,
    }) = rx.try_recv()
    else {
        panic!("explicit enable command")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::DesktopNotificationConfig {
                    generation: generation + 1,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            );
            v.receive(delta(3, 22, date + 1, true), w, cx);
            assert!(
                v.notifications.sent_fixture().is_none(),
                "late wrong generation must not enable alerts"
            );
            v.receive(
                Event::DesktopNotificationConfig {
                    generation,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            );
            v.receive(delta(4, 22, date + 1, false), w, cx);
            assert!(
                v.notifications.sent_fixture().is_none(),
                "TDLib silent inventory must not alert"
            );
            v.receive(delta(5, 22, date + 1, true), w, cx);
            assert!(v.notifications.sent_fixture().is_some());
            assert_eq!(v.notifications.sent_fixture(), v.notifications.desired);
            v.receive(
                Event::DesktopNotification(Update::Group {
                    group_id: 5,
                    chat_id: 22,
                    settings_chat_id: 22,
                    total_count: 0,
                    alert: false,
                    added: vec![],
                    removed: vec![5],
                }),
                w,
                cx,
            );
            assert!(v.notifications.sent_fixture().is_none());
            v.receive(delta(6, 22, date + 1, true), w, cx);
            assert!(v.notifications.sent_fixture().is_some());
        });
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            assert!(
                v.notifications.sent_fixture().is_none(),
                "opt-out withdraws immediately"
            );
            v.receive(delta(7, 22, date + 1, true), w, cx);
            assert!(v.notifications.sent_fixture().is_none());
        });
    });
    let Ok(Command::DesktopNotifications {
        generation: disable,
        enabled: false,
    }) = rx.try_recv()
    else {
        panic!("disable command")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::DesktopNotificationConfig {
                    generation: disable,
                    enabled: false,
                    result: Err("configuration failure".into()),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("notification-error").visible());
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            v.receive(Event::Auth(AuthStage::Ready), w, cx);
            v.receive(
                Event::DesktopNotificationConfig {
                    generation,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            );
            v.receive(delta(20, 22, date + 1, true), w, cx);
            assert!(v.notifications.sent_fixture().is_none());
        });
    });
}

#[gpui_kit::test]
fn pending_desktop_opt_in_can_be_cancelled_before_acknowledgement(cx: &mut TestAppContext) {
    use telegram_core::notification::{Entry, Update};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Browse { .. }))
    ));
    let Ok(Command::DesktopNotifications {
        generation: enable,
        enabled: true,
    }) = rx.try_recv()
    else {
        panic!("enable");
    };
    visual.update(|w, cx| {
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
    });
    let Ok(Command::DesktopNotifications {
        generation: disable,
        enabled: false,
    }) = rx.try_recv()
    else {
        panic!("cancel");
    };
    assert_ne!(enable, disable);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::DesktopNotificationConfig {
                    generation: enable,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            );
            v.receive(
                Event::DesktopNotification(Update::Group {
                    group_id: 1,
                    chat_id: 22,
                    settings_chat_id: 22,
                    total_count: 1,
                    alert: true,
                    added: vec![Entry {
                        id: 1,
                        date: i32::try_from(jiff::Timestamp::now().as_second()).unwrap() + 1,
                        message_id: Some(3),
                    }],
                    removed: vec![],
                }),
                w,
                cx,
            );
            assert!(v.notifications.sent_fixture().is_none());
            v.receive(
                Event::DesktopNotificationConfig {
                    generation: disable,
                    enabled: false,
                    result: Ok(()),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("toggle-notifications").visible());
    });
    assert!(rx.try_recv().is_err());
}

pub(super) fn fixture_storage_fast() -> telegram_core::storage_statistics::FastStatistics {
    use telegram_core::storage_statistics::{FastStatistics, Usage};
    FastStatistics {
        files: Usage {
            bytes: 64 * 1024 * 1024,
            files: 30,
        },
        database_bytes: 12 * 1024 * 1024,
        language_pack_bytes: 1024,
        log_bytes: 2048,
    }
}
pub(super) fn fixture_storage_detail() -> telegram_core::storage_statistics::Breakdown {
    use telegram_core::storage_statistics::{Breakdown, Category, CategoryUsage, ChatUsage, Usage};
    let photos = CategoryUsage {
        category: Category::Photos,
        usage: Usage {
            bytes: 32 * 1024 * 1024,
            files: 12,
        },
    };
    let docs = CategoryUsage {
        category: Category::Documents,
        usage: Usage {
            bytes: 16 * 1024 * 1024,
            files: 6,
        },
    };
    Breakdown {
        total: Usage {
            bytes: 48 * 1024 * 1024,
            files: 18,
        },
        categories: vec![photos.clone(), docs.clone()],
        chats: vec![
            ChatUsage {
                chat_id: 11,
                title: Some("Conversation 11".into()),
                usage: photos.usage,
                categories: vec![photos],
            },
            ChatUsage {
                chat_id: 0,
                title: None,
                usage: docs.usage,
                categories: vec![docs],
            },
        ],
    }
}
#[gpui_kit::test]
fn storage_tab_requests_fresh_native_snapshots_only_and_has_no_mutating_action(
    cx: &mut TestAppContext,
) {
    use telegram_core::storage_statistics::{StorageCommand as S, StorageEvent as U};
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep draft while checking cache");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.find("settings-storage-tab").visible());
    });
    let Ok(Command::Settings(C::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings browse")
    };
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("settings-storage-tab", cx);
        w.render_frame(cx);
        assert!(w.find("storage-fast-loading").visible());
        assert!(w.find("storage-detailed-loading").visible());
        assert_eq!(w.find("refresh-settings").disabled(), Some(true));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(C::Storage{generation,action:S::Refresh{request:1}}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Storage {
                    generation: g,
                    event: U::Fast {
                        request: 1,
                        result: Ok(fixture_storage_fast()),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("storage-fast-files").visible());
        assert!(w.find("storage-detailed-loading").visible());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Storage {
                    generation: g,
                    event: U::Detailed {
                        request: 1,
                        result: Ok(fixture_storage_detail()),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("storage-exact-total").visible());
        assert!(w.try_find(("storage-chat", 0u64)).is_some());
        assert_ne!(w.find("refresh-settings").disabled(), Some(true));
        assert!(w.try_find("clear-cache").is_none());
        assert!(w.try_find("delete-file").is_none());
    });
    visual.update(|w, cx| {
        w.click("refresh-settings", cx);
        w.render_frame(cx);
        assert!(w.try_find("storage-fast-files").is_none());
        assert!(w.try_find("storage-exact-total").is_none());
        assert!(w.find("storage-fast-loading").visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(C::Storage{generation,action:S::Refresh{request:2}}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Storage {
                    generation: g,
                    event: U::Fast {
                        request: 1,
                        result: Ok(fixture_storage_fast()),
                    },
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(E::Storage {
                    generation: g,
                    event: U::Detailed {
                        request: 2,
                        result: Err("Measurement unavailable".into()),
                    },
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("storage-fast-loading").visible());
        assert!(w.find("storage-detailed-error").visible());
        w.click("settings-account-tab", cx);
        w.render_frame(cx);
        assert!(w.try_find("storage-fast-loading").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(C::Storage{generation,action:S::Cancel{request:2}}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(E::Storage {
                    generation: g,
                    event: U::Fast {
                        request: 2,
                        result: Ok(fixture_storage_fast()),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("storage-fast-files").is_none());
        w.click("settings-storage-tab", cx);
        w.render_frame(cx);
        assert!(w.find("storage-fast-loading").visible());
        assert!(w.find("storage-detailed-loading").visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(C::Storage{generation,action:S::Refresh{request:3}}))if generation==g)
    );
    visual.update(|w, cx| {
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).settings.visible());
        assert_eq!(
            app.read(cx).composer.read(cx).value(),
            "Keep draft while checking cache"
        );
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(C::Dismiss{generation}))if generation==g));
    assert!(rx.try_recv().is_err());
}
