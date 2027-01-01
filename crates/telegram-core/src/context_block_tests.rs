use super::*;
use crate::blocked::{BlockUserCommand as C, BlockUserEvent as E, Identity, Outcome, Sender};
const CHAT: i64 = 42;
const USER: i64 = 7711;
fn person(user: i64, name: &str) -> Value {
    json!({"@type":"user","id":user,"first_name":name,"last_name":"Fixture","have_access":true,
        "is_support":false,"type":{"@type":"userTypeRegular"},
        "usernames":{"active_usernames":["person_fixture"]},"phone_number":"PRIVATE_PHONE"})
}
fn private(user: i64, block: Value) -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Person Fixture","type":{"@type":"chatTypePrivate","user_id":user},
        "block_list":block,"has_protected_content":false,"permissions":{"can_send_basic_messages":true}})
}
fn user_update(s: &mut State, user: Value) {
    s.consume(json!({"@type":"updateUser","user":user}))
}
fn setup(chat: Value, user: Value, own: Option<i64>) -> State {
    let mut s = ready();
    if let Some(own) = own {
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":own}}));
    }
    user_update(&mut s, user);
    s.consume(json!({"@type":"updateNewChat","chat":chat}));
    s.command(Command::OpenChat(CHAT));
    s.requests.clear();
    s.events.clear();
    s
}
fn valid() -> State {
    setup(
        private(USER, Value::Null),
        person(USER, "Alice"),
        Some(9991),
    )
}
fn review(s: &mut State, generation: u64) -> Identity {
    s.command(Command::BlockUser(C::Review {
        chat_id: CHAT,
        generation,
    }));
    reply(s, "getChat", private(USER, Value::Null));
    let request = s.requests.iter().find(|r| r["@type"] == "getUser").unwrap();
    assert_eq!(request["user_id"], USER);
    reply(s, "getUser", person(USER, "Alice"));
    match s.events.back() {
        Some(Event::BlockUser(E::Review {
            chat_id: CHAT,
            generation: g,
            identity,
        })) if *g == generation => identity.clone(),
        _ => panic!("missing native-reviewed user"),
    }
}
fn confirm(s: &mut State, generation: u64, identity: Identity) {
    s.command(Command::BlockUser(C::Confirm {
        chat_id: CHAT,
        generation,
        reviewed: identity,
    }));
    reply(s, "getChat", private(USER, Value::Null));
}
fn roster(s: &mut State, ids: &[i64]) {
    let req = dispatch(s, "getBlockedMessageSenders");
    assert_eq!(req["block_list"]["@type"], "blockListMain");
    assert_eq!(req["offset"], 0);
    assert_eq!(req["limit"], 100);
    wire_reply(
        s,
        &req,
        json!({"@type":"messageSenders","total_count":ids.len(),"senders":ids.iter().map(|id|json!({"@type":"messageSenderUser","user_id":id})).collect::<Vec<_>>()}),
    );
    if !ids.is_empty() {
        let terminal = dispatch(s, "getBlockedMessageSenders");
        assert_eq!(terminal["offset"], ids.len());
        wire_reply(
            s,
            &terminal,
            json!({"@type":"messageSenders","total_count":0,"senders":[]}),
        );
    }
}
fn queue(s: &mut State, generation: u64) {
    let identity = review(s, generation);
    assert_eq!(identity.sender, Sender::User(USER));
    confirm(s, generation, identity);
    roster(s, &[123]);
    reply(s, "getUser", person(USER, "Alice"));
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "setMessageSenderBlockList")
        .unwrap();
    assert_eq!(
        req["sender_id"],
        json!({"@type":"messageSenderUser","user_id":USER})
    );
    assert_eq!(req["block_list"], json!({"@type":"blockListMain"}));
}
fn result(s: &State, generation: u64) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::BlockUser(E::Result {
            chat_id: CHAT,
            generation: g,
            outcome,
        }) if *g == generation => Some(outcome),
        _ => None,
    })
}
fn writes(s: &State) -> usize {
    s.requests
        .iter()
        .filter(|r| r["@type"] == "setMessageSenderBlockList")
        .count()
}

#[test]
fn contextual_block_has_exact_user_review_fresh_checks_and_two_server_presence_scans() {
    let mut s = valid();
    assert_eq!(s.access.block_user_candidate(CHAT), Some(USER));
    let identity = review(&mut s, 1);
    assert_eq!(identity.name, "Alice Fixture");
    assert_eq!(identity.username.as_deref(), Some("person_fixture"));
    assert!(!format!("{identity:?}").contains("PRIVATE_PHONE"));
    assert_eq!(writes(&s), 0);
    confirm(&mut s, 1, identity);
    assert_eq!(writes(&s), 0);
    roster(&mut s, &[123]);
    assert_eq!(writes(&s), 0);
    reply(&mut s, "getUser", person(USER, "Alice"));
    let wire = dispatch(&mut s, "setMessageSenderBlockList");
    assert_eq!(
        wire["sender_id"],
        json!({"@type":"messageSenderUser","user_id":USER})
    );
    assert_eq!(wire["block_list"], json!({"@type":"blockListMain"}));
    assert!(result(&s, 1).is_none());
    s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListMain"}}));
    assert!(result(&s, 1).is_none()); // local optimistic update
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(result(&s, 1).is_none());
    roster(&mut s, &[USER, 123]);
    assert!(result(&s, 1).is_none());
    roster(&mut s, &[USER, 123]);
    assert_eq!(result(&s, 1), Some(&Outcome::Verified));
    assert!(s.access.block_user_candidate(CHAT).is_none());
    assert!(s.requests.iter().all(|r| !matches!(
        kind(r),
        "deleteMessages" | "reportChat" | "blockMessageSenderFromReplies"
    )));
}
#[test]
fn no_review_for_self_unknown_service_bot_support_secret_or_existing_story_block() {
    let mut cases = vec![
        (
            private(USER, Value::Null),
            person(USER, "Alice"),
            Some(USER),
        ),
        (private(USER, Value::Null), person(USER, "Alice"), None),
        (
            private(777000, Value::Null),
            person(777000, "Notifications"),
            Some(9991),
        ),
        (
            private(USER, json!({"@type":"blockListStories"})),
            person(USER, "Alice"),
            Some(9991),
        ),
        (
            private(USER, json!({"@type":"blockListMain"})),
            person(USER, "Alice"),
            Some(9991),
        ),
    ];
    for (field, value) in [
        ("have_access", json!(false)),
        ("is_support", json!(true)),
        ("is_support", Value::Null),
        ("type", json!({"@type":"userTypeBot"})),
        ("type", json!({"@type":"userTypeDeleted"})),
    ] {
        let mut u = person(USER, "Alice");
        u[field] = value;
        cases.push((private(USER, Value::Null), u, Some(9991)));
    }
    for t in [
        json!({"@type":"chatTypeSecret","user_id":USER,"secret_chat_id":9}),
        json!({"@type":"chatTypeSupergroup","supergroup_id":USER,"is_channel":false}),
    ] {
        let mut c = private(USER, Value::Null);
        c["type"] = t;
        cases.push((c, person(USER, "Alice"), Some(9991)));
    }
    let mut malformed = private(USER, Value::Null);
    malformed["block_list"] = json!({"@type":"unknownBlockList"});
    cases.push((malformed, person(USER, "Alice"), Some(9991)));
    for (chat, user, own) in cases {
        let mut s = setup(chat, user, own);
        assert!(s.access.block_user_candidate(CHAT).is_none());
        s.command(Command::BlockUser(C::Review {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
        assert!(s.requests.is_empty());
    }
}
#[test]
fn explicit_cancel_stale_review_duplicate_and_already_present_roster_never_write() {
    let mut s = valid();
    let identity = review(&mut s, 1);
    s.command(Command::BlockUser(C::Cancel {
        chat_id: CHAT,
        generation: 1,
    }));
    s.command(Command::BlockUser(C::Confirm {
        chat_id: CHAT,
        generation: 1,
        reviewed: identity,
    }));
    assert_eq!(writes(&s), 0);
    assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
    let mut s = valid();
    let mut wrong = review(&mut s, 1);
    wrong.name = "Changed".into();
    s.command(Command::BlockUser(C::Confirm {
        chat_id: CHAT,
        generation: 1,
        reviewed: wrong,
    }));
    assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
    assert_eq!(writes(&s), 0);
    let mut s = valid();
    let identity = review(&mut s, 1);
    s.command(Command::BlockUser(C::Confirm {
        chat_id: CHAT,
        generation: 1,
        reviewed: identity.clone(),
    }));
    s.command(Command::BlockUser(C::Confirm {
        chat_id: CHAT,
        generation: 1,
        reviewed: identity,
    }));
    assert_eq!(
        s.requests
            .iter()
            .filter(|r| r["@type"] == "getChat")
            .count(),
        1
    );
    reply(&mut s, "getChat", private(USER, Value::Null));
    roster(&mut s, &[USER]);
    assert_eq!(writes(&s), 0);
    assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
    let mut s = valid();
    let identity = review(&mut s, 1);
    confirm(&mut s, 1, identity);
    roster(&mut s, &[123]);
    reply(&mut s, "getUser", person(USER, "Changed"));
    assert_eq!(writes(&s), 0);
    assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
}
#[test]
fn exact_queued_block_cancels_on_identity_scope_or_auth_and_late_ack_cannot_settle() {
    for change in [
        "name", "block", "story", "chat", "settings", "search", "auth", "signout", "shutdown",
        "closed", "cancel",
    ] {
        let mut s = valid();
        queue(&mut s, 1);
        let wire = s
            .requests
            .iter()
            .find(|r| r["@type"] == "setMessageSenderBlockList")
            .unwrap()
            .clone();
        match change {
            "name"=>user_update(&mut s,person(USER,"Changed")),
            "block"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListMain"}})),
            "story"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListStories"}})),
            "chat"=>s.command(Command::OpenChat(92)),
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "search"=>s.command(Command::SearchMessages{generation:1,chat_id:CHAT,filter:crate::MessageSearchFilter::All,query:"a".into(),from_message_id:0}),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "signout"=>s.command(Command::SignOut),
            "shutdown"=>s.interrupt_sign_out(),
            "closed"=>authorize(&mut s,"authorizationStateClosed"),
            "cancel"=>s.command(Command::BlockUser(C::Cancel{chat_id:CHAT,generation:1})),
            _=>unreachable!()
        }
        assert_eq!(writes(&s), 0, "{change}");
        assert!(
            matches!(result(&s, 1), Some(Outcome::Rejected(_))),
            "{change}"
        );
        wire_reply(&mut s, &wire, json!({"@type":"ok"}));
        assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
        assert!(
            !s.requests
                .iter()
                .any(|r| r["@type"] == "getBlockedMessageSenders")
        );
    }
}
#[test]
fn dispatched_block_retains_exact_owner_across_chat_and_optimistic_identity_but_auth_closure_is_unknown()
 {
    let mut s = valid();
    queue(&mut s, 1);
    let wire = dispatch(&mut s, "setMessageSenderBlockList");
    s.command(Command::OpenChat(92));
    user_update(&mut s, person(USER, "Changed"));
    assert!(result(&s, 1).is_none());
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    roster(&mut s, &[USER]);
    roster(&mut s, &[USER]);
    assert_eq!(result(&s, 1), Some(&Outcome::Verified));
    let mut s = valid();
    queue(&mut s, 1);
    let wire = dispatch(&mut s, "setMessageSenderBlockList");
    s.command(Command::SignOut);
    assert!(matches!(result(&s, 1), Some(Outcome::Unverified(_))));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "getBlockedMessageSenders")
    );
}
#[test]
fn native_error_missing_presence_drifting_roster_or_timeout_never_verify_or_retry() {
    for case in ["error", "unknown", "absent", "drift", "timeout"] {
        let mut s = valid();
        queue(&mut s, 1);
        let wire = dispatch(&mut s, "setMessageSenderBlockList");
        let native = match case {
            "error" => json!({"@type":"error","code":403,"message":"EXAMPLE"}),
            "unknown" => json!({"@type":"messageSenders","total_count":0,"senders":[]}),
            _ => json!({"@type":"ok"}),
        };
        wire_reply(&mut s, &wire, native);
        match case {
            "absent" => roster(&mut s, &[123]),
            "drift" => {
                roster(&mut s, &[USER, 123]);
                roster(&mut s, &[USER, 456]);
            }
            "timeout" => {
                s.tick_settings(std::time::Instant::now() + std::time::Duration::from_secs(60))
            }
            _ => {}
        }
        if case == "error" {
            assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))))
        } else {
            assert!(
                matches!(result(&s, 1), Some(Outcome::Unverified(_))),
                "{case}"
            )
        }
        assert_eq!(writes(&s), 0);
    }
}

#[test]
fn dispatched_context_block_reserves_main_list_mutation_while_settings_reads_it() {
    use crate::{
        blocked::{BlockedCommand as BC, BlockedEvent as BE},
        settings::{SettingsCommand as SC, SettingsEvent as SE},
    };
    let mut s = valid();
    queue(&mut s, 1);
    let wire = dispatch(&mut s, "setMessageSenderBlockList");
    s.command(Command::Settings(SC::Browse { generation: 1 }));
    for method in ["getMe", "getActiveSessions", "getBusinessConnectedBot"] {
        reply(&mut s, method, json!({"@type":"error","code":404}));
    }
    s.command(Command::Settings(SC::Blocked {
        generation: 1,
        action: BC::Browse,
    }));
    reply(
        &mut s,
        "getBlockedMessageSenders",
        json!({"@type":"messageSenders","total_count":1,"senders":[{"@type":"messageSenderUser","user_id":123}]}),
    );
    reply(&mut s, "getUser", person(123, "Other"));
    let (revision, other) = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::Blocked {
                generation: 1,
                event:
                    BE::Page {
                        revision,
                        rows,
                        loading: false,
                        ..
                    },
            }) => rows.first().map(|r| (*revision, r.clone())),
            _ => None,
        })
        .unwrap();
    s.command(Command::Settings(SC::Blocked {
        generation: 1,
        action: BC::Unblock {
            revision,
            reviewed: other,
        },
    }));
    assert!(matches!(
        s.events.back(),
        Some(Event::Settings(SE::Blocked {
            generation: 1,
            event: BE::Changed {
                sender: Sender::User(123),
                outcome: Outcome::Rejected(_),
                ..
            }
        }))
    ));
    assert!(result(&s, 1).is_none());
    assert_eq!(writes(&s), 0);
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    roster(&mut s, &[USER, 123]);
    roster(&mut s, &[USER, 123]);
    assert_eq!(result(&s, 1), Some(&Outcome::Verified));
    assert!(
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Settings(SE::Blocked {
                    generation: 1,
                    event: BE::Page { rows, stale, .. },
                }) => Some(*stale && rows.iter().all(|r| r.sender != Sender::User(USER))),
                _ => None,
            })
            .unwrap(),
        "retained Settings roster must be refreshed, not optimistically updated"
    );
    assert_eq!(writes(&s), 0);
}

#[test]
fn opening_saved_contacts_withdraws_only_unsent_block_and_owner_change_settles_wire_unknown() {
    let mut s = valid();
    queue(&mut s, 1);
    let queued = s
        .requests
        .iter()
        .find(|q| kind(q) == "setMessageSenderBlockList")
        .unwrap()
        .clone();
    s.command(Command::Contacts(crate::contact::ContactCommand::Browse {
        generation: 1,
        query: String::new(),
    }));
    assert_eq!(writes(&s), 0);
    assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
    wire_reply(&mut s, &queued, json!({"@type":"ok"}));
    assert!(matches!(result(&s, 1), Some(Outcome::Rejected(_))));
    assert!(s.requests.iter().any(|q| kind(q) == "getContacts"));
    assert!(
        !s.requests
            .iter()
            .any(|q| kind(q) == "getBlockedMessageSenders")
    );

    let mut s = valid();
    queue(&mut s, 1);
    let wire = dispatch(&mut s, "setMessageSenderBlockList");
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":9992}}));
    assert!(matches!(result(&s, 1), Some(Outcome::Unverified(_))));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(matches!(result(&s, 1), Some(Outcome::Unverified(_))));
    assert!(
        !s.requests
            .iter()
            .any(|q| kind(q) == "getBlockedMessageSenders")
    );
}

#[test]
fn dispatched_block_change_blocks_own_profile_review_until_settlement() {
    use crate::{
        self_profile::{Command as PC, Event as PE, Field},
        settings::{SettingsCommand as S, SettingsEvent as SE},
    };
    let mut s = valid();
    let identity = review(&mut s, 1);
    confirm(&mut s, 1, identity);
    roster(&mut s, &[]);
    reply(&mut s, "getUser", person(USER, "Alice"));
    let _wire = dispatch(&mut s, "setMessageSenderBlockList");
    s.command(Command::Settings(S::Browse { generation: 1 }));
    assert!(s.context_block_busy());
    let before = s.requests.iter().filter(|r| kind(r) == "getMe").count();
    s.command(Command::Settings(S::SelfProfile {
        generation: 1,
        action: PC::Begin {
            serial: 1,
            field: Field::Bio,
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

#[test]
fn native_nullable_unblocked_chat_still_requires_exact_review_and_identity() {
    let mut native = private(USER, Value::Null);
    native.as_object_mut().unwrap().remove("block_list");
    let mut s = setup(native.clone(), person(USER, "Alice"), Some(9991));
    assert!(s.access.block_user_candidate(CHAT).is_some());
    s.command(Command::BlockUser(C::Review {
        chat_id: CHAT,
        generation: 1,
    }));
    reply(&mut s, "getChat", native);
    reply(&mut s, "getUser", person(USER, "Alice"));
    assert!(matches!(
        s.events.back(),
        Some(Event::BlockUser(E::Review {
            chat_id: CHAT,
            generation: 1,
            ..
        }))
    ));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "toggleChatIsBlocked")
    );
    // Omission of required identity is never synthesized into a review.
    let mut missing_identity = private(USER, Value::Null);
    missing_identity.as_object_mut().unwrap().remove("id");
    missing_identity
        .as_object_mut()
        .unwrap()
        .remove("block_list");
    let mut invalid = setup(missing_identity, person(USER, "Alice"), Some(9991));
    assert!(invalid.access.block_user_candidate(CHAT).is_none());
    invalid.command(Command::BlockUser(C::Review {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(matches!(result(&invalid, 1), Some(Outcome::Rejected(_))));
}
