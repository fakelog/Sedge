use super::*;
use crate::{
    media::MediaAttachment,
    received_album::{AlbumMembership, AlbumSender},
};
const CHAT: i64 = 42;
const GROUP: i64 = -8400000000000000000;
fn mid(n: i64) -> i64 {
    n << 20
}
fn raw(n: i64, file_id: i32) -> Value {
    let photo = json!({"@type":"photo","sizes":[{"@type":"photoSize","type":"x","width":320,"height":180,"progressive_sizes":[],
        "photo":{"@type":"file","id":file_id,"size":2048,"expected_size":2048,
            "local":{"@type":"localFile","can_be_downloaded":true,"is_downloading_completed":false},
            "remote":{"@type":"remoteFile","id":"opaque","unique_id":"fixture"}}}]});
    let content = json!({"@type":"messagePhoto","video":null,"is_secret":false,"has_spoiler":false,
        "caption":{"@type":"formattedText","text":"Fixture JPEG","entities":[]},"photo":photo});
    json!({"@type":"message","id":mid(n),"chat_id":CHAT,"sender_id":{"@type":"messageSenderUser","user_id":77},
        "date":1798688000,"is_outgoing":false,"is_channel_post":false,"sending_state":null,"scheduling_state":null,
        "topic_id":null,"can_be_saved":true,"self_destruct_type":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
        "restriction_info":null,"suggested_post_info":null,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"paid_message_star_count":0,
        "media_album_id":GROUP.to_string(),"content":content})
}
fn member(raw: &Value) -> Option<AlbumMembership> {
    let a = MediaAttachment::from_message(raw);
    AlbumMembership::from_message(raw, a.as_ref())
}
fn setup() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":CHAT,"title":"Album fixture",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"has_protected_content":false,"block_list":null,
        "permissions":{"can_send_basic_messages":true,"can_send_photos":true},"positions":[]}}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"status":{"@type":"chatMemberStatusMember"},"is_active":true}}));
    s.command(Command::OpenChat(CHAT));
    s
}
#[test]
fn actual_native_signed_album_identity_and_sender_without_codec_or_count_guess() {
    let raw = raw(3, 61);
    let a = member(&raw).unwrap();
    assert_eq!(a.id(), GROUP);
    assert_eq!(a.sender(), Some(AlbumSender::User(77)));
    assert!(a.can_group_photo());
    let other = MediaAttachment::from_message(&self::raw(4, 62)).unwrap();
    assert!(
        AlbumMembership::from_message(&raw, Some(&other)).is_some_and(|m| !m.can_group_photo())
    );
    let mut numeric = raw.clone();
    numeric["media_album_id"] = json!(GROUP);
    assert_eq!(member(&numeric), Some(a.clone()));
    let mut changed = raw.clone();
    changed["sender_id"] = json!({"@type":"messageSenderChat","chat_id":-100100});
    assert_eq!(
        member(&changed).unwrap().sender(),
        Some(AlbumSender::Chat(-100100))
    );
    for value in [
        json!("0"),
        json!(0),
        json!("not-a-number"),
        json!("9223372036854775808"),
        json!(12.5),
        Value::Null,
    ] {
        let mut invalid = raw.clone();
        invalid["media_album_id"] = value;
        assert!(member(&invalid).is_none());
    }
    let mut omitted = raw.clone();
    omitted.as_object_mut().unwrap().remove("media_album_id");
    assert!(member(&omitted).is_none());
    let mut absent_nulls = raw.clone();
    for field in [
        "topic_id",
        "scheduling_state",
        "sending_state",
        "self_destruct_type",
        "restriction_info",
        "suggested_post_info",
    ] {
        absent_nulls.as_object_mut().unwrap().remove(field);
    }
    absent_nulls["content"]
        .as_object_mut()
        .unwrap()
        .remove("video");
    assert_eq!(member(&absent_nulls), Some(a));
}
#[test]
fn received_album_membership_blocks_mixed_secret_ephemeral_protected_paid_and_unknown_native_facts()
{
    let ordinary = raw(3, 61);
    for variant in [
        "video",
        "document",
        "live-photo",
        "spoiler",
        "secret",
        "missing-secret",
        "missing-spoiler",
        "paid",
        "paid-suggested",
        "channel",
        "own",
        "topic",
        "ephemeral",
        "destruct",
        "protected",
        "unknown-sender",
        "restriction",
        "missing-lifetime",
    ] {
        let mut r = ordinary.clone();
        match variant {
            "video" => r["content"] = json!({"@type":"messageVideo"}),
            "document" => r["content"] = json!({"@type":"messageDocument"}),
            "live-photo" => r["content"]["video"] = json!({"@type":"video"}),
            "spoiler" => r["content"]["has_spoiler"] = json!(true),
            "secret" => r["content"]["is_secret"] = json!(true),
            "missing-secret" => {
                r["content"].as_object_mut().unwrap().remove("is_secret");
            }
            "missing-spoiler" => {
                r["content"].as_object_mut().unwrap().remove("has_spoiler");
            }
            "paid" => r["paid_message_star_count"] = json!(1),
            "paid-suggested" => r["is_paid_star_suggested_post"] = json!(true),
            "channel" => r["is_channel_post"] = json!(true),
            "own" => r["is_outgoing"] = json!(true),
            "topic" => r["topic_id"] = json!({"@type":"messageTopicThread","message_thread_id":12}),
            "ephemeral" => r["ephemeral_message_id"] = json!(1),
            "destruct" => r["self_destruct_in"] = json!(1.0),
            "protected" => r["can_be_saved"] = json!(false),
            "unknown-sender" => r["sender_id"] = json!({"@type":"unknownSender"}),
            "restriction" => r["restriction_info"] = json!({"@type":"restrictionInfo"}),
            "missing-lifetime" => {
                r.as_object_mut().unwrap().remove("self_destruct_in");
            }
            _ => unreachable!(),
        };
        assert!(
            member(&r).is_some_and(|a| a.id() == GROUP && !a.can_group_photo()),
            "{variant} must remain only a non-groupable witness"
        );
    }
    let mut pending = ordinary.clone();
    pending["id"] = json!(505);
    pending["sending_state"] = json!({"@type":"messageSendingStatePending","sending_id":4});
    assert!(member(&pending).is_none());
    let mut scheduled = ordinary;
    scheduled["scheduling_state"] = json!({"@type":"messageSchedulingStateSendAtDate","send_date":2000000000,"repeat_period":0});
    assert!(member(&scheduled).is_none());
}
#[test]
fn actual_history_partial_native_rows_keep_individual_album_ids_and_never_fetch_or_open_album() {
    let mut s = setup();
    history(&mut s, vec![raw(9, 63), raw(7, 62)]);
    assert_eq!(s.view.rows.len(), 2);
    for (n, file) in [(7, 62), (9, 63)] {
        let row = &s.view.rows[&mid(n)];
        assert!(
            row.album
                .as_ref()
                .is_some_and(AlbumMembership::can_group_photo)
        );
        assert_eq!(row.media.as_ref().unwrap().file().id, file);
    }
    // The same history pagination already used by the ordinary transcript.
    s.command(Command::LoadOlder {
        chat_id: CHAT,
        from_message_id: mid(7),
    });
    reply(
        &mut s,
        "getChatHistory",
        json!({"@type":"messages","messages":[raw(7,62),raw(3,61)],"total_count":2}),
    );
    assert_eq!(
        s.view.rows.keys().copied().collect::<Vec<_>>(),
        vec![mid(3), mid(7), mid(9)]
    );
    let mut mixed = raw(11, 64);
    mixed["content"] = json!({"@type":"messageVideo"});
    s.consume(json!({"@type":"updateNewMessage","message":mixed}));
    assert!(
        s.view.rows[&mid(11)]
            .album
            .as_ref()
            .is_some_and(|a| !a.can_group_photo())
    );
    let mut impossible = raw(13, 65);
    impossible["content"] = json!({"@type":"messageText","text":{"@type":"formattedText","text":"Malformed album text","entities":[]}});
    s.consume(json!({"@type":"updateNewMessage","message":impossible}));
    let unsupported = &s.view.rows[&mid(13)];
    assert!(unsupported.is_text && unsupported.album.is_some());
    assert!(crate::read_receipts::Stamp::text_row(unsupported).is_none());
    assert!(!s.requests.iter().any(|r| matches!(
        r["@type"].as_str(),
        Some(
            "downloadFile"
                | "openMessageContent"
                | "viewMessages"
                | "getMessageAlbum"
                | "getMediaAlbum"
        )
    )));
}
#[test]
fn native_protection_expiry_content_edit_and_conflicting_snapshot_remove_group_permission_not_other_item_identity()
 {
    let mut s = setup();
    history(&mut s, vec![raw(2, 62), raw(1, 61)]);
    assert!(s.view.rows.values().all(|m| {
        m.album
            .as_ref()
            .is_some_and(AlbumMembership::can_group_photo)
    }));
    s.consume(json!({"@type":"updateMessageContent","chat_id":CHAT,"message_id":mid(1),"new_content":{"@type":"messageExpiredPhoto"}}));
    assert!(
        s.view.rows[&mid(1)]
            .album
            .as_ref()
            .is_some_and(|a| !a.can_group_photo())
    );
    assert!(s.view.rows[&mid(1)].media.is_none());
    assert!(
        s.view.rows[&mid(2)]
            .album
            .as_ref()
            .is_some_and(AlbumMembership::can_group_photo)
    );
    // A stale full row must not restore an expired witness.
    s.consume(json!({"@type":"updateNewMessage","message":raw(1,61)}));
    assert!(
        s.view.rows[&mid(1)]
            .album
            .as_ref()
            .is_some_and(|a| !a.can_group_photo())
    );
    assert!(s.view.rows[&mid(1)].media.is_none());
    // A later conflicting native same-ID sender/group snapshot is not proof
    // of a different group and cannot merge the existing row.
    let mut wrong = raw(2, 62);
    wrong["media_album_id"] = json!("99");
    s.consume(json!({"@type":"updateNewMessage","message":wrong}));
    let a = s.view.rows[&mid(2)].album.as_ref().unwrap();
    assert_eq!(a.id(), GROUP);
    assert!(!a.can_group_photo());
    s.consume(json!({"@type":"updateChatHasProtectedContent","chat_id":CHAT,"has_protected_content":true}));
    assert!(
        s.view
            .rows
            .values()
            .all(|m| m.album.as_ref().is_some_and(|a| !a.can_group_photo()))
    );
    assert!(
        s.view.rows[&mid(2)]
            .media
            .as_ref()
            .is_some_and(|m| !m.can_save())
    );
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[mid(1)],"is_permanent":true,"from_cache":false}));
    assert!(!s.view.rows.contains_key(&mid(1)));
    assert!(s.view.rows.contains_key(&mid(2)));
}
