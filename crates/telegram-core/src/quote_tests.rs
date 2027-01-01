//! Deterministic actor + physical mailbox tests. No external account or writes.
use super::*;
use crate::{
    TextDeliveryOutcome as O,
    quote::{Command as C, Event as E, Permit as QuotePermit, Target},
};
const CHAT: i64 = 42;
const MID: i64 = 5 << 20;
const SOURCE: &str = "🍎tap tap";
fn t() -> Target {
    Target {
        chat: CHAT,
        message: MID,
        generation: 1,
    }
}
fn source() -> Value {
    json!({"@type":"message","chat_id":CHAT,"id":MID,"sender_id":{"@type":"messageSenderUser","user_id":47},
    "is_outgoing":false,"is_channel_post":false,"can_be_saved":true,"date":123,"edit_date":0,
    "self_destruct_in":0.0,"ephemeral_message_id":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"paid_message_star_count":0,
    "content":{"@type":"messageText","text":{"@type":"formattedText","text":SOURCE,"entities":[{"@type":"textEntity","offset":6,"length":3,"type":{"@type":"textEntityTypeBold"}}]}}})
}
fn props() -> Value {
    json!({"@type":"messageProperties","can_be_replied":true,"can_be_copied":true,"can_be_saved":true,"has_protected_content_by_current_user":false,"has_protected_content_by_other_user":false})
}
fn chat() -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Fixture","type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"block_list":null,"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_other_messages":true}})
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}})
}
fn physical(s: &mut State, ty: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        if kind(&q) == ty {
            return q;
        }
    }
    panic!("missing {ty}")
}
fn setup(v: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat()}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.command(Command::OpenChat(CHAT));
    let q = physical(&mut s, "openChat");
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    history(&mut s, vec![v]);
    s.command(Command::SelectMessage {
        chat_id: CHAT,
        message_id: MID,
    });
    if s.view.rows.contains_key(&MID) {
        let q = physical(&mut s, "getMessageProperties");
        wire_reply(&mut s, &q, props());
    } else {
        assert!(
            s.requests.iter().all(|q| kind(q) != "getMessageProperties"),
            "hidden scoped messages have no action panel at all"
        );
    }
    s
}
fn open_with_permit(s: &mut State, permit: QuotePermit) -> u64 {
    s.command(Command::Quote(C::Open {
        target: t(),
        permit,
    }));
    reads(s, props(), source());
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Quote(E::Ready {
                target,
                token,
                text,
                max,
            }) if *target == t() && text == SOURCE && *max == 3 => Some(*token),
            _ => None,
        })
        .expect("typed grant")
}
fn open(s: &mut State) -> u64 {
    open_with_permit(s, QuotePermit::new(t()))
}
fn reads(s: &mut State, rights: Value, src: Value) {
    let q = physical(s, "getOption");
    assert_eq!(q["name"], "message_reply_quote_length_max");
    wire_reply(s, &q, json!({"@type":"optionValueInteger","value":"3"}));
    reply(s, "getMessageProperties", rights);
    if s.requests.iter().any(|v| kind(v) == "getMessage") {
        reply(s, "getMessage", src)
    }
}
fn submit(s: &mut State, token: u64) {
    s.command(Command::Quote(C::Confirm {
        target: t(),
        token,
        range: 8..11,
        reply: "Agreed.".into(),
    }));
}
fn checked(s: &mut State, token: u64) {
    submit(s, token);
    reply(s, "getChat", chat());
    reply(s, "getBasicGroup", group());
    reads(s, props(), source());
}
fn result(s: &State) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Quote(E::Result { target, outcome }) if *target == t() => Some(outcome),
        _ => None,
    })
}
fn no_send(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert_ne!(kind(&q), "sendMessage");
    }
}
fn sent(wire: &Value, id: i64, pending: bool) -> Value {
    let mut m = raw(CHAT, id, "Agreed.");
    m["is_outgoing"] = json!(true);
    let mut q = wire["reply_to"]["quote"].clone();
    q["@type"] = json!("textQuote");
    q["is_manual"] = json!(true);
    m["reply_to"] = json!({"@type":"messageReplyToMessage","chat_id":CHAT,"message_id":MID,"quote":q,"checklist_task_id":0,"poll_option_id":""});
    if pending {
        m["sending_state"] =
            json!({"@type":"messageSendingStatePending","sending_id":wire["options"]["sending_id"]})
    }
    m
}
#[test]
fn quote_actual_slice_repeated_text_unicode_and_clipped_entities() {
    let s = crate::quote::Source::read(&source()).unwrap();
    let first = s.selected(4..7, 3).unwrap();
    let second = s.selected(8..11, 3).unwrap();
    assert_eq!(first["position"], 2);
    assert_eq!(second["position"], 6);
    assert_eq!(second["text"]["text"], "tap");
    assert_eq!(first["text"]["entities"], json!([]));
    let part = s.selected(9..11, 2).unwrap();
    assert_eq!(part["text"]["entities"][0]["offset"], 0);
    assert_eq!(part["text"]["entities"][0]["length"], 2);
    for r in [1..4, 0..0, 7..11, 8..12, 0..7] {
        assert!(s.selected(r, 3).is_none());
    }
}
#[test]
fn quote_protected_hidden_scheduled_and_unsupported_never_offer_source() {
    let mut examples = vec![];
    for (key, value) in [
        ("can_be_saved", json!(false)),
        ("ephemeral_message_id", json!(8)),
        ("topic_id", json!({"@type":"messageTopicForum"})),
        (
            "self_destruct_type",
            json!({"@type":"messageSelfDestructTypeImmediately"}),
        ),
        ("paid_message_star_count", json!(1)),
        ("sending_state", json!({})),
        ("restriction_info", json!({})),
    ] {
        let mut v = source();
        v[key] = value;
        examples.push(v);
    }
    for ty in [
        "textEntityTypeSpoiler",
        "textEntityTypeTextUrl",
        "textEntityTypeCustomEmoji",
        "futureType",
    ] {
        let mut v = source();
        v["content"]["text"]["entities"][0]["type"]["@type"] = json!(ty);
        examples.push(v);
    }
    for v in examples {
        assert!(crate::quote::Source::read(&v).is_none());
        let mut s = setup(v);
        s.command(Command::Quote(C::Open {
            target: t(),
            permit: QuotePermit::new(t()),
        }));
        assert!(matches!(result(&s), Some(O::Rejected(_))));
        assert!(s.requests.iter().all(|r| kind(r) != "getOption"));
    }
}
#[test]
fn quote_requires_fresh_source_protection_and_double_read_at_confirm() {
    for fail_right in [true, false] {
        let mut s = setup(source());
        let tok = open(&mut s);
        submit(&mut s, tok);
        reply(&mut s, "getChat", chat());
        reply(&mut s, "getBasicGroup", group());
        let mut p = props();
        let mut v = source();
        if fail_right {
            p["has_protected_content_by_other_user"] = json!(true)
        } else {
            v["edit_date"] = json!(42)
        }
        reads(&mut s, p, v);
        assert!(matches!(result(&s), Some(O::Rejected(_))));
        no_send(&mut s);
    }
}
#[test]
fn quote_once_only_same_chat_native_terminal_no_ordinary_draft_events() {
    let mut s = setup(source());
    let token = open(&mut s);
    checked(&mut s, token);
    submit(&mut s, token);
    let w = physical(&mut s, "sendMessage");
    assert_eq!(w["reply_to"]["quote"]["position"], 6);
    assert_eq!(w["reply_to"]["message_id"], MID);
    assert_eq!(w["input_message_content"]["clear_draft"], false);
    assert_eq!(w["options"]["paid_message_star_count"], 0);
    let old = 72;
    let native = sent(&w, old, true);
    wire_reply(&mut s, &w, native);
    assert!(result(&s).is_none() && s.send_busy(CHAT));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":sent(&w,8<<20,false)}));
    assert_eq!(result(&s), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
    submit(&mut s, token);
    no_send(&mut s);
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::Sent { .. } | Event::SendFailed { .. } | Event::TextDeliveryResult { .. }
    )));
}
#[test]
fn quote_tampered_native_wire_never_dispatches() {
    let mut s = setup(source());
    let token = open(&mut s);
    checked(&mut s, token);
    let w = s
        .requests
        .iter_mut()
        .find(|r| kind(r) == "sendMessage")
        .unwrap();
    w["reply_to"]["quote"]["position"] = json!(2);
    no_send(&mut s);
    assert!(matches!(result(&s), Some(O::Rejected(_))));
}
#[test]
fn quote_unknown_terminal_retains_owner_and_blocks_replay() {
    let mut s = setup(source());
    let tok = open(&mut s);
    checked(&mut s, tok);
    let w = physical(&mut s, "sendMessage");
    let mut v = sent(&w, 9 << 20, false);
    v["reply_to"]["quote"]["is_manual"] = json!(false);
    wire_reply(&mut s, &w, v);
    assert!(matches!(result(&s), Some(O::Unverified(_))) && s.send_busy(CHAT));
    assert!(!s.profile_switch_ready());
    submit(&mut s, tok);
    s.command(Command::Quote(C::Cancel(t())));
    no_send(&mut s);
    assert!(s.send_busy(CHAT));
}
#[test]
fn quote_limit_invalidates_without_fallback_or_substring_search() {
    let mut s = setup(source());
    let tok = open(&mut s);
    submit(&mut s, tok);
    reply(&mut s, "getChat", chat());
    reply(&mut s, "getBasicGroup", group());
    reply(
        &mut s,
        "getOption",
        json!({"@type":"optionValueInteger","value":"2"}),
    );
    no_send(&mut s);
    assert!(matches!(result(&s), Some(O::Rejected(_))));
}
#[test]
fn quote_selection_revision_and_closed_review_revoke_queued_reply() {
    for cancel in [true, false] {
        let mut s = setup(source());
        let tok = open(&mut s);
        checked(&mut s, tok);
        if cancel {
            s.command(Command::Quote(C::Cancel(t())))
        } else {
            s.consume(json!({"@type":"updateMessageEdited","chat_id":CHAT,"message_id":MID,"edit_date":177}));
        }
        no_send(&mut s);
        assert!(matches!(result(&s), Some(O::Rejected(_))));
    }
}

#[test]
fn quote_confirm_cannot_start_after_limit_but_before_explicit_native_grant() {
    let mut s = setup(source());
    s.command(Command::Quote(C::Open {
        target: t(),
        permit: QuotePermit::new(t()),
    }));
    let q = physical(&mut s, "getOption");
    let token = q["@extra"].as_str().unwrap().parse::<u64>().unwrap() - 1;
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"optionValueInteger","value":"3"}),
    );
    submit(&mut s, token);
    assert!(
        s.requests
            .iter()
            .all(|q| kind(q) != "getChat" && kind(q) != "sendMessage")
    );
    reply(&mut s, "getMessageProperties", props());
    reply(&mut s, "getMessage", source());
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::Quote(E::Ready{token:actual,..}) if *actual==token))
    );
}

#[test]
fn a_quote_body_without_its_native_owner_is_not_a_plain_send() {
    let mut s = setup(source());
    s.command(Command::Quote(C::Open {
        target: t(),
        permit: QuotePermit::new(t()),
    }));
    let option = s
        .requests
        .iter()
        .find(|q| q["name"] == "message_reply_quote_length_max")
        .unwrap()
        .clone();
    let bare = json!({"@type":"sendMessage","chat_id":CHAT,"reply_to":{"@type":"inputMessageReplyToMessage","message_id":MID,"quote":{"@type":"inputTextQuote"}}});
    s.requests.push(bare.clone());
    let mut no_owner = bare.clone();
    no_owner["@extra"] = json!("999999999");
    s.requests.push(no_owner);
    let mut wrong_owner = bare;
    wrong_owner["@extra"] = option["@extra"].clone();
    *s.requests
        .iter_mut()
        .find(|q| q["@extra"] == option["@extra"])
        .unwrap() = wrong_owner;
    no_send(&mut s);
    assert!(matches!(result(&s), Some(O::Rejected(_))));
}

#[cfg(all(unix, feature = "native-video"))]
mod reviewed_note_interop {
    use super::*;
    use crate::{
        media::{MediaKind, SelectedVideo},
        video_upload::{Command as V, Event as VE, Outcome as VO, Permit},
    };
    use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).unwrap();
            let p = std::env::temp_dir().join(format!(
                "sedge-quote-note-{:032x}",
                u128::from_le_bytes(random)
            ));
            fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn with_note(d: &Scratch) -> (State, SelectedVideo) {
        let mut s = setup(source());
        s.options.data_dir = d.0.clone();
        s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":note_chat()["permissions"]}));
        let path = d.0.join("prepared.mp4");
        fs::write(&path, include_bytes!("../tests/fixtures/note-prepared.mp4")).unwrap();
        let (proof, _) = SelectedVideo::select_note(&path).unwrap();
        assert_eq!(proof.media_kind(), MediaKind::VideoNote);
        assert_eq!(s.access.can_send_video_note(CHAT), Some(true));
        (s, proof)
    }
    fn note_chat() -> Value {
        let mut c = chat();
        c["permissions"]["can_send_video_notes"] = json!(true);
        c
    }
    fn try_note(s: &mut State, proof: SelectedVideo, generation: u64) -> Permit {
        let permit = Permit::new(CHAT, generation);
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation,
            permit: permit.clone(),
            video: proof,
        }));
        permit
    }
    fn physical_reply(s: &mut State, method: &str, v: Value) {
        let q = physical(s, method);
        wire_reply(s, &q, v);
    }
    fn note_ready(s: &mut State, g: u64) -> u64 {
        physical_reply(s, "getChat", note_chat());
        physical_reply(s, "getBasicGroup", group());
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::VideoUpload(VE::Ready {
                    chat_id: CHAT,
                    generation,
                    result: Ok(t),
                }) if *generation == g => Some(*t),
                _ => None,
            })
            .expect("exact note grant")
    }
    fn note_stage(s: &mut State, p: &Permit, g: u64, t: u64) {
        s.command(Command::VideoUpload(V::Confirm {
            chat_id: CHAT,
            generation: g,
            token: t,
            permit: p.clone(),
            caption: String::new(),
        }));
        physical_reply(s, "getChat", note_chat());
        physical_reply(s, "getBasicGroup", group());
    }
    fn queued_path(s: &State) -> PathBuf {
        let q = s
            .requests
            .iter()
            .find(|q| kind(q) == "sendMessage")
            .expect("queued native note");
        assert_eq!(kind(&q["input_message_content"]), "inputMessageVideoNote");
        assert!(q["reply_to"].is_null());
        PathBuf::from(
            q["input_message_content"]["video_note"]["video_note"]["path"]
                .as_str()
                .unwrap(),
        )
    }
    fn quote_rejected(s: &mut State, generation: u64) {
        let k = Target { generation, ..t() };
        s.command(Command::Quote(C::Open {
            target: k,
            permit: QuotePermit::new(k),
        }));
        assert!(s.events.iter().any(
            |e| matches!(e,Event::Quote(E::Result{target,outcome:O::Rejected(_)})if *target==k)
        ));
    }
    #[test]
    fn selected_quote_and_prepared_note_preserve_exclusive_review_queued_and_native_owners() {
        let d = Scratch::new();
        let (mut s, proof) = with_note(&d);
        let tok = open(&mut s);
        let denied = try_note(&mut s, proof.clone(), 1);
        assert!(!denied.is_allowed());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(VE::Ready {
                generation: 1,
                result: Err(_),
                ..
            })
        )));
        submit(&mut s, tok);
        physical_reply(&mut s, "getChat", note_chat());
        physical_reply(&mut s, "getBasicGroup", group());
        physical_reply(
            &mut s,
            "getOption",
            json!({"@type":"optionValueInteger","value":"3"}),
        );
        physical_reply(&mut s, "getMessageProperties", props());
        physical_reply(&mut s, "getMessage", source());
        let denied = try_note(&mut s, proof.clone(), 2);
        assert!(!denied.is_allowed());
        let wire = physical(&mut s, "sendMessage");
        assert_eq!(wire["reply_to"]["quote"]["position"], 6);
        assert_eq!(wire["input_message_content"]["clear_draft"], false);
        let denied = try_note(&mut s, proof.clone(), 3);
        assert!(!denied.is_allowed());
        wire_reply(&mut s, &wire, sent(&wire, 72, true));
        assert!(s.send_busy(CHAT) && result(&s).is_none());
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":72,"message":sent(&wire,8<<20,false)}));
        assert_eq!(result(&s), Some(&O::Sent));
        assert!(!s.send_busy(CHAT));
        let note = try_note(&mut s, proof, 4);
        assert!(note.is_allowed());
        quote_rejected(&mut s, 2);
        let nt = note_ready(&mut s, 4);
        note_stage(&mut s, &note, 4, nt);
        let stage = queued_path(&s);
        assert!(stage.exists());
        quote_rejected(&mut s, 3);
        assert!(note.is_allowed() && stage.exists());
        let wire = physical(&mut s, "sendMessage");
        assert_eq!(
            kind(&wire["input_message_content"]),
            "inputMessageVideoNote"
        );
        quote_rejected(&mut s, 4);
        assert!(note.is_allowed() && stage.exists() && s.send_busy(CHAT));
        wire_reply(&mut s, &wire, json!({"@type":"ok"})); // not a verified native message
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(VE::Result {
                generation: 4,
                outcome: VO::Unverified(_),
                ..
            })
        )));
        quote_rejected(&mut s, 5);
        assert!(stage.exists() && s.send_busy(CHAT));
        no_send(&mut s);
        authorize(&mut s, "authorizationStateClosed");
        assert!(!stage.exists());
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::Sent { .. } | Event::SendFailed { .. } | Event::TextDeliveryResult { .. }
        )));
    }
    #[test]
    fn malformed_note_with_foreign_quote_envelope_retires_exact_unwired_note_owner() {
        let d = Scratch::new();
        let (mut s, proof) = with_note(&d);
        let p = try_note(&mut s, proof, 1);
        let nt = note_ready(&mut s, 1);
        note_stage(&mut s, &p, 1, nt);
        let stage = queued_path(&s);
        s.requests
            .iter_mut()
            .find(|q| kind(q) == "sendMessage")
            .unwrap()["reply_to"] = json!({"@type":"inputMessageReplyToMessage","message_id":MID,"quote":{"@type":"inputTextQuote","text":{"@type":"formattedText","text":"tap","entities":[]},"position":2},"checklist_task_id":0,"poll_option_id":""});
        no_send(&mut s);
        assert!(
            !p.is_allowed() && !stage.exists() && !s.send_busy(CHAT),
            "the note's typed owner must release its exact unsent staged file and lease"
        );
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(VE::Result {
                generation: 1,
                outcome: VO::Rejected(_),
                ..
            })
        )));
    }
}

#[test]
fn revoked_quote_lease_is_a_physical_barrier_even_without_cancel_and_preserves_native_owner() {
    let mut s = setup(source());
    let expired = QuotePermit::new(t());
    expired.revoke();
    s.command(Command::Quote(C::Open {
        target: t(),
        permit: expired,
    }));
    assert!(matches!(result(&s), Some(O::Rejected(_))));
    assert!(!s.requests.iter().any(|q| kind(q) == "getOption"));

    let mut s = setup(source());
    let permit = QuotePermit::new(t());
    s.command(Command::Quote(C::Open {
        target: t(),
        permit: permit.clone(),
    }));
    let option = physical(&mut s, "getOption");
    permit.revoke(); // no Cancel reaches the bounded command channel
    wire_reply(
        &mut s,
        &option,
        json!({"@type":"optionValueInteger","value":"3"}),
    );
    assert!(matches!(result(&s), Some(O::Rejected(_))));
    assert!(
        !s.requests
            .iter()
            .any(|q| matches!(kind(q), "getMessageProperties" | "getMessage"))
    );
    no_send(&mut s);

    let mut s = setup(source());
    let permit = QuotePermit::new(t());
    let token = open_with_permit(&mut s, permit.clone());
    // A duplicate callback with another permit cannot revoke the current owner.
    let other = QuotePermit::new(t());
    s.command(Command::Quote(C::Open {
        target: t(),
        permit: other.clone(),
    }));
    assert!(!other.active() && permit.active());
    checked(&mut s, token);
    permit.revoke();
    no_send(&mut s);
    assert!(!s.send_busy(CHAT));
    assert!(matches!(result(&s), Some(O::Rejected(_))));

    let mut s = setup(source());
    let permit = QuotePermit::new(t());
    let token = open_with_permit(&mut s, permit.clone());
    checked(&mut s, token);
    let wire = physical(&mut s, "sendMessage");
    // A replay of the exact already-drained raw envelope must not retire
    // the genuine native response owner, even though no second wire is sent.
    s.requests.push(wire.clone());
    no_send(&mut s);
    assert!(s.send_busy(CHAT) && result(&s).is_none());
    assert!(
        s.pending
            .contains_key(&wire["@extra"].as_str().unwrap().parse::<u64>().unwrap())
    );
    permit.revoke(); // physically drained native operation retains exact owner
    wire_reply(&mut s, &wire, sent(&wire, 72, true));
    assert!(result(&s).is_none() && s.send_busy(CHAT));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":72,"message":sent(&wire,8<<20,false)}));
    assert_eq!(result(&s), Some(&O::Sent));
    assert!(!s.send_busy(CHAT));
    no_send(&mut s);
}
