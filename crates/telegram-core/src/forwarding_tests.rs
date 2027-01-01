use super::*;
use crate::ForwardTargetOrigin;

fn ordinary_chat(id: i64, title: &str, user: Option<i64>, where_list: ChatList) -> Value {
    let typ = if let Some(u) = user {
        json!({"@type":"chatTypePrivate","user_id":u})
    } else {
        json!({"@type":"chatTypeBasicGroup","basic_group_id":id})
    };
    json!({"@type":"chat","id":id,"title":title,"type":typ,"has_protected_content":false,"block_list":null,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true},
        "positions":[{"@type":"chatPosition","list":where_list.wire(),"order":"1000","is_pinned":false,"source":null}]})
}
fn source() -> Value {
    let mut m = raw(10, 99, "forward this");
    m["content"]["text"]["entities"] =
        json!([{"@type":"textEntity","offset":0,"length":7,"type":{"@type":"textEntityTypeBold"}}]);
    m["topic_id"] = json!(null);
    m["edit_date"] = json!(0);
    m["self_destruct_type"] = json!(null);
    m
}
fn allowed() -> Value {
    json!({"@type":"messageProperties","can_be_forwarded":true,
        "has_protected_content_by_current_user":false,"has_protected_content_by_other_user":false})
}
fn setup() -> State {
    let mut s = ready();
    s.consume(
        json!({"@type":"updateNewChat","chat":ordinary_chat(10,"Source",Some(91),ChatList::Main)}),
    );
    s.consume(
        json!({"@type":"updateNewChat","chat":ordinary_chat(20,"Group",None,ChatList::Main)}),
    );
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":20,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}}));
    s.command(Command::OpenChat(10));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    history(&mut s, vec![source()]);
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(&mut s, "getMessageProperties", allowed());
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_forward: true,
            ..
        })
    ));
    s
}
fn begin(s: &mut State) -> u64 {
    s.command(Command::BeginForward {
        chat_id: 10,
        message_id: 99,
    });
    reply(s, "getMessage", source());
    reply(s, "getMessageProperties", allowed());
    match s.events.back() {
        Some(Event::ForwardReady {
            token,
            source_chat_id: 10,
            message_id: 99,
        }) => *token,
        e => panic!("missing ForwardReady: {}", e.is_some()),
    }
}
fn choose_group(s: &mut State, token: u64) {
    s.command(Command::ChooseForwardTarget {
        token,
        target_chat_id: 20,
        origin: ForwardTargetOrigin::Listed(ChatList::Main),
    });
    reply(
        s,
        "getChat",
        ordinary_chat(20, "Group", None, ChatList::Main),
    );
    assert!(
        matches!(s.events.back(),Some(Event::ForwardTargetReady{token:t,target_chat,..})if *t==token && target_chat.id==20)
    );
}
fn confirmation(s: &mut State, token: u64) {
    s.command(Command::ConfirmForward {
        token,
        target_chat_id: 20,
    });
    reply(s, "getMessage", source());
    reply(s, "getMessageProperties", allowed());
    reply(
        s,
        "getChat",
        ordinary_chat(20, "Group", None, ChatList::Main),
    );
}
fn outgoing(chat: i64, id: i64, pending: bool) -> Value {
    let mut m = raw(chat, id, "forward this");
    m["is_outgoing"] = json!(true);
    if pending {
        m["sending_state"] = json!({"@type":"messageSendingStatePending","sending_id":0});
    }
    m
}
fn count_forward(s: &State) -> usize {
    s.requests
        .iter()
        .filter(|r| r["@type"] == "forwardMessages")
        .count()
}
fn success(s: &State, token: u64) -> bool {
    s.events.iter().any(|e|matches!(e,Event::ForwardResult{token:t,source_chat_id:10,message_id:99,target_chat_id:Some(20),result:Ok(())}if *t==token))
}
#[test]
fn native_forward_requires_two_deliberate_steps_and_exact_terminal_delivery() {
    let mut s = setup();
    let t = begin(&mut s);
    assert_eq!(count_forward(&s), 0);
    choose_group(&mut s, t);
    assert_eq!(count_forward(&s), 0);
    confirmation(&mut s, t);
    assert_eq!(count_forward(&s), 1);
    let wire = s
        .requests
        .iter()
        .find(|r| r["@type"] == "forwardMessages")
        .unwrap();
    assert_eq!(wire["chat_id"], 20);
    assert_eq!(wire["from_chat_id"], 10);
    assert_eq!(wire["message_ids"], json!([99]));
    assert!(wire["topic_id"].is_null());
    assert_eq!(wire["send_copy"], false);
    assert_eq!(wire["remove_caption"], false);
    assert_eq!(wire["options"]["paid_message_star_count"], 0);
    assert_eq!(wire["options"]["allow_paid_broadcast"], false);
    assert_eq!(wire["options"]["only_preview"], false);
    assert!(wire["options"]["scheduling_state"].is_null());
    assert_eq!(s.view.chat, 10);
    let dispatched = dispatch(&mut s, "forwardMessages");
    s.command(Command::CancelForward { token: t }); // wire already sent; cannot retract
    wire_reply(
        &mut s,
        &dispatched,
        json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
    );
    assert!(!success(&s, t));
    for (chat, old) in [(10, 501), (20, 502)] {
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":outgoing(chat,900,false)}));
        assert!(!success(&s, t));
    }
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,901,false)}));
    assert!(success(&s, t));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Sent { chat_id: 20 }))
    );
}
#[test]
fn server_refusal_or_missing_protection_property_never_offers_forward() {
    for props in [
        json!({"@type":"messageProperties","can_be_forwarded":false}),
        json!({"@type":"messageProperties","can_be_forwarded":true}),
        json!({"@type":"messageProperties","can_be_forwarded":true,"has_protected_content_by_current_user":true,"has_protected_content_by_other_user":false}),
    ] {
        let mut s = setup();
        s.events.clear();
        s.command(Command::BeginForward {
            chat_id: 10,
            message_id: 99,
        });
        reply(&mut s, "getMessage", source());
        reply(&mut s, "getMessageProperties", props);
        assert!(matches!(
            s.events.back(),
            Some(Event::ForwardResult {
                target_chat_id: None,
                result: Err(_),
                ..
            })
        ));
        assert_eq!(count_forward(&s), 0);
        assert!(
            !s.events
                .iter()
                .any(|e| matches!(e, Event::ForwardReady { .. }))
        );
    }
}
#[test]
fn changed_formatted_source_is_rejected_even_if_displayed_text_is_unchanged() {
    let mut s = setup();
    let t = begin(&mut s);
    choose_group(&mut s, t);
    s.command(Command::ConfirmForward {
        token: t,
        target_chat_id: 20,
    });
    let mut edited = source();
    edited["content"]["text"]["entities"] = json!([]);
    reply(&mut s, "getMessage", edited);
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,target_chat_id:Some(20),result:Err(_),..})if *token==t)
    );
    assert_eq!(count_forward(&s), 0);
}
#[test]
fn stale_source_switch_and_cancel_invalidate_old_requests() {
    let mut s = setup();
    let t = begin(&mut s);
    s.command(Command::ChooseForwardTarget {
        token: t,
        target_chat_id: 20,
        origin: ForwardTargetOrigin::Listed(ChatList::Main),
    });
    s.command(Command::CancelForward { token: t });
    reply(
        &mut s,
        "getChat",
        ordinary_chat(20, "Group", None, ChatList::Main),
    );
    s.command(Command::ConfirmForward {
        token: t,
        target_chat_id: 20,
    });
    assert_eq!(count_forward(&s), 0);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::ForwardTargetReady{token,..}if *token==t))
    );
    let t2 = begin(&mut s);
    choose_group(&mut s, t2);
    s.command(Command::OpenChat(20));
    s.command(Command::ConfirmForward {
        token: t2,
        target_chat_id: 20,
    });
    assert_eq!(count_forward(&s), 0);
}
#[test]
fn destination_must_belong_to_current_list_or_published_search_generation() {
    let mut s = setup();
    let t = begin(&mut s);
    s.command(Command::ChooseForwardTarget {
        token: t,
        target_chat_id: 20,
        origin: ForwardTargetOrigin::Listed(ChatList::Archive),
    });
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
    );
    let t = begin(&mut s);
    s.command(Command::SearchChats {
        generation: 1,
        query: "group".into(),
    });
    s.command(Command::ChooseForwardTarget {
        token: t,
        target_chat_id: 20,
        origin: ForwardTargetOrigin::Search { generation: 1 },
    });
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
    );
    reply(
        &mut s,
        "searchChatsOnServer",
        json!({"@type":"chats","chat_ids":[20]}),
    );
    reply(
        &mut s,
        "searchPublicChats",
        json!({"@type":"chats","chat_ids":[]}),
    );
    let t = begin(&mut s);
    s.command(Command::ChooseForwardTarget {
        token: t,
        target_chat_id: 20,
        origin: ForwardTargetOrigin::Search { generation: 1 },
    });
    reply(
        &mut s,
        "getChat",
        ordinary_chat(20, "Group", None, ChatList::Main),
    );
    assert!(matches!(s.events.back(),Some(Event::ForwardTargetReady{token,..})if *token==t));
    s.command(Command::ClearSearch);
    s.command(Command::ConfirmForward {
        token: t,
        target_chat_id: 20,
    });
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
    );
    assert_eq!(count_forward(&s), 0);
}
#[test]
fn private_destination_is_freshly_rechecked_and_never_pays() {
    let mut s = setup();
    s.consume(json!({"@type":"updateNewChat","chat":ordinary_chat(30,"Private",Some(300),ChatList::Main)}));
    let t = begin(&mut s);
    s.command(Command::ChooseForwardTarget {
        token: t,
        target_chat_id: 30,
        origin: ForwardTargetOrigin::Listed(ChatList::Main),
    });
    reply(
        &mut s,
        "getChat",
        ordinary_chat(30, "Private", Some(300), ChatList::Main),
    );
    let q = s
        .requests
        .iter()
        .find(|q| q["@type"] == "canSendMessageToUser")
        .unwrap();
    assert_eq!(q["user_id"], 300);
    assert_eq!(q["only_local"], false);
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::ForwardTargetReady{target_chat,..})if target_chat.id==30)
    );
    s.command(Command::ConfirmForward {
        token: t,
        target_chat_id: 30,
    });
    reply(&mut s, "getMessage", source());
    reply(&mut s, "getMessageProperties", allowed());
    reply(
        &mut s,
        "getChat",
        ordinary_chat(30, "Private", Some(300), ChatList::Main),
    );
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultUserHasPaidMessages","paid_message_star_count":5}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,target_chat_id:Some(30),result:Err(_),..})if *token==t)
    );
    assert_eq!(count_forward(&s), 0);
}
#[test]
fn forum_paid_and_secret_destination_fail_closed_even_before_wire() {
    let mut s = setup();
    for (forum, paid) in [(true, 0), (false, 5)] {
        let mut chat = ordinary_chat(40, "Unsupported", None, ChatList::Main);
        chat["type"] = json!({"@type":"chatTypeSupergroup","supergroup_id":4});
        s.consume(json!({"@type":"updateNewChat","chat":chat}));
        s.consume(json!({"@type":"updateSupergroup","supergroup":{"@type":"supergroup","id":4,"is_forum":forum,
            "is_direct_messages_group":false,"paid_message_star_count":paid,"status":{"@type":"chatMemberStatusCreator","is_member":true}}}));
        let t = begin(&mut s);
        s.command(Command::ChooseForwardTarget {
            token: t,
            target_chat_id: 40,
            origin: ForwardTargetOrigin::Listed(ChatList::Main),
        });
        assert!(
            matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
        );
    }
    let mut secret = ordinary_chat(41, "Secret", None, ChatList::Main);
    secret["type"] = json!({"@type":"chatTypeSecret","secret_chat_id":9,"user_id":91});
    s.consume(json!({"@type":"updateNewChat","chat":secret}));
    let t = begin(&mut s);
    s.command(Command::ChooseForwardTarget {
        token: t,
        target_chat_id: 41,
        origin: ForwardTargetOrigin::Listed(ChatList::Main),
    });
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
    );
    assert_eq!(count_forward(&s), 0);
}
#[test]
fn destination_permission_change_during_confirmation_and_protected_source_update_abort() {
    let mut s = setup();
    let t = begin(&mut s);
    choose_group(&mut s, t);
    s.command(Command::ConfirmForward {
        token: t,
        target_chat_id: 20,
    });
    reply(&mut s, "getMessage", source());
    reply(&mut s, "getMessageProperties", allowed());
    s.consume(json!({"@type":"updateChatPermissions","chat_id":20,"permissions":{"@type":"chatPermissions","can_send_basic_messages":false}}));
    reply(
        &mut s,
        "getChat",
        ordinary_chat(20, "Group", None, ChatList::Main),
    );
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
    );
    assert_eq!(count_forward(&s), 0);
    let t2 = begin(&mut s);
    s.consume(
        json!({"@type":"updateChatHasProtectedContent","chat_id":10,"has_protected_content":true}),
    );
    s.command(Command::ChooseForwardTarget {
        token: t2,
        target_chat_id: 20,
        origin: ForwardTargetOrigin::Listed(ChatList::Main),
    });
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t2)
    );
}
#[test]
fn early_terminal_forward_is_correlated_only_after_exact_response() {
    let mut s = setup();
    let t = begin(&mut s);
    choose_group(&mut s, t);
    confirmation(&mut s, t);
    let dispatched = dispatch(&mut s, "forwardMessages");
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,901,false)}));
    assert!(!success(&s, t));
    wire_reply(
        &mut s,
        &dispatched,
        json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
    );
    assert!(success(&s, t));
}
#[test]
fn malformed_forward_response_is_not_a_success_and_does_not_retry() {
    let mut s = setup();
    let t = begin(&mut s);
    choose_group(&mut s, t);
    confirmation(&mut s, t);
    reply(
        &mut s,
        "forwardMessages",
        json!({"@type":"messages","messages":[outgoing(30,501,true)]}),
    );
    assert!(!success(&s, t));
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,result:Err(_),..})if *token==t)
    );
    assert_eq!(count_forward(&s), 0);
    assert!(s.forward_busy(20));
}
#[test]
fn wrong_destination_confirmation_and_unselected_source_do_not_send() {
    let mut s = setup();
    s.view.selection = None;
    s.command(Command::BeginForward {
        chat_id: 10,
        message_id: 99,
    });
    assert!(matches!(
        s.events.back(),
        Some(Event::ForwardResult {
            target_chat_id: None,
            result: Err(_),
            ..
        })
    ));
    assert!(!s.requests.iter().any(|r| r["@type"] == "getMessage"));
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(&mut s, "getMessageProperties", allowed());
    let token = begin(&mut s);
    choose_group(&mut s, token);
    s.command(Command::ConfirmForward {
        token,
        target_chat_id: 21,
    });
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token:t,target_chat_id:Some(21),result:Err(_),..})if *t==token)
    );
    assert_eq!(count_forward(&s), 0);
}
#[test]
fn exact_failed_terminal_reports_failure_and_releases_destination() {
    let mut s = setup();
    let t = begin(&mut s);
    choose_group(&mut s, t);
    confirmation(&mut s, t);
    reply(
        &mut s,
        "forwardMessages",
        json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
    );
    assert!(s.forward_busy(20));
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":502,"message":outgoing(20,900,false),"error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    assert!(s.forward_busy(20));
    s.consume(json!({"@type":"updateMessageSendFailed","old_message_id":501,"message":outgoing(20,901,false),"error":{"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}}));
    assert!(!s.forward_busy(20));
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token,target_chat_id:Some(20),result:Err(_),..})if *token==t)
    );
    assert!(!success(&s, t));
}

#[cfg(unix)]
struct IntegrationTemp(std::path::PathBuf);
#[cfg(unix)]
impl IntegrationTemp {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        let path = std::env::temp_dir().join(format!(
            "sedge-forward-merge-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
    fn selection(&self) -> crate::media::SelectedAttachment {
        let path = self.0.join("selected.pdf");
        if !path.exists() {
            std::fs::write(&path, b"abc").unwrap();
        }
        crate::media::SelectedAttachment::new(&path, crate::media::SendAttachmentKind::Document)
            .unwrap()
    }
}
#[cfg(unix)]
impl Drop for IntegrationTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn enable_documents(s: &mut State) {
    s.consume(json!({"@type":"updateChatPermissions","chat_id":20,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_documents":true}}));
}
fn open_destination(s: &mut State) {
    s.command(Command::OpenChat(20));
    history(s, vec![]);
}
fn reopen_source(s: &mut State) {
    s.command(Command::OpenChat(10));
    reply(
        s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    history(s, vec![source()]);
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(s, "getMessageProperties", allowed());
}
fn native_send_count(s: &State) -> usize {
    s.requests
        .iter()
        .filter(|r| r["@type"] == "sendMessage")
        .count()
}
#[cfg(unix)]
fn staged_path(s: &State) -> std::path::PathBuf {
    s.requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap()["input_message_content"]["document"]["document"]["path"]
        .as_str()
        .unwrap()
        .into()
}
#[cfg(unix)]
#[test]
fn outstanding_staged_document_blocks_same_target_forward_until_actual_terminal() {
    let d = IntegrationTemp::new();
    let mut s = setup();
    s.options.data_dir = d.0.clone();
    enable_documents(&mut s);
    open_destination(&mut s);
    s.command(Command::SendDocument {
        chat_id: 20,
        attachment: d.selection(),
        caption: "file".into(),
    });
    let staged = staged_path(&s);
    assert!(staged.exists());
    assert_eq!(native_send_count(&s), 1);
    reopen_source(&mut s);
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    assert_eq!(count_forward(&s), 0);
    assert!(
        matches!(s.events.back(),Some(Event::ForwardResult{token:t,target_chat_id:Some(20),result:Err(_),..})if *t==token)
    );
    assert!(staged.exists());
    reply(
        &mut s,
        "sendMessage",
        json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}),
    );
    assert!(!staged.exists());
    assert!(!s.send_busy(20));
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    assert_eq!(count_forward(&s), 1);
}
#[cfg(unix)]
#[test]
fn outstanding_forward_blocks_text_and_document_and_early_result_routes_only_to_forward() {
    let d = IntegrationTemp::new();
    let mut s = setup();
    s.options.data_dir = d.0.clone();
    enable_documents(&mut s);
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    assert!(s.send_busy(20));
    let dispatched = dispatch(&mut s, "forwardMessages");
    open_destination(&mut s);
    s.command(Command::SendDocument {
        chat_id: 20,
        attachment: d.selection(),
        caption: "file".into(),
    });
    s.command(Command::SendText {
        chat_id: 20,
        text: "other".into(),
    });
    assert_eq!(native_send_count(&s), 0);
    assert!(!std::fs::read_dir(&d.0).unwrap().any(|x| {
        x.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".upload-")
    }));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,901,false)}));
    assert!(!success(&s, token));
    wire_reply(
        &mut s,
        &dispatched,
        json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
    );
    assert!(success(&s, token));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Sent { chat_id: 20 }))
    );
    assert!(!s.send_busy(20));
    s.command(Command::SendDocument {
        chat_id: 20,
        attachment: d.selection(),
        caption: "file".into(),
    });
    assert_eq!(native_send_count(&s), 1);
}
#[test]
fn one_protection_update_blocks_both_forward_and_owned_media_download() {
    let mut s = setup();
    let file = json!({"@type":"file","id":13,"size":3,"expected_size":3,
        "local":{"@type":"localFile","path":"","can_be_downloaded":true,"is_downloading_active":false,"is_downloading_completed":false},
        "remote":{"@type":"remoteFile","id":"opaque","is_uploading_active":false,"is_uploading_completed":true}});
    s.consume(json!({"@type":"updateNewMessage","message":{"@type":"message","id":98,"chat_id":10,"date":123,"can_be_saved":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
        "content":{"@type":"messageDocument","document":{"@type":"document","file_name":"file.pdf","document":file}}}}));
    s.command(Command::DownloadMedia {
        chat_id: 10,
        message_id: 98,
        file_id: 13,
        generation: 1,
    });
    assert!(s.requests.iter().any(|q| q["@type"] == "downloadFile"));
    let _dispatched = dispatch(&mut s, "downloadFile");
    let token = begin(&mut s);
    s.consume(
        json!({"@type":"updateChatHasProtectedContent","chat_id":10,"has_protected_content":true}),
    );
    assert!(
        s.requests
            .iter()
            .any(|q| q["@type"] == "cancelDownloadFile" && q["file_id"] == 13)
    );
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::ForwardResult{token:t,result:Err(_),..}if *t==token))
    );
    assert!(!s.view.rows[&98].media.as_ref().unwrap().can_save());
    assert!(!s.access.permits_media_download(10));
    assert!(!s.access.forward_source_allowed(10));
}
#[test]
fn sign_out_invalidates_prewire_confirmation_even_before_auth_update() {
    let mut s = setup();
    let token = begin(&mut s);
    choose_group(&mut s, token);
    s.command(Command::ConfirmForward {
        token,
        target_chat_id: 20,
    });
    s.command(Command::SignOut);
    assert_eq!(s.auth, AuthStage::Ready);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::ForwardResult{token:t,result:Err(_),..}if *t==token))
    );
    reply(&mut s, "getMessage", source());
    s.command(Command::ConfirmForward {
        token,
        target_chat_id: 20,
    });
    assert_eq!(count_forward(&s), 0);
    assert!(
        !s.requests
            .iter()
            .any(|q| q["@type"] == "getMessageProperties")
    );
    reply(&mut s, "logOut", json!({"@type":"ok"}));
    authorize(&mut s, "authorizationStateLoggingOut");
    s.finished_close();
    assert_eq!(s.auth, AuthStage::Closed);
    assert!(
        s.chats.is_empty()
            && s.view.rows.is_empty()
            && s.pending.is_empty()
            && s.requests.is_empty()
    );
    assert!(matches!(
        s.events.back(),
        Some(Event::Auth(AuthStage::Closed))
    ));
}
#[cfg(unix)]
#[test]
fn session_close_settles_unknown_delivery_and_drops_staging_only_when_native_closed() {
    let d = IntegrationTemp::new();
    let mut s = setup();
    s.options.data_dir = d.0.clone();
    enable_documents(&mut s);
    open_destination(&mut s);
    s.command(Command::SendDocument {
        chat_id: 20,
        attachment: d.selection(),
        caption: "file".into(),
    });
    let staged = staged_path(&s);
    assert!(staged.exists());
    s.command(Command::SignOut);
    assert!(staged.exists());
    reply(&mut s, "logOut", json!({"@type":"ok"}));
    authorize(&mut s, "authorizationStateLoggingOut");
    assert!(staged.exists());
    s.finished_close();
    assert!(!staged.exists());
    assert!(s.events.iter().any(
        |e| matches!(e,Event::SendFailed{chat_id:20,reason}if reason.contains("session closed"))
    ));
    assert!(!s.send_busy(20));
    let mut s = setup();
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    let _dispatched = dispatch(&mut s, "forwardMessages");
    s.command(Command::SignOut);
    reply(&mut s, "logOut", json!({"@type":"ok"}));
    authorize(&mut s, "authorizationStateLoggingOut");
    s.finished_close();
    assert!(s.events.iter().any(|e|matches!(e,Event::ForwardResult{token:t,result:Err(reason),..}if *t==token&&reason.contains("session closed"))));
    assert!(!success(&s, token));
    assert!(!s.send_busy(20));
}

// A forward must use the original native source/version, never its redacted
// UI projection or a reconstructed (potentially unspoilered) body.
fn spoiler_source() -> Value {
    let mut m = source();
    m["content"]["text"]["entities"] = json!([
        {"@type":"textEntity","offset":0,"length":7,"type":{"@type":"textEntityTypeSpoiler"}},
        {"@type":"textEntity","offset":8,"length":4,"type":{"@type":"textEntityTypeTextUrl","url":"https://example.invalid/fixture-a"}}
    ]);
    m
}
fn prepare_spoiler(s: &mut State) -> u64 {
    let source = spoiler_source();
    s.consume(json!({"@type":"updateMessageContent","chat_id":10,"message_id":99,"new_content":source["content"]}));
    assert_eq!(s.view.rows[&99].text, "forward this");
    assert_eq!(s.view.rows[&99].preview_text(), "[Spoiler] this");
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(s, "getMessageProperties", allowed());
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_forward: true,
            ..
        })
    ));
    s.command(Command::BeginForward {
        chat_id: 10,
        message_id: 99,
    });
    reply(s, "getMessage", source);
    reply(s, "getMessageProperties", allowed());
    match s.events.back() {
        Some(Event::ForwardReady { token, .. }) => *token,
        _ => panic!("valid rich source should be available"),
    }
}
#[test]
fn spoiler_forward_uses_native_original_and_checks_raw_entity_version() {
    let mut s = setup();
    let token = prepare_spoiler(&mut s);
    choose_group(&mut s, token);
    s.command(Command::ConfirmForward {
        token,
        target_chat_id: 20,
    });
    reply(&mut s, "getMessage", spoiler_source());
    reply(&mut s, "getMessageProperties", allowed());
    reply(
        &mut s,
        "getChat",
        ordinary_chat(20, "Group", None, ChatList::Main),
    );
    let wire = s
        .requests
        .iter()
        .find(|r| kind(r) == "forwardMessages")
        .unwrap();
    assert_eq!(wire["from_chat_id"], 10);
    assert_eq!(wire["message_ids"], json!([99]));
    assert_eq!(wire["send_copy"], false);
    assert!(wire.get("input_message_content").is_none());
    assert!(!wire.to_string().contains("[Spoiler]"));

    let mut s = setup();
    let token = prepare_spoiler(&mut s);
    choose_group(&mut s, token);
    s.command(Command::ConfirmForward {
        token,
        target_chat_id: 20,
    });
    // UI link treatment and raw visible text are identical. The raw native
    // URL target changed, so SourceVersion must still reject the confirmation.
    let mut changed = spoiler_source();
    changed["content"]["text"]["entities"][1]["type"]["url"] =
        json!("https://example.invalid/fixture-b");
    reply(&mut s, "getMessage", changed);
    assert_eq!(count_forward(&s), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::ForwardResult { result: Err(_), .. })
    ));
}

#[test]
fn style_only_change_before_initial_source_check_and_invalid_source_fail_closed() {
    let mut s = setup();
    s.command(Command::BeginForward {
        chat_id: 10,
        message_id: 99,
    });
    reply(&mut s, "getMessage", spoiler_source());
    assert_eq!(count_forward(&s), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::ForwardResult { result: Err(_), .. })
    ));

    let mut s = setup();
    let mut bad = spoiler_source();
    bad["content"]["text"]["entities"][0]["length"] = json!(99);
    s.consume(json!({"@type":"updateMessageContent","chat_id":10,"message_id":99,"new_content":bad["content"]}));
    assert_eq!(
        s.view.rows[&99].preview_text(),
        "Formatted text unavailable"
    );
    s.command(Command::SelectMessage {
        chat_id: 10,
        message_id: 99,
    });
    reply(&mut s, "getMessageProperties", allowed());
    assert!(matches!(
        s.events.back(),
        Some(Event::MessageActions {
            can_forward: false,
            ..
        })
    ));
    s.command(Command::BeginForward {
        chat_id: 10,
        message_id: 99,
    });
    assert!(!s.requests.iter().any(|r| kind(r) == "getMessage"));
}

#[cfg(unix)]
#[test]
fn outstanding_poll_creation_and_forwarding_share_exact_destination_reservation() {
    use crate::{PollCreationOutcome, PollDraft};
    let d = IntegrationTemp::new();
    let mut s = setup();
    s.options.data_dir = d.0.clone();
    enable_documents(&mut s);
    let mut target = ordinary_chat(20, "Group", None, ChatList::Main);
    target["permissions"]["can_send_documents"] = json!(true);
    target["permissions"]["can_send_polls"] = json!(true);
    s.consume(json!({"@type":"updateNewChat","chat":target.clone()}));
    open_destination(&mut s);
    s.command(Command::RequestPollCreation {
        chat_id: 20,
        generation: 1,
    });
    reply(
        &mut s,
        "getOption",
        json!({"@type":"optionValueInteger","value":"12"}),
    );
    let limits = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::PollCreationReady {
                chat_id: 20,
                result: Ok(l),
                ..
            } => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    s.command(Command::CreatePoll {
        chat_id: 20,
        generation: 1,
        token: limits.token,
        draft: PollDraft {
            quiz: None,
            question: "Question?".into(),
            options: vec!["Answer".into()],
            is_anonymous: true,
            allows_multiple_answers: false,
            allows_revoting: true,
        },
    });
    reply(
        &mut s,
        "getOption",
        json!({"@type":"optionValueInteger","value":"12"}),
    );
    reply(&mut s, "getChat", target.clone());
    reply(
        &mut s,
        "getBasicGroup",
        json!({"@type":"basicGroup","id":20,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}),
    );
    assert_eq!(native_send_count(&s), 1);
    s.command(Command::SendDocument {
        chat_id: 20,
        attachment: d.selection(),
        caption: "document".into(),
    });
    assert_eq!(native_send_count(&s), 1);
    assert!(!std::fs::read_dir(&d.0).unwrap().any(|x| {
        x.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".upload-")
    }));
    let poll_request = dispatch(&mut s, "sendMessage");
    reopen_source(&mut s);
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    assert_eq!(count_forward(&s), 0);
    assert!(s.send_busy(20));
    wire_reply(
        &mut s,
        &poll_request,
        json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}),
    );
    assert!(s.events.iter().any(|e|matches!(e,Event::PollCreationResult{chat_id:20,generation:1,token:t,outcome:PollCreationOutcome::Rejected(_)}if *t==limits.token)));
    assert!(!s.send_busy(20));
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    assert_eq!(count_forward(&s), 1);
    let _forward_request = dispatch(&mut s, "forwardMessages");
    open_destination(&mut s);
    s.command(Command::RequestPollCreation {
        chat_id: 20,
        generation: 2,
    });
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::PollCreationReady {
            chat_id: 20,
            generation: 2,
            result: Err(_)
        }
    )));
    assert!(s.send_busy(20));
}

#[test]
fn exact_queued_forward_cancelled_on_scope_auth_or_review_change_and_drained_delivery_preserved() {
    for change in [
        "scope",
        "auth",
        "signout",
        "shutdown",
        "closed",
        "content",
        "edited",
        "protect",
        "target_title",
        "target_permission",
        "delete",
        "cancel",
    ] {
        let mut s = setup();
        let token = begin(&mut s);
        choose_group(&mut s, token);
        confirmation(&mut s, token);
        let request = s
            .requests
            .iter()
            .find(|r| r["@type"] == "forwardMessages")
            .unwrap()
            .clone();
        match change {
            "scope" => s.command(Command::OpenChat(20)),
            "auth" => authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "signout" => s.command(Command::SignOut),
            "shutdown" => s.interrupt_sign_out(),
            "closed" => authorize(&mut s,"authorizationStateClosed"),
            "content" => s.consume(json!({"@type":"updateMessageContent","chat_id":10,"message_id":99,"new_content":raw(10,99,"changed")["content"]})),
            "edited" => s.consume(json!({"@type":"updateMessageEdited","chat_id":10,"message_id":99,"edit_date":20})),
            "protect" => s.consume(json!({"@type":"updateChatHasProtectedContent","chat_id":10,"has_protected_content":true})),
            "target_title" => s.consume(json!({"@type":"updateChatTitle","chat_id":20,"title":"Changed"})),
            "target_permission" => s.consume(json!({"@type":"updateChatPermissions","chat_id":20,"permissions":{"can_send_basic_messages":false}})),
            "delete" => s.consume(json!({"@type":"updateDeleteMessages","chat_id":10,"message_ids":[99],"from_cache":false})),
            "cancel" => s.command(Command::CancelForward{token}),
            _=>unreachable!(),
        }
        assert_eq!(count_forward(&s), 0, "{change}");
        assert!(!s.send_busy(20), "{change}");
        assert_eq!(s.events.iter().filter(|e|matches!(e,Event::ForwardResult{token:t,source_chat_id:10,message_id:99,target_chat_id:Some(20),result:Err(_)}if *t==token)).count(),1,"{change}");
        wire_reply(
            &mut s,
            &request,
            json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
        );
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,901,false)}));
        assert!(!success(&s, token));
    }
    let mut s = setup();
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    let request = dispatch(&mut s, "forwardMessages");
    s.consume(
        json!({"@type":"updateChatHasProtectedContent","chat_id":10,"has_protected_content":true}),
    );
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert!(s.send_busy(20));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::ForwardResult{token:t,..}if *t==token))
    );
    wire_reply(
        &mut s,
        &request,
        json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
    );
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,901,false)}));
    assert!(success(&s, token));
}

#[test]
fn terminal_event_before_outbound_forward_is_not_early_delivery_for_that_forward() {
    let mut s = setup();
    let token = begin(&mut s);
    choose_group(&mut s, token);
    confirmation(&mut s, token);
    // A stale terminal update while our exact request remains in the outbound queue
    // cannot own this forwarding attempt, even if its temporary message ID matches.
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,901,false)}));
    let request = dispatch(&mut s, "forwardMessages");
    wire_reply(
        &mut s,
        &request,
        json!({"@type":"messages","messages":[outgoing(20,501,true)]}),
    );
    assert!(!success(&s, token));
    assert!(s.send_busy(20));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":outgoing(20,903,false)}));
    assert!(success(&s, token));
}

#[cfg(unix)]
#[test]
fn advanced_text_reserves_same_destination_as_staged_document_and_forward() {
    use crate::{TextDeliveryMode as M, TextDeliveryOutcome as O};
    let d = IntegrationTemp::new();
    let mut s = setup();
    s.options.data_dir = d.0.clone();
    enable_documents(&mut s);
    let mut target = ordinary_chat(20, "Group", None, ChatList::Main);
    target["permissions"]["can_send_documents"] = json!(true);
    s.consume(json!({"@type":"updateNewChat","chat":target.clone()}));
    open_destination(&mut s);
    s.command(Command::RequestTextDelivery {
        chat_id: 20,
        generation: 1,
    });
    reply(
        &mut s,
        "getOption",
        json!({"@type":"optionValueInteger","value":"1800000000"}),
    );
    let l = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::TextDeliveryReady {
                chat_id: 20,
                result: Ok(l),
                ..
            } => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    s.command(Command::SendTextWithOptions {
        chat_id: 20,
        generation: 1,
        token: l.token,
        text: "Quiet".into(),
        spans: vec![],
        mode: M::Silent,
    });
    s.command(Command::SendDocument {
        chat_id: 20,
        attachment: d.selection(),
        caption: "Independent file".into(),
    });
    assert_eq!(native_send_count(&s), 0);
    assert!(!std::fs::read_dir(&d.0).unwrap().any(|x| {
        x.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".upload-")
    }));
    reply(&mut s, "getChat", target.clone());
    reply(
        &mut s,
        "getBasicGroup",
        json!({"@type":"basicGroup","id":20,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}),
    );
    let advanced = dispatch(&mut s, "sendMessage");
    reopen_source(&mut s);
    let t = begin(&mut s);
    choose_group(&mut s, t);
    confirmation(&mut s, t);
    assert_eq!(count_forward(&s), 0);
    assert!(s.send_busy(20));
    wire_reply(
        &mut s,
        &advanced,
        json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}),
    );
    assert!(s.events.iter().any(|e|matches!(e,Event::TextDeliveryResult{chat_id:20,generation:1,token,outcome:O::Rejected(_)}if *token==l.token)));
    assert!(!s.send_busy(20));
    let t = begin(&mut s);
    choose_group(&mut s, t);
    confirmation(&mut s, t);
    let _forward = dispatch(&mut s, "forwardMessages");
    open_destination(&mut s);
    s.command(Command::RequestTextDelivery {
        chat_id: 20,
        generation: 2,
    });
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            chat_id: 20,
            generation: 2,
            result: Err(_)
        }
    )));
    assert!(s.send_busy(20));
}
