// Exact native 1.8.66 fixtures; no real Telegram account or server mutation.
use super::*;
use crate::{TextEditGrant, TextEditOutcome as O, TextKind, TextSpan};
const CHAT: i64 = 42;
const MID: i64 = 5 << 20;
const OWNER: i64 = 900;
const TEXT: &str = "🍎hello";
fn entity(offset: i32, length: i32, typ: &str) -> Value {
    json!({"@type":"textEntity","offset":offset,"length":length,"type":{"@type":typ}})
}
fn body(text: &str, entities: Vec<Value>) -> Value {
    json!({"@type":"messageText","text":{"@type":"formattedText","text":text,"entities":entities}})
}
fn native() -> Value {
    json!({"@type":"message","chat_id":CHAT,"id":MID,"sender_id":{"@type":"messageSenderUser","user_id":OWNER},
        "is_outgoing":true,"is_channel_post":false,"can_be_saved":true,
        "date":1700000000,"edit_date":0,"self_destruct_in":0.0,"auto_delete_in":0.0,"ephemeral_message_id":0,
        "is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"paid_message_star_count":0,
        "via_bot_user_id":0,"sender_business_bot_user_id":0,"media_album_id":"0","effect_id":"0",
        "content":body(TEXT,vec![entity(2,5,"textEntityTypeBold")])})
}
fn rights() -> Value {
    json!({"@type":"messageProperties","can_be_edited":true,"can_be_saved":true,
        "has_protected_content_by_current_user":false,"has_protected_content_by_other_user":false})
}
fn physical(s: &mut State, typ: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        assert!(
            !matches!(
                kind(&q),
                "getMarkdownText" | "parseMarkdown" | "parseTextEntities"
            ),
            "Reviewed text edit must submit native formattedText without Markdown conversion."
        );
        if kind(&q) == typ {
            return q;
        }
    }
    panic!("Expected native dispatch {typ}");
}
fn no_writes(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert_ne!(kind(&q), "editMessageText");
    }
}
fn setup_with(m: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWNER.to_string()}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":CHAT,"title":"Group",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_other_messages":true}}}));
    // Explicit native block-list known null; signed null pointer omission
    // canonicalizer only adds it in documented chat fields.
    s.consume(json!({"@type":"updateChatBlockList","chat_id":CHAT}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}}));
    s.command(Command::OpenChat(CHAT));
    let q = physical(&mut s, "openChat");
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    history(&mut s, vec![m]);
    s.command(Command::SelectMessage {
        chat_id: CHAT,
        message_id: MID,
    });
    let q = physical(&mut s, "getMessageProperties");
    wire_reply(&mut s, &q, rights());
    assert_eq!(s.access.can_send_with_options(CHAT), Some(true));
    s
}
fn setup() -> State {
    let s = setup_with(native());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::MessageActions {
            chat_id: CHAT,
            message_id: MID,
            can_edit: true,
            ..
        }
    )));
    s
}
fn request(s: &mut State, g: u64) {
    s.command(Command::RequestTextEdit {
        chat_id: CHAT,
        message_id: MID,
        generation: g,
    });
}
fn grant(s: &mut State, g: u64) -> TextEditGrant {
    request(s, g);
    let q = physical(s, "getMessage");
    wire_reply(s, &q, native());
    let q = physical(s, "getMessageProperties");
    wire_reply(s, &q, rights());
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::TextEditReady {
                chat_id: CHAT,
                message_id: MID,
                generation,
                result: Ok(l),
            } if *generation == g => Some(l.clone()),
            _ => None,
        })
        .expect("exact native edit grant")
}
fn proposed() -> Vec<TextSpan> {
    vec![
        TextSpan {
            range: 4..9,
            kind: TextKind::Bold,
        },
        TextSpan {
            range: 0..4,
            kind: TextKind::Italic,
        },
    ]
}
fn confirm(s: &mut State, g: u64, token: u64) {
    s.command(Command::SaveTextEdit {
        chat_id: CHAT,
        message_id: MID,
        generation: g,
        token,
        text: TEXT.into(),
        spans: proposed(),
    });
}
fn checked(s: &mut State, g: u64, token: u64) {
    confirm(s, g, token);
    let m = physical(s, "getMessage");
    wire_reply(s, &m, native());
    let p = physical(s, "getMessageProperties");
    wire_reply(s, &p, rights());
}
fn completed() -> Value {
    let mut m = native();
    m["edit_date"] = json!(1700000001);
    m["content"] = body(
        TEXT,
        vec![
            entity(0, 2, "textEntityTypeItalic"),
            entity(2, 5, "textEntityTypeBold"),
        ],
    );
    m
}
fn outcome(s: &State, g: u64, t: u64) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::TextEditResult {
            chat_id: CHAT,
            message_id: MID,
            generation,
            token,
            outcome,
        } if *generation == g && *token == t => Some(outcome),
        _ => None,
    })
}
#[test]
fn rich_style_only_actual_wire_preserves_utf16_and_resolves_only_exact_native_message() {
    let mut s = setup();
    let g = grant(&mut s, 1);
    assert_eq!(g.text, TEXT);
    assert_eq!(
        g.spans,
        vec![TextSpan {
            range: 4..9,
            kind: TextKind::Bold
        }]
    );
    assert!(s.send_busy(CHAT));
    assert!(!s.send_busy(7));
    assert!(!s.requests.iter().any(|q| kind(q) == "editMessageText"));
    checked(&mut s, 1, g.token);
    assert_eq!(
        s.view.rows[&MID].formatting,
        TextFormatting::Styled(g.spans.clone())
    );
    let w = physical(&mut s, "editMessageText");
    assert_eq!(w["chat_id"], CHAT);
    assert_eq!(w["message_id"], MID);
    assert!(w["reply_markup"].is_null());
    assert_eq!(w["input_message_content"]["clear_draft"], false);
    assert_eq!(
        w["input_message_content"]["text"]["entities"],
        completed()["content"]["text"]["entities"]
    );
    assert!(outcome(&s, 1, g.token).is_none());
    wire_reply(&mut s, &w, completed());
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));
    assert!(!s.send_busy(CHAT));
    assert_eq!(
        s.view.rows[&MID].formatting,
        parse(&completed()["content"]["text"])
    );
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
}
#[test]
fn missing_or_unsupported_native_entities_never_offer_an_edit() {
    let mut cases = vec![];
    for typ in [
        "textEntityTypeTextUrl",
        "textEntityTypeMention",
        "textEntityTypePre",
        "textEntityTypeBlockQuote",
        "textEntityTypeCustomEmoji",
    ] {
        let mut m = native();
        m["content"]["text"]["entities"] = json!([entity(2, 5, typ)]);
        cases.push(m);
    }
    let mut m = native();
    m["content"]["text"]
        .as_object_mut()
        .unwrap()
        .remove("entities");
    cases.push(m);
    let mut m = native();
    m["content"]["text"]["entities"] = json!([entity(1, 5, "textEntityTypeBold")]);
    cases.push(m);
    for (field, value) in [
        ("is_outgoing", json!(false)),
        ("can_be_saved", json!(false)),
        (
            "sender_id",
            json!({"@type":"messageSenderUser","user_id":777}),
        ),
        (
            "scheduling_state",
            json!({"@type":"messageSchedulingStateSendAtDate","send_date":1800000000,"repeat_period":0}),
        ),
        (
            "topic_id",
            json!({"@type":"messageTopicForum","forum_topic_id":7}),
        ),
        ("auto_delete_in", json!(10.0)),
        ("paid_message_star_count", json!(1)),
        ("forward_info", json!({"@type":"messageForwardInfo"})),
        ("effect_id", json!("1")),
        ("reply_markup", json!({"@type":"replyMarkupInlineKeyboard"})),
    ] {
        let mut m = native();
        m[field] = value;
        cases.push(m)
    }
    let mut m = native();
    m["content"]["link_preview"] = json!({"@type":"linkPreview"});
    cases.push(m);
    for (n, m) in cases.into_iter().enumerate() {
        // Scheduled or scoped rows cannot be projected into ordinary history;
        // the strict Source parser rejects them independently.
        if n >= 7 && !m["scheduling_state"].is_null() {
            assert!(crate::state::text_edit_state::Source::from_message(&m).is_none());
            continue;
        }
        let mut s = setup_with(m);
        request(&mut s, 1);
        assert!(
            s.events.iter().any(|e| matches!(
                e,
                Event::TextEditReady {
                    generation: 1,
                    result: Err(_),
                    ..
                }
            )),
            "case {n}"
        );
        no_writes(&mut s);
    }
}
#[test]
fn exact_preflight_second_read_rejects_changed_entities_or_permissions() {
    for change in [0, 1, 2] {
        let mut s = setup();
        let g = grant(&mut s, 1);
        confirm(&mut s, 1, g.token);
        let q = physical(&mut s, "getMessage");
        let mut m = native();
        if change == 0 {
            m["content"] = completed()["content"].clone();
        }
        wire_reply(&mut s, &q, m);
        if change != 0 {
            let q = physical(&mut s, "getMessageProperties");
            let mut r = rights();
            if change == 1 {
                r["can_be_edited"] = json!(false)
            } else {
                r["has_protected_content_by_other_user"] = json!(true)
            }
            wire_reply(&mut s, &q, r);
        }
        assert!(matches!(outcome(&s, 1, g.token), Some(O::Rejected(_))));
        no_writes(&mut s);
        assert!(!s.send_busy(CHAT));
    }
}
#[test]
fn explicit_scope_withdraws_queued_native_edit_but_not_physically_dispatched_owner() {
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    s.command(Command::OpenChat(99));
    no_writes(&mut s);
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Rejected(_))));
    confirm(&mut s, 1, g.token);
    no_writes(&mut s);
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let w = physical(&mut s, "editMessageText");
    s.command(Command::CancelTextEdit {
        chat_id: CHAT,
        generation: 1,
    });
    s.command(Command::OpenChat(99));
    assert!(s.send_busy(CHAT));
    assert!(!s.send_busy(99));
    assert!(outcome(&s, 1, g.token).is_none());
    wire_reply(&mut s, &w, completed());
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));
    assert_eq!(s.view.chat, 99);
    assert!(!s.view.rows.contains_key(&MID));
}
#[test]
fn malformed_or_early_native_edits_cannot_create_false_success_or_lose_unknown_owner() {
    for change in [0, 1, 2, 3, 4] {
        let mut s = setup();
        let g = grant(&mut s, 1);
        checked(&mut s, 1, g.token);
        let w = physical(&mut s, "editMessageText");
        let mut m = completed();
        match change {
            0=>m["id"]=json!(MID+(1<<20)),
            1=>m["sender_id"]["user_id"]=json!(77),
            2=>m["content"]=native()["content"].clone(),
            3=>m=json!({"@type":"error","code":400,"message":"test"}),
            _=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[MID],"from_cache":false,"is_permanent":true})),
        }
        wire_reply(&mut s, &w, m);
        assert!(matches!(outcome(&s, 1, g.token), Some(O::Unverified(_))));
        assert!(s.send_busy(CHAT));
        confirm(&mut s, 1, g.token);
        request(&mut s, 2);
        no_writes(&mut s);
        wire_reply(&mut s, &w, completed());
        assert!(matches!(outcome(&s, 1, g.token), Some(O::Unverified(_))));
    }
    let mut s = setup();
    request(&mut s, 1);
    let q = s
        .requests
        .iter()
        .find(|q| kind(q) == "getMessage")
        .unwrap()
        .clone();
    wire_reply(&mut s, &q, native());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextEditReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    no_writes(&mut s);
}
#[test]
fn queued_native_mutation_is_narrowly_owned_and_duplicate_dispatched_request_cannot_retry() {
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let q = s
        .requests
        .iter_mut()
        .find(|q| kind(q) == "editMessageText")
        .unwrap();
    q["message_id"] = json!(MID + (1 << 20));
    no_writes(&mut s);
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Rejected(_))));
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let q = physical(&mut s, "editMessageText");
    s.requests.push(q.clone());
    no_writes(&mut s);
    wire_reply(&mut s, &q, completed());
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));
}
#[test]
fn actual_updated_content_and_edit_date_wait_for_native_reply_and_protect_late_history() {
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let q = physical(&mut s, "editMessageText");
    s.view.fetching = true;
    s.consume(json!({"@type":"updateMessageContent","chat_id":CHAT,"message_id":MID,"new_content":completed()["content"]}));
    s.consume(json!({"@type":"updateMessageEdited","chat_id":CHAT,"message_id":MID,"edit_date":1700000001}));
    assert!(outcome(&s, 1, g.token).is_none());
    wire_reply(&mut s, &q, completed());
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));
    assert_eq!(s.view.edits[&MID].4, parse(&completed()["content"]["text"]));
    assert!(s.view.edits[&MID].2.is_some());
}

#[test]
fn exact_original_preview_policy_is_preserved_and_late_native_read_is_not_orphaned() {
    let mut m = native();
    m["content"]["link_preview_options"] = json!({"@type":"linkPreviewOptions","is_disabled":true,"url":"",
        "force_small_media":false,"force_large_media":false,"show_above_text":false});
    let mut s = setup_with(m.clone());
    request(&mut s, 1);
    let q = physical(&mut s, "getMessage");
    wire_reply(&mut s, &q, m.clone());
    let p = physical(&mut s, "getMessageProperties");
    wire_reply(&mut s, &p, rights());
    let g = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::TextEditReady { result: Ok(g), .. } => Some(g.clone()),
            _ => None,
        })
        .unwrap();
    confirm(&mut s, 1, g.token);
    let q = physical(&mut s, "getMessage");
    wire_reply(&mut s, &q, m.clone());
    let p = physical(&mut s, "getMessageProperties");
    wire_reply(&mut s, &p, rights());
    let w = physical(&mut s, "editMessageText");
    assert_eq!(
        w["input_message_content"]["link_preview_options"],
        m["content"]["link_preview_options"]
    );
    let mut result = completed();
    result["content"]["link_preview_options"] = m["content"]["link_preview_options"].clone();
    wire_reply(&mut s, &w, result);
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));

    let mut s = setup();
    request(&mut s, 1);
    let q = s
        .requests
        .iter()
        .find(|q| kind(q) == "getMessage")
        .unwrap()
        .clone();
    wire_reply(&mut s, &q, native());
    assert!(!s.requests.iter().any(|r| r["@extra"] == q["@extra"]));
}
#[test]
fn connection_revocation_prevents_wire_and_actual_timeout_keeps_exact_unknown_owner() {
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateWaitingForNetwork"}}));
    no_writes(&mut s);
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Rejected(_))));
    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let q = physical(&mut s, "editMessageText");
    s.tick_typing(std::time::Instant::now() + std::time::Duration::from_secs(46));
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    wire_reply(&mut s, &q, completed());
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Unverified(_))));
    confirm(&mut s, 1, g.token);
    no_writes(&mut s);
}

#[test]
fn exact_sticker_review_and_text_edit_share_native_reservation_both_directions() {
    use crate::sticker_picker::{Command as C, Permit};
    let open = |s: &mut State| {
        s.command(Command::StickerPicker(C::Open {
            chat_id: CHAT,
            generation: 1,
            permit: Permit::new(CHAT, 1),
        }))
    };
    let mut s = setup();
    assert_eq!(s.access.can_send_sticker(CHAT), Some(true));
    let g = grant(&mut s, 1);
    open(&mut s);
    assert!(!s.stickers.active());
    assert!(
        !s.requests
            .iter()
            .any(|q| kind(q) == "getInstalledStickerSets")
    );
    assert!(s.send_busy(CHAT));
    checked(&mut s, 1, g.token);
    let q = physical(&mut s, "editMessageText");
    wire_reply(&mut s, &q, completed());
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));

    let mut s = setup();
    open(&mut s);
    assert!(s.stickers.active() && s.send_busy(CHAT));
    request(&mut s, 1);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextEditReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    assert!(!s.text_edit.active());
    s.command(Command::StickerPicker(C::Close {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!s.stickers.active());
    let g = grant(&mut s, 2);
    assert!(!g.spans.is_empty());
}

#[test]
fn profile_switch_is_refused_until_the_exact_edit_owner_settles() {
    let mut s = setup();
    let g = grant(&mut s, 1);
    // Other fixture reads are settled independently. The live review alone
    // must block a profile switch even with an idle native request queue.
    s.pending.clear();
    s.requests.clear();
    assert!(s.text_edit.active());
    assert!(!s.profile_switch_ready());
    assert!(!s.approve_profile_switch(1));
    s.command(Command::CancelTextEdit {
        chat_id: CHAT,
        generation: 1,
    });
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Rejected(_))));
    assert!(!s.approve_profile_switch(1));
    assert!(s.approve_profile_switch(2));

    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let q = physical(&mut s, "editMessageText");
    assert!(!s.approve_profile_switch(1));
    s.command(Command::CancelTextEdit {
        chat_id: CHAT,
        generation: 1,
    });
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"error","code":400,"message":"fixture"}),
    );
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Unverified(_))));
    s.pending.clear();
    s.requests.clear();
    assert!(
        !s.approve_profile_switch(2),
        "unknown own native edit cannot be abandoned by local profile switch"
    );
    assert!(s.send_busy(CHAT));

    let mut s = setup();
    let g = grant(&mut s, 1);
    checked(&mut s, 1, g.token);
    let q = physical(&mut s, "editMessageText");
    wire_reply(&mut s, &q, completed());
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));
    s.pending.clear();
    s.requests.clear();
    assert!(
        s.approve_profile_switch(1),
        "exact native completion releases edit owner"
    );
}

#[test]
fn reviewed_rich_edit_revokes_exact_queued_note_content_before_native_dispatch() {
    use crate::{
        content_open::{Command as C, Event as E},
        video::{Metadata, Phase, Snapshot, VideoFrame},
        video_content::{Binding, Source, Tracker},
    };
    use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, time::Duration};
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let root = Temp(std::env::temp_dir().join(format!(
        "sedge-rich-note-{:032x}",
        u128::from_le_bytes(random)
    )));
    fs::DirBuilder::new().mode(0o700).create(&root.0).unwrap();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(root.0.join("files"))
        .unwrap();
    let path = root.0.join("files/synthetic-note.mp4");
    let bytes = include_bytes!("../tests/fixtures/synthetic-video-note.mp4");
    fs::write(&path, bytes).unwrap();
    let mut s = setup();
    s.options.data_dir = root.0.clone();
    let id = 6i64 << 20;
    s.consume(json!({"@type":"updateNewMessage","message":{"@type":"message","chat_id":CHAT,"id":id,"date":1700000001,"sender_id":{"@type":"messageSenderUser","user_id":456},"is_outgoing":false,"is_channel_post":false,"can_be_saved":true,"self_destruct_in":0.0,"ephemeral_message_id":0,"paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"media_album_id":"0","content":{"@type":"messageVideoNote","is_secret":false,"is_viewed":false,"video_note":{"@type":"videoNote","length":160,"duration":2,"video":{"@type":"file","id":77,"size":bytes.len(),"local":{"@type":"localFile","path":path,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}}}}}}));
    assert!(s.content_native_context().is_some());
    let sc = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ContentOpen(E::Context { scope: Some(sc) }) => Some(*sc),
            _ => None,
        })
        .unwrap();
    let source = Source::from_message(&s.view.rows[&id]).unwrap();
    let local = s.view.rows[&id].local_media.clone().unwrap();
    let binding = Binding::new(sc, source).unwrap();
    let mut tracker = Tracker::new(local, 77);
    let metadata = Metadata {
        width: 160,
        height: 160,
        duration_us: 2_000_000,
        audio_frames: None,
    };
    assert!(tracker.begin(binding.clone(), 0, metadata));
    // Actor-only witness fixture; actual native worker+GPUI paint tests
    // separately establish this sealed constructor's production entry.
    std::thread::sleep(Duration::from_millis(24));
    let proof = tracker
        .witness(
            Snapshot {
                phase: Phase::Playing,
                metadata,
                position_us: 100_000,
            },
            &VideoFrame {
                position_us: 100_000,
                pixels: vec![0; 160 * 160 * 4],
            },
        )
        .unwrap()
        .present()
        .unwrap();
    s.command(Command::ContentOpen(C::Viewed(proof.clone())));
    let old = dispatch(&mut s, "openMessageContent"); // unclaimed native request retained by its tag
    request(&mut s, 1);
    assert!(
        s.text_edit.busy(CHAT),
        "the actual selected rich edit is accepted"
    );
    assert!(s.content_native_context().is_none());
    assert!(!proof.binding().pending());
    assert!(!s.allow_native_content_dispatch(&old, std::time::Instant::now()));
    assert!(
        s.requests
            .iter()
            .any(|v| kind(v) == "getMessage" && v["message_id"] == MID)
    );
    assert!(!s.requests.iter().any(|v| kind(v) == "openMessageContent"));
    assert!(
        !s.view.rows[&id]
            .media
            .as_ref()
            .unwrap()
            .video_note()
            .unwrap()
            .viewed()
    );
}

#[test]
fn cyrillic_emoji_decomposed_combining_and_literal_markdown_are_exact_native_formatted_text() {
    // Ж and 🦀 (1+2 UTF-16 units), Cyrillic е plus decomposed acute
    // (2 units), and literal **ж** (5 units). The code entity is disjoint.
    // Neither NFC composition nor Markdown serialization is permitted.
    const MIXED: &str = "Ж🦀 е\u{0301} **ж**";
    let mut source = native();
    source["content"] = body(
        MIXED,
        vec![
            entity(0, 3, "textEntityTypeBold"),
            entity(4, 2, "textEntityTypeItalic"),
            entity(7, 5, "textEntityTypeCode"),
        ],
    );
    let mut s = setup_with(source.clone());
    request(&mut s, 1);
    let q = physical(&mut s, "getMessage");
    wire_reply(&mut s, &q, source.clone());
    let p = physical(&mut s, "getMessageProperties");
    wire_reply(&mut s, &p, rights());
    let g = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::TextEditReady {
                generation: 1,
                result: Ok(g),
                ..
            } => Some(g.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(g.text.as_bytes(), MIXED.as_bytes());
    assert_eq!(
        g.spans,
        vec![
            TextSpan {
                range: 0..6,
                kind: TextKind::Bold
            },
            TextSpan {
                range: 7..11,
                kind: TextKind::Italic
            },
            TextSpan {
                range: 12..18,
                kind: TextKind::Code
            },
        ]
    );
    let desired = vec![
        TextSpan {
            range: 12..18,
            kind: TextKind::Code,
        },
        TextSpan {
            range: 7..11,
            kind: TextKind::Italic,
        },
        TextSpan {
            range: 0..6,
            kind: TextKind::Underline,
        },
    ];
    s.command(Command::SaveTextEdit {
        chat_id: CHAT,
        message_id: MID,
        generation: 1,
        token: g.token,
        text: MIXED.into(),
        spans: desired,
    });
    let q = physical(&mut s, "getMessage");
    wire_reply(&mut s, &q, source.clone());
    let p = physical(&mut s, "getMessageProperties");
    wire_reply(&mut s, &p, rights());
    let w = physical(&mut s, "editMessageText");
    let mut actual = source;
    actual["edit_date"] = json!(1700000001);
    actual["content"] = body(
        MIXED,
        vec![
            entity(0, 3, "textEntityTypeUnderline"),
            entity(4, 2, "textEntityTypeItalic"),
            entity(7, 5, "textEntityTypeCode"),
        ],
    );
    assert_eq!(kind(&w["input_message_content"]["text"]), "formattedText");
    assert_eq!(
        w["input_message_content"]["text"],
        actual["content"]["text"]
    );
    assert!(!s.requests.iter().any(|r| matches!(
        kind(r),
        "getMarkdownText" | "parseMarkdown" | "parseTextEntities"
    )));
    wire_reply(&mut s, &w, actual);
    assert_eq!(outcome(&s, 1, g.token), Some(&O::Saved));
    assert_eq!(s.view.rows[&MID].text.as_bytes(), MIXED.as_bytes());
}

#[test]
fn fully_typed_nested_link_and_non_blockquote_code_are_read_only_never_stripped() {
    let mut link = native();
    // Valid native TextUrl payload with nested bold style is deliberately
    // not composable by this editor. It must not become plain text.
    link["content"] = body(
        TEXT,
        vec![
            json!({"@type":"textEntity","offset":0,"length":7,"type":{
            "@type":"textEntityTypeTextUrl","url":"https://example.invalid/reference"}}),
            entity(2, 5, "textEntityTypeBold"),
        ],
    );
    assert!(matches!(
        parse(&link["content"]["text"]),
        TextFormatting::Styled(_)
    ));
    for source in [
        link,
        {
            let mut m = native();
            m["content"] = body(
                TEXT,
                vec![
                    entity(0, 7, "textEntityTypeBold"),
                    entity(2, 5, "textEntityTypeCode"),
                ],
            );
            m
        },
        {
            let mut m = native();
            m["content"] = body(
                TEXT,
                vec![
                    entity(0, 7, "textEntityTypeCode"),
                    entity(2, 5, "textEntityTypeBold"),
                ],
            );
            m
        },
    ] {
        let mut s = setup_with(source.clone());
        let formatting = s.view.rows[&MID].formatting.clone();
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::MessageActions {
                chat_id: CHAT,
                message_id: MID,
                can_edit: false,
                ..
            }
        )));
        request(&mut s, 1);
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::TextEditReady {
                chat_id: CHAT,
                message_id: MID,
                generation: 1,
                result: Err(_)
            }
        )));
        s.command(Command::EditText {
            chat_id: CHAT,
            message_id: MID,
            text: "Would strip entities".into(),
        });
        no_writes(&mut s);
        assert_eq!(s.view.rows[&MID].text, TEXT);
        assert_eq!(s.view.rows[&MID].formatting, formatting);
    }

    // The same unsupported nesting is blocked when newly produced by a
    // user editing a supported source, before actual native dispatch.
    let mut s = setup();
    let g = grant(&mut s, 1);
    s.command(Command::SaveTextEdit {
        chat_id: CHAT,
        message_id: MID,
        generation: 1,
        token: g.token,
        text: TEXT.into(),
        spans: vec![
            TextSpan {
                range: 0..9,
                kind: TextKind::Bold,
            },
            TextSpan {
                range: 4..9,
                kind: TextKind::Code,
            },
        ],
    });
    no_writes(&mut s);
    assert!(matches!(outcome(&s, 1, g.token), Some(O::Rejected(_))));
}
