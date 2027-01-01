use super::*;
use crate::Poll;

const POLL_ID: &str = "9223372036854775000";
fn text(s: &str) -> Value {
    json!({"@type":"formattedText","text":s,"entities":[]})
}
fn content_poll(chosen: &[&str], results: bool, multiple: bool, revote: bool) -> Value {
    let options:Vec<_>=[("opaque-a","Alpha",4,40),("opaque-b","Beta",6,60),("opaque-c","Gamma",2,20)]
        .into_iter().map(|(id,label,count,percentage)|json!({"@type":"pollOption","id":id,"text":text(label),"media":null,
            "voter_count":count,"vote_percentage":percentage,"recent_voter_ids":[{"@type":"messageSenderUser","user_id":914725}],
            "is_chosen":chosen.contains(&id),"is_being_chosen":false,"author":null,"addition_date":0})).collect();
    json!({"@type":"messagePoll","description":text(""),"media":null,"can_add_option":false,
      "poll":{"@type":"poll","id":POLL_ID,"question":text("Vote carefully"),"options":options,"total_voter_count":10,
        "recent_voter_ids":[{"@type":"messageSenderUser","user_id":914725}],"can_get_voters":!results,
        "can_see_results":results,"is_anonymous":true,"allows_multiple_answers":multiple,"allows_revoting":revote,
        "members_only":false,"country_codes":[],"option_order":[2,0,1],"type":{"@type":"pollTypeRegular"},
        "open_period":0,"close_date":0,"is_closed":false,"vote_restriction_reason":null}})
}
fn message_poll(chat: i64, id: i64, content: Value) -> Value {
    let mut m = raw(chat, id, "unused");
    m["content"] = content;
    m["topic_id"] = Value::Null;
    m["edit_date"] = json!(0);
    m["interaction_info"] = Value::Null;
    m
}
fn add_chat(s: &mut State, chat: i64, group: i64) {
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":chat,"title":"Poll group",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":group},"has_protected_content":false,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":false,"can_send_polls":false}}}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":group,"is_active":true,
        "status":{"@type":"chatMemberStatusMember"}}}));
}
fn setup(content: Value, copies: bool) -> State {
    let mut s = ready();
    add_chat(&mut s, 42, 7);
    add_chat(&mut s, 50, 8);
    s.command(Command::OpenChat(42));
    let mut rows = vec![message_poll(42, 100, content.clone())];
    if copies {
        rows.push(message_poll(42, 101, content));
    }
    history(&mut s, rows);
    s
}
fn poll(s: &State, id: i64) -> Poll {
    s.view.rows[&id].poll.clone().unwrap()
}
fn submit(s: &mut State, message: i64, options: &[&str]) -> u64 {
    let p = poll(s, message);
    s.command(Command::SubmitPollVote {
        chat_id: s.view.chat,
        message_id: message,
        poll_id: p.id,
        revision: p.revision,
        option_ids: options.iter().map(|s| s.to_string()).collect(),
    });
    p.revision
}
fn update(s: &mut State, chat: i64, message: i64, content: Value) {
    s.consume(json!({"@type":"updateMessageContent","chat_id":chat,"message_id":message,"new_content":content}));
}
fn count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == typ).count()
}
fn ack(s: &State, revision: u64) -> bool {
    s.events.iter().any(|e|matches!(e,Event::PollVoteResult{poll_id,revision:r,result:Ok(()),..}if poll_id==POLL_ID&&*r==revision))
}
fn actual(s: &State, message: i64, id: &str) -> crate::PollOption {
    poll(s, message)
        .options
        .into_iter()
        .find(|o| o.id == id)
        .unwrap()
}

#[test]
fn display_order_opaque_ids_and_visibility_are_native_not_inferred() {
    let p = poll(&setup(content_poll(&[], false, true, true), false), 100);
    assert_eq!(p.id, POLL_ID);
    assert!(p.revision > 0);
    assert_eq!(
        p.options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        vec!["opaque-c", "opaque-a", "opaque-b"]
    );
    assert!(
        p.can_vote
            && !p.can_change
            && !p.can_retract
            && p.is_anonymous
            && p.allows_multiple_answers
    );
    assert!(!p.can_see_results);
    assert!(p.options.iter().all(|o| o.voter_count.is_none()
        && o.vote_percentage.is_none()
        && o.is_correct.is_none()
        && o.is_chosen == Some(false)));
    assert!(!format!("{p:?}").contains("914725")); // voter identities never escape
    let s = setup(content_poll(&["opaque-b"], true, true, true), false);
    assert_eq!(actual(&s, 100, "opaque-b").voter_count, Some(6));
    assert_eq!(actual(&s, 100, "opaque-b").is_chosen, Some(true));
}
#[test]
fn shuffled_multivote_maps_reviewed_ids_to_original_positions_after_fresh_message() {
    let initial = content_poll(&[], false, true, true);
    let mut s = setup(initial.clone(), false);
    assert_eq!(s.access.can_send(42), Some(false)); // creation/text permissions irrelevant
    let rev = submit(&mut s, 100, &["opaque-c", "opaque-a"]);
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(poll(&s, 100).pending);
    reply(&mut s, "getMessage", message_poll(42, 100, initial));
    let req = s
        .requests
        .iter()
        .find(|q| q["@type"] == "setPollAnswer")
        .unwrap();
    assert_eq!(req["chat_id"], 42);
    assert_eq!(req["message_id"], 100);
    assert_eq!(req["option_ids"], json!([0, 2]));
    assert!(!ack(&s, rev));
}
#[test]
fn native_ack_and_early_transient_unvote_freeze_committed_results_on_all_copies() {
    let initial = content_poll(&["opaque-b"], true, true, true);
    let mut s = setup(initial.clone(), true);
    let rev = submit(&mut s, 100, &[]); // explicit retract
    let rev_copy = poll(&s, 101).revision;
    assert!(poll(&s, 100).pending && poll(&s, 101).pending);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    assert_eq!(
        s.requests
            .iter()
            .find(|q| q["@type"] == "setPollAnswer")
            .unwrap()["option_ids"],
        json!([])
    );
    let wire = dispatch(&mut s, "setPollAnswer");
    // TDLib 1.8.66's pending unvote clears the own choice/decrements count but
    // has NO is_being_chosen=true bit. This must not become committed state.
    let mut transient = content_poll(&[], true, true, true);
    transient["poll"]["options"][1]["voter_count"] = json!(5);
    transient["poll"]["total_voter_count"] = json!(9);
    update(&mut s, 42, 100, transient.clone());
    update(&mut s, 42, 101, transient.clone());
    assert_eq!(actual(&s, 100, "opaque-b").is_chosen, Some(true));
    assert_eq!(actual(&s, 101, "opaque-b").voter_count, Some(6));
    assert_eq!(poll(&s, 100).revision, rev);
    assert_eq!(poll(&s, 101).revision, rev_copy);
    submit(&mut s, 101, &["opaque-a"]);
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(!ack(&s, rev));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(ack(&s, rev));
    assert!(poll(&s, 100).pending);
    assert_eq!(actual(&s, 100, "opaque-b").voter_count, Some(6));
    // A genuine post-ack update for original source beats a subsequently
    // delivered older refresh RPC. The other copy keeps its own restriction.
    update(&mut s, 42, 100, transient.clone());
    reply(&mut s, "getMessage", message_poll(42, 100, initial));
    let mut restricted = transient.clone();
    restricted["poll"]["vote_restriction_reason"] =
        json!({"@type":"pollVoteRestrictionReasonMembershipRequired","chat_id":42});
    reply(&mut s, "getMessage", message_poll(42, 101, restricted));
    assert!(!poll(&s, 100).pending && !poll(&s, 101).pending);
    assert_eq!(actual(&s, 100, "opaque-b").is_chosen, Some(false));
    assert_eq!(actual(&s, 100, "opaque-b").voter_count, Some(5));
    assert!(poll(&s, 100).can_vote);
    assert!(!poll(&s, 101).can_vote);
    assert_ne!(poll(&s, 100).revision, rev);
    assert_ne!(poll(&s, 101).revision, rev_copy);
}
#[test]
fn count_only_updates_keep_revision_while_identity_permission_choice_updates_invalidate() {
    let initial = content_poll(&[], true, true, true);
    let mut s = setup(initial.clone(), false);
    let rev = poll(&s, 100).revision;
    let mut counted = initial.clone();
    counted["poll"]["options"][0]["voter_count"] = json!(9);
    update(&mut s, 42, 100, counted.clone());
    assert_eq!(poll(&s, 100).revision, rev);
    submit(&mut s, 100, &["opaque-c"]);
    let mut changed = counted;
    changed["poll"]["option_order"] = json!([0, 1, 2]);
    reply(&mut s, "getMessage", message_poll(42, 100, changed));
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert_ne!(poll(&s, 100).revision, rev);
    assert!(!poll(&s, 100).pending);
    assert!(
        matches!(s.events.back(),Some(Event::PollVoteResult{revision,result:Err(_),..})if *revision==rev)
    );
}
#[test]
fn wrong_identity_duplicate_option_closed_restricted_and_forbidden_revote_no_wire() {
    let mut s = setup(content_poll(&[], true, false, false), false);
    for choices in [
        vec!["opaque-a", "opaque-a"],
        vec!["unknown"],
        vec!["opaque-a", "opaque-b"],
        vec![],
    ] {
        submit(&mut s, 100, &choices);
        assert_eq!(count(&s, "getMessage"), 0);
    }
    let p = poll(&s, 100);
    s.command(Command::SubmitPollVote {
        chat_id: 42,
        message_id: 100,
        poll_id: "123".into(),
        revision: p.revision,
        option_ids: vec!["opaque-a".into()],
    });
    assert_eq!(count(&s, "getMessage"), 0);
    let mut closed = content_poll(&[], true, false, true);
    closed["poll"]["is_closed"] = json!(true);
    let mut s = setup(closed, false);
    submit(&mut s, 100, &["opaque-a"]);
    assert_eq!(count(&s, "getMessage"), 0);
    let mut restricted = content_poll(&[], true, true, true);
    restricted["poll"]["vote_restriction_reason"] =
        json!({"@type":"pollVoteRestrictionReasonCountryRestricted","country_code":"AA"});
    let mut s = setup(restricted, false);
    assert!(!poll(&s, 100).can_vote);
    submit(&mut s, 100, &["opaque-a"]);
    assert_eq!(count(&s, "getMessage"), 0);
    let mut s = setup(content_poll(&["opaque-a"], true, true, false), false);
    assert!(!poll(&s, 100).can_change && !poll(&s, 100).can_retract);
    submit(&mut s, 100, &[]);
    submit(&mut s, 100, &["opaque-b"]);
    assert_eq!(count(&s, "getMessage"), 0);
    let mut s = setup(content_poll(&["opaque-a"], true, true, true), false);
    submit(&mut s, 100, &["opaque-a"]);
    assert_eq!(count(&s, "getMessage"), 0);
}
#[test]
fn malformed_permutation_or_duplicate_opaque_id_does_not_create_reviewable_poll() {
    let mut malformed = content_poll(&[], false, true, true);
    malformed["poll"]["option_order"] = json!([1, 1, 0]);
    assert!(setup(malformed, false).view.rows[&100].poll.is_none());
    let mut malformed = content_poll(&[], false, true, true);
    malformed["poll"]["options"][2]["id"] = json!("opaque-a");
    assert!(setup(malformed, false).view.rows[&100].poll.is_none());
}
#[test]
fn quiz_correctness_and_explanation_never_leak_when_native_hides_results() {
    let mut c = content_poll(&[], false, true, false);
    c["poll"]["type"] = json!({"@type":"pollTypeQuiz","correct_option_ids":[1],
        "explanation":{"@type":"formattedText","text":"secret solution revealed","entities":[{"@type":"textEntity","offset":0,"length":15,"type":{"@type":"textEntityTypeSpoiler"}}]},
        "explanation_media":null});
    let p = poll(&setup(c.clone(), false), 100);
    assert!(
        p.is_quiz
            && p.explanation.is_none()
            && p.options
                .iter()
                .all(|o| o.is_correct.is_none() && o.voter_count.is_none())
    );
    c["poll"]["can_see_results"] = json!(true);
    let p = poll(&setup(c, false), 100);
    assert_eq!(p.options[0].id, "opaque-c");
    assert_eq!(p.options[0].is_correct, Some(false));
    assert_eq!(p.options[2].id, "opaque-b");
    assert_eq!(p.options[2].is_correct, Some(true));
    let explanation = p.explanation.unwrap();
    assert!(!explanation.contains("secret solution"));
    assert!(explanation.contains("[Spoiler]"));
}
#[test]
fn formatted_or_media_option_preview_masks_hidden_text_and_does_not_offer_vote() {
    let mut c = content_poll(&[], true, true, true);
    c["poll"]["question"] = json!({"@type":"formattedText","text":"secret question","entities":[{"@type":"textEntity","offset":0,"length":6,"type":{"@type":"textEntityTypeSpoiler"}}]});
    c["poll"]["options"][0]["text"] = json!({"@type":"formattedText","text":"secret option","entities":[{"@type":"textEntity","offset":0,"length":6,"type":{"@type":"textEntityTypeSpoiler"}}]});
    let p = poll(&setup(c, false), 100);
    assert!(!p.question.contains("secret") && !p.options[1].text.contains("secret"));
    assert!(!p.can_vote && p.restriction.is_some());
    let mut c = content_poll(&[], true, true, true);
    c["poll"]["options"][1]["media"] = json!({"@type":"pollMediaPhoto","photo":{}});
    assert!(!poll(&setup(c, false), 100).can_vote);
}
#[test]
fn pending_poll_id_reservation_blocks_forwarded_copy_across_chat_switch() {
    let initial = content_poll(&["opaque-b"], true, false, true);
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &[]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    let wire = dispatch(&mut s, "setPollAnswer");
    s.command(Command::OpenChat(50));
    let mut transient = content_poll(&[], true, false, true);
    transient["poll"]["options"][1]["voter_count"] = json!(5);
    history(&mut s, vec![message_poll(50, 900, transient.clone())]);
    let copy = poll(&s, 900);
    assert!(copy.pending && !copy.can_vote && !copy.can_change);
    assert!(
        copy.options
            .iter()
            .all(|o| o.is_chosen.is_none() && o.voter_count.is_none())
    );
    submit(&mut s, 900, &["opaque-a"]);
    assert_eq!(count(&s, "setPollAnswer"), 0);
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(ack(&s, rev));
    reply(
        &mut s,
        "getMessage",
        message_poll(42, 100, transient.clone()),
    );
    reply(&mut s, "getMessage", message_poll(50, 900, transient));
    let copy = poll(&s, 900);
    assert!(!copy.pending && copy.can_vote);
    assert_eq!(actual(&s, 900, "opaque-b").voter_count, Some(5));
}
#[test]
fn actual_vote_error_and_refresh_failure_never_fake_success_or_enable_stale_answers() {
    let initial = content_poll(&[], false, false, true);
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    reply(
        &mut s,
        "setPollAnswer",
        json!({"@type":"error","code":403,"message":"POLL_CLOSED"}),
    );
    assert!(!ack(&s, rev) && poll(&s, 100).pending);
    reply(
        &mut s,
        "getMessage",
        json!({"@type":"error","code":404,"message":"MESSAGE_NOT_FOUND"}),
    );
    let p = poll(&s, 100);
    assert!(!p.pending && !p.can_vote);
    assert!(
        p.options
            .iter()
            .all(|o| o.is_chosen.is_none() && o.voter_count.is_none())
    );
    update(&mut s, 42, 100, initial);
    assert!(poll(&s, 100).can_vote);
}
#[test]
fn bots_only_updates_and_untrusted_history_do_not_replace_native_user_poll_state() {
    let initial = content_poll(&[], true, false, true);
    let mut s = setup(initial.clone(), false);
    let mut counted = initial.clone();
    counted["poll"]["options"][0]["voter_count"] = json!(20);
    s.consume(json!({"@type":"updatePoll","poll":counted["poll"]}));
    assert_eq!(actual(&s, 100, "opaque-a").voter_count, Some(4));
    s.command(Command::OpenChat(42));
    update(&mut s, 42, 100, counted);
    history(&mut s, vec![message_poll(42, 100, initial)]);
    assert_eq!(actual(&s, 100, "opaque-a").voter_count, Some(20));
}
#[test]
fn switch_or_signout_before_native_submission_prevents_late_poll_check() {
    let initial = content_poll(&[], false, false, true);
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    s.command(Command::OpenChat(50));
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::PollVoteResult{revision,result:Err(_),..}if *revision==rev))
    );
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    s.command(Command::SignOut);
    reply(&mut s, "getMessage", message_poll(42, 100, initial));
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::PollVoteResult{revision,result:Err(_),..}if *revision==rev))
    );
}
#[test]
fn malformed_native_response_is_unverified_and_keeps_shared_reservation() {
    let initial = content_poll(&[], true, false, true);
    let mut s = setup(initial.clone(), true);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    reply(&mut s, "setPollAnswer", json!({"@type":"poll"}));
    assert!(!ack(&s, rev) && poll(&s, 100).pending);
    submit(&mut s, 101, &["opaque-b"]);
    assert_eq!(count(&s, "getMessage"), 0);
    update(
        &mut s,
        42,
        100,
        content_poll(&["opaque-a"], true, false, true),
    );
    assert!(poll(&s, 100).pending);
    assert_eq!(actual(&s, 100, "opaque-a").is_chosen, Some(false));
}
#[test]
fn stale_history_after_ack_does_not_outrank_required_fresh_post_ack_read() {
    let initial = content_poll(&["opaque-b"], true, false, true);
    let mut s = setup(initial.clone(), false);
    submit(&mut s, 100, &[]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    reply(&mut s, "setPollAnswer", json!({"@type":"ok"}));
    // Reopening initiates history during Refresh. An old history page is not
    // updateMessageContent and must not outrank the mandatory exact read.
    s.command(Command::OpenChat(42));
    history(&mut s, vec![message_poll(42, 100, initial)]);
    assert!(poll(&s, 100).pending);
    assert!(actual(&s, 100, "opaque-b").is_chosen.is_none());
    let final_state = content_poll(&[], true, false, true);
    reply(&mut s, "getMessage", message_poll(42, 100, final_state));
    assert!(!poll(&s, 100).pending);
    assert_eq!(actual(&s, 100, "opaque-b").is_chosen, Some(false));
}
#[test]
fn unchanged_actual_state_after_ok_releases_without_claiming_desired_selection() {
    let initial = content_poll(&[], false, false, true);
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    reply(&mut s, "setPollAnswer", json!({"@type":"ok"}));
    assert!(ack(&s, rev) && poll(&s, 100).pending);
    assert_eq!(actual(&s, 100, "opaque-a").is_chosen, Some(false));
    reply(&mut s, "getMessage", message_poll(42, 100, initial));
    assert!(!poll(&s, 100).pending && poll(&s, 100).can_vote);
    assert_eq!(poll(&s, 100).revision, rev);
    assert_eq!(actual(&s, 100, "opaque-a").is_chosen, Some(false));
}
#[test]
fn definition_changed_while_preflight_pending_updates_projection_but_never_sends() {
    let initial = content_poll(&[], false, true, true);
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &["opaque-c"]);
    let mut closed = initial.clone();
    closed["poll"]["is_closed"] = json!(true);
    update(&mut s, 42, 100, closed);
    reply(&mut s, "getMessage", message_poll(42, 100, initial));
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(poll(&s, 100).is_closed && !poll(&s, 100).pending);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::PollVoteResult{revision:r,result:Err(_),..}if *r==rev))
    );
}

fn close_forum(s: &mut State) {
    s.command(Command::Forum(crate::forum::ForumCommand::Close {
        chat_id: TEST_FORUM_CHAT,
        directory_generation: 1,
    }));
}

#[test]
fn forum_scope_cancels_poll_preflight_and_rejects_exact_vote_until_closed() {
    let initial = content_poll(&[], true, false, true);
    let mut s = forum_fixture();
    history(
        &mut s,
        vec![message_poll(TEST_FORUM_CHAT, 100, initial.clone())],
    );
    assert!(poll(&s, 100).can_vote);
    let revision = submit(&mut s, 100, &["opaque-a"]);
    assert!(poll(&s, 100).pending);
    begin_forum(&mut s, 1, "");
    assert!(s.forum.active() && !poll(&s, 100).pending && !poll(&s, 100).can_vote);
    assert!(s.events.iter().any(|e|matches!(e,Event::PollVoteResult{chat_id,message_id:100,revision:r,poll_id,result:Err(_)}if *chat_id==TEST_FORUM_CHAT&&*r==revision&&poll_id==POLL_ID)));
    reply(
        &mut s,
        "getMessage",
        message_poll(TEST_FORUM_CHAT, 100, initial.clone()),
    );
    assert_eq!(count(&s, "setPollAnswer"), 0);
    // A stale generated UI action still gets its typed exact result.
    let before = s.events.len();
    let command = Command::SubmitPollVote {
        chat_id: TEST_FORUM_CHAT,
        message_id: 100,
        poll_id: POLL_ID.into(),
        revision,
        option_ids: vec!["opaque-b".into()],
    };
    assert!(command.requires_chat_scope());
    s.command(command);
    assert_eq!(count(&s, "getMessage"), 0);
    assert!(s.events.iter().skip(before).any(|e|matches!(e,Event::PollVoteResult{chat_id,message_id:100,revision:r,poll_id,result:Err(_)}if *chat_id==TEST_FORUM_CHAT&&*r==revision&&poll_id==POLL_ID)));
    close_forum(&mut s);
    assert!(poll(&s, 100).can_vote && !poll(&s, 100).pending);
    submit(&mut s, 100, &["opaque-a"]);
    reply(
        &mut s,
        "getMessage",
        message_poll(TEST_FORUM_CHAT, 100, initial),
    );
    assert_eq!(count(&s, "setPollAnswer"), 1);
}

#[test]
fn submitted_poll_keeps_committed_counts_and_refreshes_original_while_forum_is_open() {
    let initial = content_poll(&["opaque-b"], true, false, true);
    let mut s = forum_fixture();
    history(
        &mut s,
        vec![message_poll(TEST_FORUM_CHAT, 100, initial.clone())],
    );
    let revision = submit(&mut s, 100, &[]);
    reply(
        &mut s,
        "getMessage",
        message_poll(TEST_FORUM_CHAT, 100, initial),
    );
    assert_eq!(count(&s, "setPollAnswer"), 1);
    let wire = dispatch(&mut s, "setPollAnswer");
    begin_forum(&mut s, 1, "");
    let mut transient = content_poll(&[], true, false, true);
    transient["poll"]["options"][1]["voter_count"] = json!(5);
    update(&mut s, TEST_FORUM_CHAT, 100, transient.clone());
    assert!(poll(&s, 100).pending);
    assert_eq!(actual(&s, 100, "opaque-b").is_chosen, Some(true));
    assert_eq!(actual(&s, 100, "opaque-b").voter_count, Some(6));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(ack(&s, revision));
    let req = s
        .requests
        .iter()
        .find(|q| q["@type"] == "getMessage")
        .unwrap();
    assert_eq!(req["chat_id"], TEST_FORUM_CHAT);
    assert_eq!(req["message_id"], 100);
    assert!(poll(&s, 100).pending);
    reply(
        &mut s,
        "getMessage",
        message_poll(TEST_FORUM_CHAT, 100, transient),
    );
    assert!(s.forum.active() && !poll(&s, 100).pending && !poll(&s, 100).can_vote);
    assert_eq!(actual(&s, 100, "opaque-b").is_chosen, Some(false));
    assert_eq!(actual(&s, 100, "opaque-b").voter_count, Some(5));
    close_forum(&mut s);
    assert!(poll(&s, 100).can_vote && !poll(&s, 100).can_change);
    assert_eq!(actual(&s, 100, "opaque-b").voter_count, Some(5));
}

#[test]
fn native_nullable_topic_scope_accepts_omission_but_rejects_actual_nonordinary_or_malformed() {
    let initial = content_poll(&[], true, false, true);
    let mut s = forum_fixture();
    let mut topic = message_poll(TEST_FORUM_CHAT, 101, initial.clone());
    topic["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":1});
    let mut unknown = message_poll(TEST_FORUM_CHAT, 102, initial.clone());
    unknown["topic_id"] = json!("malformed native topic");
    let mut omitted = message_poll(TEST_FORUM_CHAT, 103, initial.clone());
    omitted.as_object_mut().unwrap().remove("topic_id");
    history(
        &mut s,
        vec![
            message_poll(TEST_FORUM_CHAT, 100, initial.clone()),
            topic.clone(),
            unknown,
            omitted,
        ],
    );
    assert!(poll(&s, 100).can_vote && poll(&s, 103).can_vote);
    assert!(!poll(&s, 101).can_vote && !poll(&s, 102).can_vote);
    for id in [101, 102] {
        submit(&mut s, id, &["opaque-a"]);
    }
    assert_eq!(count(&s, "getMessage"), 0);
    // A fresh native read changes the previously reviewed root message's
    // scope. Even identical poll content cannot authorize the old ticket.
    let revision = submit(&mut s, 100, &["opaque-a"]);
    topic["id"] = json!(100);
    reply(&mut s, "getMessage", topic);
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(!poll(&s, 100).can_vote && !poll(&s, 100).pending);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::PollVoteResult{revision:r,result:Err(_),..}if *r==revision))
    );
    update(&mut s, TEST_FORUM_CHAT, 100, initial);
    assert!(!poll(&s, 100).can_vote);
}

#[test]
fn forum_poll_updates_show_only_masked_question_not_poll_controls_or_result_counts() {
    use crate::forum::ConversationKey as Key;
    let mut s = loaded_forum();
    let key = Key::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, key, 2);
    let mut c = content_poll(&["opaque-b"], true, false, true);
    c["poll"]["question"] = json!({"@type":"formattedText","text":"Secret question","entities":[{"@type":"textEntity","offset":0,"length":6,"type":{"@type":"textEntityTypeSpoiler"}}]});
    let mut topic = topic_message(TEST_FORUM_CHAT, Some(1), 100, "");
    topic["content"] = c.clone();
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic]}),
    );
    let (_, rows, _, _) = last_forum_history(&s);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].poll.is_none() && rows[0].media.is_none());
    assert_eq!(rows[0].text, "Poll: [Spoiler] question");
    c["poll"]["question"] = text("Updated safe question");
    update(&mut s, TEST_FORUM_CHAT, 100, c);
    let (_, rows, _, _) = last_forum_history(&s);
    assert_eq!(rows[0].text, "Poll: Updated safe question");
    assert!(rows[0].poll.is_none());
}

#[test]
fn native_pending_ordinary_poll_and_topic_text_settle_independent_exact_operations() {
    use crate::forum::{
        ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as O,
    };
    let initial = content_poll(&["opaque-b"], true, false, true);
    let mut s = forum_fixture();
    history(
        &mut s,
        vec![message_poll(TEST_FORUM_CHAT, 100, initial.clone())],
    );
    let revision = submit(&mut s, 100, &[]);
    reply(
        &mut s,
        "getMessage",
        message_poll(TEST_FORUM_CHAT, 100, initial),
    );
    assert_eq!(count(&s, "setPollAnswer"), 1);
    let wire = dispatch(&mut s, "setPollAnswer");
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
    let key = K::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, key, 2);
    assert!(poll(&s, 100).pending && !poll(&s, 100).can_vote);
    s.command(Command::Forum(F::SendText {
        key,
        generation: 2,
        operation: 1,
        draft_revision: 8,
        text: "Separate text".into(),
    }));
    reply(
        &mut s,
        "getChat",
        json!({"@type":"chat","id":TEST_FORUM_CHAT,"type":{"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false},"permissions":{"can_send_basic_messages":true},"block_list":null}),
    );
    reply(&mut s, "getSupergroup", forum_group(true));
    reply(
        &mut s,
        "getForumTopic",
        topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 1),
    );
    assert_eq!(count(&s, "sendMessage"), 1);
    assert!(s.send_busy(TEST_FORUM_CHAT));
    assert!(poll(&s, 100).pending);
    let before = s.events.len();
    s.command(Command::SubmitPollVote {
        chat_id: TEST_FORUM_CHAT,
        message_id: 100,
        poll_id: POLL_ID.into(),
        revision,
        option_ids: vec!["opaque-a".into()],
    });
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(
        s.events
            .iter()
            .skip(before)
            .any(|e| matches!(e,Event::PollVoteResult{revision:r,result:Err(_),..}if *r==revision))
    );
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(ack(&s, revision) && poll(&s, 100).pending);
    assert!(s.send_busy(TEST_FORUM_CHAT));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Forum(E::SendResult { .. })))
    );
    let mut pending = topic_message(TEST_FORUM_CHAT, Some(1), 701, "Separate text");
    pending["is_outgoing"] = json!(true);
    pending["sending_state"] = json!({"@type":"messageSendingStatePending"});
    reply(&mut s, "sendMessage", pending.clone());
    let mut delivered = pending;
    delivered["id"] = json!(702);
    delivered["sending_state"] = Value::Null;
    s.consume(
        json!({"@type":"updateMessageSendSucceeded","old_message_id":701,"message":delivered}),
    );
    assert!(s.events.iter().any(|e|matches!(e,Event::Forum(E::SendResult{key:k,operation:1,draft_revision:8,outcome:O::Delivered{message_id:702}})if *k==key)));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    assert!(
        poll(&s, 100).pending,
        "Text delivery cannot settle pending poll refresh"
    );
    let mut result = content_poll(&[], true, false, true);
    result["poll"]["options"][1]["voter_count"] = json!(5);
    reply(
        &mut s,
        "getMessage",
        message_poll(TEST_FORUM_CHAT, 100, result),
    );
    assert!(s.forum.active() && !poll(&s, 100).pending && !poll(&s, 100).can_vote);
    close_forum(&mut s);
    assert!(!poll(&s, 100).pending && poll(&s, 100).can_vote);
}

#[test]
fn queued_poll_rejects_changed_choice_order_or_scope_and_ignores_stale_ack() {
    for change in [
        "scope",
        "auth",
        "signout",
        "shutdown",
        "closed",
        "choice",
        "order",
        "options",
        "restriction",
        "delete",
        "replacement",
    ] {
        let initial = content_poll(&[], true, true, true);
        let mut s = setup(initial.clone(), false);
        let rev = submit(&mut s, 100, &["opaque-a"]);
        reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
        let request = s
            .requests
            .iter()
            .find(|r| r["@type"] == "setPollAnswer")
            .unwrap()
            .clone();
        match change {
            "scope"=>s.command(Command::OpenChat(50)),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "signout"=>s.command(Command::SignOut),
            "shutdown"=>s.interrupt_sign_out(),
            "closed"=>authorize(&mut s,"authorizationStateClosed"),
            "choice"=>update(&mut s,42,100,content_poll(&["opaque-b"],true,true,true)),
            "order"=>{let mut c=initial.clone(); c["poll"]["option_order"]=json!([1,0,2]); update(&mut s,42,100,c);},
            "options"=>{let mut c=initial.clone(); c["poll"]["options"].as_array_mut().unwrap().swap(0,1);update(&mut s,42,100,c);},
            "restriction"=>{let mut c=initial.clone(); c["poll"]["is_closed"]=json!(true);update(&mut s,42,100,c);},
            "delete"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":42,"message_ids":[100],"from_cache":false})),
            "replacement"=>update(&mut s,42,100,raw(42,100,"Replacement")["content"].clone()),
            _=>unreachable!(),
        }
        assert_eq!(count(&s, "setPollAnswer"), 0, "{change}");
        assert_eq!(s.events.iter().filter(|e|matches!(e,Event::PollVoteResult{chat_id:42,message_id:100,revision,result:Err(_),..}if *revision==rev)).count(),1,"{change}");
        wire_reply(&mut s, &request, json!({"@type":"ok"}));
        assert!(!ack(&s, rev), "{change}");
    }
}
#[test]
fn count_only_update_keeps_exact_queued_vote_and_dispatched_vote_settles_after_auth_change() {
    let initial = content_poll(&[], true, true, true);
    let mut s = setup(initial.clone(), false);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    let mut counts = initial.clone();
    counts["poll"]["options"][0]["voter_count"] = json!(5);
    counts["poll"]["total_voter_count"] = json!(11);
    update(&mut s, 42, 100, counts);
    assert_eq!(count(&s, "setPollAnswer"), 1);
    assert_eq!(poll(&s, 100).revision, rev);
    let request = dispatch(&mut s, "setPollAnswer");
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::PollVoteResult{revision,..}if *revision==rev))
    );
    wire_reply(&mut s, &request, json!({"@type":"ok"}));
    assert!(ack(&s, rev));
    assert_eq!(count(&s, "getMessage"), 0);
}

#[test]
fn separate_poll_copy_can_invalidate_queued_choice_but_not_by_its_own_restriction_or_counts() {
    let initial = content_poll(&[], true, true, true);
    let mut s = setup(initial.clone(), true);
    let rev = submit(&mut s, 100, &["opaque-a"]);
    reply(&mut s, "getMessage", message_poll(42, 100, initial.clone()));
    let mut copy = initial.clone();
    copy["poll"]["options"][0]["voter_count"] = json!(6);
    copy["poll"]["vote_restriction_reason"] =
        json!({"@type":"pollVoteRestrictionReasonMembershipRequired","chat_id":42});
    update(&mut s, 42, 101, copy);
    assert_eq!(count(&s, "setPollAnswer"), 1);
    let mut swapped = initial;
    swapped["poll"]["options"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    // Even an off-screen copy can contain the shared current option vector.
    update(&mut s, 50, 999, swapped);
    assert_eq!(count(&s, "setPollAnswer"), 0);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::PollVoteResult{revision,result:Err(_),..}if *revision==rev))
    );
}

#[path = "poll_stop_tests.rs"]
mod poll_stop_tests;

// Native non-anonymous voter results: one source, one option, one bounded
// page at a time. All identities below are original synthetic fixtures.
const VOTER_MID: i64 = 5 << 20;
fn voter_native() -> Value {
    let mut c = content_poll(&[], true, false, false);
    c["poll"]["is_anonymous"] = json!(false);
    c["poll"]["can_get_voters"] = json!(true);
    let mut m = message_poll(42, VOTER_MID, c);
    m["self_destruct_in"] = json!(0.0);
    m["ephemeral_message_id"] = json!(0);
    m["can_be_saved"] = json!(true);
    m["is_channel_post"] = json!(false);
    m["paid_message_star_count"] = json!(0);
    m["is_paid_star_suggested_post"] = json!(false);
    m["is_paid_gram_suggested_post"] = json!(false);
    m
}
fn voter_physical(s: &mut State, name: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        if kind(&q) == name {
            return q;
        }
        assert_ne!(kind(&q), "getPollVoters");
    }
    panic!("expected {name}")
}
fn voter_setup(m: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    add_chat(&mut s, 42, 7);
    add_chat(&mut s, 50, 8);
    s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":77,"first_name":"Synthetic","last_name":"Name","type":{"@type":"userTypeRegular"}}}));
    s.command(Command::OpenChat(42));
    let q = voter_physical(&mut s, "openChat");
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    history(&mut s, vec![m]);
    while let Some(q) = s.next_native_request() {
        assert_ne!(kind(&q), "getPollVoters");
    }
    s.events.clear();
    s
}
fn voter_open(s: &mut State) -> crate::poll_voters::Permit {
    use crate::poll_voters::{Command as C, Permit, Target};
    let p = poll(s, VOTER_MID);
    let permit = Permit::new(1);
    s.command(Command::PollVoters(C::Open {
        target: Target {
            chat: 42,
            message: VOTER_MID,
            poll: p.id,
            revision: p.revision,
        },
        option: "opaque-c".into(),
        generation: 1,
        permit: permit.clone(),
    }));
    permit
}
fn voter_read(s: &mut State, m: Value) -> Value {
    let q = voter_physical(s, "getMessage");
    wire_reply(s, &q, m);
    voter_physical(s, "getPollVoters")
}
fn voter_page(s: &State) -> Option<&crate::poll_voters::Page> {
    s.events.iter().rev().find_map(|e| match e {
        Event::PollVoters(crate::poll_voters::Event::Page { result: Ok(p), .. }) => Some(p),
        _ => None,
    })
}
fn voter_response() -> Value {
    json!({"@type":"pollVoters","total_count":9,"voters":[
        {"@type":"pollVoter","date":123,"voter_id":{"@type":"messageSenderUser","user_id":77}},
        {"@type":"pollVoter","date":123,"voter_id":{"@type":"messageSenderChat","chat_id":42}},
        {"@type":"pollVoter","date":123,"voter_id":{"@type":"messageSenderUser","user_id":999}}
    ]})
}
#[test]
fn native_voter_pages_use_original_option_index_and_actual_short_page_offset_without_extra_person_queries()
 {
    use crate::poll_voters::Command as C;
    let mut s = voter_setup(voter_native());
    let lease = voter_open(&mut s);
    assert!(lease.active());
    assert_eq!(poll(&s, VOTER_MID).options[0].id, "opaque-c");
    let q = voter_read(&mut s, voter_native());
    assert_eq!(q["option_id"], 2);
    assert_eq!(q["offset"], 0);
    assert_eq!(q["limit"], 20);
    wire_reply(&mut s, &q, voter_response());
    let p = voter_page(&s).unwrap();
    assert_eq!(
        p.names,
        vec![
            Some("Synthetic Name".into()),
            Some("Poll group".into()),
            None
        ]
    );
    assert_eq!(p.approximate_count, 9);
    assert_eq!(p.next, Some(3));
    assert!(
        s.requests
            .iter()
            .all(|r| !matches!(kind(r), "getUser" | "getChat" | "getPollVoters"))
    );
    s.command(Command::PollVoters(C::Next {
        generation: 1,
        offset: 20,
        permit: lease.clone(),
    }));
    assert!(s.requests.iter().all(|r| kind(r) != "getMessage"));
    s.command(Command::PollVoters(C::Next {
        generation: 1,
        offset: 3,
        permit: crate::poll_voters::Permit::new(1),
    }));
    assert!(s.requests.iter().all(|r| kind(r) != "getMessage"));
    s.command(Command::PollVoters(C::Next {
        generation: 1,
        offset: 3,
        permit: lease.clone(),
    }));
    let q = voter_read(&mut s, voter_native());
    assert_eq!(q["offset"], 3);
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"pollVoters","total_count":9,"voters":[]}),
    );
    assert!(voter_page(&s).unwrap().next.is_none());
}
#[test]
fn anonymous_hidden_and_native_permission_loss_never_get_voters() {
    for (key, v) in [
        ("is_anonymous", json!(true)),
        ("can_get_voters", json!(false)),
        ("can_see_results", json!(false)),
    ] {
        let mut m = voter_native();
        m["content"]["poll"][key] = v;
        let mut s = voter_setup(m);
        let lease = voter_open(&mut s);
        assert!(!lease.active());
        assert!(s.requests.iter().all(|q| kind(q) != "getMessage"));
    }
    let mut s = voter_setup(voter_native());
    let lease = voter_open(&mut s);
    let q = voter_physical(&mut s, "getMessage");
    let mut m = voter_native();
    m["content"]["poll"]["can_get_voters"] = json!(false);
    wire_reply(&mut s, &q, m);
    assert!(!lease.active());
    assert!(s.requests.iter().all(|q| kind(q) != "getPollVoters"));
}
#[test]
fn revoked_or_changed_source_cannot_dispatch_or_publish_late_names() {
    let mut s = voter_setup(voter_native());
    let lease = voter_open(&mut s);
    let q = voter_physical(&mut s, "getMessage");
    wire_reply(&mut s, &q, voter_native());
    lease.revoke();
    while let Some(q) = s.next_native_request() {
        assert_ne!(kind(&q), "getPollVoters");
    }
    assert!(voter_page(&s).is_none());
    let mut s = voter_setup(voter_native());
    let lease = voter_open(&mut s);
    let q = voter_read(&mut s, voter_native());
    let mut m = voter_native();
    m["content"]["poll"]["is_anonymous"] = json!(true);
    s.consume(json!({"@type":"updateMessageContent","chat_id":42,"message_id":VOTER_MID,"new_content":m["content"]}));
    assert!(!lease.active());
    wire_reply(&mut s, &q, voter_response());
    assert!(voter_page(&s).is_none());
}
#[test]
fn malformed_duplicate_native_page_fails_closed_without_publishing_names() {
    let mut s = voter_setup(voter_native());
    let permit = voter_open(&mut s);
    let q = voter_read(&mut s, voter_native());
    let mut malformed = voter_response();
    let repeated = malformed["voters"][0].clone();
    malformed["voters"][1] = repeated;
    wire_reply(&mut s, &q, malformed);
    assert!(!permit.active());
    assert!(voter_page(&s).is_none());
}
