use super::*;
use crate::{EmojiReaction, ReactionChoice, ReactionOperation};

fn em(emoji: &str) -> Value {
    json!({"@type":"reactionTypeEmoji","emoji":emoji})
}
fn custom() -> Value {
    json!({"@type":"reactionTypeCustomEmoji","custom_emoji_id":"123456"})
}
fn paid() -> Value {
    json!({"@type":"reactionTypePaid"})
}
fn entry(t: Value, count: i32, chosen: bool) -> Value {
    json!({"@type":"messageReaction","type":t,"total_count":count,"is_chosen":chosen,
        "used_sender_id":null,"recent_sender_ids":[]})
}
fn info(items: Vec<Value>) -> Value {
    json!({"@type":"messageInteractionInfo","view_count":0,"forward_count":0,"reply_info":null,
      "reactions":{"@type":"messageReactions","reactions":items,"are_tags":false,"paid_reactors":[],"can_get_added_reactions":true}})
}
fn msg(interaction: Value) -> Value {
    let mut m = raw(42, 100, "react here");
    m["interaction_info"] = interaction;
    m["edit_date"] = json!(0);
    m["self_destruct_type"] = Value::Null;
    m
}
fn available(t: Value, needs_premium: bool) -> Value {
    json!({"@type":"availableReaction","type":t,"needs_premium":needs_premium})
}
fn catalog() -> Value {
    json!({"@type":"availableReactions","top_reactions":[available(em("👍"),false),available(paid(),false),available(em("🥰"),true)],
      "recent_reactions":[available(em("👍"),false),available(custom(),false)],
      "popular_reactions":[available(em("❤️"),false)],"allow_custom_emoji":true,"are_tags":false,"unavailability_reason":null})
}
fn setup(initial: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"title":"Group","type":{"@type":"chatTypeBasicGroup","basic_group_id":7},
        "has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":false,"can_react_to_messages":true}}}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}}));
    s.command(Command::OpenChat(42));
    history(&mut s, vec![msg(initial)]);
    s
}
fn pick(s: &mut State, interaction: Value, available: Value) -> (u64, Vec<ReactionChoice>) {
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    reply(s, "getMessage", msg(interaction));
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "getMessageAvailableReactions")
        .unwrap();
    assert_eq!(req["chat_id"], 42);
    assert_eq!(req["message_id"], 100);
    assert!((5..=25).contains(&req["row_size"].as_i64().unwrap()));
    reply(s, "getMessageAvailableReactions", available);
    match s.events.back() {
        Some(Event::ReactionsReady {
            token,
            chat_id: 42,
            message_id: 100,
            choices,
        }) => (*token, choices.clone()),
        _ => panic!("missing native catalog event"),
    }
}
fn set(s: &mut State, token: u64, emoji: &str, operation: ReactionOperation) {
    s.command(Command::SetReaction {
        token,
        chat_id: 42,
        message_id: 100,
        emoji: emoji.into(),
        operation,
    })
}
fn prepare(
    s: &mut State,
    token: u64,
    emoji: &str,
    op: ReactionOperation,
    interaction: Value,
    available: Value,
) {
    set(s, token, emoji, op);
    reply(s, "getMessage", msg(interaction));
    reply(s, "getMessageAvailableReactions", available);
}
fn count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == typ).count()
}
fn update(s: &mut State, interaction: Value) {
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":42,"message_id":100,"interaction_info":interaction}));
}
fn displayed(s: &State) -> Option<Vec<EmojiReaction>> {
    s.view.rows[&100].reactions.clone()
}
fn ack(s: &State, token: u64) -> bool {
    s.events.iter().any(|e|matches!(e,Event::ReactionResult{token:t,chat_id:42,message_id:100,emoji:Some(_),result:Ok(())}if *t==token))
}
#[test]
fn standard_projection_is_actual_and_malformed_tags_or_unknown_never_infer_counts() {
    let mut snapshot = info(vec![
        entry(em("👍"), 7, true),
        entry(custom(), 12, false),
        entry(paid(), 100, false),
    ]);
    let s = setup(snapshot.clone());
    assert_eq!(
        displayed(&s),
        Some(vec![EmojiReaction {
            emoji: "👍".into(),
            total_count: 7,
            is_chosen: true
        }])
    );
    snapshot["reactions"]["are_tags"] = json!(true);
    assert_eq!(displayed(&setup(snapshot)), None);
    let mut bad = entry(em("👍"), 3, false);
    bad.as_object_mut().unwrap().remove("is_chosen");
    assert_eq!(displayed(&setup(info(vec![bad]))), None);
    assert_eq!(
        displayed(&setup(info(vec![entry(em("👍"), -1, false)]))),
        None
    );
    assert_eq!(
        displayed(&setup(info(vec![
            entry(em("👍"), 2, false),
            entry(em("👍"), 3, true)
        ]))),
        None
    );
    assert_eq!(displayed(&setup(Value::Null)), Some(vec![]));
}
#[test]
fn catalog_filters_nonstandard_premium_and_duplicates_without_any_mutation() {
    let initial = info(vec![entry(em("👍"), 5, false)]);
    let mut s = setup(initial.clone());
    assert_eq!(s.access.can_send(42), Some(false));
    s.command(Command::SelectMessage {
        chat_id: 42,
        message_id: 100,
    });
    reply(
        &mut s,
        "getMessageProperties",
        json!({"@type":"messageProperties"}),
    );
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_react: true,
            ..
        })
    ));
    assert_eq!(count(&s, "getMessageAvailableReactions"), 0);
    let (_, choices) = pick(&mut s, initial, catalog());
    assert_eq!(
        choices,
        vec![
            ReactionChoice {
                emoji: "👍".into(),
                operation: ReactionOperation::Add
            },
            ReactionChoice {
                emoji: "❤️".into(),
                operation: ReactionOperation::Add
            }
        ]
    );
    assert_eq!(count(&s, "addMessageReaction"), 0);
    assert_eq!(count(&s, "removeMessageReaction"), 0);
}
#[test]
fn exact_add_ack_does_not_invent_counts_and_live_state_beats_stale_refresh() {
    let initial = info(vec![entry(em("👍"), 5, false)]);
    let mut s = setup(initial.clone());
    let (token, _) = pick(&mut s, initial.clone(), catalog());
    set(&mut s, token, "👍", ReactionOperation::Add);
    assert_eq!(count(&s, "addMessageReaction"), 0);
    reply(&mut s, "getMessage", msg(initial.clone()));
    assert_eq!(count(&s, "addMessageReaction"), 0);
    reply(&mut s, "getMessageAvailableReactions", catalog());
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "addMessageReaction")
        .unwrap();
    assert_eq!(req["chat_id"], 42);
    assert_eq!(req["message_id"], 100);
    assert_eq!(req["reaction_type"], em("👍"));
    assert_eq!(req["is_big"], false);
    assert_eq!(req["update_recent_reactions"], false);
    assert!(!ack(&s, token));
    reply(&mut s, "addMessageReaction", json!({"@type":"ok"}));
    assert!(ack(&s, token));
    assert_eq!(displayed(&s).unwrap()[0].total_count, 5);
    assert!(!displayed(&s).unwrap()[0].is_chosen);
    // Reopen while native state is outstanding; must not create a duplicate.
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::ReactionResult {
            emoji: None,
            result: Err(_),
            ..
        })
    ));
    update(&mut s, info(vec![entry(em("👍"), 7, true)]));
    assert_eq!(displayed(&s).unwrap()[0].total_count, 7);
    assert!(displayed(&s).unwrap()[0].is_chosen);
    reply(&mut s, "getMessage", msg(initial)); // earlier queued refresh
    assert_eq!(displayed(&s).unwrap()[0].total_count, 7);
    assert!(displayed(&s).unwrap()[0].is_chosen);
}
#[test]
fn chosen_own_emoji_removal_works_when_no_longer_in_available_additions() {
    let initial = info(vec![
        entry(em("👋"), 3, true),
        entry(em("👍"), 9, false),
        entry(custom(), 2, false),
    ]);
    let mut s = setup(initial.clone());
    let (token, choices) = pick(&mut s, initial.clone(), catalog());
    assert_eq!(
        choices,
        vec![ReactionChoice {
            emoji: "👋".into(),
            operation: ReactionOperation::Remove
        }]
    );
    prepare(
        &mut s,
        token,
        "👋",
        ReactionOperation::Remove,
        initial,
        catalog(),
    );
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "removeMessageReaction")
        .unwrap();
    assert_eq!(req["reaction_type"], em("👋"));
    assert_eq!(req["chat_id"], 42);
    assert_eq!(req["message_id"], 100);
    let wire = dispatch(&mut s, "removeMessageReaction");
    update(
        &mut s,
        info(vec![entry(em("👋"), 2, false), entry(em("👍"), 9, false)]),
    );
    assert!(!ack(&s, token));
    assert!(!displayed(&s).unwrap()[0].is_chosen);
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(ack(&s, token));
    assert_eq!(count(&s, "getMessage"), 0); // early authoritative update already arrived
}
#[test]
fn chosen_custom_or_paid_blocks_add_and_never_exposes_remove() {
    for t in [custom(), paid()] {
        let initial = info(vec![entry(t, 3, true), entry(em("👍"), 5, false)]);
        let mut s = setup(initial.clone());
        let (token, choices) = pick(&mut s, initial, catalog());
        assert!(choices.is_empty());
        set(&mut s, token, "👍", ReactionOperation::Add);
        assert!(
            matches!(s.events.back(),Some(Event::ReactionResult{token:t,emoji:Some(e),result:Err(_),..})if *t==token&&e=="👍")
        );
        assert_eq!(count(&s, "addMessageReaction"), 0);
        assert_eq!(count(&s, "removeMessageReaction"), 0);
    }
}
#[test]
fn reaction_permissions_are_independent_and_disabled_add_does_not_forbid_exact_own_remove() {
    let own = info(vec![entry(em("👋"), 1, true)]);
    let mut s = setup(own.clone());
    s.consume(json!({"@type":"updateChatPermissions","chat_id":42,"permissions":{"@type":"chatPermissions","can_send_basic_messages":false,"can_react_to_messages":false}}));
    let (t, choices) = pick(&mut s, own.clone(), catalog());
    assert_eq!(
        choices,
        vec![ReactionChoice {
            emoji: "👋".into(),
            operation: ReactionOperation::Remove
        }]
    );
    prepare(&mut s, t, "👋", ReactionOperation::Remove, own, catalog());
    assert_eq!(count(&s, "removeMessageReaction"), 1);
    let mut s = setup(Value::Null);
    s.consume(json!({"@type":"updateChatPermissions","chat_id":42,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_react_to_messages":false}}));
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    assert_eq!(count(&s, "getMessage"), 0);
}
#[test]
fn stale_catalog_message_and_permission_rejections_correlate_attempted_emoji() {
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    s.consume(json!({"@type":"updateChatAvailableReactions","chat_id":42,"available_reactions":{"@type":"chatAvailableReactionsSome","reactions":[],"max_reaction_count":1}}));
    set(&mut s, t, "👍", ReactionOperation::Add);
    assert!(
        matches!(s.events.back(),Some(Event::ReactionResult{token,emoji:Some(e),result:Err(_),..})if *token==t&&e=="👍")
    );
    assert_eq!(count(&s, "addMessageReaction"), 0);
    let (t2, _) = pick(&mut s, Value::Null, catalog());
    set(&mut s, t2, "👍", ReactionOperation::Add);
    s.consume(json!({"@type":"updateChatPermissions","chat_id":42,"permissions":{"can_react_to_messages":false}}));
    reply(&mut s, "getMessage", msg(Value::Null));
    assert!(
        matches!(s.events.back(),Some(Event::ReactionResult{token,emoji:Some(e),result:Err(_),..})if *token==t2&&e=="👍")
    );
    assert_eq!(count(&s, "addMessageReaction"), 0);
}
#[test]
fn fresh_catalog_refuses_removed_or_newly_premium_emoji() {
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    let mut changed = catalog();
    changed["top_reactions"] = json!([available(em("👍"), true)]);
    changed["recent_reactions"] = json!([]);
    prepare(
        &mut s,
        t,
        "👍",
        ReactionOperation::Add,
        Value::Null,
        changed,
    );
    assert!(
        matches!(s.events.back(),Some(Event::ReactionResult{token,emoji:Some(e),result:Err(_),..})if *token==t&&e=="👍")
    );
    assert_eq!(count(&s, "addMessageReaction"), 0);
}
#[test]
fn fresh_native_message_is_published_before_catalog_and_changed_own_state_rejects_review() {
    let mut s = setup(Value::Null);
    s.events.clear();
    let initial = info(vec![entry(em("👍"), 4, false)]);
    let (t, _) = pick(&mut s, initial.clone(), catalog());
    let i=s.events.iter().position(|e|matches!(e,Event::Message(m)if m.reactions.as_ref().is_some_and(|r|r[0].total_count==4))).unwrap();
    let j = s
        .events
        .iter()
        .position(|e| matches!(e,Event::ReactionsReady{token,..}if *token==t))
        .unwrap();
    assert!(i < j);
    set(&mut s, t, "👍", ReactionOperation::Add);
    reply(
        &mut s,
        "getMessage",
        msg(info(vec![entry(em("👍"), 5, true)])),
    );
    assert_eq!(count(&s, "addMessageReaction"), 0);
    assert!(displayed(&s).unwrap()[0].is_chosen);
    assert!(
        matches!(s.events.back(),Some(Event::ReactionResult{token,emoji:Some(e),result:Err(_),..})if *token==t&&e=="👍")
    );
}
#[test]
fn late_history_does_not_replace_authoritative_interaction_info() {
    let mut s = setup(Value::Null);
    s.command(Command::OpenChat(42));
    update(&mut s, info(vec![entry(em("❤️"), 12, false)]));
    history(&mut s, vec![msg(Value::Null)]);
    assert_eq!(
        displayed(&s),
        Some(vec![EmojiReaction {
            emoji: "❤️".into(),
            total_count: 12,
            is_chosen: false
        }])
    );
}
#[test]
fn explicit_cancellation_and_signout_stop_pre_wire_reactions() {
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    set(&mut s, t, "👍", ReactionOperation::Add);
    s.command(Command::SignOut);
    assert!(s.events.iter().any(|e|matches!(e,Event::ReactionResult{token,emoji:Some(e),result:Err(_),..}if *token==t&&e=="👍")));
    reply(&mut s, "getMessage", msg(Value::Null));
    assert_eq!(count(&s, "addMessageReaction"), 0);
    reply(&mut s, "logOut", json!({"@type":"ok"}));
    authorize(&mut s, "authorizationStateLoggingOut");
    s.finished_close();
    assert!(s.view.rows.is_empty());
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    s.command(Command::CancelReactions { token: t });
    set(&mut s, t, "👍", ReactionOperation::Add);
    assert_eq!(count(&s, "addMessageReaction"), 0);
}
#[test]
fn actual_error_is_not_ack_and_can_retry_after_native_rejection() {
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    prepare(
        &mut s,
        t,
        "👍",
        ReactionOperation::Add,
        Value::Null,
        catalog(),
    );
    reply(
        &mut s,
        "addMessageReaction",
        json!({"@type":"error","code":403,"message":"REACTION_INVALID"}),
    );
    assert!(!ack(&s, t));
    assert_eq!(displayed(&s), Some(vec![]));
    assert!(
        matches!(s.events.back(),Some(Event::ReactionResult{token,emoji:Some(e),result:Err(_),..})if *token==t&&e=="👍")
    );
    let (next, _) = pick(&mut s, Value::Null, catalog());
    assert!(next > t);
}
#[test]
fn reopened_history_outranks_an_older_ack_refresh_and_releases_exact_pending() {
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    prepare(
        &mut s,
        t,
        "👍",
        ReactionOperation::Add,
        Value::Null,
        catalog(),
    );
    reply(&mut s, "addMessageReaction", json!({"@type":"ok"}));
    assert!(ack(&s, t));
    s.command(Command::OpenChat(42));
    history(&mut s, vec![msg(info(vec![entry(em("👍"), 8, true)]))]);
    assert_eq!(displayed(&s).unwrap()[0].total_count, 8);
    reply(&mut s, "getMessage", msg(Value::Null));
    assert_eq!(displayed(&s).unwrap()[0].total_count, 8);
    assert!(displayed(&s).unwrap()[0].is_chosen);
    let (_, choices) = pick(&mut s, info(vec![entry(em("👍"), 8, true)]), catalog());
    assert_eq!(
        choices,
        vec![ReactionChoice {
            emoji: "👍".into(),
            operation: ReactionOperation::Remove
        }]
    );
}
#[test]
fn malformed_mutation_response_keeps_duplicate_guard_until_actual_state() {
    let mut s = setup(Value::Null);
    let (t, _) = pick(&mut s, Value::Null, catalog());
    prepare(
        &mut s,
        t,
        "👍",
        ReactionOperation::Add,
        Value::Null,
        catalog(),
    );
    reply(
        &mut s,
        "addMessageReaction",
        json!({"@type":"messageReaction"}),
    );
    assert!(!ack(&s, t));
    assert_eq!(displayed(&s), Some(vec![]));
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::ReactionResult {
            emoji: None,
            result: Err(_),
            ..
        })
    ));
    reply(
        &mut s,
        "getMessage",
        msg(info(vec![entry(em("👍"), 1, true)])),
    );
    assert_eq!(
        displayed(&s),
        Some(vec![EmojiReaction {
            emoji: "👍".into(),
            total_count: 1,
            is_chosen: true
        }])
    );
    assert!(!ack(&s, t));
    let (_, choices) = pick(&mut s, info(vec![entry(em("👍"), 1, true)]), catalog());
    assert_eq!(
        choices,
        vec![ReactionChoice {
            emoji: "👍".into(),
            operation: ReactionOperation::Remove
        }]
    );
}
#[test]
fn formatting_only_revision_before_picker_or_confirm_fails_exactly_and_preview_masks_spoiler() {
    let mut s = setup(Value::Null);
    let mut hidden = msg(Value::Null);
    hidden["content"]["text"]["entities"] = json!([{"@type":"textEntity","offset":0,"length":5,"type":{"@type":"textEntityTypeSpoiler"}}]);
    s.consume(json!({"@type":"updateNewMessage","message":hidden}));
    assert!(s.view.rows[&100].formatting.has_spoiler());
    assert!(!s.view.rows[&100].preview_text().contains("react"));
    let mut changed = hidden.clone();
    changed["content"]["text"]["entities"] =
        json!([{"@type":"textEntity","offset":0,"length":5,"type":{"@type":"textEntityTypeBold"}}]);
    // A changed server source with the same displayed raw text is never offered.
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    reply(&mut s, "getMessage", changed.clone());
    assert!(matches!(
        s.events.back(),
        Some(Event::ReactionResult {
            emoji: None,
            result: Err(_),
            ..
        })
    ));
    assert_eq!(count(&s, "getMessageAvailableReactions"), 0);
    // A fresh exact review passes, but a second invisible formatting-only
    // revision during confirmation is not sent.
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    reply(&mut s, "getMessage", hidden.clone());
    reply(&mut s, "getMessageAvailableReactions", catalog());
    let token = match s.events.back() {
        Some(Event::ReactionsReady { token, .. }) => *token,
        _ => panic!("expected actual catalog"),
    };
    set(&mut s, token, "👍", ReactionOperation::Add);
    reply(&mut s, "getMessage", changed);
    assert!(
        matches!(s.events.back(),Some(Event::ReactionResult{token:t,emoji:Some(e),result:Err(_),..})if *t==token&&e=="👍")
    );
    assert_eq!(count(&s, "addMessageReaction"), 0);
    assert!(!s.view.rows[&100].preview_text().contains("react"));
}
#[test]
fn real_formatting_edit_and_edit_date_update_allow_a_new_exact_review() {
    let mut s = setup(Value::Null);
    let mut edited = msg(Value::Null);
    edited["edit_date"] = json!(20);
    edited["content"]["text"]["entities"] =
        json!([{"@type":"textEntity","offset":0,"length":5,"type":{"@type":"textEntityTypeBold"}}]);
    s.consume(json!({"@type":"updateMessageContent","chat_id":42,"message_id":100,"new_content":edited["content"]}));
    s.consume(json!({"@type":"updateMessageEdited","chat_id":42,"message_id":100,"edit_date":20,"reply_markup":null}));
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    reply(&mut s, "getMessage", edited);
    reply(&mut s, "getMessageAvailableReactions", catalog());
    assert!(matches!(
        s.events.back(),
        Some(Event::ReactionsReady { .. })
    ));
}
#[test]
fn same_caption_replaced_media_identity_is_not_a_reviewed_reaction_source() {
    let mut s = setup(Value::Null);
    let file = |id: i32| {
        json!({"@type":"file","id":id,"size":3,"expected_size":3,
        "local":{"@type":"localFile","path":"","can_be_downloaded":true,"is_downloading_active":false,"is_downloading_completed":false},
        "remote":{"@type":"remoteFile","id":"opaque","is_uploading_active":false,"is_uploading_completed":true}})
    };
    let mut media = msg(Value::Null);
    media["self_destruct_in"] = json!(0.0);
    media["ephemeral_message_id"] = json!(0);
    media["content"] = json!({"@type":"messageDocument","document":{"@type":"document","file_name":"file.pdf","document":file(13)},
        "caption":{"@type":"formattedText","text":"same caption","entities":[]}});
    s.consume(json!({"@type":"updateNewMessage","message":media}));
    assert_eq!(s.view.rows[&100].media.as_ref().unwrap().file().id, 13);
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    let mut changed = media.clone();
    changed["content"]["document"]["document"] = file(14);
    reply(&mut s, "getMessage", changed);
    assert!(matches!(
        s.events.back(),
        Some(Event::ReactionResult {
            emoji: None,
            result: Err(_),
            ..
        })
    ));
    assert_eq!(count(&s, "getMessageAvailableReactions"), 0);
}

#[test]
fn entering_forum_cancels_pending_reaction_review_without_blocking_settings_or_resuming_it() {
    use crate::forum::{ConversationKey as K, ForumCommand as F, ForumEvent as FE};
    use crate::settings::SettingsCommand as S;
    let mut s = forum_fixture();
    s.consume(json!({"@type":"updateChatPermissions","chat_id":TEST_FORUM_CHAT,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_react_to_messages":true}}));
    let mut m = msg(info(vec![entry(em("👍"), 7, false)]));
    m["chat_id"] = json!(TEST_FORUM_CHAT);
    history(&mut s, vec![m.clone()]);
    assert!(s.can_open_reactions(TEST_FORUM_CHAT, 100));
    let request = Command::RequestReactions {
        chat_id: TEST_FORUM_CHAT,
        message_id: 100,
    };
    assert!(request.requires_chat_scope());
    s.command(request);
    reply(&mut s, "getMessage", m.clone());
    assert_eq!(count(&s, "getMessageAvailableReactions"), 1);
    begin_forum(&mut s, 1, "");
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 3)],
            0,
            0,
            0,
        ),
    );
    let key = K::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, key, 2);
    // The in-flight ordinary picker cannot become ready in this scope.
    reply(&mut s, "getMessageAvailableReactions", catalog());
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::ReactionsReady { .. }))
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ReactionResult {
            chat_id: TEST_FORUM_CHAT,
            message_id: 100,
            result: Err(_),
            ..
        }
    )));
    s.command(Command::RequestReactions {
        chat_id: TEST_FORUM_CHAT,
        message_id: 100,
    });
    let set = Command::SetReaction {
        token: 1,
        chat_id: TEST_FORUM_CHAT,
        message_id: 100,
        emoji: "👍".into(),
        operation: ReactionOperation::Add,
    };
    assert!(set.requires_chat_scope());
    s.command(set);
    assert_eq!(count(&s, "getMessage"), 0);
    assert_eq!(count(&s, "getMessageAvailableReactions"), 0);
    assert_eq!(count(&s, "addMessageReaction"), 0);
    s.command(Command::Settings(S::Browse { generation: 1 }));
    assert_eq!(count(&s, "getMe"), 1);
    assert_eq!(count(&s, "getActiveSessions"), 1);
    s.command(Command::SignOut);
    let events = s.events.len();
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic_message(TEST_FORUM_CHAT,Some(1),77,"Stale after sign-out")]}),
    );
    assert!(
        !s.events
            .iter()
            .skip(events)
            .any(|e| matches!(e, Event::Forum(FE::History { .. })))
    );
    reply(
        &mut s,
        "logOut",
        json!({"@type":"error","code":400,"message":"Rejected"}),
    );
    assert!(!s.forum.active());
    s.command(Command::Forum(F::Close {
        chat_id: TEST_FORUM_CHAT,
        directory_generation: 1,
    }));
    s.command(Command::RequestReactions {
        chat_id: TEST_FORUM_CHAT,
        message_id: 100,
    });
    assert_eq!(count(&s, "getMessage"), 1);
}

#[test]
fn exact_queued_reaction_is_cancelled_on_scope_auth_and_source_change_but_drained_reply_settles() {
    for change in [
        "scope",
        "signout",
        "auth",
        "shutdown",
        "closed",
        "source",
        "permission",
        "protect",
        "catalog",
        "delete",
        "cancel",
    ] {
        let mut s = setup(Value::Null);
        let (token, _) = pick(&mut s, Value::Null, catalog());
        prepare(
            &mut s,
            token,
            "👍",
            ReactionOperation::Add,
            Value::Null,
            catalog(),
        );
        let request = s
            .requests
            .iter()
            .find(|r| r["@type"] == "addMessageReaction")
            .unwrap()
            .clone();
        match change {
            "scope" => s.command(Command::OpenChat(92)),
            "signout" => s.command(Command::SignOut),
            "auth" => authorize(&mut s, "authorizationStateWaitPhoneNumber"),
            "shutdown" => s.interrupt_sign_out(),
            "closed" => authorize(&mut s, "authorizationStateClosed"),
            "source" => s.consume(json!({"@type":"updateMessageEdited","chat_id":42,"message_id":100,"edit_date":20})),
            "permission" => s.consume(json!({"@type":"updateChatPermissions","chat_id":42,"permissions":{"can_react_to_messages":false}})),
            "protect" => s.consume(json!({"@type":"updateChatHasProtectedContent","chat_id":42,"has_protected_content":true})),
            "catalog" => s.consume(json!({"@type":"updateActiveEmojiReactions","emojis":["❤️"]})),
            "delete" => s.consume(json!({"@type":"updateDeleteMessages","chat_id":42,"message_ids":[100],"from_cache":false})),
            "cancel" => s.command(Command::CancelReactions{token}),
            _ => unreachable!(),
        }
        assert_eq!(count(&s, "addMessageReaction"), 0, "{change}");
        assert_eq!(s.events.iter().filter(|e| matches!(e,Event::ReactionResult{token:t,chat_id:42,message_id:100,emoji:Some(e),result:Err(_)}if *t==token && e=="👍")).count(),1,"{change}");
        wire_reply(&mut s, &request, json!({"@type":"ok"}));
        assert!(!ack(&s, token), "{change}");
    }
    let mut s = setup(Value::Null);
    let (token, _) = pick(&mut s, Value::Null, catalog());
    prepare(
        &mut s,
        token,
        "👍",
        ReactionOperation::Add,
        Value::Null,
        catalog(),
    );
    let wire = dispatch(&mut s, "addMessageReaction");
    s.consume(
        json!({"@type":"updateDeleteMessages","chat_id":42,"message_ids":[100],"from_cache":false}),
    );
    s.command(Command::OpenChat(92));
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::ReactionResult{token:t,..}if *t==token))
    );
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert!(ack(&s, token));
    assert_eq!(count(&s, "getMessage"), 0);
}

#[test]
fn native_nullable_reaction_state_and_catalog_omission_use_actual_native_empty_state() {
    let mut s = setup(Value::Null);
    s.command(Command::RequestReactions {
        chat_id: 42,
        message_id: 100,
    });
    let mut native = msg(Value::Null);
    native.as_object_mut().unwrap().remove("interaction_info");
    reply(&mut s, "getMessage", native);
    let mut available = catalog();
    available
        .as_object_mut()
        .unwrap()
        .remove("unavailability_reason");
    reply(&mut s, "getMessageAvailableReactions", available);
    assert!(
        matches!(s.events.back(),Some(Event::ReactionsReady{choices,..})
        if choices.iter().any(|r|r.emoji=="👍"&&r.operation==ReactionOperation::Add))
    );
    // A typed interaction with its nullable reactions omitted means none,
    // while a malformed/unknown non-null reactions object remains untrusted.
    s.consume(
        json!({"@type":"updateMessageInteractionInfo","chat_id":42,"message_id":100,
        "interaction_info":{"@type":"messageInteractionInfo","view_count":1,"forward_count":0}}),
    );
    assert_eq!(displayed(&s), Some(vec![]));
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":42,"message_id":100,
        "interaction_info":{"@type":"messageInteractionInfo","view_count":1,"forward_count":0,"reactions":false}}));
    assert!(displayed(&s).is_none());
    s.consume(json!({"@type":"updateMessageInteractionInfo","chat_id":42,"message_id":100}));
    assert_eq!(displayed(&s), Some(vec![]));
    assert_eq!(count(&s, "addMessageReaction"), 0);
}
