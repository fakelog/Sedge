use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn file(id: i32) -> Value {
    json!({"@type":"file","id":id,"size":0,"expected_size":1000,
      "local":{"@type":"localFile","path":"/untrusted/local/path","can_be_downloaded":true,"can_be_deleted":true,
               "is_downloading_active":false,"is_downloading_completed":false,
               "download_offset":0,"downloaded_prefix_size":0,"downloaded_size":0},
      "remote":{"@type":"remoteFile","id":"opaque-remote-id","unique_id":"opaque-unique-id",
                "is_uploading_active":true,"is_uploading_completed":false,"uploaded_size":200}})
}
fn message(content: Value) -> Value {
    json!({"@type":"message","id":1048576,"chat_id":-123,"self_destruct_type":null,
            "self_destruct_in":0.0,"ephemeral_message_id":0,"can_be_saved":true,"content":content})
}
fn photo_size(id: i32, w: u32, h: u32) -> Value {
    json!({"@type":"photoSize","type":"m","photo":file(id),"width":w,"height":h,"progressive_sizes":[]})
}
fn content_fixture(message_kind: &str, key: &str, nested_type: &str, file_key: &str) -> Value {
    let caption = json!({"@type":"formattedText","text":"example 🐈","entities":[]});
    let mut c = json!({"@type":message_kind});
    if !matches!(nested_type, "videoNote" | "sticker") {
        c["caption"] = caption;
    }
    if matches!(nested_type, "video" | "animation" | "videoNote") {
        c["is_secret"] = json!(false);
    }
    c[key] = match nested_type {
        "video" => {
            json!({"@type":"video","duration":20,"width":640,"height":480,"file_name":"clip.mp4","mime_type":"video/mp4","has_stickers":false,"supports_streaming":true,"minithumbnail":null,"thumbnail":null})
        }
        "audio" => {
            json!({"@type":"audio","duration":20,"title":"Title","performer":"Artist","file_name":"sound.mp3","mime_type":"audio/mpeg","album_cover_minithumbnail":null,"album_cover_thumbnail":null,"external_album_covers":[]})
        }
        "document" => {
            json!({"@type":"document","file_name":"example.pdf","mime_type":"application/pdf","minithumbnail":null,"thumbnail":null})
        }
        "animation" => {
            json!({"@type":"animation","duration":20,"width":640,"height":480,"file_name":"animation.gif","mime_type":"image/gif","has_stickers":false,"minithumbnail":null,"thumbnail":null})
        }
        "voiceNote" => {
            json!({"@type":"voiceNote","duration":20,"waveform":"","mime_type":"audio/ogg","speech_recognition_result":null})
        }
        "videoNote" => {
            json!({"@type":"videoNote","duration":20,"waveform":"","length":320,"minithumbnail":null,"thumbnail":null,"speech_recognition_result":null})
        }
        "sticker" => {
            json!({"@type":"sticker","id":"123","set_id":"456","width":640,"height":480,"emoji":"🐈","format":{"@type":"stickerFormatWebp"},"full_type":{"@type":"stickerFullTypeRegular","premium_animation":null},"thumbnail":null})
        }
        _ => unreachable!(),
    };
    c[key][file_key] = file(42);
    c
}
fn doc_message() -> Value {
    message(content_fixture(
        "messageDocument",
        "document",
        "document",
        "document",
    ))
}

#[test]
fn eight_real_content_variants() {
    for (msg, key, nested, f, k) in [
        ("messageVideo", "video", "video", "video", MediaKind::Video),
        ("messageAudio", "audio", "audio", "audio", MediaKind::Audio),
        (
            "messageDocument",
            "document",
            "document",
            "document",
            MediaKind::Document,
        ),
        (
            "messageAnimation",
            "animation",
            "animation",
            "animation",
            MediaKind::Animation,
        ),
        (
            "messageVoiceNote",
            "voice_note",
            "voiceNote",
            "voice",
            MediaKind::VoiceNote,
        ),
        (
            "messageVideoNote",
            "video_note",
            "videoNote",
            "video",
            MediaKind::VideoNote,
        ),
        (
            "messageSticker",
            "sticker",
            "sticker",
            "sticker",
            MediaKind::Sticker,
        ),
    ] {
        let a =
            MediaAttachment::from_message(&message(content_fixture(msg, key, nested, f))).unwrap();
        assert_eq!(a.kind, k);
        assert_eq!(a.file().id, 42);
        assert_eq!(
            a.caption,
            if matches!(k, MediaKind::VideoNote | MediaKind::Sticker) {
                ""
            } else {
                "example 🐈"
            }
        );
        if k == MediaKind::VideoNote {
            assert_eq!((a.width, a.height), (Some(320), Some(320)));
        }
    }
    let a = MediaAttachment::from_message(&message(json!({"@type":"messagePhoto",
        "photo":{"@type":"photo","sizes":[photo_size(1,100,80),photo_size(9,1200,800),photo_size(3,400,320)]},
        "caption":{"@type":"formattedText","text":"photo","entities":[]},"has_spoiler":true,"is_secret":false}))).unwrap();
    assert_eq!(a.kind, MediaKind::Photo);
    assert_eq!(a.file().id, 9);
    assert_eq!((a.width, a.height), (Some(1200), Some(800)));
    assert!(a.spoiler);
}
fn received_animation_message() -> Value {
    let mut raw = message(content_fixture(
        "messageAnimation",
        "animation",
        "animation",
        "animation",
    ));
    raw["is_outgoing"] = json!(false);
    raw["is_channel_post"] = json!(false);
    raw["media_album_id"] = json!("0");
    raw["is_paid_star_suggested_post"] = json!(false);
    raw["is_paid_gram_suggested_post"] = json!(false);
    raw["paid_message_star_count"] = json!(0);
    raw["content"]["has_spoiler"] = json!(false);
    raw["content"]["animation"]["mime_type"] = json!("video/mp4");
    raw
}
#[test]
fn received_animation_preview_requires_exact_ordinary_native_permissions_and_metadata() {
    let raw = received_animation_message();
    let projected = MediaAttachment::from_message(&raw).unwrap();
    let preview = projected.animation_preview().unwrap();
    assert!(preview.matches_message(-123, 1048576, 42));
    assert!(!preview.matches_message(-123, 1048577, 42));
    assert!(projected.download_request().is_ok());
    // Native GIF, unknown flags, lifetime, protection, paid/topic or bogus
    // geometry remain independent generic metadata, never a playback proof.
    for (path, value) in [
        ("/content/animation/mime_type", json!("image/gif")),
        ("/content/animation/width", json!(1281)),
        ("/content/animation/height", json!(721)),
        ("/content/animation/duration", json!(0)),
        ("/content/animation/duration", json!(601)),
        (
            "/content/animation/animation/expected_size",
            json!(crate::video::MAX_VIDEO_UPLOAD_BYTES + 1),
        ),
        ("/content/has_spoiler", json!(true)),
        ("/content/has_spoiler", Value::Null),
        ("/content/is_secret", json!(true)),
        ("/self_destruct_in", json!(1.0)),
        ("/ephemeral_message_id", json!(1)),
        (
            "/self_destruct_type",
            json!({"@type":"messageSelfDestructTypeImmediately"}),
        ),
        ("/media_album_id", json!("9223372036854775807")),
        ("/media_album_id", Value::Null),
        ("/is_outgoing", json!(true)),
        ("/is_outgoing", Value::Null),
        ("/is_channel_post", json!(true)),
        ("/is_paid_gram_suggested_post", Value::Null),
        ("/paid_message_star_count", json!(1)),
        ("/can_be_saved", json!(false)),
    ] {
        let mut bad = raw.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(
            MediaAttachment::from_message(&bad)
                .and_then(|a| a.animation_preview())
                .is_none(),
            "{path}"
        );
    }
    for (field, value) in [
        (
            "topic_id",
            json!({"@type":"messageTopicForum","forum_topic_id":1}),
        ),
        ("restriction_info", json!({"@type":"restrictionInfo"})),
    ] {
        let mut bad = raw.clone();
        bad[field] = value;
        assert!(
            MediaAttachment::from_message(&bad)
                .and_then(|a| a.animation_preview())
                .is_none()
        );
    }
    let mut projected = projected;
    let mut changed = projected.file().clone();
    changed.size = Some(crate::video::MAX_VIDEO_UPLOAD_BYTES + 1);
    assert!(projected.apply_transfer(&changed));
    assert!(projected.animation_preview().is_none());
    let mut protected = MediaAttachment::from_message(&raw).unwrap();
    protected.restrict_saving();
    assert!(protected.animation_preview().is_none());
    assert!(protected.download_request().is_err());
}
#[test]
fn received_animation_native_metadata_requires_actual_silent_matching_timeline() {
    let preview = MediaAttachment::from_message(&received_animation_message())
        .unwrap()
        .animation_preview()
        .unwrap();
    let good = crate::video::Metadata {
        width: 640,
        height: 480,
        duration_us: 19_900_000,
        audio_frames: None,
    };
    assert!(preview.accepts_decoded(good));
    assert!(!preview.accepts_decoded(crate::video::Metadata {
        duration_us: 20_000_000,
        audio_frames: Some(960_000),
        ..good
    }));
    assert!(!preview.accepts_decoded(crate::video::Metadata { width: 639, ..good }));
    assert!(!preview.accepts_decoded(crate::video::Metadata {
        duration_us: 25_000_000,
        ..good
    }));
}
#[test]
fn photo_projection_and_metadata_are_bounded() {
    let mut sizes = vec![photo_size(1, 2, 3); MAX_PHOTO_SIZES];
    sizes.push(photo_size(2, 1000, 1000));
    let a = MediaAttachment::from_message(&message(
        json!({"@type":"messagePhoto","is_secret":false,"photo":{"@type":"photo","sizes":sizes}}),
    ))
    .unwrap();
    assert_eq!(a.file().id, 1);
    let mut msg = doc_message();
    msg["content"]["document"]["file_name"] = json!("../some/file");
    assert_eq!(
        MediaAttachment::from_message(&msg).unwrap().name,
        ".._some_file"
    );
    msg["content"]["document"]["file_name"] = json!("x".repeat(8192));
    msg["content"]["document"]["mime_type"] = json!("m".repeat(1024));
    msg["content"]["caption"]["text"] = json!("界".repeat(8192));
    let a = MediaAttachment::from_message(&msg).unwrap();
    assert_eq!(a.name.len(), 256);
    assert_eq!(a.mime_type.len(), 128);
    assert_eq!(a.caption.chars().count(), 4096);
}
#[test]
fn secret_ephemeral_and_paid_media_excluded() {
    for key in ["self_destruct_type", "ephemeral_content"] {
        let mut m = doc_message();
        m[key] = json!({"@type":"unsupported"});
        assert!(MediaAttachment::from_message(&m).is_none());
    }
    let mut m = doc_message();
    m["ephemeral_message_id"] = json!(1);
    assert!(MediaAttachment::from_message(&m).is_none());
    m["ephemeral_message_id"] = json!(0);
    m["self_destruct_in"] = json!(5);
    assert!(MediaAttachment::from_message(&m).is_none());
    m["self_destruct_in"] = json!(0);
    m["content"]["is_secret"] = json!(true);
    assert!(MediaAttachment::from_message(&m).is_none());
    assert!(
        MediaAttachment::from_message(&message(
            json!({"@type":"messagePaidMedia","media":[doc_message()]})
        ))
        .is_none()
    );
}
#[test]
fn native_nullable_lifetime_is_distinct_from_required_primitives_and_expired_content() {
    let mut valid = doc_message();
    valid.as_object_mut().unwrap().remove("self_destruct_type");
    valid["auto_delete_in"] = json!(42.0);
    assert!(ordinary_media_lifetime(&valid));
    assert!(MediaAttachment::from_message(&valid).is_some());
    let mut sponsor = valid.clone();
    let sponsor_id = (1i64 << 51) - 6;
    assert!(crate::sponsored::is_sponsored_id(sponsor_id));
    sponsor["id"] = json!(sponsor_id);
    assert!(MediaAttachment::from_message(&sponsor).is_none());
    for field in ["self_destruct_in", "ephemeral_message_id"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(MediaAttachment::from_message(&missing).is_none());
        missing[field] = json!("0");
        assert!(MediaAttachment::from_message(&missing).is_none());
    }
    for (kind, label) in [
        (
            "messageSelfDestructTypeImmediately",
            "View-once media unavailable",
        ),
        (
            "messageSelfDestructTypeTimer",
            "Self-destructing media unavailable",
        ),
    ] {
        let mut restricted = valid.clone();
        restricted["self_destruct_type"] = json!({"@type":kind});
        assert_eq!(unavailable_message_reason(&restricted), Some(label));
        assert!(MediaAttachment::from_message(&restricted).is_none());
    }
    for kind in [
        "messageExpiredPhoto",
        "messageExpiredVideo",
        "messageExpiredVideoNote",
        "messageExpiredVoiceNote",
    ] {
        assert_eq!(
            unavailable_content_reason(&json!({"@type":kind})),
            Some("Expired media unavailable")
        );
    }
    for (kind, key, nested, file_key) in [
        ("messageVideo", "video", "video", "video"),
        ("messageAnimation", "animation", "animation", "animation"),
        ("messageVideoNote", "video_note", "videoNote", "video"),
    ] {
        let mut m = message(content_fixture(kind, key, nested, file_key));
        assert!(MediaAttachment::from_message(&m).is_some());
        m["content"].as_object_mut().unwrap().remove("is_secret");
        assert!(MediaAttachment::from_message(&m).is_none());
        m["content"]["is_secret"] = json!(true);
        assert_eq!(
            unavailable_message_reason(&m),
            Some("Secret media unavailable")
        );
    }
}
#[test]
fn request_and_progress_require_known_file_and_permission() {
    let mut a = MediaAttachment::from_message(&doc_message()).unwrap();
    assert_eq!(a.file().size, None);
    assert_eq!(a.file().expected_size, Some(1000));
    assert_eq!(a.file().uploaded_size, Some(200));
    assert!(a.file().upload_active);
    assert_eq!(
        a.download_request().unwrap(),
        json!({"@type":"downloadFile","file_id":42,"priority":16,"offset":0,"limit":0,"synchronous":false})
    );
    // An actor uses this only while owning the corresponding pending/active download.
    assert_eq!(
        a.cancel_download_request().unwrap(),
        json!({"@type":"cancelDownloadFile","file_id":42,"only_if_pending":false})
    );
    let unrelated =
        FileTransfer::from_update(&json!({"@type":"updateFile","file":file(99)})).unwrap();
    assert!(!a.apply_transfer(&unrelated));
    assert_eq!(a.file().id, 42);
    let mut changed = file(42);
    changed["local"]["downloaded_size"] = json!(1000);
    changed["local"]["is_downloading_active"] = json!(true);
    let updated = FileTransfer::from_update(&json!({"@type":"updateFile","file":changed})).unwrap();
    assert!(a.apply_transfer(&updated));
    assert_eq!(a.file().downloaded_size, Some(1000));
    assert!(!a.file().download_completed);
    assert!(a.download_request().is_err());
    changed["local"]["is_downloading_active"] = json!(false);
    changed["local"]["is_downloading_completed"] = json!(true);
    let updated = FileTransfer::from_file(&changed).unwrap();
    assert!(a.apply_transfer(&updated));
    assert!(a.download_request().is_err() && a.cancel_download_request().is_err());
    let debug = format!("{a:?}");
    for sensitive in [
        "/untrusted/local/path",
        "opaque-remote-id",
        "opaque-unique-id",
    ] {
        assert!(!debug.contains(sensitive));
    }
    let mut protected = doc_message();
    protected["can_be_saved"] = json!(false);
    let p = MediaAttachment::from_message(&protected).unwrap();
    assert!(p.download_request().is_err() && p.cancel_download_request().is_err());
    protected.as_object_mut().unwrap().remove("can_be_saved");
    assert!(
        MediaAttachment::from_message(&protected)
            .unwrap()
            .download_request()
            .is_err()
    );
}
#[test]
fn invalid_file_ids_sizes_and_url_generation() {
    for invalid in [json!(0), json!(-1), json!(2147483648_i64), json!("42")] {
        let mut v = file(42);
        v["id"] = invalid;
        assert!(FileTransfer::from_file(&v).is_none());
    }
    let mut v = file(42);
    v["size"] = json!(MAX_INT53 + 1);
    v["local"]["downloaded_size"] = json!(-1);
    v["remote"]["id"] = json!("https://invalid.example/file");
    let f = FileTransfer::from_file(&v).unwrap();
    assert_eq!(f.size, None);
    assert_eq!(f.downloaded_size, None);
    assert!(!f.can_be_downloaded);
    let mut m = doc_message();
    m["content"]["document"]["document"] = v;
    assert!(
        MediaAttachment::from_message(&m)
            .unwrap()
            .download_request()
            .is_err()
    );
    assert!(FileTransfer::from_update(&file(42)).is_none());
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "sedge-media-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn file(&self) -> PathBuf {
        let file = self.0.join("selected-file");
        fs::write(&file, b"local request fixture").unwrap();
        file
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn nested_send_request_shapes_and_options_for_all_eight_types() {
    let d = Temp::new();
    let p = d.file();
    for (k, key, wrapper, outer, allows_caption) in [
        (
            SendAttachmentKind::Document,
            "document",
            "inputDocument",
            "inputMessageDocument",
            true,
        ),
        (
            SendAttachmentKind::Photo {
                width: 320,
                height: 480,
            },
            "photo",
            "inputPhoto",
            "inputMessagePhoto",
            true,
        ),
        (
            SendAttachmentKind::Video {
                width: 320,
                height: 480,
                duration: 20,
            },
            "video",
            "inputVideo",
            "inputMessageVideo",
            true,
        ),
        (
            SendAttachmentKind::Animation {
                width: 320,
                height: 480,
                duration: 20,
            },
            "animation",
            "inputAnimation",
            "inputMessageAnimation",
            true,
        ),
        (
            SendAttachmentKind::Audio {
                duration: 20,
                title: "Title".into(),
                performer: "Artist".into(),
            },
            "audio",
            "inputAudio",
            "inputMessageAudio",
            true,
        ),
        (
            SendAttachmentKind::VoiceNote { duration: 20 },
            "voice_note",
            "inputVoiceNote",
            "inputMessageVoiceNote",
            true,
        ),
        (
            SendAttachmentKind::VideoNote {
                length: 320,
                duration: 20,
            },
            "video_note",
            "inputVideoNote",
            "inputMessageVideoNote",
            false,
        ),
        (
            SendAttachmentKind::Sticker {
                width: 320,
                height: 480,
                emoji: "🐈".into(),
            },
            "sticker",
            "inputSticker",
            "inputMessageSticker",
            false,
        ),
    ] {
        let selected = SelectedAttachment::new(&p, k).unwrap();
        let cap = if allows_caption { "caption" } else { "" };
        let req = selected.send_request(-100123, cap, true).unwrap();
        assert_eq!(req["@type"], "sendMessage");
        assert_eq!(req["chat_id"], -100123);
        assert!(req["reply_to"].is_null() && req["topic_id"].is_null());
        let c = &req["input_message_content"];
        assert_eq!(c["@type"], outer);
        assert_eq!(c[key]["@type"], wrapper);
        assert_eq!(c[key][key], json!({"@type":"inputFileLocal","path":p}));
        if allows_caption {
            assert_eq!(
                c["caption"],
                json!({"@type":"formattedText","text":"caption","entities":[]})
            );
        } else {
            assert!(selected.send_request(-100123, "caption", true).is_err());
        }
        assert_eq!(
            req["options"],
            json!({"@type":"messageSendOptions","suggested_post_info":null,
            "disable_notification":true,"from_background":false,"protect_content":false,
            "allow_paid_broadcast":false,"paid_message_star_count":0,
            "update_order_of_installed_sticker_sets":false,"scheduling_state":null,
            "effect_id":"0","sending_id":0,"only_preview":false})
        );
        if key == "document" {
            assert_eq!(c[key]["disable_content_type_detection"], true);
        }
    }
}
#[test]
fn selected_paths_and_metadata_fail_closed() {
    let d = Temp::new();
    let p = d.file();
    assert!(SelectedAttachment::new(Path::new("relative"), SendAttachmentKind::Document).is_err());
    assert!(SelectedAttachment::new(&d.0, SendAttachmentKind::Document).is_err());
    assert!(
        SelectedAttachment::new(
            &d.0.join("..")
                .join(d.0.file_name().unwrap())
                .join("selected-file"),
            SendAttachmentKind::Document
        )
        .is_err()
    );
    assert!(
        SelectedAttachment::new(
            &p,
            SendAttachmentKind::Photo {
                width: 1,
                height: 21
            }
        )
        .is_err()
    );
    assert!(
        SelectedAttachment::new(
            &p,
            SendAttachmentKind::Photo {
                width: 0,
                height: 0
            }
        )
        .is_err()
    );
    assert!(
        SelectedAttachment::new(
            &p,
            SendAttachmentKind::VideoNote {
                length: 641,
                duration: 60
            }
        )
        .is_err()
    );
    assert!(
        SelectedAttachment::new(
            &p,
            SendAttachmentKind::VideoNote {
                length: 640,
                duration: 61
            }
        )
        .is_err()
    );
    let selected = SelectedAttachment::new(&p, SendAttachmentKind::Document).unwrap();
    assert!(selected.send_request(0, "", false).is_err());
    assert!(selected.send_request(i64::MIN, "", false).is_err());
    assert!(selected.send_request(5, &"x".repeat(1025), false).is_err());
    fs::write(p, b"changed").unwrap();
    assert!(selected.send_request(5, "", false).is_err());
}
#[cfg(unix)]
#[test]
fn selected_path_refuses_symlink_leaves_and_parents() {
    use std::os::unix::fs::symlink;
    let d = Temp::new();
    let p = d.file();
    let alias = d.0.join("file-link");
    symlink(&p, &alias).unwrap();
    assert!(SelectedAttachment::new(&alias, SendAttachmentKind::Document).is_err());
    let parent = d.0.join("directory-link");
    symlink(&d.0, &parent).unwrap();
    assert!(
        SelectedAttachment::new(&parent.join("selected-file"), SendAttachmentKind::Document)
            .is_err()
    );
    let selected = SelectedAttachment::new(&p, SendAttachmentKind::Document).unwrap();
    fs::remove_file(&p).unwrap();
    symlink(&alias, &p).unwrap();
    assert!(selected.send_request(5, "", false).is_err());
}

#[test]
fn caption_spoilers_are_redacted_before_ui_projection() {
    let mut m = doc_message();
    m["content"]["caption"] = json!({"@type":"formattedText","text":"Visible secret🦀","entities":[{"offset":8,"length":8,"type":{"@type":"textEntityTypeSpoiler"}}]});
    let a = MediaAttachment::from_message(&m).unwrap();
    assert_eq!(a.caption, "Visible [Spoiler]");
    m["content"]["caption"]["entities"][0]["length"] = json!(500);
    assert_eq!(
        MediaAttachment::from_message(&m).unwrap().caption,
        "Formatted text unavailable"
    );
}

fn ordinary_note() -> Value {
    let mut raw = message(content_fixture(
        "messageVideoNote",
        "video_note",
        "videoNote",
        "video",
    ));
    for (key, value) in [
        ("is_outgoing", json!(false)),
        ("is_channel_post", json!(false)),
        ("topic_id", Value::Null),
        ("scheduling_state", Value::Null),
        ("sending_state", Value::Null),
        ("restriction_info", Value::Null),
        ("suggested_post_info", Value::Null),
        ("paid_message_star_count", json!(0)),
        ("is_paid_star_suggested_post", json!(false)),
        ("is_paid_gram_suggested_post", json!(false)),
        ("media_album_id", json!("0")),
    ] {
        raw[key] = value;
    }
    raw["content"]["is_viewed"] = json!(false);
    raw["content"]["video_note"]["video"]["size"] = json!(1000);
    raw
}
#[test]
fn received_video_note_native_witness_and_bounded_download_not_playback_or_viewed_proof() {
    let mut a = MediaAttachment::from_message(&ordinary_note()).unwrap();
    assert_eq!(a.kind, MediaKind::VideoNote);
    let note = a.video_note().unwrap();
    assert_eq!(
        (note.length(), note.duration(), note.viewed()),
        (320, 20, false)
    );
    assert!(a.can_save());
    assert!(note.matches_message(-123, 1048576, 42));
    assert!(!note.matches_message(-123, 2097152, 42));
    assert_eq!(a.download_request().unwrap()["file_id"], 42);
    let good = crate::video::Metadata {
        width: 320,
        height: 320,
        duration_us: 20_000_000,
        audio_frames: None,
    };
    assert!(note.matches_metadata(good));
    assert!(!note.matches_metadata(crate::video::Metadata {
        height: 240,
        ..good
    }));
    assert!(!note.matches_metadata(crate::video::Metadata {
        duration_us: 1_000_000,
        ..good
    }));
    assert!(!note.matches_metadata(crate::video::Metadata {
        audio_frames: Some(1),
        ..good
    }));
    assert!(!a.video_note().unwrap().viewed());
    // The actual updateMessageContentOpened path calls this, not a player.
    a.mark_content_opened();
    assert!(a.video_note().unwrap().viewed());
    assert!(note.same_source(a.video_note().unwrap()));
    let mut sibling = ordinary_note();
    sibling["id"] = json!(2097152);
    let sibling = MediaAttachment::from_message(&sibling)
        .unwrap()
        .video_note()
        .unwrap();
    assert!(!note.same_source(sibling));
    let mut raw_file = file(42);
    raw_file["size"] = json!(crate::video::MAX_VIDEO_UPLOAD_BYTES + 1);
    assert!(a.apply_transfer(&FileTransfer::from_file(&raw_file).unwrap()));
    assert!(!a.can_save() && a.download_request().is_err());
    assert!(!a.video_note().unwrap().playback_allowed());
    let mut protected = MediaAttachment::from_message(&ordinary_note()).unwrap();
    protected.restrict_saving();
    assert!(!protected.video_note().unwrap().playback_allowed());
    assert!(!protected.can_save());
}
#[test]
fn received_video_note_unknown_or_nonordinary_witness_never_authorizes_local_playback() {
    let raw = ordinary_note();
    for (key, value) in [
        ("id", json!(7)),
        ("chat_id", json!(0)),
        ("is_outgoing", json!(true)),
        ("is_channel_post", json!(true)),
        ("media_album_id", json!("8")),
        (
            "topic_id",
            json!({"@type":"messageTopicForum","forum_topic_id":1}),
        ),
        (
            "sending_state",
            json!({"@type":"messageSendingStatePending"}),
        ),
        (
            "scheduling_state",
            json!({"@type":"messageSchedulingStateSendWhenOnline"}),
        ),
        ("restriction_info", json!({})),
        ("suggested_post_info", json!({})),
        ("paid_message_star_count", json!(1)),
        ("is_paid_star_suggested_post", json!(true)),
        ("is_paid_gram_suggested_post", json!(true)),
    ] {
        let mut changed = raw.clone();
        changed[key] = value;
        let m = MediaAttachment::from_message(&changed).unwrap();
        assert!(m.video_note().is_none());
        assert!(!m.can_save() && m.download_request().is_err());
    }
    for field in [
        "is_outgoing",
        "is_channel_post",
        "media_album_id",
        "paid_message_star_count",
        "is_paid_star_suggested_post",
        "is_paid_gram_suggested_post",
    ] {
        let mut changed = raw.clone();
        changed.as_object_mut().unwrap().remove(field);
        let m = MediaAttachment::from_message(&changed).unwrap();
        assert!(m.video_note().is_none() && !m.can_save());
    }
    for value in [json!(0), json!(721), json!(null)] {
        let mut changed = raw.clone();
        changed["content"]["video_note"]["length"] = value;
        let m = MediaAttachment::from_message(&changed).unwrap();
        assert!(m.video_note().is_none() && !m.can_save());
    }
    for value in [json!(0), json!(601), json!(null)] {
        let mut changed = raw.clone();
        changed["content"]["video_note"]["duration"] = value;
        let m = MediaAttachment::from_message(&changed).unwrap();
        assert!(m.video_note().is_none() && !m.can_save());
    }
    for (field, value) in [("is_viewed", Value::Null), ("has_spoiler", json!(true))] {
        let mut changed = raw.clone();
        changed["content"][field] = value;
        let m = MediaAttachment::from_message(&changed).unwrap();
        assert!(m.video_note().is_none() && !m.can_save());
    }
    for value in [json!(0), json!(crate::video::MAX_VIDEO_UPLOAD_BYTES + 1)] {
        let mut changed = raw.clone();
        changed["content"]["video_note"]["video"]["size"] = value;
        let m = MediaAttachment::from_message(&changed).unwrap();
        assert!(!m.can_save());
    }
    let mut changed = raw.clone();
    changed["can_be_saved"] = json!(false);
    assert!(!MediaAttachment::from_message(&changed).unwrap().can_save());
    let mut changed = raw.clone();
    changed["content"]["is_secret"] = json!(true);
    assert!(MediaAttachment::from_message(&changed).is_none());
    let mut changed = raw.clone();
    changed["self_destruct_in"] = json!(3.0);
    assert!(MediaAttachment::from_message(&changed).is_none());
}

#[test]
fn m4a_metadata_requires_exact_ordinary_received_download_binding() {
    let mut f = file(78);
    f["size"] = json!(700);
    f["expected_size"] = json!(700);
    f["local"]["is_downloading_completed"] = json!(true);
    let mut m = message(
        json!({"@type":"messageAudio","caption":{"@type":"formattedText","text":"","entities":[]},
        "audio":{"@type":"audio","mime_type":"audio/mp4","duration":1,"audio":f}}),
    );
    m["is_outgoing"] = json!(false);
    m["auto_delete_in"] = json!(0.0);
    m["is_channel_post"] = json!(false);
    m["is_paid_star_suggested_post"] = json!(false);
    m["is_paid_gram_suggested_post"] = json!(false);
    m["paid_message_star_count"] = json!(0);
    m["media_album_id"] = json!("0");
    let a = MediaAttachment::from_message(&m).unwrap();
    let proof = a.m4a_preview().unwrap();
    assert!(proof.matches_message(-123, 1048576, 78));
    assert!(!proof.matches_message(-123, 1048576, 79) && !proof.matches_message(-124, 1048576, 78));
    for (path, value) in [
        ("/is_outgoing", json!(true)),
        ("/is_channel_post", json!(true)),
        ("/self_destruct_in", json!(1.0)),
        ("/auto_delete_in", json!(10.0)),
        ("/can_be_saved", json!(false)),
        ("/media_album_id", json!("4")),
        ("/paid_message_star_count", json!(1)),
        ("/content/audio/mime_type", json!("audio/mpeg")),
        ("/content/audio/duration", json!(121)),
        ("/content/audio/audio/size", json!(0)),
        ("/content/audio/audio/expected_size", json!(701)),
        (
            "/content/audio/audio/local/is_downloading_active",
            json!(true),
        ),
        (
            "/content/audio/audio/local/is_downloading_completed",
            json!(false),
        ),
    ] {
        let mut changed = m.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(
            MediaAttachment::from_message(&changed)
                .and_then(|x| x.m4a_preview())
                .is_none(),
            "{path}"
        );
    }
    // TDLib can first disclose a size only on the completed updateFile.
    let mut unknown = m.clone();
    unknown["content"]["audio"]["audio"]["size"] = json!(0);
    unknown["content"]["audio"]["audio"]["expected_size"] = json!(0);
    unknown["content"]["audio"]["audio"]["local"]["is_downloading_completed"] = json!(false);
    let mut pending = MediaAttachment::from_message(&unknown).unwrap();
    assert!(pending.m4a_preview().is_none());
    assert!(pending.apply_transfer(a.file()));
    assert_eq!(pending.m4a_preview(), Some(proof));
    m["content"]["audio"]["mime_type"] = json!("audio/x-m4a");
    assert!(
        MediaAttachment::from_message(&m)
            .unwrap()
            .m4a_preview()
            .is_some()
    );
    let mut a = MediaAttachment::from_message(&m).unwrap();
    a.restrict_saving();
    assert!(a.m4a_preview().is_none());
}
