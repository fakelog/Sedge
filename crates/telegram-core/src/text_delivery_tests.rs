use super::*;
use crate::{
    ScheduledList, ScheduledStatus, ScheduledWhen, TextDeliveryLimits, TextDeliveryMode as M,
    TextDeliveryOutcome as O,
};

const CHAT: i64 = 42;
const NOW: i64 = 1_800_000_000;
const TEXT: &str = "Hello 🍎";
fn chat(id: i64, target: Value, write: bool) -> Value {
    json!({"@type":"chat","id":id,"title":"Delivery target","type":target,"block_list":null,
        "has_protected_content":false,"permissions":{"@type":"chatPermissions",
        "can_send_basic_messages":write,"can_send_documents":true,"can_send_photos":true,"can_send_polls":true}})
}
fn basic_chat(write: bool) -> Value {
    chat(
        CHAT,
        json!({"@type":"chatTypeBasicGroup","basic_group_id":7}),
        write,
    )
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}})
}
fn setup() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":basic_chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.command(Command::OpenChat(CHAT));
    assert_eq!(s.access.can_send_with_options(CHAT), Some(true));
    s
}
fn count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == typ).count()
}
fn time(t: i64) -> Value {
    json!({"@type":"optionValueInteger","value":t.to_string()})
}
fn clock(s: &mut State, t: i64) {
    reply(s, "getOption", time(t))
}
fn grant(s: &mut State, generation: u64, now: i64) -> TextDeliveryLimits {
    s.command(Command::RequestTextDelivery {
        chat_id: CHAT,
        generation,
    });
    let q = s
        .requests
        .iter()
        .find(|q| q["@type"] == "getOption")
        .unwrap();
    assert_eq!(q["name"], "unix_time");
    clock(s, now);
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::TextDeliveryReady {
                chat_id: CHAT,
                generation: g,
                result: Ok(l),
            } if *g == generation => Some(l.clone()),
            _ => None,
        })
        .expect("native reviewed delivery grant")
}
fn confirm(s: &mut State, generation: u64, l: &TextDeliveryLimits, m: M) {
    s.command(Command::SendTextWithOptions {
        chat_id: CHAT,
        generation,
        token: l.token,
        text: TEXT.into(),
        spans: vec![crate::TextSpan {
            range: 0..5,
            kind: crate::TextKind::Bold,
        }],
        mode: m,
    })
}
fn checked(s: &mut State, generation: u64, l: &TextDeliveryLimits, m: M) {
    confirm(s, generation, l, m);
    assert!(s.send_busy(CHAT));
    reply(s, "getChat", basic_chat(true));
    reply(s, "getBasicGroup", group());
    if matches!(m, M::Scheduled { .. }) {
        clock(s, NOW + 1);
    }
}
fn result<'a>(s: &'a State, generation: u64, l: &TextDeliveryLimits) -> Option<&'a O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::TextDeliveryResult {
            chat_id: CHAT,
            generation: g,
            token,
            outcome,
        } if *g == generation && *token == l.token => Some(outcome),
        _ => None,
    })
}
fn native(id: i64, l: &TextDeliveryLimits, m: M, pending: bool) -> Value {
    let mut v = raw(CHAT, id, TEXT);
    v["is_outgoing"] = json!(true);
    v["topic_id"] = Value::Null;
    v["content"]["text"]["entities"] =
        json!([{"@type":"textEntity","offset":0,"length":5,"type":{"@type":"textEntityTypeBold"}}]);
    v["scheduling_state"] = match m {
        M::Scheduled { send_date, .. } => {
            json!({"@type":"messageSchedulingStateSendAtDate","send_date":send_date,"repeat_period":0})
        }
        _ => Value::Null,
    };
    v["sending_state"] = if pending {
        json!({"@type":"messageSendingStatePending","sending_id":l.token})
    } else {
        Value::Null
    };
    v
}
fn success(s: &mut State, old: i64, new: i64, l: &TextDeliveryLimits, m: M) {
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":native(new,l,m,false)}));
}
fn native_sent(s: &mut State, l: &TextDeliveryLimits, m: M, old: i64) {
    reply(s, "sendMessage", native(old, l, m, true));
}
fn schedule() -> M {
    M::Scheduled {
        send_date: NOW + 600,
        silent: true,
    }
}

#[test]
fn regular_and_silent_text_use_exact_native_options_and_own_terminal_without_generic_draft_event() {
    for m in [M::Regular, M::Silent] {
        let mut s = setup();
        let l = grant(&mut s, 1, NOW);
        checked(&mut s, 1, &l, m);
        let req = s
            .requests
            .iter()
            .find(|q| q["@type"] == "sendMessage")
            .unwrap();
        assert_eq!(req["chat_id"], CHAT);
        assert!(req["topic_id"].is_null() && req["reply_to"].is_null());
        let options = &req["options"];
        assert_eq!(options["disable_notification"], m == M::Silent);
        assert!(options["scheduling_state"].is_null());
        assert_eq!(options["paid_message_star_count"], 0);
        assert_eq!(options["allow_paid_broadcast"], false);
        assert_eq!(options["only_preview"], false);
        assert_eq!(options["sending_id"], l.token);
        assert_eq!(
            req["input_message_content"]["text"]["entities"],
            json!([{"@type":"textEntity","offset":0,"length":5,"type":{"@type":"textEntityTypeBold"}}])
        );
        assert_eq!(req["input_message_content"]["clear_draft"], false);
        assert!(result(&s, 1, &l).is_none());
        native_sent(&mut s, &l, m, 81);
        assert!(result(&s, 1, &l).is_none() && s.send_busy(CHAT));
        success(&mut s, 82, 1082, &l, m);
        assert!(result(&s, 1, &l).is_none());
        success(&mut s, 81, 1081, &l, m);
        assert_eq!(result(&s, 1, &l), Some(&O::Sent));
        assert!(!s.send_busy(CHAT));
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::Sent { chat_id: CHAT } | Event::SendFailed { chat_id: CHAT, .. }
        )));
    }
}

#[test]
fn schedule_uses_absolute_native_date_and_ack_is_not_ordinary_delivery() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    assert_eq!(l.native_unix_time, NOW);
    assert!(l.earliest_send_at >= NOW + 120);
    assert_eq!(l.latest_send_at, NOW + 367 * 86400);
    let m = schedule();
    checked(&mut s, 1, &l, m);
    let q = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap();
    assert_eq!(
        q["options"]["scheduling_state"],
        json!({"@type":"messageSchedulingStateSendAtDate","send_date":NOW+600,"repeat_period":0})
    );
    assert_eq!(q["options"]["disable_notification"], true);
    let req = dispatch(&mut s, "sendMessage");
    s.consume(json!({"@type":"updateNewMessage","message":native(501,&l,m,true)}));
    assert!(s.view.rows.is_empty());
    wire_reply(&mut s, &req, native(501, &l, m, true));
    assert!(result(&s, 1, &l).is_none());
    success(&mut s, 501, 1501, &l, m);
    assert_eq!(
        result(&s, 1, &l),
        Some(&O::Scheduled {
            message_id: 1501,
            send_date: NOW + 600
        })
    );
    assert!(s.view.rows.is_empty());
    // Eventual actual ordinary delivery is a native timeline event, not
    // another completion/clear of the original scheduled draft.
    success(&mut s, 1501, 2501, &l, M::Regular);
    assert!(s.view.rows.contains_key(&2501));
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(e, Event::TextDeliveryResult { .. }))
            .count(),
        1
    );
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::Sent { chat_id: CHAT } | Event::SendFailed { chat_id: CHAT, .. }
    )));
}

#[test]
fn no_guessed_clock_or_date_outside_native_range_and_near_deadline_never_sends() {
    let mut s = setup();
    s.command(Command::RequestTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    reply(&mut s, "getOption", json!({"@type":"optionValueEmpty"}));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    let l = grant(&mut s, 2, NOW);
    confirm(
        &mut s,
        2,
        &l,
        M::Scheduled {
            send_date: NOW + 5,
            silent: false,
        },
    );
    assert!(matches!(result(&s, 2, &l), Some(O::Rejected(_))));
    assert_eq!(count(&s, "sendMessage"), 0);
    let l = grant(&mut s, 3, NOW);
    confirm(
        &mut s,
        3,
        &l,
        M::Scheduled {
            send_date: l.latest_send_at + 1,
            silent: false,
        },
    );
    assert!(matches!(result(&s, 3, &l), Some(O::Rejected(_))));
    let l = grant(&mut s, 4, NOW);
    confirm(&mut s, 4, &l, schedule());
    reply(&mut s, "getChat", basic_chat(true));
    reply(&mut s, "getBasicGroup", group());
    // TDLib specifically converts within ten seconds to immediate.
    clock(&mut s, NOW + 595);
    assert!(matches!(result(&s, 4, &l), Some(O::Rejected(_))));
    assert_eq!(count(&s, "sendMessage"), 0);
    let l = grant(&mut s, 5, i32::MAX as i64 - 10000);
    assert_eq!(l.latest_send_at, i32::MAX as i64);
}

#[test]
fn actual_clock_update_and_dispatch_boundary_remove_exact_unsent_schedule() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap()
        .clone();
    s.consume(json!({"@type":"updateOption","name":"unix_time","value":time(NOW+590)}));
    s.validate_queued_text_deliveries();
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(!s.send_busy(CHAT));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    wire_reply(&mut s, &req, native(501, &l, schedule(), true));
    success(&mut s, 501, 1501, &l, schedule());
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert!(s.view.rows.is_empty());
}

#[test]
fn native_immediate_conversion_or_wrong_scheduled_date_is_unverified_not_scheduled() {
    for wrong in [
        M::Regular,
        M::Scheduled {
            send_date: NOW + 601,
            silent: true,
        },
    ] {
        let mut s = setup();
        let l = grant(&mut s, 1, NOW);
        checked(&mut s, 1, &l, schedule());
        native_sent(&mut s, &l, wrong, 501);
        assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
        assert!(s.send_busy(CHAT));
        success(&mut s, 501, 1501, &l, wrong);
        assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
        assert!(s.send_busy(CHAT));
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::Sent { .. }
                | Event::TextDeliveryResult {
                    outcome: O::Scheduled { .. },
                    ..
                }
        )));
    }
}

#[test]
fn early_native_terminal_needs_physical_dispatch_and_correct_old_id() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, M::Silent);
    success(&mut s, 55, 1055, &l, M::Silent); // before transport drain: unrelated
    let req = dispatch(&mut s, "sendMessage");
    success(&mut s, 56, 1056, &l, M::Silent);
    wire_reply(&mut s, &req, native(55, &l, M::Silent, true));
    assert!(result(&s, 1, &l).is_none() && s.send_busy(CHAT));
    success(&mut s, 55, 1055, &l, M::Silent);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    let req = dispatch(&mut s, "sendMessage");
    success(&mut s, 55, 1055, &l, schedule());
    // Different native terminal for same old ID conflicts with first.
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":55,"message":native(55,&l,schedule(),false),"error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    wire_reply(&mut s, &req, native(55, &l, schedule(), true));
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    success(&mut s, 55, 1055, &l, schedule());
    assert_eq!(
        result(&s, 1, &l),
        Some(&O::Scheduled {
            message_id: 1055,
            send_date: NOW + 600
        })
    );
}

#[test]
fn explicit_scheduled_list_is_scoped_actual_masked_and_independent_of_draft_or_busy() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule()); // list remains accessible while queued
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getChatScheduledMessages"), 1);
    let mut a = native(100, &l, schedule(), false);
    a["content"]["text"] = json!({"@type":"formattedText","text":"Secret clue","entities":[{"@type":"textEntity","offset":0,"length":6,"type":{"@type":"textEntityTypeSpoiler"}}]});
    let mut b = native(101, &l, schedule(), true);
    b["scheduling_state"] = json!({"@type":"messageSchedulingStateSendWhenOnline"});
    let mut c = native(102, &l, schedule(), false);
    c["scheduling_state"] =
        json!({"@type":"messageSchedulingStateSendWhenVideoProcessed","send_date":0});
    c["sending_state"] = json!({"@type":"messageSendingStateFailed","error":{"@type":"error","code":400,"message":"failed"}});
    let mut d = native(103, &l, schedule(), false);
    d["scheduling_state"]["repeat_period"] = json!(86400);
    reply(
        &mut s,
        "getChatScheduledMessages",
        json!({"@type":"messages","total_count":4,"messages":[a.clone(),b,c,d]}),
    );
    let list = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ScheduledMessages {
                chat_id: CHAT,
                generation: 1,
                result: Ok(list),
            } => Some(list),
            _ => None,
        })
        .unwrap();
    assert_eq!(list.messages.len(), 4);
    assert!(!list.truncated);
    assert_eq!(list.messages[0].preview, "[Spoiler] clue");
    assert_eq!(list.messages[0].status, ScheduledStatus::Scheduled);
    assert_eq!(list.messages[1].when, ScheduledWhen::WhenOnline);
    assert_eq!(list.messages[1].status, ScheduledStatus::Pending);
    assert_eq!(list.messages[2].status, ScheduledStatus::Failed);
    assert_eq!(
        list.messages[2].when,
        ScheduledWhen::VideoProcessing { send_date: 0 }
    );
    assert_eq!(
        list.messages[3].when,
        ScheduledWhen::AtDate {
            send_date: NOW + 600,
            repeat_period: 86400
        }
    );
    assert!(s.view.rows.is_empty() && s.send_busy(CHAT));
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 2,
    });
    let stale = dispatch(&mut s, "getChatScheduledMessages");
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 3,
    });
    wire_reply(
        &mut s,
        &stale,
        json!({"@type":"messages","messages":[a.clone()]}),
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::ScheduledMessages { generation: 2, .. }))
    );
    a["chat_id"] = json!(99);
    reply(
        &mut s,
        "getChatScheduledMessages",
        json!({"@type":"messages","messages":[a]}),
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledMessages {
            generation: 3,
            result: Err(_),
            ..
        }
    )));
}

#[test]
fn queued_delivery_scope_rights_auth_or_cancel_removes_write_and_late_extra_cannot_settle() {
    for change in [
        "scope", "settings", "rights", "block", "signout", "auth", "shutdown", "cancel", "closed",
    ] {
        let mut s = setup();
        let l = grant(&mut s, 1, NOW);
        checked(&mut s, 1, &l, M::Silent);
        let req = s
            .requests
            .iter()
            .find(|r| r["@type"] == "sendMessage")
            .unwrap()
            .clone();
        s.command(Command::CancelTextDelivery {
            chat_id: CHAT,
            generation: 2,
        });
        assert_eq!(count(&s, "sendMessage"), 1);
        match change{
            "scope"=>s.command(Command::OpenChat(99)),
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "rights"=>s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{"can_send_basic_messages":false}})),
            "block"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListMain"}})),
            "signout"=>s.command(Command::SignOut),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "shutdown"=>s.interrupt_sign_out(),
            "cancel"=>s.command(Command::CancelTextDelivery{chat_id:CHAT,generation:1}),
            "closed"=>authorize(&mut s,"authorizationStateClosed"),
            _=>unreachable!(),
        }
        assert_eq!(count(&s, "sendMessage"), 0, "{change}");
        assert!(!s.send_busy(CHAT), "{change}");
        assert!(
            matches!(result(&s, 1, &l), Some(O::Rejected(_))),
            "{change}"
        );
        wire_reply(&mut s, &req, native(55, &l, M::Silent, true));
        success(&mut s, 55, 1055, &l, M::Silent);
        assert!(
            matches!(result(&s, 1, &l), Some(O::Rejected(_))),
            "{change}"
        );
    }
}

#[test]
fn physically_dispatched_delivery_keeps_original_owner_across_scope_and_native_failure() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    let req = dispatch(&mut s, "sendMessage");
    s.command(Command::OpenChat(99));
    s.command(Command::CancelTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    s.consume(json!({"@type":"updateOption","name":"unix_time","value":time(NOW+1000)}));
    assert!(s.send_busy(CHAT) && result(&s, 1, &l).is_none());
    wire_reply(&mut s, &req, native(55, &l, schedule(), true));
    success(&mut s, 55, 1055, &l, schedule());
    assert_eq!(
        result(&s, 1, &l),
        Some(&O::Scheduled {
            message_id: 1055,
            send_date: NOW + 600
        })
    );
    assert!(!s.send_busy(CHAT));
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, M::Silent);
    native_sent(&mut s, &l, M::Silent, 77);
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":77,"message":native(77,&l,M::Silent,false),"error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert!(!s.send_busy(CHAT));
}

#[test]
fn unknown_paid_forum_direct_secret_private_topics_and_stale_free_verdict_are_not_advanced_targets()
{
    let superchat = chat(
        CHAT,
        json!({"@type":"chatTypeSupergroup","supergroup_id":7,"is_channel":false}),
        true,
    );
    for (forum, direct, paid) in [
        (true, false, Some(0)),
        (false, true, Some(0)),
        (false, false, Some(3)),
        (false, false, None),
    ] {
        let mut s = ready();
        s.consume(json!({"@type":"updateNewChat","chat":superchat.clone()}));
        let mut g = json!({"@type":"supergroup","id":7,"is_forum":forum,"is_direct_messages_group":direct,
            "is_channel":false,"is_broadcast_group":false,"status":{"@type":"chatMemberStatusMember"}});
        if let Some(p) = paid {
            g["paid_message_star_count"] = json!(p);
        }
        s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
        s.command(Command::OpenChat(CHAT));
        assert_ne!(s.access.can_send_with_options(CHAT), Some(true));
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation: 1,
        });
        assert_eq!(count(&s, "getOption"), 0);
    }
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":chat(CHAT,json!({"@type":"chatTypeSecret","secret_chat_id":7,"user_id":8}),true)}));
    s.command(Command::OpenChat(CHAT));
    assert_ne!(s.access.can_send_with_options(CHAT), Some(true));
    let private = chat(CHAT, json!({"@type":"chatTypePrivate","user_id":88}), true);
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":private.clone()}));
    s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":88,"type":{"@type":"userTypeBot","has_topics":true}}}));
    s.command(Command::OpenChat(CHAT));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert_ne!(s.access.can_send_with_options(CHAT), Some(true));
    let user = json!({"@type":"user","id":88,"type":{"@type":"userTypeRegular"}});
    s.consume(json!({"@type":"updateUser","user":user.clone()}));
    let l = grant(&mut s, 1, NOW);
    confirm(&mut s, 1, &l, M::Silent);
    reply(&mut s, "getChat", private);
    reply(&mut s, "getUser", user);
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultUserHasPaidMessages"}),
    );
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert_eq!(count(&s, "sendMessage"), 0);
    assert_ne!(s.access.can_send_with_options(CHAT), Some(true));
}

#[test]
fn same_chat_reservation_blocks_other_text_or_poll_and_stale_grant_cannot_submit() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    confirm(&mut s, 1, &l, M::Silent);
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "unrelated draft".into(),
    });
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "sendMessage"), 0);
    assert_eq!(count(&s, "getOption"), 0);
    s.command(Command::CancelTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    assert!(!s.send_busy(CHAT));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    reply(&mut s, "getChat", basic_chat(true));
    assert_eq!(count(&s, "sendMessage"), 0);
    let l2 = grant(&mut s, 2, NOW);
    confirm(&mut s, 1, &l, M::Silent);
    assert_eq!(count(&s, "getChat"), 0);
    confirm(&mut s, 2, &l2, M::Silent);
    assert_eq!(count(&s, "getChat"), 1);
}

#[test]
fn monotonic_elapsed_time_at_transport_boundary_revokes_stale_schedule_without_clock_update() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    assert_eq!(count(&s, "sendMessage"), 1);
    // Native clock sample remains the same, but an overloaded transport
    // could delay sending this request until the safe margin has elapsed.
    s.age_delivery_clock_for_test(550);
    s.validate_queued_text_deliveries();
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert!(!s.send_busy(CHAT));
}

#[test]
fn dispatched_schedule_and_scoped_topic_text_preserve_same_chat_reservation_across_scope_switch() {
    use crate::forum::{
        ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as T,
    };
    let mut s = ready();
    let target = chat(
        TEST_FORUM_CHAT,
        json!({"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false}),
        true,
    );
    s.consume(json!({"@type":"updateNewChat","chat":target.clone()}));
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(false)}));
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    s.command(Command::RequestTextDelivery {
        chat_id: TEST_FORUM_CHAT,
        generation: 1,
    });
    clock(&mut s, NOW);
    let limits = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::TextDeliveryReady {
                chat_id,
                generation: 1,
                result: Ok(l),
            } if *chat_id == TEST_FORUM_CHAT => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    s.command(Command::SendTextWithOptions {
        chat_id: TEST_FORUM_CHAT,
        generation: 1,
        token: limits.token,
        text: TEXT.into(),
        spans: vec![],
        mode: schedule(),
    });
    reply(&mut s, "getChat", target.clone());
    reply(&mut s, "getSupergroup", forum_group(false));
    clock(&mut s, NOW + 1);
    let req = dispatch(&mut s, "sendMessage");
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(true)}));
    begin_forum(&mut s, 1, "");
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 1)],
            0,
            0,
            0,
        ),
    );
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 1), 2);
    assert!(s.send_busy(TEST_FORUM_CHAT));
    let send_topic = |operation| {
        Command::Forum(F::SendText {
            key: K::forum(TEST_FORUM_CHAT, 1),
            generation: 2,
            operation,
            draft_revision: 1,
            text: "Topic text".into(),
        })
    };
    s.command(send_topic(1));
    assert_eq!(count(&s, "getChat"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Forum(E::SendResult {
            operation: 1,
            outcome: T::Failed(_),
            ..
        })
    )));
    let mut pending = native(501, &limits, schedule(), true);
    pending["chat_id"] = json!(TEST_FORUM_CHAT);
    wire_reply(&mut s, &req, pending.clone());
    pending["id"] = json!(1501);
    pending["sending_state"] = Value::Null;
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":pending}));
    assert!(s.events.iter().any(|e|matches!(e,Event::TextDeliveryResult{chat_id,generation:1,outcome:O::Scheduled{message_id:1501,..},..}if *chat_id==TEST_FORUM_CHAT)));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    s.command(send_topic(2));
    reply(&mut s, "getChat", target.clone());
    reply(&mut s, "getSupergroup", forum_group(true));
    reply(
        &mut s,
        "getForumTopic",
        topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 1),
    );
    let topic_request = dispatch(&mut s, "sendMessage");
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(false)}));
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    s.command(Command::RequestTextDelivery {
        chat_id: TEST_FORUM_CHAT,
        generation: 2,
    });
    assert_eq!(count(&s, "getOption"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            generation: 2,
            result: Err(_),
            ..
        }
    )));
    let mut topic_message = topic_message(TEST_FORUM_CHAT, Some(1), 777, "Topic text");
    topic_message["is_outgoing"] = json!(true);
    topic_message["sending_state"] = json!({"@type":"messageSendingStatePending"});
    wire_reply(&mut s, &topic_request, topic_message.clone());
    topic_message["id"] = json!(1777);
    topic_message["sending_state"] = Value::Null;
    s.consume(
        json!({"@type":"updateMessageSendSucceeded","old_message_id":777,"message":topic_message}),
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Forum(E::SendResult {
            operation: 2,
            outcome: T::Delivered { message_id: 1777 },
            ..
        })
    )));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
}

#[test]
fn direct_native_scheduled_server_message_ack_is_valid_but_local_null_state_is_not() {
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    // Pinned MessageId layout: (date-2^30)<<21 | server_id<<3 | 100.
    let server_id = ((NOW + 600 - (1i64 << 30)) << 21) | (13 << 3) | 4;
    reply(
        &mut s,
        "sendMessage",
        native(server_id, &l, schedule(), false),
    );
    assert_eq!(
        result(&s, 1, &l),
        Some(&O::Scheduled {
            message_id: server_id,
            send_date: NOW + 600
        })
    );
    assert!(!s.send_busy(CHAT) && s.view.rows.is_empty());
    let mut s = setup();
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    reply(
        &mut s,
        "sendMessage",
        native(server_id | 1, &l, schedule(), false),
    );
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
}

#[test]
fn physical_dispatch_preserves_later_schedule_until_exact_native_clock_and_typing_checks() {
    use crate::typing::Permit;
    use std::time::{Duration, Instant};
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let now = Instant::now();
    let permit = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 1, &permit, now);
    assert_eq!(typing_requests(&s).len(), 1);
    let queued_typing = typing_requests(&s)[0].clone();
    let l = grant(&mut s, 1, NOW);
    assert!(!permit.is_allowed() && typing_requests(&s).is_empty());
    assert!(!s.allow_native_typing_dispatch(&queued_typing, now));
    let blocked = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 2, &blocked, now + Duration::from_secs(4));
    assert!(!blocked.is_allowed() && typing_requests(&s).is_empty());
    checked(&mut s, 1, &l, schedule());
    assert_eq!(count(&s, "sendMessage"), 1);
    // A prior ordinary read leaves this later message in the actual queue.
    // The next dispatch—not merely the beginning of a batch—rechecks time.
    let earlier = s.next_native_request().expect("earlier native read");
    assert_ne!(earlier["@type"], "sendMessage");
    assert_eq!(count(&s, "sendMessage"), 1);
    let blocked = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 3, &blocked, now + Duration::from_secs(5));
    assert!(!blocked.is_allowed());
    s.age_delivery_clock_for_test(550);
    while let Some(next) = s.next_native_request() {
        assert_ne!(next["@type"], "sendMessage");
        assert!(!positive_typing(&next));
    }
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert!(!s.send_busy(CHAT));
    assert!(typing_requests(&s).is_empty());
    typing_pulse(
        &mut s,
        1,
        CHAT,
        4,
        &Permit::new(),
        now + Duration::from_secs(6),
    );
    let native = dispatch_typing(&mut s, now + Duration::from_secs(6));
    assert_eq!(native.len(), 1);
    assert!(positive_typing(&native[0]) && native[0]["chat_id"] == CHAT);
}

#[test]
fn actual_typing_cancel_and_uncertain_scheduled_owner_remain_separate() {
    use crate::typing::Permit;
    use std::time::{Duration, Instant};
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let now = Instant::now();
    let permit = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 1, &permit, now);
    assert_eq!(dispatch_typing(&mut s, now).len(), 1);
    let l = grant(&mut s, 1, NOW);
    assert!(!permit.is_allowed());
    let cancel = dispatch_typing(&mut s, now);
    assert_eq!(cancel.len(), 1);
    assert!(cancel[0]["action"].is_null() && cancel[0]["chat_id"] == CHAT);
    checked(&mut s, 1, &l, schedule());
    let request = loop {
        let q = s.next_native_request().expect("exact queued reviewed send");
        if q["@type"] == "sendMessage" {
            break q;
        }
    };
    // An unexpected immediate message is not proof of a scheduled send.
    wire_reply(&mut s, &request, native(1048576, &l, M::Regular, false));
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    let denied = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 2, &denied, now + Duration::from_secs(5));
    assert!(!denied.is_allowed() && typing_requests(&s).is_empty());
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getChatScheduledMessages"), 1);
    reply(
        &mut s,
        "getChatScheduledMessages",
        json!({"@type":"messages","messages":[]}),
    );
    assert!(s.send_busy(CHAT));
    let denied = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 3, &denied, now + Duration::from_secs(6));
    assert!(!denied.is_allowed() && typing_requests(&s).is_empty());
}

#[test]
fn fresh_advanced_review_and_list_cannot_start_under_settings_and_quiz_reservation() {
    let mut s = setup();
    s.command(Command::Settings(
        crate::settings::SettingsCommand::Browse { generation: 1 },
    ));
    s.command(Command::RequestTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getOption"), 0);
    assert_eq!(count(&s, "getChatScheduledMessages"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            chat_id: CHAT,
            generation: 1,
            result: Err(_)
        }
    )));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledMessages {
            chat_id: CHAT,
            generation: 1,
            result: Err(_)
        }
    )));
    s.command(Command::Settings(
        crate::settings::SettingsCommand::Dismiss { generation: 1 },
    ));
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    reply(&mut s, "getOption", time(12));
    let limit = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollCreationReady {
                chat_id: CHAT,
                generation: 1,
                result: Ok(l),
            } => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    s.command(Command::CreatePoll {
        chat_id: CHAT,
        generation: 1,
        token: limit.token,
        draft: crate::PollDraft {
            quiz: Some(crate::PollQuizDraft {
                correct_option_ids: vec![0],
                explanation: String::new(),
            }),
            question: "Reviewed quiz?".into(),
            options: vec!["Yes".into(), "No".into()],
            is_anonymous: true,
            allows_multiple_answers: false,
            allows_revoting: false,
        },
    });
    assert!(s.send_busy(CHAT));
    s.command(Command::RequestTextDelivery {
        chat_id: CHAT,
        generation: 2,
    });
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            chat_id: CHAT,
            generation: 2,
            result: Err(_)
        }
    )));
    assert_eq!(count(&s, "getOption"), 1);
    assert_eq!(count(&s, "sendMessage"), 0);
    s.command(Command::CancelPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    assert!(!s.send_busy(CHAT));
    // The canceled quiz preflight read may still return; it cannot authorize
    // a write or supply the independently requested native clock.
    reply(&mut s, "getOption", time(12));
    let l = grant(&mut s, 3, NOW);
    confirm(&mut s, 3, &l, M::Silent);
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 2,
    });
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::PollCreationReady {
            chat_id: CHAT,
            generation: 2,
            result: Err(_)
        }
    )));
    assert!(s.send_busy(CHAT));
}

#[test]
fn account_identity_quarantine_precedes_each_physical_schedule_dispatch() {
    for dispatched in [false, true] {
        let mut s = setup();
        s.consume(json!({"@type":"updateOption","name":"my_id","value":time(901)}));
        let l = grant(&mut s, 1, NOW);
        checked(&mut s, 1, &l, schedule());
        let req = if dispatched {
            loop {
                let q = s.next_native_request().unwrap();
                if q["@type"] == "sendMessage" {
                    break q;
                }
            }
        } else {
            s.requests
                .iter()
                .find(|q| q["@type"] == "sendMessage")
                .unwrap()
                .clone()
        };
        s.consume(json!({"@type":"updateOption","name":"my_id","value":time(902)}));
        assert!(s.profile_identity_blocked());
        assert_eq!(count(&s, "sendMessage"), 0);
        // Even an accidentally queued later read cannot cross quarantine;
        // real command and consume guards already reject all new actions.
        s.request(
            Request::Open(CHAT, s.view.generation),
            json!({"@type":"openChat","chat_id":CHAT}),
        );
        assert!(s.next_native_request().is_none());
        assert!(s.requests.is_empty());
        assert_eq!(s.send_busy(CHAT), dispatched);
        wire_reply(&mut s, &req, native(1048676, &l, schedule(), false));
        if dispatched {
            assert!(result(&s, 1, &l).is_none());
            authorize(&mut s, "authorizationStateClosed");
            assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
        } else {
            assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
        }
    }
}

#[test]
fn reviewed_person_operations_and_advanced_delivery_are_mutually_exclusive_for_same_recipient() {
    use crate::{
        blocked::{BlockUserCommand as BC, BlockUserEvent as BE, Outcome as BO},
        contact::{ManageCommand as MC, ManageEvent as ME, ManageOutcome as MO, ManageSource},
    };
    // Use a native private chat ID that differs from its actual user ID;
    // the mutual exclusion binds to the verified recipient, not the title.
    let user_id = 7781;
    let private = chat(
        CHAT,
        json!({"@type":"chatTypePrivate","user_id":user_id}),
        true,
    );
    let user = json!({"@type":"user","id":user_id,"first_name":"Fixture","last_name":"Person","have_access":true,"is_support":false,"is_contact":false,"type":{"@type":"userTypeRegular"},"usernames":null});
    for block in [false, true] {
        let mut s = ready();
        s.consume(json!({"@type":"updateOption","name":"my_id","value":time(900)}));
        s.consume(json!({"@type":"updateUser","user":user}));
        s.consume(json!({"@type":"updateNewChat","chat":private}));
        s.command(Command::OpenChat(CHAT));
        reply(
            &mut s,
            "canSendMessageToUser",
            json!({"@type":"canSendMessageToUserResultOk"}),
        );
        assert_eq!(s.access.can_send_with_options(CHAT), Some(true));
        assert_eq!(s.access.add_contact_candidate(CHAT), Some(user_id));
        assert_eq!(s.access.block_user_candidate(CHAT), Some(user_id));
        let review = |generation| {
            if block {
                Command::BlockUser(BC::Review {
                    chat_id: CHAT,
                    generation,
                })
            } else {
                Command::ManageContact(MC::Review {
                    generation,
                    source: ManageSource::PrivateChat { chat_id: CHAT },
                })
            }
        };
        s.command(review(1));
        assert!(s.contact_management_busy() || s.context_block_busy());
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation: 1,
        });
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::TextDeliveryReady {
                generation: 1,
                result: Err(_),
                ..
            }
        )));
        assert_eq!(count(&s, "getOption"), 0);
        if block {
            s.command(Command::BlockUser(BC::Cancel {
                chat_id: CHAT,
                generation: 1,
            }));
        } else {
            s.command(Command::ManageContact(MC::Cancel { generation: 1 }));
        }
        assert!(!s.contact_management_busy() && !s.context_block_busy());
        let l = grant(&mut s, 2, NOW);
        confirm(&mut s, 2, &l, M::Silent);
        reply(&mut s, "getChat", private.clone());
        reply(&mut s, "getUser", user.clone());
        reply(
            &mut s,
            "canSendMessageToUser",
            json!({"@type":"canSendMessageToUserResultOk"}),
        );
        let request = dispatch(&mut s, "sendMessage");
        s.command(review(2));
        assert!(!s.contact_management_busy() && !s.context_block_busy());
        assert!(s.events.iter().any(|event| if block {
            matches!(
                event,
                Event::BlockUser(BE::Result {
                    generation: 2,
                    outcome: BO::Rejected(_),
                    ..
                })
            )
        } else {
            matches!(
                event,
                Event::ContactManagement(ME::Result {
                    generation: 2,
                    outcome: MO::Rejected(_),
                    ..
                })
            )
        }));
        assert!(s.send_busy(CHAT));
        wire_reply(
            &mut s,
            &request,
            json!({"@type":"error","code":400,"message":"Native send rejected"}),
        );
        assert!(matches!(result(&s, 2, &l), Some(O::Rejected(_))));
        s.command(review(3));
        assert!(s.contact_management_busy() || s.context_block_busy());
    }
}

// Exact TDLib 1.8.66 MessageId.cpp encoding: high bits carry schedule
// date, low bits identify a scheduled server message, middle 18 bits its ID.
const RETIME_SERVER: i64 = 313;
const OLD_DATE: i64 = NOW + 600;
const NEW_DATE: i64 = NOW + 1200;
fn retime_id(server: i64, date: i64) -> i64 {
    ((date - (1 << 30)) << 21) | (server << 3) | 4
}
pub(super) fn retime_source(date: i64) -> Value {
    let mut m = raw(CHAT, retime_id(RETIME_SERVER, date), TEXT);
    m["is_outgoing"] = json!(true);
    m["is_channel_post"] = json!(false);
    m["sender_id"] = json!({"@type":"messageSenderUser","user_id":900});
    m["date"] = json!(0);
    m["edit_date"] = json!(0);
    // Native generated JSON omits null custom pointers (sending state,
    // ordinary topic, optional forwarding/import/reply/ephemeral metadata).
    for field in [
        "ephemeral_message_id",
        "via_bot_user_id",
        "sender_business_bot_user_id",
        "paid_message_star_count",
    ] {
        m[field] = json!(0);
    }
    m["media_album_id"] = json!("0");
    m["effect_id"] = json!("0");
    m["self_destruct_in"] = json!(0.0);
    m["auto_delete_in"] = json!(0.0);
    m["is_paid_star_suggested_post"] = json!(false);
    m["is_paid_gram_suggested_post"] = json!(false);
    m["scheduling_state"] =
        json!({"@type":"messageSchedulingStateSendAtDate","send_date":date,"repeat_period":0});
    m["content"] = json!({"@type":"messageText","text":{"@type":"formattedText","text":TEXT,"entities":[{"@type":"textEntity","offset":0,"length":5,"type":{"@type":"textEntityTypeBold"}}]},"link_preview_options":{"@type":"linkPreviewOptions","is_disabled":true,"url":"","force_small_media":false,"force_large_media":false,"show_above_text":false}});
    m
}
pub(super) fn actual_native_request(s: &mut State, name: &str) -> Value {
    loop {
        let req = s.next_native_request().expect(name);
        if req["@type"] == name {
            return req;
        }
    }
}
pub(super) fn retime_setup(physical_single_send: bool) -> State {
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":time(900)}));
    let l = grant(&mut s, 1, NOW);
    checked(&mut s, 1, &l, schedule());
    let request = if physical_single_send {
        actual_native_request(&mut s, "sendMessage")
    } else {
        dispatch(&mut s, "sendMessage")
    };
    wire_reply(&mut s, &request, retime_source(OLD_DATE));
    assert_eq!(
        result(&s, 1, &l),
        Some(&O::Scheduled {
            message_id: retime_id(RETIME_SERVER, OLD_DATE),
            send_date: OLD_DATE
        })
    );
    s
}
fn retime_list(s: &mut State, generation: u64, rows: Vec<Value>) -> ScheduledList {
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation,
    });
    reply(
        s,
        "getChatScheduledMessages",
        json!({"@type":"messages","total_count":rows.len(),"messages":rows}),
    );
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ScheduledMessages {
                chat_id: CHAT,
                generation: g,
                result: Ok(l),
            } if *g == generation => Some(l.clone()),
            _ => None,
        })
        .expect("native schedule list")
}
fn retime_request(s: &mut State, date: i64, list_generation: u64, generation: u64) {
    s.command(Command::RequestScheduledTimeEdit {
        chat_id: CHAT,
        message_id: retime_id(RETIME_SERVER, date),
        list_generation,
        generation,
    });
}
fn retime_review(
    s: &mut State,
    date: i64,
    list_generation: u64,
    generation: u64,
) -> crate::ScheduledTimeEditLimits {
    retime_request(s, date, list_generation, generation);
    reply(s, "getMessage", retime_source(date));
    reply(
        s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_edit_scheduling_state":true}),
    );
    clock(s, NOW);
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ScheduledTimeEditReady {
                chat_id: CHAT,
                generation: g,
                result: Ok(l),
                ..
            } if *g == generation => Some(l.clone()),
            _ => None,
        })
        .expect("exact edit grant")
}
fn retime_confirm(
    s: &mut State,
    l: &crate::ScheduledTimeEditLimits,
    generation: u64,
    new_date: i64,
) {
    s.command(Command::ConfirmScheduledTimeEdit {
        chat_id: CHAT,
        message_id: retime_id(RETIME_SERVER, l.old_send_date),
        generation,
        token: l.token,
        new_send_date: new_date,
    });
}
fn retime_wire(s: &mut State, l: &crate::ScheduledTimeEditLimits, generation: u64, new_date: i64) {
    retime_confirm(s, l, generation, new_date);
    reply(s, "getMessage", retime_source(l.old_send_date));
    reply(
        s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_edit_scheduling_state":true}),
    );
    clock(s, NOW + 1);
    assert_eq!(count(s, "editMessageSchedulingState"), 1);
    assert!(s.send_busy(CHAT));
}
fn retime_result<'a>(
    s: &'a State,
    l: &crate::ScheduledTimeEditLimits,
) -> Option<&'a crate::ScheduledTimeEditOutcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::ScheduledTimeEditResult {
            chat_id: CHAT,
            token,
            outcome,
            ..
        } if *token == l.token => Some(outcome),
        _ => None,
    })
}
#[test]
fn owned_singleton_time_edit_uses_exact_new_native_rekey_not_old_full_id_or_generic_sent() {
    use crate::ScheduledTimeEditOutcome as R;
    let mut s = retime_setup(true);
    let l = retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    assert!(l.messages[0].may_edit_time);
    let grant = retime_review(&mut s, OLD_DATE, 1, 1);
    assert_eq!(grant.old_send_date, OLD_DATE);
    assert!(grant.earliest_send_at >= NOW + 120 && grant.latest_send_at >= NEW_DATE);
    retime_wire(&mut s, &grant, 1, NEW_DATE);
    let request = actual_native_request(&mut s, "editMessageSchedulingState");
    assert_eq!(request["chat_id"], CHAT);
    assert_eq!(request["message_id"], retime_id(RETIME_SERVER, OLD_DATE));
    assert_eq!(
        request["scheduling_state"],
        json!({"@type":"messageSchedulingStateSendAtDate","send_date":NEW_DATE,"repeat_period":0})
    );
    // The native rekey may arrive before the request acknowledgment. It is
    // not a cancellation or a delivered message; wait for exact readback.
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[retime_id(RETIME_SERVER,OLD_DATE)],"is_permanent":true,"from_cache":false}));
    s.consume(json!({"@type":"updateNewMessage","message":retime_source(NEW_DATE)}));
    assert!(retime_result(&s, &grant).is_none());
    wire_reply(&mut s, &request, json!({"@type":"ok"}));
    assert!(retime_result(&s, &grant).is_none());
    let read = s
        .requests
        .iter()
        .find(|q| q["@type"] == "getMessage")
        .unwrap();
    assert_eq!(read["message_id"], retime_id(RETIME_SERVER, NEW_DATE));
    assert_eq!(read["chat_id"], CHAT);
    reply(&mut s, "getMessage", retime_source(NEW_DATE));
    assert_eq!(
        retime_result(&s, &grant),
        Some(&R::Rescheduled {
            message_id: retime_id(RETIME_SERVER, NEW_DATE),
            send_date: NEW_DATE
        })
    );
    assert!(!s.send_busy(CHAT));
    assert!(s.view.rows.is_empty());
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Sent { chat_id: CHAT }))
    );
    retime_request(&mut s, OLD_DATE, 1, 2);
    assert_eq!(
        count(&s, "getMessage"),
        0,
        "old full date ID/list cannot authorize another edit"
    );
    let list = retime_list(&mut s, 2, vec![retime_source(NEW_DATE)]);
    assert!(
        list.messages[0].may_edit_time,
        "same proven singleton remains eligible after exact rekey"
    );
    assert_eq!(
        retime_review(&mut s, NEW_DATE, 2, 3).old_send_date,
        NEW_DATE
    );
}

#[test]
fn restored_unproven_or_non_singleton_schedule_never_offers_mutation_review() {
    let mut s = retime_setup(false); // no actual physical singleton dispatch proof
    let list = retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    assert!(!list.messages[0].may_edit_time);
    retime_request(&mut s, OLD_DATE, 1, 1);
    assert_eq!(count(&s, "getMessage"), 0);
    for variant in [
        "forward",
        "album",
        "repeat",
        "malformed_forward",
        "malformed_sending",
        "missing_paid",
        "missing_album",
        "missing_bool",
        "wrong_zero_type",
        "ephemeral_lifetime",
        "missing_lifetime",
        "preview",
        "malformed_preview",
        "malformed_preview_options",
        "bot",
        "paid",
        "wrong_sender",
        "reply",
    ] {
        let mut s = retime_setup(true);
        let mut raw = retime_source(OLD_DATE);
        match variant {
            "forward" => raw["forward_info"] = json!({"@type":"messageForwardInfo"}),
            "album" => raw["media_album_id"] = json!("123"),
            "repeat" => raw["scheduling_state"]["repeat_period"] = json!(86400),
            "malformed_forward" => raw["forward_info"] = json!(false),
            "malformed_sending" => raw["sending_state"] = json!(""),
            "missing_paid" => {
                raw.as_object_mut()
                    .unwrap()
                    .remove("paid_message_star_count");
            }
            "missing_album" => {
                raw.as_object_mut().unwrap().remove("media_album_id");
            }
            "missing_bool" => {
                raw.as_object_mut()
                    .unwrap()
                    .remove("is_paid_star_suggested_post");
            }
            "wrong_zero_type" => raw["via_bot_user_id"] = json!("0"),
            "ephemeral_lifetime" => {
                raw["ephemeral_content"] = json!({"@type":"unsupportedEphemeralContent"})
            }
            "missing_lifetime" => {
                raw.as_object_mut().unwrap().remove("self_destruct_in");
            }
            "preview" => raw["content"]["link_preview"] = json!({"@type":"linkPreview"}),
            "malformed_preview" => raw["content"]["link_preview"] = json!(0),
            "malformed_preview_options" => raw["content"]["link_preview_options"] = json!(false),
            "bot" => raw["via_bot_user_id"] = json!(222),
            "paid" => raw["paid_message_star_count"] = json!(1),
            "wrong_sender" => raw["sender_id"] = json!({"@type":"messageSenderUser","user_id":901}),
            "reply" => {
                raw["reply_to"] =
                    json!({"@type":"messageReplyToMessage","chat_id":CHAT,"message_id":8})
            }
            _ => unreachable!(),
        }
        let list = retime_list(&mut s, 1, vec![raw]);
        assert!(!list.messages[0].may_edit_time, "{variant}");
        retime_request(&mut s, OLD_DATE, 1, 1);
        assert_eq!(count(&s, "getMessage"), 0, "{variant}");
    }
    let mut s = retime_setup(true);
    let list = retime_list(
        &mut s,
        1,
        vec![retime_source(OLD_DATE), retime_source(NEW_DATE)],
    );
    assert!(
        list.messages.iter().all(|m| !m.may_edit_time),
        "same server sub-ID twice is ambiguous"
    );
}

#[test]
fn retime_requires_exact_old_projection_and_permission_twice() {
    use crate::ScheduledTimeEditOutcome as R;
    for change in [
        "old_alias",
        "review_denied",
        "confirm_denied",
        "body_changed",
    ] {
        let mut s = retime_setup(true);
        retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        retime_request(&mut s, OLD_DATE, 1, 1);
        if change == "old_alias" {
            reply(&mut s, "getMessage", retime_source(NEW_DATE));
            assert_eq!(count(&s, "getMessageProperties"), 0);
        } else {
            reply(&mut s, "getMessage", retime_source(OLD_DATE));
            reply(
                &mut s,
                "getMessageProperties",
                json!({"@type":"messageProperties","can_edit_scheduling_state":change!="review_denied"}),
            );
            if change != "review_denied" {
                clock(&mut s, NOW);
                let l = s
                    .events
                    .iter()
                    .rev()
                    .find_map(|e| match e {
                        Event::ScheduledTimeEditReady { result: Ok(l), .. } => Some(l.clone()),
                        _ => None,
                    })
                    .unwrap();
                retime_confirm(&mut s, &l, 1, NEW_DATE);
                let mut m = retime_source(OLD_DATE);
                if change == "body_changed" {
                    m["content"]["text"]["text"] = json!("Different text");
                }
                reply(&mut s, "getMessage", m);
                if change == "confirm_denied" {
                    reply(
                        &mut s,
                        "getMessageProperties",
                        json!({"@type":"messageProperties","can_edit_scheduling_state":false}),
                    );
                }
                assert!(matches!(retime_result(&s, &l), Some(R::Rejected(_))));
            }
        }
        assert_eq!(count(&s, "editMessageSchedulingState"), 0, "{change}");
        assert!(!s.send_busy(CHAT));
    }
}

#[test]
fn retime_old_and_new_deadlines_validated_at_final_clock_and_real_dispatch() {
    use crate::ScheduledTimeEditOutcome as R;
    for (new_date, clock_now, boundary_delay) in [
        (NEW_DATE, NOW + 500, 0),
        (NOW + 200, NOW + 100, 0),
        (NEW_DATE, NOW + 1, 550),
        (OLD_DATE, NOW, 0),
        (NOW + 1, NOW, 0),
    ] {
        let mut s = retime_setup(true);
        retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = retime_review(&mut s, OLD_DATE, 1, 1);
        retime_confirm(&mut s, &l, 1, new_date);
        if count(&s, "getMessage") > 0 {
            reply(&mut s, "getMessage", retime_source(OLD_DATE));
            reply(
                &mut s,
                "getMessageProperties",
                json!({"@type":"messageProperties","can_edit_scheduling_state":true}),
            );
            clock(&mut s, clock_now);
        }
        if boundary_delay > 0 {
            assert_eq!(count(&s, "editMessageSchedulingState"), 1);
            s.age_delivery_clock_for_test(boundary_delay);
            while let Some(q) = s.next_native_request() {
                assert_ne!(q["@type"], "editMessageSchedulingState");
            }
        }
        assert_eq!(count(&s, "editMessageSchedulingState"), 0);
        assert!(matches!(retime_result(&s, &l), Some(R::Rejected(_))));
        assert!(!s.send_busy(CHAT));
    }
}

#[test]
fn queued_retime_scope_or_identity_revoked_but_old_native_ack_never_succeeds() {
    use crate::ScheduledTimeEditOutcome as R;
    for change in [
        "chat",
        "settings",
        "cancel",
        "clock",
        "source",
        "identity",
        "fake_reply",
    ] {
        let mut s = retime_setup(true);
        retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = retime_review(&mut s, OLD_DATE, 1, 1);
        retime_wire(&mut s, &l, 1, NEW_DATE);
        let q = s
            .requests
            .iter()
            .find(|q| q["@type"] == "editMessageSchedulingState")
            .unwrap()
            .clone();
        match change {
            "chat" => s.command(Command::OpenChat(99)),
            "settings" => s.command(Command::Settings(
                crate::settings::SettingsCommand::Browse { generation: 1 },
            )),
            "cancel" => s.command(Command::CancelScheduledTimeEdit {
                chat_id: CHAT,
                generation: 1,
            }),
            "clock" => {
                s.consume(json!({"@type":"updateOption","name":"unix_time","value":time(NOW+550)}))
            }
            "source" => {
                s.consume(json!({"@type":"updateNewMessage","message":retime_source(NEW_DATE)}))
            }
            "identity" => {
                s.consume(json!({"@type":"updateOption","name":"my_id","value":time(901)}))
            }
            "fake_reply" => wire_reply(&mut s, &q, json!({"@type":"ok"})),
            _ => unreachable!(),
        }
        while let Some(req) = s.next_native_request() {
            assert_ne!(req["@type"], "editMessageSchedulingState", "{change}");
        }
        assert!(!s.send_busy(CHAT), "{change}");
        assert!(
            matches!(retime_result(&s, &l), Some(R::Rejected(_))),
            "{change}"
        );
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        assert!(
            matches!(retime_result(&s, &l), Some(R::Rejected(_))),
            "{change}"
        );
    }
}

#[test]
fn real_dispatched_retime_hidden_owner_only_exact_readback_can_settle() {
    use crate::ScheduledTimeEditOutcome as R;
    let mut s = retime_setup(true);
    retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    let l = retime_review(&mut s, OLD_DATE, 1, 1);
    retime_wire(&mut s, &l, 1, NEW_DATE);
    let q = actual_native_request(&mut s, "editMessageSchedulingState");
    s.command(Command::OpenChat(99));
    s.command(Command::CancelScheduledTimeEdit {
        chat_id: CHAT,
        generation: 1,
    });
    assert!(s.send_busy(CHAT));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let read = s
        .requests
        .iter()
        .find(|q| q["@type"] == "getMessage")
        .unwrap();
    assert_eq!(read["chat_id"], CHAT);
    assert_eq!(read["message_id"], retime_id(RETIME_SERVER, NEW_DATE));
    reply(&mut s, "getMessage", retime_source(NEW_DATE));
    assert!(matches!(retime_result(&s, &l), Some(R::Rescheduled { .. })));
    assert_eq!(s.view.chat, 99);
    assert!(!s.send_busy(CHAT));
    assert!(s.view.rows.is_empty());
}

#[test]
fn dispatched_retime_errors_mismatch_and_delivery_fail_closed_no_retry() {
    use crate::ScheduledTimeEditOutcome as R;
    for change in [
        "error",
        "wrong_date",
        "wrong_id",
        "changed_body",
        "delivered",
        "delivered_omitted",
        "identity",
    ] {
        let mut s = retime_setup(true);
        retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = retime_review(&mut s, OLD_DATE, 1, 1);
        retime_wire(&mut s, &l, 1, NEW_DATE);
        let q = actual_native_request(&mut s, "editMessageSchedulingState");
        match change {
            "error" => wire_reply(
                &mut s,
                &q,
                json!({"@type":"error","code":400,"message":"Unknown timing result"}),
            ),
            "delivered" | "delivered_omitted" => {
                let mut actual = raw(CHAT, 1 << 20, TEXT);
                if change == "delivered" {
                    actual["scheduling_state"] = Value::Null;
                }
                actual["is_outgoing"] = json!(true);
                s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":retime_id(RETIME_SERVER,OLD_DATE),"message":actual}));
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
            }
            "identity" => {
                s.consume(json!({"@type":"updateOption","name":"my_id","value":time(901)}));
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
                authorize(&mut s, "authorizationStateClosed");
            }
            _ => {
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
                let mut m = retime_source(NEW_DATE);
                match change {
                    "wrong_date" => m = retime_source(OLD_DATE),
                    "wrong_id" => m["id"] = json!(retime_id(314, NEW_DATE)),
                    "changed_body" => m["content"]["text"]["text"] = json!("Changed"),
                    _ => unreachable!(),
                };
                reply(&mut s, "getMessage", m);
            }
        }
        assert!(
            matches!(retime_result(&s, &l), Some(R::Unverified(_))),
            "{change}"
        );
        if change != "identity" {
            assert!(s.send_busy(CHAT));
            retime_request(&mut s, OLD_DATE, 1, 2);
            assert_eq!(count(&s, "editMessageSchedulingState"), 0);
        }
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::ScheduledTimeEditResult {
                outcome: R::Rescheduled { .. },
                ..
            }
        )));
    }
}

#[test]
fn retime_physical_guard_rejects_null_immediate_repeat_or_mistyped_wire() {
    use crate::ScheduledTimeEditOutcome as R;
    for variant in [
        "null",
        "near_now",
        "repeat",
        "different_method",
        "profile_method",
        "typing_method",
        "ordinary_view",
        "sponsored_view",
        "wrong_id",
    ] {
        let mut s = retime_setup(true);
        retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = retime_review(&mut s, OLD_DATE, 1, 1);
        retime_wire(&mut s, &l, 1, NEW_DATE);
        let q = s
            .requests
            .iter_mut()
            .find(|q| q["@type"] == "editMessageSchedulingState")
            .unwrap();
        match variant {
            "null" => q["scheduling_state"] = Value::Null,
            "near_now" => q["scheduling_state"]["send_date"] = json!(NOW + 1),
            "repeat" => q["scheduling_state"]["repeat_period"] = json!(86400),
            "different_method" => q["@type"] = json!("sendMessage"),
            "profile_method" => q["@type"] = json!("setName"),
            "typing_method" => q["@type"] = json!("sendChatAction"),
            "ordinary_view" | "sponsored_view" => {
                q["@type"] = json!("viewMessages");
                q["message_ids"] = json!([if variant == "ordinary_view" {
                    1i64 << 20
                } else {
                    (1i64 << 51) - 6
                }]);
                q["source"] = json!({"@type":"messageSourceChatHistory"});
                q["force_read"] = json!(false);
            }
            "wrong_id" => q["message_id"] = json!(retime_id(RETIME_SERVER + 1, OLD_DATE)),
            _ => unreachable!(),
        }
        while let Some(q) = s.next_native_request() {
            assert_ne!(q["@type"], "editMessageSchedulingState");
            assert_ne!(q["@type"], "sendMessage");
            assert_ne!(q["@type"], "setName");
            assert_ne!(q["@type"], "sendChatAction");
            assert_ne!(q["@type"], "viewMessages");
        }
        assert!(
            matches!(retime_result(&s, &l), Some(R::Rejected(_))),
            "{variant}"
        );
        assert!(!s.send_busy(CHAT));
    }
}

#[test]
fn exact_pending_retime_blocks_same_chat_voice_and_hidden_own_profile_write_until_readback() {
    use crate::{
        ScheduledTimeEditOutcome as R,
        self_profile::{Command as ProfileCommand, Event as ProfileEvent, Field},
        settings::{SettingsCommand, SettingsEvent},
        voice::{Intent as VoiceIntent, Update as VoiceUpdate},
    };
    let mut s = retime_setup(true);
    retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    let l = retime_review(&mut s, OLD_DATE, 1, 1);
    retime_wire(&mut s, &l, 1, NEW_DATE);
    let q = actual_native_request(&mut s, "editMessageSchedulingState");
    assert!(s.schedule_edit_native_write_pending());
    let checks = count(&s, "getChat");
    s.command(Command::Voice(VoiceIntent::Check {
        chat_id: CHAT,
        generation: 1,
    }));
    assert_eq!(count(&s, "getChat"), checks);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Voice(VoiceUpdate::Permission {
            chat_id: CHAT,
            generation: 1,
            result: Err(_),
        })
    )));

    // A physically submitted retime outlives Settings navigation. The
    // account workspace may read normally but cannot start a profile write.
    s.command(Command::Settings(SettingsCommand::Browse { generation: 1 }));
    let own = json!({"@type":"user","id":900,"type":{"@type":"userTypeRegular"},"first_name":"Fixture","last_name":"User"});
    reply(&mut s, "getMe", own.clone());
    assert!(s.schedule_edit_native_write_pending());
    let begin = |s: &mut State, serial| {
        s.command(Command::Settings(SettingsCommand::SelfProfile {
            generation: 1,
            action: ProfileCommand::Begin {
                serial,
                field: Field::Name,
            },
        }))
    };
    let before = count(&s, "getMe");
    begin(&mut s, 1);
    assert_eq!(count(&s, "getMe"), before);
    assert_eq!(count(&s, "setName"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Settings(SettingsEvent::SelfProfile {
            generation: 1,
            event: ProfileEvent::Ready {
                serial: 1,
                result: Err(_),
                ..
            },
        })
    )));

    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert!(s.schedule_edit_native_write_pending());
    assert!(retime_result(&s, &l).is_none());
    reply(&mut s, "getMessage", retime_source(NEW_DATE));
    assert!(matches!(retime_result(&s, &l), Some(R::Rescheduled { .. })));
    assert!(!s.schedule_edit_native_write_pending());
    begin(&mut s, 2);
    assert_eq!(count(&s, "getMe"), before + 1);
    reply(&mut s, "getMe", own);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Settings(SettingsEvent::SelfProfile {
            generation: 1,
            event: ProfileEvent::Ready {
                serial: 2,
                result: Ok(_),
                ..
            },
        })
    )));
    assert_eq!(count(&s, "setName"), 0);
    assert_eq!(count(&s, "setBio"), 0);
}

#[test]
fn member_overview_never_cancels_reviewed_delivery_or_opens_hidden_schedule_reads() {
    use crate::members::MemberCommand as R;
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    let l = grant(&mut s, 1, NOW);
    s.command(Command::Members(R::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!s.members_open());
    checked(&mut s, 1, &l, M::Silent);
    assert!(s.send_busy(CHAT));
    assert!(s.requests.iter().any(|r| r["@type"] == "sendMessage"));
    s.command(Command::Members(R::Browse {
        chat_id: CHAT,
        generation: 2,
    }));
    assert!(!s.members_open());
    assert!(s.send_busy(CHAT));
    assert!(s.requests.iter().any(|r| r["@type"] == "sendMessage"));
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    s.command(Command::Members(R::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.members_open());
    let before = count(&s, "getOption");
    s.command(Command::RequestTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getOption"), before);
    assert!(matches!(
        s.events.back(),
        Some(Event::TextDeliveryReady {
            generation: 1,
            result: Err(_),
            ..
        })
    ));
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getChatScheduledMessages"), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::ScheduledMessages {
            generation: 1,
            result: Err(_),
            ..
        })
    ));
    assert!(s.members_open());
}

#[test]
fn retime_native_omitted_and_explicit_null_pointers_have_same_exact_text_identity() {
    use crate::ScheduledTimeEditOutcome as R;
    let mut s = retime_setup(true);
    let mut listed = retime_source(OLD_DATE);
    listed["content"]
        .as_object_mut()
        .unwrap()
        .remove("link_preview_options");
    assert!(retime_list(&mut s, 1, vec![listed.clone()]).messages[0].may_edit_time);
    retime_request(&mut s, OLD_DATE, 1, 1);
    let mut explicitly_null = listed.clone();
    for name in [
        "sending_state",
        "topic_id",
        "forward_info",
        "import_info",
        "receiver_id",
        "reply_to",
        "reply_markup",
        "self_destruct_type",
        "suggested_post_info",
        "guest_bot_caller_id",
    ] {
        explicitly_null[name] = Value::Null;
    }
    explicitly_null["content"]["link_preview"] = Value::Null;
    explicitly_null["content"]["link_preview_options"] = Value::Null;
    reply(&mut s, "getMessage", explicitly_null.clone());
    reply(
        &mut s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_edit_scheduling_state":true}),
    );
    clock(&mut s, NOW);
    let l = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ScheduledTimeEditReady {
                generation: 1,
                result: Ok(l),
                ..
            } => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    retime_confirm(&mut s, &l, 1, NEW_DATE);
    reply(&mut s, "getMessage", listed.clone());
    reply(
        &mut s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_edit_scheduling_state":true}),
    );
    clock(&mut s, NOW + 1);
    let q = actual_native_request(&mut s, "editMessageSchedulingState");
    s.consume(json!({"@type":"updateMessageContent","chat_id":CHAT,
        "message_id":retime_id(RETIME_SERVER,OLD_DATE),
        "new_content":explicitly_null["content"]}));
    assert!(retime_result(&s, &l).is_none());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    explicitly_null["id"] = json!(retime_id(RETIME_SERVER, NEW_DATE));
    explicitly_null["scheduling_state"]["send_date"] = json!(NEW_DATE);
    reply(&mut s, "getMessage", explicitly_null);
    assert_eq!(
        retime_result(&s, &l),
        Some(&R::Rescheduled {
            message_id: retime_id(RETIME_SERVER, NEW_DATE),
            send_date: NEW_DATE,
        })
    );
}

#[test]
fn retime_member_review_cannot_revoke_original_owner_or_use_hidden_roster_scope() {
    retime_information_scope_preserves_owner(false);
}

#[test]
fn retime_group_review_cannot_revoke_original_owner_or_use_hidden_group_scope() {
    retime_information_scope_preserves_owner(true);
}

fn retime_information_scope_preserves_owner(group_info: bool) {
    use crate::{
        ScheduledTimeEditOutcome as R, group_info::Command as G, members::MemberCommand as M,
    };
    let browse = |s: &mut State, generation| {
        s.command(if group_info {
            Command::GroupInfo(G::Browse {
                chat_id: CHAT,
                generation,
            })
        } else {
            Command::Members(M::Browse {
                chat_id: CHAT,
                generation,
            })
        })
    };
    for physically_submitted in [false, true] {
        let mut s = retime_setup(true);
        assert!(retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]).messages[0].may_edit_time);
        let l = retime_review(&mut s, OLD_DATE, 1, 1);
        browse(&mut s, 1);
        assert!(!s.members_open() && !s.group_info_open());
        retime_wire(&mut s, &l, 1, NEW_DATE);
        let submitted = physically_submitted
            .then(|| actual_native_request(&mut s, "editMessageSchedulingState"));
        browse(&mut s, 2);
        assert!(!s.members_open() && !s.group_info_open());
        assert!(s.send_busy(CHAT));
        let q = submitted
            .unwrap_or_else(|| actual_native_request(&mut s, "editMessageSchedulingState"));
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        reply(&mut s, "getMessage", retime_source(NEW_DATE));
        assert!(matches!(retime_result(&s, &l), Some(R::Rescheduled { .. })));
    }
    let mut s = retime_setup(true);
    retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    browse(&mut s, 1);
    assert_eq!(s.members_open(), !group_info);
    assert_eq!(s.group_info_open(), group_info);
    let reads = count(&s, "getMessage");
    retime_request(&mut s, OLD_DATE, 1, 1);
    assert_eq!(count(&s, "getMessage"), reads);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledTimeEditReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    assert_eq!(s.members_open(), !group_info);
    assert_eq!(s.group_info_open(), group_info);
}

#[test]
fn group_info_does_not_revoke_native_advanced_delivery_owner_or_allow_hidden_schedule_reader() {
    use crate::group_info::Command as G;
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    let l = grant(&mut s, 1, NOW);
    s.command(Command::GroupInfo(G::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!s.group_info_open());
    checked(&mut s, 1, &l, M::Silent);
    assert!(s.send_busy(CHAT));
    let q = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap()
        .clone();
    s.command(Command::GroupInfo(G::Browse {
        chat_id: CHAT,
        generation: 2,
    }));
    assert!(!s.group_info_open());
    assert!(s.send_busy(CHAT));
    assert!(s.requests.contains(&q));
    let mut s = setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    s.command(Command::GroupInfo(G::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.group_info_open());
    let before = count(&s, "getOption");
    s.command(Command::RequestTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getOption"), before);
    assert!(matches!(
        s.events.back(),
        Some(Event::TextDeliveryReady {
            generation: 1,
            result: Err(_),
            ..
        })
    ));
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(count(&s, "getChatScheduledMessages"), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::ScheduledMessages {
            generation: 1,
            result: Err(_),
            ..
        })
    ));
    assert!(s.group_info_open());
}

fn removal_source(saved: bool, date: i64) -> Value {
    let mut m = retime_source(date);
    if saved {
        m["sender_id"]["user_id"] = json!(CHAT);
    }
    m
}
fn removal_setup(saved: bool) -> State {
    if !saved {
        return retime_setup(true);
    }
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":time(CHAT)}));
    let target = chat(
        CHAT,
        json!({"@type":"chatTypePrivate","user_id":CHAT}),
        true,
    );
    s.consume(json!({"@type":"updateNewChat","chat":target}));
    s.command(Command::OpenChat(CHAT));
    let l = grant(&mut s, 1, NOW);
    confirm(&mut s, 1, &l, schedule());
    reply(&mut s, "getChat", target);
    clock(&mut s, NOW + 1);
    let send = actual_native_request(&mut s, "sendMessage");
    wire_reply(&mut s, &send, removal_source(true, OLD_DATE));
    assert_eq!(
        result(&s, 1, &l),
        Some(&O::Scheduled {
            message_id: retime_id(RETIME_SERVER, OLD_DATE),
            send_date: OLD_DATE
        })
    );
    s
}
pub(super) fn removal_native_list(
    s: &mut State,
    generation: u64,
    rows: Vec<Value>,
) -> ScheduledList {
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation,
    });
    let q = actual_native_request(s, "getChatScheduledMessages");
    wire_reply(
        s,
        &q,
        json!({"@type":"messages","total_count":rows.len(),"messages":rows}),
    );
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ScheduledMessages {
                chat_id: CHAT,
                generation: g,
                result: Ok(l),
            } if *g == generation => Some(l.clone()),
            _ => None,
        })
        .expect("actual native scheduled list projection")
}
pub(super) fn removal_request(s: &mut State, list_generation: u64, generation: u64) {
    s.command(Command::RequestScheduledRemoval {
        chat_id: CHAT,
        message_id: retime_id(RETIME_SERVER, OLD_DATE),
        list_generation,
        generation,
    });
}
fn removal_props(saved: bool) -> Value {
    json!({"@type":"messageProperties","can_edit_scheduling_state":true,
        "can_be_deleted_only_for_self":saved,"can_be_deleted_for_all_users":!saved})
}
pub(super) fn removal_review(
    s: &mut State,
    saved: bool,
    generation: u64,
) -> crate::ScheduledRemovalGrant {
    removal_request(s, 1, generation);
    let q = actual_native_request(s, "getMessage");
    wire_reply(s, &q, removal_source(saved, OLD_DATE));
    let q = actual_native_request(s, "getMessageProperties");
    wire_reply(s, &q, removal_props(saved));
    let q = actual_native_request(s, "getOption");
    wire_reply(s, &q, time(NOW));
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ScheduledRemovalReady {
                chat_id: CHAT,
                generation: g,
                result: Ok(l),
                ..
            } if *g == generation => Some(l.clone()),
            _ => None,
        })
        .expect("exact native removal grant")
}
fn removal_confirm(s: &mut State, l: &crate::ScheduledRemovalGrant, generation: u64) {
    s.command(Command::ConfirmScheduledRemoval {
        chat_id: CHAT,
        message_id: retime_id(RETIME_SERVER, l.old_send_date),
        generation,
        token: l.token,
    });
}
pub(super) fn removal_wire(
    s: &mut State,
    saved: bool,
    l: &crate::ScheduledRemovalGrant,
    generation: u64,
) {
    removal_confirm(s, l, generation);
    let q = actual_native_request(s, "getMessage");
    wire_reply(s, &q, removal_source(saved, l.old_send_date));
    let q = actual_native_request(s, "getMessageProperties");
    wire_reply(s, &q, removal_props(saved));
    let q = actual_native_request(s, "getOption");
    wire_reply(s, &q, time(NOW + 1));
    assert_eq!(count(s, "deleteMessages"), 1);
    assert!(s.send_busy(CHAT));
}
pub(super) fn removal_result<'a>(
    s: &'a State,
    l: &crate::ScheduledRemovalGrant,
) -> Option<&'a crate::ScheduledRemovalOutcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::ScheduledRemovalResult {
            chat_id: CHAT,
            message_id,
            token,
            outcome,
            ..
        } if *message_id == retime_id(RETIME_SERVER, l.old_send_date) && *token == l.token => {
            Some(outcome)
        }
        _ => None,
    })
}
#[test]
fn singleton_scheduled_removal_requires_actual_ack_and_complete_absence_not_optimistic_delete() {
    use crate::ScheduledRemovalOutcome as R;
    for saved in [false, true] {
        let mut s = removal_setup(saved);
        let l = removal_native_list(&mut s, 1, vec![removal_source(saved, OLD_DATE)]);
        assert!(l.messages[0].may_edit_time && l.messages[0].may_remove);
        let grant = removal_review(&mut s, saved, 1);
        assert_eq!(grant.old_send_date, OLD_DATE);
        assert_eq!(count(&s, "deleteMessages"), 0);
        removal_wire(&mut s, saved, &grant, 1);
        let q = actual_native_request(&mut s, "deleteMessages");
        assert_eq!(q["chat_id"], CHAT);
        assert_eq!(
            q["message_ids"],
            json!([retime_id(RETIME_SERVER, OLD_DATE)])
        );
        assert_eq!(q["revoke"], !saved);
        assert!(q.get("scheduling_state").is_none() && q.get("message_id").is_none());
        // Actual native local deletion may precede the RPC response. It must
        // not become a terminal success, and no repeated dispatch is allowed.
        s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,
            "message_ids":[retime_id(RETIME_SERVER,OLD_DATE)],"is_permanent":true,"from_cache":false}));
        assert!(removal_result(&s, &grant).is_none() && s.send_busy(CHAT));
        s.requests.push(q.clone());
        s.command(Command::DismissScheduledRemoval {
            chat_id: CHAT,
            generation: 1,
        });
        while let Some(r) = s.next_native_request() {
            assert_ne!(r["@type"], "deleteMessages");
        }
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        assert!(removal_result(&s, &grant).is_none() && s.send_busy(CHAT));
        let read = actual_native_request(&mut s, "getChatScheduledMessages");
        assert_eq!(read["chat_id"], CHAT);
        // A second actual unrelated scheduled item may still be in the list.
        let mut other = removal_source(saved, NEW_DATE);
        other["id"] = json!(retime_id(RETIME_SERVER + 1, NEW_DATE));
        wire_reply(
            &mut s,
            &read,
            json!({"@type":"messages","total_count":1,"messages":[other]}),
        );
        assert_eq!(removal_result(&s, &grant), Some(&R::AcknowledgedRemoval));
        assert!(!s.send_busy(CHAT) && s.view.rows.is_empty());
        assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
        // A stale row/provenance cannot be authorized again.
        removal_request(&mut s, 1, 2);
        assert_eq!(count(&s, "getMessage"), 0);
        assert_eq!(count(&s, "deleteMessages"), 0);
    }
}
#[test]
fn scheduled_removal_unproven_and_incomplete_native_lists_offer_no_destructive_review() {
    let mut s = retime_setup(false);
    let l = removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    assert!(!l.messages[0].may_remove);
    removal_request(&mut s, 1, 1);
    assert_eq!(count(&s, "getMessage"), 0);
    for count_field in [None, Some(2), Some(-1)] {
        let mut s = retime_setup(true);
        s.command(Command::RequestScheduledMessages {
            chat_id: CHAT,
            generation: 1,
        });
        let q = actual_native_request(&mut s, "getChatScheduledMessages");
        let mut raw = json!({"@type":"messages","messages":[retime_source(OLD_DATE)]});
        if let Some(n) = count_field {
            raw["total_count"] = json!(n);
        }
        wire_reply(&mut s, &q, raw);
        let list = s
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::ScheduledMessages {
                    generation: 1,
                    result: Ok(l),
                    ..
                } => Some(l),
                _ => None,
            })
            .unwrap();
        assert!(list.messages[0].may_edit_time && !list.messages[0].may_remove);
        removal_request(&mut s, 1, 1);
        assert_eq!(count(&s, "getMessage"), 0);
    }
}
#[test]
fn scheduled_removal_checks_exact_saved_or_all_users_permission_twice_and_current_clock() {
    use crate::ScheduledRemovalOutcome as R;
    for saved in [false, true] {
        for denied in [
            "wrong_scope",
            "missing_bool",
            "malformed_bool",
            "no_schedule_permission",
            "near_old_time",
        ] {
            let mut s = removal_setup(saved);
            removal_native_list(&mut s, 1, vec![removal_source(saved, OLD_DATE)]);
            removal_request(&mut s, 1, 1);
            let q = actual_native_request(&mut s, "getMessage");
            wire_reply(&mut s, &q, removal_source(saved, OLD_DATE));
            let q = actual_native_request(&mut s, "getMessageProperties");
            let mut props = removal_props(saved);
            match denied {
                "wrong_scope" => props = removal_props(!saved),
                "missing_bool" => {
                    props
                        .as_object_mut()
                        .unwrap()
                        .remove("can_be_deleted_only_for_self");
                }
                "malformed_bool" => props["can_be_deleted_for_all_users"] = json!(1),
                "no_schedule_permission" => props["can_edit_scheduling_state"] = json!(false),
                "near_old_time" => {}
                _ => unreachable!(),
            }
            wire_reply(&mut s, &q, props);
            if denied == "near_old_time" {
                let q = actual_native_request(&mut s, "getOption");
                wire_reply(&mut s, &q, time(NOW + 550));
            }
            assert!(
                s.events.iter().any(|e| matches!(
                    e,
                    Event::ScheduledRemovalReady {
                        generation: 1,
                        result: Err(_),
                        ..
                    }
                )),
                "{saved} {denied}"
            );
            assert_eq!(count(&s, "deleteMessages"), 0);
        }
        // Valid initial grant cannot authorize a final revoked permission.
        let mut s = removal_setup(saved);
        removal_native_list(&mut s, 1, vec![removal_source(saved, OLD_DATE)]);
        let l = removal_review(&mut s, saved, 1);
        removal_confirm(&mut s, &l, 1);
        let q = actual_native_request(&mut s, "getMessage");
        wire_reply(&mut s, &q, removal_source(saved, OLD_DATE));
        let q = actual_native_request(&mut s, "getMessageProperties");
        wire_reply(&mut s, &q, removal_props(!saved));
        assert!(matches!(removal_result(&s, &l), Some(R::Rejected(_))));
        assert_eq!(count(&s, "deleteMessages"), 0);
        let mut s = removal_setup(saved);
        removal_native_list(&mut s, 1, vec![removal_source(saved, OLD_DATE)]);
        let l = removal_review(&mut s, saved, 1);
        removal_wire(&mut s, saved, &l, 1);
        s.age_delivery_clock_for_test(550);
        while let Some(q) = s.next_native_request() {
            assert_ne!(q["@type"], "deleteMessages");
        }
        assert!(matches!(removal_result(&s, &l), Some(R::Rejected(_))));
        assert!(!s.send_busy(CHAT));
    }
}
#[test]
fn scheduled_removal_guard_never_dispatches_ordinary_local_mixed_or_unowned_mutation() {
    use crate::ScheduledRemovalOutcome as R;
    for variant in [
        "ordinary",
        "local",
        "rekey",
        "mixed",
        "revoke",
        "chat",
        "send_now",
        "album",
        "profile",
        "ordinary_view",
        "sponsored_view",
        "missing_tag",
        "early_ack",
    ] {
        let mut s = retime_setup(true);
        removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = removal_review(&mut s, false, 1);
        removal_wire(&mut s, false, &l, 1);
        let p = s
            .requests
            .iter()
            .position(|q| q["@type"] == "deleteMessages")
            .unwrap();
        if variant == "early_ack" {
            let q = s.requests[p].clone();
            wire_reply(&mut s, &q, json!({"@type":"ok"}));
        } else {
            let q = &mut s.requests[p];
            match variant {
                "ordinary" => q["message_ids"] = json!([1i64 << 20]),
                "local" => q["message_ids"] = json!([retime_id(RETIME_SERVER, OLD_DATE) | 1]),
                "rekey" => q["message_ids"] = json!([retime_id(RETIME_SERVER, NEW_DATE)]),
                "mixed" => {
                    q["message_ids"] = json!([retime_id(RETIME_SERVER, OLD_DATE), 1i64 << 20])
                }
                "revoke" => q["revoke"] = json!(false),
                "chat" => q["chat_id"] = json!(CHAT + 1),
                "send_now" => {
                    q["@type"] = json!("editMessageSchedulingState");
                    q["message_id"] = json!(retime_id(RETIME_SERVER, OLD_DATE));
                    q["scheduling_state"] = Value::Null;
                }
                "album" => {
                    q["@type"] = json!("sendMessageAlbum");
                    q["input_message_contents"] = json!([]);
                }
                "profile" => q["@type"] = json!("setName"),
                "ordinary_view" | "sponsored_view" => {
                    q["@type"] = json!("viewMessages");
                    q["message_ids"] = json!([if variant == "ordinary_view" {
                        1i64 << 20
                    } else {
                        (1i64 << 51) - 6
                    }]);
                    q["source"] = json!({"@type":"messageSourceChatHistory"});
                    q["force_read"] = json!(false);
                }
                "missing_tag" => {
                    q.as_object_mut().unwrap().remove("@extra");
                }
                _ => unreachable!(),
            }
        }
        while let Some(q) = s.next_native_request() {
            assert!(
                !matches!(
                    kind(&q),
                    "deleteMessages"
                        | "editMessageSchedulingState"
                        | "sendMessageAlbum"
                        | "setName"
                        | "viewMessages"
                ),
                "{variant}"
            );
        }
        assert!(
            matches!(removal_result(&s, &l), Some(R::Rejected(_))),
            "{variant}"
        );
        assert!(!s.send_busy(CHAT));
    }
    // The scheduled class is forbidden in even an otherwise ordinary typed
    // deletion lane. Preserve existing exact ordinary deletion shape.
    let mut s = setup();
    let scheduled = retime_id(RETIME_SERVER, OLD_DATE);
    s.request(
        Request::Mutation {
            i: CHAT,
            id: scheduled,
            action: crate::MessageAction::Delete,
        },
        json!({"@type":"deleteMessages","chat_id":CHAT,"message_ids":[scheduled],"revoke":true}),
    );
    while let Some(q) = s.next_native_request() {
        assert_ne!(q["@type"], "deleteMessages");
    }
    let normal = 1i64 << 20;
    s.request(
        Request::Mutation {
            i: CHAT,
            id: normal,
            action: crate::MessageAction::Delete,
        },
        json!({"@type":"deleteMessages","chat_id":CHAT,"message_ids":[normal],"revoke":true}),
    );
    let q = actual_native_request(&mut s, "deleteMessages");
    assert_eq!(q["message_ids"], json!([normal]));
}
#[test]
fn scheduled_removal_and_retime_share_exact_review_and_no_write_after_scope_withdrawal() {
    use crate::ScheduledRemovalOutcome as R;
    let mut s = retime_setup(true);
    removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    let l = removal_review(&mut s, false, 1);
    // A timing command cannot redeem or dismiss a removal grant.
    s.command(Command::ConfirmScheduledTimeEdit {
        chat_id: CHAT,
        message_id: retime_id(RETIME_SERVER, OLD_DATE),
        generation: 1,
        token: l.token,
        new_send_date: NEW_DATE,
    });
    s.command(Command::CancelScheduledTimeEdit {
        chat_id: CHAT,
        generation: 1,
    });
    retime_request(&mut s, OLD_DATE, 1, 2);
    assert_eq!(count(&s, "editMessageSchedulingState"), 0);
    removal_wire(&mut s, false, &l, 1);
    let queued = s
        .requests
        .iter()
        .find(|q| q["@type"] == "deleteMessages")
        .unwrap()
        .clone();
    s.command(Command::Settings(
        crate::settings::SettingsCommand::Browse { generation: 1 },
    ));
    while let Some(q) = s.next_native_request() {
        assert_ne!(q["@type"], "deleteMessages");
    }
    assert!(matches!(removal_result(&s, &l), Some(R::Rejected(_))));
    wire_reply(&mut s, &queued, json!({"@type":"ok"}));
    assert!(matches!(removal_result(&s, &l), Some(R::Rejected(_))));
    let mut s = retime_setup(true);
    removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    let l = removal_review(&mut s, false, 1);
    removal_wire(&mut s, false, &l, 1);
    let q = actual_native_request(&mut s, "deleteMessages");
    s.command(Command::Settings(
        crate::settings::SettingsCommand::Browse { generation: 1 },
    ));
    // Actual submitted owner survives navigation, readback remains scoped to
    // the original chat. No optimistic action on an ordinary draft.
    assert!(s.send_busy(CHAT));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let list = actual_native_request(&mut s, "getChatScheduledMessages");
    assert_eq!(list["chat_id"], CHAT);
    wire_reply(
        &mut s,
        &list,
        json!({"@type":"messages","total_count":0,"messages":[]}),
    );
    assert_eq!(removal_result(&s, &l), Some(&R::AcknowledgedRemoval));
    assert!(!s.send_busy(CHAT));
}
#[test]
fn scheduled_removal_errors_ambiguous_list_or_observed_delivery_rekey_are_unknown_no_retry() {
    use crate::ScheduledRemovalOutcome as R;
    for change in [
        "native_error",
        "same_item",
        "rekeyed_item",
        "missing_count",
        "wrong_count",
        "null",
        "malformed_row",
        "missing_sender",
        "duplicate_sub_id",
        "wrong_chat",
        "too_many",
        "delivery",
        "observed_rekey",
        "changed_content",
        "early_list_reply",
    ] {
        let mut s = retime_setup(true);
        removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = removal_review(&mut s, false, 1);
        removal_wire(&mut s, false, &l, 1);
        let q = actual_native_request(&mut s, "deleteMessages");
        match change {
            "native_error" => wire_reply(
                &mut s,
                &q,
                json!({"@type":"error","code":400,"message":"fixture"}),
            ),
            "delivery" => {
                let mut delivered = raw(CHAT, 1i64 << 20, TEXT);
                delivered["is_outgoing"] = json!(true);
                s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":retime_id(RETIME_SERVER,OLD_DATE),"message":delivered}));
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
            }
            "observed_rekey" => {
                s.consume(json!({"@type":"updateNewMessage","message":retime_source(NEW_DATE)}));
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
            }
            "changed_content" => {
                let mut m = retime_source(OLD_DATE);
                m["content"]["text"]["text"] = json!("Changed");
                s.consume(json!({"@type":"updateMessageContent","chat_id":CHAT,
                    "message_id":retime_id(RETIME_SERVER,OLD_DATE),"new_content":m["content"]}));
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
            }
            _ => {
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
                let list = if change == "early_list_reply" {
                    s.requests
                        .iter()
                        .find(|q| q["@type"] == "getChatScheduledMessages")
                        .unwrap()
                        .clone()
                } else {
                    actual_native_request(&mut s, "getChatScheduledMessages")
                };
                let mut other = retime_source(NEW_DATE);
                other["id"] = json!(retime_id(RETIME_SERVER + 1, NEW_DATE));
                let raw = match change {
                    "same_item" => {
                        json!({"@type":"messages","total_count":1,"messages":[retime_source(OLD_DATE)]})
                    }
                    "rekeyed_item" => {
                        json!({"@type":"messages","total_count":1,"messages":[retime_source(NEW_DATE)]})
                    }
                    "missing_count" => json!({"@type":"messages","messages":[]}),
                    "wrong_count" => json!({"@type":"messages","total_count":1,"messages":[]}),
                    "null" => json!({"@type":"messages","total_count":1,"messages":[null]}),
                    "malformed_row" => {
                        other["scheduling_state"] = json!(false);
                        json!({"@type":"messages","total_count":1,"messages":[other]})
                    }
                    "missing_sender" => {
                        other.as_object_mut().unwrap().remove("sender_id");
                        json!({"@type":"messages","total_count":1,"messages":[other]})
                    }
                    "duplicate_sub_id" => {
                        let mut another = retime_source(NEW_DATE + 600);
                        another["id"] = json!(retime_id(RETIME_SERVER + 1, NEW_DATE + 600));
                        json!({"@type":"messages","total_count":2,"messages":[other,another]})
                    }
                    "wrong_chat" => {
                        other["chat_id"] = json!(CHAT + 1);
                        json!({"@type":"messages","total_count":1,"messages":[other]})
                    }
                    "too_many" => {
                        json!({"@type":"messages","total_count":257,"messages":vec![other;257]})
                    }
                    "early_list_reply" => json!({"@type":"messages","total_count":0,"messages":[]}),
                    _ => unreachable!(),
                };
                wire_reply(&mut s, &list, raw);
            }
        }
        assert!(
            matches!(removal_result(&s, &l), Some(R::Unverified(_))),
            "{change}"
        );
        assert!(
            s.send_busy(CHAT) && s.schedule_edit_native_write_pending(),
            "{change}"
        );
        s.command(Command::ConfirmScheduledRemoval {
            chat_id: CHAT,
            message_id: retime_id(RETIME_SERVER, OLD_DATE),
            generation: 1,
            token: l.token,
        });
        removal_request(&mut s, 1, 2);
        assert_eq!(count(&s, "deleteMessages"), 0, "{change}");
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::ScheduledRemovalResult {
                outcome: R::AcknowledgedRemoval,
                ..
            }
        )));
    }
}

#[test]
fn global_search_cannot_review_hidden_schedule_or_cancel_native_handoff() {
    use crate::ScheduledTimeEditOutcome as R;
    let start_search = |s: &mut State| {
        s.command(Command::SearchGlobalMessages {
            generation: 1,
            query: "review".into(),
            offset: String::new(),
            dates: Default::default(),
        });
    };
    let mut s = retime_setup(true);
    retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    start_search(&mut s);
    assert!(s.search.global_active());
    let reads = count(&s, "getMessage");
    retime_request(&mut s, OLD_DATE, 1, 1);
    assert_eq!(count(&s, "getMessage"), reads);
    assert!(s.search.global_active());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledTimeEditReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    let query = actual_native_request(&mut s, "searchMessages");
    wire_reply(
        &mut s,
        &query,
        json!({"@type":"foundMessages","messages":[],"next_offset":""}),
    );
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::GlobalMessageSearch { generation: 1, .. }))
    );

    for handed_off in [false, true] {
        let mut s = retime_setup(true);
        retime_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = retime_review(&mut s, OLD_DATE, 1, 1);
        retime_wire(&mut s, &l, 1, NEW_DATE);
        let native =
            handed_off.then(|| actual_native_request(&mut s, "editMessageSchedulingState"));
        start_search(&mut s);
        assert!(s.search.global_active());
        let query = loop {
            let request = s
                .next_native_request()
                .expect("native search remains current");
            assert_ne!(request["@type"], "editMessageSchedulingState");
            if request["@type"] == "searchMessages" {
                break request;
            }
        };
        wire_reply(
            &mut s,
            &query,
            json!({"@type":"foundMessages","messages":[],"next_offset":""}),
        );
        assert!(s.search.global_active());
        if let Some(native) = native {
            assert!(s.send_busy(CHAT));
            retime_confirm(&mut s, &l, 1, NEW_DATE);
            assert!(s.search.global_active());
            wire_reply(&mut s, &native, json!({"@type":"ok"}));
            reply(&mut s, "getMessage", retime_source(NEW_DATE));
            assert!(matches!(retime_result(&s, &l), Some(R::Rescheduled { .. })));
        } else {
            assert!(matches!(retime_result(&s, &l), Some(R::Rejected(_))));
        }
        assert!(!s.send_busy(CHAT));
        assert!(s.search.global_active());
        assert_eq!(count(&s, "editMessageSchedulingState"), 0);
    }
}

#[test]
fn global_search_retains_query_against_hidden_removal_and_withdraws_only_pre_wire_owner() {
    use crate::ScheduledRemovalOutcome as R;
    let search = |s: &mut State| {
        s.command(Command::SearchGlobalMessages {
            generation: 1,
            query: "fixture".into(),
            offset: String::new(),
            dates: Default::default(),
        })
    };
    let mut s = retime_setup(true);
    removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    search(&mut s);
    assert!(s.search.global_active());
    let reads = count(&s, "getMessage");
    removal_request(&mut s, 1, 1);
    s.command(Command::RequestScheduledMessages {
        chat_id: CHAT,
        generation: 2,
    });
    assert_eq!(count(&s, "getMessage"), reads);
    assert_eq!(count(&s, "getChatScheduledMessages"), 0);
    assert!(s.search.global_active());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledRemovalReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    let query = actual_native_request(&mut s, "searchMessages");
    wire_reply(
        &mut s,
        &query,
        json!({"@type":"foundMessages","messages":[],"next_offset":""}),
    );
    assert!(s.search.global_active());
    for handed_off in [false, true] {
        let mut s = retime_setup(true);
        removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = removal_review(&mut s, false, 1);
        removal_wire(&mut s, false, &l, 1);
        let native = handed_off.then(|| actual_native_request(&mut s, "deleteMessages"));
        search(&mut s);
        assert!(s.search.global_active());
        let query = loop {
            let q = s
                .next_native_request()
                .expect("current explicit global query");
            assert_ne!(q["@type"], "deleteMessages");
            assert_ne!(q["@type"], "editMessageSchedulingState");
            if q["@type"] == "searchMessages" {
                break q;
            }
        };
        wire_reply(
            &mut s,
            &query,
            json!({"@type":"foundMessages","messages":[],"next_offset":""}),
        );
        removal_confirm(&mut s, &l, 1);
        assert!(s.search.global_active());
        if let Some(q) = native {
            assert!(s.send_busy(CHAT));
            wire_reply(&mut s, &q, json!({"@type":"ok"}));
            let readback = actual_native_request(&mut s, "getChatScheduledMessages");
            assert_eq!(readback["chat_id"], CHAT);
            wire_reply(
                &mut s,
                &readback,
                json!({"@type":"messages","total_count":0,"messages":[]}),
            );
            assert_eq!(removal_result(&s, &l), Some(&R::AcknowledgedRemoval));
        } else {
            assert!(matches!(removal_result(&s, &l), Some(R::Rejected(_))));
        }
        assert!(!s.send_busy(CHAT) && s.search.global_active());
        assert_eq!(count(&s, "deleteMessages"), 0);
    }
}

#[test]
fn contextual_group_review_and_scheduled_removal_do_not_replace_existing_owner() {
    use crate::{
        ScheduledRemovalOutcome as R,
        group_info::{Command as G, Event as GE},
    };
    for handed_off in [false, true] {
        let mut s = retime_setup(true);
        removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
        let l = removal_review(&mut s, false, 1);
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(!s.group_info_open());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::GroupInfo(GE::Ready {
                generation: 1,
                result: Err(_),
                ..
            })
        )));
        removal_wire(&mut s, false, &l, 1);
        let native = handed_off.then(|| actual_native_request(&mut s, "deleteMessages"));
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 2,
        }));
        assert!(!s.group_info_open() && s.send_busy(CHAT));
        let native = native.unwrap_or_else(|| actual_native_request(&mut s, "deleteMessages"));
        wire_reply(&mut s, &native, json!({"@type":"ok"}));
        let readback = actual_native_request(&mut s, "getChatScheduledMessages");
        wire_reply(
            &mut s,
            &readback,
            json!({"@type":"messages","total_count":0,"messages":[]}),
        );
        assert_eq!(removal_result(&s, &l), Some(&R::AcknowledgedRemoval));
        assert!(!s.send_busy(CHAT));
    }
    let mut s = retime_setup(true);
    removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    s.command(Command::GroupInfo(G::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.group_info_open());
    let reads = count(&s, "getMessage");
    removal_request(&mut s, 1, 1);
    assert_eq!(count(&s, "getMessage"), reads);
    assert!(s.group_info_open());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledRemovalReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
}

#[test]
fn outgoing_read_date_one_use_gate_rejects_during_scheduled_removal_then_requires_fresh_offer() {
    use crate::{
        ScheduledRemovalOutcome as SR,
        message_read_date::{Command as D, Result as DR},
    };
    const MID: i64 = 5 << 20;
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":time(900)}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let mut person = super::message_read_date_tests::person("userTypeRegular");
    person["id"] = json!(CHAT);
    let private = chat(
        CHAT,
        json!({"@type":"chatTypePrivate","user_id":CHAT}),
        true,
    );
    s.consume(json!({"@type":"updateUser","user":person}));
    s.consume(json!({"@type":"updateNewChat","chat":private}));
    s.command(Command::OpenChat(CHAT));
    let mut outgoing = super::message_read_date_tests::outgoing();
    outgoing["chat_id"] = json!(CHAT);
    history(&mut s, vec![outgoing.clone()]);
    // Native private-message rights are independently verified.
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    let select = |s: &mut State| {
        s.command(Command::SelectMessage {
            chat_id: CHAT,
            message_id: MID,
        });
        reply(
            s,
            "getMessageProperties",
            json!({"@type":"messageProperties","can_get_read_date":true}),
        );
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::MessageActions {
                    chat_id: CHAT,
                    message_id: MID,
                    can_read_date,
                    ..
                } => Some(*can_read_date),
                _ => None,
            })
            .unwrap()
    };
    assert!(
        select(&mut s),
        "genuine eligible ordinary outgoing read-time offer"
    );
    let l = grant(&mut s, 1, NOW);
    confirm(&mut s, 1, &l, schedule());
    reply(&mut s, "getChat", private);
    reply(&mut s, "getUser", person);
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    clock(&mut s, NOW + 1);
    let send = actual_native_request(&mut s, "sendMessage");
    wire_reply(&mut s, &send, retime_source(OLD_DATE));
    assert!(matches!(result(&s, 1, &l), Some(O::Scheduled { .. })));
    removal_native_list(&mut s, 1, vec![retime_source(OLD_DATE)]);
    let removal = removal_review(&mut s, false, 1);
    removal_wire(&mut s, false, &removal, 1);
    let native = actual_native_request(&mut s, "deleteMessages");
    let lookup = |s: &mut State, generation| {
        s.command(Command::MessageReadDate(D::Lookup {
            chat_id: CHAT,
            message_id: MID,
            generation,
        }));
    };
    lookup(&mut s, 1);
    assert!(s.events.iter().any(|e| matches!(e,Event::MessageReadDate(d)
        if d.generation==1&&d.result==DR::Unavailable)));
    assert!(!s.read_date_active());
    assert_eq!(count(&s, "getMessageReadDate"), 0);
    assert!(s.send_busy(CHAT));
    // The physically submitted removal still owns its exact native result.
    wire_reply(&mut s, &native, json!({"@type":"ok"}));
    let readback = actual_native_request(&mut s, "getChatScheduledMessages");
    wire_reply(
        &mut s,
        &readback,
        json!({"@type":"messages","total_count":0,"messages":[]}),
    );
    assert_eq!(removal_result(&s, &removal), Some(&SR::AcknowledgedRemoval));
    assert!(!s.send_busy(CHAT));
    assert!(select(&mut s), "fresh permission after native settlement");
    lookup(&mut s, 2);
    let msg = actual_native_request(&mut s, "getMessage");
    assert_eq!(msg["message_id"], MID);
    wire_reply(&mut s, &msg, outgoing.clone());
    let props = actual_native_request(&mut s, "getMessageProperties");
    wire_reply(
        &mut s,
        &props,
        json!({"@type":"messageProperties","can_get_read_date":true}),
    );
    let date = actual_native_request(&mut s, "getMessageReadDate");
    let received = outgoing["date"].as_i64().unwrap() + 4;
    wire_reply(
        &mut s,
        &date,
        json!({"@type":"messageReadDateRead","read_date":received}),
    );
    assert!(s.events.iter().any(|e| matches!(e,Event::MessageReadDate(d)
        if d.generation==2&&d.result==DR::Read(received))));
    lookup(&mut s, 3);
    assert!(s.events.iter().any(|e| matches!(e,Event::MessageReadDate(d)
        if d.generation==3&&d.result==DR::Unavailable)));
    assert_eq!(count(&s, "getMessageReadDate"), 0);
}
