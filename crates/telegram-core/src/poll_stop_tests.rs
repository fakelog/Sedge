use super::*;
use crate::PollStopOutcome as O;

fn stop_msg(chat: i64, id: i64, body: Value) -> Value {
    let mut m = message_poll(chat, id, body);
    m["is_outgoing"] = json!(true);
    m["is_channel_post"] = json!(false);
    m["sending_state"] = Value::Null;
    m["scheduling_state"] = Value::Null;
    m["paid_message_star_count"] = json!(0);
    m["is_paid_star_suggested_post"] = json!(false);
    m["is_paid_gram_suggested_post"] = json!(false);
    m["ephemeral_message_id"] = json!(0);
    m["self_destruct_type"] = Value::Null;
    m["self_destruct_in"] = json!(0.0);
    m
}
fn stop_chat(s: &mut State, chat: i64, group: i64) {
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":chat,"title":"Stop fixture","block_list":null,
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":group},
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":false,"can_send_polls":false}}}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":group,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}}));
}
fn stop_setup(body: Value, copies: bool) -> State {
    let mut s = ready();
    stop_chat(&mut s, 42, 7);
    stop_chat(&mut s, 50, 8);
    s.command(Command::OpenChat(42));
    let mut rows = vec![stop_msg(42, 100, body.clone())];
    if copies {
        rows.push(stop_msg(42, 101, body));
    }
    history(&mut s, rows);
    s
}
fn properties(can_edit: bool) -> Value {
    json!({"@type":"messageProperties","can_be_edited":can_edit})
}
fn request_stop(s: &mut State, id: i64, generation: u64) -> u64 {
    let p = poll(s, id);
    s.command(Command::RequestPollStop {
        chat_id: s.view.chat,
        message_id: id,
        poll_id: p.id,
        revision: p.revision,
        generation,
    });
    p.revision
}
fn ready_stop(s: &mut State, body: Value, generation: u64) -> (u64, u64) {
    let rev = request_stop(s, 100, generation);
    reply(s, "getMessage", stop_msg(42, 100, body));
    reply(s, "getMessageProperties", properties(true));
    let token = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollStopReady {
                chat_id: 42,
                message_id: 100,
                poll_id,
                revision,
                generation: g,
                result: Ok(t),
            } if poll_id == POLL_ID && *revision == rev && *g == generation => Some(*t),
            _ => None,
        })
        .expect("exact native stop grant");
    (rev, token)
}
fn confirm_stop(s: &mut State, rev: u64, token: u64, generation: u64) {
    s.command(Command::ConfirmPollStop {
        chat_id: 42,
        message_id: 100,
        poll_id: POLL_ID.into(),
        revision: rev,
        generation,
        token,
    })
}
fn prepare_wire(s: &mut State, body: Value, generation: u64) -> (u64, u64) {
    let (rev, token) = ready_stop(s, body.clone(), generation);
    assert!(poll(s, 100).may_request_stop && !poll(s, 100).pending);
    confirm_stop(s, rev, token, generation);
    assert!(poll(s, 100).pending && !poll(s, 100).may_request_stop);
    reply(s, "getMessage", stop_msg(42, 100, body));
    reply(s, "getMessageProperties", properties(true));
    assert_eq!(count(s, "stopPoll"), 1);
    (rev, token)
}
fn result(s: &State, token: u64) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::PollStopResult {
            token: t, outcome, ..
        } if *t == token => Some(outcome),
        _ => None,
    })
}
fn closed(mut body: Value) -> Value {
    body["poll"]["is_closed"] = json!(true);
    body["poll"]["vote_restriction_reason"] = json!({"@type":"pollVoteRestrictionReasonClosed"});
    body
}
fn quiz(visible: bool) -> Value {
    let mut c = content_poll(&[], visible, false, false);
    c["poll"]["type"] = json!({"@type":"pollTypeQuiz","correct_option_ids":[1],
        "explanation":{"@type":"formattedText","text":"Hidden solution","entities":[]},"explanation_media":null});
    c
}

#[test]
fn stop_is_distinct_native_edit_permission_review_and_requires_second_fresh_confirmation() {
    let initial = content_poll(&[], true, false, true);
    let mut s = stop_setup(initial.clone(), false);
    assert_eq!(s.access.can_send(42), Some(false));
    assert_eq!(s.access.can_send_polls(42), Some(false));
    assert!(poll(&s, 100).may_request_stop);
    let rev = request_stop(&mut s, 100, 1);
    assert!(!poll(&s, 100).pending);
    reply(&mut s, "getMessage", stop_msg(42, 100, initial.clone()));
    reply(&mut s, "getMessageProperties", properties(false));
    assert!(s.events.iter().any(|e|matches!(e,Event::PollStopReady{chat_id:42,message_id:100,revision:r,generation:1,result:Err(_),..}if *r==rev)));
    assert_eq!(count(&s, "stopPoll"), 0);
    let (rev, token) = ready_stop(&mut s, initial.clone(), 2);
    assert!(!poll(&s, 100).pending);
    assert_eq!(count(&s, "stopPoll"), 0);
    confirm_stop(&mut s, rev, token + 1, 2); // wrong token cannot mutate
    assert_eq!(count(&s, "getMessage"), 0);
    confirm_stop(&mut s, rev, token, 2);
    assert!(poll(&s, 100).pending);
    reply(&mut s, "getMessage", stop_msg(42, 100, initial.clone()));
    reply(&mut s, "getMessageProperties", properties(false));
    assert!(matches!(result(&s, token), Some(O::Rejected(_))));
    assert!(!poll(&s, 100).pending && !poll(&s, 100).is_closed);
    assert_eq!(count(&s, "stopPoll"), 0);
    let (_, token) = prepare_wire(&mut s, initial, 3);
    let q = s
        .requests
        .iter()
        .find(|r| r["@type"] == "stopPoll")
        .unwrap();
    assert_eq!(q["chat_id"], 42);
    assert_eq!(q["message_id"], 100);
    assert!(q["reply_markup"].is_null());
    assert_eq!(result(&s, token), None);
}

#[test]
fn native_optimistic_closed_quiz_never_leaks_answers_or_closure_before_ok_and_fresh_origin() {
    let initial = quiz(false);
    let mut s = stop_setup(initial.clone(), true);
    let (_, token) = prepare_wire(&mut s, initial.clone(), 1);
    let sent = dispatch(&mut s, "stopPoll");
    let mut optimistic = closed(quiz(true));
    optimistic["poll"]["options"][1]["voter_count"] = json!(99);
    update(&mut s, 42, 100, optimistic.clone());
    update(&mut s, 42, 101, optimistic.clone());
    for id in [100, 101] {
        let p = poll(&s, id);
        assert!(p.pending && !p.is_closed && !p.can_vote && !p.may_request_stop);
        assert!(
            p.explanation.is_none()
                && p.options
                    .iter()
                    .all(|o| o.is_correct.is_none() && o.voter_count.is_none())
        );
    }
    // Forwarded copy appears from history in another chat while native
    // optimistic closed state is in flight: sanitize even without old row.
    s.command(Command::OpenChat(50));
    history(&mut s, vec![stop_msg(50, 900, optimistic.clone())]);
    let p = poll(&s, 900);
    assert!(p.pending && !p.is_closed && p.explanation.is_none());
    assert!(
        p.options
            .iter()
            .all(|o| o.is_correct.is_none() && o.voter_count.is_none())
    );
    submit(&mut s, 900, &["opaque-a"]);
    assert_eq!(count(&s, "getMessage"), 0);
    wire_reply(&mut s, &sent, json!({"@type":"ok"}));
    assert!(result(&s, token).is_none() && poll(&s, 900).pending && !poll(&s, 900).is_closed);
    // Responses can be out of order. A copy alone does not prove origin.
    let copy_idx = s
        .requests
        .iter()
        .position(|r| r["@type"] == "getMessage" && r["chat_id"] == 50)
        .unwrap();
    let copy_request = s.requests.remove(copy_idx);
    wire_reply(
        &mut s,
        &copy_request,
        stop_msg(50, 900, closed(quiz(false))),
    );
    assert!(result(&s, token).is_none() && !poll(&s, 900).is_closed);
    reply(&mut s, "getMessage", stop_msg(42, 100, optimistic));
    assert_eq!(result(&s, token), Some(&O::Closed));
    let p = poll(&s, 900);
    assert!(p.is_closed && !p.pending && !p.can_vote && !p.may_request_stop);
    assert!(p.explanation.is_none() && p.options.iter().all(|o| o.is_correct.is_none()));
    // A late old cache snapshot cannot reopen the globally verified poll.
    s.command(Command::OpenChat(42));
    history(&mut s, vec![stop_msg(42, 100, initial)]);
    assert!(poll(&s, 100).is_closed && !poll(&s, 100).may_request_stop);
}

#[test]
fn stop_error_or_mismatched_exact_refresh_is_unverified_never_closed_or_retryable() {
    for response in ["error", "wrong", "open", "malformed"] {
        let initial = content_poll(&[], true, false, true);
        let mut s = stop_setup(initial.clone(), false);
        let (_, token) = prepare_wire(&mut s, initial.clone(), 1);
        let sent = dispatch(&mut s, "stopPoll");
        update(&mut s, 42, 100, closed(initial.clone()));
        assert!(!poll(&s, 100).is_closed);
        if response == "error" {
            wire_reply(
                &mut s,
                &sent,
                json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}),
            );
        } else if response == "malformed" {
            wire_reply(&mut s, &sent, json!({"@type":"message"}));
        } else {
            wire_reply(&mut s, &sent, json!({"@type":"ok"}));
            if response == "wrong" {
                reply(
                    &mut s,
                    "getMessage",
                    stop_msg(42, 101, closed(initial.clone())),
                );
            } else {
                reply(&mut s, "getMessage", stop_msg(42, 100, initial.clone()));
            }
        }
        assert!(
            matches!(result(&s, token), Some(O::Unverified(_))),
            "{response}"
        );
        let p = poll(&s, 100);
        assert!(
            !p.is_closed && p.pending && !p.can_vote && !p.may_request_stop && !p.can_see_results
        );
        update(&mut s, 42, 100, closed(initial));
        assert!(!poll(&s, 100).is_closed); // cached native optimistic state remains untrusted
        request_stop(&mut s, 100, 2);
        submit(&mut s, 100, &["opaque-a"]);
        assert_eq!(count(&s, "getMessage"), 0);
        assert_eq!(count(&s, "stopPoll"), 0);
    }
}

#[test]
fn vote_and_stop_reserve_same_poll_id_across_copies_without_using_creation_rights() {
    let initial = content_poll(&[], false, false, true);
    let mut s = stop_setup(initial.clone(), true);
    let (rev, token) = ready_stop(&mut s, initial.clone(), 1);
    submit(&mut s, 101, &["opaque-b"]);
    assert!(poll(&s, 100).pending);
    confirm_stop(&mut s, rev, token, 1);
    assert!(matches!(result(&s, token), Some(O::Rejected(_))));
    assert_eq!(count(&s, "getMessage"), 1);
    request_stop(&mut s, 100, 2);
    assert_eq!(count(&s, "getMessage"), 1);
    assert_eq!(count(&s, "stopPoll"), 0);
    let mut s = stop_setup(initial.clone(), true);
    let (_, token) = prepare_wire(&mut s, initial, 1);
    submit(&mut s, 101, &["opaque-b"]);
    assert_eq!(count(&s, "getMessage"), 0);
    assert_eq!(count(&s, "stopPoll"), 1);
    assert!(result(&s, token).is_none());
}

#[test]
fn queued_stop_canceled_by_scope_source_or_auth_not_actual_dispatched_owner() {
    for change in [
        "scope",
        "settings",
        "cancel",
        "edit",
        "definition",
        "copy",
        "paid",
        "delete",
        "auth",
        "shutdown",
        "signout",
        "closed",
    ] {
        let initial = content_poll(&[], true, false, true);
        let mut s = stop_setup(initial.clone(), true);
        let (_, token) = prepare_wire(&mut s, initial.clone(), 1);
        let req = s
            .requests
            .iter()
            .find(|r| r["@type"] == "stopPoll")
            .unwrap()
            .clone();
        match change{
            "scope"=>s.command(Command::OpenChat(50)),
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "cancel"=>s.command(Command::CancelPollStop{chat_id:42,generation:1}),
            "edit"=>s.consume(json!({"@type":"updateMessageEdited","chat_id":42,"message_id":100,"edit_date":45})),
            "definition"=>{let mut c=initial.clone();c["poll"]["question"]=text("New question");update(&mut s,42,100,c);},
            "copy"=>{let mut c=initial.clone();c["poll"]["option_order"]=json!([0,1,2]);update(&mut s,42,101,c);},
            "paid"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":42,"block_list":{"@type":"blockListMain"}})),
            "delete"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":42,"message_ids":[100],"is_permanent":true,"from_cache":false})),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "shutdown"=>s.interrupt_sign_out(),
            "signout"=>s.command(Command::SignOut),
            "closed"=>authorize(&mut s,"authorizationStateClosed"),
            _=>unreachable!()
        }
        assert_eq!(count(&s, "stopPoll"), 0, "{change}");
        assert!(
            matches!(result(&s, token), Some(O::Rejected(_))),
            "{change}"
        );
        wire_reply(&mut s, &req, json!({"@type":"ok"}));
        assert!(!matches!(result(&s, token), Some(O::Closed)));
    }
}

#[test]
fn closed_paid_secret_forum_or_unknown_source_never_offers_stop_candidate() {
    let initial = content_poll(&[], true, false, true);
    let mut s = stop_setup(closed(initial.clone()), false);
    assert!(!poll(&s, 100).may_request_stop);
    request_stop(&mut s, 100, 1);
    assert_eq!(count(&s, "getMessage"), 0);
    for variant in ["paid", "topic", "incoming", "missing", "local", "scheduled"] {
        let mut s = ready();
        stop_chat(&mut s, 42, 7);
        s.command(Command::OpenChat(42));
        let mut m = stop_msg(42, 100, initial.clone());
        match variant {
            "paid" => m["paid_message_star_count"] = json!(1),
            "topic" => m["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":1}),
            "incoming" => m["is_outgoing"] = json!(false),
            "missing" => {
                m.as_object_mut().unwrap().remove("paid_message_star_count");
            }
            "local" => m["content"]["poll"]["id"] = json!("-8"),
            "scheduled" => {
                m["scheduling_state"] =
                    json!({"@type":"messageSchedulingStateSendAtDate","send_date":999999})
            }
            _ => unreachable!(),
        }
        history(&mut s, vec![m]);
        if variant == "scheduled" {
            // Scheduled rows are not delivered conversation history at all.
            // A stale or fabricated stop intent must not borrow that queue.
            assert!(!s.view.rows.contains_key(&100));
            assert!(!s.view.contexts.contains_key(&100));
            s.command(Command::RequestPollStop {
                chat_id: 42,
                message_id: 100,
                poll_id: POLL_ID.into(),
                revision: 1,
                generation: 1,
            });
        } else {
            assert!(!poll(&s, 100).may_request_stop, "{variant}");
            request_stop(&mut s, 100, 1);
        }
        assert_eq!(count(&s, "getMessage"), 0, "{variant}");
    }
}

#[test]
fn channel_admin_edit_rights_change_revokes_queued_stop_even_if_candidate_stays_eligible() {
    let initial = content_poll(&[], true, false, true);
    let mut s = ready();
    let group = |edit: bool| {
        json!({"@type":"supergroup","id":7,"is_forum":false,"is_channel":true,
        "is_direct_messages_group":false,"is_broadcast_group":false,"paid_message_star_count":0,
        "status":{"@type":"chatMemberStatusAdministrator","rights":{"can_post_messages":true,"can_edit_messages":edit}}})
    };
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"title":"Channel","block_list":null,
        "type":{"@type":"chatTypeSupergroup","supergroup_id":7,"is_channel":true},
        "permissions":{"can_send_basic_messages":false,"can_send_polls":false}}}));
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(true)}));
    s.command(Command::OpenChat(42));
    let mut m = stop_msg(42, 100, initial);
    m["is_outgoing"] = json!(false);
    m["is_channel_post"] = json!(true);
    m["sender_id"] = json!({"@type":"messageSenderChat","chat_id":42});
    history(&mut s, vec![m.clone()]);
    let revision = request_stop(&mut s, 100, 1);
    reply(&mut s, "getMessage", m.clone());
    reply(&mut s, "getMessageProperties", properties(true));
    let token = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollStopReady { result: Ok(t), .. } => Some(*t),
            _ => None,
        })
        .unwrap();
    confirm_stop(&mut s, revision, token, 1);
    reply(&mut s, "getMessage", m);
    reply(&mut s, "getMessageProperties", properties(true));
    assert_eq!(count(&s, "stopPoll"), 1);
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(false)}));
    assert_eq!(count(&s, "stopPoll"), 0);
    assert!(matches!(result(&s, token), Some(O::Rejected(_))));
    // Candidate merely allows another explicit rights review; native
    // can_be_edited must again be checked, even for a known admin.
    assert!(poll(&s, 100).may_request_stop && !poll(&s, 100).pending);
}

#[test]
fn dispatched_stop_reconciles_original_during_forum_browse_but_not_after_signout() {
    let initial = content_poll(&[], true, false, true);
    let mut s = stop_setup(initial.clone(), false);
    let (_, token) = prepare_wire(&mut s, initial.clone(), 1);
    let sent = dispatch(&mut s, "stopPoll");
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(true)}));
    s.consume(
        json!({"@type":"updateNewChat","chat":{"@type":"chat","id":TEST_FORUM_CHAT,
        "type":{"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false},
        "permissions":{"can_send_basic_messages":true},"block_list":null}}),
    );
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    begin_forum(&mut s, 1, "");
    assert!(s.forum.active());
    wire_reply(&mut s, &sent, json!({"@type":"ok"}));
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "getMessage")
        .unwrap();
    assert_eq!(req["chat_id"], 42);
    assert_eq!(req["message_id"], 100);
    reply(
        &mut s,
        "getMessage",
        stop_msg(42, 100, closed(initial.clone())),
    );
    assert_eq!(result(&s, token), Some(&O::Closed));
    assert!(s.forum.active());

    let mut s = stop_setup(initial.clone(), false);
    let (_, token) = prepare_wire(&mut s, initial, 1);
    let sent = dispatch(&mut s, "stopPoll");
    s.command(Command::SignOut);
    wire_reply(&mut s, &sent, json!({"@type":"ok"}));
    assert_eq!(count(&s, "getMessage"), 0);
    assert!(matches!(result(&s, token), Some(O::Unverified(_))));
    assert!(poll(&s, 100).pending && !poll(&s, 100).is_closed);
}

#[test]
fn paid_unknown_forum_direct_and_secret_destinations_cannot_grant_stop_review() {
    let initial = content_poll(&[], true, false, true);
    for (forum, direct, paid, secret) in [
        (true, false, Some(0), false),
        (false, true, Some(0), false),
        (false, false, Some(2), false),
        (false, false, None, false),
        (false, false, Some(0), true),
    ] {
        let mut s = ready();
        let target = if secret {
            json!({"@type":"chatTypeSecret","secret_chat_id":7,"user_id":8})
        } else {
            json!({"@type":"chatTypeSupergroup","supergroup_id":7,"is_channel":false})
        };
        s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"title":"Restricted","type":target,
            "block_list":null,"permissions":{"can_send_polls":true,"can_send_basic_messages":true}}}));
        let mut g = json!({"@type":"supergroup","id":7,"is_forum":forum,"is_direct_messages_group":direct,
            "is_channel":false,"is_broadcast_group":false,"status":{"@type":"chatMemberStatusMember"}});
        if let Some(paid) = paid {
            g["paid_message_star_count"] = json!(paid);
        }
        s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
        s.command(Command::OpenChat(42));
        history(&mut s, vec![stop_msg(42, 100, initial.clone())]);
        assert!(!poll(&s, 100).may_request_stop);
        request_stop(&mut s, 100, 1);
        assert_eq!(count(&s, "getMessage"), 0);
    }
}

#[test]
fn queued_stop_is_withdrawn_by_comments_but_dispatched_stop_reconciles_in_original_channel() {
    use crate::thread::{ThreadCommand, ThreadSource};
    let initial = quiz(false);
    for dispatched in [false, true] {
        let mut s = ready();
        s.consume(json!({"@type":"updateSupergroup","supergroup":{"@type":"supergroup","id":7,"is_channel":true,"is_forum":false,"is_direct_messages_group":false,"is_broadcast_group":false,"has_linked_chat":true,"paid_message_star_count":0,"status":{"@type":"chatMemberStatusAdministrator","rights":{"can_edit_messages":true,"can_post_messages":true}}}}));
        s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"block_list":null,"type":{"@type":"chatTypeSupergroup","supergroup_id":7,"is_channel":true},"permissions":{"can_send_basic_messages":true,"can_send_polls":true}}}));
        let source = ThreadSource {
            chat_id: 42,
            message_id: 99,
        };
        let mut post = raw(42, 99, "Channel discussion");
        post["topic_id"] = Value::Null;
        post["is_channel_post"] = json!(true);
        post["interaction_info"] = json!({"@type":"messageInteractionInfo","reply_info":{"@type":"messageReplyInfo","reply_count":0,"recent_replier_ids":[]}});
        let channel_poll = |body: Value| {
            let mut m = stop_msg(42, 100, body);
            m["is_channel_post"] = json!(true);
            m["sender_id"] = json!({"@type":"messageSenderChat","chat_id":42});
            m
        };
        s.command(Command::OpenChat(42));
        history(&mut s, vec![post, channel_poll(initial.clone())]);
        let revision = request_stop(&mut s, 100, 1);
        reply(&mut s, "getMessage", channel_poll(initial.clone()));
        reply(&mut s, "getMessageProperties", properties(true));
        let token = s
            .events
            .iter()
            .find_map(|event| match event {
                Event::PollStopReady {
                    generation: 1,
                    result: Ok(token),
                    ..
                } => Some(*token),
                _ => None,
            })
            .unwrap();
        confirm_stop(&mut s, revision, token, 1);
        reply(&mut s, "getMessage", channel_poll(initial.clone()));
        reply(&mut s, "getMessageProperties", properties(true));
        let request = if dispatched {
            dispatch(&mut s, "stopPoll")
        } else {
            s.requests
                .iter()
                .find(|q| q["@type"] == "stopPoll")
                .unwrap()
                .clone()
        };
        // Selecting another post for comments must not make a queued stop
        // part of that thread. A physically dispatched owner stays exact.
        s.command(Command::SelectMessage {
            chat_id: 42,
            message_id: 99,
        });
        reply(
            &mut s,
            "getMessageProperties",
            json!({"@type":"messageProperties","can_get_message_thread":true}),
        );
        s.command(Command::Thread(ThreadCommand::Open {
            source,
            generation: 1,
        }));
        assert!(s.thread.active());
        assert_eq!(count(&s, "stopPoll"), 0);
        assert!(!poll(&s, 100).may_request_stop);
        assert_eq!(poll(&s, 100).pending, dispatched);
        request_stop(&mut s, 100, 2);
        assert_eq!(count(&s, "getMessage"), 0);
        wire_reply(&mut s, &request, json!({"@type":"ok"}));
        if dispatched {
            assert!(result(&s, token).is_none());
            let refresh = s
                .requests
                .iter()
                .find(|q| q["@type"] == "getMessage")
                .unwrap();
            assert_eq!(refresh["chat_id"], 42);
            assert_eq!(refresh["message_id"], 100);
            reply(&mut s, "getMessage", channel_poll(closed(quiz(false))));
            assert_eq!(result(&s, token), Some(&O::Closed));
            assert!(poll(&s, 100).is_closed);
            assert!(poll(&s, 100).explanation.is_none());
        } else {
            assert!(matches!(result(&s, token), Some(O::Rejected(_))));
            assert_eq!(count(&s, "getMessage"), 0);
            assert!(!poll(&s, 100).is_closed);
        }
        assert!(s.thread.active());
        s.command(Command::Thread(ThreadCommand::Close {
            source,
            generation: 1,
        }));
        assert!(!s.thread.active());
        assert_eq!(poll(&s, 100).may_request_stop, !dispatched);
    }
}

#[test]
fn poll_stop_revokes_typing_before_wire_and_blocks_review_pending_until_exact_resolution() {
    use crate::typing::Permit;
    use std::time::{Duration, Instant};
    let initial = quiz(false);
    for dispatched in [false, true] {
        let mut s = stop_setup(initial.clone(), false);
        for chat in [42, 50] {
            s.consume(json!({"@type":"updateChatPermissions","chat_id":chat,"permissions":{"can_send_basic_messages":true,"can_send_polls":true}}));
        }
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
        s.consume(
            json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}),
        );
        let now = Instant::now();
        let permit = Permit::new();
        typing_pulse(&mut s, 1, 42, 1, &permit, now);
        assert_eq!(typing_requests(&s).len(), 1);
        let original = typing_requests(&s)[0].clone();
        if dispatched {
            let drained = dispatch_typing(&mut s, now);
            assert_eq!(drained.len(), 1);
            assert!(positive_typing(&drained[0]));
        }
        let revision = request_stop(&mut s, 100, 1);
        assert!(!permit.is_allowed());
        let remaining = dispatch_typing(&mut s, now);
        assert_eq!(remaining.len(), usize::from(dispatched));
        assert!(
            remaining
                .iter()
                .all(|q| q["action"].is_null() && q["chat_id"] == 42)
        );
        if !dispatched {
            assert!(!s.allow_native_typing_dispatch(&original, now));
        }
        let blocked = Permit::new();
        typing_pulse(&mut s, 1, 42, 2, &blocked, now + Duration::from_secs(4));
        assert!(!blocked.is_allowed());
        assert!(typing_requests(&s).is_empty());
        reply(&mut s, "getMessage", stop_msg(42, 100, initial.clone()));
        reply(&mut s, "getMessageProperties", properties(true));
        let token = s
            .events
            .iter()
            .find_map(|e| match e {
                Event::PollStopReady { result: Ok(t), .. } => Some(*t),
                _ => None,
            })
            .unwrap();
        confirm_stop(&mut s, revision, token, 1);
        reply(&mut s, "getMessage", stop_msg(42, 100, initial.clone()));
        reply(&mut s, "getMessageProperties", properties(true));
        let request = dispatch(&mut s, "stopPoll");
        let blocked = Permit::new();
        typing_pulse(&mut s, 1, 42, 3, &blocked, now + Duration::from_secs(5));
        assert!(!blocked.is_allowed() && typing_requests(&s).is_empty());
        if dispatched {
            wire_reply(
                &mut s,
                &request,
                json!({"@type":"error","code":400,"message":"Uncertain closure"}),
            );
            assert!(matches!(result(&s, token), Some(O::Unverified(_))));
            let blocked = Permit::new();
            typing_pulse(&mut s, 1, 42, 4, &blocked, now + Duration::from_secs(6));
            assert!(!blocked.is_allowed() && typing_requests(&s).is_empty());
            // No positive is emitted on navigation. A fresh committed edit in
            // another ordinary chat can deliberately share typing, not the stop owner.
            s.command(Command::OpenChat(50));
            history(&mut s, vec![]);
            assert!(typing_requests(&s).is_empty());
            typing_pulse(
                &mut s,
                1,
                50,
                5,
                &Permit::new(),
                now + Duration::from_secs(7),
            );
            let native = dispatch_typing(&mut s, now + Duration::from_secs(7));
            assert_eq!(native.len(), 1);
            assert!(positive_typing(&native[0]) && native[0]["chat_id"] == 50);
        } else {
            wire_reply(&mut s, &request, json!({"@type":"ok"}));
            reply(
                &mut s,
                "getMessage",
                stop_msg(42, 100, closed(initial.clone())),
            );
            assert_eq!(result(&s, token), Some(&O::Closed));
            assert!(typing_requests(&s).is_empty());
            typing_pulse(
                &mut s,
                1,
                42,
                4,
                &Permit::new(),
                now + Duration::from_secs(6),
            );
            let native = dispatch_typing(&mut s, now + Duration::from_secs(6));
            assert_eq!(native.len(), 1);
            assert!(positive_typing(&native[0]) && native[0]["chat_id"] == 42);
        }
    }
}
