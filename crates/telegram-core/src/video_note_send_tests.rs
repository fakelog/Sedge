use super::*;
const NOTE: &[u8] = include_bytes!("../tests/fixtures/note-prepared.mp4");
const LATE: &[u8] = include_bytes!("../tests/fixtures/note-late-exterior.mp4");
fn allowed() -> Value {
    let mut c = chat(false);
    c["permissions"]["can_send_video_notes"] = json!(true);
    c
}
fn note_fixture(d: &Temp) -> (State, SelectedVideo) {
    let mut s = setup();
    s.options.data_dir = d.0.clone();
    s.consume(json!({"@type":"updateNewChat","chat":allowed()}));
    let p = d.0.join("note.mp4");
    fs::write(&p, NOTE).unwrap();
    let (proof, frame) = SelectedVideo::select_note(&p).unwrap();
    assert_eq!(proof.media_kind(), MediaKind::VideoNote);
    assert_eq!(frame.position_us, 0);
    assert_eq!(&frame.pixels[..4], &[0, 0, 0, 0]);
    let center = (32 * 64 + 32) * 4;
    assert!(frame.pixels[center] > 120 && frame.pixels[center + 3] == 255);
    assert_eq!(s.access.can_send_video(CHAT), Some(false));
    assert_eq!(s.access.can_send_video_note(CHAT), Some(true));
    (s, proof)
}
fn begin(s: &mut State, proof: SelectedVideo) -> (Permit, u64) {
    let p = Permit::new(CHAT, 1);
    s.command(Command::VideoUpload(V::Review {
        chat_id: CHAT,
        generation: 1,
        permit: p.clone(),
        video: proof,
    }));
    reply(s, "getChat", allowed());
    reply(s, "getBasicGroup", group());
    let token = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::VideoUpload(E::Ready {
                chat_id: CHAT,
                generation: 1,
                result: Ok(t),
            }) => Some(*t),
            _ => None,
        })
        .unwrap();
    assert!(p.is_allowed() && !s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    (p, token)
}
fn accept(s: &mut State, p: &Permit, token: u64, caption: &str) {
    s.command(Command::VideoUpload(V::Confirm {
        chat_id: CHAT,
        generation: 1,
        token,
        permit: p.clone(),
        caption: caption.into(),
    }));
}
fn stage(s: &mut State, p: &Permit, token: u64) {
    accept(s, p, token, "");
    reply(s, "getChat", allowed());
    reply(s, "getBasicGroup", group());
}
fn native_note(id: i64, token: u64, pending: bool) -> Value {
    let mut m = message(id, token, pending);
    m["is_channel_post"] = json!(false);
    m["is_paid_star_suggested_post"] = json!(false);
    m["is_paid_gram_suggested_post"] = json!(false);
    m["media_album_id"] = json!("0");
    m["paid_message_star_count"] = json!(0);
    let mut f = file();
    f["size"] = json!(NOTE.len());
    f["expected_size"] = json!(NOTE.len());
    m["content"] = json!({"@type":"messageVideoNote","is_viewed":false,"is_secret":false,
        "video_note":{"@type":"videoNote","length":64,"duration":2,"video":f}});
    m
}

#[test]
fn every_frame_is_checked_not_just_the_review_thumbnail() {
    let d = Temp::new();
    let (_s, note) = note_fixture(&d);
    let p = d.0.join("another.mp4");
    for rejected in [LATE, CLIP, OTHER] {
        fs::write(&p, rejected).unwrap();
        assert!(SelectedVideo::select_note(&p).is_err());
        assert!(
            SelectedVideo::select_mp4(&p).is_ok(),
            "still a real ordinary video"
        );
    }
    let same_note = NOTE.to_vec();
    fs::write(&p, &same_note).unwrap();
    assert_eq!(
        note.verified_stage(&p).unwrap().media_kind(),
        MediaKind::VideoNote
    );
    let mut swapped = same_note;
    swapped.extend_from_slice(b"\0\0\0\x0cfreeDIFF");
    fs::write(&p, swapped).unwrap();
    assert!(note.verified_stage(&p).is_err());
}
#[test]
fn explicit_note_uses_staged_data_no_caption_exact_pending_and_terminal() {
    let d = Temp::new();
    let (mut s, proof) = note_fixture(&d);
    let (p, t) = begin(&mut s, proof);
    stage(&mut s, &p, t);
    let q = physical_send(&mut s).unwrap();
    let c = &q["input_message_content"];
    let path = PathBuf::from(c["video_note"]["video_note"]["path"].as_str().unwrap());
    assert_ne!(path, d.0.join("note.mp4"));
    assert_eq!(fs::read(&path).unwrap(), NOTE);
    assert_eq!(
        c,
        &json!({"@type":"inputMessageVideoNote","video_note":{"@type":"inputVideoNote",
        "video_note":{"@type":"inputFileLocal","path":path},"thumbnail":null,"duration":2,"length":64},"self_destruct_type":null})
    );
    wire_reply(&mut s, &q, native_note(501, t, true));
    assert!(path.exists() && s.send_busy(CHAT) && outcome(&s, 1, t).is_none());
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":native_note(1<<20,t,false)}));
    assert!(matches!(outcome(&s, 1, t), Some(O::Sent)) && !path.exists() && !p.is_allowed());
    assert!(physical_send(&mut s).is_none());
}
#[test]
fn caption_missing_right_and_changed_native_request_cannot_start_note_upload() {
    let d = Temp::new();
    let (mut s, proof) = note_fixture(&d);
    let (p, t) = begin(&mut s, proof.clone());
    accept(&mut s, &p, t, "not a supported note caption");
    assert!(!p.is_allowed());
    assert!(matches!(outcome(&s, 1, t), Some(O::Rejected(_))));
    let (mut s, proof) = note_fixture(&d);
    let (p, t) = begin(&mut s, proof);
    accept(&mut s, &p, t, "");
    reply(&mut s, "getChat", chat(true)); // ordinary video only
    assert!(!p.is_allowed() && physical_send(&mut s).is_none());
    let (mut s, proof) = note_fixture(&d);
    let (p, t) = begin(&mut s, proof);
    stage(&mut s, &p, t);
    let raw = s
        .requests
        .iter_mut()
        .find(|q| q["@type"] == "sendMessage")
        .unwrap();
    raw["input_message_content"]["video_note"]["length"] = json!(1);
    assert!(physical_send(&mut s).is_none() && !p.is_allowed());
    assert!(matches!(outcome(&s, 1, t), Some(O::Rejected(_))));
    assert!(!s.allow_native_video_dispatch(
        &json!({"@type":"sendMessage","input_message_content":{"@type":"inputMessageVideoNote"}})
    ));
}
#[test]
fn different_media_or_file_cannot_claim_note_delivery() {
    for cross_media in [false, true] {
        let d = Temp::new();
        let (mut s, proof) = note_fixture(&d);
        let (p, t) = begin(&mut s, proof);
        stage(&mut s, &p, t);
        let q = physical_send(&mut s).unwrap();
        wire_reply(&mut s, &q, native_note(501, t, true));
        let mut m = native_note(1 << 20, t, false);
        if cross_media {
            m = message(1 << 20, t, false);
        } else {
            m["content"]["video_note"]["video"]["id"] = json!(41);
        }
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":m}));
        assert!(matches!(outcome(&s, 1, t), Some(O::Unverified(_))));
        assert!(s.send_busy(CHAT) && !p.is_allowed() && physical_send(&mut s).is_none());
    }
}
#[test]
fn private_note_requires_free_unrestricted_full_info_twice_and_live_updates() {
    let d = Temp::new();
    let (_, proof) = note_fixture(&d);
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    s.access.own(900);
    s.access.observe_person_own(900);
    let user = json!({"@type":"user","id":77,"first_name":"Fixture","last_name":"Sender",
        "have_access":true,"is_support":false,"is_contact":false,"type":{"@type":"userTypeRegular"},"usernames":null});
    let mut c = allowed();
    c["type"] = json!({"@type":"chatTypePrivate","user_id":77});
    s.consume(json!({"@type":"updateUser","user":user}));
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    s.command(Command::OpenChat(CHAT));
    let ok = json!({"@type":"canSendMessageToUserResultOk"});
    reply(&mut s, "canSendMessageToUser", ok.clone());
    let p = Permit::new(CHAT, 1);
    s.command(Command::VideoUpload(V::Review {
        chat_id: CHAT,
        generation: 1,
        permit: p.clone(),
        video: proof,
    }));
    let check = |s: &mut State| {
        reply(s, "getChat", c.clone());
        reply(s, "getUser", user.clone());
        reply(s, "canSendMessageToUser", ok.clone());
        reply(
            s,
            "getUserFullInfo",
            json!({"@type":"userFullInfo","has_restricted_voice_and_video_note_messages":false,"outgoing_paid_message_star_count":0}),
        );
    };
    check(&mut s);
    let t = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::VideoUpload(E::Ready { result: Ok(t), .. }) => Some(*t),
            _ => None,
        })
        .unwrap();
    accept(&mut s, &p, t, "");
    check(&mut s);
    assert!(queued(&s)["input_message_content"]["@type"] == "inputMessageVideoNote");
    s.consume(json!({"@type":"updateUserFullInfo","user_id":77,"user_full_info":{"@type":"userFullInfo","has_restricted_voice_and_video_note_messages":true,"outgoing_paid_message_star_count":0}}));
    assert!(!p.is_allowed() && physical_send(&mut s).is_none());
}

#[test]
fn early_note_terminal_cannot_resolve_a_different_pending_file_or_ephemeral_message() {
    for bad_lifetime in [false, true] {
        let d = Temp::new();
        let (mut s, proof) = note_fixture(&d);
        let (p, t) = begin(&mut s, proof);
        stage(&mut s, &p, t);
        let q = physical_send(&mut s).unwrap();
        let early = native_note(1 << 20, t, false);
        s.consume(
            json!({"@type":"updateMessageSendSucceeded","old_message_id":502,"message":early}),
        );
        assert!(s.send_busy(CHAT) && outcome(&s, 1, t).is_none());
        let mut pending = native_note(502, t, true);
        if bad_lifetime {
            pending["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
        } else {
            pending["content"]["video_note"]["video"]["id"] = json!(19);
        }
        wire_reply(&mut s, &q, pending);
        assert!(s.send_busy(CHAT) && matches!(outcome(&s, 1, t), Some(O::Unverified(_))));
        assert!(physical_send(&mut s).is_none());
    }
}
