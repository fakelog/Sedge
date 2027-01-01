use super::*;
use crate::GlobalSearchDestination as D;
fn own(s: &mut State) {
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"55"}}));
}
fn native_chat(id: i64, title: &str) -> Value {
    json!({"@type":"chat","id":id,"title":title,"type":{"@type":"chatTypePrivate","user_id":id+1000},"permissions":{"@type":"chatPermissions","can_send_basic_messages":true},"positions":[],"has_protected_content":false})
}
fn chat(s: &mut State, id: i64, title: &str) {
    s.consume(json!({"@type":"updateNewChat","chat":native_chat(id,title)}));
}
fn hit(chat: i64, id: i64, topic: Value, spoiler: bool) -> Value {
    let entities = if spoiler {
        json!([{"@type":"textEntity","offset":0,"length":6,"type":{"@type":"textEntityTypeSpoiler"}}])
    } else {
        json!([])
    };
    json!({"@type":"message","chat_id":chat,"id":id,"date":1800000000,"sending_state":null,"scheduling_state":null,"self_destruct_type":null,"self_destruct_in":0.0,"ephemeral_message_id":0,"restriction_info":null,"can_be_saved":true,"topic_id":topic,"content":{"@type":"messageText","text":{"@type":"formattedText","text":"secret visible","entities":entities}}})
}
fn search(s: &mut State, generation: u64, offset: &str) {
    s.command(Command::SearchGlobalMessages {
        generation,
        query: "review".into(),
        offset: offset.into(),
        dates: Default::default(),
    });
}
fn page(s: &mut State, items: Vec<Value>, offset: &str) {
    reply(
        s,
        "searchMessages",
        json!({"@type":"foundMessages","messages":items,"next_offset":offset,"total_count":100}),
    );
}
fn results(s: &State) -> (u64, Vec<crate::GlobalSearchHit>, String, bool) {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::GlobalMessageSearch {
                generation,
                hits,
                next_offset,
                limited,
                ..
            } => Some((*generation, hits.clone(), next_offset.clone(), *limited)),
            _ => None,
        })
        .expect("global search result page")
}
fn no_open_or_read(s: &State) {
    assert!(!s.requests.iter().any(|r| matches!(
        r["@type"].as_str(),
        Some(
            "openChat"
                | "viewMessages"
                | "openMessageContent"
                | "getChatSponsoredMessages"
                | "getChatHistory"
                | "readAllChatMentions"
                | "readAllChatReactions"
        )
    )));
}
#[test]
fn global_search_explicit_pages_composite_ids_mask_spoilers_and_exact_anchor() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Studio");
    chat(&mut s, 22, "Travel");
    s.requests.clear();
    search(&mut s, 1, "");
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "searchMessages")
        .unwrap();
    assert_eq!(req["query"], "review");
    assert_eq!(req["offset"], "");
    assert_eq!(req["limit"], 40);
    assert_eq!(req["chat_list"], Value::Null);
    assert_eq!(req["filter"], Value::Null);
    assert_eq!(req["chat_type_filter"], Value::Null);
    no_open_or_read(&s);
    page(
        &mut s,
        vec![
            hit(11, 7, Value::Null, true),
            hit(22, 7, Value::Null, false),
            hit(
                33,
                10,
                json!({"@type":"messageTopicForum","forum_topic_id":2}),
                false,
            ),
        ],
        "opaque+1",
    );
    assert!(
        s.requests
            .iter()
            .any(|r| r["@type"] == "getChat" && r["chat_id"] == 33)
    );
    no_open_or_read(&s);
    reply(&mut s, "getChat", native_chat(33, "Topic discussion"));
    let (g, hits, cursor, limited) = results(&s);
    assert_eq!(g, 1);
    assert_eq!(cursor, "opaque+1");
    assert!(!limited);
    assert_eq!(
        hits.iter()
            .map(|h| (h.chat_id, h.message_id))
            .collect::<Vec<_>>(),
        vec![(11, 7), (22, 7), (33, 10)]
    );
    assert_eq!(hits[0].preview, "[Spoiler] visible");
    assert_eq!(hits[2].destination, D::Chat);
    assert_eq!(hits[0].destination, D::Message);
    assert!(
        !s.requests.iter().any(|r| r["@type"] == "searchMessages"),
        "no automatic next page"
    );
    search(&mut s, 2, "opaque+1");
    assert_eq!(s.requests.last().unwrap()["offset"], "opaque+1");
    page(
        &mut s,
        vec![
            hit(11, 7, Value::Null, true),
            hit(22, 8, Value::Null, false),
        ],
        "opaque+1",
    );
    let (g, hits, cursor, limited) = results(&s);
    assert_eq!(g, 2);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].chat_id, hits[0].message_id), (22, 8));
    assert!(cursor.is_empty() && limited);
    no_open_or_read(&s);
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: 22,
        message_id: 7,
        destination: D::Message,
    });
    no_open_or_read(&s);
    s.command(Command::OpenGlobalSearchResult {
        generation: 2,
        chat_id: 33,
        message_id: 10,
        destination: D::Message,
    });
    no_open_or_read(&s);
    s.command(Command::OpenGlobalSearchResult {
        generation: 2,
        chat_id: 22,
        message_id: 7,
        destination: D::Message,
    });
    assert!(
        s.requests
            .iter()
            .any(|r| r["@type"] == "openChat" && r["chat_id"] == 22)
    );
    let h = s
        .requests
        .iter()
        .find(|r| r["@type"] == "getChatHistory")
        .unwrap();
    assert_eq!(h["chat_id"], 22);
    assert_eq!(h["from_message_id"], 7);
    assert_eq!(h["offset"], -20);
    assert!(!s.requests.iter().any(|r| r["@type"] == "viewMessages"));
    history(&mut s, vec![hit(22, 7, Value::Null, false)]);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::MessageAnchor {
            chat_id: 22,
            message_id: 7
        }
    )));
}
#[test]
fn global_search_invalidates_edit_delete_scope_and_account_before_native_dispatch() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Studio");
    s.requests.clear();
    search(&mut s, 1, "");
    let request = s.next_native_request().unwrap();
    assert_eq!(request["@type"], "searchMessages");
    s.consume(json!({"@type":"updateMessageContent","chat_id":11,"message_id":7,"new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"hidden","entities":[]}}}));
    wire_reply(
        &mut s,
        &request,
        json!({"@type":"foundMessages","messages":[hit(11,7,Value::Null,false),hit(11,8,Value::Null,true)],"next_offset":"second"}),
    );
    assert_eq!(
        results(&s)
            .1
            .iter()
            .map(|h| h.message_id)
            .collect::<Vec<_>>(),
        vec![8]
    );
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":11,"message_ids":[8],"is_permanent":true,"from_cache":false}));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::GlobalSearchHitInvalidated {
            generation: 1,
            chat_id: 11,
            message_id: 8
        }
    )));
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: 11,
        message_id: 8,
        destination: D::Message,
    });
    no_open_or_read(&s);
    search(&mut s, 2, "second");
    s.command(Command::ClearSearch);
    assert!(!s.requests.iter().any(|r| r["@type"] == "searchMessages"));
    search(&mut s, 3, "");
    s.command(Command::Settings(
        crate::settings::SettingsCommand::Browse { generation: 1 },
    ));
    assert!(!s.requests.iter().any(|r| r["@type"] == "searchMessages"));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::GlobalMessageSearch { generation: 3, .. }))
    );
    let mut modal = ready();
    own(&mut modal);
    modal.requests.clear();
    search(&mut modal, 1, "");
    modal.command(Command::RequestReactions {
        chat_id: 11,
        message_id: 8,
    });
    assert!(
        !modal
            .requests
            .iter()
            .any(|r| r["@type"] == "searchMessages")
    );
    assert!(
        modal
            .events
            .iter()
            .any(|e| matches!(e, Event::GlobalSearchInvalidated { generation: 1, .. }))
    );
    let mut s = ready();
    own(&mut s);
    s.requests.clear();
    search(&mut s, 1, "");
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"56"}}));
    assert!(s.next_native_request().is_none());
}
#[test]
fn global_search_chat_only_never_claims_a_topic_anchor_and_limits_pages() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Studio");
    s.requests.clear();
    search(&mut s, 1, "");
    let topic = json!({"@type":"messageTopicThread","message_thread_id":99});
    page(&mut s, vec![hit(11, 7, topic, false)], "");
    assert_eq!(results(&s).1[0].destination, D::Chat);
    no_open_or_read(&s);
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: 11,
        message_id: 7,
        destination: D::Chat,
    });
    let h = s
        .requests
        .iter()
        .find(|r| r["@type"] == "getChatHistory")
        .unwrap();
    assert_eq!(h["from_message_id"], 0);
    assert_eq!(h["offset"], 0);
    assert!(!s.requests.iter().any(|r| r["@type"] == "viewMessages"));
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Studio");
    s.requests.clear();
    let mut cursor = String::new();
    for n in 0..5 {
        search(&mut s, n + 1, &cursor);
        page(
            &mut s,
            (0..40)
                .map(|i| hit(11, (n * 40 + i + 1) as i64, Value::Null, true))
                .collect(),
            &format!("page{}", n + 1),
        );
        let (_, hits, next, limited) = results(&s);
        assert_eq!(hits.len(), 40);
        cursor = next;
        if n < 4 {
            assert!(!cursor.is_empty() && !limited);
        } else {
            assert!(cursor.is_empty() && limited);
        }
    }
    no_open_or_read(&s);
}
#[test]
fn global_search_anchor_never_reinterprets_a_native_topic_result_as_ordinary() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Studio");
    s.requests.clear();
    search(&mut s, 1, "");
    page(&mut s, vec![hit(11, 7, Value::Null, false)], "");
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: 11,
        message_id: 7,
        destination: D::Message,
    });
    history(
        &mut s,
        vec![hit(
            11,
            7,
            json!({"@type":"messageTopicForum","forum_topic_id":3}),
            false,
        )],
    );
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::MessageAnchor {
            chat_id: 11,
            message_id: 7
        }
    )));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::HistoryFailed { chat_id: 11, .. }))
    );
    assert!(!s.view.rows.contains_key(&7));
}

#[test]
fn global_previews_and_anchors_reject_expiring_secret_and_unverified_media() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Studio");
    s.requests.clear();
    search(&mut s, 1, "");
    let mut protected = hit(11, 8, Value::Null, false);
    protected["can_be_saved"] = json!(false);
    let mut secret = hit(11, 9, Value::Null, false);
    secret["content"] = json!({"@type":"messagePhoto","is_secret":true});
    let mut expired = hit(11, 10, Value::Null, false);
    expired["content"] = json!({"@type":"messageExpiredVoiceNote"});
    let mut malformed = hit(11, 11, Value::Null, false);
    malformed["content"] = json!({"@type":"messagePhoto"});
    let mut transient = hit(11, 12, Value::Null, false);
    transient["ephemeral_message_id"] = json!(22);
    let mut receiver = hit(11, 13, Value::Null, false);
    receiver["receiver_id"] = json!({"@type":"messageSenderUser","user_id":55});
    page(
        &mut s,
        vec![
            hit(11, 7, Value::Null, false),
            protected,
            secret,
            expired,
            malformed,
            transient,
            receiver,
        ],
        "",
    );
    let (_, hits, _, _) = results(&s);
    assert_eq!(
        hits.iter().map(|h| h.message_id).collect::<Vec<_>>(),
        vec![7, 8]
    );
    assert_eq!(hits[1].preview, "Protected message");
    no_open_or_read(&s);
    let mut now_restricted = hit(11, 7, Value::Null, false);
    now_restricted["content"] = json!({"@type":"messageExpiredPhoto"});
    s.consume(json!({"@type":"updateNewMessage","message":now_restricted}));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::GlobalSearchHitInvalidated {
            generation: 1,
            chat_id: 11,
            message_id: 7
        }
    )));
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: 11,
        message_id: 7,
        destination: D::Message,
    });
    no_open_or_read(&s);

    // Actual returned history must independently establish ordinary lifetime;
    // a previously visible result cannot turn an expired native row into an anchor.
    search(&mut s, 2, "");
    page(&mut s, vec![hit(11, 9, Value::Null, false)], "");
    s.command(Command::OpenGlobalSearchResult {
        generation: 2,
        chat_id: 11,
        message_id: 9,
        destination: D::Message,
    });
    let mut expired = hit(11, 9, Value::Null, false);
    expired["content"] = json!({"@type":"messageExpiredVoiceNote"});
    history(&mut s, vec![expired]);
    assert!(!s.view.global_anchor_verified);
    assert!(!s.view.rows.contains_key(&9));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::MessageAnchor {
            chat_id: 11,
            message_id: 9
        }
    )));
    assert!(!s.requests.iter().any(|r| matches!(
        kind(r),
        "viewMessages" | "openMessageContent" | "getChatSponsoredMessages"
    )));
}

#[test]
fn hidden_information_callbacks_do_not_retire_global_result_owner_or_fetch_information() {
    use crate::{group_info::Command as G, message_read_date::Command as R};
    let mut s = ready();
    own(&mut s);
    s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Group","type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true}}}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"is_active":true,"upgraded_to_supergroup_id":0,"status":{"@type":"chatMemberStatusMember"}}}));
    s.command(Command::OpenChat(11));
    s.requests.clear();
    search(&mut s, 1, "");
    page(&mut s, vec![hit(11, 7, Value::Null, false)], "opaque-next");
    assert!(s.search.global_active());
    s.command(Command::GroupInfo(G::Browse {
        chat_id: 11,
        generation: 1,
    }));
    s.command(Command::MessageReadDate(R::Lookup {
        chat_id: 11,
        message_id: 7,
        generation: 1,
    }));
    assert!(s.search.global_active() && !s.group_info_open() && !s.read_date_active());
    assert!(!s.requests.iter().any(|q| matches!(
        kind(q),
        "getChat" | "getBasicGroup" | "getBasicGroupFullInfo" | "getMessage" | "getMessageReadDate"
    )));
    search(&mut s, 2, "opaque-next");
    assert!(
        s.requests
            .iter()
            .any(|q| kind(q) == "searchMessages" && q["offset"] == "opaque-next")
    );
}

fn dated_search(s: &mut State, generation: u64, offset: &str, dates: crate::GlobalSearchDates) {
    s.command(Command::SearchGlobalMessages {
        generation,
        query: "review".into(),
        offset: offset.into(),
        dates,
    });
}
fn dated_hit(chat: i64, id: i64, date: Value) -> Value {
    let mut v = hit(chat, id, Value::Null, false);
    v["date"] = date;
    v
}
#[test]
fn global_search_dates_are_exact_native_inclusive_and_skip_nonmatching_rows_before_hydration() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Fixture");
    s.requests.clear();
    let dates = crate::GlobalSearchDates::new(Some(100), Some(200)).unwrap();
    dated_search(&mut s, 1, "", dates);
    let wire = s.next_native_request().expect("one actual search");
    assert_eq!(wire["@type"], "searchMessages");
    assert_eq!(
        (wire["min_date"].as_i64(), wire["max_date"].as_i64()),
        (Some(100), Some(200))
    );
    assert_eq!(wire["chat_list"], Value::Null);
    assert_eq!(wire["filter"], Value::Null);
    assert!(
        !s.allow_native_global_search_dispatch(&wire),
        "one physical request owner"
    );
    assert!(s.next_native_request().is_none());
    wire_reply(
        &mut s,
        &wire,
        json!({"@type":"foundMessages","messages":[
        dated_hit(11,3,json!(200)),dated_hit(11,4,json!(100)),
        dated_hit(33,5,json!(201)),dated_hit(44,6,json!(99)),dated_hit(55,7,json!("150")),
        dated_hit(66,8,Value::Null)
    ],"next_offset":"opaque","total_count":6}),
    );
    let (g, hits, next, _) = results(&s);
    assert_eq!(g, 1);
    assert_eq!(next, "opaque");
    assert_eq!(
        hits.iter().map(|h| h.timestamp).collect::<Vec<_>>(),
        vec![200, 100]
    );
    assert!(
        !s.requests.iter().any(|r| r["@type"] == "getChat"),
        "filtered private rows are never hydrated"
    );
    no_open_or_read(&s);
    dated_search(&mut s, 2, "opaque", dates);
    let w = s.next_native_request().unwrap();
    assert_eq!(w["offset"], "opaque");
    assert_eq!(w["min_date"], 100);
    assert_eq!(w["max_date"], 200);
    wire_reply(
        &mut s,
        &w,
        json!({"@type":"foundMessages","messages":[dated_hit(11,3,json!(200)),dated_hit(11,9,json!(150))],"next_offset":"another","total_count":1}),
    );
    assert_eq!(
        results(&s)
            .1
            .iter()
            .map(|h| h.message_id)
            .collect::<Vec<_>>(),
        vec![9]
    );
    no_open_or_read(&s);
    // The server's cursor cannot be repurposed for a different date range.
    dated_search(
        &mut s,
        3,
        "another",
        crate::GlobalSearchDates::new(Some(101), Some(200)).unwrap(),
    );
    assert!(!s.requests.iter().any(|r| r["@type"] == "searchMessages"));
    s.command(Command::OpenGlobalSearchResult {
        generation: 2,
        chat_id: 11,
        message_id: 9,
        destination: D::Message,
    });
    no_open_or_read(&s);
}
#[test]
fn global_search_date_change_does_not_reuse_old_cursor_or_late_reply() {
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Fixture");
    s.requests.clear();
    let first = crate::GlobalSearchDates::new(Some(100), None).unwrap();
    let second = crate::GlobalSearchDates::new(None, Some(200)).unwrap();
    dated_search(&mut s, 1, "", first);
    let w = s.next_native_request().unwrap();
    assert_eq!(w["min_date"], 100);
    assert_eq!(w["max_date"], 0);
    s.command(Command::ClearSearch);
    assert!(s.next_native_request().is_none());
    dated_search(&mut s, 2, "", second);
    let w2 = s.next_native_request().unwrap();
    assert_eq!(w2["min_date"], 0);
    assert_eq!(w2["max_date"], 200);
    wire_reply(
        &mut s,
        &w,
        json!({"@type":"foundMessages","messages":[dated_hit(11,3,json!(202))],"next_offset":"old","total_count":1}),
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::GlobalMessageSearch { generation: 1, .. }))
    );
    wire_reply(
        &mut s,
        &w2,
        json!({"@type":"foundMessages","messages":[dated_hit(11,4,json!(200))],"next_offset":"","total_count":1}),
    );
    assert_eq!(results(&s).1[0].message_id, 4);
    no_open_or_read(&s);
}
#[test]
fn global_search_date_wire_is_owned_and_bounds_cannot_change_at_dispatch() {
    use crate::GlobalSearchDates as Dates;
    assert!(Dates::new(Some(0), None).is_none());
    assert!(Dates::new(None, Some(-1)).is_none());
    assert!(Dates::new(Some(201), Some(200)).is_none());
    assert!(Dates::new(Some(1), Some(1)).is_some());
    assert_eq!(Dates::new(None, None), Some(Dates::default()));
    let mut s = ready();
    own(&mut s);
    chat(&mut s, 11, "Fixture");
    s.requests.clear();
    dated_search(&mut s, 1, "", Dates::new(Some(100), Some(200)).unwrap());
    let mut w = dispatch(&mut s, "searchMessages");
    w["max_date"] = json!(201);
    assert!(
        !s.allow_native_global_search_dispatch(&w),
        "the accepted query and date bounds own the actual wire"
    );
    w.as_object_mut().unwrap().remove("@extra");
    assert!(
        !s.allow_native_global_search_dispatch(&w),
        "raw searchMessages is never an owner"
    );
    no_open_or_read(&s);
}
