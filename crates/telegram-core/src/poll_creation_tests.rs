use super::*;
use crate::{PollCreationLimits, PollCreationOutcome as O, PollDraft};

const CHAT: i64 = 42;
fn chat(id: i64, target: Value, polls: bool) -> Value {
    json!({"@type":"chat","id":id,"title":"Poll target",
        "type":target,"block_list":null,"has_protected_content":false,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_polls":polls},
        "positions":[{"@type":"chatPosition","list":{"@type":"chatListMain"},"order":"500","is_pinned":false}]})
}
fn basic_chat(polls: bool) -> Value {
    chat(
        CHAT,
        json!({"@type":"chatTypeBasicGroup","basic_group_id":7}),
        polls,
    )
}
fn basic_group(status: Value) -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":status})
}
fn member() -> Value {
    json!({"@type":"chatMemberStatusMember"})
}
fn group_setup() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":basic_chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":basic_group(member())}));
    s.command(Command::OpenChat(CHAT));
    assert_eq!(s.access.can_send_polls(CHAT), Some(true));
    s
}
fn super_chat() -> Value {
    chat(
        CHAT,
        json!({"@type":"chatTypeSupergroup","supergroup_id":7}),
        true,
    )
}
fn super_group(
    channel: bool,
    forum: bool,
    direct: bool,
    paid: Option<i64>,
    status: Value,
) -> Value {
    let mut v = json!({"@type":"supergroup","id":7,"is_forum":forum,"is_channel":channel,"is_broadcast_group":false,
        "is_direct_messages_group":direct,"status":status});
    if let Some(p) = paid {
        v["paid_message_star_count"] = json!(p);
    }
    v
}
fn draft() -> PollDraft {
    PollDraft {
        quiz: None,
        question: "Best fruit? 🍎".into(),
        options: vec!["Apple".into(), "Pear".into()],
        is_anonymous: false,
        allows_multiple_answers: true,
        allows_revoting: true,
    }
}
fn limit(n: usize) -> Value {
    json!({"@type":"optionValueInteger","value":n.to_string()})
}
fn reqs(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|v| v["@type"] == typ).count()
}
fn open(s: &mut State, generation: u64, n: usize) -> PollCreationLimits {
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation,
    });
    assert_eq!(reqs(s, "getOption"), 1);
    reply(s, "getOption", limit(n));
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollCreationReady {
                chat_id,
                generation: g,
                result: Ok(l),
            } if *chat_id == CHAT && *g == generation => Some(l.clone()),
            _ => None,
        })
        .expect("creation grant")
}
fn confirm(s: &mut State, generation: u64, l: &PollCreationLimits, draft: PollDraft) {
    s.command(Command::CreatePoll {
        chat_id: CHAT,
        generation,
        token: l.token,
        draft,
    });
}
fn result<'a>(s: &'a State, generation: u64, l: &PollCreationLimits) -> Option<&'a O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::PollCreationResult {
            chat_id,
            generation: g,
            token,
            outcome,
        } if *chat_id == CHAT && *g == generation && *token == l.token => Some(outcome),
        _ => None,
    })
}
fn start_wire(s: &mut State, generation: u64, l: &PollCreationLimits, d: PollDraft) {
    confirm(s, generation, l, d);
    assert!(s.send_busy(CHAT));
    reply(s, "getOption", limit(l.max_options));
    reply(s, "getChat", basic_chat(true));
    reply(s, "getBasicGroup", basic_group(member()));
    assert_eq!(reqs(s, "sendMessage"), 1);
}
fn native_message(id: i64, l: &PollCreationLimits, d: &PollDraft, pending: bool) -> Value {
    let options: Vec<_> = d
        .options
        .iter()
        .enumerate()
        .map(|(i, t)| {
            json!({"@type":"pollOption","id":format!("opaque-{i}"),
        "text":{"@type":"formattedText","text":t,"entities":[]},"media":null,
        "voter_count":0,"vote_percentage":0,"is_chosen":false,"is_being_chosen":false})
        })
        .collect();
    json!({"@type":"message","id":id,"chat_id":CHAT,"date":123,"is_outgoing":true,"topic_id":null,
        "sending_state":if pending{json!({"@type":"messageSendingStatePending","sending_id":l.token})}else{Value::Null},
        "content":{"@type":"messagePoll","description":null,"media":null,"poll":{"@type":"poll","id":"404",
            "question":{"@type":"formattedText","text":d.question,"entities":[]},"options":options,"option_order":[],
            "type":if d.quiz.is_some(){json!({"@type":"pollTypeQuiz","correct_option_ids":[],"explanation":{"@type":"formattedText","text":"","entities":[]},"explanation_media":null})}else{json!({"@type":"pollTypeRegular"})},"is_anonymous":d.is_anonymous,
            "allows_multiple_answers":d.allows_multiple_answers,"allows_revoting":d.allows_revoting,
            "is_closed":false,"can_see_results":true,"total_voter_count":0,"members_only":false,"country_codes":[],
            "vote_restriction_reason":null}}})
}
fn succeeded(s: &mut State, old: i64, l: &PollCreationLimits, d: &PollDraft) {
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":native_message(old+1000,l,d,false)}))
}

#[test]
fn poll_creation_uses_exact_native_schema_and_only_terminal_owns_result() {
    let mut s = group_setup();
    let d = draft();
    let l = open(&mut s, 1, 12);
    assert_eq!(l.max_options, 12);
    assert!(!l.anonymous_only);
    assert!(!s.send_busy(CHAT) && reqs(&s, "sendMessage") == 0);
    start_wire(&mut s, 1, &l, d.clone());
    let q = s
        .requests
        .iter()
        .find(|q| q["@type"] == "sendMessage")
        .unwrap();
    assert_eq!(q["chat_id"], CHAT);
    assert!(q["topic_id"].is_null() && q["reply_to"].is_null());
    assert_eq!(q["options"]["sending_id"], l.token);
    assert_eq!(q["options"]["paid_message_star_count"], 0);
    assert_eq!(q["options"]["allow_paid_broadcast"], false);
    assert_eq!(q["options"]["only_preview"], false);
    let c = &q["input_message_content"];
    assert_eq!(c["@type"], "inputMessagePoll");
    assert_eq!(
        c["type"],
        json!({"@type":"inputPollTypeRegular","allow_adding_options":false})
    );
    assert_eq!(
        c["question"],
        json!({"@type":"formattedText","text":d.question,"entities":[]})
    );
    assert_eq!(
        c["options"][1],
        json!({"@type":"inputPollOption","text":{"@type":"formattedText","text":"Pear","entities":[]},"media":null})
    );
    assert!(c["description"].is_null() && c["media"].is_null());
    for field in [
        "members_only",
        "shuffle_options",
        "hide_results_until_closes",
        "is_closed",
    ] {
        assert_eq!(c[field], false);
    }
    assert_eq!(c["country_codes"], json!([]));
    assert_eq!(c["open_period"], 0);
    assert_eq!(c["close_date"], 0);
    assert_eq!(result(&s, 1, &l), None);
    assert!(s.view.rows.is_empty());
    reply(&mut s, "sendMessage", native_message(500, &l, &d, true));
    assert_eq!(result(&s, 1, &l), None);
    assert!(s.send_busy(CHAT));
    succeeded(&mut s, 501, &l, &d); // unrelated old id
    assert_eq!(result(&s, 1, &l), None);
    succeeded(&mut s, 500, &l, &d);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::Sent { chat_id: CHAT } | Event::SendFailed { chat_id: CHAT, .. }
    )));
}

#[test]
fn dynamic_limit_update_beats_stale_read_and_invalidates_review() {
    let mut s = group_setup();
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    s.consume(json!({"@type":"updateOption","name":"poll_answer_count_max","value":limit(3)}));
    reply(&mut s, "getOption", limit(12));
    let l = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollCreationReady { result: Ok(l), .. } => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(l.max_options, 3);
    confirm(&mut s, 1, &l, draft());
    s.consume(json!({"@type":"updateOption","name":"poll_answer_count_max","value":limit(1)}));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    reply(&mut s, "getOption", limit(3));
    assert_eq!(reqs(&s, "getChat"), 0);
    assert_eq!(reqs(&s, "sendMessage"), 0);
    let l = open(&mut s, 2, 1);
    let mut d = draft();
    d.options.truncate(1);
    start_wire(&mut s, 2, &l, d);
    assert_eq!(
        s.requests
            .iter()
            .find(|q| q["@type"] == "sendMessage")
            .unwrap()["input_message_content"]["options"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn validation_lengths_empty_options_controls_and_stale_tokens_fail_without_wire() {
    let mut s = group_setup();
    let mut invalid = vec![];
    let mut d = draft();
    d.question = "a".repeat(256);
    invalid.push(d);
    let mut d = draft();
    d.question = "   ".into();
    invalid.push(d);
    let mut d = draft();
    d.options.clear();
    invalid.push(d);
    let mut d = draft();
    d.options.push("Three".into());
    invalid.push(d);
    let mut d = draft();
    d.options[0] = "x".repeat(101);
    invalid.push(d);
    let mut d = draft();
    d.options[0] = "line\nfeed".into();
    invalid.push(d);
    for (i, d) in invalid.into_iter().enumerate() {
        let review_gen = i as u64 + 1;
        let l = open(&mut s, review_gen, 2);
        confirm(&mut s, review_gen, &l, d);
        assert!(matches!(result(&s, review_gen, &l), Some(O::Rejected(_))));
        assert_eq!(reqs(&s, "getOption"), 0);
        assert_eq!(reqs(&s, "sendMessage"), 0);
    }
    let l = open(&mut s, 20, 2);
    let l2 = open(&mut s, 21, 2);
    confirm(&mut s, 20, &l, draft());
    assert!(matches!(result(&s, 20, &l), Some(O::Rejected(_))));
    confirm(&mut s, 21, &l2, draft());
    assert_eq!(reqs(&s, "getOption"), 1);
    // Explicit cancellation only revokes prewire grant.
    s.command(Command::CancelPollCreation {
        chat_id: CHAT,
        generation: 21,
    });
    assert!(matches!(result(&s, 21, &l2), Some(O::Rejected(_))));
    reply(&mut s, "getOption", limit(2));
    assert_eq!(reqs(&s, "sendMessage"), 0);
}

#[test]
fn stale_permission_or_native_group_identity_never_sends() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    reply(&mut s, "getOption", limit(12));
    reply(&mut s, "getChat", basic_chat(true));
    s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_polls":false}}));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    reply(&mut s, "getBasicGroup", basic_group(member()));
    assert_eq!(reqs(&s, "sendMessage"), 0);

    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    reply(&mut s, "getOption", limit(12));
    let mut foreign = basic_chat(true);
    foreign["type"]["basic_group_id"] = json!(8);
    reply(&mut s, "getChat", foreign);
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert_eq!(reqs(&s, "sendMessage"), 0);
    let l = open(&mut s, 2, 12);
    confirm(&mut s, 2, &l, draft());
    reply(&mut s, "getOption", limit(12));
    reply(&mut s, "getChat", basic_chat(true));
    reply(
        &mut s,
        "getBasicGroup",
        basic_group(json!({"@type":"chatMemberStatusLeft"})),
    );
    assert!(matches!(result(&s, 2, &l), Some(O::Rejected(_))));
    assert_eq!(reqs(&s, "sendMessage"), 0);
}

#[test]
fn independent_poll_permission_and_channel_anonymity_paid_or_forum_fail_closed() {
    let mut s = group_setup();
    s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{"can_send_basic_messages":false,"can_send_polls":true}}));
    assert_eq!(s.access.can_send(CHAT), Some(false));
    assert_eq!(s.access.can_send_polls(CHAT), Some(true));
    s.publish_chats();
    assert_eq!(s.chats[&CHAT].can_send_polls, Some(true));

    let admin =
        json!({"@type":"chatMemberStatusAdministrator","rights":{"can_post_messages":true}});
    for g in [
        super_group(false, true, false, Some(0), member()),
        super_group(false, false, true, Some(0), member()),
        super_group(false, false, false, Some(1), member()),
        super_group(false, false, false, None, member()),
        super_group(true, false, false, Some(0), member()),
    ] {
        let mut s = ready();
        s.consume(json!({"@type":"updateNewChat","chat":super_chat()}));
        s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
        s.command(Command::OpenChat(CHAT));
        assert_ne!(s.access.can_send_polls(CHAT), Some(true));
        s.command(Command::RequestPollCreation {
            chat_id: CHAT,
            generation: 1,
        });
        assert_eq!(reqs(&s, "getOption"), 0);
    }
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":super_chat()}));
    let channel = super_group(true, false, false, Some(0), admin);
    s.consume(json!({"@type":"updateSupergroup","supergroup":channel.clone()}));
    s.command(Command::OpenChat(CHAT));
    let l = open(&mut s, 1, 12);
    assert!(l.anonymous_only);
    confirm(&mut s, 1, &l, draft()); // public channel poll disallowed
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    let l = open(&mut s, 2, 12);
    let mut d = draft();
    d.is_anonymous = true;
    confirm(&mut s, 2, &l, d);
    reply(&mut s, "getOption", limit(12));
    reply(&mut s, "getChat", super_chat());
    reply(&mut s, "getSupergroup", channel);
    assert_eq!(reqs(&s, "sendMessage"), 1);
}

#[test]
fn private_poll_only_self_or_verified_topicless_free_bot() {
    let private = chat(CHAT, json!({"@type":"chatTypePrivate","user_id":88}), true);
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":private.clone()}));
    s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":88,"type":{"@type":"userTypeRegular"}}}));
    s.command(Command::OpenChat(CHAT));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert_ne!(s.access.can_send_polls(CHAT), Some(true));
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(reqs(&s, "getOption"), 0);
    let bot = json!({"@type":"user","id":88,"type":{"@type":"userTypeBot","has_topics":false}});
    s.consume(json!({"@type":"updateUser","user":bot.clone()}));
    let l = open(&mut s, 2, 12);
    confirm(&mut s, 2, &l, draft());
    reply(&mut s, "getOption", limit(12));
    reply(&mut s, "getChat", private.clone());
    reply(&mut s, "getUser", bot);
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultUserHasPaidMessages"}),
    );
    assert!(matches!(result(&s, 2, &l), Some(O::Rejected(_))));
    assert_eq!(reqs(&s, "sendMessage"), 0);
    s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":88,"type":{"@type":"userTypeBot","has_topics":true}}}));
    assert_ne!(s.access.can_send_polls(CHAT), Some(true));
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"88"}}));
    s.consume(json!({"@type":"updateNewChat","chat":private.clone()}));
    s.command(Command::OpenChat(CHAT));
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    reply(&mut s, "getOption", limit(12));
    reply(&mut s, "getChat", private);
    assert_eq!(reqs(&s, "sendMessage"), 1);
}

#[test]
fn shared_busy_and_early_terminal_never_clear_unrelated_draft() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let d = draft();
    confirm(&mut s, 1, &l, d.clone());
    confirm(&mut s, 1, &l, d.clone()); // no duplicate terminal or request
    assert_eq!(reqs(&s, "getOption"), 1);
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "Separate text".into(),
    });
    assert_eq!(reqs(&s, "sendMessage"), 0);
    assert!(result(&s, 1, &l).is_none());
    reply(&mut s, "getOption", limit(12));
    reply(&mut s, "getChat", basic_chat(true));
    reply(&mut s, "getBasicGroup", basic_group(member()));
    succeeded(&mut s, 77, &l, &d); // not on the wire: must not own this request
    assert!(result(&s, 1, &l).is_none());
    let sent = dispatch(&mut s, "sendMessage");
    succeeded(&mut s, 88, &l, &d); // actual early exact ID later proven by native response
    assert!(result(&s, 1, &l).is_none());
    wire_reply(&mut s, &sent, native_message(88, &l, &d, true));
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(e, Event::PollCreationResult { .. }))
            .count(),
        1
    );

    let mut s = group_setup();
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "Already sending".into(),
    });
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    assert_eq!(reqs(&s, "getOption"), 0);
    assert_eq!(reqs(&s, "sendMessage"), 1);
}

#[test]
fn native_false_success_and_uncertain_delivery_keep_target_reservation() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let d = draft();
    start_wire(&mut s, 1, &l, d.clone());
    let mut wrong = native_message(55, &l, &d, true);
    wrong["sending_state"]["sending_id"] = json!(99999);
    reply(&mut s, "sendMessage", wrong);
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    succeeded(&mut s, 55, &l, &d);
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 2,
    });
    assert_eq!(reqs(&s, "getOption"), 0);

    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    start_wire(&mut s, 1, &l, d.clone());
    reply(&mut s, "sendMessage", native_message(42, &l, &d, true));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[42],"is_permanent":true,"from_cache":false}));
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    succeeded(&mut s, 42, &l, &d);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
}

#[test]
fn prewire_scope_change_and_submitted_poll_survives_chat_switch() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    s.command(Command::OpenChat(99));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    reply(&mut s, "getOption", limit(12));
    assert_eq!(reqs(&s, "sendMessage"), 0);
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let d = draft();
    start_wire(&mut s, 1, &l, d.clone());
    let sent = dispatch(&mut s, "sendMessage");
    s.command(Command::OpenChat(99));
    s.command(Command::CancelPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    wire_reply(&mut s, &sent, native_message(55, &l, &d, true));
    assert!(s.send_busy(CHAT) && result(&s, 1, &l).is_none());
    succeeded(&mut s, 55, &l, &d);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
}

#[test]
fn fresh_group_role_uses_fresh_chat_defaults_not_old_cached_admin_rights() {
    let mut s = group_setup();
    s.consume(json!({"@type":"updateBasicGroup","basic_group":basic_group(json!({"@type":"chatMemberStatusAdministrator","rights":{}}))}));
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    reply(&mut s, "getOption", limit(12));
    // Cached role was administrator, so the fresh default can be false;
    // the next native role response must use that *same* fresh default.
    reply(&mut s, "getChat", basic_chat(false));
    reply(&mut s, "getBasicGroup", basic_group(member()));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert_eq!(reqs(&s, "sendMessage"), 0);
}

#[test]
fn explicit_unknown_option_and_secret_or_unknown_scope_never_offer_review() {
    let mut s = group_setup();
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 1,
    });
    reply(&mut s, "getOption", json!({"@type":"optionValueEmpty"}));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::PollCreationReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    for (generation, value) in [(2, 0), (3, 129)] {
        s.command(Command::RequestPollCreation {
            chat_id: CHAT,
            generation,
        });
        reply(&mut s, "getOption", limit(value));
        assert!(s.events.iter().any(
            |e| matches!(e,Event::PollCreationReady{generation:g,result:Err(_),..}if *g==generation)
        ));
    }
    s.consume(json!({"@type":"updateNewChat","chat":chat(CHAT,json!({"@type":"chatTypeSecret","secret_chat_id":7,"user_id":8}),true)}));
    s.command(Command::RequestPollCreation {
        chat_id: CHAT,
        generation: 4,
    });
    assert_eq!(reqs(&s, "getOption"), 0);
    assert_eq!(reqs(&s, "sendMessage"), 0);
}

#[test]
fn definitive_native_poll_failure_is_scoped_and_releases_only_its_reservation() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let d = draft();
    start_wire(&mut s, 1, &l, d.clone());
    reply(&mut s, "sendMessage", native_message(17, &l, &d, true));
    let mut m = native_message(17, &l, &d, false);
    m["sending_state"] = json!({"@type":"messageSendingStateFailed","error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}});
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":17,"message":m,"error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert!(!s.send_busy(CHAT));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::SendFailed { chat_id: CHAT, .. } | Event::Sent { chat_id: CHAT }
    )));

    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    start_wire(&mut s, 1, &l, d.clone());
    reply(&mut s, "sendMessage", native_message(17, &l, &d, true));
    let m = native_message(17, &l, &d, false);
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":17,"message":m}));
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    succeeded(&mut s, 17, &l, &d);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
}

#[test]
fn signout_and_forum_invalidate_preflight_with_exact_typed_results() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    s.command(Command::SignOut);
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    reply(&mut s, "getOption", limit(12));
    assert_eq!(reqs(&s, "sendMessage"), 0);
    // Ordinary root supergroup becomes a forum while the native preflight
    // was outstanding. Topic browsing is distinct and cannot restore it.
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":super_chat()}));
    s.consume(json!({"@type":"updateSupergroup","supergroup":super_group(false,false,false,Some(0),member())}));
    s.command(Command::OpenChat(CHAT));
    let l = open(&mut s, 1, 12);
    confirm(&mut s, 1, &l, draft());
    s.consume(json!({"@type":"updateSupergroup","supergroup":super_group(false,true,false,Some(0),member())}));
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    s.command(Command::Forum(crate::forum::ForumCommand::Browse {
        chat_id: CHAT,
        generation: 1,
        query: "".into(),
    }));
    assert!(s.forum.active());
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
    reply(&mut s, "getOption", limit(12));
    assert_eq!(reqs(&s, "sendMessage"), 0);
}

#[test]
fn exact_queued_poll_creation_is_revoked_before_wire_for_every_scope_permission_or_limit_change() {
    for change in [
        "scope",
        "permission",
        "block",
        "option",
        "settings",
        "cancel",
        "signout",
        "auth",
        "shutdown",
        "closed",
    ] {
        let mut s = group_setup();
        let l = open(&mut s, 1, 12);
        let d = draft();
        start_wire(&mut s, 1, &l, d.clone());
        let request = s
            .requests
            .iter()
            .find(|r| r["@type"] == "sendMessage")
            .unwrap()
            .clone();
        // A wrong generation must not revoke this creation's reservation.
        s.command(Command::CancelPollCreation {
            chat_id: CHAT,
            generation: 2,
        });
        assert_eq!(reqs(&s, "sendMessage"), 1);
        match change {
            "scope"=>s.command(Command::OpenChat(99)),
            "permission"=>s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{"can_send_basic_messages":true,"can_send_polls":false}})),
            "block"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT,"block_list":{"@type":"blockListMain"}})),
            "option"=>s.consume(json!({"@type":"updateOption","name":"poll_answer_count_max","value":limit(20)})),
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "cancel"=>s.command(Command::CancelPollCreation{chat_id:CHAT,generation:1}),
            "signout"=>s.command(Command::SignOut),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "shutdown"=>s.interrupt_sign_out(),
            "closed"=>authorize(&mut s,"authorizationStateClosed"),
            _=>unreachable!(),
        }
        assert_eq!(reqs(&s, "sendMessage"), 0, "{change}");
        assert!(!s.send_busy(CHAT), "{change}");
        assert!(
            matches!(result(&s, 1, &l), Some(O::Rejected(_))),
            "{change}"
        );
        // The removed exact native extra is not consumable later.
        wire_reply(&mut s, &request, native_message(77, &l, &d, true));
        succeeded(&mut s, 77, &l, &d);
        assert!(
            matches!(result(&s, 1, &l), Some(O::Rejected(_))),
            "{change}"
        );
        assert_eq!(
            s.events
                .iter()
                .filter(|e| matches!(e,Event::PollCreationResult{token,..}if *token==l.token))
                .count(),
            1,
            "{change}"
        );
    }
}

#[test]
fn terminal_before_dispatch_is_never_owned_even_when_future_local_id_matches() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let d = draft();
    start_wire(&mut s, 1, &l, d.clone());
    succeeded(&mut s, 77, &l, &d);
    let sent = dispatch(&mut s, "sendMessage");
    wire_reply(&mut s, &sent, native_message(77, &l, &d, true));
    assert!(result(&s, 1, &l).is_none() && s.send_busy(CHAT));
    succeeded(&mut s, 77, &l, &d);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
}

#[test]
fn dispatched_poll_survives_option_auth_and_permission_changes_and_conflicting_early_updates() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let d = draft();
    start_wire(&mut s, 1, &l, d.clone());
    let sent = dispatch(&mut s, "sendMessage");
    s.consume(json!({"@type":"updateOption","name":"poll_answer_count_max","value":limit(1)}));
    s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{"can_send_polls":false}}));
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert!(result(&s, 1, &l).is_none() && s.send_busy(CHAT));
    succeeded(&mut s, 77, &l, &d);
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":77,"message":native_message(77,&l,&d,false),"error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    wire_reply(&mut s, &sent, native_message(77, &l, &d, true));
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    succeeded(&mut s, 77, &l, &d);
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
}

fn ordinary_forum_chat() -> Value {
    chat(
        TEST_FORUM_CHAT,
        json!({"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false}),
        true,
    )
}
fn forum_policy(s: &mut State, is_forum: bool) {
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(is_forum)}));
}
fn open_forum_poll_review(s: &mut State, generation: u64) -> PollCreationLimits {
    s.command(Command::RequestPollCreation {
        chat_id: TEST_FORUM_CHAT,
        generation,
    });
    reply(s, "getOption", limit(12));
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollCreationReady {
                chat_id,
                generation: g,
                result: Ok(l),
            } if *chat_id == TEST_FORUM_CHAT && *g == generation => Some(l.clone()),
            _ => None,
        })
        .unwrap()
}
fn check_forum_poll(s: &mut State, l: &PollCreationLimits, d: &PollDraft) {
    s.command(Command::CreatePoll {
        chat_id: TEST_FORUM_CHAT,
        generation: 1,
        token: l.token,
        draft: d.clone(),
    });
    reply(s, "getOption", limit(12));
    reply(s, "getChat", ordinary_forum_chat());
    reply(s, "getSupergroup", forum_group(false));
}
fn load_writable_topic(s: &mut State) {
    begin_forum(s, 1, "");
    reply(
        s,
        "getForumTopics",
        topic_page(
            vec![topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 1)],
            0,
            0,
            0,
        ),
    );
    forum_select(
        s,
        crate::forum::ConversationKey::forum(TEST_FORUM_CHAT, 1),
        2,
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Forum(crate::forum::ForumEvent::WriteAccess { allowed: true, .. })
    )));
}
fn topic_send(s: &mut State, operation: u64) {
    s.command(Command::Forum(crate::forum::ForumCommand::SendText {
        key: crate::forum::ConversationKey::forum(TEST_FORUM_CHAT, 1),
        generation: 2,
        operation,
        draft_revision: 1,
        text: "Scoped topic text".into(),
    }));
}
fn native_poll_in_original_chat(
    id: i64,
    l: &PollCreationLimits,
    d: &PollDraft,
    pending: bool,
) -> Value {
    let mut m = native_message(id, l, d, pending);
    m["chat_id"] = json!(TEST_FORUM_CHAT);
    m
}

#[test]
fn queued_creation_does_not_cross_native_change_to_forum_permissions() {
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":ordinary_forum_chat()}));
    forum_policy(&mut s, false);
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    let l = open_forum_poll_review(&mut s, 1);
    check_forum_poll(&mut s, &l, &draft());
    assert_eq!(reqs(&s, "sendMessage"), 1);
    forum_policy(&mut s, true);
    assert_eq!(reqs(&s, "sendMessage"), 0);
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    assert_ne!(s.access.can_send_polls(TEST_FORUM_CHAT), Some(true));
    assert!(s.events.iter().any(|e|matches!(e,Event::PollCreationResult{chat_id,generation:1,token,outcome:O::Rejected(_)}if *chat_id==TEST_FORUM_CHAT&&*token==l.token)));
    load_writable_topic(&mut s);
    topic_send(&mut s, 1);
    assert_eq!(reqs(&s, "getChat"), 1); // only verified topic text can now reserve
}

#[test]
fn dispatched_poll_and_topic_text_each_own_same_chat_reservation_across_scope_change() {
    use crate::forum::{ForumEvent as E, TopicSendOutcome as T};
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":ordinary_forum_chat()}));
    forum_policy(&mut s, false);
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    let l = open_forum_poll_review(&mut s, 1);
    let d = draft();
    check_forum_poll(&mut s, &l, &d);
    let poll_request = dispatch(&mut s, "sendMessage");
    forum_policy(&mut s, true);
    load_writable_topic(&mut s);
    assert!(s.send_busy(TEST_FORUM_CHAT));
    topic_send(&mut s, 1);
    assert_eq!(reqs(&s, "getChat"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Forum(E::SendResult {
            operation: 1,
            outcome: T::Failed(_),
            ..
        })
    )));
    // Native terminal for this exact ordinary poll settles its owner even
    // while a forum topic is displayed; it cannot settle the topic draft.
    wire_reply(
        &mut s,
        &poll_request,
        native_poll_in_original_chat(77, &l, &d, true),
    );
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":77,"message":native_poll_in_original_chat(1077,&l,&d,false)}));
    assert!(s.events.iter().any(|e|matches!(e,Event::PollCreationResult{chat_id,generation:1,token,outcome:O::Sent}if *chat_id==TEST_FORUM_CHAT&&*token==l.token)));
    assert!(!s.send_busy(TEST_FORUM_CHAT));

    // Reverse: a physically dispatched topic send still owns the chat
    // after a capability change back to an ordinary supergroup.
    topic_send(&mut s, 2);
    reply(&mut s, "getChat", ordinary_forum_chat());
    reply(&mut s, "getSupergroup", forum_group(true));
    reply(
        &mut s,
        "getForumTopic",
        topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 1),
    );
    let topic_request = dispatch(&mut s, "sendMessage");
    forum_policy(&mut s, false);
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    assert!(s.send_busy(TEST_FORUM_CHAT));
    s.command(Command::RequestPollCreation {
        chat_id: TEST_FORUM_CHAT,
        generation: 2,
    });
    assert_eq!(reqs(&s, "getOption"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::PollCreationReady {
            generation: 2,
            result: Err(_),
            ..
        }
    )));
    let mut m = topic_message(TEST_FORUM_CHAT, Some(1), 71, "Scoped topic text");
    m["is_outgoing"] = json!(true);
    m["sending_state"] = json!({"@type":"messageSendingStatePending"});
    wire_reply(&mut s, &topic_request, m.clone());
    // Same old id but a different native content/scope is not delivery.
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":71,"message":native_poll_in_original_chat(1071,&l,&d,false)}));
    assert!(s.send_busy(TEST_FORUM_CHAT));
    m["id"] = json!(1071);
    m["sending_state"] = Value::Null;
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":71,"message":m}));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Forum(E::SendResult {
            operation: 2,
            outcome: T::Delivered { message_id: 1071 },
            ..
        })
    )));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    let _new = open_forum_poll_review(&mut s, 3);
}

#[test]
fn closed_test_dc_worker_releases_only_its_old_poll_ownership_and_ignores_stale_replies() {
    let mut s = State::new(
        Options {
            dc: crate::DcMode::Test,
            api_id: 123,
            api_hash: "f".repeat(32),
            data_dir: "/tmp/not-used-test-dc".into(),
        },
        crate::storage::DatabaseKey::test_key(),
    );
    authorize(&mut s, "authorizationStateReady");
    s.consume(json!({"@type":"updateNewChat","chat":basic_chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":basic_group(member())}));
    s.command(Command::OpenChat(CHAT));
    let l = open(&mut s, 1, 12);
    let d = draft();
    start_wire(&mut s, 1, &l, d.clone());
    let sent = dispatch(&mut s, "sendMessage");
    authorize(&mut s, "authorizationStateClosed");
    assert!(matches!(result(&s, 1, &l), Some(O::Unverified(_))));
    assert!(!s.send_busy(CHAT));
    let events = s
        .events
        .iter()
        .filter(|e| matches!(e,Event::PollCreationResult{token,..}if *token==l.token))
        .count();
    wire_reply(&mut s, &sent, native_message(81, &l, &d, true));
    succeeded(&mut s, 81, &l, &d);
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(e,Event::PollCreationResult{token,..}if *token==l.token))
            .count(),
        events
    );

    // The production lane has its own worker, authority and native request
    // queue. No earlier test-lane review or queued JSON can authorize it.
    let mut production = group_setup();
    production.command(Command::CreatePoll {
        chat_id: CHAT,
        generation: 1,
        token: l.token,
        draft: d,
    });
    assert!(matches!(result(&production, 1, &l), Some(O::Rejected(_))));
    assert_eq!(reqs(&production, "getOption"), 0);
    assert_eq!(reqs(&production, "sendMessage"), 0);
    assert!(!production.send_busy(CHAT));
}

#[test]
fn exact_quiz_creation_sends_reviewed_original_positions_and_hides_local_correctness() {
    let mut s = group_setup();
    let l = open(&mut s, 1, 12);
    let mut d = draft();
    d.options = vec!["Third".into(), "First".into(), "Second".into()];
    d.allows_multiple_answers = false; // correct options are independent of vote multiplicity
    d.quiz = Some(crate::PollQuizDraft {
        correct_option_ids: vec![0, 2],
        explanation: "Explanation\nSecond line".into(),
    });
    start_wire(&mut s, 1, &l, d.clone());
    let req = s
        .requests
        .iter()
        .find(|v| v["@type"] == "sendMessage")
        .unwrap();
    assert_eq!(
        req["input_message_content"]["type"],
        json!({
            "@type":"inputPollTypeQuiz","correct_option_ids":[0,2],
            "explanation":{"@type":"formattedText","text":"Explanation\nSecond line","entities":[]},
            "explanation_media":null
        })
    );
    assert_eq!(
        req["input_message_content"]["options"][0]["text"]["text"],
        "Third"
    );
    let pending = native_message(81, &l, &d, true);
    assert_eq!(
        pending["content"]["poll"]["type"]["correct_option_ids"],
        json!([])
    );
    reply(&mut s, "sendMessage", pending);
    assert!(s.send_busy(CHAT) && result(&s, 1, &l).is_none());
    let mut sent = native_message(1081, &l, &d, false);
    sent["content"]["poll"]["can_see_results"] = json!(false);
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":81,"message":sent}));
    assert_eq!(result(&s, 1, &l), Some(&O::Sent));
    let p = s.view.rows[&1081].poll.as_ref().unwrap();
    assert!(
        p.is_quiz && p.explanation.is_none() && p.options.iter().all(|o| o.is_correct.is_none())
    );
}

#[test]
fn invalid_quiz_correct_indices_and_explanation_never_reach_native_send() {
    let mut s = group_setup();
    let invalid = [
        (vec![], "".into()),
        (vec![1, 1], "".into()),
        (vec![1, 0], "".into()),
        (vec![2], "".into()),
        (vec![0], "x".repeat(201)),
        (vec![0], "a\nb\nc\nd".into()),
        (vec![0], "a\tb".into()),
    ];
    for (i, (indices, explanation)) in invalid.into_iter().enumerate() {
        let generation = i as u64 + 1;
        let l = open(&mut s, generation, 12);
        let mut d = draft();
        d.quiz = Some(crate::PollQuizDraft {
            correct_option_ids: indices,
            explanation,
        });
        confirm(&mut s, generation, &l, d);
        assert!(matches!(result(&s, generation, &l), Some(O::Rejected(_))));
        assert_eq!(reqs(&s, "getOption"), 0);
        assert_eq!(reqs(&s, "sendMessage"), 0);
    }
}

#[test]
fn quiz_review_and_submitted_creation_block_same_chat_typing_without_automatic_resumption() {
    use crate::typing::Permit;
    use std::time::{Duration, Instant};
    let mut s = group_setup();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let now = Instant::now();
    let permit = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 1, &permit, now);
    assert_eq!(typing_requests(&s).len(), 1);
    let original = typing_requests(&s)[0].clone();
    let l = open(&mut s, 1, 12);
    assert!(!permit.is_allowed() && typing_requests(&s).is_empty());
    assert!(!s.allow_native_typing_dispatch(&original, now));
    let denied = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 2, &denied, now + Duration::from_secs(5));
    assert!(!denied.is_allowed() && typing_requests(&s).is_empty());
    let mut d = draft();
    d.quiz = Some(crate::PollQuizDraft {
        correct_option_ids: vec![1],
        explanation: "Explanation".into(),
    });
    start_wire(&mut s, 1, &l, d);
    let request = dispatch(&mut s, "sendMessage");
    let denied = Permit::new();
    typing_pulse(&mut s, 1, CHAT, 3, &denied, now + Duration::from_secs(6));
    assert!(!denied.is_allowed() && typing_requests(&s).is_empty());
    wire_reply(
        &mut s,
        &request,
        json!({"@type":"error","code":400,"message":"Quiz rejected"}),
    );
    assert!(matches!(result(&s, 1, &l), Some(O::Rejected(_))));
    assert!(typing_requests(&s).is_empty());
    typing_pulse(
        &mut s,
        1,
        CHAT,
        4,
        &Permit::new(),
        now + Duration::from_secs(7),
    );
    let native = dispatch_typing(&mut s, now + Duration::from_secs(7));
    assert_eq!(native.len(), 1);
    assert!(positive_typing(&native[0]) && native[0]["chat_id"] == CHAT);
}
