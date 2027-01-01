//! Synthetic exact signed native search envelopes. No real Telegram access.
use super::*;
use crate::MessageSearchFilter as F;
const CHAT: i64 = 11;
const A: i64 = 8 << 20;
const B: i64 = 7 << 20;
const OTHER: i64 = 6 << 20;
fn fixture(secret: bool) -> State {
    let mut s = ready();
    let ty = if secret {
        json!({"@type":"chatTypeSecret","secret_chat_id":7,"user_id":42})
    } else {
        json!({"@type":"chatTypeBasicGroup","basic_group_id":7})
    };
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":CHAT,"title":"Fixture","type":ty,"has_protected_content":false,"permissions":{"can_send_basic_messages":true},"block_list":null}}));
    s.command(Command::OpenChat(CHAT));
    history(&mut s, vec![]);
    s.requests.clear();
    s.events.clear();
    s
}
fn search(s: &mut State, g: u64, f: F, q: &str, from: i64) {
    s.command(Command::SearchMessages {
        generation: g,
        chat_id: CHAT,
        filter: f,
        query: q.into(),
        from_message_id: from,
    });
}
fn physical(s: &mut State) -> Value {
    std::iter::from_fn(|| s.next_native_request())
        .find(|v| kind(v) == "searchChatMessages")
        .expect("explicit native search")
}
fn found(chat: i64, id: i64, content: &str) -> Value {
    json!({"@type":"message","id":id,"chat_id":chat,"date":1700000000,
        "is_outgoing":false,"is_channel_post":false,"can_be_saved":true,
        "sender_id":{"@type":"messageSenderUser","user_id":42},"content":{"@type":content,
            "caption":{"@type":"formattedText","text":"Fixture","entities":[]},"text":{"@type":"formattedText","text":"Fixture","entities":[]}}})
}
fn page(items: Vec<Value>, next: i64) -> Value {
    json!({"@type":"foundChatMessages","messages":items,"next_from_message_id":next})
}
fn no_search(s: &mut State) {
    assert!(
        !std::iter::from_fn(|| s.next_native_request()).any(|v| matches!(
            kind(&v),
            "searchChatMessages"
                | "searchMessages"
                | "searchPublicChats"
                | "viewMessages"
                | "downloadFile"
                | "openMessageContent"
        ))
    );
}
#[test]
fn media_search_exact_filter_only_browse_and_excludes_cross_chat_or_other_native_type() {
    for (f, native, content) in [
        (F::Photos, "searchMessagesFilterPhoto", "messagePhoto"),
        (F::Videos, "searchMessagesFilterVideo", "messageVideo"),
        (F::Files, "searchMessagesFilterDocument", "messageDocument"),
        (F::Audio, "searchMessagesFilterAudio", "messageAudio"),
    ] {
        let mut s = fixture(false);
        search(&mut s, 1, f, "   ", 0);
        let q = physical(&mut s);
        assert_eq!(q["query"], "");
        assert_eq!(q["filter"], json!({"@type":native}));
        assert_eq!(q["chat_id"], CHAT);
        assert_eq!(q["from_message_id"], 0);
        assert_eq!(q["limit"], 50);
        assert!(!s.allow_native_chat_message_search_dispatch(&q));
        wire_reply(
            &mut s,
            &q,
            page(
                vec![
                    found(CHAT, A, content),
                    found(CHAT, B, "messageVoiceNote"),
                    found(92, OTHER, content),
                ],
                0,
            ),
        );
        assert!(
            matches!(s.events.back(),Some(Event::MessageSearch{generation:1,filter,query,messages,next_from_message_id:0,..})
            if *filter==f&&query.is_empty()&&messages.len()==1&&messages[0].id==A)
        );
        no_search(&mut s);
        s.command(Command::OpenSearchMessage {
            generation: 1,
            chat_id: CHAT,
            message_id: B,
        });
        assert!(matches!(
            s.events.back(),
            Some(Event::SearchFailed { generation: 1, .. })
        ));
    }
}
#[test]
fn media_search_page_is_bound_to_query_chat_filter_and_navigation_preserves_older_ids() {
    let mut s = fixture(false);
    search(&mut s, 1, F::Photos, "trip", 0);
    let q = physical(&mut s);
    wire_reply(&mut s, &q, page(vec![found(CHAT, A, "messagePhoto")], B));
    search(&mut s, 2, F::Photos, "trip", B);
    let q = physical(&mut s);
    assert_eq!(q["from_message_id"], B);
    assert_eq!(q["filter"]["@type"], "searchMessagesFilterPhoto");
    wire_reply(
        &mut s,
        &q,
        page(
            vec![
                found(CHAT, A, "messagePhoto"),
                found(CHAT, B, "messagePhoto"),
                found(CHAT, OTHER, "messageDocument"),
            ],
            0,
        ),
    );
    assert!(
        matches!(s.events.back(),Some(Event::MessageSearch{generation:2,filter:F::Photos,messages,..}) if messages.len()==1&&messages[0].id==B)
    );
    s.command(Command::OpenSearchMessage {
        generation: 2,
        chat_id: CHAT,
        message_id: A,
    });
    assert!(
        s.requests.iter().any(|q| kind(q) == "getChatHistory"
            && q["from_message_id"] == A
            && q["offset"] == -20)
    );

    for (f, query) in [(F::Videos, "trip"), (F::Photos, "different")] {
        let mut s = fixture(false);
        search(&mut s, 1, F::Photos, "trip", 0);
        let q = physical(&mut s);
        wire_reply(&mut s, &q, page(vec![found(CHAT, A, "messagePhoto")], B));
        search(&mut s, 2, f, query, B);
        no_search(&mut s);
        assert!(matches!(
            s.events.back(),
            Some(Event::SearchFailed { generation: 2, .. })
        ));
        s.command(Command::OpenSearchMessage {
            generation: 1,
            chat_id: CHAT,
            message_id: A,
        });
        assert!(matches!(
            s.events.back(),
            Some(Event::SearchFailed { generation: 1, .. })
        ));
    }
}
#[test]
fn media_search_cancelled_envelope_and_late_media_page_never_earn_anchor() {
    let mut s = fixture(false);
    search(&mut s, 1, F::Audio, "song", 0);
    let queued = s
        .requests
        .iter()
        .find(|q| kind(q) == "searchChatMessages")
        .unwrap()
        .clone();
    s.command(Command::ClearSearch);
    assert!(!s.allow_native_chat_message_search_dispatch(&queued));
    no_search(&mut s);
    search(&mut s, 2, F::Audio, "song", 0);
    let stale = physical(&mut s);
    search(&mut s, 3, F::Files, "song", 0);
    let current = physical(&mut s);
    wire_reply(
        &mut s,
        &stale,
        page(vec![found(CHAT, A, "messageAudio")], B),
    );
    wire_reply(
        &mut s,
        &current,
        page(vec![found(CHAT, B, "messageDocument")], 0),
    );
    s.command(Command::OpenSearchMessage {
        generation: 3,
        chat_id: CHAT,
        message_id: A,
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::SearchFailed { generation: 3, .. })
    ));
    no_search(&mut s);
}
#[test]
fn forged_filter_or_native_method_is_not_the_approved_search_envelope() {
    for field in ["filter", "@type", "query"] {
        let mut s = fixture(false);
        search(&mut s, 1, F::Photos, "trip", 0);
        let mut q = s
            .requests
            .iter()
            .find(|q| kind(q) == "searchChatMessages")
            .unwrap()
            .clone();
        q[field] = match field {
            "filter" => json!({"@type":"searchMessagesFilterVideo"}),
            "@type" => json!("searchMessages"),
            _ => json!("wrong"),
        };
        assert!(!s.allow_native_chat_message_search_dispatch(&q));
        no_search(&mut s);
        assert!(matches!(
            s.events.back(),
            Some(Event::SearchFailed { generation: 1, .. })
        ));
    }
}
#[test]
fn unsupported_secret_chat_and_blank_all_query_do_not_dispatch() {
    let mut s = fixture(true);
    search(&mut s, 1, F::Photos, "", 0);
    no_search(&mut s);
    let mut s = fixture(false);
    search(&mut s, 1, F::All, "", 0);
    no_search(&mut s);
    search(&mut s, 2, F::All, "text", 0);
    let q = physical(&mut s);
    assert_eq!(q["filter"]["@type"], "searchMessagesFilterEmpty");
}
