use super::*;
use crate::message_read_date::{Command as C, Result as R};
use std::time::Instant;
const CHAT: i64 = 11;
const OWN: i64 = 900;
const MID: i64 = 5 << 20;
const SENT: i64 = 1_798_688_000;
pub(super) fn outgoing() -> Value {
    json!({"@type":"message","id":MID,"chat_id":CHAT,"sender_id":{"@type":"messageSenderUser","user_id":OWN},
        "sending_state":null,"scheduling_state":null,"topic_id":null,"is_outgoing":true,"is_channel_post":false,
        "date":SENT,"edit_date":0,"self_destruct_type":null,"self_destruct_in":0,"auto_delete_in":0,"ephemeral_message_id":0,
        "paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"sender_business_bot_user_id":0,
        "import_info":null,"guest_bot_caller_id":null,"content":{"@type":"messageText","text":{"@type":"formattedText","text":"Fixture","entities":[]}}})
}
pub(super) fn person(kind: &str) -> Value {
    json!({"@type":"user","id":CHAT,"first_name":"Fixture","last_name":"Person","have_access":true,"is_support":false,"type":{"@type":kind}})
}
fn fixture(message: Value, chat_type: Value, user: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateUser","user":user}));
    s.consume(json!({"@type":"updateNewChat","chat":{"id":CHAT,"title":"Fixture","type":chat_type,"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":0,"unread_count":0,"is_marked_as_unread":false}}));
    s.command(Command::OpenChat(CHAT));
    history(&mut s, vec![message]);
    s.requests.clear();
    s.events.clear();
    s
}
fn private() -> Value {
    json!({"@type":"chatTypePrivate","user_id":CHAT})
}
fn selected(s: &mut State, granted: bool) -> bool {
    s.command(Command::SelectMessage {
        chat_id: CHAT,
        message_id: MID,
    });
    if !has(s, "getMessageProperties") {
        return false;
    }
    reply(
        s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_get_read_date":granted}),
    );
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::MessageActions { can_read_date, .. } => Some(*can_read_date),
            _ => None,
        })
        .unwrap_or(false)
}
fn lookup(s: &mut State, g: u64) {
    s.command(Command::MessageReadDate(C::Lookup {
        chat_id: CHAT,
        message_id: MID,
        generation: g,
    }));
}
fn close(s: &mut State, g: u64) {
    s.command(Command::MessageReadDate(C::Dismiss {
        chat_id: CHAT,
        message_id: MID,
        generation: g,
    }));
}
fn result(s: &State, g: u64) -> Option<R> {
    s.events.iter().rev().find_map(|e| match e {
        Event::MessageReadDate(e)
            if e.generation == g && e.chat_id == CHAT && e.message_id == MID =>
        {
            Some(e.result)
        }
        _ => None,
    })
}
fn has(s: &State, what: &str) -> bool {
    s.requests.iter().any(|v| v["@type"] == what)
}
fn wire(s: &mut State, what: &str) -> Value {
    std::iter::from_fn(|| s.next_native_request())
        .find(|r| r["@type"] == what)
        .expect(what)
}
fn advance(s: &mut State) -> Value {
    let source = wire(s, "getMessage");
    wire_reply(s, &source, outgoing());
    let prop = wire(s, "getMessageProperties");
    wire_reply(
        s,
        &prop,
        json!({"@type":"messageProperties","can_get_read_date":true}),
    );
    wire(s, "getMessageReadDate")
}
fn valid() -> State {
    fixture(outgoing(), private(), person("userTypeRegular"))
}

#[test]
fn native_read_date_is_explicit_permission_checked_and_typed_not_inferred() {
    for (raw, want) in [
        (
            json!({"@type":"messageReadDateRead","read_date":SENT+4}),
            R::Read(SENT + 4),
        ),
        (json!({"@type":"messageReadDateUnread"}), R::Unread),
        (json!({"@type":"messageReadDateTooOld"}), R::TooOld),
        (
            json!({"@type":"messageReadDateUserPrivacyRestricted"}),
            R::PeerPrivacy,
        ),
        (
            json!({"@type":"messageReadDateMyPrivacyRestricted"}),
            R::OwnPrivacy,
        ),
        (
            json!({"@type":"messageReadDateRead","read_date":SENT-1}),
            R::Unavailable,
        ),
        (
            json!({"@type":"messageReadDateRead","read_date":"not a timestamp"}),
            R::Unavailable,
        ),
        (
            json!({"@type":"error","code":400,"message":"private data must not be rendered"}),
            R::Unavailable,
        ),
        (json!({"@type":"ok"}), R::Unavailable),
    ] {
        let mut s = valid();
        assert!(selected(&mut s, true));
        s.consume(json!({"@type":"updateChatReadOutbox","chat_id":CHAT,"last_read_outbox_message_id":MID}));
        assert!(!has(&s, "getMessageReadDate") && result(&s, 1).is_none());
        lookup(&mut s, 1);
        // A stale global query is not a visibility change or a new lookup.
        s.command(Command::SearchGlobalMessages {
            generation: 0,
            query: "stale".into(),
            offset: String::new(),
            dates: Default::default(),
        });
        assert!(s.read_date_active() && !s.search.global_active());
        let native = advance(&mut s);
        assert_eq!(native["chat_id"], CHAT);
        assert_eq!(native["message_id"], MID);
        assert!(!has(&s, "viewMessages") && !has(&s, "sendChatAction"));
        assert!(
            !s.allow_read_date_dispatch(&native, Instant::now()),
            "duplicate physical envelope"
        );
        wire_reply(&mut s, &native, raw);
        assert_eq!(result(&s, 1), Some(want));
        lookup(&mut s, 1);
        assert!(
            !has(&s, "getMessageReadDate") && !has(&s, "getMessage"),
            "no automatic/replayed lookup"
        );
        close(&mut s, 1);
        assert!(!s.read_date_active());
        lookup(&mut s, 2);
        assert_eq!(result(&s, 2), Some(R::Unavailable));
        assert!(
            !has(&s, "getMessage"),
            "fresh selection is required even with new request generation"
        );
    }
}

#[test]
fn deny_unknown_peer_self_secret_nonordinary_wrong_sender_and_false_permission() {
    let mut s = valid();
    assert!(!selected(&mut s, false));
    lookup(&mut s, 1);
    assert!(!has(&s, "getMessage") && result(&s, 1) == Some(R::Unavailable));
    for (mut raw, typ, user) in [
        (
            outgoing(),
            json!({"@type":"chatTypeSecret","secret_chat_id":5,"user_id":CHAT}),
            person("userTypeRegular"),
        ),
        (
            outgoing(),
            json!({"@type":"chatTypePrivate","user_id":OWN}),
            person("userTypeRegular"),
        ),
        (outgoing(), private(), person("userTypeBot")),
        (
            outgoing(),
            private(),
            json!({"@type":"user","id":CHAT,"have_access":true,"is_support":true,"type":{"@type":"userTypeRegular"}}),
        ),
    ] {
        raw["sender_id"]["user_id"] = json!(OWN);
        let mut s = fixture(raw, typ, user);
        assert!(!selected(&mut s, true));
        lookup(&mut s, 1);
        assert!(!has(&s, "getMessageReadDate") && !has(&s, "getMessage"));
    }
    for (field, val) in [
        ("is_outgoing", json!(false)),
        (
            "sender_id",
            json!({"@type":"messageSenderUser","user_id":123}),
        ),
        ("ephemeral_message_id", json!(12)),
        ("auto_delete_in", Value::Null),
        ("self_destruct_in", json!(5)),
        ("content", json!({"@type":"messagePhoto","is_secret":true})),
        ("content", json!({"@type":"messagePhoto"})),
        ("content", json!({"@type":"messageExpiredVoiceNote"})),
        ("is_channel_post", json!(true)),
        (
            "scheduling_state",
            json!({"@type":"messageSchedulingStateSendAtDate","send_date":SENT+60}),
        ),
    ] {
        let mut raw = outgoing();
        raw[field] = val;
        let mut s = fixture(raw, private(), person("userTypeRegular"));
        // The history may exclude scheduled rows altogether.
        if !s.view.rows.contains_key(&MID) {
            lookup(&mut s, 1);
            assert!(!has(&s, "getMessageReadDate"));
            continue;
        }
        assert!(!selected(&mut s, true));
        lookup(&mut s, 1);
        assert!(!has(&s, "getMessageReadDate") && !has(&s, "getMessage"));
    }
}

#[test]
fn exact_fresh_source_and_permission_recheck_are_required() {
    for change in [
        "sender",
        "chat",
        "message",
        "edited",
        "permission",
        "unknown permission",
    ] {
        let mut s = valid();
        assert!(selected(&mut s, true));
        lookup(&mut s, 1);
        let source = wire(&mut s, "getMessage");
        let mut raw = outgoing();
        match change {
            "sender" => raw["sender_id"]["user_id"] = json!(901),
            "chat" => raw["chat_id"] = json!(22),
            "message" => raw["id"] = json!(MID + (1 << 20)),
            "edited" => raw["edit_date"] = json!(SENT + 2),
            _ => {}
        }
        wire_reply(&mut s, &source, raw);
        if change == "permission" || change == "unknown permission" {
            let prop = wire(&mut s, "getMessageProperties");
            wire_reply(
                &mut s,
                &prop,
                if change == "permission" {
                    json!({"@type":"messageProperties","can_get_read_date":false})
                } else {
                    json!({"@type":"messageProperties"})
                },
            );
        }
        assert!(!has(&s, "getMessageReadDate"), "{change}");
        assert_eq!(result(&s, 1), Some(R::Unavailable));
    }
}

#[test]
fn queued_or_dispatched_date_cannot_cross_identity_or_action_scope() {
    for change in [
        "dismiss",
        "new selection",
        "account",
        "peer",
        "edited",
        "deleted",
        "switch",
    ] {
        for dispatched in [false, true] {
            let mut s = valid();
            assert!(selected(&mut s, true));
            lookup(&mut s, 1);
            let source = wire(&mut s, "getMessage");
            wire_reply(&mut s, &source, outgoing());
            let prop = wire(&mut s, "getMessageProperties");
            wire_reply(
                &mut s,
                &prop,
                json!({"@type":"messageProperties","can_get_read_date":true}),
            );
            let date = if dispatched {
                wire(&mut s, "getMessageReadDate")
            } else {
                dispatch(&mut s, "getMessageReadDate")
            };
            match change {
                "dismiss"=>close(&mut s,1),
                "new selection"=>s.command(Command::SelectMessage{chat_id:CHAT,message_id:MID}),
                "account"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
                "peer"=>s.consume(json!({"@type":"updateUser","user":person("userTypeDeleted")})),
                "edited"=>s.consume(json!({"@type":"updateMessageEdited","chat_id":CHAT,"message_id":MID,"edit_date":SENT+5})),
                "deleted"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[MID],"is_permanent":true,"from_cache":false})),
                "switch"=>s.command(Command::OpenChat(22)),
                _=>unreachable!(),
            }
            assert!(
                !s.allow_read_date_dispatch(&date, Instant::now()),
                "{change}"
            );
            wire_reply(
                &mut s,
                &date,
                json!({"@type":"messageReadDateRead","read_date":SENT+9}),
            );
            assert!(!matches!(result(&s, 1), Some(R::Read(_))), "{change}");
            assert!(!s.read_date_active());
            assert!(!has(&s, "getMessageReadDate"));
        }
    }
}

#[test]
fn read_date_expiration_withdraws_only_its_query_and_never_becomes_persistent_suppression() {
    let mut s = valid();
    assert!(selected(&mut s, true));
    lookup(&mut s, 1);
    let src = wire(&mut s, "getMessage");
    wire_reply(&mut s, &src, outgoing());
    let prop = wire(&mut s, "getMessageProperties");
    wire_reply(
        &mut s,
        &prop,
        json!({"@type":"messageProperties","can_get_read_date":true}),
    );
    assert!(has(&s, "getMessageReadDate") && s.read_date_active());
    s.tick_read_date(Instant::now() + std::time::Duration::from_secs(30));
    assert!(!has(&s, "getMessageReadDate") && !s.read_date_active());
    assert_eq!(result(&s, 1), Some(R::Unavailable));
    assert!(selected(&mut s, true));
    lookup(&mut s, 2);
    let date = advance(&mut s);
    wire_reply(
        &mut s,
        &date,
        json!({"@type":"messageReadDateRead","read_date":SENT+6}),
    );
    assert_eq!(result(&s, 2), Some(R::Read(SENT + 6)));
    // A lost UI dismissal cannot keep ordinary native activity suppressed.
    s.tick_read_date(Instant::now() + std::time::Duration::from_secs(30));
    assert!(!s.read_date_active());
    assert!(
        !has(&s, "getMessageReadDate") && !has(&s, "viewMessages") && !has(&s, "sendChatAction")
    );
}
