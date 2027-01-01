use super::*;
use crate::forum::{
    ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as O,
};

fn chat_object() -> Value {
    json!({"@type":"chat","id":TEST_FORUM_CHAT,
        "type":{"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false},
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true},
        "block_list":null})
}
fn two_topics() -> State {
    let mut s = forum_fixture();
    begin_forum(&mut s, 1, "");
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![
                topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 3),
                topic_fixture(TEST_FORUM_CHAT, 2, "Closed", "88", 4),
                topic_fixture(TEST_FORUM_CHAT, 3, "Work", "77", 2),
            ],
            0,
            0,
            0,
        ),
    );
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 1), 2);
    assert!(s.events.iter().any(|e|matches!(e,Event::Forum(E::WriteAccess{key,generation:2,allowed:true}) if *key==K::forum(TEST_FORUM_CHAT,1))));
    s
}
fn submit(s: &mut State, topic: i32, generation: u64, operation: u64, revision: u64) {
    s.command(Command::Forum(F::SendText {
        key: K::forum(TEST_FORUM_CHAT, topic),
        generation,
        operation,
        draft_revision: revision,
        text: "Scoped 🦀 text".into(),
    }))
}
fn count(s: &State, method: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == method).count()
}
fn checked(s: &mut State, topic: i32) {
    let r = s.requests.iter().find(|q| q["@type"] == "getChat").unwrap();
    assert_eq!(r["chat_id"], TEST_FORUM_CHAT);
    reply(s, "getChat", chat_object());
    let r = s
        .requests
        .iter()
        .find(|q| q["@type"] == "getSupergroup")
        .unwrap();
    assert_eq!(r["supergroup_id"], TEST_FORUM_GROUP);
    reply(s, "getSupergroup", forum_group(true));
    let r = s
        .requests
        .iter()
        .find(|q| q["@type"] == "getForumTopic")
        .unwrap();
    assert_eq!(r["chat_id"], TEST_FORUM_CHAT);
    assert_eq!(r["forum_topic_id"], topic);
    reply(
        s,
        "getForumTopic",
        topic_fixture(TEST_FORUM_CHAT, topic, "Topic", "99", 1),
    );
}
fn sent_message(chat: i64, topic: Option<i32>, id: i64, pending: bool) -> Value {
    let mut m = topic_message(chat, topic, id, "Scoped 🦀 text");
    m["is_outgoing"] = json!(true);
    m["sending_state"] = if pending {
        json!({"@type":"messageSendingStatePending"})
    } else {
        Value::Null
    };
    m
}
fn success(s: &mut State, topic: Option<i32>, old: i64, id: i64) {
    s.consume(
        json!({"@type":"updateMessageSendSucceeded","old_message_id":old,
        "message":sent_message(TEST_FORUM_CHAT,topic,id,false)}),
    )
}
fn outcome(s: &State, op: u64) -> Option<(&K, u64, &O)> {
    s.events.iter().rev().find_map(|e| {
        if let Event::Forum(E::SendResult {
            key,
            operation,
            draft_revision,
            outcome,
        }) = e
        {
            (*operation == op).then_some((key, *draft_revision, outcome))
        } else {
            None
        }
    })
}
fn no_wire(s: &State) {
    assert_eq!(count(s, "sendMessage"), 0);
}
#[test]
fn exact_general_wire_and_early_native_terminal_never_ack_wrong_scope_or_id() {
    let mut s = two_topics();
    submit(&mut s, 1, 2, 1, 9);
    assert_eq!(count(&s, "getChat"), 1);
    submit(&mut s, 1, 2, 1, 9); // duplicate operation cannot clear it
    assert_eq!(count(&s, "getChat"), 1);
    no_wire(&s);
    checked(&mut s, 1);
    let wire = s
        .requests
        .iter()
        .find(|q| q["@type"] == "sendMessage")
        .unwrap();
    assert_eq!(
        wire["topic_id"],
        json!({"@type":"messageTopicForum","forum_topic_id":1})
    );
    assert_eq!(wire["chat_id"], TEST_FORUM_CHAT);
    assert_eq!(wire["options"]["paid_message_star_count"], 0);
    assert_eq!(wire["options"]["allow_paid_broadcast"], false);
    assert!(wire["reply_to"].is_null());
    assert_eq!(
        wire["input_message_content"]["text"]["text"],
        "Scoped 🦀 text"
    );
    assert_eq!(wire["input_message_content"]["text"]["entities"], json!([]));
    assert_eq!(wire["input_message_content"]["clear_draft"], false);
    success(&mut s, None, 701, 901);
    success(&mut s, Some(3), 701, 902);
    success(&mut s, Some(1), 702, 903);
    assert!(outcome(&s, 1).is_none());
    success(&mut s, Some(1), 701, 904);
    assert!(
        outcome(&s, 1).is_none(),
        "native terminal before correlated request is not enough"
    );
    reply(
        &mut s,
        "sendMessage",
        sent_message(TEST_FORUM_CHAT, Some(1), 701, true),
    );
    let (key, revision, done) = outcome(&s, 1).unwrap();
    assert_eq!(*key, K::forum(TEST_FORUM_CHAT, 1));
    assert_eq!(revision, 9);
    assert_eq!(done, &O::Delivered { message_id: 904 });
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
}
#[test]
fn submitted_topic_send_survives_switching_scope_and_reserves_whole_chat() {
    let mut s = two_topics();
    submit(&mut s, 1, 2, 1, 12);
    checked(&mut s, 1);
    reply(
        &mut s,
        "sendMessage",
        sent_message(TEST_FORUM_CHAT, Some(1), 711, true),
    );
    s.command(Command::Forum(F::BackToTopics {
        key: K::forum(TEST_FORUM_CHAT, 1),
        generation: 2,
    }));
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 3), 3);
    submit(&mut s, 3, 3, 2, 13);
    assert!(
        matches!(outcome(&s,2),Some((key,13,O::Failed(_))) if *key==K::forum(TEST_FORUM_CHAT,3))
    );
    assert_eq!(count(&s, "getChat"), 0);
    s.command(Command::Forum(F::Close {
        chat_id: TEST_FORUM_CHAT,
        directory_generation: 1,
    }));
    s.command(Command::SendText {
        chat_id: TEST_FORUM_CHAT,
        text: "Another ordinary message".into(),
    });
    no_wire(&s);
    success(&mut s, Some(3), 711, 920);
    success(&mut s, Some(1), 712, 921);
    assert!(s.send_busy(TEST_FORUM_CHAT));
    assert!(outcome(&s, 1).is_none());
    s.consume(
        json!({"@type":"updateMessageSendFailed","old_message_id":711,
        "message":sent_message(TEST_FORUM_CHAT,Some(1),711,true),
        "error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}),
    );
    assert!(
        matches!(outcome(&s,1),Some((key,12,O::Failed(_))) if *key==K::forum(TEST_FORUM_CHAT,1))
    );
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    s.command(Command::SendText {
        chat_id: TEST_FORUM_CHAT,
        text: "Ordinary message after terminal".into(),
    });
    assert_eq!(count(&s, "sendMessage"), 1);
}
#[test]
fn fresh_preflight_rejects_closed_paid_wrong_identity_and_invalid_member() {
    for phase in [
        "chat-right",
        "chat-target",
        "group-paid",
        "group-member",
        "group-missing-paid",
        "topic-closed",
        "topic-target",
        "topic-hidden",
    ] {
        let mut s = two_topics();
        submit(&mut s, 1, 2, 1, 1);
        let mut chat = chat_object();
        if phase == "chat-right" {
            chat["permissions"]["can_send_basic_messages"] = json!(false)
        }
        if phase == "chat-target" {
            chat["type"]["supergroup_id"] = json!(999)
        }
        reply(&mut s, "getChat", chat);
        if !phase.starts_with("chat") {
            let mut g = forum_group(true);
            if phase == "group-paid" {
                g["paid_message_star_count"] = json!(1)
            }
            if phase == "group-member" {
                g["status"] = json!({"@type":"chatMemberStatusLeft"})
            }
            if phase == "group-missing-paid" {
                g.as_object_mut().unwrap().remove("paid_message_star_count");
            }
            reply(&mut s, "getSupergroup", g);
            if phase.starts_with("topic") {
                let mut topic = topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 3);
                if phase == "topic-closed" {
                    topic["info"]["is_closed"] = json!(true)
                }
                if phase == "topic-target" {
                    topic["info"]["forum_topic_id"] = json!(3)
                }
                if phase == "topic-hidden" {
                    topic["info"]["is_hidden"] = json!(true)
                }
                reply(&mut s, "getForumTopic", topic);
            }
        }
        no_wire(&s);
        assert!(!s.send_busy(TEST_FORUM_CHAT), "{phase}");
        assert!(
            matches!(outcome(&s, 1), Some((_, 1, O::Failed(_)))),
            "{phase}"
        );
        submit(&mut s, 1, 2, 2, 2);
        assert!(matches!(outcome(&s, 2), Some((_, 2, O::Failed(_)))));
        assert_eq!(
            count(&s, "getChat"),
            0,
            "Fresh denial is latched until topic reselect"
        );
    }
}
#[test]
fn cached_closed_or_left_topic_and_stale_revision_cannot_start_check() {
    let mut s = two_topics();
    s.command(Command::Forum(F::BackToTopics {
        key: K::forum(TEST_FORUM_CHAT, 1),
        generation: 2,
    }));
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 2), 3);
    submit(&mut s, 2, 3, 1, 1);
    assert_eq!(count(&s, "getChat"), 0);
    s.command(Command::Forum(F::BackToTopics {
        key: K::forum(TEST_FORUM_CHAT, 2),
        generation: 3,
    }));
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 3), 4);
    submit(&mut s, 3, 3, 2, 1);
    submit(&mut s, 3, 4, 3, 0);
    let mut g = forum_group(true);
    g["status"] = json!({"@type":"chatMemberStatusLeft"});
    s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
    submit(&mut s, 3, 4, 4, 1);
    assert_eq!(count(&s, "getChat"), 0);
    assert!(s.events.iter().any(|e|matches!(e,Event::Forum(E::WriteAccess{key,generation:4,allowed:false})if *key==K::forum(TEST_FORUM_CHAT,3))));
    no_wire(&s);
}
#[test]
fn stale_scope_permission_or_auth_during_preflight_cancels_without_wire() {
    for change in [
        "scope",
        "permissions",
        "paid",
        "closed",
        "signout",
        "shutdown",
    ] {
        let mut s = two_topics();
        submit(&mut s, 1, 2, 1, 5);
        reply(&mut s, "getChat", chat_object());
        reply(&mut s, "getSupergroup", forum_group(true));
        match change {
            "scope"=>{s.command(Command::Forum(F::BackToTopics{key:K::forum(TEST_FORUM_CHAT,1),generation:2}));forum_select(&mut s,K::forum(TEST_FORUM_CHAT,3),3);}
            "permissions"=>s.consume(json!({"@type":"updateChatPermissions","chat_id":TEST_FORUM_CHAT,"permissions":{"can_send_basic_messages":false}})),
            "paid"=>{let mut g=forum_group(true);g["paid_message_star_count"]=json!(1);s.consume(json!({"@type":"updateSupergroup","supergroup":g}));}
            "closed"=>{let mut info=topic_fixture(TEST_FORUM_CHAT,1,"General","99",1)["info"].clone();info["is_closed"]=json!(true);s.consume(json!({"@type":"updateForumTopicInfo","info":info}));}
            "signout"=>s.command(Command::SignOut),
            "shutdown"=>s.interrupt_sign_out(),
            _=>unreachable!(),
        }
        assert!(
            matches!(outcome(&s, 1), Some((_, 5, O::Failed(_)))),
            "{change}"
        );
        reply(
            &mut s,
            "getForumTopic",
            topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 1),
        );
        no_wire(&s);
        assert!(!s.send_busy(TEST_FORUM_CHAT));
        if change == "signout" {
            submit(&mut s, 1, 2, 2, 6);
            assert!(matches!(outcome(&s, 2), Some((_, 6, O::Failed(_)))));
            no_wire(&s);
        }
    }
}
#[test]
fn unexpected_response_holds_reservation_and_definitive_error_releases_it_without_replay() {
    let mut s = two_topics();
    submit(&mut s, 1, 2, 1, 7);
    checked(&mut s, 1);
    reply(
        &mut s,
        "sendMessage",
        sent_message(TEST_FORUM_CHAT, Some(3), 701, true),
    );
    assert!(matches!(outcome(&s, 1), Some((_, 7, O::Unverified(_)))));
    success(&mut s, Some(1), 701, 950);
    assert!(s.send_busy(TEST_FORUM_CHAT));
    submit(&mut s, 1, 2, 2, 8);
    assert!(matches!(outcome(&s, 2), Some((_, 8, O::Failed(_)))));
    no_wire(&s);
    authorize(&mut s, "authorizationStateClosed");
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    let mut s = two_topics();
    submit(&mut s, 1, 2, 1, 1);
    checked(&mut s, 1);
    reply(
        &mut s,
        "sendMessage",
        json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}),
    );
    assert!(matches!(outcome(&s, 1), Some((_, 1, O::Failed(_)))));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    no_wire(&s);
}
#[test]
fn ordinary_chat_send_pending_refuses_topic_preflight_and_exact_deletion_is_unverified() {
    let mut s = forum_fixture();
    s.command(Command::SendText {
        chat_id: TEST_FORUM_CHAT,
        text: "Ordinary pending".into(),
    });
    assert_eq!(count(&s, "sendMessage"), 1);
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
    submit(&mut s, 1, 2, 1, 1);
    assert_eq!(count(&s, "getChat"), 0);
    assert!(matches!(outcome(&s, 1), Some((_, _, O::Failed(_)))));
    let mut s = two_topics();
    submit(&mut s, 1, 2, 1, 1);
    checked(&mut s, 1);
    reply(
        &mut s,
        "sendMessage",
        sent_message(TEST_FORUM_CHAT, Some(1), 704, true),
    );
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":TEST_FORUM_CHAT,"message_ids":[704],"from_cache":false}));
    assert!(matches!(outcome(&s, 1), Some((_, _, O::Unverified(_)))));
    assert!(s.send_busy(TEST_FORUM_CHAT));
    success(&mut s, Some(1), 704, 705);
    assert!(matches!(
        outcome(&s, 1),
        Some((_, _, O::Delivered { message_id: 705 }))
    ));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
}

#[test]
fn account_privacy_and_notifications_remain_independent_during_topic_text_preflight() {
    use crate::{
        privacy::{PrivacyCommand as P, PrivacyEvent as PE},
        settings::{SettingsCommand as S, SettingsEvent as SE},
    };
    let mut s = two_topics();
    submit(&mut s, 1, 2, 1, 5);
    s.command(Command::Settings(S::Browse { generation: 7 }));
    s.command(Command::Settings(S::Privacy {
        generation: 7,
        action: P::Read,
    }));
    assert_eq!(count(&s, "getUserPrivacySettingRules"), 3);
    for _ in 0..3 {
        reply(
            &mut s,
            "getUserPrivacySettingRules",
            json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowContacts"}]}),
        );
    }
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(
                e,
                Event::Settings(SE::Privacy {
                    generation: 7,
                    event: PE::Snapshot { result: Ok(_), .. }
                })
            ))
            .count(),
        3
    );
    s.command(Command::DesktopNotifications {
        generation: 4,
        enabled: true,
    });
    let q = s
        .requests
        .iter()
        .find(|q| q["@type"] == "setOption")
        .unwrap();
    assert_eq!(q["name"], "notification_group_count_max");
    reply(&mut s, "setOption", json!({"@type":"ok"}));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::DesktopNotificationConfig {
            generation: 4,
            enabled: true,
            result: Ok(())
        }
    )));
    assert!(s.forum.active() && s.send_busy(TEST_FORUM_CHAT));
    no_wire(&s);
    assert!(outcome(&s, 1).is_none());
    s.command(Command::Settings(S::Dismiss { generation: 7 }));
    checked(&mut s, 1);
    reply(
        &mut s,
        "sendMessage",
        sent_message(TEST_FORUM_CHAT, Some(1), 706, true),
    );
    success(&mut s, Some(1), 706, 707);
    assert!(
        matches!(outcome(&s,1),Some((key,5,O::Delivered{message_id:707}))if *key==K::forum(TEST_FORUM_CHAT,1))
    );
    assert!(!s.send_busy(TEST_FORUM_CHAT));
}

#[test]
fn scope_auth_or_rights_transition_after_preflight_removes_exact_queued_topic_write() {
    for change in ["scope", "permissions", "signout", "shutdown", "closed"] {
        let mut s = two_topics();
        submit(&mut s, 1, 2, 1, 11);
        checked(&mut s, 1);
        assert_eq!(count(&s, "sendMessage"), 1);
        let req = s
            .requests
            .iter()
            .find(|r| r["@type"] == "sendMessage")
            .unwrap()
            .clone();
        match change {
            "scope"=>s.command(Command::Forum(F::BackToTopics{key:K::forum(TEST_FORUM_CHAT,1),generation:2})),
            "permissions"=>s.consume(json!({"@type":"updateChatPermissions","chat_id":TEST_FORUM_CHAT,"permissions":{"can_send_basic_messages":false}})),
            "signout"=>s.command(Command::SignOut),
            "shutdown"=>s.interrupt_sign_out(),
            "closed"=>authorize(&mut s,"authorizationStateClosed"),
            _=>unreachable!()
        }
        no_wire(&s);
        assert!(!s.send_busy(TEST_FORUM_CHAT), "{change}");
        assert!(
            matches!(outcome(&s, 1), Some((_, 11, O::Failed(_)))),
            "{change}"
        );
        let before = s.events.len();
        let mut late = sent_message(TEST_FORUM_CHAT, Some(1), 709, true);
        late["@extra"] = req["@extra"].clone();
        s.consume(late);
        assert!(
            !s.events
                .iter()
                .skip(before)
                .any(|e| matches!(e, Event::Forum(E::SendResult { .. })))
        );
    }
}
