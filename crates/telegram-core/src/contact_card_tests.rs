//! Synthetic native lifecycle only. These exact actor boundaries never create
//! a TDLib worker, contact directory request, or Telegram account.
use super::*;
use crate::contact_card::{Card, Command as C, Event as E, Outcome, Permit, Review};

const CHAT: i64 = 42;
const OLD: i64 = (10 << 20) | 1;
const SERVER: i64 = 11 << 20;
fn chat() -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Garden fixture",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"block_list":null,
        "has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true},"positions":[]})
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"upgraded_to_supergroup_id":0,"status":{"@type":"chatMemberStatusMember"}})
}
fn card() -> Card {
    Card::manual("Synthetic", "Gardener", "+12025550123").unwrap()
}
fn setup() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat()}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.command(Command::OpenChat(CHAT));
    let open = physical(&mut s, "openChat");
    wire_reply(&mut s, &open, json!({"@type":"ok"}));
    history(&mut s, vec![]);
    assert!(s.native_current_open_view());
    assert_eq!(s.native_visibility_identity(), Some(900));
    assert!(s.access.reviewed_basic_target(CHAT).is_some());
    s.events.clear();
    s
}
fn physical(s: &mut State, name: &str) -> Value {
    while let Some(wire) = s.next_native_request() {
        assert!(!matches!(
            kind(&wire),
            "addContact"
                | "importContacts"
                | "getContacts"
                | "searchUserByPhoneNumber"
                | "setUserPrivacySettingRules"
                | "createCall"
        ));
        if kind(&wire) == name {
            return wire;
        }
        assert_ne!(kind(&wire), "sendMessage", "unexpected physical send");
    }
    panic!("missing exact native request {name}")
}
fn reviewed_request(s: &mut State, name: &str, result: Value) {
    let wire = physical(s, name);
    wire_reply(s, &wire, result);
}
fn review(s: &mut State, generation: u64) -> (Review, Permit) {
    let permit = Permit::new(CHAT, generation);
    s.command(Command::ContactCard(C::Review {
        chat_id: CHAT,
        generation,
        permit: permit.clone(),
        card: card(),
    }));
    reviewed_request(s, "getChat", chat());
    reviewed_request(s, "getBasicGroup", group());
    let r = s
        .events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::ContactCard(E::Ready {
                chat_id: CHAT,
                generation: g,
                result: Ok(r),
            }) if *g == generation => Some(r.clone()),
            _ => None,
        })
        .expect("actual fresh contact review");
    assert_eq!(r.card, card());
    assert_eq!(r.recipient, "Garden fixture");
    assert!(!s.requests.iter().any(|r| r["@type"] == "sendMessage"));
    (r, permit)
}
fn confirm(s: &mut State, generation: u64, r: &Review, p: &Permit) {
    s.command(Command::ContactCard(C::Confirm {
        chat_id: CHAT,
        generation,
        token: r.token,
        permit: p.clone(),
    }));
    reviewed_request(s, "getChat", chat());
    reviewed_request(s, "getBasicGroup", group());
}
fn row(id: i64, sending: Value, outgoing: bool) -> Value {
    json!({"@type":"message","id":id,"chat_id":CHAT,"date":123,"is_outgoing":outgoing,
        "sender_id":{"@type":"messageSenderUser","user_id":900},
        "is_channel_post":false,"can_be_saved":true,"topic_id":null,"reply_to":null,"sending_state":sending,
        "scheduling_state":null,"restriction_info":null,"self_destruct_type":null,"self_destruct_in":0.0,
        "ephemeral_message_id":0,"paid_message_star_count":0,"is_paid_star_suggested_post":false,
        "is_paid_gram_suggested_post":false,
        "content":{"@type":"messageContact","contact":{"@type":"contact","phone_number":"12025550123",
            "first_name":"Synthetic","last_name":"Gardener","vcard":"","user_id":0}}})
}
fn native_pending(r: &Review) -> Value {
    row(
        OLD,
        json!({"@type":"messageSendingStatePending","sending_id":r.token}),
        true,
    )
}
fn sent(s: &State, r: &Review) -> usize {
    s.events.iter().filter(|e|matches!(e,Event::ContactCard(E::Result{token,outcome:Outcome::Sent,..})if *token==r.token)).count()
}
fn unknown(s: &State, r: &Review) -> bool {
    s.events.iter().any(|e|matches!(e,Event::ContactCard(E::Result{token,outcome:Outcome::Unverified(_),..})if *token==r.token))
}
fn no_contact_side_effects(s: &State) {
    for wire in &s.requests {
        assert!(
            !matches!(
                kind(wire),
                "addContact"
                    | "importContacts"
                    | "getContacts"
                    | "searchUserByPhoneNumber"
                    | "setUserPrivacySettingRules"
                    | "createCall"
                    | "sendMessage"
            ),
            "no implicit unrelated action"
        );
    }
}
#[test]
fn reviewed_card_exact_native_payload_one_dispatch_no_import_privacy_or_phone_action() {
    let mut s = setup();
    let (r, p) = review(&mut s, 1);
    confirm(&mut s, 1, &r, &p);
    let wire = physical(&mut s, "sendMessage");
    assert_eq!(wire["chat_id"], CHAT);
    assert_eq!(wire["input_message_content"], card().input());
    assert_eq!(wire["input_message_content"]["contact"]["user_id"], 0);
    assert_eq!(wire["input_message_content"]["contact"]["vcard"], "");
    assert_eq!(wire["options"]["sending_id"], r.token);
    assert_eq!(wire["options"]["paid_message_star_count"], 0);
    for k in ["topic_id", "reply_to", "reply_markup"] {
        assert!(wire[k].is_null());
    }
    assert!(wire["options"]["scheduling_state"].is_null());
    no_contact_side_effects(&s);
    assert!(
        !s.allow_contact_card_dispatch(&wire),
        "physical owner cannot be claimed twice"
    );
    assert!(s.send_busy(CHAT));
    wire_reply(&mut s, &wire, native_pending(&r));
    assert_eq!(sent(&s, &r), 0);
    assert!(s.send_busy(CHAT));
    let mut unrelated = row(SERVER, Value::Null, true);
    unrelated["content"]["contact"]["phone_number"] = json!("12025550124");
    s.consume(
        json!({"@type":"updateMessageSendSucceeded","old_message_id":OLD+8,"message":unrelated}),
    );
    assert_eq!(sent(&s, &r), 0);
    let terminal = json!({"@type":"updateMessageSendSucceeded","old_message_id":OLD,"message":row(SERVER,Value::Null,true)});
    s.consume(terminal.clone());
    s.consume(terminal);
    assert_eq!(sent(&s, &r), 1);
    assert!(!s.contact_cards.busy(CHAT));
    no_contact_side_effects(&s);
}
#[test]
fn reviewed_card_permission_recipient_or_visibility_change_rejects_before_native_dispatch() {
    for mode in ["permission", "recipient", "permit"] {
        let mut s = setup();
        let (r, p) = review(&mut s, 1);
        s.command(Command::ContactCard(C::Confirm {
            chat_id: CHAT,
            generation: 1,
            token: r.token,
            permit: p.clone(),
        }));
        if mode == "permit" {
            let wire = dispatch(&mut s, "getChat");
            p.revoke();
            assert!(!s.allow_contact_card_dispatch(&wire));
        } else {
            let mut fresh = chat();
            if mode == "permission" {
                fresh["permissions"]["can_send_basic_messages"] = json!(false);
            } else {
                fresh["title"] = json!("Another recipient");
            }
            reviewed_request(&mut s, "getChat", fresh);
        }
        assert!(!s.contact_cards.busy(CHAT));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::ContactCard(E::Result {
                outcome: Outcome::Rejected(_),
                ..
            })
        )));
        no_contact_side_effects(&s);
    }
}
#[test]
fn reviewed_card_modified_native_payload_is_never_dispatched() {
    let mut s = setup();
    let (r, p) = review(&mut s, 1);
    confirm(&mut s, 1, &r, &p);
    let mut forged = dispatch(&mut s, "sendMessage");
    forged["input_message_content"]["contact"]["vcard"] = json!("BEGIN:VCARD");
    assert!(!s.allow_contact_card_dispatch(&forged));
    assert!(!s.contact_cards.busy(CHAT));
    no_contact_side_effects(&s);
}
#[test]
fn contact_card_unknown_locks_same_session_and_never_retries_or_accepts_a_late_terminal() {
    let mut s = setup();
    let (r, p) = review(&mut s, 1);
    confirm(&mut s, 1, &r, &p);
    let wire = dispatch(&mut s, "sendMessage");
    assert!(s.allow_contact_card_dispatch(&wire));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(unknown(&s, &r));
    assert!(s.send_busy(CHAT));
    assert!(s.contact_cards.active_work());
    let p2 = Permit::new(CHAT, 2);
    s.command(Command::ContactCard(C::Review {
        chat_id: CHAT,
        generation: 2,
        permit: p2.clone(),
        card: card(),
    }));
    assert!(!p2.active());
    let blocked = point(2);
    s.command(Command::StaticLocation(crate::location::Command::Review(
        blocked.clone(),
    )));
    assert!(!blocked.live());
    assert!(!s.locations.active());
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":OLD,"message":row(SERVER,Value::Null,true)}));
    assert_eq!(sent(&s, &r), 0);
    assert!(s.send_busy(CHAT));
    no_contact_side_effects(&s);
}
#[test]
fn received_contact_card_loaded_plain_preview_and_protection_invalidation() {
    let mut s = setup();
    let mut native = row(SERVER, Value::Null, false);
    native["content"]["contact"]["user_id"] = json!(1234);
    native["content"]["contact"]["vcard"] = json!("BEGIN:VCARD");
    assert_eq!(preview(&native), "Contact card");
    s.consume(json!({"@type":"updateNewMessage","message":native.clone()}));
    let projected = &s.view.rows[&SERVER];
    assert_eq!(projected.text, "Contact card");
    assert_eq!(projected.contact_card.as_ref().unwrap().card(), &card());
    assert!(!format!("{projected:?}").contains("12025550123"));
    for (key, value) in [
        ("can_be_saved", json!(false)),
        ("self_destruct_in", json!(1.0)),
        ("ephemeral_message_id", json!(42)),
        ("paid_message_star_count", json!(5)),
        (
            "topic_id",
            json!({"@type":"messageTopicForum","forum_topic_id":1}),
        ),
        ("is_channel_post", json!(true)),
        ("restriction_info", json!({"@type":"restrictionInfo"})),
    ] {
        let mut invalid = native.clone();
        invalid[key] = value;
        assert!(
            crate::contact_card::Received::from_message(&invalid).is_none(),
            "{key}"
        );
    }
    s.consume(json!({"@type":"updateChatHasProtectedContent","chat_id":CHAT,"has_protected_content":true}));
    assert!(s.view.rows[&SERVER].contact_card.is_none());
    no_contact_side_effects(&s);
}
#[test]
fn private_contact_review_requires_regular_recipient_and_actual_free_native_verdict_twice() {
    let private = json!({"@type":"chat","id":CHAT,"title":"Garden fixture",
        "type":{"@type":"chatTypePrivate","user_id":88},"block_list":null,
        "has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true},"positions":[]});
    let user = json!({"@type":"user","id":88,"type":{"@type":"userTypeRegular"},"first_name":"Fixture","last_name":"Recipient"});
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateUser","user":user}));
    s.consume(json!({"@type":"updateNewChat","chat":private}));
    s.command(Command::OpenChat(CHAT));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    let open = physical(&mut s, "openChat");
    wire_reply(&mut s, &open, json!({"@type":"ok"}));
    history(&mut s, vec![]);
    assert!(s.access.reviewed_basic_target(CHAT).is_some());
    let p = Permit::new(CHAT, 1);
    s.command(Command::ContactCard(C::Review {
        chat_id: CHAT,
        generation: 1,
        permit: p.clone(),
        card: card(),
    }));
    reviewed_request(&mut s, "getChat", private.clone());
    reviewed_request(&mut s, "getUser", user.clone());
    let check = physical(&mut s, "canSendMessageToUser");
    assert_eq!(check["user_id"], 88);
    assert_eq!(check["only_local"], false);
    wire_reply(
        &mut s,
        &check,
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    let token = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ContactCard(E::Ready {
                chat_id: CHAT,
                generation: 1,
                result: Ok(r),
            }) => Some(r.token),
            _ => None,
        })
        .expect("explicit current native free review");
    s.command(Command::ContactCard(C::Confirm {
        chat_id: CHAT,
        generation: 1,
        token,
        permit: p,
    }));
    reviewed_request(&mut s, "getChat", private);
    reviewed_request(&mut s, "getUser", user);
    let check = physical(&mut s, "canSendMessageToUser");
    assert_eq!(check["user_id"], 88);
    assert_eq!(check["only_local"], false);
    // Non-success or unknown native verdict is not permission.
    wire_reply(
        &mut s,
        &check,
        json!({"@type":"error","code":400,"message":"Synthetic refusal"}),
    );
    assert!(!s.contact_cards.busy(CHAT));
    no_contact_side_effects(&s);
}

/// The other reviewed basic payload is a distinct lane, not a replacement
/// request. These integration fixtures use one actor's real physical gate.
fn point(generation: u64) -> crate::location::Review {
    crate::location::Review::new(
        CHAT,
        generation,
        crate::location::Point::parse("12.123456", "-34.5").unwrap(),
    )
    .unwrap()
}
fn review_point(s: &mut State, g: u64) -> crate::location::Review {
    let p = point(g);
    s.command(Command::StaticLocation(crate::location::Command::Review(
        p.clone(),
    )));
    reviewed_request(s, "getChat", chat());
    reviewed_request(s, "getBasicGroup", group());
    assert!(s.events.iter().any(|e|matches!(e,Event::StaticLocation(e) if e.review.same(&p)&&matches!(e.status,crate::location::Status::Ready{..}))));
    p
}
fn confirm_point(s: &mut State, p: &crate::location::Review) {
    s.command(Command::StaticLocation(crate::location::Command::Confirm(
        p.clone(),
    )));
    reviewed_request(s, "getChat", chat());
    reviewed_request(s, "getBasicGroup", group());
}
fn location_row(id: i64, sending: Value) -> Value {
    let mut m = row(id, sending, true);
    m["content"] = json!({"@type":"messageLocation","location":{"@type":"location","latitude":12.123456,"longitude":-34.5,"horizontal_accuracy":0.}});
    m
}
#[test]
fn reviewed_card_keeps_exact_owner_when_location_and_hidden_text_attempt_to_displace_it() {
    let mut s = setup();
    let (r, p) = review(&mut s, 1);
    let blocked = point(1);
    s.command(Command::StaticLocation(crate::location::Command::Review(
        blocked.clone(),
    )));
    assert!(!blocked.live());
    assert!(!s.locations.active());
    assert!(p.active());
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "Hidden ordinary send".into(),
    });
    no_contact_side_effects(&s);
    confirm(&mut s, 1, &r, &p);
    let wire = physical(&mut s, "sendMessage");
    assert_eq!(wire["input_message_content"], card().input());
    wire_reply(&mut s, &wire, native_pending(&r));
    let blocked = point(2);
    s.command(Command::StaticLocation(crate::location::Command::Review(
        blocked.clone(),
    )));
    assert!(!blocked.live());
    assert!(s.contact_cards.busy(CHAT));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":OLD+8,"message":location_row(SERVER,Value::Null)}));
    assert_eq!(sent(&s, &r), 0);
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":OLD,"message":row(SERVER,Value::Null,true)}));
    assert_eq!(sent(&s, &r), 1);
    assert!(!s.send_busy(CHAT));
    let p = review_point(&mut s, 3);
    assert!(p.live());
    assert!(s.locations.busy(CHAT));
}
#[test]
fn location_review_keeps_exact_owner_when_card_or_tampered_cross_kind_approaches_physical_gate() {
    let mut s = setup();
    let p = review_point(&mut s, 1);
    let rejected = Permit::new(CHAT, 1);
    s.command(Command::ContactCard(C::Review {
        chat_id: CHAT,
        generation: 1,
        permit: rejected.clone(),
        card: card(),
    }));
    assert!(!rejected.active());
    assert!(p.live());
    assert!(s.locations.active_review());
    assert!(!s.contact_cards.active_work());
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "Obsolete hidden draft".into(),
    });
    no_contact_side_effects(&s);
    confirm_point(&mut s, &p);
    let mut wire = dispatch(&mut s, "sendMessage");
    wire["input_message_content"] = card().input();
    // Select the actual location owner, not the forged content discriminator.
    assert!(!s.allow_reviewed_basic_dispatch(&wire));
    assert!(!s.locations.active());
    assert!(!p.live());
    assert!(!s.send_busy(CHAT));
    let (r, p) = review(&mut s, 2);
    confirm(&mut s, 2, &r, &p);
    let mut wire = dispatch(&mut s, "sendMessage");
    wire["input_message_content"] = point(3).point().content();
    assert!(!s.allow_reviewed_basic_dispatch(&wire));
    assert!(!s.contact_cards.active_work());
    assert!(!s.send_busy(CHAT));
    no_contact_side_effects(&s);
}
#[test]
fn unresolved_location_delivery_locks_other_basic_lane_without_contradictory_release_or_retry() {
    let mut s = setup();
    let p = review_point(&mut s, 1);
    confirm_point(&mut s, &p);
    let wire = physical(&mut s, "sendMessage");
    assert_eq!(wire["input_message_content"], p.point().content());
    assert!(!s.allow_reviewed_basic_dispatch(&wire));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(s.events.iter().any(|e|matches!(e,Event::StaticLocation(e)if e.review.same(&p)&&matches!(e.status,crate::location::Status::Unknown))));
    assert!(s.send_busy(CHAT));
    let blocked = Permit::new(CHAT, 1);
    s.command(Command::ContactCard(C::Review {
        chat_id: CHAT,
        generation: 1,
        permit: blocked.clone(),
        card: card(),
    }));
    assert!(!blocked.active());
    assert!(!s.contact_cards.active_work());
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":OLD,"message":location_row(SERVER,Value::Null)}));
    assert!(s.locations.active());
    assert!(s.send_busy(CHAT));
    assert!(!s.events.iter().any(|e|matches!(e,Event::StaticLocation(e)if e.review.same(&p)&&matches!(e.status,crate::location::Status::Sent))));
    no_contact_side_effects(&s);
}
