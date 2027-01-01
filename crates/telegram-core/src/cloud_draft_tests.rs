//! Selected native draft contracts, in-memory synthetic worker only.
use super::*;
use crate::cloud_draft::{Command as C, Event as E, Permit, TextDraft};
const CHAT: i64 = 42;
fn draft(text: &str) -> Value {
    json!({"@type":"draftMessage","date":1709251200,"content":{"@type":"draftMessageContentText","text":{"@type":"formattedText","text":text,"entities":[]}},"effect_id":"0"})
}
fn chat(d: Option<Value>) -> Value {
    let mut c = json!({"@type":"chat","id":CHAT,"title":"Garden fixture","type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"block_list":null,"has_protected_content":false,"view_as_topics":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true},"positions":[]});
    if let Some(d) = d {
        c["draft_message"] = d;
    }
    c
}
fn setup() -> State {
    let mut s = ready();
    let load = s.next_native_request().unwrap();
    assert_eq!(kind(&load), "loadChats");
    wire_reply(
        &mut s,
        &load,
        json!({"@type":"error","code":404,"message":"synthetic list settled"}),
    );
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(None)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"is_active":true,"upgraded_to_supergroup_id":0,"status":{"@type":"chatMemberStatusMember"}}}));
    s.command(Command::OpenChat(CHAT));
    let op = s.next_native_request().expect("native open");
    assert_eq!(kind(&op), "openChat");
    wire_reply(&mut s, &op, json!({"@type":"ok"}));
    history(&mut s, vec![]);
    assert!(s.native_current_open_view());
    assert!(s.content_native_context().is_some());
    s.events.clear();
    assert!(s.next_native_request().is_none());
    s
}
fn review(s: &mut State, g: u64) -> Permit {
    let p = Permit::new(g);
    s.command(Command::CloudDraft(C::Review {
        chat: CHAT,
        generation: g,
        permit: p.clone(),
    }));
    p
}
fn get(s: &mut State) -> Value {
    let q = s.next_native_request().expect("exact getChat");
    assert_eq!(
        q,
        json!({"@type":"getChat","chat_id":CHAT,"@extra":q["@extra"]})
    );
    q
}
fn snapshot(s: &State) -> Option<TextDraft> {
    s.events.iter().rev().find_map(|e| match e {
        Event::CloudDraft(E::Ready { draft, .. }) => draft.clone(),
        _ => None,
    })
}
fn copied(s: &State) -> Option<TextDraft> {
    s.events.iter().rev().find_map(|e| match e {
        Event::CloudDraft(E::Copy { draft, .. }) => Some(draft.clone()),
        _ => None,
    })
}
fn failed(s: &State) -> bool {
    s.events
        .iter()
        .any(|e| matches!(e, Event::CloudDraft(E::Failed { .. })))
}
fn copy(s: &mut State, p: &Permit, g: u64) {
    s.command(Command::CloudDraft(C::Copy {
        chat: CHAT,
        generation: g,
        permit: p.clone(),
    }));
}
fn update(s: &mut State, who: i64, d: Value) {
    s.consume(
        json!({"@type":"updateChatDraftMessage","chat_id":who,"draft_message":d,"positions":[]}),
    );
}
fn review_text(s: &mut State) -> Permit {
    let p = review(s, 1);
    let q = get(s);
    wire_reply(s, &q, chat(Some(draft("A synthetic note\nsecond line"))));
    assert_eq!(snapshot(s).unwrap().text, "A synthetic note\nsecond line");
    p
}
#[test]
fn cloud_draft_plain_text_nullable_schema_and_no_implicit_remote_mutation() {
    let mut s = setup();
    update(&mut s, CHAT, draft("Ignored until explicit review"));
    assert!(snapshot(&s).is_none() && s.next_native_request().is_none());
    let p = review_text(&mut s);
    assert!(s.next_native_request().is_none());
    assert!(copied(&s).is_none());
    copy(&mut s, &p, 1);
    let q = get(&mut s);
    assert!(copied(&s).is_none());
    s.consume(
        json!({"@type":"chat","id":CHAT,"@extra":"999999","draft_message":draft("Other request")}),
    );
    assert!(copied(&s).is_none());
    wire_reply(
        &mut s,
        &q,
        chat(Some(draft("A synthetic note\nsecond line"))),
    );
    assert_eq!(copied(&s).unwrap().text, "A synthetic note\nsecond line");
    assert!(p.active());
    assert!(s.next_native_request().is_none());
    s.command(Command::CloudDraft(C::Dismiss { generation: 1 }));
    assert!(!p.active());
    assert!(s.next_native_request().is_none());
    // Ordinary explicit text send is independent and must not clear the cloud
    // draft; nothing from the draft action generated this command.
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "An independently sent synthetic note".into(),
    });
    let q = s.next_native_request().expect("ordinary send");
    assert_eq!(kind(&q), "sendMessage");
    assert_eq!(q["input_message_content"]["clear_draft"], false);
}
#[test]
fn cloud_draft_absence_is_nullable_but_no_copy_permission() {
    for value in [None, Some(Value::Null)] {
        let mut s = setup();
        let p = review(&mut s, 1);
        let q = get(&mut s);
        wire_reply(&mut s, &q, chat(value));
        assert!(
            s.events
                .iter()
                .any(|e| matches!(e, Event::CloudDraft(E::Ready { draft: None, .. })))
        );
        copy(&mut s, &p, 1);
        assert!(s.next_native_request().is_none());
        assert!(copied(&s).is_none());
    }
}
#[test]
fn cloud_draft_native_plain_bounds_reject_every_unsupported_semantics() {
    let mut valid = chat(Some(draft("🙂 day\nline")));
    crate::native_nullable::canonicalize(&mut valid);
    assert!(
        crate::cloud_draft::parse(&valid["draft_message"])
            .unwrap()
            .is_some()
    );
    let mut disabled = valid["draft_message"].clone();
    disabled["content"]["link_preview_options"] = json!({"@type":"linkPreviewOptions","is_disabled":true,"url":"","force_small_media":false,"force_large_media":false,"show_above_text":false});
    assert!(
        crate::cloud_draft::parse(&disabled)
            .unwrap()
            .unwrap()
            .previews_disabled
    );
    for variant in 0..14 {
        let mut d = valid["draft_message"].clone();
        match variant {
            0 => d["reply_to"] = json!({"@type":"inputMessageReplyToMessage","message_id":123}),
            1 => d["effect_id"] = json!("500"),
            2 => d["suggested_post_info"] = json!({"@type":"inputSuggestedPostInfo"}),
            3 => d["content"]["@type"] = json!("draftMessageContentVoiceNote"),
            4 => {
                d["content"]["text"]["entities"] = json!([{"@type":"textEntity","offset":0,"length":1,"type":{"@type":"textEntityTypeBold"}}])
            }
            5 => {
                d["content"]["link_preview_options"] = json!({"@type":"linkPreviewOptions","is_disabled":false,"url":"https://example.invalid","force_small_media":false,"force_large_media":false,"show_above_text":false})
            }
            6 => d["content"]["text"]["text"] = json!("\u{202e}synthetic"),
            7 => d["content"]["text"]["text"] = json!("x".repeat(4097)),
            8 => d["content"]["text"]["text"] = json!("  "),
            9 => d["date"] = json!(0),
            10 => d["effect_id"] = Value::Null,
            11 => {
                d["content"]["text"]
                    .as_object_mut()
                    .unwrap()
                    .remove("entities");
            }
            12 => d["unknown"] = json!(true),
            _ => {
                d.as_object_mut().unwrap().remove("date");
            }
        };
        assert!(crate::cloud_draft::parse(&d).is_err(), "variant {variant}");
        let mut s = setup();
        let p = review(&mut s, 1);
        let q = get(&mut s);
        wire_reply(&mut s, &q, chat(Some(d)));
        assert!(failed(&s) && !p.active() && s.next_native_request().is_none());
    }
}
#[test]
fn cloud_draft_exact_selected_chat_identity_and_transport_required() {
    for variant in 0..6 {
        let mut s = setup();
        let p = review(&mut s, 1);
        if variant == 0 {
            let q = dispatch(&mut s, "getChat");
            wire_reply(&mut s, &q, chat(Some(draft("Unsubmitted"))));
            assert!(snapshot(&s).is_none());
            p.revoke();
            s.recheck_cloud_draft();
        } else if variant == 1 {
            let req = s
                .requests
                .iter_mut()
                .find(|r| kind(r) == "getChat")
                .unwrap();
            req["chat_id"] = json!(CHAT + 1);
            assert!(s.next_native_request().is_none());
        } else {
            let q = get(&mut s);
            let mut reply = chat(Some(draft("Wrong context")));
            match variant {
                2 => reply["id"] = json!(CHAT + 1),
                3 => {
                    reply["type"] =
                        json!({"@type":"chatTypeSecret","secret_chat_id":3,"user_id":12})
                }
                4 => reply["has_protected_content"] = json!(true),
                _ => reply["view_as_topics"] = json!(true),
            }
            wire_reply(&mut s, &q, reply);
        }
        assert!(snapshot(&s).is_none() && failed(&s) && s.next_native_request().is_none());
    }
    let mut s = setup();
    s.command(Command::CloudDraft(C::Review {
        chat: 43,
        generation: 1,
        permit: Permit::new(1),
    }));
    assert!(failed(&s) && s.next_native_request().is_none());
}
#[test]
fn cloud_draft_recheck_matches_date_text_and_native_preview_or_never_copies() {
    for variant in 0..4 {
        let mut s = setup();
        let p = review_text(&mut s);
        copy(&mut s, &p, 1);
        let q = get(&mut s);
        let mut d = draft("A synthetic note\nsecond line");
        match variant {
            0 => d["date"] = json!(1709251201),
            1 => d["content"]["text"]["text"] = json!("Changed"),
            2 => {
                d["content"]["link_preview_options"] = json!({"@type":"linkPreviewOptions","is_disabled":true,"url":"","force_small_media":false,"force_large_media":false,"show_above_text":false})
            }
            _ => d = Value::Null,
        };
        wire_reply(&mut s, &q, chat(Some(d)));
        assert!(
            failed(&s) && copied(&s).is_none() && !p.active() && s.next_native_request().is_none()
        );
    }
}
#[test]
fn cloud_draft_changed_native_state_revokes_queued_or_delivering_copy_but_not_other_chats() {
    for variant in 0..3 {
        let mut s = setup();
        let p = review_text(&mut s);
        update(&mut s, CHAT + 1, draft("Other chat"));
        assert!(p.active());
        copy(&mut s, &p, 1);
        if variant > 0 {
            let q = get(&mut s);
            if variant == 2 {
                wire_reply(
                    &mut s,
                    &q,
                    chat(Some(draft("A synthetic note\nsecond line"))),
                );
                assert!(copied(&s).is_some());
            }
        }
        update(&mut s, CHAT, draft("Newer draft"));
        assert!(
            !p.active() && copied(&s).is_none() && failed(&s) && s.next_native_request().is_none()
        );
    }
}
#[test]
fn cloud_draft_dismiss_reconnect_or_identity_change_drop_proofs_and_no_cloud_setter() {
    for variant in 0..3 {
        let mut s = setup();
        let p = review_text(&mut s);
        copy(&mut s, &p, 1);
        match variant{0=>p.revoke(),1=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),_=>s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}}))};
        assert!(s.next_native_request().is_none());
        assert!(!p.active() && copied(&s).is_none());
    }
    let mut s = setup();
    assert!(!s.allow_cloud_draft_dispatch(
        &json!({"@type":"setChatDraftMessage","chat_id":CHAT,"draft_message":null})
    ));
    assert!(!s.allow_cloud_draft_dispatch(&json!({"@type":"setChatDraftMessage","chat_id":CHAT,"draft_message":draft("No cloud write")})));
}

#[test]
fn own_saved_messages_draft_is_readable_without_enabling_content_receipts() {
    let mut s = ready();
    let load = s.next_native_request().unwrap();
    assert_eq!(kind(&load), "loadChats");
    wire_reply(
        &mut s,
        &load,
        json!({"@type":"error","code":404,"message":"synthetic list settled"}),
    );
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let mut saved = chat(Some(draft("Own synthetic note")));
    saved["id"] = json!(900);
    saved["title"] = json!("Saved Messages");
    saved["type"] = json!({"@type":"chatTypePrivate","user_id":900});
    s.consume(json!({"@type":"updateNewChat","chat":saved}));
    s.command(Command::OpenChat(900));
    let open = s.next_native_request().unwrap();
    assert_eq!(kind(&open), "openChat");
    wire_reply(&mut s, &open, json!({"@type":"ok"}));
    history(&mut s, vec![]);
    assert!(
        s.content_native_context().is_none(),
        "no self-chat content marker authority"
    );
    assert!(s.cloud_native_context().is_some());
    let p = Permit::new(1);
    s.events.clear();
    s.command(Command::CloudDraft(C::Review {
        chat: 900,
        generation: 1,
        permit: p.clone(),
    }));
    let q = s.next_native_request().unwrap();
    assert_eq!(q["chat_id"], 900);
    assert_eq!(kind(&q), "getChat");
    wire_reply(&mut s, &q, saved.clone());
    assert_eq!(snapshot(&s).unwrap().text, "Own synthetic note");
    s.command(Command::CloudDraft(C::Copy {
        chat: 900,
        generation: 1,
        permit: p.clone(),
    }));
    let q = s.next_native_request().unwrap();
    assert_eq!(q["chat_id"], 900);
    wire_reply(&mut s, &q, saved);
    assert_eq!(copied(&s).unwrap().text, "Own synthetic note");
    assert!(s.next_native_request().is_none());
}
