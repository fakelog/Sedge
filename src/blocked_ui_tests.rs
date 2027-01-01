//! The actual Blocked settings tab and exact reviewed controls against fixtures only.
use super::{
    active,
    settings_ui_tests::{fixture_devices, fixture_profile},
};
use gpui_kit::{
    TestAppContext,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use telegram_core::{
    AuthStage, Command, Event,
    blocked::{BlockedCommand as C, BlockedEvent as E, Identity, Outcome, PeerKind, Sender},
    settings::{SettingsCommand as SC, SettingsEvent as SE},
};

pub(super) const USER: i64 = 771;
pub(super) const CHANNEL: i64 = -1000000000888;
pub(super) fn blocked_fixture() -> Vec<Identity> {
    vec![
        Identity {
            sender: Sender::User(USER),
            name: "Ada Birch".into(),
            username: Some("ada_fixture".into()),
            kind: PeerKind::Person,
            supergroup_id: None,
        },
        Identity {
            sender: Sender::Chat(CHANNEL),
            name: "News fixture".into(),
            username: None,
            kind: PeerKind::Channel,
            supergroup_id: Some(888),
        },
    ]
}
pub(super) fn page(g: u64, revision: u64, rows: Vec<Identity>, more: bool) -> Event {
    Event::Settings(SE::Blocked {
        generation: g,
        event: E::Page {
            revision,
            rows,
            loading: false,
            more,
            unavailable: 0,
            stale: false,
            truncated: false,
            error: None,
        },
    })
}
#[gpui_kit::test]
fn blocked_tab_explicit_read_pagination_and_retains_account_and_chat_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retained block-list draft");
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings")
    };
    assert!(rx.try_recv().is_err());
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
        w.click("settings-blocked-tab", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:C::Browse}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, 7, blocked_fixture(), true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find_by_label("Unblock Ada Birch").visible());
        assert!(w.find_by_label("Unblock News fixture").visible());
        w.click("load-more-blocked", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:C::More{revision:7}}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, 8, blocked_fixture(), false), w, cx)
        });
        w.render_frame(cx);
        w.click("settings-devices-tab", cx);
        w.render_frame(cx);
        assert!(
            w.find(("terminate-device", (i64::MIN + 5) as u64))
                .visible()
        );
        w.click("settings-blocked-tab", cx);
        w.render_frame(cx);
        assert!(w.find_by_label("Unblock Ada Birch").visible());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.find("send-message").visible());
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Retained block-list draft"
        );
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation}))if generation==g));
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn exact_unblock_needs_native_danger_confirmation_and_waits_for_verified_result(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::WindowExt as _;
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-blocked-tab", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Blocked {
            action: C::Browse,
            ..
        }))
    ));
    let identity = blocked_fixture()[1].clone();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, 7, blocked_fixture(), false), w, cx)
        });
        w.render_frame(cx);
        w.click(("unblock-chat", CHANNEL as u64), cx);
        w.render_frame(cx);
        assert!(w.find("confirm-unblock").visible());
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "implicit Enter must not unblock");
    visual.update(|w, cx| {
        if !w.has_active_dialog(cx) {
            w.render_frame(cx);
            w.click(("unblock-chat", CHANNEL as u64), cx);
            w.render_frame(cx);
        }
        w.click("cancel-unblock", cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "review and cancel have no side effects"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("unblock-chat", CHANNEL as u64), cx);
    });
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| assert!(!w.has_active_dialog(cx)));
    assert!(rx.try_recv().is_err(), "Escape must not request an unblock");
    visual.update(|w, cx| {
        w.click(("unblock-chat", CHANNEL as u64), cx);
        w.render_frame(cx);
        w.click("confirm-unblock", cx);
        w.render_frame(cx);
        assert!(w.find("unblock-pending").visible());
        assert!(w.try_find("unblock-result").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:C::Unblock{revision:7,reviewed}}))if generation==g&&reviewed==identity)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Blocked {
                    generation: g + 1,
                    event: E::Changed {
                        revision: 7,
                        sender: Sender::Chat(CHANNEL),
                        outcome: Outcome::Verified,
                    },
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Blocked {
                    generation: g,
                    event: E::Changed {
                        revision: 7,
                        sender: Sender::User(USER),
                        outcome: Outcome::Verified,
                    },
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("unblock-pending").visible());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Blocked {
                    generation: g,
                    event: E::Changed {
                        revision: 7,
                        sender: Sender::Chat(CHANNEL),
                        outcome: Outcome::Unverified("Removal not verified".into()),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("unblock-pending").is_none());
        assert!(w.find("unblock-result").visible());
        assert!(
            w.find_by_label("Unblock News fixture").visible(),
            "no optimistic removal"
        );
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn stale_list_invalidates_review_and_ambiguous_identity_is_disabled(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-blocked-tab", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Blocked {
            action: C::Browse,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, 5, blocked_fixture(), false), w, cx)
        });
        w.render_frame(cx);
        w.click(("unblock-user", USER as u64), cx);
        w.render_frame(cx);
        assert!(w.find("confirm-unblock").visible());
        let mut rows = blocked_fixture();
        rows[0].username = None;
        let mut duplicate = rows[0].clone();
        duplicate.sender = Sender::User(123);
        rows.push(duplicate);
        app.update(cx, |v, cx| v.receive(page(g, 6, rows, false), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("confirm-unblock").is_none());
        assert_eq!(w.find(("unblock-user", USER as u64)).disabled(), Some(true));
        assert_eq!(w.find(("unblock-user", 123u64)).disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            v.receive(page(g, 7, blocked_fixture(), false), w, cx);
        });
        w.render_frame(cx);
        assert!(!app.read(cx).settings.visible());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn verified_unblock_waits_for_authoritative_page_and_never_optimistically_removes_row(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-blocked-tab", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(SC::Blocked {
            action: C::Browse,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, 7, blocked_fixture(), false), w, cx)
        });
        w.render_frame(cx);
        w.click(("unblock-user", USER as u64), cx);
        w.render_frame(cx);
        w.click("confirm-unblock", cx);
        w.render_frame(cx);
        assert!(w.find(("unblock-user", USER as u64)).visible());
        assert!(w.find("unblock-pending").visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:C::Unblock{revision:7,reviewed}}))if generation==g&&reviewed.sender==Sender::User(USER))
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Blocked {
                    generation: g,
                    event: E::Changed {
                        revision: 7,
                        sender: Sender::User(USER),
                        outcome: Outcome::Verified,
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("unblock-result").visible());
        assert_eq!(
            w.find(("unblock-user", USER as u64)).disabled(),
            Some(true),
            "the former page must stay non-actionable"
        );
        app.update(cx, |v, cx| {
            v.receive(page(g, 8, vec![blocked_fixture()[1].clone()], false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("unblock-user", USER as u64)).is_none());
        assert!(w.find(("unblock-chat", CHANNEL as u64)).visible());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn account_blocked_review_keeps_topic_draft_and_restores_the_topic_editor(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;
    use telegram_core::forum::{ConversationKey as K, ForumEvent as F};
    let (app, mut visual, rx) = super::enter_writable_forum(cx);
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(F::WriteAccess {
                    key,
                    generation: 2,
                    allowed: true,
                }),
                w,
                cx,
            );
            v.forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Topic draft retained");
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: g })) = rx.try_recv() else {
        panic!("settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-blocked-tab", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:C::Browse}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, 7, blocked_fixture(), false), w, cx)
        });
        w.render_frame(cx);
        w.click(("unblock-user", USER as u64), cx);
        w.render_frame(cx);
        w.click("confirm-unblock", cx);
        w.render_frame(cx);
        assert!(w.find("unblock-pending").visible());
        assert!(w.try_find("send-topic-message").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:C::Unblock{revision:7,reviewed}}))if generation==g && reviewed.sender==Sender::User(USER))
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Blocked {
                    generation: g,
                    event: E::Changed {
                        revision: 7,
                        sender: Sender::User(USER),
                        outcome: Outcome::Verified,
                    },
                }),
                w,
                cx,
            );
            v.receive(page(g, 8, vec![blocked_fixture()[1].clone()], false), w, cx);
        });
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        let v = app.read(cx);
        let topic = v.forum_view.topic.as_ref().unwrap();
        assert_eq!(topic.key, key);
        assert_eq!(
            topic.editor.read(cx).value().as_ref(),
            "Topic draft retained"
        );
        assert!(topic.editor.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.conversation.draft(11), "Ordinary chat draft");
        assert!(w.find("send-topic-message").visible());
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation}))if generation==g));
    assert!(rx.try_recv().is_err());
}
