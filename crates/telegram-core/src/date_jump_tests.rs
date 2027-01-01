//! Signed date lookup fixtures, exact native dispatch + ordinary anchor path.
use super::*;
use crate::{DateJumpAnchor, DateJumpCutoff};
const CHAT: i64 = 11;
const TARGET: i64 = 5 << 20;
const BEFORE: i64 = 4 << 20;
const TS: i32 = 1_709_235_100;
fn cutoff() -> DateJumpCutoff {
    DateJumpCutoff::from_seconds(1_709_251_199).unwrap()
}
fn raw_date(chat: i64, id: i64, time: i32) -> Value {
    json!({"@type":"message","chat_id":chat,"id":id,"date":time,"edit_date":0,
        "sender_id":{"@type":"messageSenderUser","user_id":42},"is_outgoing":false,"is_channel_post":false,
        "sending_state":null,"scheduling_state":null,"topic_id":null,"self_destruct_type":null,
        "self_destruct_in":0.0,"ephemeral_message_id":0,"restriction_info":null,"can_be_saved":true,
        "paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,
        "content":{"@type":"messageText","text":{"@type":"formattedText","text":"Synthetic dated row","entities":[]}}})
}
fn fixture() -> State {
    let mut s = typing_fixture();
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":CHAT,"title":"Fixture",
        "type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,
        "permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":1<<20,"unread_count":2,"is_marked_as_unread":false}}));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(&mut s, vec![raw_date(CHAT, TARGET, TS)]);
    s.events.clear();
    s
}
fn go(s: &mut State, g: u64) {
    s.command(Command::JumpToDate {
        generation: g,
        chat_id: CHAT,
        cutoff: cutoff(),
    });
}
fn request(s: &mut State) -> Value {
    let q = std::iter::from_fn(|| s.next_native_request())
        .find(|q| kind(q) == "getChatMessageByDate")
        .expect("explicit date wire");
    assert_eq!(q["chat_id"], CHAT);
    assert_eq!(q["date"], cutoff().seconds());
    q
}
fn result(s: &State) -> Option<Result<DateJumpAnchor, String>> {
    s.events.iter().rev().find_map(|e| match e {
        Event::DateJumpResult { result, .. } => Some(result.clone()),
        _ => None,
    })
}
fn select(s: &mut State, g: u64, id: i64) {
    s.command(Command::OpenSearchMessage {
        generation: g,
        chat_id: CHAT,
        message_id: id,
    });
}
fn no_lookup_or_view(s: &mut State) {
    assert!(
        !std::iter::from_fn(|| s.next_native_request()).any(|q| matches!(
            kind(&q),
            "getChatMessageByDate"
                | "getChatHistory"
                | "openMessageContent"
                | "viewMessages"
                | "downloadFile"
        ))
    );
}
#[test]
fn date_jump_exact_go_lookup_then_explicit_selected_history_anchor_never_marks_read() {
    let mut s = fixture();
    assert!(s.requests.iter().all(|q| kind(q) != "getChatMessageByDate"));
    go(&mut s, 1);
    let q = request(&mut s);
    assert!(!s.allow_native_date_jump_dispatch(&q));
    wire_reply(&mut s, &q, raw_date(CHAT, TARGET, TS));
    assert_eq!(
        result(&s),
        Some(Ok(DateJumpAnchor {
            message_id: TARGET,
            timestamp: TS
        }))
    );
    no_lookup_or_view(&mut s);
    select(&mut s, 1, TARGET);
    assert!(s.view.anchored && s.view.global_anchor.is_none());
    assert!(s.requests.iter().any(|v| kind(v) == "getChatHistory"
        && v["chat_id"] == CHAT
        && v["from_message_id"] == TARGET
        && v["offset"] == -20));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(
        &mut s,
        vec![raw_date(CHAT, BEFORE, TS - 1), raw_date(CHAT, TARGET, TS)],
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::MessageAnchor {
            chat_id: CHAT,
            message_id: TARGET
        }
    )));
    assert!(!s.view.global_anchor_verified);
    assert!(
        !s.requests
            .iter()
            .any(|q| matches!(kind(q), "viewMessages" | "openMessageContent"))
    );
}
#[test]
fn date_lookup_rejects_wrong_chat_future_date_local_message_or_restricted_source_and_404() {
    for raw in [
        raw_date(88, TARGET, TS),
        raw_date(CHAT, TARGET, cutoff().seconds() + 1),
        raw_date(CHAT, 5, TS),
        json!({"@type":"error","code":404}),
        {
            let mut v = raw_date(CHAT, TARGET, TS);
            v["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":1});
            v
        },
        {
            let mut v = raw_date(CHAT, TARGET, TS);
            v["can_be_saved"] = json!(false);
            v
        },
        {
            let mut v = raw_date(CHAT, TARGET, TS);
            v["paid_message_star_count"] = json!(1);
            v
        },
    ] {
        let mut s = fixture();
        go(&mut s, 1);
        let q = request(&mut s);
        wire_reply(&mut s, &q, raw);
        assert!(matches!(result(&s), Some(Err(_))));
        select(&mut s, 1, TARGET);
        no_lookup_or_view(&mut s);
    }
}
#[test]
fn obsolete_date_owner_cancel_new_day_and_forged_method_never_dispatch_or_open() {
    let mut s = fixture();
    go(&mut s, 1);
    let queued = s
        .requests
        .iter()
        .find(|v| kind(v) == "getChatMessageByDate")
        .unwrap()
        .clone();
    s.command(Command::ClearSearch);
    assert!(!s.allow_native_date_jump_dispatch(&queued));
    no_lookup_or_view(&mut s);
    go(&mut s, 2);
    let stale = request(&mut s);
    let other = DateJumpCutoff::from_seconds(i64::from(cutoff().seconds()) - 86_400).unwrap();
    s.command(Command::JumpToDate {
        generation: 3,
        chat_id: CHAT,
        cutoff: other,
    });
    let new = std::iter::from_fn(|| s.next_native_request())
        .find(|q| kind(q) == "getChatMessageByDate")
        .unwrap();
    assert_eq!(new["date"], other.seconds());
    wire_reply(&mut s, &stale, raw_date(CHAT, TARGET, TS));
    wire_reply(&mut s, &new, raw_date(CHAT, BEFORE, other.seconds() - 1));
    select(&mut s, 3, TARGET);
    no_lookup_or_view(&mut s);

    for field in ["date", "@type"] {
        let mut s = fixture();
        go(&mut s, 1);
        let mut q = s
            .requests
            .iter()
            .find(|v| kind(v) == "getChatMessageByDate")
            .unwrap()
            .clone();
        q[field] = if field == "date" {
            json!(1)
        } else {
            json!("searchMessages")
        };
        assert!(!s.allow_native_date_jump_dispatch(&q));
        no_lookup_or_view(&mut s);
    }
}
#[test]
fn date_target_deleted_during_lookup_or_wrong_native_history_date_has_no_anchor() {
    let mut s = fixture();
    go(&mut s, 1);
    let q = request(&mut s);
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[TARGET],"from_cache":false}));
    wire_reply(&mut s, &q, raw_date(CHAT, TARGET, TS));
    assert!(matches!(result(&s), Some(Err(_))));
    select(&mut s, 1, TARGET);
    no_lookup_or_view(&mut s);

    let mut s = fixture();
    go(&mut s, 1);
    let q = request(&mut s);
    wire_reply(&mut s, &q, raw_date(CHAT, TARGET, TS));
    select(&mut s, 1, TARGET);
    history(&mut s, vec![raw_date(CHAT, TARGET, TS + 1)]);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::HistoryFailed { chat_id: CHAT, .. }))
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::MessageAnchor { .. }))
    );
}
#[test]
fn protected_or_secret_chat_and_lost_account_never_dispatch_date_lookup() {
    for ty in [
        json!({"@type":"chatTypeSecret","secret_chat_id":7,"user_id":11}),
        json!({"@type":"chatTypePrivate","user_id":11}),
    ] {
        let mut s = fixture();
        s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":CHAT,"type":ty,"title":"Restricted","has_protected_content":true}}));
        go(&mut s, 1);
        assert!(matches!(result(&s), Some(Err(_))));
        no_lookup_or_view(&mut s);
    }
    let mut s = fixture();
    go(&mut s, 1);
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"999"}}));
    no_lookup_or_view(&mut s);
}
