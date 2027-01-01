//! Real Chat actions, separate reviewed block dialog, and exact outcome gating.
use super::{Desktop, active, chat};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::WindowExt as _, test::TestWindowExt as _,
};
use telegram_core::{
    AuthStage, ChatList, Command, Event,
    blocked::{BlockUserCommand as C, BlockUserEvent as E, Identity, Outcome, PeerKind, Sender},
};

pub(super) fn person() -> Identity {
    Identity {
        sender: Sender::User(771112233),
        name: "Ada Birch".into(),
        username: Some("ada_fixture".into()),
        kind: PeerKind::Person,
        supergroup_id: None,
    }
}
pub(super) fn open_actions(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    eligible: bool,
) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.title = "Ada Birch".into();
            c.can_block_user = eligible;
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    let Ok(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation,
    }) = rx.try_recv()
    else {
        panic!("chat actions")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation,
                    actions: vec![],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.try_find("block-user-action").is_some(), eligible);
    });
}
fn open_review(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) -> u64 {
    open_actions(app, visual, rx, true);
    visual.update(|w, cx| {
        w.click("block-user-action", cx);
        w.render_frame(cx);
        assert!(w.try_find("confirm-block-user").is_none());
    });
    let Ok(Command::BlockUser(C::Review {
        chat_id: 11,
        generation,
    })) = rx.try_recv()
    else {
        panic!("block user review")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(E::Review {
                    chat_id: 11,
                    generation: generation + 1,
                    identity: person(),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-block-user").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(E::Review {
                    chat_id: 11,
                    generation,
                    identity: person(),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("confirm-block-user").visible());
    });
    generation
}
#[gpui_kit::test]
fn block_user_only_in_eligible_private_context_and_explicitly_reviewed_no_implicit_enter(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    open_actions(&app, &mut visual, &rx, false);
    visual.update(|w, cx| w.close_dialog(cx));
    assert!(rx.try_recv().is_err());
    visual.simulate_input("Retained draft");
    let g = open_review(&app, &mut visual, &rx);
    visual.simulate_keystrokes("enter");
    assert!(!matches!(
        rx.try_recv(),
        Ok(Command::BlockUser(C::Confirm { .. }))
    ));
    visual.update(|w, cx| {
        if w.has_active_dialog(cx) {
            w.click("cancel-block-user", cx);
        }
    });
    while let Ok(cmd) = rx.try_recv() {
        assert!(matches!(cmd,Command::BlockUser(C::Cancel{chat_id:11,generation})if generation==g));
    }
    let g = open_review(&app, &mut visual, &rx);
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| assert!(!w.has_active_dialog(cx)));
    assert!(
        matches!(rx.try_recv(),Ok(Command::BlockUser(C::Cancel{chat_id:11,generation}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    let g = open_review(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        w.click("confirm-block-user", cx);
        w.render_frame(cx);
        assert!(w.find("block-user-pending").visible());
        assert!(w.try_find("confirm-block-user").is_none());
        assert!(w.try_find("block-user-result").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BlockUser(C::Confirm{chat_id:11,generation,reviewed}))if generation==g && reviewed==person())
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(E::Result {
                    chat_id: 22,
                    generation: g,
                    outcome: Outcome::Verified,
                }),
                w,
                cx,
            );
            v.receive(
                Event::BlockUser(E::Result {
                    chat_id: 11,
                    generation: g + 1,
                    outcome: Outcome::Verified,
                }),
                w,
                cx,
            );
            // TDLib local optimistic chat projection cannot establish success.
            let mut c = chat(11, true);
            c.can_block_user = false;
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("block-user-pending").visible());
        assert!(w.try_find("block-user-result").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(E::Result {
                    chat_id: 11,
                    generation: g,
                    outcome: Outcome::Verified,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("block-user-result").visible());
        assert!(w.try_find("block-user-pending").is_none());
        w.click("cancel-block-user", cx);
        assert_eq!(app.read(cx).conversation.draft(11), "Retained draft");
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn hidden_dispatched_block_does_not_offer_unblock_during_verification_or_leak_after_auth(
    cx: &mut TestAppContext,
) {
    use telegram_core::blocked::{BlockedCommand as BC, BlockedEvent as BE};
    use telegram_core::settings::{SettingsCommand as SC, SettingsEvent as SE};
    let (app, mut visual, rx) = active(cx);
    let g = open_review(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        w.click("confirm-block-user", cx);
        w.render_frame(cx);
        w.click("cancel-block-user", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BlockUser(C::Confirm{chat_id:11,generation,..}))if generation==g)
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::BlockUser(C::Cancel{chat_id:11,generation}))if generation==g)
    );
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_settings(w, cx)));
    let Ok(Command::Settings(SC::Browse { generation: sg })) = rx.try_recv() else {
        panic!("settings")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-blocked-tab", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Blocked{generation,action:BC::Browse}))if generation==sg)
    );
    visual.update(|w, cx| {
        let row = person();
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Blocked {
                    generation: sg,
                    event: BE::Page {
                        revision: 3,
                        rows: vec![row],
                        loading: false,
                        more: false,
                        unavailable: 0,
                        stale: false,
                        truncated: false,
                        error: None,
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            w.find(("unblock-user", 771112233u64)).disabled(),
            Some(true)
        );
        w.click(("unblock-user", 771112233u64), cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).settings.visible());
        assert!(!w.has_active_dialog(cx));
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(E::Review {
                    chat_id: 11,
                    generation: g,
                    identity: person(),
                }),
                w,
                cx,
            );
            v.receive(
                Event::BlockUser(E::Result {
                    chat_id: 11,
                    generation: g,
                    outcome: Outcome::Unverified("Prior session".into()),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("block-user-result").is_none());
        assert!(w.try_find("confirm-block-user").is_none());
        assert!(w.find("account-submit").visible());
    });
    assert!(rx.try_recv().is_err());
}
