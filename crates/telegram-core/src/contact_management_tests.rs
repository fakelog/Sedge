use super::*;
use crate::contact::{
    Contact, ContactCommand as DC, ContactEvent as DE, ManageCommand as C, ManageEvent as E,
    ManageOutcome as O, ManageSource, ManagedPerson,
};
const USER: i64 = 7781;
const CHAT: i64 = 42;
fn user(id: i64, saved: bool, name: &str) -> Value {
    json!({"@type":"user","id":id,"first_name":name,"last_name":"Fixture","is_contact":saved,
        "is_support":false,"have_access":true,"type":{"@type":"userTypeRegular"},
        "usernames":{"active_usernames":["ada_fixture"]},"phone_number":"DO_NOT_COPY_PHONE"})
}
fn own(s: &mut State) {
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":9123}}))
}
fn roster(s: &mut State, ids: &[i64]) {
    reply(
        s,
        "getContacts",
        json!({"@type":"users","total_count":ids.len(),"user_ids":ids}),
    );
}
fn row(s: &State) -> Contact {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Contacts(DE::Page {
                generation: 1,
                rows,
                ..
            }) => rows.first().cloned(),
            _ => None,
        })
        .unwrap()
}
fn directory(s: &mut State) {
    s.requests.clear();
    s.command(Command::Contacts(DC::Browse {
        generation: 1,
        query: String::new(),
    }));
    roster(s, &[USER]);
    reply(s, "getUser", user(USER, true, "Ada"));
    assert!(row(s).can_remove);
}
fn saved() -> State {
    let mut s = ready();
    own(&mut s);
    directory(&mut s);
    s
}
fn chat(user_id: i64, block: Value) -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Ada Fixture","type":{"@type":"chatTypePrivate","user_id":user_id},
        "block_list":block,"has_protected_content":false,"permissions":{"can_send_basic_messages":true}})
}
fn private_with(user: Value, chat: Value, own_known: bool) -> State {
    let mut s = ready();
    if own_known {
        own(&mut s);
    }
    s.consume(json!({"@type":"updateUser","user":user}));
    s.consume(json!({"@type":"updateNewChat","chat":chat}));
    s.command(Command::OpenChat(CHAT));
    s.requests.clear();
    s.events.clear();
    s
}
fn private() -> State {
    private_with(user(USER, false, "Ada"), chat(USER, Value::Null), true)
}
fn review(s: &mut State, add: bool, generation: u64) -> ManagedPerson {
    let source = if add {
        ManageSource::PrivateChat { chat_id: CHAT }
    } else {
        ManageSource::Saved {
            directory_generation: 1,
            contact: row(s),
        }
    };
    s.command(Command::ManageContact(C::Review { generation, source }));
    if add {
        reply(s, "getChat", chat(USER, Value::Null))
    }
    reply(s, "getUser", user(USER, !add, "Ada"));
    match s.events.back() {
        Some(Event::ContactManagement(E::Review {
            generation: g,
            person,
            ..
        })) if *g == generation => person.clone(),
        _ => panic!("missing reviewed contact"),
    }
}
fn confirm(s: &mut State, add: bool, g: u64, p: ManagedPerson) {
    s.command(Command::ManageContact(C::Confirm {
        generation: g,
        reviewed: p,
    }));
    if add {
        reply(s, "getChat", chat(USER, Value::Null));
    }
}
fn queue(s: &mut State, add: bool, g: u64) {
    let p = review(s, add, g);
    confirm(s, add, g, p);
    roster(s, if add { &[] } else { &[USER] });
    reply(s, "getUser", user(USER, !add, "Ada"));
}
fn result(s: &State, generation: u64) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::ContactManagement(E::Result {
            generation: g,
            outcome,
            ..
        }) if *g == generation => Some(outcome),
        _ => None,
    })
}
fn writes(s: &State) -> usize {
    s.requests
        .iter()
        .filter(|r| matches!(kind(r), "removeContacts" | "addContact"))
        .count()
}
fn observed(s: &mut State, saved: bool) {
    s.consume(json!({"@type":"updateUser","user":user(USER,saved,"Ada")}));
}

#[test]
fn remove_contact_requires_explicit_review_dispatched_update_ack_and_matching_native_readback() {
    let mut s = saved();
    let p = review(&mut s, false, 1);
    assert_eq!(p.name, "Ada Fixture");
    assert!(!format!("{}", p.name).contains("DO_NOT_COPY_PHONE"));
    assert_eq!(writes(&s), 0);
    confirm(&mut s, false, 1, p);
    assert_eq!(writes(&s), 0);
    roster(&mut s, &[USER]);
    assert_eq!(writes(&s), 0);
    reply(&mut s, "getUser", user(USER, true, "Ada"));
    let req = dispatch(&mut s, "removeContacts");
    assert_eq!(req["user_ids"], json!([USER]));
    observed(&mut s, false);
    assert_eq!(row(&s).user_id, USER, "no optimistic removal");
    assert!(result(&s, 1).is_none());
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    roster(&mut s, &[]);
    assert!(result(&s, 1).is_none());
    reply(&mut s, "getUser", user(USER, false, "Ada"));
    assert_eq!(result(&s, 1), Some(&O::Verified));
    assert!(
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Contacts(DE::Page { rows, .. }) => Some(rows.is_empty()),
                _ => None,
            })
            .unwrap()
    );
    assert!(s.requests.iter().all(|q| !matches!(
        kind(q),
        "createPrivateChat" | "importContacts" | "deleteMessages" | "deleteChatHistory"
    )));
}
#[test]
fn add_contact_uses_only_existing_verified_user_name_no_phone_note_or_share_exception() {
    let mut s = private();
    assert_eq!(s.access.add_contact_candidate(CHAT), Some(USER));
    queue(&mut s, true, 1);
    let req = dispatch(&mut s, "addContact");
    assert_eq!(req["user_id"], USER);
    assert_eq!(
        req["contact"],
        json!({"@type":"importedContact","phone_number":"","first_name":"Ada","last_name":"Fixture","note":null})
    );
    assert_eq!(req["share_phone_number"], false);
    assert!(!req.to_string().contains("DO_NOT_COPY_PHONE"));
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    assert!(result(&s, 1).is_none());
    assert!(
        !s.requests.iter().any(|q| kind(q) == "getContacts"),
        "Ok/cache alone cannot confirm"
    );
    observed(&mut s, true);
    roster(&mut s, &[USER]);
    reply(&mut s, "getUser", user(USER, true, "Ada"));
    assert_eq!(result(&s, 1), Some(&O::Verified));
    assert!(s.access.add_contact_candidate(CHAT).is_none());
    assert!(s.requests.iter().all(|q| !matches!(
        kind(q),
        "createPrivateChat" | "importContacts" | "sharePhoneNumber" | "sendMessage"
    )));
}
#[test]
fn native_ok_without_observed_transition_or_drift_is_not_confirmed_and_never_retried() {
    for mode in [
        "no_update",
        "wrong_roster",
        "wrong_status",
        "identity_drift",
    ] {
        let mut s = saved();
        queue(&mut s, false, 1);
        let req = dispatch(&mut s, "removeContacts");
        if mode != "no_update" {
            observed(&mut s, false);
        }
        wire_reply(&mut s, &req, json!({"@type":"ok"}));
        match mode {
            "no_update" => {
                s.tick_settings(std::time::Instant::now() + std::time::Duration::from_secs(60))
            }
            "wrong_roster" => roster(&mut s, &[USER]),
            "wrong_status" => {
                roster(&mut s, &[]);
                reply(&mut s, "getUser", user(USER, true, "Ada"));
            }
            "identity_drift" => {
                s.consume(json!({"@type":"updateUser","user":user(USER,false,"Changed")}));
            }
            _ => unreachable!(),
        }
        assert!(matches!(result(&s, 1), Some(O::Unverified(_))), "{mode}");
        assert_eq!(writes(&s), 0);
        assert_eq!(row(&s).user_id, USER, "no optimistic roster removal");
    }
}
#[test]
fn exact_queued_removal_cancelled_by_dismiss_identity_or_session_loss_but_drained_owner_settles() {
    for transition in [
        "dismiss",
        "name",
        "membership",
        "signout",
        "owner",
        "auth",
        "shutdown",
        "closed",
        "cancel",
    ] {
        let mut s = saved();
        queue(&mut s, false, 1);
        let req = s
            .requests
            .iter()
            .find(|q| kind(q) == "removeContacts")
            .unwrap()
            .clone();
        match transition {
            "dismiss" => s.command(Command::Contacts(DC::Dismiss { generation: 1 })),
            "name" => s.consume(json!({"@type":"updateUser","user":user(USER,true,"Changed")})),
            "membership" => observed(&mut s, false),
            "signout" => s.command(Command::SignOut),
            "owner" => s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":9124}})),
            "auth" => authorize(&mut s, "authorizationStateWaitPhoneNumber"),
            "shutdown" => s.interrupt_sign_out(),
            "closed" => authorize(&mut s, "authorizationStateClosed"),
            "cancel" => s.command(Command::ManageContact(C::Cancel { generation: 1 })),
            _ => unreachable!(),
        }
        assert_eq!(writes(&s), 0, "{transition}");
        assert!(
            matches!(result(&s, 1), Some(O::Rejected(_))),
            "{transition}"
        );
        wire_reply(&mut s, &req, json!({"@type":"ok"}));
        assert!(matches!(result(&s, 1), Some(O::Rejected(_))));
    }
    let mut s = saved();
    queue(&mut s, false, 1);
    let req = dispatch(&mut s, "removeContacts");
    s.command(Command::Contacts(DC::Dismiss { generation: 1 }));
    observed(&mut s, false);
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    roster(&mut s, &[]);
    reply(&mut s, "getUser", user(USER, false, "Ada"));
    assert_eq!(result(&s, 1), Some(&O::Verified));
    let mut s = saved();
    queue(&mut s, false, 1);
    let req = dispatch(&mut s, "removeContacts");
    s.command(Command::SignOut);
    assert!(matches!(result(&s, 1), Some(O::Unverified(_))));
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    assert!(!s.requests.iter().any(|q| kind(q) == "getContacts"));
}
#[test]
fn private_add_never_offered_to_self_unknown_service_bot_or_blocked_and_stale_scope_cancels_exact_write()
 {
    let mut cases = vec![
        (user(9123, false, "Own"), chat(9123, Value::Null), true),
        (
            user(777000, false, "Service"),
            chat(777000, Value::Null),
            true,
        ),
        (user(USER, true, "Existing"), chat(USER, Value::Null), true),
        (
            user(USER, false, "Ada"),
            chat(USER, json!({"@type":"blockListMain"})),
            true,
        ),
        (
            user(USER, false, "Ada"),
            chat(USER, json!({"@type":"blockListStories"})),
            true,
        ),
        (user(USER, false, "Ada"), chat(USER, Value::Null), false),
    ];
    for (field, value) in [
        ("have_access", json!(false)),
        ("is_support", json!(true)),
        ("is_support", Value::Null),
        ("type", json!({"@type":"userTypeBot"})),
        ("first_name", json!("")),
    ] {
        let mut u = user(USER, false, "Ada");
        u[field] = value;
        cases.push((u, chat(USER, Value::Null), true));
    }
    for (u, c, known) in cases {
        let mut s = private_with(u, c, known);
        assert!(s.access.add_contact_candidate(CHAT).is_none());
        s.command(Command::ManageContact(C::Review {
            generation: 1,
            source: ManageSource::PrivateChat { chat_id: CHAT },
        }));
        assert!(matches!(result(&s, 1), Some(O::Rejected(_))));
        assert!(s.requests.is_empty());
    }
    for change in ["chat", "settings", "story", "name", "cancel"] {
        let mut s = private();
        queue(&mut s, true, 1);
        match change{
            "chat"=>s.command(Command::OpenChat(92)),
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "story"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListStories"}})),
            "name"=>s.consume(json!({"@type":"updateUser","user":user(USER,false,"Changed")})),
            "cancel"=>s.command(Command::ManageContact(C::Cancel{generation:1})),
            _=>unreachable!()
        }
        assert_eq!(writes(&s), 0);
        assert!(matches!(result(&s, 1), Some(O::Rejected(_))), "{change}");
    }
}
#[test]
fn preflight_native_roster_and_identity_must_match_and_duplicate_confirmation_does_not_mutate_twice()
 {
    for add in [false, true] {
        let mut s = if add { private() } else { saved() };
        let p = review(&mut s, add, 1);
        confirm(&mut s, add, 1, p.clone());
        s.command(Command::ManageContact(C::Confirm {
            generation: 1,
            reviewed: p,
        }));
        assert_eq!(
            s.requests
                .iter()
                .filter(|r| kind(r) == "getContacts")
                .count(),
            1
        );
        // Opposite roster membership invalidates the review before any write.
        roster(&mut s, if add { &[USER] } else { &[] });
        assert!(matches!(result(&s, 1), Some(O::Rejected(_))));
        assert_eq!(writes(&s), 0);
        let mut s = if add { private() } else { saved() };
        let p = review(&mut s, add, 1);
        confirm(&mut s, add, 1, p);
        roster(&mut s, if add { &[] } else { &[USER] });
        reply(&mut s, "getUser", user(USER, !add, "Changed"));
        assert!(matches!(result(&s, 1), Some(O::Rejected(_))));
        assert_eq!(writes(&s), 0);
    }
}
#[test]
fn saved_contact_change_is_account_scoped_while_forum_topic_remains_open() {
    let mut s = loaded_forum();
    let key = crate::forum::ConversationKey::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, key, 2);
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[]}),
    );
    own(&mut s);
    directory(&mut s);
    queue(&mut s, false, 1);
    let req = dispatch(&mut s, "removeContacts");
    observed(&mut s, false);
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    roster(&mut s, &[]);
    reply(&mut s, "getUser", user(USER, false, "Ada"));
    assert_eq!(result(&s, 1), Some(&O::Verified));
    assert_eq!(last_forum_history(&s).0, key);
    assert!(s.forum.active());
    assert!(s.requests.iter().all(|q| kind(q) != "createPrivateChat"));
}

#[test]
fn one_person_mutation_owner_blocks_competing_review_until_exact_settlement() {
    use crate::blocked::{BlockUserCommand as BC, BlockUserEvent as BE, Outcome as BO};
    let mut s = private();
    assert_eq!(s.access.block_user_candidate(CHAT), Some(USER));
    s.command(Command::BlockUser(BC::Review {
        chat_id: CHAT,
        generation: 1,
    }));
    s.command(Command::ManageContact(C::Review {
        generation: 1,
        source: ManageSource::PrivateChat { chat_id: CHAT },
    }));
    assert!(matches!(result(&s, 1), Some(O::Rejected(_))));
    assert_eq!(
        s.requests.iter().filter(|r| kind(r) == "getChat").count(),
        1
    );
    s.command(Command::BlockUser(BC::Cancel {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.requests.is_empty());
    queue(&mut s, true, 2);
    let req = dispatch(&mut s, "addContact");
    s.command(Command::BlockUser(BC::Review {
        chat_id: CHAT,
        generation: 2,
    }));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::BlockUser(BE::Result {
            chat_id: CHAT,
            generation: 2,
            outcome: BO::Rejected(_)
        })
    )));
    assert!(
        !s.requests
            .iter()
            .any(|r| matches!(kind(r), "getChat" | "setMessageSenderBlockList"))
    );
    observed(&mut s, true);
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    roster(&mut s, &[USER]);
    reply(&mut s, "getUser", user(USER, true, "Ada"));
    assert_eq!(result(&s, 2), Some(&O::Verified));
    // The identity belongs to the original account and exact private chat.
    // Once the change settles, a separately reviewed block may start.
    s.command(Command::BlockUser(BC::Review {
        chat_id: CHAT,
        generation: 3,
    }));
    assert_eq!(
        s.requests.iter().filter(|r| kind(r) == "getChat").count(),
        1
    );
}

#[test]
fn malformed_account_identity_cannot_offer_either_person_change() {
    let mut s = private();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"value":9123}}));
    assert!(s.profile_identity_blocked());
    assert!(s.access.add_contact_candidate(CHAT).is_none());
    assert!(s.access.block_user_candidate(CHAT).is_none());
    // Main's profile identity guard is permanent for this worker.
    // A subsequent Ready or my_id event cannot make the old actor usable.
    own(&mut s);
    authorize(&mut s, "authorizationStateReady");
    assert!(s.profile_identity_blocked());
    assert!(s.access.add_contact_candidate(CHAT).is_none());
    assert!(s.access.block_user_candidate(CHAT).is_none());
}

#[test]
fn dispatched_contact_change_blocks_own_profile_review_until_settlement() {
    use crate::{
        self_profile::{Command as PC, Event as PE, Field},
        settings::{SettingsCommand as S, SettingsEvent as SE},
    };
    let mut s = private();
    queue(&mut s, true, 1);
    let _wire = dispatch(&mut s, "addContact");
    s.command(Command::Settings(S::Browse { generation: 1 }));
    assert!(s.contact_management_busy());
    let before = s.requests.iter().filter(|r| kind(r) == "getMe").count();
    s.command(Command::Settings(S::SelfProfile {
        generation: 1,
        action: PC::Begin {
            serial: 1,
            field: Field::Name,
        },
    }));
    assert_eq!(
        s.requests.iter().filter(|r| kind(r) == "getMe").count(),
        before
    );
    assert!(
        !s.requests
            .iter()
            .any(|r| matches!(kind(r), "setName" | "setBio"))
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Settings(SE::SelfProfile {
            event: PE::Ready {
                serial: 1,
                result: Err(_),
                ..
            },
            ..
        })
    )));
}
