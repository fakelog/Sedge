use super::*;
fn state() -> State {
    State::new(
        Options {
            dc: crate::DcMode::Production,
            api_id: 123,
            api_hash: "f".repeat(32),
            data_dir: "/tmp/not-used".into(),
        },
        crate::storage::DatabaseKey::test_key(),
    )
}
fn authorize(s: &mut State, kind: &str) {
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":kind}}))
}
fn ready() -> State {
    let mut s = state();
    authorize(&mut s, "authorizationStateReady");
    s
}
fn dispatch(s: &mut State, kind: &str) -> Value {
    let idx = s
        .requests
        .iter()
        .position(|v| v["@type"] == kind)
        .expect("request");
    s.requests.remove(idx)
}
fn wire_reply(s: &mut State, request: &Value, mut response: Value) {
    response["@extra"] = request["@extra"].clone();
    s.consume(response)
}
fn reply(s: &mut State, kind: &str, response: Value) {
    let request = dispatch(s, kind);
    wire_reply(s, &request, response)
}
fn raw(chat: i64, id: i64, msg: &str) -> Value {
    json!({"@type":"message","id":id,"chat_id":chat,"is_outgoing":false,"date":123,"sender_id":{"@type":"messageSenderUser","user_id":456},"content":{"@type":"messageText","text":{"@type":"formattedText","text":msg}}})
}
fn history(s: &mut State, items: Vec<Value>) {
    reply(
        s,
        "getChatHistory",
        json!({"@type":"messages","messages":items}),
    );
}
#[test]
fn explicit_test_dc_params_use_only_the_exact_test_profile() {
    let mut s = state();
    s.options.dc = crate::DcMode::Test;
    s.options.data_dir = "/tmp/not-used/sedge-test-dc-profile-3".into();
    authorize(&mut s, "authorizationStateWaitTdlibParameters");
    let p = &s.requests[0];
    assert_eq!(p["@type"], "setTdlibParameters");
    assert_eq!(p["use_test_dc"], true);
    assert_eq!(
        p["database_directory"],
        "/tmp/not-used/sedge-test-dc-profile-3/database"
    );
    assert_eq!(
        p["files_directory"],
        "/tmp/not-used/sedge-test-dc-profile-3/files"
    );
    assert_eq!(p["use_secret_chats"], false);
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "setAuthenticationPhoneNumber")
    );
}
#[test]
fn production_params_and_gated_credentials() {
    let mut s = state();
    s.command(Command::Password("secret".into()));
    assert!(s.requests.is_empty());
    authorize(&mut s, "authorizationStateWaitTdlibParameters");
    let p = &s.requests[0];
    assert_eq!(p["@type"], "setTdlibParameters");
    assert_eq!(p["use_test_dc"], false);
    assert_eq!(p["database_directory"], "/tmp/not-used/database");
    assert!(p.get("parameters").is_none());
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    s.command(Command::Phone(" +123 ".into()));
    assert_eq!(s.requests[1]["phone_number"], "+123");
    reply(
        &mut s,
        "setAuthenticationPhoneNumber",
        json!({"@type":"error","code":400,"message":"unexpected secret +123"}),
    );
    assert!(matches!(s.events.back(),Some(Event::Error(t)) if !t.contains("+123")));
    authorize(&mut s, "authorizationStateWaitCode");
    s.command(Command::Code(" 789 ".into()));
    assert_eq!(s.requests.last().unwrap()["code"], "789");
    reply(&mut s, "checkAuthenticationCode", json!({"@type":"ok"}));
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitPassword","password_hint":"private hint"}}));
    s.command(Command::Password(" password ".into()));
    assert_eq!(s.requests.last().unwrap()["password"], " password ");
    assert!(!format!("{:?}", s.auth).contains("private"));
}
#[test]
fn qr_is_explicit_and_auth_link_is_not_debug_printed() {
    let mut s = state();
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert!(s.requests.is_empty());
    s.command(Command::RequestQr);
    assert_eq!(s.requests[0]["other_user_ids"], json!([]));
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitOtherDeviceConfirmation","link":"tg://login?token=secret"}}));
    assert!(!format!("{:?}", s.auth).contains("token"));
}
#[test]
fn unknown_auth_state_is_not_ready() {
    let mut s = state();
    authorize(&mut s, "authorizationStateWaitRegistration");
    assert!(matches!(s.auth, AuthStage::Unsupported(_)));
    assert!(s.requests.is_empty())
}
#[test]
fn position_is_a_64bit_string_and_not_archive_order() {
    let mut s = ready();
    for (i, order) in [
        (1, "9223372036854775800"),
        (4, "9223372036854775800"),
        (5, "2"),
    ] {
        s.consume(json!({"@type":"updateNewChat","chat":{"id":i,"title":"room","positions":[{"list":{"@type":"chatListArchive"},"order":"9223372036854775807"},{"list":{"@type":"chatListMain"},"order":order}]}}));
    }
    s.publish_chats();
    assert!(
        matches!(s.events.back(),Some(Event::Chats(c))if c.iter().map(|x|x.id).collect::<Vec<_>>()==[4,1,5])
    );
    s.consume(json!({"@type":"updateChatPosition","chat_id":4,"position":{"list":{"@type":"chatListMain"},"order":"0"}}));
    s.publish_chats();
    assert!(matches!(s.events.back(),Some(Event::Chats(c))if c.len()==2));
    reply(&mut s, "loadChats", json!({"@type":"error","code":404}));
    s.command(Command::RefreshChats);
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatPage { has_more: false })
    ));
    assert!(s.requests.is_empty());
}
#[test]
fn stale_page_from_previous_open_is_ignored_even_when_chat_reopened() {
    let mut s = ready();
    for i in [10, 12, 10] {
        s.command(Command::OpenChat(i))
    }
    history(&mut s, vec![raw(10, 77, "stale")]);
    history(&mut s, vec![raw(12, 88, "different")]);
    history(&mut s, vec![raw(10, 99, "new")]);
    assert_eq!(s.view.rows.keys().copied().collect::<Vec<_>>(), vec![99]);
}
#[test]
fn pagination_preserves_live_edits_deletions_and_marks_only_no_progress_as_end() {
    let mut s = ready();
    s.command(Command::OpenChat(10));
    s.consume(json!({"@type":"updateMessageContent","chat_id":10,"message_id":8,"new_content":{"@type":"messageText","text":{"text":"edited"}}}));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":10,"message_ids":[9]}));
    history(&mut s, vec![raw(10, 8, "old"), raw(10, 9, "deleted")]);
    assert_eq!(s.view.rows[&8].text, "edited");
    assert!(!s.view.rows.contains_key(&9));
    assert!(s.view.has_more);
    s.command(Command::LoadOlder {
        chat_id: 10,
        from_message_id: 8,
    });
    history(&mut s, vec![raw(10, 8, "old"), raw(10, 2, "older")]);
    assert_eq!(s.view.rows.len(), 2);
    assert_eq!(s.view.rows[&8].text, "edited");
    s.command(Command::LoadOlder {
        chat_id: 10,
        from_message_id: 2,
    });
    history(&mut s, vec![raw(10, 2, "older")]);
    assert!(!s.view.has_more);
}
fn sending() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"10"}}));
    s.consume(json!({"@type":"updateNewChat","chat":{"id":10,"type":{"@type":"chatTypePrivate","user_id":10}}}));
    s.command(Command::OpenChat(10));
    s.command(Command::SendText {
        chat_id: 10,
        text: " hello ".into(),
    });
    assert!(
        s.requests
            .iter()
            .any(|v| v["input_message_content"]["text"]["text"] == " hello ")
    );
    s.events.clear();
    s
}
fn pending() -> Value {
    let mut m = raw(10, 7, "hello");
    m["sending_state"] = json!({"@type":"messageSendingStatePending"});
    m
}
fn done(id: i64) -> Value {
    json!({"@type":"updateMessageSendSucceeded","old_message_id":id,"message":raw(10,111,"hello")})
}
#[test]
fn local_queue_or_unrelated_send_never_report_success() {
    let mut s = sending();
    reply(&mut s, "sendMessage", pending());
    s.consume(done(99));
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    s.consume(done(7));
    s.consume(done(7));
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(e, Event::Sent { chat_id: 10 }))
            .count(),
        1
    );
    assert!(s.view.rows.contains_key(&111));
    assert!(!s.view.rows.contains_key(&7));
}
#[test]
fn early_outcome_is_correlated_not_lost() {
    let mut s = sending();
    s.consume(done(7));
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    reply(&mut s, "sendMessage", pending());
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(e, Event::Sent { chat_id: 10 }))
            .count(),
        1
    )
}
#[test]
fn send_failure_is_scoped_and_never_retried() {
    let mut s = sending();
    reply(&mut s, "sendMessage", pending());
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":7,"message":raw(10,111,"hello"),"error":{"code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    assert!(
        matches!(s.events.back(),Some(Event::SendFailed{chat_id:10,reason}) if reason.contains("cannot send"))
    );
    assert!(!s.requests.iter().any(|r| r["@type"] == "sendMessage"));
}

fn selected_chat() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"10"}}));
    s.consume(json!({"@type":"updateNewChat","chat":{"id":10,"type":{"@type":"chatTypePrivate","user_id":10}}}));
    s.command(Command::OpenChat(10));
    let mut msg = raw(10, 99, "original");
    msg["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":22});
    history(&mut s, vec![msg]);
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(&mut s, "getMessageProperties", allowed());
    s
}
fn allowed() -> Value {
    json!({"@type":"messageProperties","can_be_replied":true,"can_be_edited":true,"can_be_deleted_only_for_self":true,"can_be_deleted_for_all_users":true})
}
#[test]
fn opening_message_actions_is_read_only() {
    let s = selected_chat();
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            chat_id: 10,
            message_id: 99,
            can_reply: true,
            can_edit: false,
            delete_self: true,
            delete_all: true,
            ..
        })
    ));
    assert!(!s.requests.iter().any(|v| matches!(
        kind(v),
        "sendMessage" | "deleteMessages" | "editMessageText"
    )));
}
#[test]
fn reply_preserves_same_chat_topic_and_rechecks_rights() {
    let mut s = selected_chat();
    s.command(Command::ReplyText {
        chat_id: 10,
        message_id: 99,
        text: "reply".into(),
    });
    assert!(!s.requests.iter().any(|v| kind(v) == "sendMessage"));
    reply(&mut s, "getMessageProperties", allowed());
    let r = s
        .requests
        .iter()
        .find(|v| kind(v) == "sendMessage")
        .unwrap();
    assert_eq!(r["chat_id"], 10);
    assert_eq!(r["reply_to"]["message_id"], 99);
    assert_eq!(r["topic_id"]["forum_topic_id"], 22);
    reply(&mut s, "sendMessage", pending());
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    s.consume(done(7));
    assert!(matches!(s.events.back(), Some(Event::Sent { chat_id: 10 })));
}
#[test]
fn legacy_edit_command_cannot_bypass_review_or_strip_entities() {
    let mut s = selected_chat();
    s.command(Command::EditText {
        chat_id: 10,
        message_id: 99,
        text: "revision".into(),
    });
    assert!(
        !s.requests
            .iter()
            .any(|q| kind(q) == "getMessageProperties" || kind(q) == "editMessageText")
    );
    assert_eq!(s.view.rows[&99].text, "original");
    assert!(matches!(
        s.events.back(),
        Some(Event::ActionResult {
            action: MessageAction::Edit,
            result: Err(_),
            ..
        })
    ));
}
#[test]
fn formatted_text_does_not_silently_lose_entities_on_edit() {
    let mut s = selected_chat();
    s.consume(json!({"@type":"updateMessageContent","chat_id":10,"message_id":99,"new_content":{"@type":"messageText","text":{"text":"original","entities":[{"offset":0,"length":1,"type":{"@type":"textEntityTypeBold"}}]}}}));
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(&mut s, "getMessageProperties", allowed());
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_edit: false,
            ..
        })
    ));
}
#[test]
fn exact_delete_scope_may_be_revoked_after_selection() {
    let mut s = selected_chat();
    s.command(Command::DeleteMessage {
        chat_id: 10,
        message_id: 99,
        revoke: true,
    });
    let mut changed = allowed();
    changed["can_be_deleted_for_all_users"] = json!(false);
    reply(&mut s, "getMessageProperties", changed);
    assert!(s.view.rows.contains_key(&99));
    assert!(!s.requests.iter().any(|v| kind(v) == "deleteMessages"));
    s.command(Command::DeleteMessage {
        chat_id: 10,
        message_id: 99,
        revoke: false,
    });
    reply(&mut s, "getMessageProperties", allowed());
    let r = s
        .requests
        .iter()
        .find(|v| kind(v) == "deleteMessages")
        .unwrap();
    assert_eq!(r["message_ids"], json!([99]));
    assert_eq!(r["revoke"], false);
    assert!(s.view.rows.contains_key(&99));
    reply(&mut s, "deleteMessages", json!({"@type":"ok"}));
    assert!(!s.view.rows.contains_key(&99));
}
#[test]
fn self_only_delete_cannot_be_made_global_for_supergroups() {
    let mut s = selected_chat();
    s.consume(json!({"@type":"updateNewChat","chat":{"id":10,"type":{"@type":"chatTypeSupergroup","supergroup_id":2}}}));
    s.command(Command::DeleteMessage {
        chat_id: 10,
        message_id: 99,
        revoke: false,
    });
    reply(&mut s, "getMessageProperties", allowed());
    assert!(matches!(
        s.events.back(),
        Some(Event::ActionResult {
            action: MessageAction::Delete,
            result: Err(_),
            ..
        })
    ));
    assert!(!s.requests.iter().any(|v| kind(v) == "deleteMessages"));
}
#[test]
fn chat_switch_cancels_mutation_before_wire_send() {
    let mut s = selected_chat();
    s.command(Command::DeleteMessage {
        chat_id: 10,
        message_id: 99,
        revoke: true,
    });
    s.command(Command::OpenChat(12));
    reply(&mut s, "getMessageProperties", allowed());
    assert!(!s.requests.iter().any(|v| kind(v) == "deleteMessages"));
}

fn folder_update(s: &mut State, ids: &[i32]) {
    let folders: Vec<_> = ids
        .iter()
        .map(|i| json!({"id":i,"name":{"text":{"text":format!("Folder {i}")}}}))
        .collect();
    s.consume(
        json!({"@type":"updateChatFolders","chat_folders":folders,"main_chat_list_position":1}),
    )
}
fn add_positioned(s: &mut State, id: i64, positions: Vec<Value>) {
    s.consume(json!({"@type":"updateNewChat","chat":{"id":id,"title":format!("Chat {id}"),"positions":positions}}))
}
fn position(list: ChatList, order: &str) -> Value {
    json!({"list":list.wire(),"order":order})
}
fn reply_list(s: &mut State, which: ChatList, v: Value) {
    let idx = s
        .requests
        .iter()
        .position(|r| r["@type"] == "loadChats" && r["chat_list"] == which.wire())
        .unwrap();
    let r = s.requests.remove(idx);
    let mut v = v;
    v["@extra"] = r["@extra"].clone();
    s.consume(v);
}
fn list_snapshot(s: &mut State, which: ChatList) -> (Vec<i64>, bool, bool) {
    s.publish_chats();
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ListChats {
                list,
                chats,
                has_more,
                loading,
            } if *list == which => {
                Some((chats.iter().map(|c| c.id).collect(), *has_more, *loading))
            }
            _ => None,
        })
        .unwrap()
}
#[test]
fn archive_and_folders_use_distinct_orders_and_page_cursors() {
    let mut s = ready();
    let folder = ChatList::Folder(1);
    folder_update(&mut s, &[1, 2]);
    assert!(
        matches!(s.events.back(),Some(Event::Folders{folders,main_position:1})if folders[0].id==1&&folders[1].id==2)
    );
    add_positioned(
        &mut s,
        11,
        vec![position(ChatList::Main, "900"), position(folder, "20")],
    );
    add_positioned(
        &mut s,
        12,
        vec![position(ChatList::Archive, "900"), position(folder, "40")],
    );
    add_positioned(&mut s, 13, vec![position(ChatList::Archive, "950")]);
    s.command(Command::OpenList(folder));
    assert_eq!(list_snapshot(&mut s, folder), (vec![12, 11], true, true));
    reply_list(&mut s, folder, json!({"@type":"error","code":404}));
    assert_eq!(list_snapshot(&mut s, folder), (vec![12, 11], false, false));
    s.command(Command::OpenList(ChatList::Archive));
    assert_eq!(
        list_snapshot(&mut s, ChatList::Archive),
        (vec![13, 12], true, true)
    );
    reply_list(&mut s, ChatList::Archive, json!({"@type":"ok"}));
    assert_eq!(
        list_snapshot(&mut s, ChatList::Archive),
        (vec![13, 12], true, false)
    );
    s.command(Command::OpenList(ChatList::Main));
    assert_eq!(
        list_snapshot(&mut s, ChatList::Main),
        (vec![11], true, true)
    );
    reply_list(&mut s, ChatList::Main, json!({"@type":"ok"}));
    assert_eq!(
        list_snapshot(&mut s, ChatList::Main),
        (vec![11], true, false)
    );
    s.command(Command::OpenList(folder));
    assert_eq!(list_snapshot(&mut s, folder), (vec![12, 11], false, false));
    assert_eq!(s.view.chat, 0);
    assert!(!s.requests.iter().any(|r| kind(r) == "openChat"));
}
#[test]
fn zero_order_and_replacement_affect_only_actual_membership() {
    let mut s = ready();
    let f = ChatList::Folder(1);
    folder_update(&mut s, &[1]);
    s.command(Command::OpenList(f));
    add_positioned(
        &mut s,
        13,
        vec![
            position(ChatList::Main, "250"),
            position(f, "9223372036854775801"),
        ],
    );
    s.consume(json!({"@type":"updateChatPosition","chat_id":13,"position":position(ChatList::Archive,"100")}));
    assert_eq!(list_snapshot(&mut s, f).0, vec![13]);
    s.consume(json!({"@type":"updateChatLastMessage","chat_id":13,"last_message":raw(13,44,"new"),"positions":[position(ChatList::Main,"500"),position(ChatList::Archive,"20")]}));
    assert!(list_snapshot(&mut s, f).0.is_empty());
    s.command(Command::OpenList(ChatList::Archive));
    assert_eq!(list_snapshot(&mut s, ChatList::Archive).0, vec![13]);
    s.consume(json!({"@type":"updateChatRemovedFromList","chat_id":13,"chat_list":{"@type":"chatListArchive"}}));
    assert!(list_snapshot(&mut s, ChatList::Archive).0.is_empty());
}
#[test]
fn removed_and_recreated_folder_ignores_prior_load_reply() {
    let mut s = ready();
    let f = ChatList::Folder(1);
    folder_update(&mut s, &[1]);
    s.command(Command::OpenList(f));
    folder_update(&mut s, &[]);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ListFailed {
            list: ChatList::Folder(1),
            ..
        }
    )));
    folder_update(&mut s, &[1]);
    s.command(Command::OpenList(f));
    reply_list(&mut s, f, json!({"@type":"error","code":404}));
    assert_eq!(list_snapshot(&mut s, f), (vec![], true, true));
    reply_list(&mut s, f, json!({"@type":"ok"}));
    assert_eq!(list_snapshot(&mut s, f), (vec![], true, false));
}
#[test]
fn folder_definition_change_invalidates_exhaustion_from_old_request() {
    let mut s = ready();
    let f = ChatList::Folder(1);
    folder_update(&mut s, &[1]);
    s.command(Command::OpenList(f));
    folder_update(&mut s, &[1, 2]);
    reply_list(&mut s, f, json!({"@type":"error","code":404}));
    assert_eq!(list_snapshot(&mut s, f), (vec![], true, false));
    s.command(Command::LoadList(f));
    assert_eq!(list_snapshot(&mut s, f), (vec![], true, true));
}
#[test]
fn server_search_is_explicit_bounded_combined_and_does_not_open_results() {
    let mut s = ready();
    s.command(Command::SearchChats {
        generation: 1,
        query: " ".into(),
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::SearchFailed { generation: 1, .. })
    ));
    s.command(Command::SearchChats {
        generation: 2,
        query: "x".repeat(257),
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::SearchFailed { generation: 2, .. })
    ));
    s.command(Command::SearchChats {
        generation: 3,
        query: "  Rust ".into(),
    });
    assert!(
        s.requests
            .iter()
            .filter(|v| matches!(kind(v), "searchChatsOnServer" | "searchPublicChats"))
            .all(|r| r["query"] == "Rust")
    );
    add_positioned(&mut s, 11, vec![]);
    add_positioned(&mut s, 12, vec![]);
    reply(
        &mut s,
        "searchPublicChats",
        json!({"@type":"chats","chat_ids":[12,13]}),
    );
    reply(
        &mut s,
        "searchChatsOnServer",
        json!({"@type":"chats","chat_ids":[11,12]}),
    );
    assert!(
        s.requests
            .iter()
            .any(|r| kind(r) == "getChat" && r["chat_id"] == 13)
    );
    reply(
        &mut s,
        "getChat",
        json!({"@type":"chat","id":13,"title":"Exact server result"}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::ChatSearch{generation:3,query,chats})if query=="Rust"&&chats.iter().map(|c|c.id).collect::<Vec<_>>()==[11,12,13])
    );
    assert_eq!(s.view.chat, 0);
}
#[test]
fn older_chat_search_hydration_cannot_replace_current_result() {
    let mut s = ready();
    s.command(Command::SearchChats {
        generation: 1,
        query: "old".into(),
    });
    reply(
        &mut s,
        "searchChatsOnServer",
        json!({"@type":"chats","chat_ids":[11]}),
    );
    reply(
        &mut s,
        "searchPublicChats",
        json!({"@type":"chats","chat_ids":[]}),
    );
    s.command(Command::SearchChats {
        generation: 2,
        query: "current".into(),
    });
    reply(
        &mut s,
        "getChat",
        json!({"@type":"chat","id":11,"title":"Stale details"}),
    );
    assert!(!s.chats.contains_key(&11));
    reply(
        &mut s,
        "searchChatsOnServer",
        json!({"@type":"chats","chat_ids":[]}),
    );
    s.command(Command::ClearSearch);
    let event_count = s.events.len();
    reply(
        &mut s,
        "searchPublicChats",
        json!({"@type":"chats","chat_ids":[12]}),
    );
    assert_eq!(event_count, s.events.len());
    assert!(!s.requests.iter().any(|r| kind(r) == "getChat"));
}
fn search_message(s: &mut State, generation: u64, chat: i64, query: &str, from: i64) {
    s.command(Command::SearchMessages {
        generation,
        chat_id: chat,
        filter: crate::MessageSearchFilter::All,
        query: query.into(),
        from_message_id: from,
    })
}
#[test]
fn scoped_message_pages_and_explicit_anchor() {
    let mut s = ready();
    s.command(Command::OpenChat(10));
    history(&mut s, vec![raw(10, 150, "latest")]);
    search_message(&mut s, 1, 10, "query", 0);
    assert!(
        s.requests.iter().any(|r| kind(r) == "searchChatMessages"
            && r["chat_id"] == 10
            && r["query"] == "query")
    );
    reply(
        &mut s,
        "searchChatMessages",
        json!({"@type":"foundChatMessages","messages":[raw(11,99,"wrong scope"),raw(10,100,"newer hit")],"next_from_message_id":99}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::MessageSearch{generation:1,messages,next_from_message_id:99,..})if messages.len()==1&&messages[0].id==100)
    );
    search_message(&mut s, 2, 10, "query", 99);
    reply(
        &mut s,
        "searchChatMessages",
        json!({"@type":"foundChatMessages","messages":[raw(10,100,"duplicate"),raw(10,90,"older hit")],"next_from_message_id":0}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::MessageSearch{generation:2,messages,..})if messages.len()==1&&messages[0].id==90)
    );
    // A previous-page result remains selectable with the current generation.
    s.command(Command::OpenSearchMessage {
        generation: 2,
        chat_id: 10,
        message_id: 100,
    });
    assert!(
        s.requests.iter().any(|r| kind(r) == "getChatHistory"
            && r["from_message_id"] == 100
            && r["offset"] == -20)
    );
    s.command(Command::ClearSearch);
    history(
        &mut s,
        vec![
            raw(10, 110, "newer"),
            raw(10, 100, "target"),
            raw(10, 80, "older"),
        ],
    );
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageAnchor {
            chat_id: 10,
            message_id: 100
        })
    ));
    assert_eq!(
        s.view.rows.keys().copied().collect::<Vec<_>>(),
        [80, 100, 110]
    );
    s.consume(json!({"@type":"updateNewMessage","message":raw(10,151,"live latest")}));
    assert!(!s.view.rows.contains_key(&151));
}
#[test]
fn search_rejects_other_chat_wrong_cursor_and_old_generations() {
    let mut s = ready();
    s.command(Command::OpenChat(10));
    search_message(&mut s, 1, 11, "query", 0);
    assert!(!s.requests.iter().any(|r| kind(r) == "searchChatMessages"));
    search_message(&mut s, 2, 10, "old", 0);
    let stale = dispatch(&mut s, "searchChatMessages");
    search_message(&mut s, 3, 10, "new", 0);
    wire_reply(
        &mut s,
        &stale,
        json!({"@type":"foundChatMessages","messages":[raw(10,97,"stale")],"next_from_message_id":96}),
    );
    s.command(Command::OpenSearchMessage {
        generation: 2,
        chat_id: 10,
        message_id: 97,
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::SearchFailed { generation: 2, .. })
    ));
    reply(
        &mut s,
        "searchChatMessages",
        json!({"@type":"foundChatMessages","messages":[raw(10,110,"hit")],"next_from_message_id":95}),
    );
    let before = s.requests.len();
    search_message(&mut s, 4, 10, "new", 96);
    assert_eq!(s.requests.len(), before);
    assert!(matches!(
        s.events.back(),
        Some(Event::SearchFailed { generation: 4, .. })
    ));
}
#[test]
fn search_never_anchors_a_missing_or_deleted_result() {
    let mut s = ready();
    s.command(Command::OpenChat(10));
    history(&mut s, vec![]);
    search_message(&mut s, 1, 10, "x", 0);
    reply(
        &mut s,
        "searchChatMessages",
        json!({"@type":"foundChatMessages","messages":[raw(10,99,"removed")]}),
    );
    s.command(Command::OpenSearchMessage {
        generation: 1,
        chat_id: 10,
        message_id: 99,
    });
    history(&mut s, vec![raw(10, 98, "other")]);
    assert!(matches!(
        s.events.back(),
        Some(Event::HistoryFailed { chat_id: 10, .. })
    ));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::MessageAnchor { .. }))
    );
    search_message(&mut s, 2, 10, "x", 0);
    reply(
        &mut s,
        "searchChatMessages",
        json!({"@type":"foundChatMessages","messages":[raw(10,97,"deleted")]}),
    );
    s.consume(
        json!({"@type":"updateDeleteMessages","chat_id":10,"message_ids":[97],"from_cache":false}),
    );
    s.command(Command::OpenSearchMessage {
        generation: 2,
        chat_id: 10,
        message_id: 97,
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::SearchFailed { generation: 2, .. })
    ));
}

#[test]
fn only_current_get_chat_history_reply_settles_page_not_live_updates() {
    let mut s = ready();
    s.command(Command::OpenChat(10));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":10,"message_ids":[50]}));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::Messages { chat_id: 10, .. }))
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::HistorySettled { .. }))
    );
    assert!(s.view.fetching);
    history(&mut s, vec![raw(10, 60, "initial"), raw(10, 50, "deleted")]);
    assert!(matches!(
        s.events.back(),
        Some(Event::HistorySettled {
            chat_id: 10,
            from_message_id: 0
        })
    ));
    assert!(!s.view.fetching);
    s.events.clear();
    s.command(Command::LoadOlder {
        chat_id: 10,
        from_message_id: 60,
    });
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":10,"message_ids":[55]}));
    assert!(s.view.fetching);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::HistorySettled { .. }))
    );
    s.command(Command::OpenChat(11));
    history(&mut s, vec![raw(10, 40, "old page")]);
    assert!(s.view.fetching);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::HistorySettled { .. }))
    );
    history(&mut s, vec![raw(11, 65, "current chat")]);
    assert!(matches!(
        s.events.back(),
        Some(Event::HistorySettled {
            chat_id: 11,
            from_message_id: 0
        })
    ));
    s.command(Command::LoadOlder {
        chat_id: 11,
        from_message_id: 65,
    });
    history(&mut s, vec![raw(11, 20, "older current page")]);
    assert!(matches!(
        s.events.back(),
        Some(Event::HistorySettled {
            chat_id: 11,
            from_message_id: 65
        })
    ));
}

#[path = "forwarding_tests.rs"]
mod forwarding_tests;
#[test]
fn email_authorization_uses_exact_tdlib_stage_and_nested_code() {
    let mut s = state();
    s.command(Command::EmailAddress("person@example.invalid".into()));
    assert!(s.requests.is_empty());
    authorize(&mut s, "authorizationStateWaitEmailAddress");
    assert!(matches!(s.auth, AuthStage::EmailAddress));
    s.command(Command::EmailAddress(" person@example.invalid ".into()));
    assert_eq!(
        s.requests.last().unwrap()["@type"],
        "setAuthenticationEmailAddress"
    );
    assert_eq!(
        s.requests.last().unwrap()["email_address"],
        "person@example.invalid"
    );
    reply(
        &mut s,
        "setAuthenticationEmailAddress",
        json!({"@type":"ok"}),
    );
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitEmailCode","code_info":{"@type":"emailAddressAuthenticationCodeInfo","email_address_pattern":"p***@private.invalid","length":6}}}));
    assert!(matches!(&s.auth, AuthStage::EmailCode { length: 6, .. }));
    assert!(!format!("{:?}", s.auth).contains("private.invalid"));
    s.command(Command::EmailCode(" 123456 ".into()));
    assert_eq!(
        s.requests.last().unwrap()["code"],
        json!({"@type":"emailAddressAuthenticationCode","code":"123456"})
    );
    reply(
        &mut s,
        "checkAuthenticationEmailCode",
        json!({"@type":"error","code":400,"message":"unexpected supplied code 123456"}),
    );
    assert!(matches!(s.events.back(),Some(Event::Error(reason))if !reason.contains("123456")));
}
fn registration_terms(s: &mut State, terms: &str, min_age: i32) -> u64 {
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitRegistration",
        "terms_of_service":{"@type":"termsOfService","text":{"@type":"formattedText","text":terms,"entities":[]},"min_user_age":min_age,"show_popup":true}}}));
    let AuthStage::Registration { generation, .. } = s.auth else {
        panic!("expected registration stage")
    };
    generation
}
fn register(s: &mut State, generation: u64, terms: bool, age: bool) {
    s.command(Command::Register {
        generation,
        first_name: " Test ".into(),
        last_name: " Local ".into(),
        accept_terms: terms,
        confirm_min_age: age,
        disable_notification: true,
    });
}
#[test]
fn register_requires_current_terms_and_minimum_age_consent() {
    let mut s = state();
    let first = registration_terms(&mut s, "First exact terms", 18);
    let second = registration_terms(&mut s, "Updated exact terms", 18);
    assert!(second > first);
    register(&mut s, first, true, true);
    register(&mut s, second, false, true);
    register(&mut s, second, true, false);
    assert!(s.requests.is_empty());
    register(&mut s, second, true, true);
    assert_eq!(s.requests.len(), 1);
    let r = &s.requests[0];
    assert_eq!(r["@type"], "registerUser");
    assert_eq!(r["first_name"], "Test");
    assert_eq!(r["last_name"], "Local");
    assert_eq!(r["disable_notification"], true);
    // An RPC Ok is not authorizationStateReady.
    reply(&mut s, "registerUser", json!({"@type":"ok"}));
    assert!(matches!(s.auth, AuthStage::Registration { .. }));
}
#[test]
fn sign_out_requires_explicit_correlated_terminal_lifecycle() {
    let mut s = ready();
    s.events.clear();
    s.command(Command::SignOut);
    assert_eq!(s.requests.last().unwrap()["@type"], "logOut");
    s.command(Command::SignOut);
    assert_eq!(
        s.requests.iter().filter(|v| v["@type"] == "logOut").count(),
        1
    );
    authorize(&mut s, "authorizationStateLoggingOut");
    assert!(matches!(s.auth, AuthStage::SigningOut));
    reply(&mut s, "logOut", json!({"@type":"ok"}));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::SignOutResult(Ok(()))))
    );
    authorize(&mut s, "authorizationStateClosed");
    assert!(matches!(
        s.events.pop_back(),
        Some(Event::Auth(AuthStage::Closed))
    ));
    assert!(matches!(
        s.events.pop_back(),
        Some(Event::SignOutResult(Ok(())))
    ));
}
#[test]
fn close_or_aborted_log_out_cannot_be_confirmed_as_signed_out() {
    let mut s = ready();
    authorize(&mut s, "authorizationStateClosed");
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::SignOutResult(_)))
    );
    let mut s = ready();
    s.command(Command::SignOut);
    authorize(&mut s, "authorizationStateLoggingOut");
    s.interrupt_sign_out();
    reply(&mut s, "logOut", json!({"@type":"ok"}));
    authorize(&mut s, "authorizationStateClosed");
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::SignOutResult(Err(_))))
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::SignOutResult(Ok(()))))
    );
    let mut s = ready();
    s.command(Command::SignOut);
    reply(
        &mut s,
        "logOut",
        json!({"@type":"error","code":400,"message":"bad request"}),
    );
    assert!(matches!(
        s.events.back(),
        Some(Event::SignOutResult(Err(_)))
    ));
    assert_eq!(s.auth, AuthStage::Ready);
}
#[test]
fn tdlib_params_require_a_real_256_bit_key_but_secret_chats_remain_disabled() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut s = state();
    authorize(&mut s, "authorizationStateWaitTdlibParameters");
    let params = s.requests.last().unwrap();
    let key = params["database_encryption_key"].as_str().unwrap();
    assert_eq!(STANDARD.decode(key).unwrap(), [0x19; 32]);
    assert_eq!(params["use_secret_chats"], false);
}

#[test]
fn malformed_minimum_age_cannot_be_inferred_as_no_restriction() {
    let mut s = state();
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitRegistration",
        "terms_of_service":{"@type":"termsOfService","text":{"@type":"formattedText","text":"terms"},"show_popup":true}}}));
    assert!(matches!(s.auth, AuthStage::Unsupported(_)));
    register(&mut s, 1, true, true);
    assert!(s.requests.is_empty());
}

#[path = "attachment_tests.rs"]
mod media_integration_tests;

#[path = "contacts_tests.rs"]
mod contacts_tests;

#[path = "settings_tests.rs"]
mod account_settings_tests;
#[path = "reaction_tests.rs"]
mod reaction_tests;

#[test]
fn formatted_reply_keeps_utf16_entities_and_explicit_scope() {
    use crate::{TextKind, TextSpan};
    let mut s = selected_chat();
    s.command(Command::ReplyFormattedText {
        chat_id: 10,
        message_id: 99,
        text: "🦀é yes".into(),
        spans: vec![
            TextSpan {
                range: 4..6,
                kind: TextKind::Bold,
            },
            TextSpan {
                range: 0..6,
                kind: TextKind::Italic,
            },
        ],
    });
    assert!(!s.requests.iter().any(|r| kind(r) == "sendMessage"));
    reply(&mut s, "getMessageProperties", allowed());
    let r = s
        .requests
        .iter()
        .find(|r| kind(r) == "sendMessage")
        .unwrap();
    let c = &r["input_message_content"];
    assert_eq!(r["reply_to"]["message_id"], 99);
    assert_eq!(r["topic_id"]["forum_topic_id"], 22);
    assert_eq!(c["text"]["text"], "🦀é yes");
    assert_eq!(c["text"]["entities"][0]["length"], 3);
    assert_eq!(c["text"]["entities"][1]["offset"], 2);
    assert_eq!(c["text"]["entities"][1]["length"], 1);
    assert_eq!(c["link_preview_options"]["is_disabled"], true);
}

#[test]
fn invalid_local_formatting_never_dispatches_send() {
    use crate::{TextKind, TextSpan};
    let mut s = selected_chat();
    for span in [
        TextSpan {
            range: 1..4,
            kind: TextKind::Bold,
        }, // inside UTF8 scalar
        TextSpan {
            range: 0..4,
            kind: TextKind::Link,
        }, // not a composable link
        TextSpan {
            range: 0..99,
            kind: TextKind::Italic,
        },
    ] {
        s.command(Command::SendFormattedText {
            chat_id: 10,
            text: "🦀".into(),
            spans: vec![span],
        });
        assert!(matches!(
            s.events.back(),
            Some(Event::SendFailed { chat_id: 10, .. })
        ));
        assert!(!s.requests.iter().any(|r| kind(r) == "sendMessage"));
    }
}

#[test]
fn rich_update_reconciles_inflight_history_and_previews_redact_spoiler() {
    use crate::{TextKind, TextSpan};
    let mut s = selected_chat();
    // Request a new history snapshot and deliver a content edit while it is in flight.
    s.view.fetching = true;
    let content = json!({"@type":"messageText","text":{"text":"A secret B","entities":[{"offset":2,"length":6,"type":{"@type":"textEntityTypeSpoiler"}}]}});
    s.consume(
        json!({"@type":"updateMessageContent","chat_id":10,"message_id":99,"new_content":content}),
    );
    let m = &s.view.rows[&99];
    assert_eq!(
        m.formatting.spans(),
        &[TextSpan {
            range: 2..8,
            kind: TextKind::Spoiler
        }]
    );
    assert_eq!(m.preview_text(), "A [Spoiler] B");
    assert_eq!(s.view.edits[&99].4, m.formatting);
    assert_eq!(preview(&json!({"content":content})), "A [Spoiler] B");
    let invalid = json!({"@type":"messageText","text":{"text":"secret","entities":[{"offset":0,"length":100,"type":{"@type":"textEntityTypeSpoiler"}}]}});
    assert_eq!(
        preview(&json!({"content":invalid})),
        "Formatted text unavailable"
    );
    assert!(!text_edit_state::Body::read(&invalid).is_some_and(|b| b.is_plain()));
}

fn org_settings() -> Value {
    json!({"@type":"chatNotificationSettings","use_default_mute_for":true,"mute_for":0,
        "use_default_sound":false,"sound_id":"123","use_default_show_preview":false,"show_preview":false,
        "use_default_mute_stories":true,"mute_stories":false,"use_default_story_sound":false,"story_sound_id":"456",
        "use_default_show_story_poster":true,"show_story_poster":true,
        "use_default_disable_pinned_message_notifications":false,"disable_pinned_message_notifications":true,
        "use_default_disable_mention_notifications":false,"disable_mention_notifications":true})
}
fn org_position(list: ChatList, order: &str, pinned: bool) -> Value {
    json!({"@type":"chatPosition","list":list.wire(),"order":order,"is_pinned":pinned,"source":null})
}
fn org_chat(chat: i64, positions: Vec<Value>, unread: i32, marked: bool) -> Value {
    json!({"@type":"chat","id":chat,"title":"Chat fixture","type":{"@type":"chatTypeBasicGroup","basic_group_id":3},
        "permissions":{"@type":"chatPermissions"},"positions":positions,"unread_count":unread,
        "is_marked_as_unread":marked,"view_as_topics":false,"notification_settings":org_settings(),"last_message":raw(chat,19,"latest")})
}
fn org_fixture() -> State {
    let mut s = ready();
    let c = org_chat(
        11,
        vec![org_position(ChatList::Main, "789", false)],
        0,
        false,
    );
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    s.command(Command::OpenChat(11));
    s
}
fn org_inspect(
    s: &mut State,
    chat_id: i64,
    list: ChatList,
    generation: u64,
    allowed: Vec<ChatList>,
) -> Vec<crate::ChatOrganizationAction> {
    s.command(Command::InspectChatOrganization {
        chat_id,
        list,
        generation,
    });
    reply(
        s,
        "getChatListsToAddChat",
        json!({"@type":"chatLists","chat_lists":allowed.iter().map(|l|l.wire()).collect::<Vec<_>>() }),
    );
    match s.events.back() {
        Some(Event::ChatOrganization {
            chat_id: id,
            list: l,
            generation: g,
            actions,
        }) if (*id, *l, *g) == (chat_id, list, generation) => actions.clone(),
        _ => panic!("current organization grant expected"),
    }
}
fn org_change(
    s: &mut State,
    chat_id: i64,
    list: ChatList,
    generation: u64,
    action: crate::ChatOrganizationAction,
) {
    s.command(Command::ChangeChatOrganization {
        chat_id,
        list,
        generation,
        action,
    });
}

#[test]
fn archive_uses_authoritative_destination_and_only_refresh_changes_membership() {
    use crate::{ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let mut s = org_fixture();
    let actions = org_inspect(&mut s, 11, ChatList::Main, 1, vec![ChatList::Archive]);
    assert!(actions.contains(&A::MoveTo(ChatList::Archive)));
    assert!(!actions.contains(&A::MoveTo(ChatList::Main)));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "viewMessages" || r["@type"] == "addChatToList")
    );
    org_change(&mut s, 11, ChatList::Main, 1, A::MoveTo(ChatList::Archive));
    org_change(&mut s, 11, ChatList::Main, 1, A::MoveTo(ChatList::Archive));
    assert_eq!(
        s.requests
            .iter()
            .filter(|r| r["@type"] == "addChatToList")
            .count(),
        1
    );
    let req = s.requests.last().unwrap();
    assert_eq!(req["chat_id"], 11);
    assert_eq!(req["chat_list"], ChatList::Archive.wire());
    assert_eq!(s.lists.order(11, ChatList::Main), 789);
    reply(&mut s, "addChatToList", json!({"@type":"ok"}));
    assert_eq!(s.lists.order(11, ChatList::Main), 789);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::ChatOrganizationResult { .. }))
    );
    reply(
        &mut s,
        "getChat",
        org_chat(
            11,
            vec![org_position(ChatList::Archive, "99", false)],
            0,
            false,
        ),
    );
    assert_eq!(s.lists.order(11, ChatList::Main), 0);
    assert_eq!(s.lists.order(11, ChatList::Archive), 99);
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatOrganizationResult {
            chat_id: 11,
            generation: 1,
            action: A::MoveTo(ChatList::Archive),
            outcome: O::Applied,
            ..
        })
    ));
    s.command(Command::OpenList(ChatList::Archive));
    let actions = org_inspect(&mut s, 11, ChatList::Archive, 2, vec![ChatList::Main]);
    assert!(actions.contains(&A::MoveTo(ChatList::Main)));
    org_change(&mut s, 11, ChatList::Archive, 2, A::MoveTo(ChatList::Main));
    assert_eq!(
        s.requests.last().unwrap()["chat_list"],
        ChatList::Main.wire()
    );
}

#[test]
fn pin_is_scoped_to_exact_folder_and_no_stale_or_foreign_mutation() {
    use crate::{ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let mut s = org_fixture();
    folder_update(&mut s, &[4]);
    let folder = ChatList::Folder(4);
    s.consume(json!({"@type":"updateChatPosition","chat_id":11,"position":org_position(folder,"550",false)}));
    s.command(Command::OpenList(folder));
    let actions = org_inspect(&mut s, 11, folder, 1, vec![ChatList::Archive]);
    assert!(actions.contains(&A::SetPinned(true)));
    org_change(&mut s, 22, folder, 1, A::SetPinned(true));
    org_change(&mut s, 11, ChatList::Main, 1, A::SetPinned(true));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "toggleChatIsPinned")
    );
    org_change(&mut s, 11, folder, 1, A::SetPinned(true));
    let req = s.requests.last().unwrap();
    assert_eq!(req["@type"], "toggleChatIsPinned");
    assert_eq!(req["chat_list"], folder.wire());
    assert_eq!(req["is_pinned"], true);
    reply(
        &mut s,
        "toggleChatIsPinned",
        json!({"@type":"error","code":400,"message":"limit"}),
    );
    assert_eq!(s.lists.pinned(11, folder), Some(false));
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatOrganizationResult {
            outcome: O::Failed(_),
            ..
        })
    ));
    org_inspect(&mut s, 11, folder, 2, vec![]);
    s.consume(json!({"@type":"updateChatPosition","chat_id":11,"position":org_position(folder,"999",true)}));
    org_change(&mut s, 11, folder, 2, A::SetPinned(true));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "toggleChatIsPinned")
    );
    let actions = org_inspect(&mut s, 11, folder, 3, vec![]);
    assert!(actions.contains(&A::SetPinned(false)));
    org_change(&mut s, 11, folder, 3, A::SetPinned(false));
    assert_eq!(s.requests.last().unwrap()["is_pinned"], false);
}

#[test]
fn unread_and_read_are_explicit_and_latest_message_scoped() {
    use crate::ChatOrganizationAction as A;
    let mut s = org_fixture();
    let actions = org_inspect(&mut s, 11, ChatList::Main, 1, vec![]);
    assert!(actions.contains(&A::MarkUnread));
    org_change(&mut s, 11, ChatList::Main, 1, A::MarkUnread);
    assert_eq!(
        s.requests.last().unwrap()["@type"],
        "toggleChatIsMarkedAsUnread"
    );
    assert_eq!(s.requests.last().unwrap()["is_marked_as_unread"], true);
    reply(&mut s, "toggleChatIsMarkedAsUnread", json!({"@type":"ok"}));
    reply(
        &mut s,
        "getChat",
        org_chat(
            11,
            vec![org_position(ChatList::Main, "789", false)],
            0,
            true,
        ),
    );
    assert_eq!(s.chats[&11].marked_unread, Some(true));
    let actions = org_inspect(&mut s, 11, ChatList::Main, 2, vec![]);
    assert!(actions.contains(&A::MarkRead));
    org_change(&mut s, 11, ChatList::Main, 2, A::MarkRead);
    assert_eq!(s.requests.last().unwrap()["is_marked_as_unread"], false);
    reply(&mut s, "toggleChatIsMarkedAsUnread", json!({"@type":"ok"}));
    reply(
        &mut s,
        "getChat",
        org_chat(
            11,
            vec![org_position(ChatList::Main, "789", false)],
            3,
            false,
        ),
    );
    assert!(!s.requests.iter().any(|r| r["@type"] == "viewMessages"));
    let actions = org_inspect(&mut s, 11, ChatList::Main, 3, vec![]);
    assert!(actions.contains(&A::MarkRead));
    org_change(&mut s, 11, ChatList::Main, 3, A::MarkRead);
    let req = s.requests.last().unwrap();
    assert_eq!(req["@type"], "viewMessages");
    assert_eq!(req["message_ids"], json!([19]));
    assert_eq!(req["chat_id"], 11);
    assert_eq!(req["source"]["@type"], "messageSourceChatHistory");
    assert_eq!(req["force_read"], true);
}

#[test]
fn manual_mark_read_never_submits_known_view_once_or_expired_latest() {
    use crate::{ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let mut s = org_fixture();
    let mut c = org_chat(
        11,
        vec![org_position(ChatList::Main, "789", false)],
        3,
        false,
    );
    c["last_message"]["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    let actions = org_inspect(&mut s, 11, ChatList::Main, 1, vec![]);
    assert!(!actions.contains(&A::MarkRead));
    org_change(&mut s, 11, ChatList::Main, 1, A::MarkRead);
    assert!(!s.requests.iter().any(|v| kind(v) == "viewMessages"));
    let ordinary = org_chat(
        11,
        vec![org_position(ChatList::Main, "789", false)],
        3,
        false,
    );
    s.consume(json!({"@type":"updateNewChat","chat":ordinary}));
    let actions = org_inspect(&mut s, 11, ChatList::Main, 2, vec![]);
    assert!(actions.contains(&A::MarkRead));
    org_change(&mut s, 11, ChatList::Main, 2, A::MarkRead);
    assert!(s.requests.iter().any(|v| kind(v) == "viewMessages"));
    s.consume(
        json!({"@type":"updateMessageContent","chat_id":11,"message_id":19,
        "new_content":{"@type":"messageExpiredVideo"}}),
    );
    let wires: Vec<_> = std::iter::from_fn(|| s.next_native_request()).collect();
    assert!(!wires.iter().any(|v| kind(v) == "viewMessages"));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ChatOrganizationResult {
            generation: 2,
            action: A::MarkRead,
            outcome: O::Failed(_),
            ..
        }
    )));
}
fn notification_wire(s: &mut State, name: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        if kind(&q) == name {
            return q;
        }
        assert_ne!(
            kind(&q),
            "setChatNotificationSettings",
            "unexpected notification write"
        );
    }
    panic!("missing native {name}");
}
fn notification_chat(settings: Value) -> Value {
    let mut chat = org_chat(
        11,
        vec![org_position(ChatList::Main, "789", false)],
        0,
        false,
    );
    chat["notification_settings"] = settings;
    chat
}
fn notification_fixture() -> State {
    let mut s = org_fixture();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s
}
fn notification_reply(s: &mut State, name: &str, value: Value) {
    let q = notification_wire(s, name);
    wire_reply(s, &q, value);
}
#[test]
fn notification_action_preserves_every_unrelated_setting_and_rejects_saved_messages() {
    use crate::{
        ChatOrganizationAction as A, ChatOrganizationOutcome as O, NotificationChoice as N,
    };
    let mut s = notification_fixture();
    let actions = org_inspect(&mut s, 11, ChatList::Main, 1, vec![]);
    assert!(actions.contains(&A::Notifications(N::Mute)));
    assert!(actions.contains(&A::Notifications(N::Unmute)));
    org_change(&mut s, 11, ChatList::Main, 1, A::Notifications(N::Mute));
    notification_reply(&mut s, "getChat", notification_chat(org_settings()));
    let req = notification_wire(&mut s, "setChatNotificationSettings");
    let mut expected = org_settings();
    expected["use_default_mute_for"] = json!(false);
    expected["mute_for"] = json!(i32::MAX);
    assert_eq!(req["notification_settings"], expected);
    wire_reply(&mut s, &req, json!({"@type":"ok"}));
    const NOW: i64 = 1_800_000_000;
    let clock = notification_wire(&mut s, "getOption");
    assert_eq!(clock["name"], "unix_time");
    wire_reply(
        &mut s,
        &clock,
        json!({"@type":"optionValueInteger","value":NOW.to_string()}),
    );
    // Native TDLib reports remaining seconds, not the saturated input value.
    expected["mute_for"] = json!(i64::from(i32::MAX) - NOW);
    notification_reply(&mut s, "getChat", notification_chat(expected.clone()));
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatOrganizationResult {
            outcome: O::Applied,
            ..
        })
    ));
    assert!(
        org_inspect(&mut s, 11, ChatList::Main, 2, vec![]).contains(&A::Notifications(N::Default))
    );
    org_change(&mut s, 11, ChatList::Main, 2, A::Notifications(N::Default));
    notification_reply(&mut s, "getChat", notification_chat(expected));
    let q = notification_wire(&mut s, "setChatNotificationSettings");
    assert_eq!(q["notification_settings"], org_settings());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    notification_reply(&mut s, "getChat", notification_chat(org_settings()));
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatOrganizationResult {
            outcome: O::Applied,
            ..
        })
    ));
    // A separate synthetic self-account fixture: native TDLib disallows Saved Messages.
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"77"}}));
    let mut saved = org_chat(
        77,
        vec![org_position(ChatList::Main, "100", false)],
        0,
        false,
    );
    saved["type"] = json!({"@type":"chatTypePrivate","user_id":77});
    s.consume(json!({"@type":"updateNewChat","chat":saved}));
    s.command(Command::OpenChat(77));
    let actions = org_inspect(&mut s, 77, ChatList::Main, 1, vec![]);
    assert!(!actions.iter().any(|a| matches!(a, A::Notifications(_))));
    org_change(&mut s, 77, ChatList::Main, 1, A::Notifications(N::Mute));
    assert!(
        !s.requests
            .iter()
            .any(|r| kind(r) == "setChatNotificationSettings")
    );
}

#[test]
fn refresh_never_overwrites_newer_live_order_and_open_chat_cancels_grants() {
    use crate::{ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let mut s = org_fixture();
    org_inspect(&mut s, 11, ChatList::Main, 1, vec![ChatList::Archive]);
    let other = org_chat(
        22,
        vec![org_position(ChatList::Main, "50", false)],
        0,
        false,
    );
    s.consume(json!({"@type":"updateNewChat","chat":other}));
    s.command(Command::OpenChat(22));
    org_change(&mut s, 11, ChatList::Main, 1, A::MoveTo(ChatList::Archive));
    assert!(!s.requests.iter().any(|r| r["@type"] == "addChatToList"));
    s.command(Command::OpenChat(11));
    org_inspect(&mut s, 11, ChatList::Main, 2, vec![]);
    org_change(&mut s, 11, ChatList::Main, 2, A::SetPinned(true));
    reply(&mut s, "toggleChatIsPinned", json!({"@type":"ok"}));
    s.consume(json!({"@type":"updateChatPosition","chat_id":11,"position":org_position(ChatList::Main,"999",true)}));
    reply(
        &mut s,
        "getChat",
        org_chat(
            11,
            vec![org_position(ChatList::Main, "100", false)],
            0,
            false,
        ),
    );
    assert_eq!(s.lists.order(11, ChatList::Main), 999);
    assert_eq!(s.lists.pinned(11, ChatList::Main), Some(true));
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatOrganizationResult {
            outcome: O::AcceptedNeedsRefresh,
            ..
        })
    ));
}

#[test]
fn uncertain_refresh_must_be_verified_before_granting_new_actions() {
    use crate::{ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let mut s = org_fixture();
    org_inspect(&mut s, 11, ChatList::Main, 1, vec![]);
    org_change(&mut s, 11, ChatList::Main, 1, A::SetPinned(true));
    reply(&mut s, "toggleChatIsPinned", json!({"@type":"ok"}));
    reply(&mut s, "getChat", json!({"@type":"error","code":500}));
    assert!(matches!(
        s.events.back(),
        Some(Event::ChatOrganizationResult {
            outcome: O::AcceptedNeedsRefresh,
            ..
        })
    ));
    s.command(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation: 2,
    });
    assert_eq!(s.requests.last().unwrap()["@type"], "getChat");
    let pinned = org_chat(
        11,
        vec![org_position(ChatList::Main, "900", true)],
        0,
        false,
    );
    reply(&mut s, "getChat", pinned);
    assert_eq!(s.requests.last().unwrap()["@type"], "getChatListsToAddChat");
    reply(
        &mut s,
        "getChatListsToAddChat",
        json!({"@type":"chatLists","chat_lists":[]}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::ChatOrganization{generation:2,actions,..}) if actions.contains(&A::SetPinned(false))&&!actions.contains(&A::SetPinned(true)))
    );
}

#[test]
fn folder_update_settles_invalidated_menu_check_without_mutation() {
    let mut s = org_fixture();
    s.command(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation: 1,
    });
    folder_update(&mut s, &[44]);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ChatOrganizationFailed {
            chat_id: 11,
            generation: 1,
            ..
        }
    )));
    reply(
        &mut s,
        "getChatListsToAddChat",
        json!({"@type":"chatLists","chat_lists":[ChatList::Archive.wire()]}),
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::ChatOrganization { generation: 1, .. }))
    );
}

#[test]
fn signout_revokes_chat_organization_grants_and_prevents_late_refresh() {
    use crate::{ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let mut s = org_fixture();
    org_inspect(&mut s, 11, ChatList::Main, 1, vec![ChatList::Archive]);
    s.command(Command::SignOut);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ChatOrganizationFailed {
            chat_id: 11,
            generation: 1,
            ..
        }
    )));
    org_change(&mut s, 11, ChatList::Main, 1, A::MoveTo(ChatList::Archive));
    assert!(!s.requests.iter().any(|r| r["@type"] == "addChatToList"));
    let mut s = org_fixture();
    org_inspect(&mut s, 11, ChatList::Main, 1, vec![]);
    org_change(&mut s, 11, ChatList::Main, 1, A::SetPinned(true));
    s.command(Command::SignOut);
    reply(&mut s, "toggleChatIsPinned", json!({"@type":"ok"}));
    assert!(!s.requests.iter().any(|r| r["@type"] == "getChat"));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ChatOrganizationResult {
            chat_id: 11,
            generation: 1,
            action: A::SetPinned(true),
            outcome: O::AcceptedNeedsRefresh,
            ..
        }
    )));
    assert_eq!(s.lists.pinned(11, ChatList::Main), Some(false));
}
#[test]
fn notification_groups_are_explicit_correlated_local_options() {
    let mut s = state();
    s.command(Command::DesktopNotifications {
        generation: 1,
        enabled: true,
    });
    assert!(s.requests.is_empty());
    assert!(matches!(
        s.events.back(),
        Some(Event::DesktopNotificationConfig {
            generation: 1,
            result: Err(_),
            ..
        })
    ));
    authorize(&mut s, "authorizationStateReady");
    assert!(s.requests.iter().all(|r| r["@type"] != "setOption"));
    s.command(Command::DesktopNotifications {
        generation: 2,
        enabled: true,
    });
    let r = s.requests.last().unwrap();
    assert_eq!(r["name"], "notification_group_count_max");
    assert_eq!(
        r["value"],
        json!({"@type":"optionValueInteger","value":"16"})
    );
    reply(&mut s, "setOption", json!({"@type":"ok"}));
    assert!(matches!(
        s.events.back(),
        Some(Event::DesktopNotificationConfig {
            generation: 2,
            enabled: true,
            result: Ok(())
        })
    ));
    s.consume(
        json!({"@type":"updateActiveNotifications","groups":[{"notifications":[{"id":12}]}]}),
    );
    assert!(matches!(
        s.events.back(),
        Some(Event::DesktopNotification(
            crate::notification::Update::Baseline { max_id: 12 }
        ))
    ));
    s.command(Command::DesktopNotifications {
        generation: 3,
        enabled: false,
    });
    assert_eq!(s.requests.last().unwrap()["value"]["value"], "0");
    reply(
        &mut s,
        "setOption",
        json!({"@type":"error","code":400,"message":"secret server text"}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::DesktopNotificationConfig{generation:3,enabled:false,result:Err(e)}) if !e.contains("secret"))
    );
}

#[path = "poll_tests.rs"]
mod poll_tests;
#[path = "privacy_tests.rs"]
mod privacy_tests;
const TEST_FORUM_CHAT: i64 = -1000000000717;
const TEST_FORUM_GROUP: i64 = 717;
fn forum_group(is_forum: bool) -> Value {
    json!({"@type":"supergroup","id":TEST_FORUM_GROUP,"is_forum":is_forum,"is_channel":false,"is_direct_messages_group":false,
        "is_broadcast_group":false,"status":{"@type":"chatMemberStatusMember"},"paid_message_star_count":0})
}
fn forum_fixture() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(true)}));
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":TEST_FORUM_CHAT,"title":"Forum fixture",
        "type":{"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false},
        "permissions":{"can_send_basic_messages":true,"can_send_documents":true},"has_protected_content":false,
        "positions":[{"@type":"chatPosition","list":{"@type":"chatListMain"},"order":"500","is_pinned":false}],"unread_count":3,"is_marked_as_unread":false}}));
    s.command(Command::OpenChat(TEST_FORUM_CHAT));
    assert_eq!(s.chats[&TEST_FORUM_CHAT].forum_available, Some(true));
    s
}
fn topic_message(chat: i64, topic: Option<i32>, id: i64, text: &str) -> Value {
    let mut m = raw(chat, id, text);
    m["topic_id"] = topic.map_or(
        Value::Null,
        |id| json!({"@type":"messageTopicForum","forum_topic_id":id}),
    );
    m
}
fn topic_fixture(chat: i64, id: i32, name: &str, order: &str, unread: i32) -> Value {
    json!({"@type":"forumTopic","info":{"@type":"forumTopicInfo","chat_id":chat,"forum_topic_id":id,"name":name,
        "is_general":id==1,"is_closed":id==2,"is_hidden":false},"order":order,"is_pinned":false,
        "unread_count":unread,"last_message":topic_message(chat,Some(id),50+id as i64,name)})
}
fn topic_page(topics: Vec<Value>, date: i32, message: i64, topic: i32) -> Value {
    json!({"@type":"forumTopics","total_count":99,"topics":topics,"next_offset_date":date,
        "next_offset_message_id":message,"next_offset_forum_topic_id":topic})
}
fn begin_forum(s: &mut State, generation: u64, query: &str) {
    s.command(Command::Forum(crate::forum::ForumCommand::Browse {
        chat_id: TEST_FORUM_CHAT,
        generation,
        query: query.into(),
    }));
    assert_eq!(s.requests.last().unwrap()["@type"], "getSupergroup");
    assert_eq!(
        s.requests.last().unwrap()["supergroup_id"],
        TEST_FORUM_GROUP
    );
    reply(s, "getSupergroup", forum_group(true));
    assert_eq!(s.requests.last().unwrap()["@type"], "getForumTopics");
    assert_eq!(s.requests.last().unwrap()["query"], query);
}
fn loaded_forum() -> State {
    let mut s = forum_fixture();
    begin_forum(&mut s, 1, "");
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![
                topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 3),
                topic_fixture(TEST_FORUM_CHAT, 2, "Closed work", "88", 4),
            ],
            0,
            0,
            0,
        ),
    );
    s
}
fn forum_select(s: &mut State, key: crate::forum::ConversationKey, generation: u64) {
    s.command(Command::Forum(crate::forum::ForumCommand::Select {
        key,
        directory_generation: 1,
        generation,
    }));
}
fn last_forum_history(s: &State) -> (crate::forum::ConversationKey, Vec<Message>, bool, bool) {
    s.events
        .iter()
        .rev()
        .find_map(|event| {
            if let Event::Forum(crate::forum::ForumEvent::History {
                key,
                messages,
                has_more,
                loading,
                ..
            }) = event
            {
                Some((*key, messages.clone(), *has_more, *loading))
            } else {
                None
            }
        })
        .expect("topic transcript")
}

#[test]
fn native_forum_capability_and_exact_cursor_gate_paginated_topics() {
    use crate::forum::{ForumCommand as C, ForumCursor, ForumEvent as E};
    let mut s = forum_fixture();
    s.command(Command::Forum(C::Browse {
        chat_id: TEST_FORUM_CHAT,
        generation: 1,
        query: "".into(),
    }));
    reply(&mut s, "getSupergroup", forum_group(false));
    assert!(!s.requests.iter().any(|q| q["@type"] == "getForumTopics"));
    assert!(matches!(
        s.events.back(),
        Some(Event::Forum(E::TopicsFailed { generation: 1, .. }))
    ));
    begin_forum(&mut s, 2, "work");
    assert_eq!(s.requests.last().unwrap()["offset_date"], 0);
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![
                topic_fixture(TEST_FORUM_CHAT, 1, "General", "900", 7),
                topic_fixture(TEST_FORUM_CHAT, 2, "Work", "800", 3),
                topic_fixture(99, 5, "Foreign", "990", 100),
            ],
            123,
            0,
            2,
        ),
    );
    let next = ForumCursor {
        date: 123,
        message_id: 0,
        topic_id: 2,
    };
    assert!(
        matches!(s.events.back(),Some(Event::Forum(E::Topics{generation:2,topics,next:Some(c),loading:false,..}))
        if *c==next && topics.len()==2 && topics[0].is_general&&topics[0].unread_count==7 && topics[1].closed)
    );
    s.command(Command::Forum(C::More {
        chat_id: TEST_FORUM_CHAT,
        generation: 2,
        cursor: ForumCursor {
            message_id: 19,
            ..next
        },
    }));
    assert!(!s.requests.iter().any(|q| q["@type"] == "getForumTopics"));
    s.command(Command::Forum(C::More {
        chat_id: TEST_FORUM_CHAT,
        generation: 2,
        cursor: next,
    }));
    let q = s.requests.last().unwrap();
    assert_eq!(q["offset_date"], 123);
    assert_eq!(q["offset_message_id"], 0);
    assert_eq!(q["offset_forum_topic_id"], 2);
    assert_eq!(q["query"], "work");
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![topic_fixture(TEST_FORUM_CHAT, 2, "Updated work", "999", 9)],
            123,
            0,
            2,
        ),
    );
    assert!(
        matches!(s.events.back(),Some(Event::Forum(E::Topics{topics,next:None,..}))if topics.len()==2&&topics[0].key.topic()==Some(2)&&topics[0].unread_count==9)
    );
}

#[test]
fn exact_forum_topic_scope_including_general_rejects_null_and_other_topic_live() {
    use crate::forum::{ConversationKey as K, ConversationScope as S, ForumEvent as E};
    let mut s = loaded_forum();
    let key = K::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 99), 2);
    forum_select(
        &mut s,
        K {
            chat_id: TEST_FORUM_CHAT,
            scope: S::Thread(1),
        },
        2,
    );
    assert!(
        !s.requests
            .iter()
            .any(|q| q["@type"] == "getForumTopicHistory")
    );
    forum_select(&mut s, key, 2);
    assert_eq!(s.requests.last().unwrap()["forum_topic_id"], 1);
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[
            topic_message(TEST_FORUM_CHAT,Some(1),9,"General scope"),
            topic_message(TEST_FORUM_CHAT,None,10,"Null is not General"),
            topic_message(TEST_FORUM_CHAT,Some(2),11,"Other topic"),
            topic_message(99,Some(1),12,"Foreign chat")
        ]}),
    );
    let (scope, rows, _, loading) = last_forum_history(&s);
    assert_eq!(scope, key);
    assert_eq!(rows.iter().map(|m| m.id).collect::<Vec<_>>(), vec![9]);
    assert!(!loading);
    s.consume(json!({"@type":"updateNewMessage","message":topic_message(TEST_FORUM_CHAT,Some(2),50,"Other live")}));
    s.consume(json!({"@type":"updateNewMessage","message":topic_message(TEST_FORUM_CHAT,Some(1),51,"General live")}));
    s.consume(json!({"@type":"updateMessageContent","chat_id":TEST_FORUM_CHAT,"message_id":50,"new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"Other edited","entities":[]}}}));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":TEST_FORUM_CHAT,"message_ids":[50],"from_cache":false}));
    assert_eq!(
        last_forum_history(&s)
            .1
            .iter()
            .map(|m| m.id)
            .collect::<Vec<_>>(),
        vec![9, 51]
    );
    s.consume(json!({"@type":"updateMessageContent","chat_id":TEST_FORUM_CHAT,"message_id":51,"new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"General edited","entities":[]}}}));
    assert_eq!(
        last_forum_history(&s).1.last().unwrap().text,
        "General edited"
    );
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":TEST_FORUM_CHAT,"message_ids":[9],"from_cache":false}));
    assert_eq!(
        last_forum_history(&s)
            .1
            .iter()
            .map(|m| m.id)
            .collect::<Vec<_>>(),
        vec![51]
    );
    assert!(s.events.iter().rev().any(|event|matches!(event,Event::Forum(E::Topics{topics,stale:true,..}) if topics.iter().find(|t|t.is_general).unwrap().unread_count==3)));
    assert!(
        !s.requests.iter().any(|q| q["@type"] == "viewMessages"),
        "read-only forum must never mark messages read"
    );
}

#[test]
fn scoped_history_pagination_reconciles_intervening_edits_and_deletes_without_cross_topic_rows() {
    use crate::forum::{ConversationKey as K, ForumCommand as C};
    let mut s = loaded_forum();
    let key = K::forum(TEST_FORUM_CHAT, 2);
    forum_select(&mut s, key, 2);
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic_message(TEST_FORUM_CHAT,Some(2),100,"Newest"),topic_message(TEST_FORUM_CHAT,Some(2),90,"Earlier")]}),
    );
    s.command(Command::Forum(C::Earlier {
        key,
        generation: 2,
        from_message_id: 100,
    }));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "getForumTopicHistory")
    );
    s.command(Command::Forum(C::Earlier {
        key,
        generation: 2,
        from_message_id: 90,
    }));
    assert_eq!(s.requests.last().unwrap()["from_message_id"], 90);
    s.consume(json!({"@type":"updateMessageContent","chat_id":TEST_FORUM_CHAT,"message_id":80,"new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"New edit","entities":[]}}}));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":TEST_FORUM_CHAT,"message_ids":[70],"from_cache":false}));
    s.consume(json!({"@type":"updateNewMessage","message":topic_message(TEST_FORUM_CHAT,Some(2),110,"Live")}));
    assert!(
        last_forum_history(&s).3,
        "live update does not settle outstanding history"
    );
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[
            topic_message(TEST_FORUM_CHAT,Some(2),90,"Inclusive anchor"),
            topic_message(TEST_FORUM_CHAT,Some(2),80,"Stale edit"),
            topic_message(TEST_FORUM_CHAT,Some(2),70,"Deleted"),
            topic_message(TEST_FORUM_CHAT,Some(1),75,"Wrong")
        ]}),
    );
    let (_, rows, has_more, loading) = last_forum_history(&s);
    assert!(has_more && !loading);
    assert_eq!(
        rows.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![80, 90, 100, 110]
    );
    assert_eq!(rows[0].text, "New edit");
    s.command(Command::Forum(C::Earlier {
        key,
        generation: 2,
        from_message_id: 80,
    }));
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[]}),
    );
    assert!(!last_forum_history(&s).2);
}

#[test]
fn forum_scope_blocks_normal_mutation_and_old_topic_replies_after_navigation() {
    use crate::forum::{ConversationKey as K, ForumCommand as C, ForumEvent as E};
    let mut s = loaded_forum();
    let key = K::forum(TEST_FORUM_CHAT, 2);
    forum_select(&mut s, key, 2);
    s.command(Command::SendText {
        chat_id: TEST_FORUM_CHAT,
        text: "No unscoped send".into(),
    });
    s.command(Command::InspectChatOrganization {
        chat_id: TEST_FORUM_CHAT,
        list: ChatList::Main,
        generation: 1,
    });
    s.command(Command::DeleteMessage {
        chat_id: TEST_FORUM_CHAT,
        message_id: 123,
        revoke: true,
    });
    s.command(Command::DownloadMedia {
        chat_id: TEST_FORUM_CHAT,
        message_id: 123,
        file_id: 9,
        generation: 1,
    });
    s.command(Command::BeginForward {
        chat_id: TEST_FORUM_CHAT,
        message_id: 123,
    });
    assert!(!s.requests.iter().any(|q| matches!(
        q["@type"].as_str(),
        Some(
            "sendMessage"
                | "getChatListsToAddChat"
                | "deleteMessages"
                | "downloadFile"
                | "getMessageProperties"
        )
    )));
    s.command(Command::Forum(C::BackToTopics { key, generation: 2 }));
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 1), 3);
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic_message(TEST_FORUM_CHAT,Some(2),8,"Late old topic")]}),
    );
    assert!(!s.events.iter().any(|e|matches!(e,Event::Forum(E::History{generation:3,messages,..})if messages.iter().any(|m|m.id==8))));
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic_message(TEST_FORUM_CHAT,Some(1),9,"Current")]}),
    );
    assert_eq!(last_forum_history(&s).0, K::forum(TEST_FORUM_CHAT, 1));
    s.command(Command::Forum(C::Close {
        chat_id: TEST_FORUM_CHAT,
        directory_generation: 1,
    }));
    s.command(Command::SendText {
        chat_id: TEST_FORUM_CHAT,
        text: "Ordinary chat restored".into(),
    });
    assert!(
        s.requests
            .iter()
            .any(|q| q["@type"] == "sendMessage" && q["chat_id"] == TEST_FORUM_CHAT)
    );
}

#[test]
fn superseded_forum_query_and_revoked_capability_never_apply_late_pages() {
    use crate::forum::{ConversationKey as K, ForumCommand as C, ForumEvent as E};
    let mut s = forum_fixture();
    s.command(Command::Forum(C::Browse {
        chat_id: TEST_FORUM_CHAT,
        generation: 1,
        query: "old".into(),
    }));
    s.command(Command::Forum(C::Browse {
        chat_id: TEST_FORUM_CHAT,
        generation: 2,
        query: "new".into(),
    }));
    reply(&mut s, "getSupergroup", forum_group(true));
    assert!(!s.requests.iter().any(|q| q["@type"] == "getForumTopics"));
    reply(&mut s, "getSupergroup", forum_group(true));
    assert_eq!(s.requests.last().unwrap()["query"], "new");
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![topic_fixture(TEST_FORUM_CHAT, 1, "General", "100", 1)],
            0,
            0,
            0,
        ),
    );
    let key = K::forum(TEST_FORUM_CHAT, 1);
    s.command(Command::Forum(C::Select {
        key,
        directory_generation: 2,
        generation: 3,
    }));
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(false)}));
    assert!(
        s.events.iter().any(|e|matches!(e,Event::Forum(E::HistoryFailed{key:k,generation:3,retryable:false,..})if *k==key))
    );
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic_message(TEST_FORUM_CHAT,Some(1),100,"Old restricted topic")]}),
    );
    assert!(!s.events.iter().any(
        |e| matches!(e,Event::Forum(E::History{messages,..})if messages.iter().any(|m|m.id==100))
    ));
}

#[test]
fn topic_info_and_pin_updates_win_over_late_list_snapshot_without_guessing_counts() {
    use crate::forum::ForumEvent as E;
    let mut s = forum_fixture();
    begin_forum(&mut s, 1, "");
    let mut info = topic_fixture(TEST_FORUM_CHAT, 2, "Renamed", "99", 0)["info"].clone();
    info["is_closed"] = json!(false);
    s.consume(json!({"@type":"updateForumTopicInfo","info":info}));
    s.consume(json!({"@type":"updateForumTopic","chat_id":TEST_FORUM_CHAT,"forum_topic_id":2,"is_pinned":true}));
    reply(
        &mut s,
        "getForumTopics",
        topic_page(
            vec![topic_fixture(TEST_FORUM_CHAT, 2, "Older name", "99", 7)],
            0,
            0,
            0,
        ),
    );
    assert!(
        matches!(s.events.back(),Some(Event::Forum(E::Topics{topics,stale:true,..}))
        if topics.len()==1 && topics[0].title=="Renamed"&&!topics[0].closed&&topics[0].pinned&&topics[0].unread_count==7)
    );
}

#[test]
fn forum_capability_revoked_while_checking_rejects_late_verified_reply() {
    use crate::forum::{ForumCommand as C, ForumEvent as E};
    let mut s = forum_fixture();
    s.command(Command::Forum(C::Browse {
        chat_id: TEST_FORUM_CHAT,
        generation: 1,
        query: "".into(),
    }));
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group(false)}));
    assert!(matches!(
        s.events.back(),
        Some(Event::Forum(E::TopicsFailed { generation: 1, .. }))
    ));
    reply(&mut s, "getSupergroup", forum_group(true));
    assert!(!s.requests.iter().any(|q| q["@type"] == "getForumTopics"));
}

#[test]
fn transport_close_invalidates_inflight_forum_history_before_authorization_closes() {
    use crate::forum::{ConversationKey as K, ForumEvent as E};
    let mut s = loaded_forum();
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 1), 2);
    s.interrupt_sign_out();
    let events = s.events.len();
    reply(
        &mut s,
        "getForumTopicHistory",
        json!({"@type":"messages","messages":[topic_message(TEST_FORUM_CHAT,Some(1),42,"Late during transport shutdown")]}),
    );
    assert!(
        !s.events
            .iter()
            .skip(events)
            .any(|e| matches!(e, Event::Forum(E::History { .. })))
    );
    assert!(!s.forum.active());
}

#[path = "blocked_tests.rs"]
mod blocked_tests;

#[path = "forum_send_tests.rs"]
mod forum_send_tests;
#[path = "poll_creation_tests.rs"]
mod poll_creation_tests;

#[test]
fn desktop_notification_configuration_is_account_scoped_during_read_only_forum() {
    let mut s = loaded_forum();
    forum_select(
        &mut s,
        crate::forum::ConversationKey::forum(TEST_FORUM_CHAT, 1),
        2,
    );
    assert!(s.forum.active());
    assert!(!s.ready_for_actions());
    s.command(Command::DesktopNotifications {
        generation: 4,
        enabled: true,
    });
    assert_eq!(
        s.requests.last().unwrap()["name"],
        "notification_group_count_max"
    );
    reply(&mut s, "setOption", json!({"@type":"ok"}));
    assert!(matches!(
        s.events.back(),
        Some(Event::DesktopNotificationConfig {
            generation: 4,
            enabled: true,
            result: Ok(())
        })
    ));
    assert!(s.forum.active());
    s.command(Command::SignOut);
    let before = s.requests.len();
    s.command(Command::DesktopNotifications {
        generation: 5,
        enabled: true,
    });
    assert_eq!(s.requests.len(), before);
    assert!(matches!(
        s.events.back(),
        Some(Event::DesktopNotificationConfig {
            generation: 5,
            enabled: true,
            result: Err(_)
        })
    ));
}

fn typing_fixture() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(
        json!({"@type":"updateUser","user":{"id":11,"first_name":"Fixture","last_name":"Sender"}}),
    );
    s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Fixture chat","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"permissions":{"can_send_basic_messages":true}}}));
    s.command(Command::OpenChat(11));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert_eq!(s.access.can_send(11), Some(true));
    s
}
fn typing_requests(s: &State) -> Vec<&Value> {
    s.requests
        .iter()
        .filter(|v| v["@type"] == "sendChatAction")
        .collect()
}
fn typing_pulse(
    s: &mut State,
    generation: u64,
    chat: i64,
    lease: u64,
    permit: &crate::typing::Permit,
    now: std::time::Instant,
) {
    s.typing_pulse(
        generation,
        chat,
        lease,
        s.typing_connection_epoch(),
        permit.clone(),
        now,
    )
}
/// Model the worker's real dispatch boundary, not enqueue. Unrelated fixture
/// requests remain in the queue; actual typing requests are consumed once.
fn dispatch_typing(s: &mut State, now: std::time::Instant) -> Vec<Value> {
    let mut typing = Vec::new();
    s.requests.retain(|request| {
        if request["@type"] == "sendChatAction" {
            typing.push(request.clone());
            false
        } else {
            true
        }
    });
    typing
        .into_iter()
        .filter(|request| s.allow_native_typing_dispatch(request, now))
        .collect()
}
fn positive_typing(r: &Value) -> bool {
    r["action"]["@type"] == "chatActionTyping"
}
#[test]
fn normal_typing_is_scoped_throttled_and_cancels_exact_lease() {
    use crate::typing::{Command as C, Permit};
    use std::time::{Duration, Instant};
    let mut s = typing_fixture();
    let now = Instant::now();
    assert!(
        typing_requests(&s).is_empty(),
        "opening a chat or reconnecting does not type"
    );
    typing_pulse(&mut s, 1, 22, 1, &Permit::new(), now);
    typing_pulse(&mut s, 0, 11, 1, &Permit::new(), now);
    assert!(typing_requests(&s).is_empty());
    let permit = Permit::new();
    typing_pulse(&mut s, 1, 11, 2, &permit, now);
    typing_pulse(&mut s, 1, 11, 2, &permit, now + Duration::from_secs(2));
    assert_eq!(typing_requests(&s).len(), 1);
    let first = dispatch_typing(&mut s, now);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["chat_id"], 11);
    assert!(first[0].get("topic_id").unwrap().is_null());
    assert_eq!(first[0]["business_connection_id"], "");
    assert!(positive_typing(&first[0]));
    assert!(first[0].get("text").is_none());
    typing_pulse(&mut s, 1, 11, 2, &permit, now + Duration::from_secs(4));
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(4)).len(),
        1
    );
    s.command(Command::Typing(C::Stop {
        generation: 1,
        chat_id: 11,
        lease: 9,
    }));
    assert!(typing_requests(&s).is_empty());
    s.command(Command::Typing(C::Stop {
        generation: 1,
        chat_id: 11,
        lease: 2,
    }));
    let cancel = dispatch_typing(&mut s, now + Duration::from_secs(4));
    assert_eq!(cancel.len(), 1);
    assert!(cancel[0]["action"].is_null());
    assert_eq!(cancel[0]["chat_id"], 11);
    assert!(!permit.is_allowed());
    typing_pulse(&mut s, 1, 11, 2, &permit, now + Duration::from_secs(9));
    assert!(typing_requests(&s).is_empty());
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 3, &p, now + Duration::from_secs(10));
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(10)).len(),
        1
    );
    s.tick_typing(now + Duration::from_secs(16));
    let idle = dispatch_typing(&mut s, now + Duration::from_secs(16));
    assert_eq!(idle.len(), 1);
    assert!(idle[0]["action"].is_null());
    // There is no disable command. Reject a foreign session marker, then
    // allow the next real edit in the normal generation.
    typing_pulse(
        &mut s,
        2,
        11,
        4,
        &Permit::new(),
        now + Duration::from_secs(20),
    );
    assert!(typing_requests(&s).is_empty());
    typing_pulse(
        &mut s,
        1,
        11,
        5,
        &Permit::new(),
        now + Duration::from_secs(20),
    );
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(20)).len(),
        1
    );
}
#[test]
fn typing_backend_rejects_workspace_and_disconnected_actions() {
    use crate::{settings::SettingsCommand as S, typing::Permit};
    use std::time::{Duration, Instant};
    let mut s = typing_fixture();
    let now = Instant::now();
    s.command(Command::Settings(S::Browse { generation: 1 }));
    typing_pulse(&mut s, 1, 11, 1, &Permit::new(), now);
    assert!(typing_requests(&s).is_empty());
    s.command(Command::Settings(S::Dismiss { generation: 1 }));
    typing_pulse(&mut s, 1, 11, 2, &Permit::new(), now);
    assert_eq!(dispatch_typing(&mut s, now).len(), 1);
    s.command(Command::OpenChat(11));
    let cancel = dispatch_typing(&mut s, now);
    assert_eq!(cancel.len(), 1);
    assert!(cancel[0]["action"].is_null());
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    let epoch = s.typing_connection_epoch();
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateWaitingForNetwork"}}));
    typing_pulse(
        &mut s,
        1,
        11,
        3,
        &Permit::new(),
        now + Duration::from_secs(4),
    );
    assert!(typing_requests(&s).is_empty());
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    assert_ne!(s.typing_connection_epoch(), epoch);
    s.typing_pulse(1, 11, 4, epoch, Permit::new(), now + Duration::from_secs(5));
    assert!(
        typing_requests(&s).is_empty(),
        "old mailbox epoch cannot start after reconnect"
    );
    typing_pulse(
        &mut s,
        1,
        11,
        5,
        &Permit::new(),
        now + Duration::from_secs(5),
    );
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(5)).len(),
        1
    );
    let mut forum = loaded_forum();
    forum.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    forum
        .consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    typing_pulse(&mut forum, 1, TEST_FORUM_CHAT, 1, &Permit::new(), now);
    assert!(typing_requests(&forum).is_empty());
}
#[test]
fn typing_incoming_is_native_sender_and_scope_not_presence() {
    use crate::typing::{Activity, Event as E, Sender};
    let mut s = typing_fixture();
    let mut action = json!({"@type":"updateChatAction","chat_id":11,"topic_id":null,"sender_id":{"@type":"messageSenderUser","user_id":11},"action":{"@type":"chatActionTyping"}});
    s.consume(action.clone());
    assert!(
        matches!(s.events.back(),Some(Event::Typing(E::Activity{chat_id:11,sender:Sender::User(11),name:Some(name),activity:Some(Activity::Typing)})) if name=="Fixture Sender")
    );
    action["topic_id"] = json!({"@type":"messageTopicThread","message_thread_id":42});
    s.consume(action.clone());
    assert!(matches!(
        s.events.back(),
        Some(Event::Typing(E::Activity { activity: None, .. }))
    ));
    action.as_object_mut().unwrap().remove("topic_id");
    s.consume(action.clone());
    assert!(
        matches!(
            s.events.back(),
            Some(Event::Typing(E::Activity {
                activity: Some(Activity::Typing),
                ..
            }))
        ),
        "signed native absent nullable topic denotes ordinary chat"
    );
    action["topic_id"] = json!("malformed topic");
    s.consume(action.clone());
    assert!(matches!(
        s.events.back(),
        Some(Event::Typing(E::Activity { activity: None, .. }))
    ));
    action.as_object_mut().unwrap().remove("topic_id");
    let mut missing_required = action.clone();
    missing_required.as_object_mut().unwrap().remove("action");
    s.consume(missing_required);
    assert!(matches!(
        s.events.back(),
        Some(Event::Typing(E::Activity { activity: None, .. }))
    ));
    action["topic_id"] = Value::Null;
    action["action"]["@type"] = json!("chatActionCancel");
    s.consume(action.clone());
    assert!(matches!(
        s.events.back(),
        Some(Event::Typing(E::Activity { activity: None, .. }))
    ));
    let before = s.events.len();
    action["chat_id"] = json!(22);
    s.consume(action.clone());
    action["chat_id"] = json!(11);
    action["sender_id"]["user_id"] = json!(900);
    s.consume(action);
    assert_eq!(s.events.len(), before);
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateUpdating"}}));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::Typing(E::Clear)))
    );
}
#[test]
fn typing_rate_budget_survives_new_lease_and_close_is_cancel_only() {
    use crate::typing::{Command as C, Permit};
    use std::time::{Duration, Instant};
    let mut s = typing_fixture();
    let now = Instant::now();
    typing_pulse(&mut s, 1, 11, 1, &Permit::new(), now);
    assert_eq!(dispatch_typing(&mut s, now).len(), 1);
    s.command(Command::Typing(C::Stop {
        generation: 1,
        chat_id: 11,
        lease: 1,
    }));
    assert_eq!(dispatch_typing(&mut s, now).len(), 1);
    let held = Permit::new();
    typing_pulse(&mut s, 1, 11, 2, &held, now + Duration::from_secs(1));
    assert!(
        typing_requests(&s).is_empty(),
        "fresh lease cannot bypass native rate limiting"
    );
    s.command(Command::Typing(C::Stop {
        generation: 1,
        chat_id: 11,
        lease: 2,
    }));
    assert!(
        typing_requests(&s).is_empty(),
        "unsent reservation needs no remote cancel"
    );
    assert!(!held.is_allowed());
    typing_pulse(&mut s, 1, 11, 2, &held, now + Duration::from_secs(5));
    assert!(
        typing_requests(&s).is_empty(),
        "cancelled reservation cannot start later"
    );
    typing_pulse(
        &mut s,
        1,
        11,
        3,
        &Permit::new(),
        now + Duration::from_secs(5),
    );
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(5)).len(),
        1
    );
    s.command(Command::SignOut);
    let last = &s.requests[s.requests.len() - 2..];
    assert_eq!(last[0]["@type"], "sendChatAction");
    assert!(last[0]["action"].is_null());
    assert_eq!(last[1]["@type"], "logOut");
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(5)).len(),
        1
    );
    typing_pulse(
        &mut s,
        1,
        11,
        4,
        &Permit::new(),
        now + Duration::from_secs(12),
    );
    assert!(typing_requests(&s).is_empty());
}
#[test]
fn never_dispatched_typing_and_revoked_ui_permit_are_removed_without_cancel() {
    use crate::{settings::SettingsCommand as S, typing::Permit};
    use std::time::{Duration, Instant};
    let mut s = typing_fixture();
    let now = Instant::now();
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 1, &p, now);
    assert_eq!(typing_requests(&s).len(), 1);
    s.command(Command::Settings(S::Browse { generation: 1 }));
    assert!(!p.is_allowed());
    assert!(
        dispatch_typing(&mut s, now).is_empty(),
        "Settings entered before dispatch; neither start nor null cancel"
    );
    s.command(Command::Settings(S::Dismiss { generation: 1 }));
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 2, &p, now + Duration::from_secs(5));
    // Simulate UI blur with a saturated command mailbox: only the
    // out-of-band revocation made it across, not Stop.
    p.revoke();
    assert!(dispatch_typing(&mut s, now + Duration::from_secs(5)).is_empty());
    assert!(
        typing_requests(&s).is_empty(),
        "never sent means no native cancel"
    );
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 3, &p, now + Duration::from_secs(10));
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(10)).len(),
        1
    );
    typing_pulse(&mut s, 1, 11, 3, &p, now + Duration::from_secs(14));
    assert_eq!(typing_requests(&s).len(), 1);
    s.command(Command::Settings(S::Browse { generation: 2 }));
    let stop = dispatch_typing(&mut s, now + Duration::from_secs(14));
    assert_eq!(
        stop.len(),
        1,
        "queued refresh removed; only dispatched lease cancelled"
    );
    assert!(stop[0]["action"].is_null());
    assert!(!p.is_allowed());
}
#[test]
fn disconnected_or_reauthorized_scope_discards_queued_native_actions() {
    use crate::typing::{Command as C, Permit};
    use std::time::{Duration, Instant};
    let mut s = typing_fixture();
    let now = Instant::now();
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 1, &p, now);
    assert_eq!(dispatch_typing(&mut s, now).len(), 1);
    s.command(Command::Typing(C::Stop {
        generation: 1,
        chat_id: 11,
        lease: 1,
    }));
    assert!(typing_requests(&s)[0]["action"].is_null());
    let epoch = s.typing_connection_epoch();
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateWaitingForNetwork"}}));
    assert!(
        typing_requests(&s).is_empty(),
        "do not replay queued cancellation on reconnect"
    );
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.typing_pulse(1, 11, 2, epoch, Permit::new(), now + Duration::from_secs(5));
    assert!(typing_requests(&s).is_empty());
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 3, &p, now + Duration::from_secs(5));
    assert_eq!(typing_requests(&s).len(), 1);
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitPhoneNumber"}}));
    assert!(!p.is_allowed());
    assert!(dispatch_typing(&mut s, now + Duration::from_secs(5)).is_empty());
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    authorize(&mut s, "authorizationStateReady");
    assert!(
        typing_requests(&s).is_empty(),
        "reauthorization does not replay draft activity"
    );
    s.command(Command::OpenChat(11));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    typing_pulse(
        &mut s,
        1,
        11,
        4,
        &Permit::new(),
        now + Duration::from_secs(10),
    );
    assert_eq!(
        dispatch_typing(&mut s, now + Duration::from_secs(10)).len(),
        1,
        "normal typing resumes after a verified session and fresh deliberate edit, with no setting"
    );
}
#[test]
fn rights_revoke_then_restore_before_dispatch_still_cancels_exact_unsent_lease() {
    use crate::typing::Permit;
    use std::time::Instant;
    let mut s = typing_fixture();
    let now = Instant::now();
    let p = Permit::new();
    typing_pulse(&mut s, 1, 11, 1, &p, now);
    assert_eq!(typing_requests(&s).len(), 1);
    s.consume(
        json!({"@type":"updateChatBlockList","chat_id":11,"block_list":{"@type":"blockListMain"}}),
    );
    s.consume(json!({"@type":"updateChatBlockList","chat_id":11,"block_list":null}));
    assert!(!p.is_allowed());
    assert!(dispatch_typing(&mut s, now).is_empty());
}
#[test]
fn typing_identity_change_revokes_lease_and_prevents_cancelling_as_different_account() {
    use crate::typing::{Event as E, Permit};
    use std::time::{Duration, Instant};
    let mut state = typing_fixture();
    let now = Instant::now();
    let p = Permit::new();
    typing_pulse(&mut state, 1, 11, 1, &p, now);
    assert_eq!(dispatch_typing(&mut state, now).len(), 1);
    state.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}}));
    assert!(!p.is_allowed());
    assert!(
        typing_requests(&state).is_empty(),
        "old account's cancellation must not use new identity"
    );
    assert!(
        state
            .events
            .iter()
            .any(|e| matches!(e, Event::Typing(E::Reset)))
    );
    typing_pulse(
        &mut state,
        1,
        11,
        2,
        &Permit::new(),
        now + Duration::from_secs(5),
    );
    assert!(
        dispatch_typing(&mut state, now + Duration::from_secs(5)).is_empty(),
        "a changed identity requires a fresh authorized native session, never a stale lease"
    );
}

#[path = "thread_tests.rs"]
mod thread_tests;

#[path = "voice_tests.rs"]
mod voice_tests;

#[path = "contact_management_tests.rs"]
mod contact_management_tests;
#[path = "context_block_tests.rs"]
mod context_block_tests;
#[path = "self_profile_tests.rs"]
mod self_profile_tests;
#[path = "storage_statistics_tests.rs"]
mod storage_statistics_tests;
#[path = "text_delivery_tests.rs"]
mod text_delivery_tests;
#[path = "video_send_tests.rs"]
mod video_send_tests;

#[test]
fn reviewed_person_actions_revoke_typing_before_native_dispatch_and_hold_new_leases() {
    use crate::{
        blocked::BlockUserCommand as BC,
        contact::{ManageCommand as MC, ManageSource},
        typing::Permit,
    };
    use std::time::{Duration, Instant};
    for block in [false, true] {
        for dispatched in [false, true] {
            let mut s = typing_fixture();
            s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":11,
                "first_name":"Fixture","last_name":"Sender","have_access":true,"is_support":false,
                "is_contact":false,"type":{"@type":"userTypeRegular"},"usernames":null}}));
            s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":11,
                "title":"Fixture Sender","type":{"@type":"chatTypePrivate","user_id":11},
                "block_list":null,"has_protected_content":false,"permissions":{"can_send_basic_messages":true}}}));
            assert_eq!(s.access.add_contact_candidate(11), Some(11));
            assert_eq!(s.access.block_user_candidate(11), Some(11));
            let now = Instant::now();
            let p = Permit::new();
            typing_pulse(&mut s, 1, 11, 1, &p, now);
            assert_eq!(typing_requests(&s).len(), 1);
            if dispatched {
                let first = dispatch_typing(&mut s, now);
                assert_eq!(first.len(), 1);
                assert!(positive_typing(&first[0]));
            }
            if block {
                s.command(Command::BlockUser(BC::Review {
                    chat_id: 11,
                    generation: 1,
                }));
                assert!(s.context_block_busy());
            } else {
                s.command(Command::ManageContact(MC::Review {
                    generation: 1,
                    source: ManageSource::PrivateChat { chat_id: 11 },
                }));
                assert!(s.contact_management_busy());
            }
            assert!(!p.is_allowed());
            let stop = dispatch_typing(&mut s, now);
            assert_eq!(stop.len(), usize::from(dispatched));
            assert!(stop.iter().all(|r| r["action"].is_null()));
            let new = Permit::new();
            typing_pulse(&mut s, 1, 11, 2, &new, now + Duration::from_secs(5));
            assert!(!new.is_allowed());
            assert!(dispatch_typing(&mut s, now + Duration::from_secs(5)).is_empty());
        }
    }
}

#[cfg(unix)]
#[path = "album_send_tests.rs"]
mod album_send_tests;
#[path = "global_search_tests.rs"]
mod global_search_tests;
#[path = "sticker_send_tests.rs"]
mod sticker_send_tests;

#[path = "member_state_tests.rs"]
mod member_state_tests;

#[path = "group_info_tests.rs"]
mod group_info_tests;

#[path = "read_receipt_tests.rs"]
mod read_receipt_tests;

#[cfg(unix)]
#[path = "content_open_tests.rs"]
mod content_open_tests;
#[path = "sponsored_tests.rs"]
mod sponsored_tests;

#[path = "message_read_date_tests.rs"]
mod message_read_date_tests;

#[test]
fn profile_switch_refuses_native_owners_and_only_ready_idle_session() {
    let mut s = state();
    assert!(!s.profile_switch_ready());
    authorize(&mut s, "authorizationStateReady");
    // Fixture of a settled authenticated worker. No real account or network.
    s.pending.clear();
    s.requests.clear();
    assert!(s.profile_switch_ready());
    s.request(Request::Send(11), json!({"@type":"sendMessage"}));
    assert!(!s.profile_switch_ready());
    s.requests.clear();
    assert!(!s.profile_switch_ready(), "physical request still pending");
    assert!(!s.approve_profile_switch(1));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::ProfileSwitchRejected { generation: 1, .. }))
    );

    s.pending.clear();
    s.sends.insert((11, 42), ());
    assert!(!s.profile_switch_ready(), "native pending message owner");
    s.sends.clear();
    assert!(s.profile_switch_ready());
    assert!(
        !s.approve_profile_switch(1),
        "stale rejected intent cannot close later"
    );
    assert!(!s.approve_profile_switch(0));
    assert!(s.approve_profile_switch(2), "fresh idle reviewed close");

    s.auth = AuthStage::SigningOut;
    assert!(!s.profile_switch_ready());
}

#[path = "read_date_privacy_tests.rs"]
mod read_date_privacy_tests;
#[path = "received_album_tests.rs"]
mod received_album_tests;
#[path = "text_edit_tests.rs"]
mod text_edit_tests;

#[path = "bot_keyboard_tests.rs"]
mod bot_keyboard_tests;

#[cfg(unix)]
#[path = "cache_removal_tests.rs"]
mod cache_removal_tests;
#[path = "peer_ads_tests.rs"]
mod peer_ads_tests;
#[path = "quote_tests.rs"]
mod quote_tests;

#[path = "contact_card_tests.rs"]
mod contact_card_tests;

#[path = "location_tests.rs"]
mod location_tests;

#[path = "message_search_filter_tests.rs"]
mod message_search_filter_tests;

#[path = "date_jump_tests.rs"]
mod date_jump_tests;
#[path = "folder_creation_tests.rs"]
mod folder_creation_tests;

#[path = "group_creation_tests.rs"]
mod group_creation_tests;

#[path = "member_add_tests.rs"]
mod member_add_tests;

#[path = "profile_photo_tests.rs"]
mod profile_photo_tests;

#[path = "chat_notification_tests.rs"]
mod chat_notification_tests;

#[path = "cloud_draft_tests.rs"]
mod cloud_draft_tests;
