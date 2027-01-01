//! No real locations, devices, accounts, or native writes. Exercise the
//! exact state and native outbox against signed-schema synthetic replies.
use super::*;
use crate::location::{Command as C, Point, Review, Status};
const CHAT: i64 = 11;
const USER: i64 = 7781;
const MID: i64 = 5 << 20;
fn chat() -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Fixture recipient","type":{"@type":"chatTypePrivate","user_id":USER},"block_list":null,"has_protected_content":false,"permissions":{"can_send_basic_messages":true}})
}
fn user() -> Value {
    json!({"@type":"user","id":USER,"type":{"@type":"userTypeRegular"},"first_name":"Fixture","last_name":"Person","have_access":true,"is_support":false,"is_contact":false})
}
fn fixture() -> (State, Review) {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateUser","user":user()}));
    s.consume(json!({"@type":"updateNewChat","chat":chat()}));
    s.command(Command::OpenChat(CHAT));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(&mut s, vec![]);
    let r = Review::new(CHAT, 1, Point::parse("12.123456", "-34.5").unwrap()).unwrap();
    (s, r)
}
fn request(s: &mut State, method: &str) -> Value {
    let v = dispatch(s, method);
    assert!(s.allow_location_dispatch(&v), "{method}");
    v
}
fn checked(s: &mut State) {
    let w = request(s, "getChat");
    wire_reply(s, &w, chat());
    let w = request(s, "getUser");
    assert_eq!(w["user_id"], USER);
    wire_reply(s, &w, user());
    let w = request(s, "canSendMessageToUser");
    assert_eq!(w["user_id"], USER);
    assert_eq!(w["only_local"], false);
    wire_reply(s, &w, json!({"@type":"canSendMessageToUserResultOk"}));
}
fn statuses(s: &State) -> Vec<&Status> {
    s.events
        .iter()
        .filter_map(|e| {
            if let Event::StaticLocation(e) = e {
                Some(&e.status)
            } else {
                None
            }
        })
        .collect()
}
fn incoming(id: i64) -> Value {
    let mut r = raw(CHAT, id, "fixture");
    for(k,v)in json!({"can_be_saved":true,"is_channel_post":false,"paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"self_destruct_in":0.0,"ephemeral_message_id":0}).as_object().unwrap(){r[k]=v.clone();}
    r["content"] = json!({"@type":"messageLocation","location":{"@type":"location","latitude":12.123456,"longitude":-34.5,"horizontal_accuracy":0.}});
    r
}
#[test]
fn static_point_requires_manual_decimal_and_bounded_exact_precision() {
    for (lat, lon) in [
        ("91", "0"),
        ("90.000001", "0"),
        ("0", "-180.000001"),
        ("NaN", "0"),
        ("1e2", "0"),
        ("0", "0,1"),
        ("0.1234567", "0"),
        (" 1", "1"),
        (".5", "0"),
        ("1.", "0"),
        ("+1", "0"),
    ] {
        assert!(Point::parse(lat, lon).is_none());
    }
    let p = Point::parse("-90.000000", "180").unwrap();
    assert_eq!(p.latitude(), "-90");
    assert_eq!(p.longitude(), "180");
    let p = Point::parse("0.000001", "-0.000001").unwrap();
    assert_eq!(p.content()["location"]["latitude"], 0.000001);
}
#[test]
fn static_point_review_and_confirmation_are_independent_native_preflights() {
    let (mut s, r) = fixture();
    s.command(Command::StaticLocation(C::Review(r.clone())));
    checked(&mut s);
    assert!(
        matches!(statuses(&s).last(),Some(Status::Ready{recipient}) if recipient=="Fixture recipient")
    );
    assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    s.command(Command::StaticLocation(C::Confirm(r.clone())));
    checked(&mut s);
    let wire = request(&mut s, "sendMessage");
    assert_eq!(wire["input_message_content"], r.point().content());
    assert_eq!(wire["chat_id"], CHAT);
    assert_eq!(wire["options"]["paid_message_star_count"], 0);
    assert_eq!(wire["options"]["only_preview"], false);
    assert!(wire["reply_to"].is_null());
    assert!(!s.allow_location_dispatch(&wire));
    let mut sent = incoming(1);
    sent["is_outgoing"] = json!(true);
    sent["sending_state"] =
        json!({"@type":"messageSendingStatePending","sending_id":wire["options"]["sending_id"]});
    wire_reply(&mut s, &wire, sent.clone());
    assert!(matches!(statuses(&s).last(), Some(Status::Ready { .. })));
    sent["id"] = json!(MID);
    sent["sending_state"] = Value::Null;
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":1,"message":sent}));
    assert!(matches!(statuses(&s).last(), Some(Status::Sent)));
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
}
#[test]
fn static_point_stale_paid_or_tampered_request_never_reaches_native_send() {
    for case in ["revoked", "paid", "renamed", "bad point", "new chat"] {
        let (mut s, r) = fixture();
        s.command(Command::StaticLocation(C::Review(r.clone())));
        checked(&mut s);
        s.command(Command::StaticLocation(C::Confirm(r.clone())));
        if case == "paid" {
            let w = request(&mut s, "getChat");
            wire_reply(&mut s, &w, chat());
            let w = request(&mut s, "getUser");
            wire_reply(&mut s, &w, user());
            let w = request(&mut s, "canSendMessageToUser");
            wire_reply(
                &mut s,
                &w,
                json!({"@type":"canSendMessageToUserResultUserRestrictsNewChats"}),
            );
            assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
            continue;
        }
        if case == "renamed" {
            let w = request(&mut s, "getChat");
            let mut c = chat();
            c["title"] = json!("Different recipient");
            wire_reply(&mut s, &w, c);
            assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
            continue;
        }
        checked(&mut s);
        let mut wire = dispatch(&mut s, "sendMessage");
        match case {
            "revoked" => r.revoke(),
            "new chat" => s.command(Command::OpenChat(22)),
            _ => wire["input_message_content"]["location"]["latitude"] = json!(50.),
        }
        assert!(!s.allow_location_dispatch(&wire));
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    }
}
#[test]
fn static_native_malformed_protected_live_and_stale_rows_do_not_expose_coordinates() {
    let (mut s, _) = fixture();
    let row = incoming(MID);
    let m = s.message(&row).unwrap();
    assert_eq!(
        m.static_location.unwrap().labels(),
        ("12.123456".into(), "-34.5".into())
    );
    assert_eq!(m.preview_text(), "Location");
    for case in [
        "protected",
        "lifetime",
        "unknown coordinate",
        "live",
        "topic",
        "paid",
    ] {
        let mut r = row.clone();
        match case {
            "protected" => r["can_be_saved"] = json!(false),
            "lifetime" => r["self_destruct_in"] = json!(1.0),
            "unknown coordinate" => r["content"]["location"]["longitude"] = json!(190.),
            "live" => r["content"]["@type"] = json!("messageLiveLocation"),
            "topic" => r["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":2}),
            _ => r["paid_message_star_count"] = json!(1),
        }
        assert!(s.message(&r).unwrap().static_location.is_none(), "{case}");
        assert!(!preview(&r).contains("12.123456"));
    }
    s.consume(json!({"@type":"updateNewMessage","message":row}));
    assert!(s.view.rows[&MID].static_location.is_some());
    s.consume(json!({"@type":"updateMessageContent","chat_id":CHAT,"message_id":MID,"new_content":{"@type":"messageLiveLocation"}}));
    assert!(s.view.rows[&MID].static_location.is_none());
}
#[test]
fn static_location_wrong_native_response_retains_unresolved_owner() {
    let (mut s, r) = fixture();
    s.command(Command::StaticLocation(C::Review(r.clone())));
    checked(&mut s);
    s.command(Command::StaticLocation(C::Confirm(r.clone())));
    checked(&mut s);
    let w = request(&mut s, "sendMessage");
    wire_reply(&mut s, &w, json!({"@type":"ok"}));
    assert!(matches!(statuses(&s).last(), Some(Status::Unknown)));
    let other = Review::new(CHAT, 2, r.point()).unwrap();
    s.command(Command::StaticLocation(C::Review(other)));
    assert!(!s.profile_switch_ready());
    assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
}
