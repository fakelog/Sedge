//! Actual dialogs and list controls, with an isolated command channel.
use super::{Desktop, active, chat};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::WindowExt as _, test::TestWindowExt as _,
};
use telegram_core::{
    AuthStage, ChatList, Command, Event,
    contact::{
        Contact, ContactCommand as CC, ContactEvent as CE, ManageCommand as C, ManageEvent as E,
        ManageOutcome as O, ManageSource, ManagedPerson,
    },
};

pub(super) fn person() -> ManagedPerson {
    ManagedPerson {
        user_id: 7711,
        first_name: "Ada".into(),
        last_name: "Fixture".into(),
        name: "Ada Fixture".into(),
        username: Some("ada_fixture".into()),
    }
}
pub(super) fn contact() -> Contact {
    let p = person();
    Contact {
        user_id: p.user_id,
        name: p.name,
        username: p.username,
        can_remove: true,
    }
}
pub(super) fn page(g: u64, rows: Vec<Contact>) -> Event {
    Event::Contacts(CE::Page {
        generation: g,
        rows,
        more: false,
        truncated: false,
        unavailable: 0,
    })
}
pub(super) fn review(g: u64, source: ManageSource) -> Event {
    Event::ContactManagement(E::Review {
        generation: g,
        source,
        person: person(),
    })
}
fn result(g: u64, source: ManageSource, outcome: O) -> Event {
    Event::ContactManagement(E::Result {
        generation: g,
        source,
        outcome,
    })
}
fn open_manage(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) -> u64 {
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_contacts(w, cx)));
    let Ok(Command::Contacts(CC::Browse { generation: g, .. })) = rx.try_recv() else {
        panic!("contacts list")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(page(g, vec![contact()]), w, cx));
        w.render_frame(cx);
        w.click("toggle-contact-management", cx);
        w.render_frame(cx);
        assert!(w.find(("contact-row", 7711u64)).visible());
    });
    assert!(rx.try_recv().is_err());
    g
}
fn pick_remove(
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    g: u64,
) -> (u64, ManageSource) {
    visual.update(|w, cx| w.click(("contact-row", 7711u64), cx));
    let Ok(Command::ManageContact(C::Review { generation, source })) = rx.try_recv() else {
        panic!("explicit reviewed remove, never open chat")
    };
    assert!(
        source
            == ManageSource::Saved {
                directory_generation: g,
                contact: contact()
            }
    );
    assert!(rx.try_recv().is_err());
    (generation, source)
}
#[gpui_kit::test]
fn saved_removal_needs_the_exact_review_and_deliberate_click(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("retained draft");
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    let g = open_manage(&app, &mut visual, &rx);
    let (m, source) = pick_remove(&mut visual, &rx, g);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m + 1, source.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("confirm-contact-management").is_none());
        app.update(cx, |v, cx| v.receive(review(m, source.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.find("confirm-contact-management").visible());
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "Enter never removes a person");
    visual.update(|w, cx| w.click("cancel-contact-management", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Cancel{generation}))if generation==m)
    );
    let (m2, source) = pick_remove(&mut visual, &rx, g);
    assert!(m2 > m);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m2, source.clone()), w, cx));
        w.render_frame(cx);
        w.click("confirm-contact-management", cx);
        w.render_frame(cx);
        assert!(w.find("contact-management-pending").visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Confirm{generation,reviewed}))if generation==m2&&reviewed==person())
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(result(m, source.clone(), O::Verified), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("contact-management-pending").visible());
        app.update(cx, |v, cx| {
            v.receive(page(g, vec![]), w, cx);
            v.receive(result(m2, source, O::Verified), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("contact-management-result").visible());
        w.click("cancel-contact-management", cx);
        w.render_frame(cx);
        assert!(w.find("contact-search").visible());
        assert!(w.try_find(("contact-row", 7711u64)).is_none());
        app.update(cx, |v, cx| {
            assert_eq!(v.conversation.chat_id, Some(11));
            assert_eq!(v.composer.read(cx).value().as_ref(), "retained draft");
        });
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn uncertain_removal_requires_explicit_refresh_and_late_auth_callbacks_are_hidden(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    let g = open_manage(&app, &mut visual, &rx);
    let (m, source) = pick_remove(&mut visual, &rx, g);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m, source.clone()), w, cx));
        w.render_frame(cx);
        w.click("confirm-contact-management", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ManageContact(C::Confirm { .. }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    m,
                    source.clone(),
                    O::Unverified("Contact change could not be verified.".into()),
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-management-result").visible());
        w.click("cancel-contact-management", cx);
        w.render_frame(cx);
        assert!(w.try_find(("contact-row", 7711u64)).is_none());
        assert!(w.find("contact-search").visible());
    });
    assert!(
        rx.try_recv().is_err(),
        "unknown outcome must not automatically retry"
    );
    visual.update(|w, cx| w.click("contact-search", cx));
    let Ok(Command::Contacts(CC::Browse { generation: g2, .. })) = rx.try_recv() else {
        panic!("explicit refresh")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(page(g2, vec![contact()]), w, cx));
        w.render_frame(cx);
    });
    let (m2, source2) = pick_remove(&mut visual, &rx, g2);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m2, source2.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.find("confirm-contact-management").visible());
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
            v.receive(review(m2, source2.clone()), w, cx);
            v.receive(result(m2, source2, O::Verified), w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-contact-management").is_none());
        assert!(w.try_find("contact-management-result").is_none());
        assert!(!w.has_active_dialog(cx));
    });
}
#[gpui_kit::test]
fn add_is_contextual_and_settings_cancels_pending_without_retargeting(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("unsent draft");
    visual.update(|w, cx| w.click("chat-actions", cx));
    let Ok(Command::InspectChatOrganization { generation, .. }) = rx.try_recv() else {
        panic!()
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
        assert!(w.try_find("add-contact-action").is_none());
        w.close_dialog(cx);
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_add_contact = true;
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    let Ok(Command::InspectChatOrganization { generation, .. }) = rx.try_recv() else {
        panic!()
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
        w.click("add-contact-action", cx);
    });
    let Ok(Command::ManageContact(C::Review {
        generation: m,
        source,
    })) = rx.try_recv()
    else {
        panic!("review")
    };
    assert!(source == ManageSource::PrivateChat { chat_id: 11 });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m, source.clone()), w, cx));
        w.render_frame(cx);
        w.click("confirm-contact-management", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Confirm{generation,reviewed}))if generation==m&&reviewed==person())
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("contact-management-pending").visible());
        w.click("cancel-contact-management", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("contact-management-pending").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                result(m, source, O::Unverified("Not confirmed".into())),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("contact-management-result").is_none());
        app.update(cx, |v, cx| {
            assert!(v.settings.visible());
            assert_eq!(v.composer.read(cx).value().as_ref(), "unsent draft");
        });
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Cancel{generation}))if generation==m)
    );
    while let Ok(c) = rx.try_recv() {
        assert!(!matches!(
            c,
            Command::ManageContact(C::Review { .. } | C::Confirm { .. })
        ));
    }
}

#[gpui_kit::test]
fn account_contact_review_keeps_open_topic_and_both_drafts(cx: &mut TestAppContext) {
    use telegram_core::forum::{ConversationKey, ForumEvent};
    let (app, mut visual, rx) = super::enter_writable_forum(cx);
    let key = ConversationKey::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(ForumEvent::WriteAccess {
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
    visual.simulate_input("unsent topic draft");
    assert!(rx.try_recv().is_err());
    let g = open_manage(&app, &mut visual, &rx);
    let (m, source) = pick_remove(&mut visual, &rx, g);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m, source.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.find("confirm-contact-management").visible());
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "hidden topic composer and review do not act on Enter"
    );
    visual.update(|w, cx| w.click("confirm-contact-management", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Confirm{generation,..}))if generation==m)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, vec![]), w, cx);
            v.receive(result(m, source, O::Verified), w, cx);
        });
        w.render_frame(cx);
        w.click("cancel-contact-management", cx);
        app.update(cx, |v, cx| v.close_contact_view(w, cx, true));
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            assert!(v.forum_view.active());
            assert_eq!(v.conversation.draft(11), "Ordinary chat draft");
            assert_eq!(
                v.forum_view
                    .topic
                    .as_ref()
                    .unwrap()
                    .editor
                    .read(cx)
                    .value()
                    .as_ref(),
                "unsent topic draft"
            );
        });
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Contacts(CC::Dismiss{generation}))if generation==g));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn grouped_person_actions_do_not_offer_second_mutation_while_first_is_pending(
    cx: &mut TestAppContext,
) {
    use telegram_core::blocked::{
        BlockUserCommand as BC, BlockUserEvent as BE, Identity, Outcome as BO, PeerKind, Sender,
    };
    use telegram_core::drafts::{DraftCommand, DraftEvent, DraftSnapshot};
    let (app, mut visual, rx) = active(cx);
    let draft_key = crate::private_drafts::chat_key(11);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PrivateDrafts(DraftEvent::Status {
                    generation: 0,
                    result: Ok(DraftSnapshot {
                        enabled: true,
                        values: vec![],
                    }),
                }),
                w,
                cx,
            )
        })
    });
    visual.simulate_input("retained message");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    let Ok(Command::PrivateDrafts(DraftCommand::Write {
        generation: 0,
        key,
        revision,
        draft: Some(draft),
    })) = rx.try_recv()
    else {
        panic!("committed edit retained locally")
    };
    assert_eq!(key, draft_key);
    assert_eq!(draft.text, "retained message");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PrivateDrafts(DraftEvent::Written {
                    generation: 0,
                    key,
                    revision,
                    result: Ok(()),
                }),
                w,
                cx,
            )
        })
    });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_add_contact = true;
            c.can_block_user = true;
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
    });
    let open = |visual: &mut VisualTestContext, expect_add: bool, expect_block: bool| {
        visual.update(|w, cx| w.click("chat-actions", cx));
        let Ok(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation,
        }) = rx.try_recv()
        else {
            panic!("chat action review")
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
            assert_eq!(w.try_find("add-contact-action").is_some(), expect_add);
            assert_eq!(w.try_find("block-user-action").is_some(), expect_block);
        });
    };
    open(&mut visual, true, true);
    visual.update(|w, cx| w.click("add-contact-action", cx));
    let Ok(Command::ManageContact(C::Review {
        generation: m,
        source,
    })) = rx.try_recv()
    else {
        panic!("one contact review")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(review(m, source.clone()), w, cx));
        w.render_frame(cx);
        w.click("confirm-contact-management", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Confirm{generation,..}))if generation==m)
    );
    visual.update(|w, cx| w.click("cancel-contact-management", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::ManageContact(C::Cancel{generation}))if generation==m)
    );
    open(&mut visual, false, false);
    visual.update(|w, cx| {
        w.close_dialog(cx);
        app.update(cx, |v, cx| {
            v.receive(
                result(m, source, O::Rejected("Cancelled before submission".into())),
                w,
                cx,
            )
        });
    });
    open(&mut visual, true, true);
    visual.update(|w, cx| w.click("block-user-action", cx));
    let Ok(Command::BlockUser(BC::Review {
        chat_id: 11,
        generation: b,
    })) = rx.try_recv()
    else {
        panic!("separate block review")
    };
    let identity = Identity {
        sender: Sender::User(7711),
        name: "Ada Fixture".into(),
        username: Some("ada_fixture".into()),
        kind: PeerKind::Person,
        supergroup_id: None,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(BE::Review {
                    chat_id: 11,
                    generation: b,
                    identity,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("confirm-block-user", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BlockUser(BC::Confirm{chat_id:11,generation,..}))if generation==b)
    );
    visual.update(|w, cx| w.click("cancel-block-user", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::BlockUser(BC::Cancel{chat_id:11,generation}))if generation==b)
    );
    open(&mut visual, false, false);
    visual.update(|w, cx| {
        w.close_dialog(cx);
        app.update(cx, |v, cx| {
            v.receive(
                Event::BlockUser(BE::Result {
                    chat_id: 11,
                    generation: b,
                    outcome: BO::Rejected("Cancelled before submission".into()),
                }),
                w,
                cx,
            );
            assert_eq!(v.composer.read(cx).value().as_ref(), "retained message");
        });
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert!(
        rx.try_recv().is_err(),
        "person review and settlement must not rewrite or erase a retained device draft"
    );
}
