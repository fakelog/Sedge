use super::*;
use crate::bot_keyboard::{Command as C, Event as E, Outcome as O, Permit, Settlement, Target};
use std::time::{Duration, Instant};
const CHAT: i64 = 11;
const OWN: i64 = 900;
const MID: i64 = 8 << 20;

fn bot() -> Value {
    json!({"@type":"user","id":CHAT,"first_name":"Fixture","last_name":"Bot","have_access":true,
        "is_support":false,"paid_message_star_count":0,"type":{"@type":"userTypeBot","has_topics":false}})
}
fn chat() -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Fixture Bot","type":{"@type":"chatTypePrivate","user_id":CHAT},
        "has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true},
        "last_read_inbox_message_id":0,"is_marked_as_unread":false,"unread_count":1})
}
fn message() -> Value {
    json!({"@type":"message","id":MID,"chat_id":CHAT,"sender_id":{"@type":"messageSenderUser","user_id":CHAT},
        "is_outgoing":false,"is_channel_post":false,"date":1798688000,"edit_date":0,
        "topic_id":null,"sending_state":null,"scheduling_state":null,"forward_info":null,
        "self_destruct_type":null,"self_destruct_in":0.0,"auto_delete_in":0.0,"ephemeral_message_id":0,
        "can_be_saved":true,"media_album_id":"0","via_bot_user_id":0,"sender_business_bot_user_id":0,"paid_message_star_count":0,
        "is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,
        "content":{"@type":"messageText","text":{"@type":"formattedText","text":"Choose a color.","entities":[]}},
        "reply_markup":{"@type":"replyMarkupInlineKeyboard","rows":[[
            {"@type":"inlineKeyboardButton","text":"Moss","type":{"@type":"inlineKeyboardButtonTypeCallback","data":"AQIDBA=="}},
            {"@type":"inlineKeyboardButton","text":"Open link","type":{"@type":"inlineKeyboardButtonTypeUrl","url":"https://example.invalid/never"}},
            {"@type":"inlineKeyboardButton","text":"Password","type":{"@type":"inlineKeyboardButtonTypeCallbackWithPassword","data":"AQIDBA=="}}]]}})
}
fn fixture(m: Value, c: Value, b: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateUser","user":b}));
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    s.command(Command::OpenChat(CHAT));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(&mut s, vec![m]);
    s.requests.clear();
    s.events.clear();
    s
}
fn valid() -> State {
    fixture(message(), chat(), bot())
}
fn target(s: &State, row: u16, column: u16) -> Target {
    Target {
        chat_id: CHAT,
        message_id: MID,
        revision: s.view.rows[&MID].bot_keyboard.as_ref().unwrap().revision,
        row,
        column,
    }
}
fn has(s: &State, what: &str) -> bool {
    s.requests.iter().any(|r| r["@type"] == what)
}
fn wire(s: &mut State, what: &str) -> Value {
    std::iter::from_fn(|| s.next_native_request())
        .find(|r| r["@type"] == what)
        .expect(what)
}
fn send_reply(s: &mut State, what: &str, v: Value) {
    let q = wire(s, what);
    wire_reply(s, &q, v);
}
fn review(s: &mut State, t: Target, g: u64) -> Permit {
    let p = Permit::new();
    s.command(Command::BotKeyboard(C::Review {
        target: t,
        generation: g,
        permit: p.clone(),
    }));
    p
}
fn preflight(s: &mut State, m: Value) {
    send_reply(s, "getChat", chat());
    send_reply(s, "getUser", bot());
    send_reply(s, "getMessage", m);
}
fn confirm(s: &mut State, t: Target, g: u64) {
    s.command(Command::BotKeyboard(C::Confirm {
        target: t,
        generation: g,
    }));
}
fn dismiss(s: &mut State, t: Target, g: u64) {
    s.command(Command::BotKeyboard(C::Dismiss {
        target: t,
        generation: g,
    }));
}
fn outcome(s: &State, g: u64) -> Option<O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::BotKeyboard(E::Finished {
            generation,
            outcome,
            ..
        }) if *generation == g => Some(outcome.clone()),
        _ => None,
    })
}

#[test]
fn bot_callback_is_exact_reviewed_then_fresh_checked_single_native_request() {
    let mut s = valid();
    let t = target(&s, 0, 0);
    let k = s.view.rows[&MID].bot_keyboard.as_ref().unwrap();
    assert!(k.rows[0][0].callback);
    assert!(!k.rows[0][1].callback && !k.rows[0][2].callback);
    assert!(!format!("{k:?}").contains("AQIDBA=="));
    confirm(&mut s, t, 1);
    assert!(!has(&s, "getCallbackQueryAnswer"));
    let _lease = review(&mut s, t, 1);
    preflight(&mut s, message());
    assert!(s.events.iter().any(|e|matches!(e,Event::BotKeyboard(E::Review{target,generation:1,bot,label})if *target==t&&bot=="Fixture Bot"&&label=="Moss")));
    assert!(!has(&s, "getCallbackQueryAnswer"));
    confirm(&mut s, t, 1);
    confirm(&mut s, t, 1);
    preflight(&mut s, message());
    let q = wire(&mut s, "getCallbackQueryAnswer");
    assert_eq!(q["chat_id"], CHAT);
    assert_eq!(q["message_id"], MID);
    assert_eq!(
        q["payload"],
        json!({"@type":"callbackQueryPayloadData","data":"AQIDBA=="})
    );
    assert!(!has(&s, "getCallbackQueryAnswer"));
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"callbackQueryAnswer","text":"Bot chose moss.","show_alert":true,"url":"https://example.invalid/never"}),
    );
    assert_eq!(
        outcome(&s, 1),
        Some(O::Answer {
            text: "Bot chose moss.".into(),
            alert: true,
            link_omitted: true
        })
    );
    confirm(&mut s, t, 1);
    assert!(!has(&s, "getCallbackQueryAnswer"));
    dismiss(&mut s, t, 1);
    assert!(!s.bot_action_active());
}
#[test]
fn bot_callback_excludes_unknown_nonprivate_forwarded_ephemeral_and_unsupported() {
    for (field, value) in [
        ("is_outgoing", json!(true)),
        ("via_bot_user_id", json!(17)),
        ("sender_business_bot_user_id", json!(17)),
        ("ephemeral_message_id", json!(1)),
        ("auto_delete_in", json!(1)),
        ("can_be_saved", json!(false)),
        ("forward_info", json!({"@type":"messageForwardInfo"})),
        ("paid_message_star_count", json!(1)),
        ("media_album_id", json!("123")),
        (
            "topic_id",
            json!({"@type":"messageTopicForum","forum_topic_id":5}),
        ),
        ("id", json!(123)),
    ] {
        let mut m = message();
        m[field] = value;
        let mut s = fixture(m, chat(), bot());
        assert!(
            s.view.rows.values().all(|r| r.bot_keyboard.is_none()),
            "{field}"
        );
        let _ = review(
            &mut s,
            Target {
                chat_id: CHAT,
                message_id: MID,
                revision: 1,
                row: 0,
                column: 0,
            },
            1,
        );
        assert!(!has(&s, "getChat") && !has(&s, "getCallbackQueryAnswer"));
    }
    for mut c in [chat(), chat()] {
        c["has_protected_content"] = json!(true);
        let s = fixture(message(), c, bot());
        assert!(s.view.rows[&MID].bot_keyboard.is_none());
    }
    let mut b = bot();
    b["type"]["has_topics"] = json!(true);
    assert!(
        fixture(message(), chat(), b).view.rows[&MID]
            .bot_keyboard
            .is_none()
    );
    let mut s = valid();
    for col in [1, 2] {
        let t = target(&s, 0, col);
        let _ = review(&mut s, t, u64::from(col));
        assert!(!has(&s, "getChat") && !has(&s, "getCallbackQueryAnswer"));
    }
    let mut m = message();
    m["reply_markup"]["rows"][0][0]["type"]["data"] = json!("AB==");
    let s = fixture(m, chat(), bot());
    assert!(!s.view.rows[&MID].bot_keyboard.as_ref().unwrap().rows[0][0].callback);
}
#[test]
fn exact_callback_review_checks_fresh_user_and_button_bytes_twice() {
    for drift in ["bot", "chat", "bytes", "ordinal", "content", "label"] {
        for second in [false, true] {
            let mut s = valid();
            let t = target(&s, 0, 0);
            let _ = review(&mut s, t, 1);
            if second {
                preflight(&mut s, message());
                confirm(&mut s, t, 1);
            }
            let mut c = chat();
            let mut b = bot();
            let mut m = message();
            match drift {
                "bot" => b["type"]["has_topics"] = json!(true),
                "chat" => c["block_list"] = json!({"@type":"blockListMain"}),
                "bytes" => m["reply_markup"]["rows"][0][0]["type"]["data"] = json!("BQ=="),
                "ordinal" => m["reply_markup"]["rows"][0]
                    .as_array_mut()
                    .unwrap()
                    .swap(0, 1),
                "content" => m["content"]["text"]["text"] = json!("Changed context."),
                "label" => m["reply_markup"]["rows"][0][0]["text"] = json!("Other label"),
                _ => unreachable!(),
            }
            send_reply(&mut s, "getChat", c);
            if has(&s, "getUser") {
                send_reply(&mut s, "getUser", b);
            }
            if has(&s, "getMessage") {
                send_reply(&mut s, "getMessage", m);
            }
            assert_eq!(outcome(&s, 1), Some(O::Changed), "{drift} {second}");
            assert!(!has(&s, "getCallbackQueryAnswer"));
        }
    }
}
#[test]
fn callback_queued_vs_physically_handed_off_are_distinct_and_late_replies_do_not_reopen() {
    for change in [
        "permit", "edit", "content", "block", "delete", "auth", "chat",
    ] {
        let mut s = valid();
        let t = target(&s, 0, 0);
        let lease = review(&mut s, t, 1);
        preflight(&mut s, message());
        confirm(&mut s, t, 1);
        preflight(&mut s, message());
        assert!(has(&s, "getCallbackQueryAnswer"));
        match change {
            "permit"=>lease.revoke(),
            "edit"=>{let mut k=message()["reply_markup"].clone();k["rows"][0][0]["type"]["data"]=json!("BQ==");s.consume(json!({"@type":"updateMessageEdited","chat_id":CHAT,"message_id":MID,"edit_date":1,"reply_markup":k}));}
            "content"=>s.consume(json!({"@type":"updateMessageContent","chat_id":CHAT,"message_id":MID,"new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"New context","entities":[]}}})),
            "block"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListMain"}})),
            "delete"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[MID],"is_permanent":true,"from_cache":false})),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "chat"=>s.command(Command::OpenChat(22)),
            _=>unreachable!()
        }
        assert!(
            !std::iter::from_fn(|| s.next_native_request())
                .any(|q| q["@type"] == "getCallbackQueryAnswer"),
            "{change}"
        );
    }
    let mut s = valid();
    let t = target(&s, 0, 0);
    let _ = review(&mut s, t, 1);
    preflight(&mut s, message());
    confirm(&mut s, t, 1);
    preflight(&mut s, message());
    let wire = wire(&mut s, "getCallbackQueryAnswer");
    dismiss(&mut s, t, 1);
    let _ = review(&mut s, t, 2);
    assert_eq!(outcome(&s, 2), Some(O::Changed));
    wire_reply(
        &mut s,
        &wire,
        json!({"@type":"callbackQueryAnswer","text":"Private old answer","show_alert":false,"url":""}),
    );
    assert!(outcome(&s, 1).is_none());
    let _ = review(&mut s, t, 3);
    assert!(has(&s, "getChat"));
}
#[test]
fn callback_unknown_never_reports_success_or_retries_and_locks_exact_message() {
    for raw in [
        json!({"@type":"callbackQueryAnswer","text":"","show_alert":false,"url":""}),
        json!({"@type":"error","code":502,"message":"private raw payload"}),
        json!({"@type":"callbackQueryAnswer","text":"unexpected missing fields"}),
        json!({"@type":"ok"}),
    ] {
        let mut s = valid();
        let t = target(&s, 0, 0);
        let _ = review(&mut s, t, 1);
        preflight(&mut s, message());
        confirm(&mut s, t, 1);
        preflight(&mut s, message());
        send_reply(&mut s, "getCallbackQueryAnswer", raw);
        assert_eq!(outcome(&s, 1), Some(O::Unverified));
        dismiss(&mut s, t, 1);
        let new = target(&s, 0, 0);
        assert!(
            !s.view.rows[&MID]
                .bot_keyboard
                .as_ref()
                .unwrap()
                .button(new)
                .unwrap()
                .callback
        );
        let _ = review(&mut s, new, 2);
        assert!(!has(&s, "getChat") && !has(&s, "getCallbackQueryAnswer"));
    }
    let mut s = valid();
    let t = target(&s, 0, 0);
    let _ = review(&mut s, t, 1);
    preflight(&mut s, message());
    confirm(&mut s, t, 1);
    preflight(&mut s, message());
    let q = wire(&mut s, "getCallbackQueryAnswer");
    s.tick_bot_action(Instant::now() + Duration::from_secs(60));
    assert_eq!(outcome(&s, 1), Some(O::Unverified));
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"callbackQueryAnswer","text":"Late","show_alert":false,"url":""}),
    );
    assert_eq!(outcome(&s, 1), Some(O::Unverified));
}
#[test]
fn bot_edit_reprojects_exact_native_labels_without_erasing_wire_owner() {
    let mut s = valid();
    let t = target(&s, 0, 0);
    let _ = review(&mut s, t, 1);
    preflight(&mut s, message());
    confirm(&mut s, t, 1);
    preflight(&mut s, message());
    let wire = wire(&mut s, "getCallbackQueryAnswer");
    let mut k = message()["reply_markup"].clone();
    k["rows"][0][0]["text"] = json!("Updated choice");
    k["rows"][0][0]["type"]["data"] = json!("BQ==");
    s.consume(json!({"@type":"updateMessageEdited","chat_id":CHAT,"message_id":MID,"edit_date":1798688001,"reply_markup":k}));
    let new = target(&s, 0, 0);
    assert_ne!(t.revision, new.revision);
    assert_eq!(
        s.view.rows[&MID]
            .bot_keyboard
            .as_ref()
            .unwrap()
            .button(new)
            .unwrap()
            .label,
        "Updated choice"
    );
    wire_reply(
        &mut s,
        &wire,
        json!({"@type":"callbackQueryAnswer","text":"Bot response","show_alert":false,"url":""}),
    );
    assert_eq!(
        outcome(&s, 1),
        Some(O::Answer {
            text: "Bot response".into(),
            alert: false,
            link_omitted: false
        })
    );
}

#[test]
fn sticker_owner_and_callback_review_are_mutually_exclusive_without_withdrawing_each_other() {
    use crate::sticker_picker::{Command as S, Permit as StickerPermit};
    let mut s = valid();
    let t = target(&s, 0, 0);
    let sticker = StickerPermit::new(CHAT, 1);
    s.command(Command::StickerPicker(S::Open {
        chat_id: CHAT,
        generation: 1,
        permit: sticker.clone(),
    }));
    assert!(s.stickers.active() && sticker.is_allowed());
    assert!(has(&s, "getInstalledStickerSets"));
    let _ = review(&mut s, t, 1);
    assert_eq!(outcome(&s, 1), Some(O::Changed));
    assert!(s.stickers.active() && sticker.is_allowed() && has(&s, "getInstalledStickerSets"));
    assert!(!has(&s, "getChat") && !has(&s, "getCallbackQueryAnswer"));
    s.command(Command::StickerPicker(S::Close {
        chat_id: CHAT,
        generation: 1,
    }));
    let _ = review(&mut s, t, 2);
    assert!(s.bot_action_active());
    preflight(&mut s, message());
    let competing = StickerPermit::new(CHAT, 2);
    s.command(Command::StickerPicker(S::Open {
        chat_id: CHAT,
        generation: 2,
        permit: competing.clone(),
    }));
    assert!(!competing.is_allowed() && !s.stickers.active());
    assert!(s.bot_action_active() && !has(&s, "getInstalledStickerSets"));
    confirm(&mut s, t, 2);
    preflight(&mut s, message());
    let q = wire(&mut s, "getCallbackQueryAnswer");
    assert_eq!(q["payload"]["data"], "AQIDBA==");
}

#[test]
fn callback_requires_the_actual_open_ack_and_unchanged_fresh_bot_username() {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateUser","user":bot()}));
    s.consume(json!({"@type":"updateNewChat","chat":chat()}));
    s.command(Command::OpenChat(CHAT));
    history(&mut s, vec![message()]);
    assert!(s.view.rows[&MID].bot_keyboard.is_none());
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let t = target(&s, 0, 0);
    s.requests.clear();
    s.events.clear();
    let _ = review(&mut s, t, 1);
    let mut named = bot();
    named["usernames"] = json!({"@type":"usernames","active_usernames":["fixture_bot"],"disabled_usernames":[],"editable_username":"fixture_bot"});
    send_reply(&mut s, "getChat", chat());
    send_reply(&mut s, "getUser", named.clone());
    send_reply(&mut s, "getMessage", message());
    assert!(s.events.iter().any(
        |e| matches!(e,Event::BotKeyboard(E::Review{bot,..}) if bot=="Fixture Bot (@fixture_bot)")
    ));
    confirm(&mut s, t, 1);
    send_reply(&mut s, "getChat", chat());
    named["usernames"]["active_usernames"] = json!(["different_bot"]);
    send_reply(&mut s, "getUser", named);
    assert_eq!(outcome(&s, 1), Some(O::Changed));
    assert!(!has(&s, "getMessage") && !has(&s, "getCallbackQueryAnswer"));
}

#[test]
fn profile_switch_blocks_hidden_bot_wire_and_unverified_until_exact_settlement() {
    let mut s = valid();
    let t = target(&s, 0, 0);
    let _lease = review(&mut s, t, 1);
    preflight(&mut s, message());
    confirm(&mut s, t, 1);
    preflight(&mut s, message());
    let q = wire(&mut s, "getCallbackQueryAnswer");
    dismiss(&mut s, t, 1);
    assert!(!s.bot_action_active());
    // Isolate the retained physical owner from unrelated presentation reads.
    let pending = std::mem::take(&mut s.pending);
    s.requests.clear();
    assert!(!s.profile_switch_ready());
    assert!(!s.approve_profile_switch(1));
    s.pending = pending;
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"callbackQueryAnswer","text":"Hidden profile A response","show_alert":true,"url":"https://example.invalid/never"}),
    );
    assert!(
        outcome(&s, 1).is_none(),
        "hidden reply content must not be emitted"
    );
    assert!(s.events.iter().any(|e|matches!(e,Event::BotKeyboard(E::Settled{target,generation:1,settlement:Settlement::Answered})if *target==t)));
    s.pending.clear();
    s.requests.clear();
    assert!(s.profile_switch_ready());
    assert!(s.approve_profile_switch(2));
    for raw in [
        json!({"@type":"error","code":502,"message":"opaque native error"}),
        json!({"@type":"callbackQueryAnswer","text":"","show_alert":false,"url":""}),
    ] {
        let mut s = valid();
        let t = target(&s, 0, 0);
        let _lease = review(&mut s, t, 1);
        preflight(&mut s, message());
        confirm(&mut s, t, 1);
        preflight(&mut s, message());
        let q = wire(&mut s, "getCallbackQueryAnswer");
        dismiss(&mut s, t, 1);
        wire_reply(&mut s, &q, raw);
        assert!(outcome(&s, 1).is_none());
        assert!(s.events.iter().any(|e|matches!(e,Event::BotKeyboard(E::Settled{target,generation:1,settlement:Settlement::Unverified})if *target==t)));
        s.pending.clear();
        s.requests.clear();
        assert!(!s.profile_switch_ready());
        assert!(!s.approve_profile_switch(1));
        assert!(!has(&s, "getCallbackQueryAnswer"));
    }
}
