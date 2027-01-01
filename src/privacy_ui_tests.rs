//! Drive the actual Settings tabs, radios, confirm and cancel against fixtures.
use super::{
    active,
    settings_ui_tests::{fixture_devices, fixture_profile},
};
use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use telegram_core::{
    AuthStage, Command, Event,
    privacy::{
        Audience, CurrentPolicy, Outcome, Policy, PrivacyCommand as C, PrivacyEvent as E, Rule,
        Setting, Snapshot,
    },
    settings::{SettingsCommand as SC, SettingsEvent as SE},
};

pub(super) fn privacy_fixture(setting: Setting) -> Snapshot {
    Snapshot {
        revision: 4,
        policy: match setting {
            Setting::PhoneNumber => CurrentPolicy::Simple(Policy::Contacts),
            Setting::Status => CurrentPolicy::Simple(Policy::Everyone),
            Setting::ProfilePhoto => CurrentPolicy::Custom(vec![
                Rule::Restrict(Audience::People(2)),
                Rule::Allow(Audience::Contacts),
                Rule::Restrict(Audience::GroupMembers(1)),
            ]),
        },
    }
}
fn event(g: u64, setting: Setting, snapshot: Snapshot) -> Event {
    Event::Settings(SE::Privacy {
        generation: g,
        event: E::Snapshot {
            setting,
            result: Ok(snapshot),
        },
    })
}
#[gpui_kit::test]
fn privacy_tab_reads_explicitly_and_custom_exceptions_are_not_editable(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep privacy draft");
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("Expected settings browse")
    };
    assert!(
        rx.try_recv().is_err(),
        "no privacy request before visiting the tab"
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
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::Read}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for setting in Setting::ALL {
                v.receive(event(g, setting, privacy_fixture(setting)), w, cx)
            }
        });
        w.render_frame(cx);
        assert!(w.find(("change-privacy", 0u64)).visible());
        assert!(w.find(("change-privacy", 1u64)).visible());
        assert!(w.try_find(("change-privacy", 2u64)).is_none());
        w.click(("view-privacy-rules", 2u64), cx);
        w.render_frame(cx);
        assert!(w.find(("view-privacy-rules", 2u64)).visible());
        w.click("settings-devices-tab", cx);
        w.render_frame(cx);
        assert!(
            w.find(("terminate-device", (i64::MIN + 5) as u64))
                .visible(),
            "devices retained"
        );
        w.click("settings-privacy-tab", cx);
        w.render_frame(cx);
        assert!(w.find(("change-privacy", 0u64)).visible());
    });
    assert!(
        rx.try_recv().is_err(),
        "custom details and tab switching don't mutate or refetch"
    );
    visual.update(|w, cx| {
        w.click("refresh-settings", cx);
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.find("send-message").visible());
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Keep privacy draft"
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::Read}))if generation==g)
    );
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation}))if generation==g));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn privacy_policy_requires_radio_selection_and_separate_confirmation(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("Expected settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx)
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Privacy {
            action: C::Read,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for setting in Setting::ALL {
                v.receive(event(g, setting, privacy_fixture(setting)), w, cx)
            }
        });
        w.render_frame(cx);
        w.click(("change-privacy", 0u64), cx);
        w.render_frame(cx);
        assert_eq!(w.find("confirm-privacy").disabled(), Some(true));
        w.click("privacy-nobody", cx);
        w.render_frame(cx);
        assert_ne!(w.find("confirm-privacy").disabled(), Some(true));
    });
    assert!(
        rx.try_recv().is_err(),
        "changing radio selection has no side effect"
    );
    visual.update(|w, cx| w.click("cancel-privacy", cx));
    assert!(rx.try_recv().is_err(), "cancel has no side effect");
    visual.update(|w, cx| {
        w.click(("change-privacy", 0u64), cx);
        w.render_frame(cx);
        w.click("privacy-nobody", cx);
        w.render_frame(cx);
        w.click("confirm-privacy", cx);
        w.render_frame(cx);
        assert!(w.find("privacy-pending").visible());
        assert!(w.try_find("privacy-result").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::Apply{setting:Setting::PhoneNumber,revision:4,previous:Policy::Contacts,requested:Policy::Nobody}}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Privacy {
                    generation: g + 1,
                    event: E::Changed {
                        setting: Setting::PhoneNumber,
                        revision: 4,
                        requested: Policy::Nobody,
                        outcome: Outcome::Verified,
                    },
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Privacy {
                    generation: g,
                    event: E::Changed {
                        setting: Setting::Status,
                        revision: 4,
                        requested: Policy::Nobody,
                        outcome: Outcome::Verified,
                    },
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("privacy-pending").visible());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Privacy {
                    generation: g,
                    event: E::Changed {
                        setting: Setting::PhoneNumber,
                        revision: 4,
                        requested: Policy::Nobody,
                        outcome: Outcome::Unverified("Not verified".into()),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("privacy-result").visible());
        assert!(w.try_find("privacy-pending").is_none());
    });
    assert!(rx.try_recv().is_err(), "unverified never retries");
}

#[gpui_kit::test]
fn native_privacy_update_invalidates_review_and_closed_account_rejects_old_results(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("Expected settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx)
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Privacy {
            action: C::Read,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for s in Setting::ALL {
                v.receive(event(g, s, privacy_fixture(s)), w, cx)
            }
        });
        w.render_frame(cx);
        w.click(("change-privacy", 0u64), cx);
        w.render_frame(cx);
        w.click("privacy-everyone", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-privacy").visible());
        app.update(cx, |v, cx| {
            v.receive(
                event(
                    g,
                    Setting::PhoneNumber,
                    Snapshot {
                        revision: 5,
                        policy: CurrentPolicy::Custom(vec![
                            Rule::Restrict(Audience::People(1)),
                            Rule::Allow(Audience::Everyone),
                        ]),
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-privacy").is_none());
        assert!(w.try_find(("change-privacy", 0u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            v.receive(
                event(
                    g,
                    Setting::PhoneNumber,
                    privacy_fixture(Setting::PhoneNumber),
                ),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!app.read(cx).settings.visible());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn privacy_modal_keys_and_ime_preserve_retained_search_and_ordinary_draft(cx: &mut TestAppContext) {
    use crate::discovery::SearchScope;
    use gpui_kit::{EntityInputHandler as _, Focusable as _, component::WindowExt as _};
    let modifier = super::primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retain original text");
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.simulate_input("retained query");
    visual.update(|w, cx| {
        app.read(cx).search_input.clone().update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
            assert!(s.is_composing());
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.searching(SearchScope::Messages(11)));
        assert!(!v.search_input.read(cx).is_composing());
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(
        rx.try_recv().is_err(),
        "IME Escape does not close or submit the search"
    );
    let query = visual.update(|w, cx| {
        let query = app.read(cx).search_input.read(cx).value().to_string();
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        query
    });
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings browse")
    };
    visual.update(|w, cx| w.click("settings-privacy-tab", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Privacy {
            action: C::Read,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for setting in Setting::ALL {
                v.receive(event(g, setting, privacy_fixture(setting)), w, cx)
            }
        });
        w.render_frame(cx);
        w.click(("change-privacy", 0u64), cx);
        w.render_frame(cx);
        w.click("privacy-nobody", cx);
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
    });
    visual.simulate_keystrokes(&format!(
        "{modifier}-f {modifier}-shift-f {modifier}-n f6 enter"
    ));
    assert!(
        rx.try_recv().is_err(),
        "modal keys and default Enter must not change privacy or activate hidden chat"
    );
    visual.update(|w, cx| {
        if !w.has_active_dialog(cx) {
            w.render_frame(cx);
            w.click(("change-privacy", 0u64), cx);
            w.render_frame(cx);
            w.click("privacy-nobody", cx);
        }
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
    });
    visual.simulate_keystrokes("escape");
    assert!(rx.try_recv().is_err(), "first Escape cancels only review");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).settings.visible());
        assert!(!w.has_active_dialog(cx));
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    visual.simulate_keystrokes("escape");
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation})) if generation==g)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(!v.settings.visible());
        assert!(v.discovery.searching(SearchScope::Messages(11)));
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.search_input.read(cx).value().as_ref(), query);
    });
    assert!(rx.try_recv().is_err(), "retained search is not resubmitted");
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "Retain original text");
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn queued_old_review_selection_cannot_retarget_a_new_settings_generation(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: old })) = rx.try_recv() else {
        panic!("settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Privacy {
            action: C::Read,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for setting in Setting::ALL {
                v.receive(event(old, setting, privacy_fixture(setting)), w, cx)
            }
        });
        w.render_frame(cx);
        w.click(("change-privacy", 0u64), cx);
        w.render_frame(cx);
        w.click("cancel-privacy", cx);
        w.render_frame(cx);
        w.click("back-settings", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation}))if generation==old)
    );
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: new })) = rx.try_recv() else {
        panic!("new settings")
    };
    assert_ne!(new, old);
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Privacy {
            action: C::Read,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for setting in Setting::ALL {
                v.receive(event(new, setting, privacy_fixture(setting)), w, cx)
            }
        });
        w.render_frame(cx);
        w.click(("change-privacy", 0u64), cx);
        w.render_frame(cx);
        // A delayed callback from the former review has the same per-view
        // serial but its outer settings generation must not match.
        app.update(cx, |v, cx| {
            v.select_privacy_policy(old, 1, Policy::Nobody, cx)
        });
        w.render_frame(cx);
        assert_eq!(w.find("confirm-privacy").disabled(), Some(true));
        w.click("cancel-privacy", cx);
    });
    assert!(rx.try_recv().is_err());
}
