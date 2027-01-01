use super::*;
use crate::{
    blocked::{BlockedCommand as C, BlockedEvent as E, Identity, Outcome, Sender},
    settings::{SettingsCommand as SC, SettingsEvent as SE},
};

const USER: i64 = 777;
const CHAT: i64 = -1000000000888;
const OTHER: i64 = 999;
fn sender(s: Sender) -> Value {
    match s {
        Sender::User(user_id) => json!({"@type":"messageSenderUser","user_id":user_id}),
        Sender::Chat(chat_id) => json!({"@type":"messageSenderChat","chat_id":chat_id}),
    }
}
fn page(total: usize, ids: &[Sender]) -> Value {
    json!({"@type":"messageSenders","total_count":total,"senders":ids.iter().copied().map(sender).collect::<Vec<_>>()})
}
fn user(id: i64, name: &str, username: Option<&str>) -> Value {
    json!({"@type":"user","id":id,"first_name":name,"last_name":"Fixture","usernames":{"active_usernames":username.into_iter().collect::<Vec<_>>()},
    "type":{"@type":"userTypeRegular"},"have_access":true,"phone_number":"PRIVATE_PHONE"})
}
fn chat(id: i64, name: &str) -> Value {
    json!({"@type":"chat","id":id,"title":name,"type":{"@type":"chatTypeSupergroup","supergroup_id":888,"is_channel":true}})
}
fn opened() -> State {
    let mut s = ready();
    s.requests.clear();
    s.command(Command::Settings(SC::Browse { generation: 1 }));
    for method in ["getMe", "getActiveSessions", "getBusinessConnectedBot"] {
        reply(&mut s, method, json!({"@type":"error","code":404}));
    }
    s
}
fn command(s: &mut State, action: C) {
    s.command(Command::Settings(SC::Blocked {
        generation: 1,
        action,
    }));
}
fn take(s: &mut State, method: &str) -> Value {
    let ix = s
        .requests
        .iter()
        .position(|r| kind(r) == method)
        .expect("matching request");
    s.requests.remove(ix)
}
fn respond(s: &mut State, req: Value, mut response: Value) {
    response["@extra"] = req["@extra"].clone();
    s.consume(response)
}
fn read_page(s: &mut State, offset: usize, total: usize, ids: &[Sender], limit: usize) {
    let req = take(s, "getBlockedMessageSenders");
    assert_eq!(req["block_list"]["@type"], "blockListMain");
    assert_eq!(req["offset"], offset);
    assert_eq!(req["limit"], limit);
    respond(s, req, page(total, ids));
}
fn list(s: &State) -> (u64, Vec<Identity>, bool, bool, bool) {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::Blocked {
                generation: 1,
                event:
                    E::Page {
                        revision,
                        rows,
                        loading,
                        more,
                        stale,
                        ..
                    },
            }) => Some((*revision, rows.clone(), *loading, *more, *stale)),
            _ => None,
        })
        .unwrap()
}
fn outcome(s: &State) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Settings(SE::Blocked {
            event: E::Changed { outcome, .. },
            ..
        }) => Some(outcome),
        _ => None,
    })
}
fn loaded() -> State {
    let mut s = opened();
    command(&mut s, C::Browse);
    read_page(&mut s, 0, 2, &[Sender::Chat(CHAT), Sender::User(USER)], 24);
    // Both metadata requests correlated separately; no private chat created.
    reply(&mut s, "getUser", user(USER, "Ada", Some("ada_fixture")));
    reply(&mut s, "getChat", chat(CHAT, "News fixture"));
    s
}
fn target(s: &State, k: Sender) -> (u64, Identity) {
    let (revision, rows, ..) = list(s);
    (revision, rows.into_iter().find(|r| r.sender == k).unwrap())
}
fn request_unblock(s: &mut State, k: Sender) {
    let (revision, reviewed) = target(s, k);
    command(s, C::Unblock { revision, reviewed });
}
fn scan(s: &mut State, ids: &[Sender]) {
    read_page(s, 0, ids.len(), ids, 100);
    if !ids.is_empty() {
        // Native contacts.blocked empty final response may report total_count=0.
        read_page(s, ids.len(), 0, &[], 100);
    }
}
fn preflight_user(s: &mut State) {
    request_unblock(s, Sender::User(USER));
    scan(s, &[Sender::Chat(CHAT), Sender::User(USER)]);
    reply(s, "getUser", user(USER, "Ada", Some("ada_fixture")));
}
fn assert_write(s: &mut State, key: Sender) -> Value {
    let req = take(s, "setMessageSenderBlockList");
    assert_eq!(req["sender_id"], sender(key));
    assert!(req["block_list"].is_null());
    req
}
#[test]
fn main_block_list_is_explicit_ordered_and_human_metadata_hydrated() {
    let mut s = opened();
    assert!(s.requests.is_empty());
    command(&mut s, C::Browse);
    read_page(&mut s, 0, 2, &[Sender::Chat(CHAT), Sender::User(USER)], 24);
    assert_eq!(s.requests.len(), 2);
    assert!(
        s.requests
            .iter()
            .all(|q| matches!(kind(q), "getUser" | "getChat"))
    );
    reply(&mut s, "getUser", user(USER, "Ada", Some("ada_fixture")));
    reply(&mut s, "getChat", chat(CHAT, "News fixture"));
    let (_, rows, loading, more, stale) = list(&s);
    assert_eq!(
        rows.iter().map(|r| r.sender).collect::<Vec<_>>(),
        [Sender::Chat(CHAT), Sender::User(USER)]
    );
    assert_eq!(rows[0].name, "News fixture");
    assert_eq!(rows[1].name, "Ada Fixture");
    assert_eq!(rows[1].username.as_deref(), Some("ada_fixture"));
    assert!(!format!("{rows:?}").contains("PRIVATE_PHONE"));
    assert!(!loading && !more && !stale && s.requests.is_empty());
}
#[test]
fn paging_is_explicit_offset_ordered_and_stale_duplicates_are_not_editable() {
    let mut s = opened();
    command(&mut s, C::Browse);
    let ids = (1..=24).map(Sender::User).collect::<Vec<_>>();
    read_page(&mut s, 0, 25, &ids, 24);
    for i in 1..=24 {
        reply(&mut s, "getUser", user(i, &format!("Person {i}"), None));
    }
    let (revision, rows, _, more, _) = list(&s);
    assert!(more && rows.len() == 24);
    command(&mut s, C::More { revision });
    read_page(&mut s, 24, 25, &[Sender::User(1)], 24);
    assert!(list(&s).4);
    request_unblock(&mut s, Sender::User(1));
    assert!(s.requests.is_empty());
}
#[test]
fn foreign_hydration_or_unknown_identity_is_not_an_unblock_target() {
    let mut s = opened();
    command(&mut s, C::Browse);
    read_page(&mut s, 0, 2, &[Sender::User(USER), Sender::Chat(CHAT)], 24);
    reply(&mut s, "getUser", user(OTHER, "Wrong", Some("wrong")));
    let mut bad = chat(CHAT, "Basic group");
    bad["type"] = json!({"@type":"chatTypeBasicGroup","basic_group_id":1});
    reply(&mut s, "getChat", bad);
    assert!(list(&s).1.is_empty() && s.requests.is_empty());
}
#[test]
fn exact_unblock_waits_for_two_complete_stable_server_scans_after_optimistic_ok() {
    let mut s = loaded();
    preflight_user(&mut s);
    let req = assert_write(&mut s, Sender::User(USER));
    // An optimistic TDLib block-list update does not establish server success.
    s.consume(json!({"@type":"updateChatBlockList","chat_id":USER,"block_list":null}));
    respond(&mut s, req, json!({"@type":"ok"}));
    assert!(outcome(&s).is_none());
    scan(&mut s, &[Sender::Chat(CHAT)]);
    assert!(
        outcome(&s).is_none(),
        "one complete scan is not enough for this client"
    );
    scan(&mut s, &[Sender::Chat(CHAT)]);
    assert!(matches!(outcome(&s), Some(Outcome::Verified)));
    // The refreshed display is hydrated from the verified roster.
    reply(&mut s, "getChat", chat(CHAT, "News fixture"));
    assert_eq!(
        list(&s).1.iter().map(|r| r.sender).collect::<Vec<_>>(),
        [Sender::Chat(CHAT)]
    );
    assert!(s.requests.is_empty());
}
#[test]
fn group_sender_wire_is_not_replaced_by_a_user_id() {
    let mut s = loaded();
    request_unblock(&mut s, Sender::Chat(CHAT));
    scan(&mut s, &[Sender::Chat(CHAT), Sender::User(USER)]);
    reply(&mut s, "getChat", chat(CHAT, "News fixture"));
    let req = assert_write(&mut s, Sender::Chat(CHAT));
    respond(&mut s, req, json!({"@type":"ok"}));
    scan(&mut s, &[Sender::User(USER)]);
    scan(&mut s, &[Sender::User(USER)]);
    assert!(matches!(outcome(&s), Some(Outcome::Verified)));
    reply(&mut s, "getUser", user(USER, "Ada", Some("ada_fixture")));
}
#[test]
fn current_list_preflight_rejects_absent_or_changed_account() {
    let mut s = loaded();
    request_unblock(&mut s, Sender::User(USER));
    scan(&mut s, &[Sender::Chat(CHAT)]);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))) && s.requests.is_empty());
    let mut s = loaded();
    request_unblock(&mut s, Sender::User(USER));
    scan(&mut s, &[Sender::Chat(CHAT), Sender::User(USER)]);
    reply(
        &mut s,
        "getUser",
        user(USER, "Different", Some("ada_fixture")),
    );
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))) && s.requests.is_empty());
}
#[test]
fn live_identity_update_cancels_a_write_staged_but_not_dispatched() {
    let mut s = loaded();
    preflight_user(&mut s);
    assert!(
        s.requests
            .iter()
            .any(|q| kind(q) == "setMessageSenderBlockList")
    );
    s.consume(json!({"@type":"updateUser","user":user(USER,"Different",Some("ada_fixture"))}));
    assert!(
        !s.requests
            .iter()
            .any(|q| kind(q) == "setMessageSenderBlockList")
    );
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn stale_or_ambiguous_reviews_cannot_submit() {
    let mut s = loaded();
    let (revision, reviewed) = target(&s, Sender::User(USER));
    command(
        &mut s,
        C::Unblock {
            revision: revision + 1,
            reviewed,
        },
    );
    assert!(s.requests.is_empty());
    let mut s = opened();
    command(&mut s, C::Browse);
    read_page(&mut s, 0, 2, &[Sender::User(USER), Sender::User(OTHER)], 24);
    reply(&mut s, "getUser", user(USER, "Ada", None));
    reply(&mut s, "getUser", user(OTHER, "Ada", None));
    request_unblock(&mut s, Sender::User(USER));
    assert!(s.requests.is_empty());
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn retained_sender_after_ok_is_unverified_not_retried() {
    let mut s = loaded();
    preflight_user(&mut s);
    let req = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, req, json!({"@type":"ok"}));
    scan(&mut s, &[Sender::User(USER), Sender::Chat(CHAT)]);
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert!(s.requests.is_empty());
}
#[test]
fn unstable_server_scans_or_unknown_pages_never_verify() {
    let mut s = loaded();
    preflight_user(&mut s);
    let req = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, req, json!({"@type":"ok"}));
    scan(&mut s, &[Sender::Chat(CHAT)]);
    scan(&mut s, &[Sender::User(OTHER)]);
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))) && s.requests.is_empty());
    for bad in [
        json!({"@type":"error","code":500}),
        json!({"@type":"messageSenders","total_count":1,"senders":[{"@type":"futureSender"}]}),
        page(1, &[]),
        page(2, &[Sender::Chat(CHAT), Sender::Chat(CHAT)]),
    ] {
        let mut s = loaded();
        preflight_user(&mut s);
        let req = assert_write(&mut s, Sender::User(USER));
        respond(&mut s, req, json!({"@type":"ok"}));
        let req = take(&mut s, "getBlockedMessageSenders");
        respond(&mut s, req, bad);
        assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))) && s.requests.is_empty());
    }
}
#[test]
fn capped_or_nonadvancing_preflight_never_requests_a_mutation() {
    let mut s = loaded();
    request_unblock(&mut s, Sender::User(USER));
    read_page(&mut s, 0, 1001, &[Sender::User(USER)], 100);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))) && s.requests.is_empty());
    let mut s = loaded();
    request_unblock(&mut s, Sender::User(USER));
    read_page(&mut s, 0, 2, &[Sender::User(USER)], 100);
    read_page(&mut s, 1, 2, &[Sender::User(USER)], 100);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))) && s.requests.is_empty());
}
#[test]
fn auth_or_logout_closure_drops_an_unsent_unblock() {
    for transition in ["signout", "auth", "shutdown", "closed"] {
        for dispatched in [false, true] {
            let mut s = loaded();
            preflight_user(&mut s);
            let req = if dispatched {
                assert_write(&mut s, Sender::User(USER))
            } else {
                s.requests
                    .iter()
                    .find(|q| kind(q) == "setMessageSenderBlockList")
                    .unwrap()
                    .clone()
            };
            match transition {
                "signout" => s.command(Command::SignOut),
                "auth" => authorize(&mut s, "authorizationStateWaitPhoneNumber"),
                "shutdown" => s.interrupt_sign_out(),
                "closed" => authorize(&mut s, "authorizationStateClosed"),
                _ => unreachable!(),
            }
            assert!(
                !s.requests
                    .iter()
                    .any(|q| kind(q) == "setMessageSenderBlockList")
            );
            assert!(
                if dispatched {
                    matches!(outcome(&s), Some(Outcome::Unverified(_)))
                } else {
                    matches!(outcome(&s), Some(Outcome::Rejected(_)))
                },
                "{transition}, dispatched={dispatched}"
            );
            let before = s.events.len();
            respond(&mut s, req, json!({"@type":"ok"}));
            assert_eq!(s.events.len(), before);
            assert!(
                !s.requests
                    .iter()
                    .any(|q| kind(q) == "getBlockedMessageSenders")
            );
        }
    }
}
#[test]
fn settings_dismiss_cancels_exact_unsent_write_but_keeps_dispatched_verification_owner() {
    for dispatched in [false, true] {
        let mut s = loaded();
        preflight_user(&mut s);
        let req = if dispatched {
            assert_write(&mut s, Sender::User(USER))
        } else {
            s.requests
                .iter()
                .find(|q| kind(q) == "setMessageSenderBlockList")
                .unwrap()
                .clone()
        };
        s.command(Command::Settings(SC::Dismiss { generation: 1 }));
        if dispatched {
            assert!(outcome(&s).is_none());
            respond(&mut s, req, json!({"@type":"ok"}));
            scan(&mut s, &[Sender::Chat(CHAT)]);
            scan(&mut s, &[Sender::Chat(CHAT)]);
            assert_eq!(outcome(&s), Some(&Outcome::Verified));
        } else {
            assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
            assert!(s.requests.is_empty());
            command(&mut s, C::Browse);
            assert!(s.requests.is_empty(), "dismissed generation cannot browse");
            let before = s.events.len();
            respond(&mut s, req, json!({"@type":"ok"}));
            assert_eq!(s.events.len(), before);
        }
    }
}
#[test]
fn timeout_and_late_server_reply_cannot_promote_an_unverified_result() {
    let mut s = loaded();
    preflight_user(&mut s);
    let req = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, req, json!({"@type":"ok"}));
    let req = take(&mut s, "getBlockedMessageSenders");
    s.tick_settings(std::time::Instant::now() + std::time::Duration::from_secs(31));
    respond(&mut s, req, page(0, &[]));
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))) && s.requests.is_empty());
}

#[test]
fn changing_other_known_member_invalidates_unstable_verification() {
    let mut s = loaded();
    preflight_user(&mut s);
    let req = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, req, json!({"@type":"ok"}));
    s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":null}));
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert!(s.requests.is_empty());
}

#[test]
fn account_block_list_browsing_does_not_close_retained_forum_scope() {
    use crate::forum::ConversationKey as K;
    let mut s = super::loaded_forum();
    let topic = K::forum(TEST_FORUM_CHAT, 1);
    super::forum_select(&mut s, topic, 2);
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[]}),
    );
    s.requests.clear();
    s.command(Command::Settings(SC::Browse { generation: 1 }));
    for method in ["getMe", "getActiveSessions", "getBusinessConnectedBot"] {
        reply(&mut s, method, json!({"@type":"error","code":404}));
    }
    command(&mut s, C::Browse);
    read_page(&mut s, 0, 1, &[Sender::User(USER)], 24);
    reply(&mut s, "getUser", user(USER, "Ada", Some("ada_fixture")));
    request_unblock(&mut s, Sender::User(USER));
    scan(&mut s, &[Sender::User(USER)]);
    reply(&mut s, "getUser", user(USER, "Ada", Some("ada_fixture")));
    let write = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, write, json!({"@type":"ok"}));
    scan(&mut s, &[]);
    scan(&mut s, &[]);
    assert_eq!(outcome(&s), Some(&Outcome::Verified));
    s.command(Command::Settings(SC::Dismiss { generation: 1 }));
    assert!(s.forum.active());
    assert_eq!(super::last_forum_history(&s).0, topic);
}
#[test]
fn multi_page_server_verification_checks_exact_offsets_and_terminal_page_twice() {
    let mut s = loaded();
    request_unblock(&mut s, Sender::User(USER));
    let mut current = (1..=101).map(Sender::User).collect::<Vec<_>>();
    current.push(Sender::User(USER));
    read_page(&mut s, 0, 102, &current[..100], 100);
    read_page(&mut s, 100, 102, &current[100..], 100);
    read_page(&mut s, 102, 0, &[], 100);
    reply(&mut s, "getUser", user(USER, "Ada", Some("ada_fixture")));
    let req = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, req, json!({"@type":"ok"}));
    current.pop();
    for pass in 0..2 {
        read_page(&mut s, 0, 101, &current[..100], 100);
        read_page(&mut s, 100, 101, &current[100..], 100);
        assert!(
            outcome(&s).is_none(),
            "even the final nonempty page is not a complete scan"
        );
        read_page(&mut s, 101, 0, &[], 100);
        if pass == 0 {
            assert!(outcome(&s).is_none());
        }
    }
    assert!(matches!(outcome(&s), Some(Outcome::Verified)));
    assert_eq!(
        s.requests.len(),
        24,
        "only the first verified page is hydrated"
    );
    assert!(s.requests.iter().all(|r| kind(r) == "getUser"));
}
#[test]
fn count_drift_during_multi_page_verification_is_not_success() {
    let mut s = loaded();
    preflight_user(&mut s);
    let req = assert_write(&mut s, Sender::User(USER));
    respond(&mut s, req, json!({"@type":"ok"}));
    let ids = (1..=100).map(Sender::User).collect::<Vec<_>>();
    read_page(&mut s, 0, 101, &ids, 100);
    read_page(&mut s, 100, 102, &[Sender::User(101)], 100);
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert!(s.requests.is_empty());
}
