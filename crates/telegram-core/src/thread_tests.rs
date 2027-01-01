use super::*;
use crate::{
    forum::{ConversationKey as K, ForumCommand},
    thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
};

const CHANNEL: i64 = -1000000010001;
const SOURCE_GROUP: i64 = 10001;
const DISCUSSION: i64 = -1000000010002;
const DISCUSSION_GROUP: i64 = 10002;
const POST: i64 = 100;
const THREAD: i64 = 700;
const SOURCE: ThreadSource = ThreadSource {
    chat_id: CHANNEL,
    message_id: POST,
};

fn group(id: i64, channel: bool) -> Value {
    json!({"@type":"supergroup","id":id,"is_channel":channel,"is_forum":false,"is_direct_messages_group":false,
        "is_broadcast_group":false,"has_linked_chat":true,"status":{"@type":"chatMemberStatusMember"},
        "paid_message_star_count":0})
}
fn chat(id: i64, g: i64, channel: bool) -> Value {
    json!({"@type":"chat","id":id,"title":if channel{"Channel"}else{"Discussion group"},
        "type":{"@type":"chatTypeSupergroup","supergroup_id":g,"is_channel":channel},
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":false},
        "block_list":null,"has_protected_content":false})
}
fn info(n: i32) -> Value {
    json!({"@type":"messageInteractionInfo","reply_info":{"@type":"messageReplyInfo","reply_count":n,"recent_replier_ids":[]},
        "reactions":null})
}
fn post(id: i64, n: i32) -> Value {
    let mut m = raw(CHANNEL, id, "Channel post");
    m["is_channel_post"] = json!(true);
    m["topic_id"] = Value::Null;
    m["interaction_info"] = info(n);
    m
}
fn root(id: i64) -> Value {
    let mut m = raw(DISCUSSION, id, "Native discussion root");
    m["topic_id"] = Value::Null;
    m
}
fn comment(chat: i64, thread: Option<i64>, id: i64, text: &str) -> Value {
    let mut m = raw(chat, id, text);
    m["topic_id"] = thread.map_or(
        Value::Null,
        |id| json!({"@type":"messageTopicThread","message_thread_id":id}),
    );
    m
}
fn native_thread(chat: i64, thread: i64, roots: Vec<Value>, n: i32) -> Value {
    json!({"@type":"messageThreadInfo","chat_id":chat,"message_thread_id":thread,
        "reply_info":{"@type":"messageReplyInfo","reply_count":n,"recent_replier_ids":[]},
        "unread_message_count":0,"messages":roots})
}
fn full(link: i64) -> Value {
    json!({"@type":"supergroupFullInfo","linked_chat_id":link})
}
fn channel_fixture() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(SOURCE_GROUP,true)}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(CHANNEL,SOURCE_GROUP,true)}));
    s.command(Command::OpenChat(CHANNEL));
    history(&mut s, vec![post(POST, 0), post(POST + 1, 6)]);
    s
}
fn count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == typ).count()
}
fn reviewed(s: &mut State, source: ThreadSource, allowed: bool) {
    s.command(Command::SelectMessage {
        chat_id: source.chat_id,
        message_id: source.message_id,
    });
    reply(
        s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_get_message_thread":allowed}),
    );
}
fn start(s: &mut State, source: ThreadSource, generation: u64) {
    reviewed(s, source, true);
    s.command(Command::Thread(C::Open { source, generation }));
}
fn through_source(s: &mut State, source: ThreadSource) {
    assert!(
        s.requests
            .iter()
            .any(|r| r["@type"] == "getMessageProperties"
                && r["chat_id"] == source.chat_id
                && r["message_id"] == source.message_id)
    );
    reply(
        s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_get_message_thread":true}),
    );
    assert!(
        s.requests
            .iter()
            .any(|r| r["@type"] == "getSupergroupFullInfo" && r["supergroup_id"] == SOURCE_GROUP)
    );
    reply(s, "getSupergroupFullInfo", full(DISCUSSION));
    let q = s
        .requests
        .iter()
        .rev()
        .find(|r| {
            r["@type"] == "getMessageThread"
                && r["chat_id"] == source.chat_id
                && r["message_id"] == source.message_id
        })
        .unwrap();
    assert_eq!(q["chat_id"], source.chat_id);
    assert_eq!(q["message_id"], source.message_id);
}
fn through_roots(s: &mut State, n: i32) {
    reply(
        s,
        "getMessageThread",
        native_thread(DISCUSSION, THREAD, vec![root(702), root(THREAD)], n),
    );
    assert!(
        s.requests
            .iter()
            .any(|r| r["@type"] == "getChat" && r["chat_id"] == DISCUSSION)
    );
    reply(s, "getChat", chat(DISCUSSION, DISCUSSION_GROUP, false));
    assert!(
        s.requests
            .iter()
            .any(|r| r["@type"] == "getSupergroup" && r["supergroup_id"] == DISCUSSION_GROUP)
    );
    reply(s, "getSupergroup", group(DISCUSSION_GROUP, false));
    assert!(
        s.requests.iter().any(
            |r| r["@type"] == "getSupergroupFullInfo" && r["supergroup_id"] == DISCUSSION_GROUP
        )
    );
}
fn verified() -> State {
    let mut s = channel_fixture();
    start(&mut s, SOURCE, 1);
    through_source(&mut s, SOURCE);
    through_roots(&mut s, 0);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Thread(E::History { .. })))
    );
    reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
    assert_eq!(count(&s, "getMessageThreadHistory"), 1);
    s
}
fn last_history(s: &State) -> (K, Vec<Message>, Vec<Message>, Option<i64>, Option<u32>) {
    s.events
        .iter()
        .rev()
        .find_map(|e| {
            if let Event::Thread(E::History {
                key,
                roots,
                messages,
                next_from,
                comment_count,
                ..
            }) = e
            {
                Some((
                    *key,
                    roots.clone(),
                    messages.clone(),
                    *next_from,
                    *comment_count,
                ))
            } else {
                None
            }
        })
        .unwrap()
}
fn no_host_actions(s: &State) {
    // Source chat is retained, never auto-open/join the canonical group.
    assert_eq!(
        s.requests
            .iter()
            .filter(|q| q["@type"] == "openChat" && q["chat_id"] != CHANNEL)
            .count(),
        0
    );
    for method in [
        "joinChat",
        "viewMessages",
        "sendMessage",
        "setPollAnswer",
        "addMessageReaction",
        "downloadFile",
        "forwardMessages",
        "deleteMessages",
        "setChatDraftMessage",
    ] {
        assert_eq!(count(s, method), 0, "Unexpected {method}");
    }
}
#[test]
fn actual_channel_zero_comments_affordance_requires_explicit_native_permission() {
    let mut s = channel_fixture();
    assert_eq!(s.view.rows[&POST].comment_count, Some(0));
    reviewed(&mut s, SOURCE, false);
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_comments: false,
            ..
        })
    ));
    reviewed(&mut s, SOURCE, true);
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_comments: true,
            ..
        })
    ));
    assert_eq!(count(&s, "getMessageThread"), 0);
    let mut ordinary = post(POST + 2, 9);
    ordinary["is_channel_post"] = json!(false);
    s.consume(json!({"@type":"updateNewMessage","message":ordinary}));
    assert_eq!(s.view.rows[&(POST + 2)].comment_count, None);
    reviewed(
        &mut s,
        ThreadSource {
            chat_id: CHANNEL,
            message_id: POST + 2,
        },
        true,
    );
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_comments: false,
            ..
        })
    ));
    // A superficially channel-like message is not a real channel target.
    let mut fake = ready();
    fake.consume(json!({"@type":"updateSupergroup","supergroup":group(SOURCE_GROUP,false)}));
    fake.consume(json!({"@type":"updateNewChat","chat":chat(CHANNEL,SOURCE_GROUP,false)}));
    fake.command(Command::OpenChat(CHANNEL));
    history(&mut fake, vec![post(POST, 0)]);
    reviewed(&mut fake, SOURCE, true);
    assert!(matches!(
        fake.events.back(),
        Some(Event::MessageActions {
            can_comments: false,
            ..
        })
    ));
}
#[test]
fn exact_source_locator_multiple_roots_and_only_same_thread_comments() {
    let mut s = verified();
    let q = s
        .requests
        .iter()
        .find(|r| r["@type"] == "getMessageThreadHistory")
        .unwrap();
    assert_eq!(q["chat_id"], CHANNEL);
    assert_eq!(q["message_id"], POST);
    assert_eq!(q["from_message_id"], 0);
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[
            comment(DISCUSSION,Some(THREAD),820,"Latest"),comment(DISCUSSION,Some(THREAD),810,"Earlier"),
            root(THREAD),root(702),comment(DISCUSSION,None,819,"Unproven null"),
            comment(DISCUSSION,Some(THREAD+1),818,"Wrong thread"),comment(-1000000099999,Some(THREAD),817,"Wrong group"),post(POST,0)
        ]}),
    );
    let (key, roots, rows, next, n) = last_history(&s);
    assert_eq!(key, K::thread(DISCUSSION, THREAD));
    assert_eq!(
        roots.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![THREAD, 702]
    );
    assert_eq!(
        rows.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![810, 820]
    );
    assert!(rows.iter().chain(roots.iter()).all(|m| m.media.is_none()
        && m.local_media.is_none()
        && m.poll.is_none()
        && m.reactions.is_none()
        && !m.channel_post));
    assert_eq!(next, Some(810));
    assert_eq!(n, Some(0));
    no_host_actions(&s);
    assert_eq!(s.view.chat, CHANNEL);
    assert_eq!(s.view.rows[&POST].text, "Channel post");
}
#[test]
fn one_real_cursor_live_edits_and_deletes_do_not_infer_other_membership() {
    let mut s = verified();
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[comment(DISCUSSION,Some(THREAD),820,"Latest"),comment(DISCUSSION,Some(THREAD),810,"Earlier")]}),
    );
    let key = K::thread(DISCUSSION, THREAD);
    for (source, k, generation, from) in [
        (SOURCE, key, 2, 810),
        (SOURCE, K::thread(DISCUSSION, THREAD + 1), 1, 810),
        (SOURCE, key, 1, 811),
        (
            ThreadSource {
                chat_id: CHANNEL,
                message_id: POST + 1,
            },
            key,
            1,
            810,
        ),
    ] {
        s.command(Command::Thread(C::Earlier {
            source,
            key: k,
            generation,
            from_message_id: from,
        }));
    }
    assert_eq!(count(&s, "getMessageThreadHistory"), 0);
    s.command(Command::Thread(C::Earlier {
        source: SOURCE,
        key,
        generation: 1,
        from_message_id: 810,
    }));
    let q = s
        .requests
        .iter()
        .find(|r| r["@type"] == "getMessageThreadHistory")
        .unwrap();
    assert_eq!(q["chat_id"], CHANNEL);
    assert_eq!(q["message_id"], POST);
    assert_eq!(q["from_message_id"], 810);
    s.consume(json!({"@type":"updateMessageContent","chat_id":DISCUSSION,"message_id":805,
        "new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"Edited while loading","entities":[]}}}));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":DISCUSSION,"message_ids":[804],"from_cache":false}));
    s.consume(
        json!({"@type":"updateNewMessage","message":comment(DISCUSSION,Some(THREAD),830,"Live")}),
    );
    s.consume(json!({"@type":"updateNewMessage","message":comment(DISCUSSION,Some(THREAD+1),831,"Wrong live")}));
    s.consume(
        json!({"@type":"updateNewMessage","message":comment(DISCUSSION,None,832,"Unknown live")}),
    );
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":CHANNEL,"message_id":POST,"interaction_info":info(9)}));
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[
            comment(DISCUSSION,Some(THREAD),805,"Stale edit"),comment(DISCUSSION,Some(THREAD),804,"Deleted"),comment(DISCUSSION,None,803,"Unproven")
        ]}),
    );
    let (_, roots, rows, next, count) = last_history(&s);
    assert_eq!(
        rows.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![805, 810, 820, 830]
    );
    assert_eq!(rows[0].text, "Edited while loading");
    assert_eq!(roots.len(), 2);
    assert_eq!(
        next,
        Some(804),
        "cursor derives from actual native scoped row even though it was deleted"
    );
    assert_eq!(
        count,
        Some(9),
        "native reply count, never guessed from loaded/live rows"
    );
    s.command(Command::Thread(C::Earlier {
        source: SOURCE,
        key,
        generation: 1,
        from_message_id: 804,
    }));
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[comment(DISCUSSION,None,799,"Unproven null only")]}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::Thread(E::Failed{key:Some(k),from_message_id:804,retryable:true,..}))if *k==key)
    );
    s.command(Command::Thread(C::Earlier {
        source: SOURCE,
        key,
        generation: 1,
        from_message_id: 804,
    }));
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[root(THREAD)]}),
    );
    assert!(last_history(&s).3.is_none());
    no_host_actions(&s);
}
#[test]
fn inconsistent_links_groups_thread_identity_and_root_sets_never_publish_discussion() {
    for bad in [
        "props",
        "source",
        "native-group",
        "thread",
        "roots",
        "duplicate",
        "root-thread",
        "chat",
        "group",
        "reciprocal",
    ] {
        let mut s = channel_fixture();
        start(&mut s, SOURCE, 1);
        reply(
            &mut s,
            "getMessageProperties",
            json!({"@type":"messageProperties","can_get_message_thread":bad!="props"}),
        );
        if bad != "props" {
            reply(
                &mut s,
                "getSupergroupFullInfo",
                full(if bad == "source" { CHANNEL } else { DISCUSSION }),
            );
            if bad != "source" {
                let roots = match bad {
                    "roots" => vec![root(702)],
                    "duplicate" => vec![root(THREAD), root(THREAD)],
                    "root-thread" => {
                        vec![comment(DISCUSSION, Some(THREAD + 1), THREAD, "Wrong root")]
                    }
                    _ => vec![root(THREAD), root(702)],
                };
                reply(
                    &mut s,
                    "getMessageThread",
                    native_thread(
                        if bad == "native-group" {
                            CHANNEL
                        } else {
                            DISCUSSION
                        },
                        if bad == "thread" { 0 } else { THREAD },
                        roots,
                        0,
                    ),
                );
                if ![
                    "native-group",
                    "thread",
                    "roots",
                    "duplicate",
                    "root-thread",
                ]
                .contains(&bad)
                {
                    reply(
                        &mut s,
                        "getChat",
                        chat(DISCUSSION, DISCUSSION_GROUP, bad == "chat"),
                    );
                    if bad != "chat" {
                        let mut g = group(DISCUSSION_GROUP, false);
                        if bad == "group" {
                            g["is_forum"] = json!(true);
                        }
                        reply(&mut s, "getSupergroup", g);
                        if bad != "group" {
                            reply(&mut s, "getSupergroupFullInfo", full(CHANNEL + 99))
                        }
                    }
                }
            }
        }
        assert!(
            s.events.iter().any(|e| matches!(
                e,
                Event::Thread(E::Failed {
                    generation: 1,
                    retryable: false,
                    ..
                })
            )),
            "{bad}"
        );
        assert!(
            !s.events
                .iter()
                .any(|e| matches!(e, Event::Thread(E::History { .. }))),
            "{bad}"
        );
        assert_eq!(count(&s, "getMessageThreadHistory"), 0, "{bad}");
        no_host_actions(&s);
    }
}
#[test]
fn interaction_count_update_wins_over_stale_initial_history_and_explicit_refresh_reverifies_link() {
    let mut s = ready();
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(SOURCE_GROUP,true)}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(CHANNEL,SOURCE_GROUP,true)}));
    s.command(Command::OpenChat(CHANNEL));
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":CHANNEL,"message_id":POST,"interaction_info":info(0)}));
    history(&mut s, vec![post(POST, 9)]);
    assert_eq!(s.view.rows[&POST].comment_count, Some(0));
    start(&mut s, SOURCE, 1);
    through_source(&mut s, SOURCE);
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":CHANNEL,"message_id":POST,"interaction_info":info(4)}));
    through_roots(&mut s, 1);
    reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[]}),
    );
    assert_eq!(last_history(&s).4, Some(4));
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":CHANNEL,"message_id":POST,"interaction_info":null}));
    assert_eq!(last_history(&s).4, None);
    assert_eq!(s.view.rows[&POST].comment_count, None);
    let key = K::thread(DISCUSSION, THREAD);
    s.command(Command::Thread(C::Refresh {
        source: SOURCE,
        key,
        generation: 1,
    }));
    through_source(&mut s, SOURCE);
    through_roots(&mut s, 5);
    reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
    assert!(
        s.requests
            .iter()
            .any(|q| q["@type"] == "getMessageThreadHistory" && q["from_message_id"] == 0)
    );
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[comment(DISCUSSION,Some(THREAD),901,"Fresh page")]}),
    );
    assert_eq!(last_history(&s).2[0].text, "Fresh page");
    s.command(Command::Thread(C::Refresh {
        source: SOURCE,
        key,
        generation: 1,
    }));
    reply(
        &mut s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_get_message_thread":true}),
    );
    reply(&mut s, "getSupergroupFullInfo", full(DISCUSSION + 1));
    assert!(
        matches!(s.events.back(),Some(Event::Thread(E::Failed{key:Some(k),retryable:false,..}))if *k==key)
    );
    assert_eq!(count(&s, "getMessageThreadHistory"), 0);
    no_host_actions(&s);
}
#[test]
fn stale_native_replies_and_live_link_changes_invalidate_without_leaking_rows() {
    let mut s = channel_fixture();
    start(&mut s, SOURCE, 1);
    through_source(&mut s, SOURCE);
    s.command(Command::Thread(C::Close {
        source: SOURCE,
        generation: 1,
    }));
    let other = ThreadSource {
        chat_id: CHANNEL,
        message_id: POST + 1,
    };
    start(&mut s, other, 2);
    through_source(&mut s, other);
    reply(
        &mut s,
        "getMessageThread",
        native_thread(DISCUSSION, THREAD, vec![root(THREAD)], 0),
    );
    assert_eq!(
        count(&s, "getChat"),
        0,
        "late old source response cannot start canonical lookup"
    );
    reply(
        &mut s,
        "getMessageThread",
        native_thread(DISCUSSION, THREAD, vec![root(THREAD)], 6),
    );
    reply(&mut s, "getChat", chat(DISCUSSION, DISCUSSION_GROUP, false));
    reply(&mut s, "getSupergroup", group(DISCUSSION_GROUP, false));
    // Full-info change observed while the verification RPC is in flight.
    s.consume(json!({"@type":"updateSupergroupFullInfo","supergroup_id":DISCUSSION_GROUP,"supergroup_full_info":full(CHANNEL+99)}));
    reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Thread(E::History { .. })))
    );
    assert_eq!(count(&s, "getMessageThreadHistory"), 0);
    let mut s = verified();
    s.consume(json!({"@type":"updateSupergroupFullInfo","supergroup_id":SOURCE_GROUP,"supergroup_full_info":full(0)}));
    let before = s.events.len();
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[comment(DISCUSSION,Some(THREAD),999,"Must not leak")]}),
    );
    assert!(
        !s.events
            .iter()
            .skip(before)
            .any(|e| matches!(e, Event::Thread(E::History { .. })))
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Thread(E::Failed {
            retryable: false,
            ..
        })
    )));
}
#[test]
fn comments_scope_blocks_ordinary_mutations_and_forum_entry_but_allows_account_settings() {
    let mut s = verified();
    for c in [
        Command::SendText {
            chat_id: CHANNEL,
            text: "Not scoped".into(),
        },
        Command::RequestReactions {
            chat_id: CHANNEL,
            message_id: POST,
        },
        Command::SubmitPollVote {
            chat_id: CHANNEL,
            message_id: POST,
            poll_id: "none".into(),
            revision: 1,
            option_ids: vec![],
        },
        Command::BeginForward {
            chat_id: CHANNEL,
            message_id: POST,
        },
        Command::DownloadMedia {
            chat_id: CHANNEL,
            message_id: POST,
            file_id: 1,
            generation: 1,
        },
        Command::DeleteMessage {
            chat_id: CHANNEL,
            message_id: POST,
            revoke: true,
        },
        Command::SearchMessages {
            chat_id: CHANNEL,
            generation: 1,
            filter: crate::MessageSearchFilter::All,
            query: "hidden search".into(),
            from_message_id: 0,
        },
        Command::Forum(ForumCommand::Browse {
            chat_id: CHANNEL,
            generation: 1,
            query: String::new(),
        }),
    ] {
        s.command(c);
    }
    assert_eq!(count(&s, "getMessageAvailableReactions"), 0);
    assert_eq!(count(&s, "searchChatMessages"), 0);
    assert!(!s.forum.active());
    no_host_actions(&s);
    s.command(Command::Settings(
        crate::settings::SettingsCommand::Browse { generation: 1 },
    ));
    assert_eq!(count(&s, "getMe"), 1);
    s.command(Command::DesktopNotifications {
        generation: 1,
        enabled: true,
    });
    assert_eq!(count(&s, "setOption"), 1);
    s.command(Command::SignOut);
    let before = s.events.len();
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[comment(DISCUSSION,Some(THREAD),808,"Late after sign-out")]}),
    );
    assert!(
        !s.events
            .iter()
            .skip(before)
            .any(|e| matches!(e, Event::Thread(E::History { .. })))
    );
    assert!(!s.thread.active());
}

#[test]
fn previously_dispatched_forum_send_settles_without_disturbing_read_only_channel_comments() {
    use crate::forum::{ForumEvent as FE, TopicSendOutcome as O};
    let mut s = loaded_forum();
    // Settle the retained ordinary chart's original history request before
    // switching to a different source channel in the fixture.
    history(&mut s, vec![]);
    let forum_key = K::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, forum_key, 2);
    s.command(Command::Forum(ForumCommand::SendText {
        key: forum_key,
        generation: 2,
        operation: 1,
        draft_revision: 5,
        text: "Earlier forum send".into(),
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
    let mut pending = topic_message(TEST_FORUM_CHAT, Some(1), 500, "Earlier forum send");
    pending["is_outgoing"] = json!(true);
    pending["sending_state"] = json!({"@type":"messageSendingStatePending"});
    reply(&mut s, "sendMessage", pending.clone());
    assert!(s.send_busy(TEST_FORUM_CHAT));
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(SOURCE_GROUP,true)}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(CHANNEL,SOURCE_GROUP,true)}));
    s.command(Command::OpenChat(CHANNEL));
    history(&mut s, vec![post(POST, 0)]);
    start(&mut s, SOURCE, 1);
    through_source(&mut s, SOURCE);
    through_roots(&mut s, 0);
    reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[comment(DISCUSSION,Some(THREAD),810,"Comment")]}),
    );
    assert!(s.thread.active() && s.send_busy(TEST_FORUM_CHAT));
    let mut sent = pending;
    sent["id"] = json!(501);
    sent["sending_state"] = Value::Null;
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":sent}));
    assert!(s.events.iter().any(|e|matches!(e,Event::Forum(FE::SendResult{key,operation:1,draft_revision:5,outcome:O::Delivered{message_id:501}})if *key==forum_key)));
    assert!(!s.send_busy(TEST_FORUM_CHAT));
    assert!(s.thread.active());
    assert_eq!(
        last_history(&s).2.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![810]
    );
    assert_eq!(s.view.chat, CHANNEL);
}

#[test]
fn entering_comments_withdraws_only_queued_channel_poll_and_retains_dispatched_owner() {
    use crate::{PollCreationOutcome as O, PollDraft};

    for (dispatched, quiz) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = channel_fixture();
        let mut writable = group(SOURCE_GROUP, true);
        writable["status"] =
            json!({"@type":"chatMemberStatusAdministrator","rights":{"can_post_messages":true}});
        s.consume(json!({"@type":"updateSupergroup","supergroup":writable.clone()}));
        assert_eq!(s.access.can_send_polls(CHANNEL), Some(true));
        s.command(Command::RequestPollCreation {
            chat_id: CHANNEL,
            generation: 1,
        });
        let limit = json!({"@type":"optionValueInteger","value":"10"});
        reply(&mut s, "getOption", limit.clone());
        let limits = s
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::PollCreationReady {
                    chat_id: CHANNEL,
                    generation: 1,
                    result: Ok(l),
                } => Some(l.clone()),
                _ => None,
            })
            .expect("reviewed channel poll rights");
        s.command(Command::CreatePoll {
            chat_id: CHANNEL,
            generation: 1,
            token: limits.token,
            draft: PollDraft {
                quiz: quiz.then_some(crate::PollQuizDraft {
                    correct_option_ids: vec![1],
                    explanation: String::new(),
                }),
                question: "Question".into(),
                options: vec!["First".into(), "Second".into()],
                is_anonymous: true,
                allows_multiple_answers: false,
                allows_revoting: false,
            },
        });
        reply(&mut s, "getOption", limit);
        reply(&mut s, "getChat", chat(CHANNEL, SOURCE_GROUP, true));
        reply(&mut s, "getSupergroup", writable);
        assert!(s.send_busy(CHANNEL));
        assert_eq!(count(&s, "sendMessage"), 1);
        let request = if dispatched {
            dispatch(&mut s, "sendMessage")
        } else {
            s.requests
                .iter()
                .find(|q| q["@type"] == "sendMessage")
                .unwrap()
                .clone()
        };
        assert_eq!(request["chat_id"], CHANNEL);
        assert_eq!(request["topic_id"], Value::Null);
        assert_eq!(
            request["input_message_content"]["type"]["@type"],
            if quiz {
                "inputPollTypeQuiz"
            } else {
                "inputPollTypeRegular"
            }
        );

        // Enter the same channel's actual comments without selecting another
        // ordinary chat. A queued poll must be withdrawn at this boundary.
        start(&mut s, SOURCE, 1);
        assert!(s.thread.active());
        assert_eq!(count(&s, "sendMessage"), 0);
        assert_eq!(s.send_busy(CHANNEL), dispatched);
        let exact_results = |s: &State| {
            s.events
                .iter()
                .filter(|e| {
                    matches!(e, Event::PollCreationResult {
                chat_id: CHANNEL, generation: 1, token, outcome: O::Rejected(_)
            } if *token == limits.token)
                })
                .count()
        };
        assert_eq!(exact_results(&s), usize::from(!dispatched));

        // Neither an ordinary poll replay nor a hypothetical canonical group
        // poll can borrow the visible thread's ownership.
        s.command(Command::RequestPollCreation {
            chat_id: CHANNEL,
            generation: 2,
        });
        s.command(Command::RequestPollCreation {
            chat_id: DISCUSSION,
            generation: 3,
        });
        assert_eq!(count(&s, "getOption"), 0);
        through_source(&mut s, SOURCE);
        through_roots(&mut s, 0);
        reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
        reply(
            &mut s,
            "getMessageThreadHistory",
            json!({"@type":"messages","messages":[
                comment(DISCUSSION,Some(THREAD),810,"Visible comment")
            ]}),
        );
        // An exact owner stays busy until its native terminal event. A
        // withdrawn request's stale @extra is no longer consumable.
        wire_reply(
            &mut s,
            &request,
            json!({"@type":"error","code":400,"message":"Poll rejected"}),
        );
        assert_eq!(exact_results(&s), 1);
        assert!(!s.send_busy(CHANNEL));
        assert!(s.thread.active());
        assert_eq!(
            last_history(&s).2.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![810]
        );
        assert_eq!(s.view.chat, CHANNEL);
        no_host_actions(&s);
    }
}

#[test]
fn comment_thread_never_exposes_advanced_text_or_scheduled_list_even_if_root_became_writable() {
    let mut s = verified();
    let mut g = group(SOURCE_GROUP, true);
    g["status"] =
        json!({"@type":"chatMemberStatusAdministrator","rights":{"can_post_messages":true}});
    s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
    s.consume(json!({"@type":"updateChatPermissions","chat_id":CHANNEL,"permissions":{"can_send_basic_messages":true}}));
    assert_eq!(s.access.can_send_with_options(CHANNEL), Some(true));
    assert!(s.thread.active());
    s.command(Command::RequestTextDelivery {
        chat_id: CHANNEL,
        generation: 1,
    });
    s.command(Command::RequestScheduledMessages {
        chat_id: CHANNEL,
        generation: 1,
    });
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            chat_id: CHANNEL,
            generation: 1,
            result: Err(_)
        }
    )));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledMessages {
            chat_id: CHANNEL,
            generation: 1,
            result: Err(_)
        }
    )));
    assert_eq!(count(&s, "getOption"), 0);
    assert_eq!(count(&s, "getChatScheduledMessages"), 0);
    assert_eq!(count(&s, "sendMessage"), 0);
}

fn writable_discussion_chat() -> Value {
    let mut v = chat(DISCUSSION, DISCUSSION_GROUP, false);
    v["permissions"]["can_send_basic_messages"] = json!(true);
    v
}
fn open_writable(s: &mut State, source: ThreadSource, generation: u64, thread: i64) {
    start(s, source, generation);
    through_source(s, source);
    reply(
        s,
        "getMessageThread",
        native_thread(DISCUSSION, thread, vec![root(thread), root(thread + 2)], 0),
    );
    reply(s, "getChat", writable_discussion_chat());
    reply(s, "getSupergroup", group(DISCUSSION_GROUP, false));
    reply(s, "getSupergroupFullInfo", full(CHANNEL));
    reply(
        s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[]}),
    );
    let k = K::thread(DISCUSSION, thread);
    assert!(s.events.iter().any(|e|matches!(e,Event::Thread(E::WriteAccess{source:s,key,generation:g,allowed:true}) if *s==source && *key==k && *g==generation)));
}
fn writable_thread() -> State {
    let mut s = channel_fixture();
    open_writable(&mut s, SOURCE, 1, THREAD);
    s
}
fn send_comment(
    s: &mut State,
    source: ThreadSource,
    generation: u64,
    thread: i64,
    operation: u64,
    revision: u64,
) {
    s.command(Command::Thread(C::SendText {
        source,
        key: K::thread(DISCUSSION, thread),
        generation,
        operation,
        draft_revision: revision,
        text: "Scoped comment 🦀".into(),
    }));
}
fn through_send_check(s: &mut State, source: ThreadSource, thread: i64) {
    for (method, field, id) in [
        ("getMessageProperties", "message_id", source.message_id),
        ("getSupergroupFullInfo", "supergroup_id", SOURCE_GROUP),
        ("getMessageThread", "message_id", source.message_id),
        ("getChat", "chat_id", DISCUSSION),
        ("getSupergroup", "supergroup_id", DISCUSSION_GROUP),
        ("getSupergroupFullInfo", "supergroup_id", DISCUSSION_GROUP),
    ] {
        let q = s
            .requests
            .iter()
            .find(|q| q["@type"] == method)
            .expect(method);
        assert_eq!(q[field], id);
        if matches!(method, "getMessageProperties" | "getMessageThread") {
            assert_eq!(q["chat_id"], source.chat_id);
        }
        let result = match (method, id) {
            ("getMessageProperties", _) => {
                json!({"@type":"messageProperties","can_get_message_thread":true})
            }
            ("getSupergroupFullInfo", SOURCE_GROUP) => full(DISCUSSION),
            ("getSupergroupFullInfo", DISCUSSION_GROUP) => full(CHANNEL),
            ("getMessageThread", _) => {
                native_thread(DISCUSSION, thread, vec![root(thread), root(thread + 2)], 0)
            }
            ("getChat", _) => writable_discussion_chat(),
            ("getSupergroup", _) => group(DISCUSSION_GROUP, false),
            _ => unreachable!(),
        };
        reply(s, method, result);
    }
}
fn submitted_comment(s: &State) -> Value {
    s.requests
        .iter()
        .find(|q| q["@type"] == "sendMessage")
        .unwrap()
        .clone()
}
fn comment_ack(thread: i64, id: i64, sending_id: i64, pending: bool) -> Value {
    let mut m = comment(DISCUSSION, Some(thread), id, "Scoped comment 🦀");
    m["is_outgoing"] = json!(true);
    m["scheduling_state"] = Value::Null;
    m["sending_state"] = if pending {
        json!({"@type":"messageSendingStatePending","sending_id":sending_id})
    } else {
        Value::Null
    };
    m
}
fn comment_success(s: &mut State, thread: i64, old: i64, final_id: i64) {
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":comment_ack(thread,final_id,0,false)}));
}
fn send_result(
    s: &State,
    op: u64,
) -> Option<(ThreadSource, K, u64, &crate::forum::TopicSendOutcome)> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Thread(E::SendResult {
            source,
            key,
            operation,
            draft_revision,
            outcome,
        }) if *operation == op => Some((*source, *key, *draft_revision, outcome)),
        _ => None,
    })
}
#[test]
fn queued_comment_after_signout_gets_exact_typed_rejection_without_a_wire_send() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = writable_thread();
    s.command(Command::SignOut);
    assert!(s.account.signing_out());
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 9);
    assert!(matches!(send_result(&s, 1),
        Some((source, key, 9, O::Failed(_))) if source == SOURCE && key == K::thread(DISCUSSION, THREAD)
    ));
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(!s.send_busy(DISCUSSION));
}

#[test]
fn changed_profile_identity_with_comment_send_drops_queued_wire_and_never_claims_dispatched_delivery()
 {
    use crate::forum::TopicSendOutcome as O;
    for dispatched in [false, true] {
        let mut s = writable_thread();
        // The fixture has no bound profile directory: setting a positive
        // identity opens only an unavailable local draft store, not a file.
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"123"}}));
        send_comment(&mut s, SOURCE, 1, THREAD, 1, 9);
        through_send_check(&mut s, SOURCE, THREAD);
        let queued = submitted_comment(&s);
        if dispatched {
            assert_eq!(dispatch(&mut s, "sendMessage"), queued);
        }
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"456"}}));
        assert!(s.profile_identity_blocked());
        assert!(matches!(s.auth, AuthStage::Unsupported(_)));
        assert!(!s.thread.active());
        assert!(s.requests.is_empty());
        if dispatched {
            assert!(s.send_busy(DISCUSSION) && send_result(&s, 1).is_none());
            wire_reply(
                &mut s,
                &queued,
                comment_ack(
                    THREAD,
                    801,
                    queued["options"]["sending_id"].as_i64().unwrap(),
                    true,
                ),
            );
            comment_success(&mut s, THREAD, 801, 901);
            assert!(send_result(&s, 1).is_none());
            s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateClosed"}}));
            assert!(matches!(
                send_result(&s, 1),
                Some((_, _, 9, O::Unverified(_)))
            ));
        } else {
            assert!(matches!(send_result(&s, 1), Some((_, _, 9, O::Failed(_)))));
        }
        assert!(!s.send_busy(DISCUSSION));
        assert!(s.requests.is_empty());
    }
}

#[test]
fn real_zero_comment_discussion_send_targets_canonical_thread_and_ignores_predispatch_terminals() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = writable_thread();
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 9);
    assert!(s.send_busy(DISCUSSION));
    assert!(!s.send_busy(CHANNEL));
    assert_eq!(count(&s, "sendMessage"), 0);
    through_send_check(&mut s, SOURCE, THREAD);
    let q = submitted_comment(&s);
    let sending_id = q["options"]["sending_id"].as_i64().unwrap();
    assert!(sending_id > 0);
    assert_eq!(q["chat_id"], DISCUSSION);
    assert_eq!(
        q["topic_id"],
        json!({"@type":"messageTopicThread","message_thread_id":THREAD})
    );
    assert_eq!(q["options"]["paid_message_star_count"], 0);
    assert_eq!(q["options"]["allow_paid_broadcast"], false);
    assert_eq!(q["options"]["only_preview"], false);
    assert!(q["reply_to"].is_null());
    assert_eq!(
        q["input_message_content"]["text"],
        json!({"@type":"formattedText","text":"Scoped comment 🦀","entities":[]})
    );
    assert_eq!(q["input_message_content"]["clear_draft"], false);
    comment_success(&mut s, THREAD, 801, 999);
    assert!(send_result(&s, 1).is_none());
    let sent = dispatch(&mut s, "sendMessage");
    // A physically queued request could not own the prior terminal event.
    wire_reply(&mut s, &sent, comment_ack(THREAD, 801, sending_id, true));
    assert!(send_result(&s, 1).is_none() && s.send_busy(DISCUSSION));
    comment_success(&mut s, THREAD + 1, 801, 912);
    comment_success(&mut s, THREAD, 802, 913);
    assert!(send_result(&s, 1).is_none());
    comment_success(&mut s, THREAD, 801, 914);
    assert_eq!(
        send_result(&s, 1),
        Some((
            SOURCE,
            K::thread(DISCUSSION, THREAD),
            9,
            &O::Delivered { message_id: 914 }
        ))
    );
    assert!(!s.send_busy(DISCUSSION));
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    for method in ["joinChat", "viewMessages", "openMessageContent"] {
        assert_eq!(count(&s, method), 0);
    }
    assert!(
        !s.requests
            .iter()
            .any(|v| v["@type"] == "openChat" && v["chat_id"] == DISCUSSION)
    );
}
#[test]
fn comment_preflight_requires_exact_source_roots_group_reciprocal_link_and_permissions() {
    use crate::forum::TopicSendOutcome as O;
    for bad in [
        "source",
        "generation",
        "thread",
        "property",
        "source link",
        "roots",
        "group chat",
        "group membership",
        "paid",
        "reciprocal",
    ] {
        let mut s = writable_thread();
        let wrong_source = ThreadSource {
            chat_id: CHANNEL,
            message_id: POST + 1,
        };
        send_comment(
            &mut s,
            if bad == "source" {
                wrong_source
            } else {
                SOURCE
            },
            if bad == "generation" { 0 } else { 1 },
            if bad == "thread" { THREAD + 1 } else { THREAD },
            1,
            1,
        );
        if matches!(bad, "source" | "generation" | "thread") {
            assert_eq!(count(&s, "getMessageProperties"), 0, "{bad}");
        } else {
            reply(
                &mut s,
                "getMessageProperties",
                json!({"@type":"messageProperties","can_get_message_thread":bad!="property"}),
            );
            if bad != "property" {
                reply(
                    &mut s,
                    "getSupergroupFullInfo",
                    full(if bad == "source link" {
                        DISCUSSION + 1
                    } else {
                        DISCUSSION
                    }),
                );
                if bad != "source link" {
                    reply(
                        &mut s,
                        "getMessageThread",
                        native_thread(
                            DISCUSSION,
                            THREAD,
                            vec![
                                root(THREAD),
                                root(if bad == "roots" {
                                    THREAD + 3
                                } else {
                                    THREAD + 2
                                }),
                            ],
                            0,
                        ),
                    );
                    if bad != "roots" {
                        let mut c = writable_discussion_chat();
                        if bad == "group chat" {
                            c["id"] = json!(DISCUSSION + 1);
                        }
                        reply(&mut s, "getChat", c);
                        if bad != "group chat" {
                            let mut g = group(DISCUSSION_GROUP, false);
                            if bad == "group membership" {
                                g["status"] = json!({"@type":"chatMemberStatusLeft"});
                            }
                            if bad == "paid" {
                                g["paid_message_star_count"] = json!(10);
                            }
                            reply(&mut s, "getSupergroup", g);
                            if !matches!(bad, "group membership" | "paid") {
                                reply(&mut s, "getSupergroupFullInfo", full(CHANNEL + 1));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            matches!(send_result(&s, 1), Some((_, _, 1, O::Failed(_)))),
            "{bad}"
        );
        assert!(!s.send_busy(DISCUSSION), "{bad}");
        assert_eq!(count(&s, "sendMessage"), 0, "{bad}");
    }
}
#[test]
fn live_scope_and_access_revocations_remove_exact_queued_comment_without_native_retry() {
    use crate::forum::TopicSendOutcome as O;
    for change in [
        "permission",
        "block",
        "membership",
        "paid",
        "root",
        "link",
        "refresh",
        "close",
        "auth",
        "chat switch",
    ] {
        let mut s = writable_thread();
        send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
        through_send_check(&mut s, SOURCE, THREAD);
        let q = submitted_comment(&s);
        assert!(s.send_busy(DISCUSSION));
        match change {
            "permission"=>s.consume(json!({"@type":"updateChatPermissions","chat_id":DISCUSSION,"permissions":{"can_send_basic_messages":false}})),
            "block"=>s.consume(json!({"@type":"updateChatBlockList","chat_id":DISCUSSION,"block_list":{"@type":"blockListMain"}})),
            "membership"|"paid"=>{
                let mut g=group(DISCUSSION_GROUP,false);
                if change=="membership"{g["status"]=json!({"@type":"chatMemberStatusLeft"});}else{g["paid_message_star_count"]=json!(5);}
                s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
            }
            "root"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":DISCUSSION,"message_ids":[THREAD],"is_permanent":true,"from_cache":false})),
            "link"=>s.consume(json!({"@type":"updateSupergroupFullInfo","supergroup_id":DISCUSSION_GROUP,"supergroup_full_info":full(CHANNEL+1)})),
            "refresh"=>s.command(Command::Thread(C::Refresh{source:SOURCE,key:K::thread(DISCUSSION,THREAD),generation:1})),
            "close"=>s.command(Command::Thread(C::Close{source:SOURCE,generation:1})),
            "auth"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "chat switch"=>s.command(Command::OpenChat(99)),
            _=>unreachable!(),
        }
        assert!(!s.send_busy(DISCUSSION), "{change}");
        assert_eq!(count(&s, "sendMessage"), 0, "{change}");
        assert!(
            matches!(send_result(&s, 1), Some((_, _, 1, O::Failed(_)))),
            "{change}"
        );
        // Old exact canceled extra cannot now settle a draft or reserve chat.
        let before = s.events.len();
        wire_reply(
            &mut s,
            &q,
            comment_ack(
                THREAD,
                801,
                q["options"]["sending_id"].as_i64().unwrap(),
                true,
            ),
        );
        assert_eq!(s.events.len(), before, "{change}");
    }
}
#[test]
fn drained_comment_owner_survives_other_source_same_target_and_early_terminal() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = writable_thread();
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 7);
    through_send_check(&mut s, SOURCE, THREAD);
    let q = dispatch(&mut s, "sendMessage");
    let sid = q["options"]["sending_id"].as_i64().unwrap();
    s.command(Command::Thread(C::Close {
        source: SOURCE,
        generation: 1,
    }));
    assert!(s.send_busy(DISCUSSION));
    let second = ThreadSource {
        chat_id: CHANNEL,
        message_id: POST + 1,
    };
    let other = THREAD + 1000;
    open_writable(&mut s, second, 2, other);
    send_comment(&mut s, second, 2, other, 2, 7);
    assert!(matches!(send_result(&s,2),Some((src,_,7,O::Failed(_))) if src==second));
    assert_eq!(count(&s, "sendMessage"), 0);
    comment_success(&mut s, other, 801, 901);
    comment_success(&mut s, THREAD, 802, 902);
    comment_success(&mut s, THREAD, 801, 903);
    assert!(send_result(&s, 1).is_none());
    wire_reply(&mut s, &q, comment_ack(THREAD, 801, sid, true));
    assert_eq!(
        send_result(&s, 1),
        Some((
            SOURCE,
            K::thread(DISCUSSION, THREAD),
            7,
            &O::Delivered { message_id: 903 }
        ))
    );
    assert!(!s.send_busy(DISCUSSION));
    assert_eq!(last_history(&s).0, K::thread(DISCUSSION, other));
    assert!(s.thread.active());
    send_comment(&mut s, second, 2, other, 3, 8);
    assert_eq!(count(&s, "getMessageProperties"), 1);
}
#[test]
fn uncertain_native_comment_keeps_shared_chat_reservation_and_never_auto_retries() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = writable_thread();
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
    through_send_check(&mut s, SOURCE, THREAD);
    let q = dispatch(&mut s, "sendMessage");
    let sid = q["options"]["sending_id"].as_i64().unwrap();
    wire_reply(&mut s, &q, comment_ack(THREAD, 801, sid + 1, true));
    assert!(matches!(
        send_result(&s, 1),
        Some((_, _, 1, O::Unverified(_)))
    ));
    assert!(s.send_busy(DISCUSSION));
    comment_success(&mut s, THREAD, 801, 901);
    assert!(s.send_busy(DISCUSSION));
    send_comment(&mut s, SOURCE, 1, THREAD, 2, 2);
    assert!(matches!(send_result(&s, 2), Some((_, _, 2, O::Failed(_)))));
    assert_eq!(count(&s, "sendMessage"), 0);
    let mut s = writable_thread();
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
    through_send_check(&mut s, SOURCE, THREAD);
    let q = dispatch(&mut s, "sendMessage");
    wire_reply(
        &mut s,
        &q,
        comment_ack(
            THREAD,
            801,
            q["options"]["sending_id"].as_i64().unwrap(),
            true,
        ),
    );
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":DISCUSSION,"message_ids":[801],"is_permanent":true,"from_cache":false}));
    assert!(matches!(
        send_result(&s, 1),
        Some((_, _, 1, O::Unverified(_)))
    ));
    assert!(s.send_busy(DISCUSSION));
    comment_success(&mut s, THREAD, 801, 902);
    assert!(matches!(
        send_result(&s, 1),
        Some((_, _, 1, O::Delivered { message_id: 902 }))
    ));
    assert!(!s.send_busy(DISCUSSION));
}

#[test]
fn comment_reservation_competes_with_real_ordinary_send_and_poll_creation_after_navigation() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = channel_fixture();
    s.consume(json!({"@type":"updateNewChat","chat":writable_discussion_chat()}));
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(DISCUSSION_GROUP,false)}));
    s.command(Command::OpenChat(DISCUSSION));
    history(&mut s, vec![]);
    s.command(Command::SendText {
        chat_id: DISCUSSION,
        text: "Ordinary message".into(),
    });
    let q = dispatch(&mut s, "sendMessage");
    let mut pending = comment(DISCUSSION, None, 801, "Ordinary message");
    pending["is_outgoing"] = json!(true);
    pending["sending_state"] = json!({"@type":"messageSendingStatePending"});
    wire_reply(&mut s, &q, pending.clone());
    assert!(s.send_busy(DISCUSSION));
    s.command(Command::OpenChat(CHANNEL));
    history(&mut s, vec![post(POST, 0)]);
    open_writable(&mut s, SOURCE, 1, THREAD);
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
    assert!(matches!(send_result(&s, 1), Some((_, _, 1, O::Failed(_)))));
    assert!(s.send_busy(DISCUSSION));
    pending["id"] = json!(901);
    pending["sending_state"] = Value::Null;
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":801,"message":pending}));
    assert!(!s.send_busy(DISCUSSION));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Sent {
            chat_id: DISCUSSION
        }
    )));
    send_comment(&mut s, SOURCE, 1, THREAD, 2, 2);
    through_send_check(&mut s, SOURCE, THREAD);
    let q = dispatch(&mut s, "sendMessage");
    assert!(s.scoped_send_busy(DISCUSSION));
    s.command(Command::OpenChat(DISCUSSION));
    history(&mut s, vec![]);
    s.command(Command::SendText {
        chat_id: DISCUSSION,
        text: "Do not compete".into(),
    });
    s.command(Command::RequestPollCreation {
        chat_id: DISCUSSION,
        generation: 1,
    });
    assert_eq!(count(&s, "sendMessage"), 0);
    assert_eq!(count(&s, "getOption"), 0);
    assert!(s.send_busy(DISCUSSION));
    wire_reply(
        &mut s,
        &q,
        comment_ack(
            THREAD,
            803,
            q["options"]["sending_id"].as_i64().unwrap(),
            true,
        ),
    );
    comment_success(&mut s, THREAD, 803, 903);
    assert!(matches!(
        send_result(&s, 2),
        Some((_, _, 2, O::Delivered { message_id: 903 }))
    ));
    assert!(!s.send_busy(DISCUSSION));
}

#[test]
fn read_only_comment_access_can_be_reverified_but_live_denial_cancels_preflight() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = verified();
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[]}),
    );
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
    assert!(matches!(send_result(&s, 1), Some((_, _, 1, O::Failed(_)))));
    assert_eq!(count(&s, "getMessageProperties"), 0);
    s.command(Command::Thread(C::Refresh {
        source: SOURCE,
        key: K::thread(DISCUSSION, THREAD),
        generation: 1,
    }));
    through_source(&mut s, SOURCE);
    reply(
        &mut s,
        "getMessageThread",
        native_thread(DISCUSSION, THREAD, vec![root(THREAD), root(702)], 0),
    );
    reply(&mut s, "getChat", writable_discussion_chat());
    reply(&mut s, "getSupergroup", group(DISCUSSION_GROUP, false));
    reply(&mut s, "getSupergroupFullInfo", full(CHANNEL));
    reply(
        &mut s,
        "getMessageThreadHistory",
        json!({"@type":"messages","messages":[]}),
    );
    send_comment(&mut s, SOURCE, 1, THREAD, 2, 2);
    assert!(s.send_busy(DISCUSSION));
    s.consume(json!({"@type":"updateChatPermissions","chat_id":DISCUSSION,"permissions":{"can_send_basic_messages":false}}));
    assert!(matches!(send_result(&s, 2), Some((_, _, 2, O::Failed(_)))));
    assert!(!s.send_busy(DISCUSSION));
    reply(
        &mut s,
        "getMessageProperties",
        json!({"@type":"messageProperties","can_get_message_thread":true}),
    );
    assert_eq!(count(&s, "getSupergroupFullInfo"), 0);
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Thread(E::WriteAccess {
            source: SOURCE,
            allowed: false,
            ..
        })
    )));
}

#[test]
fn comment_native_text_normalization_does_not_false_lock_or_accept_mismatched_early_content() {
    use crate::forum::TopicSendOutcome as O;
    let mut s = writable_thread();
    s.command(Command::Thread(C::SendText {
        source: SOURCE,
        key: K::thread(DISCUSSION, THREAD),
        generation: 1,
        operation: 1,
        draft_revision: 1,
        text: "  Scoped comment 🦀  ".into(),
    }));
    through_send_check(&mut s, SOURCE, THREAD);
    let q = dispatch(&mut s, "sendMessage");
    assert_eq!(
        q["input_message_content"]["text"]["text"],
        "  Scoped comment 🦀  "
    );
    // TDLib's signed process_input_message_text/get_formatted_text normalizes
    // whitespace; the exact sending_id / @extra and accepted native text
    // correlate delivery instead of comparing the raw unprocessed draft.
    let mut wrong = comment_ack(THREAD, 901, 0, false);
    wrong["content"]["text"]["text"] = json!("Wrong native content");
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":801,"message":wrong}));
    wire_reply(
        &mut s,
        &q,
        comment_ack(
            THREAD,
            801,
            q["options"]["sending_id"].as_i64().unwrap(),
            true,
        ),
    );
    assert!(matches!(
        send_result(&s, 1),
        Some((_, _, 1, O::Unverified(_)))
    ));
    assert!(s.send_busy(DISCUSSION));
    comment_success(&mut s, THREAD, 801, 902);
    assert!(matches!(
        send_result(&s, 1),
        Some((_, _, 1, O::Delivered { message_id: 902 }))
    ));
    assert!(!s.send_busy(DISCUSSION));
}

#[test]
fn retained_review_cannot_open_a_thread_behind_the_member_overview() {
    use crate::members::MemberCommand as M;
    let mut s = channel_fixture();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    reviewed(&mut s, SOURCE, true);
    s.command(Command::Members(M::Browse {
        chat_id: CHANNEL,
        generation: 1,
    }));
    assert!(s.members_open());
    let before = count(&s, "getMessageProperties");
    s.command(Command::Thread(C::Open {
        source: SOURCE,
        generation: 1,
    }));
    assert!(!s.thread.active());
    assert!(s.members_open());
    assert_eq!(count(&s, "getMessageProperties"), before);
    s.command(Command::Members(M::Dismiss {
        chat_id: CHANNEL,
        generation: 1,
    }));
    s.command(Command::Thread(C::Open {
        source: SOURCE,
        generation: 2,
    }));
    assert!(s.thread.active());
    assert!(!s.members_open());
    assert_eq!(count(&s, "getMessageProperties"), before + 1);
}

#[test]
fn advanced_schedule_reserves_only_canonical_comment_chat_and_exact_native_result() {
    use crate::{
        TextDeliveryLimits, TextDeliveryMode as M, TextDeliveryOutcome as O,
        forum::TopicSendOutcome as T,
    };
    const NOW: i64 = 1_800_000_000;
    for dispatched in [false, true] {
        let mut s = channel_fixture();
        s.consume(json!({"@type":"updateNewChat","chat":writable_discussion_chat()}));
        s.consume(json!({"@type":"updateSupergroup","supergroup":group(DISCUSSION_GROUP,false)}));
        s.command(Command::OpenChat(DISCUSSION));
        history(&mut s, vec![]);
        assert_eq!(s.access.can_send_with_options(DISCUSSION), Some(true));
        s.command(Command::RequestTextDelivery {
            chat_id: DISCUSSION,
            generation: 1,
        });
        reply(
            &mut s,
            "getOption",
            json!({"@type":"optionValueInteger","value":NOW.to_string()}),
        );
        let limits: TextDeliveryLimits = s
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::TextDeliveryReady {
                    chat_id: DISCUSSION,
                    generation: 1,
                    result: Ok(l),
                } => Some(l.clone()),
                _ => None,
            })
            .unwrap();
        let send_date = NOW + 600;
        s.command(Command::SendTextWithOptions {
            chat_id: DISCUSSION,
            generation: 1,
            token: limits.token,
            text: "Advanced schedule".into(),
            spans: vec![],
            mode: M::Scheduled {
                send_date,
                silent: true,
            },
        });
        reply(&mut s, "getChat", writable_discussion_chat());
        reply(&mut s, "getSupergroup", group(DISCUSSION_GROUP, false));
        reply(
            &mut s,
            "getOption",
            json!({"@type":"optionValueInteger","value":NOW.to_string()}),
        );
        let request = if dispatched {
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
        assert_eq!(request["chat_id"], DISCUSSION);
        assert!(request["topic_id"].is_null());
        s.command(Command::OpenChat(CHANNEL));
        history(&mut s, vec![post(POST, 0)]);
        open_writable(&mut s, SOURCE, 1, THREAD);
        assert_eq!(s.send_busy(DISCUSSION), dispatched);
        let result = |s: &State| {
            s.events.iter().rev().find_map(|event| match event {
                Event::TextDeliveryResult {
                    chat_id: DISCUSSION,
                    generation: 1,
                    token,
                    outcome,
                } if *token == limits.token => Some(outcome.clone()),
                _ => None,
            })
        };
        let mut pending = comment(DISCUSSION, None, 801, "Advanced schedule");
        pending["is_outgoing"] = json!(true);
        pending["scheduling_state"] = json!({"@type":"messageSchedulingStateSendAtDate","send_date":send_date,"repeat_period":0});
        pending["sending_state"] =
            json!({"@type":"messageSendingStatePending","sending_id":limits.token});
        if dispatched {
            send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
            assert!(matches!(send_result(&s, 1), Some((_, _, 1, T::Failed(_)))));
            assert_eq!(count(&s, "getMessageProperties"), 0);
            wire_reply(&mut s, &request, pending.clone());
            // A comment's matching numeric old ID must not settle the ordinary
            // schedule, and the native schedule must not clear a thread draft.
            comment_success(&mut s, THREAD, 801, 901);
            assert!(result(&s).is_none());
            pending["id"] = json!(1500);
            pending["sending_state"] = Value::Null;
            s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":801,"message":pending}));
            assert_eq!(
                result(&s),
                Some(O::Scheduled {
                    message_id: 1500,
                    send_date
                })
            );
        } else {
            assert!(matches!(result(&s), Some(O::Rejected(_))));
            wire_reply(&mut s, &request, pending);
            assert!(matches!(result(&s), Some(O::Rejected(_))));
        }
        assert!(!s.send_busy(DISCUSSION));
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::Sent {
                chat_id: DISCUSSION
            }
        )));
        send_comment(&mut s, SOURCE, 1, THREAD, 2, 2);
        assert_eq!(count(&s, "getMessageProperties"), 1);
        assert!(s.scoped_send_busy(DISCUSSION));
    }
}

#[test]
fn dispatched_comment_blocks_advanced_send_in_canonical_group_but_not_read_only_native_list() {
    use crate::{TextDeliveryOutcome as O, forum::TopicSendOutcome as T};
    let mut s = writable_thread();
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
    through_send_check(&mut s, SOURCE, THREAD);
    let request = dispatch(&mut s, "sendMessage");
    s.consume(json!({"@type":"updateNewChat","chat":writable_discussion_chat()}));
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(DISCUSSION_GROUP,false)}));
    s.command(Command::OpenChat(DISCUSSION));
    history(&mut s, vec![]);
    assert_eq!(s.access.can_send_with_options(DISCUSSION), Some(true));
    s.command(Command::RequestTextDelivery {
        chat_id: DISCUSSION,
        generation: 1,
    });
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            chat_id: DISCUSSION,
            generation: 1,
            result: Err(_)
        }
    )));
    assert_eq!(count(&s, "getOption"), 0);
    s.command(Command::RequestScheduledMessages {
        chat_id: DISCUSSION,
        generation: 1,
    });
    reply(
        &mut s,
        "getChatScheduledMessages",
        json!({"@type":"messages","messages":[]}),
    );
    assert!(s.events.iter().any(|e|matches!(e,Event::ScheduledMessages{chat_id:DISCUSSION,generation:1,result:Ok(l)}if l.messages.is_empty())));
    assert!(s.send_busy(DISCUSSION));
    wire_reply(
        &mut s,
        &request,
        comment_ack(
            THREAD,
            801,
            request["options"]["sending_id"].as_i64().unwrap(),
            true,
        ),
    );
    comment_success(&mut s, THREAD, 801, 901);
    assert!(matches!(
        send_result(&s, 1),
        Some((_, _, 1, T::Delivered { message_id: 901 }))
    ));
    assert!(!s.send_busy(DISCUSSION));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryResult {
            outcome: O::Sent | O::Scheduled { .. },
            ..
        }
    )));
    s.command(Command::RequestTextDelivery {
        chat_id: DISCUSSION,
        generation: 2,
    });
    assert_eq!(count(&s, "getOption"), 1);
}

#[cfg(unix)]
#[test]
fn reviewed_voice_and_comments_share_exact_native_send_ownership_across_views() {
    use crate::{
        forum::TopicSendOutcome as O,
        voice::{Intent, Recording, Update},
    };
    let dir = super::voice_tests::Temp::new();
    let mut s = channel_fixture();
    s.options.data_dir = dir.0.clone();
    let mut chat = writable_discussion_chat();
    chat["permissions"]["can_send_voice_notes"] = json!(true);
    s.consume(json!({"@type":"updateNewChat","chat":chat}));
    s.consume(json!({"@type":"updateSupergroup","supergroup":group(DISCUSSION_GROUP,false)}));
    s.command(Command::OpenChat(DISCUSSION));
    history(&mut s, vec![]);
    let check = |s: &mut State, generation| {
        s.command(Command::Voice(Intent::Check {
            chat_id: DISCUSSION,
            generation,
        }));
    };
    check(&mut s, 1);
    reply(&mut s, "getChat", chat.clone());
    reply(&mut s, "getSupergroup", group(DISCUSSION_GROUP, false));
    let permit = s
        .events
        .iter()
        .find_map(|e| match e {
            Event::Voice(Update::Permission {
                generation: 1,
                result: Ok(p),
                ..
            }) => Some(p.clone()),
            _ => None,
        })
        .expect("fresh ordinary voice permission");
    s.command(Command::Voice(Intent::Send {
        recording: Recording::fixture(permit.clone()),
        permit,
    }));
    reply(&mut s, "getChat", chat.clone());
    reply(&mut s, "getSupergroup", group(DISCUSSION_GROUP, false));
    let q = dispatch(&mut s, "sendMessage");
    assert_eq!(q["input_message_content"]["@type"], "inputMessageVoiceNote");
    assert!(s.send_busy(DISCUSSION));
    s.command(Command::OpenChat(CHANNEL));
    history(&mut s, vec![post(POST, 0)]);
    open_writable(&mut s, SOURCE, 1, THREAD);
    send_comment(&mut s, SOURCE, 1, THREAD, 1, 1);
    assert!(matches!(send_result(&s, 1), Some((_, _, 1, O::Failed(_)))));
    assert!(s.send_busy(DISCUSSION));
    let mut voice = json!({"@type":"message","chat_id":DISCUSSION,"id":91,"is_outgoing":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,"sending_state":{"@type":"messageSendingStatePending"},"content":{"@type":"messageVoiceNote","voice_note":{"@type":"voiceNote","duration":2,"voice":{"@type":"file","id":77,"size":4508,"local":{"@type":"localFile"},"remote":{"@type":"remoteFile","is_uploading_active":true,"uploaded_size":100}}}}});
    wire_reply(&mut s, &q, voice.clone());
    comment_success(&mut s, THREAD, 91, 902);
    assert!(
        s.send_busy(DISCUSSION),
        "comment cannot settle ordinary voice"
    );
    voice["id"] = json!(100);
    voice["sending_state"] = Value::Null;
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":91,"message":voice}));
    assert!(!s.send_busy(DISCUSSION));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Voice(Update::Result {
            generation: 1,
            result: Ok(()),
            ..
        })
    )));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::Sent {
            chat_id: DISCUSSION
        }
    )));
    send_comment(&mut s, SOURCE, 1, THREAD, 2, 2);
    through_send_check(&mut s, SOURCE, THREAD);
    let q = dispatch(&mut s, "sendMessage");
    assert!(s.scoped_send_busy(DISCUSSION));
    s.command(Command::OpenChat(DISCUSSION));
    history(&mut s, vec![]);
    let prior = count(&s, "getChat");
    check(&mut s, 2);
    assert_eq!(count(&s, "getChat"), prior);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Voice(Update::Permission {
            generation: 2,
            result: Err(_),
            ..
        })
    )));
    wire_reply(
        &mut s,
        &q,
        comment_ack(
            THREAD,
            803,
            q["options"]["sending_id"].as_i64().unwrap(),
            true,
        ),
    );
    comment_success(&mut s, THREAD, 803, 903);
    assert!(!s.send_busy(DISCUSSION));
    assert!(matches!(
        send_result(&s, 2),
        Some((_, _, 2, O::Delivered { message_id: 903 }))
    ));
    check(&mut s, 3);
    reply(&mut s, "getChat", chat);
    reply(&mut s, "getSupergroup", group(DISCUSSION_GROUP, false));
    assert!(s.events.iter().any(
        |e| matches!(e,Event::Voice(Update::Permission{generation:3,result:Ok(p),..}) if p.valid())
    ));
}
