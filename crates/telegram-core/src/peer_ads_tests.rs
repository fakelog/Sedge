use super::*;
use crate::sponsored_peers::{Command as C, Event as E, OpenKey, Peer, Permit, QueryLease, Target};
use std::time::Instant;

fn fixture() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"55"}}));
    s.pending.clear();
    s.requests.clear();
    s.events.clear();
    s
}
fn native_chat(id: i64, title: &str, user: i64) -> Value {
    json!({"@type":"chat","id":id,"title":title,"type":{"@type":"chatTypePrivate","user_id":user},"permissions":{"@type":"chatPermissions","can_send_basic_messages":true},"positions":[],"block_list":null,"has_protected_content":false})
}
fn chat(s: &mut State, id: i64, title: &str) {
    s.consume(json!({"@type":"updateNewChat","chat":native_chat(id,title,id+1000)}));
}
fn submit(s: &mut State, generation: u64, query: &str) -> QueryLease {
    let lease = QueryLease::new(generation);
    s.command(Command::SearchPublicPeers {
        generation,
        query: query.into(),
        lease: lease.clone(),
    });
    lease
}
fn dispatch_next(s: &mut State, method: &str) -> Value {
    let r = s
        .next_native_request()
        .expect("actual physical native dispatch");
    assert_eq!(kind(&r), method);
    r
}
fn list(s: &mut State, generation: u64) -> Vec<Peer> {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::SponsoredPeers(E::Results {
                generation: g,
                result: Ok(peers),
                ..
            }) if *g == generation => Some(peers.clone()),
            _ => None,
        })
        .expect("correlated native sponsored result")
}
fn native_ad(id: i64, chat: i64) -> Value {
    json!({"@type":"sponsoredChat","unique_id":id,"chat_id":chat,"sponsor_info":"Example sponsor","additional_info":"Example ad information"})
}
fn reply_ordinary(s: &mut State, known: &[i64], public: &[i64]) {
    let r = dispatch_next(s, "searchChatsOnServer");
    wire_reply(s, &r, json!({"@type":"chats","chat_ids":known}));
    let r = dispatch_next(s, "searchPublicChats");
    wire_reply(s, &r, json!({"@type":"chats","chat_ids":public}));
}
fn native_ads(s: &mut State, ads: Vec<Value>) {
    let r = dispatch_next(s, "getSearchSponsoredChats");
    wire_reply(s, &r, json!({"@type":"sponsoredChats","chats":ads}));
}
fn ready_peer(s: &mut State, generation: u64) -> (Target, QueryLease) {
    chat(s, 11, "Organic result");
    chat(s, 22, "Verified peer");
    let l = submit(s, generation, "native test");
    reply_ordinary(s, &[11], &[]);
    native_ads(s, vec![native_ad(11, 22)]);
    let rows = list(s, generation);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Verified peer");
    (rows[0].target, l)
}
fn open(s: &mut State, key: OpenKey, title: &str) -> Permit {
    let permit = Permit::confirmed(key);
    s.command(Command::SponsoredPeers(C::Open {
        key,
        title: title.into(),
        permit: permit.clone(),
    }));
    permit
}
fn view(s: &mut State, target: Target) -> Permit {
    let permit = Permit::painted(target);
    s.command(Command::SponsoredPeers(C::View {
        target,
        permit: permit.clone(),
    }));
    permit
}
fn no_navigation(s: &State) {
    assert!(!s.requests.iter().any(|r| matches!(
        kind(r),
        "openChat" | "getChatHistory" | "viewMessages" | "getChatSponsoredMessages"
    )));
}

#[test]
fn sponsor_peer_query_is_explicit_ordered_and_separate_from_ordinary_and_forward_search() {
    let mut s = fixture();
    chat(&mut s, 11, "Organic result");
    chat(&mut s, 33, "Another organic");
    let _lease = submit(&mut s, 1, "same query");
    assert_eq!(
        s.requests
            .iter()
            .filter(|r| r["query"] == "same query")
            .count(),
        3
    );
    reply_ordinary(&mut s, &[11], &[33, 11]);
    native_ads(&mut s, vec![native_ad(11, 22), native_ad(33, 33)]);
    let hydration = dispatch_next(&mut s, "getChat");
    assert_eq!(hydration["chat_id"], 22);
    wire_reply(&mut s, &hydration, native_chat(22, "Verified peer", 1022));
    let peers = list(&mut s, 1);
    assert_eq!(
        peers
            .iter()
            .map(|p| (p.target.unique_id, p.target.chat_id))
            .collect::<Vec<_>>(),
        vec![(11, 22), (33, 33)]
    );
    assert_eq!(peers[0].sponsor_info, "Example sponsor");
    assert!(s.events.iter().any(|e|matches!(e,Event::ChatSearch{generation:1,chats,..}if chats.iter().map(|c|c.id).collect::<Vec<_>>()==vec![11,33])));
    assert!(!s.search.forward_candidate(1, 22));
    no_navigation(&s);
    s.command(Command::SearchChats {
        generation: 2,
        query: "forward recipient".into(),
    });
    assert!(
        !s.requests
            .iter()
            .any(|r| kind(r) == "getSearchSponsoredChats")
    );
    s.command(Command::ClearSearch);
    s.requests.clear();
    s.pending.clear();
    let _short = submit(&mut s, 3, "abc");
    reply_ordinary(&mut s, &[], &[]);
    assert!(s.requests.is_empty());
    assert!(list(&mut s, 3).is_empty());
}

#[test]
fn paint_only_exact_current_native_id_one_use_and_revoked_queue_has_no_view() {
    let mut s = fixture();
    let (target, _lease) = ready_peer(&mut s, 1);
    let wrong = Target {
        chat_id: 11,
        ..target
    };
    let _ = view(&mut s, wrong);
    let key = OpenKey { target, serial: 1 };
    s.command(Command::SponsoredPeers(C::View {
        target,
        permit: Permit::confirmed(key),
    }));
    assert!(s.requests.is_empty());
    let revoked = view(&mut s, target);
    revoked.revoke();
    assert!(s.next_native_request().is_none());
    assert!(s.pending.is_empty());
    let _paint = view(&mut s, target);
    let r = dispatch_next(&mut s, "viewSponsoredChat");
    assert_eq!(r["sponsored_chat_unique_id"], 11);
    wire_reply(&mut s, &r, json!({"@type":"ok"}));
    let _ = view(&mut s, target);
    assert!(s.requests.is_empty());
    no_navigation(&s);
    // Cached native ID returned in a new deliberate query remains one-use.
    let _next = submit(&mut s, 2, "native test");
    reply_ordinary(&mut s, &[11], &[]);
    native_ads(&mut s, vec![native_ad(11, 22)]);
    let current = list(&mut s, 2)[0].target;
    let _ = view(&mut s, current);
    assert!(s.requests.is_empty());
}

#[test]
fn malformed_and_stale_sponsored_list_never_poison_ordinary_results() {
    let mut s = fixture();
    chat(&mut s, 11, "Organic result");
    let lease = submit(&mut s, 1, "first query");
    reply_ordinary(&mut s, &[11], &[]);
    let old = dispatch_next(&mut s, "getSearchSponsoredChats");
    lease.revoke();
    let _next = submit(&mut s, 2, "second query");
    reply_ordinary(&mut s, &[11], &[]);
    wire_reply(
        &mut s,
        &old,
        json!({"@type":"sponsoredChats","chats":[native_ad(4,44)]}),
    );
    native_ads(&mut s, vec![native_ad(5, 11), native_ad(5, 22)]);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::SponsoredPeers(E::Results {
            generation: 2,
            result: Err(_),
            ..
        })
    )));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::SponsoredPeers(E::Results { generation: 1, .. })))
    );
    assert!(s.events.iter().any(
        |e| matches!(e,Event::ChatSearch{generation:2,chats,..}if chats.len()==1&&chats[0].id==11)
    ));
    assert!(s.requests.is_empty());
    no_navigation(&s);
    let lease = submit(&mut s, 3, "third query");
    reply_ordinary(&mut s, &[], &[]);
    lease.revoke();
    assert!(s.next_native_request().is_none());
    assert!(s.pending.is_empty());
}

#[test]
fn reviewed_peer_open_fresh_identity_exact_serial_and_no_hidden_navigation() {
    let mut s = fixture();
    let (target, _) = ready_peer(&mut s, 1);
    let a = OpenKey { target, serial: 1 };
    let b = OpenKey { target, serial: 2 };
    let first = open(&mut s, a, "Verified peer");
    let old = dispatch_next(&mut s, "getChat");
    first.revoke();
    let _second = open(&mut s, b, "Verified peer");
    let current = dispatch_next(&mut s, "getChat");
    wire_reply(&mut s, &old, native_chat(22, "Verified peer", 1022));
    assert!(s.requests.is_empty());
    wire_reply(&mut s, &current, native_chat(22, "Verified peer", 1022));
    let click = dispatch_next(&mut s, "openSponsoredChat");
    assert_eq!(click["sponsored_chat_unique_id"], 11);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::SponsoredPeers(E::OpenReady { .. })))
    );
    wire_reply(&mut s, &click, json!({"@type":"ok"}));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::SponsoredPeers(E::OpenReady{key}) if *key==b))
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::SponsoredPeers(E::OpenReady{key}) if *key==a))
    );
    // The still-current UI must accept this exact result and send ordinary
    // OpenChat; no automatic navigation from even acknowledged click.
    assert!(s.requests.is_empty());
    no_navigation(&s);
}

#[test]
fn reviewed_open_identity_change_revoked_physical_and_unknown_outcome_fail_closed() {
    let mut s = fixture();
    let (target, _lease) = ready_peer(&mut s, 1);
    let a = OpenKey { target, serial: 1 };
    let _ = open(&mut s, a, "Verified peer");
    let r = dispatch_next(&mut s, "getChat");
    wire_reply(&mut s, &r, native_chat(22, "Verified peer", 9999));
    assert!(s.requests.is_empty());
    let b = OpenKey { target, serial: 2 };
    let permit = open(&mut s, b, "Verified peer");
    let r = dispatch_next(&mut s, "getChat");
    wire_reply(&mut s, &r, native_chat(22, "Verified peer", 1022));
    permit.revoke();
    assert!(s.next_native_request().is_none());
    assert!(s.pending.is_empty());
    let c = OpenKey { target, serial: 3 };
    let _ = open(&mut s, c, "Verified peer");
    let r = dispatch_next(&mut s, "getChat");
    wire_reply(&mut s, &r, native_chat(22, "Verified peer", 1022));
    let click = dispatch_next(&mut s, "openSponsoredChat");
    wire_reply(&mut s, &click, json!({"@type":"error","code":500}));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::SponsoredPeers(E::OpenReady { .. })))
    );
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::SponsoredPeers(E::OpenUnavailable{key,..})if *key==c))
    );
    s.command(Command::ClearSearch);
    assert!(s.next_native_request().is_none());
    no_navigation(&s);
}

#[test]
fn account_and_new_query_retire_reviewed_native_owner_even_after_physical_click() {
    for signout in [false, true] {
        let mut s = fixture();
        let (target, _lease) = ready_peer(&mut s, 1);
        let key = OpenKey { target, serial: 1 };
        let _ = open(&mut s, key, "Verified peer");
        let r = dispatch_next(&mut s, "getChat");
        wire_reply(&mut s, &r, native_chat(22, "Verified peer", 1022));
        let click = dispatch_next(&mut s, "openSponsoredChat");
        if signout {
            authorize(&mut s, "authorizationStateWaitPhoneNumber");
        } else {
            s.command(Command::ClearSearch);
        }
        wire_reply(&mut s, &click, json!({"@type":"ok"}));
        assert!(
            !s.events
                .iter()
                .any(|e| matches!(e, Event::SponsoredPeers(E::OpenReady { .. })))
        );
        no_navigation(&s);
    }
}

#[test]
fn sponsored_peer_physical_envelope_is_exact_before_claiming_native_action() {
    let mut orphan = fixture();
    for method in [
        "getSearchSponsoredChats",
        "viewSponsoredChat",
        "openSponsoredChat",
    ] {
        assert!(!orphan.allow_peer_ads_dispatch(
            &json!({"@type":method,"sponsored_chat_unique_id":11}),
            Instant::now()
        ));
    }
    for (field, value) in [
        ("@type", json!("openSponsoredChat")),
        ("@type", json!("sendMessage")),
        ("sponsored_chat_unique_id", json!(12)),
        ("unexpected", json!(true)),
    ] {
        let mut s = fixture();
        let (target, _) = ready_peer(&mut s, 1);
        let rejected = view(&mut s, target);
        let raw = s
            .requests
            .iter_mut()
            .find(|q| kind(q) == "viewSponsoredChat")
            .unwrap();
        raw[field] = value;
        assert!(
            s.next_native_request().is_none(),
            "mismatched view envelope cannot physically dispatch"
        );
        assert!(s.pending.is_empty());
        assert!(!rejected.current(target, false, 0, Instant::now()));
        // Rejected before dispatch must not spend a valid native impression.
        let _ = view(&mut s, target);
        let q = dispatch_next(&mut s, "viewSponsoredChat");
        assert_eq!(q["sponsored_chat_unique_id"], target.unique_id);
        s.requests.push(q.clone());
        assert!(s.next_native_request().is_none());
        assert!(
            s.pending
                .contains_key(&q["@extra"].as_str().unwrap().parse::<u64>().unwrap())
        );
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        let _ = view(&mut s, target);
        assert!(s.next_native_request().is_none());
    }

    for (method, field, value) in [
        ("getChat", "chat_id", json!(11)),
        ("openSponsoredChat", "@type", json!("viewSponsoredChat")),
        ("openSponsoredChat", "sponsored_chat_unique_id", json!(12)),
        ("openSponsoredChat", "unexpected", json!(true)),
    ] {
        let mut s = fixture();
        let (target, _) = ready_peer(&mut s, 1);
        let key = OpenKey { target, serial: 1 };
        let rejected = open(&mut s, key, "Verified peer");
        if method == "openSponsoredChat" {
            let review = dispatch_next(&mut s, "getChat");
            wire_reply(&mut s, &review, native_chat(22, "Verified peer", 1022));
        }
        let raw = s.requests.iter_mut().find(|q| kind(q) == method).unwrap();
        raw[field] = value;
        assert!(
            s.next_native_request().is_none(),
            "mismatched reviewed envelope cannot physically dispatch"
        );
        assert!(!rejected.current(target, true, key.serial, Instant::now()));
        assert!(
            s.events
                .iter()
                .any(|e| matches!(e,Event::SponsoredPeers(E::OpenUnavailable{key:k,..})if *k==key))
        );
        assert!(
            !s.events
                .iter()
                .any(|e| matches!(e, Event::SponsoredPeers(E::OpenReady { .. })))
        );
        assert!(s.pending.is_empty());
        let next = OpenKey { target, serial: 2 };
        let _ = open(&mut s, next, "Verified peer");
        let review = dispatch_next(&mut s, "getChat");
        wire_reply(&mut s, &review, native_chat(22, "Verified peer", 1022));
        let click = dispatch_next(&mut s, "openSponsoredChat");
        assert_eq!(click["sponsored_chat_unique_id"], target.unique_id);
        s.requests.push(click.clone());
        assert!(s.next_native_request().is_none());
        assert!(
            s.pending
                .contains_key(&click["@extra"].as_str().unwrap().parse::<u64>().unwrap())
        );
        assert!(
            !s.events.iter().any(
                |e| matches!(e,Event::SponsoredPeers(E::OpenUnavailable{key:k,..})if *k==next)
            )
        );
        wire_reply(&mut s, &click, json!({"@type":"ok"}));
        assert!(
            s.events
                .iter()
                .any(|e| matches!(e,Event::SponsoredPeers(E::OpenReady{key:k})if *k==next))
        );
        no_navigation(&s);
    }

    // Correlated list and hydration reads are also exact. A malformed
    // sponsor response cannot block or substitute ordinary results.
    let mut s = fixture();
    chat(&mut s, 11, "Organic result");
    let _ = submit(&mut s, 1, "first query");
    reply_ordinary(&mut s, &[11], &[]);
    s.requests
        .iter_mut()
        .find(|q| kind(q) == "getSearchSponsoredChats")
        .unwrap()["query"] = json!("another query");
    assert!(s.next_native_request().is_none());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::SponsoredPeers(E::Results {
            generation: 1,
            result: Err(_),
            ..
        })
    )));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::ChatSearch { generation: 1, .. }))
    );
    let _ = submit(&mut s, 2, "another explicit query");
    reply_ordinary(&mut s, &[11], &[]);
    native_ads(&mut s, vec![native_ad(11, 22)]);
    s.requests
        .iter_mut()
        .find(|q| kind(q) == "getChat")
        .unwrap()["chat_id"] = json!(33);
    assert!(s.next_native_request().is_none());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::SponsoredPeers(E::Results {
            generation: 2,
            result: Err(_),
            ..
        })
    )));
    no_navigation(&s);
}
