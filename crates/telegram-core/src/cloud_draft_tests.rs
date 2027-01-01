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

const LOCAL: &str = "Synthetic planning note\nKeep this local copy";
fn queue_draft(text: &str) -> Value {
    let mut d = draft(text);
    d["content"]["link_preview_options"] = json!({"@type":"linkPreviewOptions","is_disabled":true,"url":"","force_small_media":false,"force_large_media":false,"show_above_text":false});
    d
}
fn queue_outcome(s: &State) -> Option<&crate::cloud_draft::QueueOutcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::CloudDraft(E::QueueSettled { outcome, .. }) => Some(outcome),
        _ => None,
    })
}
fn empty_review(s: &mut State, g: u64) -> Permit {
    let p = review(s, g);
    let q = get(s);
    wire_reply(s, &q, chat(None));
    assert!(s.events.iter().any(
        |e| matches!(e,Event::CloudDraft(E::Ready{generation,draft:None,..})if *generation==g)
    ));
    p
}
fn prepare_queue(s: &mut State, g: u64, p: &Permit, text: &str) {
    s.command(Command::CloudDraft(C::ReviewQueue {
        chat: CHAT,
        generation: g,
        permit: p.clone(),
        text: text.into(),
    }));
}
fn confirm_queue(s: &mut State, g: u64, p: &Permit) {
    s.command(Command::CloudDraft(C::ConfirmQueue {
        chat: CHAT,
        generation: g,
        permit: p.clone(),
    }));
}
fn read_entities(s: &mut State, text: &str, result: Value) {
    let q = s.next_native_request().expect("text entities");
    assert_eq!(
        q,
        json!({"@type":"getTextEntities","text":text,"@extra":q["@extra"]})
    );
    wire_reply(s, &q, result);
}
fn plain() -> Value {
    json!({"@type":"textEntities","entities":[]})
}
fn read_markdown(s: &mut State, result: Value) {
    let q = s.next_native_request().expect("markdown option");
    assert_eq!(
        q,
        json!({"@type":"getOption","name":"always_parse_markdown","@extra":q["@extra"]})
    );
    wire_reply(s, &q, result);
}
fn md_off() -> Value {
    json!({"@type":"optionValueBoolean","value":false})
}
fn review_queue(s: &mut State, g: u64) -> Permit {
    let p = empty_review(s, g);
    prepare_queue(s, g, &p, LOCAL);
    read_entities(s, LOCAL, plain());
    read_markdown(s, json!({"@type":"optionValueEmpty"}));
    let q = get(s);
    wire_reply(s, &q, chat(None));
    assert!(s.events.iter().any(|e|matches!(e,Event::CloudDraft(E::QueueReady{generation,text,..})if *generation==g&&text==LOCAL)));
    assert!(s.next_native_request().is_none());
    p
}
fn queued_queue(s: &mut State) -> Permit {
    let p = review_queue(s, 1);
    confirm_queue(s, 1, &p);
    read_markdown(s, md_off());
    let q = get(s);
    wire_reply(s, &q, chat(None));
    p
}
fn physical_queue(s: &mut State) -> Value {
    let q = s.next_native_request().expect("sole explicit queue write");
    assert_eq!(kind(&q), "setChatDraftMessage");
    assert_eq!(q["chat_id"], CHAT);
    assert!(q.get("topic_id").is_some_and(Value::is_null));
    let d = &q["draft_message"];
    assert_eq!(d["date"], 0);
    assert!(
        d.get("reply_to").is_some_and(Value::is_null)
            && d.get("suggested_post_info").is_some_and(Value::is_null)
    );
    assert_eq!(d["effect_id"], "0");
    assert_eq!(d["content"]["text"]["text"], LOCAL);
    assert_eq!(d["content"]["text"]["entities"], json!([]));
    assert_eq!(d["content"]["link_preview_options"]["is_disabled"], true);
    assert!(s.next_native_request().is_none());
    q
}
#[test]
fn cloud_queue_explicit_create_only_native_acceptance_requires_distinct_review_and_current_readback()
 {
    use crate::cloud_draft::QueueOutcome as O;
    let mut s = setup();
    let p = review_queue(&mut s, 1);
    assert!(queue_outcome(&s).is_none());
    confirm_queue(&mut s, 1, &p);
    assert_eq!(kind(&s.requests[0]), "getOption");
    read_markdown(&mut s, md_off());
    let q = get(&mut s);
    wire_reply(&mut s, &q, chat(None));
    let write = physical_queue(&mut s);
    assert!(queue_outcome(&s).is_none());
    update(&mut s, CHAT + 1, queue_draft("Other chat"));
    update(&mut s, CHAT, queue_draft(LOCAL));
    s.consume(json!({"@type":"ok","@extra":"999999"}));
    assert!(queue_outcome(&s).is_none());
    wire_reply(&mut s, &write, json!({"@type":"ok"}));
    assert!(
        queue_outcome(&s).is_none(),
        "native acceptance alone is insufficient"
    );
    let q = get(&mut s);
    wire_reply(&mut s, &q, chat(Some(queue_draft(LOCAL))));
    assert_eq!(queue_outcome(&s), Some(&O::NativeAccepted));
    assert!(!p.active());
    assert!(s.next_native_request().is_none());
    confirm_queue(&mut s, 1, &p);
    assert!(s.next_native_request().is_none());
}
#[test]
fn cloud_queue_never_replaces_known_nonempty_or_newer_draft_during_any_prefight() {
    use crate::cloud_draft::QueueOutcome as O;
    for stage in 0..4 {
        let mut s = setup();
        let p = if stage == 0 {
            let p = review_text(&mut s);
            prepare_queue(&mut s, 1, &p, LOCAL);
            assert!(failed(&s) && s.next_native_request().is_none());
            continue;
        } else if stage == 1 {
            let p = empty_review(&mut s, 1);
            prepare_queue(&mut s, 1, &p, LOCAL);
            read_entities(&mut s, LOCAL, plain());
            read_markdown(&mut s, md_off());
            p
        } else {
            let p = review_queue(&mut s, 1);
            confirm_queue(&mut s, 1, &p);
            read_markdown(&mut s, md_off());
            p
        };
        let q = get(&mut s);
        wire_reply(
            &mut s,
            &q,
            chat(if stage == 3 {
                None
            } else {
                Some(draft("New native draft"))
            }),
        );
        if stage == 3 {
            update(&mut s, CHAT, draft("Newer native draft before wire"));
        }
        assert!(
            matches!(queue_outcome(&s), Some(O::Rejected(_))),
            "stage {stage}"
        );
        assert!(!p.active() && s.next_native_request().is_none());
    }
}
#[test]
fn cloud_queue_plain_text_validation_and_native_entity_markdown_gates_refuse_transformations() {
    use crate::cloud_draft::{QueueOutcome as O, valid_queue_text};
    for invalid in [
        "a\tb",
        "a\rb",
        "a\u{2028}b",
        "a\u{030a}",
        "a\u{0333}",
        "a\u{033f}",
        "a\u{200e}b",
        "a\u{200f}b",
        "  ",
        "\u{2800}",
    ] {
        assert!(!valid_queue_text(invalid));
        let mut s = setup();
        let p = empty_review(&mut s, 1);
        prepare_queue(&mut s, 1, &p, invalid);
        assert!(failed(&s) && s.next_native_request().is_none());
    }
    for variant in 0..4 {
        let mut s = setup();
        let p = empty_review(&mut s, 1);
        prepare_queue(&mut s, 1, &p, LOCAL);
        if variant == 0 {
            read_entities(
                &mut s,
                LOCAL,
                json!({"@type":"textEntities","entities":[{"@type":"textEntity","offset":0,"length":3,"type":{"@type":"textEntityTypeUrl"}}]}),
            );
        } else {
            read_entities(&mut s, LOCAL, plain());
            read_markdown(
                &mut s,
                if variant == 1 {
                    json!({"@type":"optionValueBoolean","value":true})
                } else if variant == 2 {
                    json!({"@type":"optionValueBoolean","value":"false"})
                } else {
                    json!({"@type":"error","code":400})
                },
            );
        }
        assert!(
            matches!(queue_outcome(&s), Some(O::Rejected(_)))
                && !p.active()
                && s.next_native_request().is_none()
        );
    }
    let mut s = setup();
    let p = queued_queue(&mut s);
    s.consume(json!({"@type":"updateOption","name":"always_parse_markdown","value":{"@type":"optionValueBoolean","value":true}}));
    assert!(
        matches!(queue_outcome(&s), Some(O::Rejected(_)))
            && !p.active()
            && s.next_native_request().is_none()
    );
}
#[test]
fn cloud_queue_transport_envelope_must_be_owned_exact_and_unrevoked() {
    use crate::cloud_draft::QueueOutcome as O;
    for variant in 0..7 {
        let mut s = setup();
        let p = queued_queue(&mut s);
        let idx = s
            .requests
            .iter()
            .position(|v| kind(v) == "setChatDraftMessage")
            .unwrap();
        match variant{0=>s.requests[idx]["chat_id"]=json!(CHAT+1),1=>s.requests[idx]["topic_id"]=json!({"@type":"messageTopicForum","forum_topic_id":2}),2=>s.requests[idx]["draft_message"]=Value::Null,3=>s.requests[idx]["draft_message"]["content"]["text"]["text"]=json!("Other text"),4=>s.requests[idx]["draft_message"]["content"]["link_preview_options"]["is_disabled"]=json!(false),5=>p.revoke(),_=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}}))};
        assert!(s.next_native_request().is_none());
        assert!(
            matches!(queue_outcome(&s), Some(O::Rejected(_))),
            "variant {variant}"
        );
        assert!(!p.active());
    }
    let mut s = setup();
    assert!(!s.allow_cloud_draft_dispatch(&json!({"@type":"setChatDraftMessage","chat_id":CHAT,"topic_id":null,"draft_message":queue_draft(LOCAL)})));
}
#[test]
fn cloud_queue_ack_mismatch_or_ambiguous_native_outcome_latches_uploads_until_session_close() {
    use crate::cloud_draft::QueueOutcome as O;
    for variant in 0..5 {
        let mut s = setup();
        let p = queued_queue(&mut s);
        let write = physical_queue(&mut s);
        if variant == 4 {
            wire_reply(&mut s, &write, json!({"@type":"error","code":500}));
        } else if variant == 3 {
            update(&mut s, CHAT, queue_draft("Conflicting draft"));
            wire_reply(&mut s, &write, json!({"@type":"ok"}));
        } else {
            wire_reply(&mut s, &write, json!({"@type":"ok"}));
            let q = get(&mut s);
            let d = match variant {
                0 => Some(queue_draft("Changed text")),
                1 => None,
                _ => Some(draft(LOCAL)),
            };
            wire_reply(&mut s, &q, chat(d));
        }
        assert!(
            matches!(queue_outcome(&s), Some(O::Unverified(_))),
            "variant {variant}"
        );
        assert!(!p.active() && s.next_native_request().is_none());
        let p = empty_review(&mut s, 2);
        prepare_queue(&mut s, 2, &p, LOCAL);
        assert!(
            matches!(queue_outcome(&s), Some(O::Rejected(_))) && s.next_native_request().is_none()
        );
    }
}
#[test]
fn cloud_queue_pre_wire_dismiss_is_final_post_wire_dismiss_keeps_native_owner() {
    use crate::cloud_draft::QueueOutcome as O;
    let mut s = setup();
    let p = queued_queue(&mut s);
    p.revoke();
    s.command(Command::CloudDraft(C::Dismiss { generation: 1 }));
    assert!(s.next_native_request().is_none());
    let mut s = setup();
    let p = queued_queue(&mut s);
    let q = physical_queue(&mut s);
    p.revoke();
    s.command(Command::CloudDraft(C::Dismiss { generation: 1 }));
    assert!(s.next_native_request().is_none());
    assert!(s.cloud_queue.busy());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let q = get(&mut s);
    wire_reply(&mut s, &q, chat(Some(queue_draft(LOCAL))));
    assert_eq!(queue_outcome(&s), Some(&O::NativeAccepted));
    assert!(!s.cloud_queue.busy() && s.next_native_request().is_none());
}
#[test]
fn cloud_draft_update_with_valid_native_position_revokes_stale_copy_without_replacing_last_message_preview()
 {
    let mut s = setup();
    let mut c = chat(None);
    c["positions"] = json!([{"@type":"chatPosition","list":{"@type":"chatListMain"},"order":"10","is_pinned":false}]);
    c["last_message"] = raw(CHAT, 10, "Stable previous message");
    c["last_message"]["content"]["text"]["entities"] = json!([]);
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    let mut other = chat(None);
    other["id"] = json!(43);
    other["positions"] = json!([{"@type":"chatPosition","list":{"@type":"chatListMain"},"order":"20","is_pinned":false}]);
    s.consume(json!({"@type":"updateNewChat","chat":other}));
    s.publish_chats();
    assert!(
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Chats(rows) => Some(rows),
                _ => None,
            })
            .is_some_and(
                |rows| rows.iter().map(|r| r.id).collect::<Vec<_>>() == [43, CHAT]
                    && rows[1].last_message == "Stable previous message"
            )
    );
    let p = review_text(&mut s);
    copy(&mut s, &p, 1);
    s.consume(json!({"@type":"updateChatDraftMessage","chat_id":CHAT,"draft_message":draft("Stale native draft text"),"positions":[{"@type":"chatPosition","list":{"@type":"chatListMain"},"order":"30","is_pinned":false}]}));
    s.publish_chats();
    assert!(
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Chats(rows) => Some(rows),
                _ => None,
            })
            .is_some_and(
                |rows| rows.iter().map(|r| r.id).collect::<Vec<_>>() == [CHAT, 43]
                    && rows[0].last_message == "Stable previous message"
            )
    );
    assert!(!p.active() && copied(&s).is_none() && s.next_native_request().is_none());
}
