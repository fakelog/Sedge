use super::*;
use crate::sticker_picker::{Command as C, Event as E, Outcome as O, Permit, Review};
const CHAT: i64 = 42;
const PACK: i64 = 123456789012345;
const STICKER: i64 = 991;
const FILE: i32 = 21;
fn chat(allowed: Option<bool>) -> Value {
    let mut c = json!({"@type":"chat","id":CHAT,"title":"Installed sticker fixture",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"block_list":null,"has_protected_content":false,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_documents":true,
            "can_send_photos":true,"can_send_other_messages":true},"positions":[]});
    if let Some(ok) = allowed {
        c["permissions"]["can_send_other_messages"] = json!(ok);
    } else {
        c["permissions"]
            .as_object_mut()
            .unwrap()
            .remove("can_send_other_messages");
    }
    c
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}})
}
fn setup(allowed: Option<bool>) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(allowed)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.command(Command::OpenChat(CHAT));
    s
}
fn file() -> Value {
    json!({"@type":"file","id":FILE,"size":512,"expected_size":512,
        "local":{"@type":"localFile","path":"","is_downloading_active":false,"is_downloading_completed":false,"can_be_downloaded":true},
        "remote":{"@type":"remoteFile","id":"Native_remote_ref","unique_id":"Stable_file_identity",
            "is_uploading_completed":true,"is_uploading_active":false}})
}
fn sticker(id: i64, f: Value) -> Value {
    json!({"@type":"sticker","id":id.to_string(),"set_id":PACK.to_string(),"width":32,"height":24,
        "emoji":"🦊","format":{"@type":"stickerFormatWebp"},"full_type":{"@type":"stickerFullTypeRegular"},"sticker":f})
}
fn info(id: i64) -> Value {
    json!({"@type":"stickerSetInfo","id":id.to_string(),"title":"Native pack","name":"fixture",
        "is_installed":true,"is_archived":false,"sticker_type":{"@type":"stickerTypeRegular"},"size":1,"covers":[]})
}
fn catalog() -> Value {
    json!({"@type":"stickerSets","total_count":1,"sets":[info(PACK)]})
}
fn pack(stickers: Vec<Value>) -> Value {
    json!({"@type":"stickerSet","id":PACK.to_string(),"title":"Native pack","name":"fixture",
        "is_installed":true,"is_archived":false,"sticker_type":{"@type":"stickerTypeRegular"},"stickers":stickers})
}
fn native_pack() -> Value {
    pack(vec![sticker(STICKER, file())])
}
fn command(s: &mut State, c: C) {
    s.command(Command::StickerPicker(c));
}
fn open(s: &mut State) -> Permit {
    let p = Permit::new(CHAT, 1);
    command(
        s,
        C::Open {
            chat_id: CHAT,
            generation: 1,
            permit: p.clone(),
        },
    );
    p
}
fn open_pack(s: &mut State, id: i64) {
    command(
        s,
        C::OpenPack {
            chat_id: CHAT,
            generation: 1,
            pack_id: id,
        },
    );
}
fn select(s: &mut State) -> Review {
    command(
        s,
        C::Review {
            chat_id: CHAT,
            generation: 1,
            pack_id: PACK,
            sticker_id: STICKER,
        },
    );
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::StickerPicker(E::Review { result: Ok(r), .. }) => Some(r.clone()),
            _ => None,
        })
        .expect("exact reviewed native sticker")
}
fn browse(s: &mut State, p: Value) -> (Permit, Review) {
    let lease = open(s);
    reply(s, "getInstalledStickerSets", catalog());
    open_pack(s, PACK);
    reply(s, "getStickerSet", p);
    (lease, select(s))
}
fn confirm(s: &mut State, p: &Permit, t: u64) {
    command(
        s,
        C::Confirm {
            chat_id: CHAT,
            generation: 1,
            token: t,
            permit: p.clone(),
        },
    );
}
fn complete_review(s: &mut State, p: &Permit, t: u64) {
    confirm(s, p, t);
    reply(s, "getInstalledStickerSets", catalog());
    reply(s, "getStickerSet", native_pack());
    reply(s, "getChat", chat(Some(true)));
    reply(s, "getBasicGroup", group());
}
fn count(s: &State, k: &str) -> usize {
    s.requests.iter().filter(|r| kind(r) == k).count()
}
fn physical(s: &mut State, k: &str) -> Option<Value> {
    while let Some(v) = s.next_native_request() {
        if kind(&v) == k {
            return Some(v);
        }
        assert!(!matches!(
            kind(&v),
            "downloadFile" | "sendMessage" | "sendMessageAlbum" | "openMessageContent"
        ));
    }
    None
}
fn physical_reply(s: &mut State, k: &str, v: Value) {
    let request = physical(s, k).expect("the exact native read must pass all physical guards");
    wire_reply(s, &request, v);
}
fn outcome(s: &State, t: u64) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::StickerPicker(E::Delivery { token, outcome, .. }) if *token == t => Some(outcome),
        _ => None,
    })
}
fn message(id: i64, sending: Value) -> Value {
    json!({"@type":"message","id":id,"chat_id":CHAT,"is_outgoing":true,"is_channel_post":false,
        "date":123,"topic_id":null,"scheduling_state":null,"sending_state":sending,
        "self_destruct_in":0.0,"ephemeral_message_id":0,"paid_message_star_count":0,"media_album_id":"0",
        "is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,
        "content":{"@type":"messageSticker","is_premium":false,"sticker":sticker(STICKER,file())}})
}
fn pending(t: u64) -> Value {
    message(
        505,
        json!({"@type":"messageSendingStatePending","sending_id":t}),
    )
}
fn success(old: i64, server: i64) -> Value {
    json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":message(server,Value::Null)})
}

#[test]
fn installed_pages_use_native_order_and_never_fetch_hidden_assets_or_undemonstrated_pack() {
    let mut s = setup(Some(true));
    let _ = open(&mut s);
    let sets: Vec<_> = (0..13).map(|i| info(PACK + i)).collect();
    reply(
        &mut s,
        "getInstalledStickerSets",
        json!({"@type":"stickerSets","total_count":13,"sets":sets}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::StickerPicker(E::Packs{result:Ok(p),..}))
        if p.rows.len()==12&&p.next==Some(12)&&p.total==13)
    );
    open_pack(&mut s, PACK + 12);
    assert_eq!(count(&s, "getStickerSet"), 0);
    command(
        &mut s,
        C::PagePacks {
            chat_id: CHAT,
            generation: 1,
            offset: 12,
        },
    );
    open_pack(&mut s, PACK + 12);
    let q = dispatch(&mut s, "getStickerSet");
    assert_eq!(q["set_id"], (PACK + 12).to_string());
    command(
        &mut s,
        C::PagePacks {
            chat_id: CHAT,
            generation: 1,
            offset: 0,
        },
    );
    // The old native set reply isn't current even if it arrives now.
    let n = s.events.len();
    wire_reply(&mut s, &q, native_pack());
    assert_eq!(s.events.len(), n);
    open_pack(&mut s, PACK);
    let mut animated = sticker(STICKER + 1, file());
    animated["format"] = json!({"@type":"stickerFormatTgs"});
    let mut premium = sticker(STICKER + 2, file());
    premium["full_type"]["premium_animation"] = file();
    let mut mask = sticker(STICKER + 3, file());
    mask["full_type"] = json!({"@type":"stickerFullTypeMask"});
    reply(
        &mut s,
        "getStickerSet",
        pack(vec![sticker(STICKER, file()), animated, premium, mask]),
    );
    assert!(
        matches!(s.events.back(),Some(Event::StickerPicker(E::Stickers{result:Ok(p),..}))
        if p.rows.len()==1&&p.native_count==4&&p.limited&&p.rows[0].emoji=="🦊")
    );
    assert_eq!(count(&s, "downloadFile"), 0);
    assert_eq!(count(&s, "sendMessage"), 0);
}

#[test]
fn explicit_metadata_review_uses_current_remote_file_id_and_only_exact_terminal_delivery() {
    let mut s = setup(Some(true));
    assert_eq!(s.access.can_send_sticker(CHAT), Some(true));
    let p = open(&mut s);
    physical_reply(&mut s, "getInstalledStickerSets", catalog());
    open_pack(&mut s, PACK);
    physical_reply(&mut s, "getStickerSet", native_pack());
    let r = select(&mut s);
    assert!(r.choice.sendable && r.cached.is_none());
    assert_eq!(r.choice.id, STICKER);
    assert_eq!(count(&s, "sendMessage"), 0);
    confirm(&mut s, &p, r.token);
    assert_eq!(outcome(&s, r.token), Some(&O::Submitting));
    assert_eq!(count(&s, "sendMessage"), 0);
    physical_reply(&mut s, "getInstalledStickerSets", catalog());
    physical_reply(&mut s, "getStickerSet", native_pack());
    physical_reply(&mut s, "getChat", chat(Some(true)));
    assert_eq!(count(&s, "sendMessage"), 0);
    physical_reply(&mut s, "getBasicGroup", group());
    let q = physical(&mut s, "sendMessage").unwrap();
    assert_eq!(
        q["input_message_content"],
        json!({"@type":"inputMessageSticker","sticker":{
        "@type":"inputSticker","sticker":{"@type":"inputFileId","id":FILE},"thumbnail":null,"width":32,"height":24},"emoji":"🦊"})
    );
    assert_eq!(q["options"]["sending_id"], r.token);
    assert_eq!(q["options"]["paid_message_star_count"], 0);
    assert_eq!(q["options"]["allow_paid_broadcast"], false);
    assert_eq!(
        q["options"]["update_order_of_installed_sticker_sets"],
        false
    );
    assert!(s.send_busy(CHAT));
    // Same sticker but wrong temporary message ID cannot settle this owner.
    s.consume(success(513, 2 << 20));
    wire_reply(&mut s, &q, pending(r.token));
    assert_eq!(outcome(&s, r.token), Some(&O::Pending));
    s.consume(success(505, 3 << 20));
    assert_eq!(
        outcome(&s, r.token),
        Some(&O::Delivered {
            message_id: 3 << 20
        })
    );
    assert!(!s.send_busy(CHAT));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::Sent { chat_id: CHAT } | Event::SendFailed { chat_id: CHAT, .. }
    )));
}

#[test]
fn absent_other_message_right_or_unverified_remote_remains_metadata_only() {
    for allowed in [Some(false), None] {
        let mut s = setup(allowed);
        let (p, r) = browse(&mut s, native_pack());
        assert!(!r.choice.sendable && r.explanation.is_some());
        confirm(&mut s, &p, r.token);
        assert_eq!(count(&s, "getInstalledStickerSets"), 0);
        assert_eq!(count(&s, "sendMessage"), 0);
    }
    for bad in ["url", "incomplete", "missing_unique", "remote_changed"] {
        let mut s = setup(Some(true));
        let mut f = file();
        match bad {
            "url" => f["remote"]["id"] = json!("https://example.invalid/sticker"),
            "incomplete" => f["remote"]["is_uploading_completed"] = json!(false),
            "missing_unique" => f["remote"]["unique_id"] = json!(""),
            "remote_changed" => f["size"] = json!(0),
            _ => unreachable!(),
        }
        let (p, r) = browse(&mut s, pack(vec![sticker(STICKER, f)]));
        assert!(!r.choice.sendable && r.explanation.is_some());
        confirm(&mut s, &p, r.token);
        assert_eq!(count(&s, "sendMessage"), 0);
        assert_eq!(count(&s, "downloadFile"), 0);
    }
}

#[test]
fn fresh_native_membership_and_current_remote_identity_and_permission_before_send() {
    for change in [
        "uninstalled",
        "source",
        "rights",
        "queued_pack_update",
        "queued_file_update",
        "queued_close",
    ] {
        let mut s = setup(Some(true));
        let (p, r) = browse(&mut s, native_pack());
        confirm(&mut s, &p, r.token);
        reply(&mut s, "getInstalledStickerSets", catalog());
        let mut current = native_pack();
        if change == "uninstalled" {
            current["is_installed"] = json!(false);
        }
        if change == "source" {
            current["stickers"][0]["sticker"]["remote"]["unique_id"] =
                json!("Different_file_identity");
        }
        reply(&mut s, "getStickerSet", current);
        if matches!(change, "uninstalled" | "source") {
            assert_eq!(count(&s, "sendMessage"), 0);
            assert!(matches!(outcome(&s, r.token), Some(O::Rejected(_))));
            continue;
        }
        reply(&mut s, "getChat", chat(Some(change != "rights")));
        if change == "rights" {
            assert!(matches!(outcome(&s, r.token), Some(O::Rejected(_))));
            continue;
        }
        reply(&mut s, "getBasicGroup", group());
        assert_eq!(count(&s, "sendMessage"), 1);
        match change{
            "queued_pack_update"=>s.consume(json!({"@type":"updateInstalledStickerSets","sticker_type":{"@type":"stickerTypeRegular"},"sticker_set_ids":[]})),
            "queued_file_update"=>{let mut f=file();f["remote"]["is_uploading_completed"]=json!(false);s.consume(json!({"@type":"updateFile","file":f}));},
            "queued_close"=>{p.revoke();command(&mut s,C::Close{chat_id:CHAT,generation:1});},
            _=>unreachable!(),
        }
        assert!(physical(&mut s, "sendMessage").is_none(), "{change}");
        assert!(
            matches!(outcome(&s, r.token), Some(O::Rejected(_))),
            "{change}"
        );
        assert!(!s.send_busy(CHAT), "{change}");
    }
}

#[test]
fn actual_first_catalog_update_and_same_native_installed_order_do_not_cancel_selection() {
    let mut s = setup(Some(true));
    let p = open(&mut s);
    let update = json!({"@type":"updateInstalledStickerSets","sticker_type":{"@type":"stickerTypeRegular"},"sticker_set_ids":[PACK.to_string()]});
    s.consume(update.clone());
    assert!(
        p.is_allowed(),
        "native first installed pack load must not cancel pending initial request"
    );
    reply(&mut s, "getInstalledStickerSets", catalog());
    open_pack(&mut s, PACK);
    reply(&mut s, "getStickerSet", native_pack());
    let r = select(&mut s);
    complete_review(&mut s, &p, r.token);
    s.consume(update);
    assert!(physical(&mut s, "sendMessage").is_some());
}

#[test]
fn physically_submitted_sticker_keeps_owner_across_navigation_and_unknown_never_retries() {
    let mut s = setup(Some(true));
    let (p, r) = browse(&mut s, native_pack());
    complete_review(&mut s, &p, r.token);
    let q = physical(&mut s, "sendMessage").unwrap();
    p.revoke();
    s.command(Command::OpenChat(99));
    assert!(s.send_busy(CHAT));
    let mut wrong = pending(r.token);
    wrong["content"]["sticker"]["sticker"]["remote"]["unique_id"] = json!("Wrong_native_identity");
    wire_reply(&mut s, &q, wrong);
    assert!(matches!(outcome(&s, r.token), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    assert_eq!(count(&s, "sendMessage"), 0);
    s.consume(success(505, 3 << 20));
    assert!(matches!(outcome(&s, r.token), Some(O::Unverified(_))));
    assert!(
        s.send_busy(CHAT),
        "unknown submission cannot be released by an unbound terminal"
    );
    // Presentation reads are settled in this fixture. The unresolved
    // physically handed-off sticker, not another request, blocks a profile
    // switch until its exact owner can settle.
    s.pending.clear();
    s.requests.clear();
    assert!(!s.profile_switch_ready());
    assert!(!s.approve_profile_switch(91));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::ProfileSwitchRejected { generation: 91, .. }))
    );
    assert!(s.send_busy(CHAT));
}

#[test]
fn actor_rejects_wrong_native_wire_owner_and_queued_file_id_rewrite() {
    let mut s = setup(Some(true));
    let (p, r) = browse(&mut s, native_pack());
    complete_review(&mut s, &p, r.token);
    s.requests
        .iter_mut()
        .find(|q| kind(q) == "sendMessage")
        .unwrap()["input_message_content"]["sticker"]["sticker"]["id"] = json!(99);
    assert!(physical(&mut s, "sendMessage").is_none());
    assert!(matches!(outcome(&s, r.token), Some(O::Rejected(_))));
    assert!(!s.send_busy(CHAT));
    assert!(!s.allow_native_sticker_dispatch(
        &json!({"@type":"getStickerSet","set_id":PACK.to_string()})
    ));
    assert!(!s.allow_native_sticker_dispatch(
        &json!({"@type":"sendMessage","input_message_content":{"@type":"inputMessageSticker"}})
    ));
}

#[cfg(unix)]
#[test]
fn only_selected_current_complete_private_cache_may_offer_actual_webp_preview() {
    use std::{fs, os::unix::fs::DirBuilderExt};
    let root = std::env::temp_dir().join(format!("sedge-sticker-cache-{}", std::process::id()));
    // Unique per test run, no user paths.
    let mut nonce = [0; 8];
    getrandom::fill(&mut nonce).unwrap();
    let root = root.with_extension(format!("{:016x}", u64::from_be_bytes(nonce)));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let files = root.join("files");
    fs::DirBuilder::new().mode(0o700).create(&files).unwrap();
    let path = files.join("synthetic.webp");
    // Original 32 × 24 lossless RGBA test pattern, encoded locally from
    // pixel(x,y) = (x,y,77, if x+y>5 {255} else {0}); no external media.
    // Keep the core's existing JPEG-only codec dependency unchanged.
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(
        "UklGRmQAAABXRUJQVlA4TFgAAAAvH8AFEE0QZNtsu7/2GSL6n/MtAILw/+1hIAQCSf50AwzT/3AAFtS2beRYn/bfOav8TkHbNix2uzNKAoIi/0ebgFAw55/wPpgBAA6wgAUsYI1cI3gJ9v8C"
    ).unwrap();
    fs::write(&path, &bytes).unwrap();
    let mut f = file();
    f["size"] = json!(bytes.len());
    f["expected_size"] = json!(bytes.len());
    f["local"]["path"] = json!(path);
    f["local"]["is_downloading_completed"] = json!(true);
    let mut s = setup(Some(true));
    s.options.data_dir = root.clone();
    let (_p, r) = browse(&mut s, pack(vec![sticker(STICKER, f)]));
    let cached = r.cached.unwrap();
    assert_eq!(
        cached
            .proof
            .read_verified(cached.file_id, 512 * 1024)
            .unwrap(),
        bytes
    );
    assert_eq!(count(&s, "downloadFile"), 0);
    assert_eq!(count(&s, "sendMessage"), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reviewed_private_sticker_never_spends_stars_when_fresh_recipient_verdict_changes() {
    let mut s = ready();
    s.access.own(900);
    s.access.observe_person_own(900);
    let user = json!({"@type":"user","id":77,"first_name":"Fixture","last_name":"Person",
        "have_access":true,"is_support":false,"is_contact":false,"type":{"@type":"userTypeRegular"}});
    let chat = json!({"@type":"chat","id":CHAT,"title":"Private fixture","type":{"@type":"chatTypePrivate","user_id":77},
        "block_list":null,"has_protected_content":false,"permissions":{"can_send_other_messages":true},"positions":[]});
    s.consume(json!({"@type":"updateUser","user":user}));
    s.consume(json!({"@type":"updateNewChat","chat":chat}));
    s.command(Command::OpenChat(CHAT));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert_eq!(s.access.can_send_sticker(CHAT), Some(true));
    let (p, r) = browse(&mut s, native_pack());
    assert!(r.choice.sendable);
    confirm(&mut s, &p, r.token);
    reply(&mut s, "getInstalledStickerSets", catalog());
    reply(&mut s, "getStickerSet", native_pack());
    reply(&mut s, "getChat", chat);
    reply(&mut s, "getUser", user);
    let q = dispatch(&mut s, "canSendMessageToUser");
    assert_eq!(q["only_local"], false);
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"canSendMessageToUserResultUserHasPaidMessages","outgoing_paid_message_star_count":4}),
    );
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(matches!(outcome(&s, r.token), Some(O::Rejected(_))));
}

#[test]
fn revoked_confirm_settles_ui_before_wire_without_rejecting_an_existing_native_owner() {
    let mut s = setup(Some(true));
    let (p, r) = browse(&mut s, native_pack());
    // The foreground UI enqueues Confirm, then closes before that command
    // reaches the actor. The lease is already atomically revoked.
    p.revoke();
    confirm(&mut s, &p, r.token);
    assert!(matches!(outcome(&s, r.token), Some(O::Rejected(_))));
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(!s.send_busy(CHAT));

    let mut s = setup(Some(true));
    let (p, r) = browse(&mut s, native_pack());
    complete_review(&mut s, &p, r.token);
    let q = physical(&mut s, "sendMessage").unwrap();
    confirm(&mut s, &p, r.token);
    assert_eq!(
        outcome(&s, r.token),
        Some(&O::Submitting),
        "duplicate must not reject the original wire owner"
    );
    assert!(s.send_busy(CHAT));
    assert_eq!(count(&s, "sendMessage"), 0);
    wire_reply(&mut s, &q, pending(r.token));
    assert_eq!(outcome(&s, r.token), Some(&O::Pending));
    s.consume(success(505, 3 << 20));
    assert_eq!(
        outcome(&s, r.token),
        Some(&O::Delivered {
            message_id: 3 << 20
        })
    );
}

#[test]
fn contextual_group_review_and_installed_picker_leave_existing_owner_intact() {
    let mut s = setup(Some(true));
    let permit = open(&mut s);
    s.command(Command::GroupInfo(crate::group_info::Command::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.stickers.active() && permit.is_allowed());
    assert!(!s.group_info_open());
    assert_eq!(count(&s, "getChat"), 0);
    command(
        &mut s,
        C::Close {
            chat_id: CHAT,
            generation: 1,
        },
    );
    s.command(Command::GroupInfo(crate::group_info::Command::Browse {
        chat_id: CHAT,
        generation: 2,
    }));
    assert!(s.group_info_open());
    let next = Permit::new(CHAT, 2);
    command(
        &mut s,
        C::Open {
            chat_id: CHAT,
            generation: 2,
            permit: next.clone(),
        },
    );
    assert!(!next.is_allowed());
    assert!(s.group_info_open());
    assert_eq!(count(&s, "getInstalledStickerSets"), 0);
}

#[test]
fn impossible_album_tag_cannot_settle_exact_singleton_sticker_owner() {
    let mut s = setup(Some(true));
    let (p, r) = browse(&mut s, native_pack());
    complete_review(&mut s, &p, r.token);
    let q = physical(&mut s, "sendMessage").unwrap();
    wire_reply(&mut s, &q, pending(r.token));
    assert_eq!(outcome(&s, r.token), Some(&O::Pending));
    let mut mixed = success(505, 3 << 20);
    mixed["message"]["media_album_id"] = json!("923");
    s.consume(mixed);
    assert!(matches!(outcome(&s, r.token), Some(O::Unverified(_))));
    assert!(s.send_busy(CHAT));
    // Only an exact later native terminal can settle the retained pending ID.
    s.consume(success(505, 3 << 20));
    assert_eq!(
        outcome(&s, r.token),
        Some(&O::Delivered {
            message_id: 3 << 20
        })
    );
    assert!(!s.send_busy(CHAT));
}
