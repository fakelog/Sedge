use super::*;
use crate::media::{SelectedAttachment, SendAttachmentKind};
use std::{fs, path::PathBuf};

fn media_file(id: i32) -> Value {
    json!({"@type":"file","id":id,"size":3,"expected_size":3,
    "local":{"@type":"localFile","path":"","can_be_downloaded":true,"can_be_deleted":true,
      "is_downloading_active":false,"is_downloading_completed":false,"download_offset":0,"downloaded_prefix_size":0,"downloaded_size":0},
    "remote":{"@type":"remoteFile","id":"opaque","unique_id":"opaque2","is_uploading_active":false,"is_uploading_completed":false,"uploaded_size":0}})
}
fn media_msg(chat: i64, id: i64, file: Value) -> Value {
    json!({"@type":"message","id":id,"chat_id":chat,"date":123,"can_be_saved":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
        "content":{"@type":"messageDocument","document":{"@type":"document","file_name":"test.pdf",
            "mime_type":"application/pdf","thumbnail":null,"minithumbnail":null,"document":file},
            "caption":{"@type":"formattedText","text":"Attached","entities":[]}}})
}
fn open(s: &mut State, docs: bool, text: bool) {
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"title":"Test group",
      "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"has_protected_content":false,
      "permissions":{"@type":"chatPermissions","can_send_documents":docs,"can_send_basic_messages":text}}}));
    s.consume(
        json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,
        "is_active":true,"status":{"@type":"chatMemberStatusMember"}}}),
    );
    s.command(Command::OpenChat(42));
}
fn download(s: &mut State, chat: i64, message: i64, file: i32, cancel: bool) {
    let generation = if cancel {
        s.jobs.download_generation(file).unwrap_or(0)
    } else {
        s.jobs.next_generation_fixture()
    };
    s.command(if cancel {
        Command::CancelMediaDownload {
            chat_id: chat,
            message_id: message,
            file_id: file,
            generation,
        }
    } else {
        Command::DownloadMedia {
            chat_id: chat,
            message_id: message,
            file_id: file,
            generation,
        }
    });
}
fn file_update(s: &mut State, file: Value) {
    s.consume(json!({"@type":"updateFile","file":file}))
}
fn doc_send(s: &mut State, selected: SelectedAttachment) {
    s.command(Command::SendDocument {
        chat_id: 42,
        attachment: selected,
        caption: "caption".into(),
    });
}
fn request_count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == typ).count()
}

#[test]
fn native_download_controls_are_scoped_and_updates_beat_stale_replies() {
    let mut s = ready();
    open(&mut s, true, true);
    history(
        &mut s,
        vec![
            media_msg(42, 100, media_file(13)),
            media_msg(42, 101, media_file(13)),
        ],
    );
    assert_eq!(request_count(&s, "downloadFile"), 0);
    for (chat, msg, file) in [(99, 100, 13), (42, 999, 13), (42, 100, 14)] {
        download(&mut s, chat, msg, file, false);
    }
    assert_eq!(request_count(&s, "downloadFile"), 0);
    download(&mut s, 42, 100, 13, false);
    download(&mut s, 42, 100, 13, false);
    assert_eq!(request_count(&s, "downloadFile"), 1);
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "downloadFile")
        .unwrap();
    assert_eq!(req["file_id"], 13);
    assert_eq!(req["synchronous"], false);
    let mut active = media_file(13);
    active["local"]["is_downloading_active"] = json!(true);
    active["local"]["downloaded_size"] = json!(2);
    file_update(&mut s, active.clone());
    reply(&mut s, "downloadFile", media_file(13));
    assert!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .download_active
    );
    assert_eq!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .downloaded_size,
        Some(2)
    );
    assert!(s.view.rows[&100].local_media.is_none());
    // A second visible message references the same native file, but does not own this request.
    download(&mut s, 42, 101, 13, true);
    assert_eq!(request_count(&s, "cancelDownloadFile"), 0);
    download(&mut s, 42, 100, 13, true);
    download(&mut s, 42, 100, 13, true);
    assert_eq!(request_count(&s, "cancelDownloadFile"), 1);
    reply(&mut s, "cancelDownloadFile", json!({"@type":"ok"}));
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaCancelAccepted {
            chat_id: 42,
            message_id: 100,
            file_id: 13,
            ..
        })
    ));
    assert!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .download_active
    );
    file_update(&mut s, media_file(13));
    assert!(
        !s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .download_active
    );
    assert_eq!(request_count(&s, "downloadFile"), 0);
    download(&mut s, 42, 100, 13, false);
    assert_eq!(request_count(&s, "downloadFile"), 1);
}
#[test]
fn exact_owned_download_settles_offscreen_and_cancel_ack_is_not_terminal() {
    let mut s = ready();
    open(&mut s, true, true);
    history(&mut s, vec![media_msg(42, 100, media_file(13))]);
    download(&mut s, 42, 100, 13, false);
    let q = dispatch(&mut s, "downloadFile");
    let generation = s.jobs.download_generation(13).unwrap();
    let mut active = media_file(13);
    active["local"]["is_downloading_active"] = json!(true);
    file_update(&mut s, active.clone());
    download(&mut s, 42, 100, 13, true);
    reply(&mut s, "cancelDownloadFile", json!({"@type":"ok"}));
    assert!(
        s.jobs.active_transfers(),
        "cancellation acknowledgement is not cessation"
    );
    let probe = dispatch(&mut s, "getFile");
    // A newer active update outranks an earlier native query result.
    file_update(&mut s, active.clone());
    wire_reply(&mut s, &probe, media_file(13));
    assert!(s.jobs.active_transfers());
    s.command(Command::OpenChat(99));
    assert_eq!(s.view.chat, 99);
    s.events.clear();
    let mut partial = media_file(13);
    partial["local"]
        .as_object_mut()
        .unwrap()
        .remove("is_downloading_active");
    file_update(&mut s, partial);
    assert!(
        s.jobs.active_transfers(),
        "partial native snapshot is not a terminal proof"
    );
    let mut complete = media_file(13);
    complete["local"]["is_downloading_completed"] = json!(true);
    file_update(&mut s, complete.clone());
    assert!(!s.jobs.active_transfers());
    assert!(s.events.iter().any(|e|matches!(e,Event::MediaDownloadSettled{chat_id:42,message_id:100,file_id:13,generation:g}if *g==generation)));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::Message(m)if m.chat_id==42))
    );
    wire_reply(&mut s, &q, active);
    file_update(&mut s, complete);
    assert_eq!(
        s.events
            .iter()
            .filter(|e| matches!(e,Event::MediaDownloadSettled{generation:g,..}if *g==generation))
            .count(),
        1
    );
}

#[test]
fn fresh_cancel_status_success_clears_only_the_exact_owned_generation() {
    let mut s = ready();
    open(&mut s, true, true);
    history(&mut s, vec![media_msg(42, 100, media_file(13))]);
    download(&mut s, 42, 100, 13, false);
    let generation = s.jobs.download_generation(13).unwrap();
    let mut active = media_file(13);
    active["local"]["is_downloading_active"] = json!(true);
    reply(&mut s, "downloadFile", active.clone());
    download(&mut s, 42, 100, 13, true);
    reply(&mut s, "cancelDownloadFile", json!({"@type":"ok"}));
    reply(&mut s, "getFile", media_file(13));
    assert!(!s.jobs.active_transfers());
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::MediaDownloadSettled{generation:g,..}if *g==generation))
    );
    download(&mut s, 42, 100, 13, false);
    let next = s.jobs.download_generation(13).unwrap();
    assert!(next > generation);
    s.command(Command::CancelMediaDownload {
        chat_id: 42,
        message_id: 100,
        file_id: 13,
        generation,
    });
    assert_eq!(request_count(&s, "cancelDownloadFile"), 0);
    assert_eq!(s.jobs.download_generation(13), Some(next));
}
#[test]
fn protected_messages_and_unowned_file_ids_do_not_download() {
    let mut s = ready();
    open(&mut s, true, true);
    let mut msg = media_msg(42, 100, media_file(13));
    msg["can_be_saved"] = json!(false);
    history(&mut s, vec![msg]);
    download(&mut s, 42, 100, 13, false);
    assert_eq!(request_count(&s, "downloadFile"), 0);
    s.consume(json!({"@type":"updateNewMessage","message":media_msg(42,101,media_file(14))}));
    download(&mut s, 42, 101, 14, false);
    assert_eq!(request_count(&s, "downloadFile"), 1);
    let _dispatched = dispatch(&mut s, "downloadFile");
    s.consume(
        json!({"@type":"updateChatHasProtectedContent","chat_id":42,"has_protected_content":true}),
    );
    assert_eq!(request_count(&s, "cancelDownloadFile"), 1);
    assert!(!s.view.rows[&101].media.as_ref().unwrap().can_save());
    download(&mut s, 42, 101, 14, false);
    assert_eq!(request_count(&s, "downloadFile"), 0);
}

#[cfg(unix)]
struct Temp(PathBuf);
#[cfg(unix)]
impl Temp {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        // Parallel actor fixtures can share the same wall-clock tick.
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).expect("temporary fixture nonce");
        let p = std::env::temp_dir().join(format!(
            "sedge-actor-{}-{:032x}",
            std::process::id(),
            u128::from_be_bytes(nonce)
        ));
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
    fn child(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    fn source(&self) -> PathBuf {
        let p = self.child("Test file.pdf");
        fs::write(&p, b"abc").unwrap();
        p
    }
    fn cache(&self) -> PathBuf {
        use std::os::unix::fs::DirBuilderExt;
        let p = self.child("files");
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        p
    }
}
#[cfg(unix)]
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
#[test]
fn complete_cache_path_must_be_private_owned_regular_file_inside_tdlib_root() {
    use std::os::unix::fs::symlink;
    let d = Temp::new();
    let cache = d.cache();
    let outside = d.source();
    let inside = cache.join("cached.pdf");
    fs::write(&inside, b"abc").unwrap();
    let alias = cache.join("link.pdf");
    symlink(&outside, &alias).unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    history(&mut s, vec![media_msg(42, 100, media_file(13))]);
    let mut f = media_file(13);
    f["local"]["is_downloading_completed"] = json!(true);
    for path in [&outside, &alias, &cache.join("../Test file.pdf")] {
        f["local"]["path"] = json!(path);
        file_update(&mut s, f.clone());
        assert!(s.view.rows[&100].local_media.is_none());
    }
    f["local"]["path"] = json!(inside);
    f["local"]["is_downloading_completed"] = json!(false);
    file_update(&mut s, f.clone());
    assert!(s.view.rows[&100].local_media.is_none());
    f["local"]["is_downloading_completed"] = json!(true);
    file_update(&mut s, f.clone());
    assert_eq!(
        s.view.rows[&100].local_media.as_ref().unwrap().as_path(),
        inside
    );
    let debug = format!("{:?}", s.view.rows[&100]);
    assert!(!debug.contains(inside.to_str().unwrap()));
    s.consume(
        json!({"@type":"updateChatHasProtectedContent","chat_id":42,"has_protected_content":true}),
    );
    assert!(s.view.rows[&100].local_media.is_none());
    file_update(&mut s, f);
    assert!(s.view.rows[&100].local_media.is_none());
}
#[cfg(unix)]
#[test]
fn document_permissions_and_checked_staging_are_bound_to_actual_send_terminal() {
    use std::os::unix::fs::MetadataExt;
    let d = Temp::new();
    let source = d.source();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, false, true);
    let selected = SelectedAttachment::new(&source, SendAttachmentKind::Document).unwrap();
    doc_send(&mut s, selected.clone());
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::SendFailed { chat_id: 42, .. })
    ));
    s.consume(json!({"@type":"updateChatPermissions","chat_id":42,"permissions":{"@type":"chatPermissions","can_send_documents":true,"can_send_basic_messages":false}}));
    assert_eq!(s.access.can_send(42), Some(false));
    assert_eq!(s.access.can_send_media(42, MediaKind::Document), Some(true));
    doc_send(&mut s, selected.clone());
    let req = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap();
    let staged = PathBuf::from(
        req["input_message_content"]["document"]["document"]["path"]
            .as_str()
            .unwrap(),
    );
    assert_ne!(staged, source);
    assert!(staged.starts_with(&d.0));
    assert_eq!(staged.file_name(), source.file_name());
    assert_eq!(fs::read(&staged).unwrap(), b"abc");
    assert_eq!(fs::metadata(&staged).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(staged.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(req["options"]["paid_message_star_count"], 0);
    assert_eq!(
        req["input_message_content"]["document"]["disable_content_type_detection"],
        true
    );
    fs::write(&source, b"new contents").unwrap();
    assert_eq!(fs::read(&staged).unwrap(), b"abc");
    let mut pending = media_msg(42, 500, media_file(13));
    pending["sending_state"] = json!({"@type":"messageSendingStatePending","sending_id":0});
    reply(&mut s, "sendMessage", pending);
    assert!(staged.exists());
    assert!(
        matches!(s.events.back(),Some(Event::DocumentTransfer{chat_id:42,transfer})if transfer.id==13)
    );
    s.events.clear();
    file_update(&mut s, media_file(99));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::DocumentTransfer { .. }))
    );
    let mut f = media_file(13);
    f["remote"]["is_uploading_completed"] = json!(true);
    file_update(&mut s, f);
    assert!(staged.exists());
    assert!(s.events.iter().any(
        |e| matches!(e,Event::DocumentTransfer{chat_id:42,transfer}if transfer.upload_completed)
    ));
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":media_msg(42,800,media_file(99))}));
    assert!(staged.exists());
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":media_msg(42,801,media_file(13))}));
    assert!(!staged.exists());
    assert!(!staged.parent().unwrap().exists());
    assert!(matches!(s.events.back(), Some(Event::Sent { chat_id: 42 })));
    // The original reviewed selection is now stale; a deliberate retry cannot
    // upload its replacement.
    doc_send(&mut s, selected);
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::SendFailed { chat_id: 42, .. })
    ));
}
#[cfg(unix)]
#[test]
fn staging_survives_unknown_reply_but_terminal_errors_cleanup() {
    let d = Temp::new();
    let source = d.source();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    let selected = SelectedAttachment::new(&source, SendAttachmentKind::Document).unwrap();
    doc_send(&mut s, selected.clone());
    let staged = PathBuf::from(
        s.requests
            .iter()
            .find(|r| r["@type"] == "sendMessage")
            .unwrap()["input_message_content"]["document"]["document"]["path"]
            .as_str()
            .unwrap(),
    );
    reply(
        &mut s,
        "sendMessage",
        json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN"}),
    );
    assert!(!staged.exists());
    doc_send(&mut s, selected.clone());
    let staged = PathBuf::from(
        s.requests
            .iter()
            .find(|r| r["@type"] == "sendMessage")
            .unwrap()["input_message_content"]["document"]["document"]["path"]
            .as_str()
            .unwrap(),
    );
    reply(&mut s, "sendMessage", json!({"@type":"ok"}));
    assert!(staged.exists());
    doc_send(&mut s, selected);
    assert_eq!(request_count(&s, "sendMessage"), 0);
    drop(s);
    assert!(!staged.exists());
}
#[cfg(unix)]
#[test]
fn staging_rejects_symlink_replacement_even_with_same_basename() {
    use std::os::unix::fs::symlink;
    let d = Temp::new();
    let source = d.source();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    let selected = SelectedAttachment::new(&source, SendAttachmentKind::Document).unwrap();
    let other = d.child("other.pdf");
    fs::write(&other, b"abc").unwrap();
    fs::remove_file(&source).unwrap();
    symlink(&other, &source).unwrap();
    doc_send(&mut s, selected);
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(matches!(s.events.back(), Some(Event::SendFailed { .. })));
    assert!(fs::read_dir(&d.0).unwrap().all(|x| {
        !x.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".upload-")
    }));
}
#[test]
fn late_history_has_factual_transfer_and_does_not_resurrect_replaced_media() {
    let mut s = ready();
    open(&mut s, true, true);
    let mut progress = media_file(13);
    progress["local"]["downloaded_size"] = json!(2);
    progress["local"]["is_downloading_active"] = json!(true);
    file_update(&mut s, progress);
    history(&mut s, vec![media_msg(42, 100, media_file(13))]);
    assert_eq!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .downloaded_size,
        Some(2)
    );
    assert!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .download_active
    );
    s.command(Command::LoadOlder {
        chat_id: 42,
        from_message_id: 100,
    });
    let edit = raw(42, 90, "replacement");
    s.consume(json!({"@type":"updateMessageContent","chat_id":42,"message_id":90,"new_content":edit["content"]}));
    history(&mut s, vec![media_msg(42, 90, media_file(14))]);
    assert!(s.view.rows[&90].media.is_none());
    assert!(s.view.rows[&90].local_media.is_none());
    assert_eq!(s.view.rows[&90].text, "replacement");
}
#[cfg(unix)]
#[test]
fn staged_send_early_terminal_waits_for_matching_native_response() {
    let d = Temp::new();
    let source = d.source();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    let selected = SelectedAttachment::new(&source, SendAttachmentKind::Document).unwrap();
    doc_send(&mut s, selected);
    let staged = PathBuf::from(
        s.requests
            .iter()
            .find(|r| r["@type"] == "sendMessage")
            .unwrap()["input_message_content"]["document"]["document"]["path"]
            .as_str()
            .unwrap(),
    );
    s.events.clear();
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":media_msg(42,801,media_file(13))}));
    assert!(staged.exists());
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    let mut pending = media_msg(42, 500, media_file(13));
    pending["sending_state"] = json!({"@type":"messageSendingStatePending","sending_id":0});
    reply(&mut s, "sendMessage", pending);
    assert!(!staged.exists());
    assert!(matches!(s.events.back(), Some(Event::Sent { chat_id: 42 })));
}
#[test]
fn media_specific_permissions_reject_restricted_member_and_paid_group() {
    let mut s = ready();
    s.access.chat(&json!({"id":42,"type":{"@type":"chatTypeSupergroup","supergroup_id":8},"permissions":{"can_send_basic_messages":false,"can_send_documents":true}}));
    s.access.group(&json!({"id":8,"status":{"@type":"chatMemberStatusRestricted","is_member":true,"permissions":{"can_send_basic_messages":true,"can_send_documents":false}}}),false);
    assert_eq!(
        s.access.can_send_media(42, MediaKind::Document),
        Some(false)
    );
    s.access.group(&json!({"id":8,"status":{"@type":"chatMemberStatusRestricted","is_member":true,"permissions":{"can_send_basic_messages":true,"can_send_documents":true}}}),false);
    assert_eq!(s.access.can_send_media(42, MediaKind::Document), Some(true));
    assert_eq!(s.access.can_send_media(42, MediaKind::Photo), None);
    s.access.group(&json!({"id":8,"paid_message_star_count":10,"status":{"@type":"chatMemberStatusCreator","is_member":true}}),false);
    assert_eq!(
        s.access.can_send_media(42, MediaKind::Document),
        Some(false)
    );
}
#[test]
fn incomplete_native_stop_can_be_retried_without_claiming_completion() {
    let mut s = ready();
    open(&mut s, true, true);
    history(&mut s, vec![media_msg(42, 100, media_file(13))]);
    download(&mut s, 42, 100, 13, false);
    let mut f = media_file(13);
    f["local"]["is_downloading_active"] = json!(true);
    reply(&mut s, "downloadFile", f.clone());
    f["local"]["is_downloading_active"] = json!(false);
    file_update(&mut s, f);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::MediaFailed { file_id: 13, .. }))
    );
    assert!(
        !s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .file()
            .download_completed
    );
    download(&mut s, 42, 100, 13, false);
    assert_eq!(request_count(&s, "downloadFile"), 1);
    let _dispatched = dispatch(&mut s, "downloadFile");
    s.consume(
        json!({"@type":"updateDeleteMessages","chat_id":42,"message_ids":[100],"from_cache":false}),
    );
    assert_eq!(request_count(&s, "cancelDownloadFile"), 1);
}

#[cfg(unix)]
#[test]
fn viewer_reopens_only_the_exact_verified_file_without_link_traversal() {
    use crate::media::{FileTransfer, LocalMedia};
    use std::os::unix::fs::symlink;
    let d = Temp::new();
    let cache = d.cache();
    let sub = cache.join("photos");
    fs::create_dir(&sub).unwrap();
    let path = sub.join("photo.jpg");
    fs::write(&path, b"abc").unwrap();
    let mut f = media_file(13);
    f["local"]["is_downloading_completed"] = json!(true);
    f["local"]["path"] = json!(path);
    let transfer = FileTransfer::from_file(&f).unwrap();
    let proof = LocalMedia::verify(&cache, &f, &transfer).unwrap();
    assert_eq!(proof.read_verified(13, 3).unwrap(), b"abc");
    assert!(proof.read_verified(14, 3).is_err());
    assert!(proof.read_verified(13, 2).is_err());
    let old = cache.join("old");
    fs::rename(&sub, &old).unwrap();
    symlink(&old, &sub).unwrap();
    assert!(proof.read_verified(13, 3).is_err());
    fs::remove_file(&sub).unwrap();
    fs::rename(&old, &sub).unwrap();
    // Even a same-length replacement is not the original downloaded data.
    let previous = sub.join("previous");
    fs::rename(&path, &previous).unwrap();
    fs::write(&path, b"xyz").unwrap();
    assert!(proof.read_verified(13, 3).is_err());
    fs::remove_file(&path).unwrap();
    symlink(&previous, &path).unwrap();
    assert!(proof.read_verified(13, 3).is_err());
}

#[cfg(unix)]
fn jpeg_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![];
    let pixels = vec![128u8; (width * height * 3) as usize];
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .unwrap();
    bytes
}
#[cfg(unix)]
fn set_photo_permission(s: &mut State, docs: bool, photos: bool) {
    s.consume(json!({"@type":"updateChatPermissions","chat_id":42,"permissions":{"@type":"chatPermissions","can_send_documents":docs,"can_send_photos":photos,"can_send_basic_messages":true}}))
}
#[cfg(unix)]
fn photo_send(s: &mut State, attachment: SelectedAttachment) {
    s.command(Command::SendPhoto {
        chat_id: 42,
        attachment,
        caption: "Reviewed JPEG".into(),
    })
}
#[cfg(unix)]
fn photo_msg(chat: i64, id: i64, file: Value) -> Value {
    json!({"@type":"message","id":id,"chat_id":chat,"date":123,"can_be_saved":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
        "content":{"@type":"messagePhoto","is_secret":false,"photo":{"@type":"photo","sizes":[{"@type":"photoSize","width":64,"height":48,"photo":file}]},
        "caption":{"@type":"formattedText","text":"Reviewed JPEG","entities":[]}}})
}
#[cfg(unix)]
#[test]
fn jpeg_review_uses_actual_decoded_format_geometry_and_strict_limits() {
    let d = Temp::new();
    let path = d.child("actual-image.not-jpg");
    fs::write(&path, jpeg_bytes(64, 48)).unwrap();
    let (proof, preview) = SelectedAttachment::select_jpeg(&path).unwrap();
    assert_eq!(proof.media_kind(), crate::media::MediaKind::Photo);
    assert_eq!((preview.width, preview.height), (64, 48));
    assert_eq!(preview.rgba.len(), 64 * 48 * 4);
    let wrong = d.child("fake.jpg");
    fs::write(&wrong, b"Not a JPEG").unwrap();
    assert!(
        SelectedAttachment::select_jpeg(&wrong)
            .err()
            .unwrap()
            .contains("JPEG")
    );
    let bytes = jpeg_bytes(64, 48);
    fs::write(&wrong, &bytes[..bytes.len() / 2]).unwrap();
    assert!(SelectedAttachment::select_jpeg(&wrong).is_err());
    let aspect = d.child("aspect.jpg");
    fs::write(&aspect, jpeg_bytes(41, 2)).unwrap();
    assert!(SelectedAttachment::select_jpeg(&aspect).is_err());
    // Forge only a JPEG header dimension; validation must reject before any giant
    // pixel buffer is allocated, even if the compressed body is tiny.
    let mut oversized = jpeg_bytes(64, 48);
    let sof = oversized
        .windows(2)
        .position(|v| v == [0xff, 0xc0])
        .unwrap();
    oversized[sof + 5..sof + 7].copy_from_slice(&5001u16.to_be_bytes());
    oversized[sof + 7..sof + 9].copy_from_slice(&5001u16.to_be_bytes());
    let geometry = d.child("giant.jpg");
    fs::write(&geometry, oversized).unwrap();
    assert!(SelectedAttachment::select_jpeg(&geometry).is_err());
    let huge = d.child("large.jpg");
    fs::write(&huge, &bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(10_000_001)
        .unwrap();
    assert!(
        SelectedAttachment::select_jpeg(&huge)
            .err()
            .unwrap()
            .contains("10 MB")
    );
}
#[cfg(unix)]
#[test]
fn photo_upload_requires_own_media_permission_and_exact_wire_file_progress_terminal() {
    use std::os::unix::fs::MetadataExt;
    let d = Temp::new();
    let path = d.child("real.jpeg-content");
    fs::write(&path, jpeg_bytes(64, 48)).unwrap();
    let (selection, _) = SelectedAttachment::select_jpeg(&path).unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    set_photo_permission(&mut s, true, false);
    s.publish_chats();
    assert_eq!(s.chats[&42].can_send_document, Some(true));
    assert_eq!(s.chats[&42].can_send_photo, Some(false));
    photo_send(&mut s, selection.clone());
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(matches!(
        s.events.back(),
        Some(Event::SendFailed { chat_id: 42, .. })
    ));
    set_photo_permission(&mut s, false, true);
    s.publish_chats();
    assert_eq!(s.chats[&42].can_send_document, Some(false));
    assert_eq!(s.chats[&42].can_send_photo, Some(true));
    photo_send(&mut s, selection.clone());
    assert_eq!(request_count(&s, "sendMessage"), 1);
    let r = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap();
    let content = &r["input_message_content"];
    assert_eq!(content["@type"], "inputMessagePhoto");
    assert_eq!(content["photo"]["width"], 64);
    assert_eq!(content["photo"]["height"], 48);
    assert_eq!(content["caption"]["text"], "Reviewed JPEG");
    assert_eq!(content["has_spoiler"], false);
    assert!(content["self_destruct_type"].is_null());
    let staged = PathBuf::from(content["photo"]["photo"]["path"].as_str().unwrap());
    assert_ne!(staged, path);
    assert_eq!(staged.file_name().unwrap(), "photo.jpg");
    assert!(staged.starts_with(&d.0));
    assert_eq!(fs::read(&staged).unwrap(), fs::read(&path).unwrap());
    assert_eq!(fs::metadata(&staged).unwrap().mode() & 0o777, 0o600);
    // A photo uploads through the same per-chat busy policy; text cannot race it.
    s.command(Command::SendText {
        chat_id: 42,
        text: "not now".into(),
    });
    assert_eq!(request_count(&s, "sendMessage"), 1);
    let mut pending = photo_msg(42, 500, media_file(13));
    pending["sending_state"] = json!({"@type":"messageSendingStatePending"});
    reply(&mut s, "sendMessage", pending);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::PhotoTransfer{chat_id:42,transfer}if transfer.id==13))
    );
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    s.events.clear();
    let mut unrelated = media_file(14);
    unrelated["remote"]["is_uploading_active"] = json!(true);
    file_update(&mut s, unrelated);
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::PhotoTransfer { .. } | Event::DocumentTransfer { .. }
    )));
    let mut related = media_file(13);
    related["remote"]["is_uploading_active"] = json!(true);
    related["remote"]["uploaded_size"] = json!(2);
    file_update(&mut s, related);
    assert!(s.events.iter().any(|e|matches!(e,Event::PhotoTransfer{chat_id:42,transfer}if transfer.id==13&&transfer.uploaded_size==Some(2))));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":499,"message":photo_msg(42,801,media_file(13))}));
    assert!(staged.exists());
    assert!(!s.events.iter().any(|e| matches!(e, Event::Sent { .. })));
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":photo_msg(42,802,media_file(13))}));
    assert!(!staged.exists());
    assert!(matches!(s.events.back(), Some(Event::Sent { chat_id: 42 })));
}
#[cfg(unix)]
#[test]
fn staged_photo_rechecks_replaced_source_and_forged_picker_dimensions() {
    let d = Temp::new();
    let source = d.child("picked.jpg");
    fs::write(&source, jpeg_bytes(64, 48)).unwrap();
    let (selection, _) = SelectedAttachment::select_jpeg(&source).unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    set_photo_permission(&mut s, true, true);
    fs::rename(&source, d.child("old.jpg")).unwrap();
    fs::write(&source, jpeg_bytes(64, 48)).unwrap();
    photo_send(&mut s, selection);
    assert_eq!(request_count(&s, "sendMessage"), 0);
    let forged = SelectedAttachment::new(
        &source,
        SendAttachmentKind::Photo {
            width: 48,
            height: 64,
        },
    )
    .unwrap();
    photo_send(&mut s, forged);
    assert_eq!(request_count(&s, "sendMessage"), 0);
    let invalid = d.child("not-a-photo.jpg");
    fs::write(&invalid, b"Not JPEG").unwrap();
    let forged = SelectedAttachment::new(
        &invalid,
        SendAttachmentKind::Photo {
            width: 64,
            height: 48,
        },
    )
    .unwrap();
    photo_send(&mut s, forged);
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(!fs::read_dir(&d.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".upload-")
    }));
}

#[cfg(unix)]
#[test]
fn paid_unknown_and_secret_photo_destinations_fail_closed() {
    let d = Temp::new();
    let path = d.child("picked.jpg");
    fs::write(&path, jpeg_bytes(64, 48)).unwrap();
    let (selection, _) = SelectedAttachment::select_jpeg(&path).unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"type":{"@type":"chatTypeSupergroup","supergroup_id":7},"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_documents":true,"can_send_photos":true}}}));
    s.command(Command::OpenChat(42));
    for group in [
        json!({"@type":"supergroup","id":7,"status":{"@type":"chatMemberStatusMember"},"paid_message_star_count":3}),
        json!({"@type":"supergroup","id":7,"status":{"@type":"chatMemberStatusMember"}}),
    ] {
        s.consume(json!({"@type":"updateSupergroup","supergroup":group}));
        assert_ne!(
            s.access.can_send_media(42, crate::media::MediaKind::Photo),
            Some(true)
        );
        photo_send(&mut s, selection.clone());
        assert_eq!(request_count(&s, "sendMessage"), 0);
    }
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"type":{"@type":"chatTypeSecret","secret_chat_id":1,"user_id":2},"permissions":{"can_send_photos":true}}}));
    photo_send(&mut s, selection);
    assert_eq!(request_count(&s, "sendMessage"), 0);
}

#[cfg(unix)]
#[test]
fn ordinary_photo_review_cannot_submit_inside_read_only_forum_scope() {
    use crate::forum::{ConversationKey as K, ForumCommand as C};
    let d = Temp::new();
    let path = d.child("topic-photo.jpg");
    fs::write(&path, jpeg_bytes(64, 48)).unwrap();
    let (attachment, _) = SelectedAttachment::select_jpeg(&path).unwrap();
    let mut s = loaded_forum();
    s.options.data_dir = d.0.clone();
    s.consume(json!({"@type":"updateChatPermissions","chat_id":TEST_FORUM_CHAT,
        "permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_photos":true}}));
    assert_eq!(
        s.access
            .can_send_media(TEST_FORUM_CHAT, crate::media::MediaKind::Photo),
        Some(true)
    );
    let key = K::forum(TEST_FORUM_CHAT, 1);
    forum_select(&mut s, key, 2);
    let send = |attachment| Command::SendPhoto {
        chat_id: TEST_FORUM_CHAT,
        attachment,
        caption: "Reviewed ordinary photo".into(),
    };
    assert!(send(attachment.clone()).requires_chat_scope());
    s.command(send(attachment.clone()));
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::Error(reason) if reason.contains("ordinary chat")))
    );
    s.command(Command::Forum(C::Close {
        chat_id: TEST_FORUM_CHAT,
        directory_generation: 1,
    }));
    s.command(send(attachment));
    let r = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap();
    assert_eq!(r["input_message_content"]["@type"], "inputMessagePhoto");
    assert_eq!(r["chat_id"], TEST_FORUM_CHAT);
    assert!(r["topic_id"].is_null());
}

#[cfg(unix)]
#[test]
fn outstanding_poll_creation_blocks_reviewed_photo_before_any_staging() {
    let d = Temp::new();
    let path = d.child("poll-attachment.jpeg");
    fs::write(&path, jpeg_bytes(12, 12)).unwrap();
    let (selection, _) = SelectedAttachment::select_jpeg(&path).unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    let native_chat = json!({"@type":"chat","id":42,"title":"Group",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"block_list":null,"has_protected_content":false,
        "permissions":{"@type":"chatPermissions","can_send_documents":true,"can_send_basic_messages":true,"can_send_photos":true,"can_send_polls":true}});
    s.consume(json!({"@type":"updateNewChat","chat":native_chat.clone()}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}}));
    s.command(Command::OpenChat(42));
    s.command(Command::RequestPollCreation {
        chat_id: 42,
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
                chat_id: 42,
                result: Ok(l),
                ..
            } => Some(l.clone()),
            _ => None,
        })
        .unwrap();
    s.command(Command::CreatePoll {
        chat_id: 42,
        generation: 1,
        token: limits.token,
        draft: crate::PollDraft {
            quiz: None,
            question: "Question?".into(),
            options: vec!["Answer".into()],
            is_anonymous: true,
            allows_multiple_answers: false,
            allows_revoting: true,
        },
    });
    assert!(s.send_busy(42));
    photo_send(&mut s, selection.clone());
    assert_eq!(request_count(&s, "sendMessage"), 0);
    assert!(!fs::read_dir(&d.0).unwrap().any(|x| {
        x.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".upload-")
    }));
    s.command(Command::CancelPollCreation {
        chat_id: 42,
        generation: 1,
    });
    assert!(!s.send_busy(42));
    photo_send(&mut s, selection);
    assert_eq!(request_count(&s, "sendMessage"), 1);
}

#[cfg(unix)]
#[test]
fn submitted_topic_text_reserves_photo_and_document_send_in_ordinary_chat() {
    use crate::forum::{ConversationKey as K, ForumCommand as F};
    let d = Temp::new();
    let jpg = d.child("ordinary.jpg");
    fs::write(&jpg, jpeg_bytes(64, 48)).unwrap();
    let (photo, _) = SelectedAttachment::select_jpeg(&jpg).unwrap();
    let doc = SelectedAttachment::new(&d.source(), SendAttachmentKind::Document).unwrap();
    let mut s = loaded_forum();
    s.options.data_dir = d.0.clone();
    s.consume(
        json!({"@type":"updateChatPermissions","chat_id":TEST_FORUM_CHAT,"permissions":{
            "can_send_basic_messages":true,"can_send_documents":true,"can_send_photos":true
        }}),
    );
    forum_select(&mut s, K::forum(TEST_FORUM_CHAT, 1), 2);
    s.command(Command::Forum(F::SendText {
        key: K::forum(TEST_FORUM_CHAT, 1),
        generation: 2,
        operation: 1,
        draft_revision: 1,
        text: "Topic pending".into(),
    }));
    reply(
        &mut s,
        "getChat",
        json!({"@type":"chat","id":TEST_FORUM_CHAT,"type":{"@type":"chatTypeSupergroup","supergroup_id":TEST_FORUM_GROUP,"is_channel":false},"permissions":{"can_send_basic_messages":true},"block_list":null}),
    );
    reply(&mut s, "getSupergroup", forum_group(true));
    reply(
        &mut s,
        "getForumTopic",
        topic_fixture(TEST_FORUM_CHAT, 1, "General", "99", 2),
    );
    assert_eq!(request_count(&s, "sendMessage"), 1);
    // Simulate the worker actually draining the native request, but not yet
    // obtaining its result. The same chat remains reserved across Back.
    let native = s.requests.remove(
        s.requests
            .iter()
            .position(|r| r["@type"] == "sendMessage")
            .unwrap(),
    );
    s.command(Command::Forum(F::Close {
        chat_id: TEST_FORUM_CHAT,
        directory_generation: 1,
    }));
    for selection in [
        Command::SendPhoto {
            chat_id: TEST_FORUM_CHAT,
            attachment: photo.clone(),
            caption: "Photo".into(),
        },
        Command::SendDocument {
            chat_id: TEST_FORUM_CHAT,
            attachment: doc,
            caption: "Document".into(),
        },
    ] {
        s.command(selection);
        assert_eq!(request_count(&s, "sendMessage"), 0);
        assert!(matches!(
            s.events.back(),
            Some(Event::SendFailed {
                chat_id: TEST_FORUM_CHAT,
                ..
            })
        ));
    }
    s.consume(json!({"@type":"error","code":403,"message":"CHAT_WRITE_FORBIDDEN","@extra":native["@extra"]}));
    s.command(Command::SendPhoto {
        chat_id: TEST_FORUM_CHAT,
        attachment: photo,
        caption: "Photo".into(),
    });
    let r = s
        .requests
        .iter()
        .find(|r| r["@type"] == "sendMessage")
        .unwrap();
    assert_eq!(r["input_message_content"]["@type"], "inputMessagePhoto");
    assert!(r["topic_id"].is_null());
}

#[cfg(target_os = "linux")]
#[test]
fn received_export_requires_fresh_scoped_native_save_permission() {
    let d = Temp::new();
    let cache = d.cache();
    let path = cache.join("attachment.pdf");
    fs::write(&path, b"abc").unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    let mut f = media_file(13);
    f["local"]["is_downloading_completed"] = json!(true);
    f["local"]["path"] = json!(path);
    let mut m = media_msg(42, 100, f);
    m["topic_id"] = Value::Null;
    m["is_outgoing"] = json!(false);
    history(&mut s, vec![m.clone()]);
    let proof = s.view.rows[&100].local_media.clone().unwrap();
    let prepare = |s: &mut State, ticket, chat_id, message_id, file_id| {
        s.command(Command::PrepareMediaExport {
            ticket,
            chat_id,
            message_id,
            file_id,
        })
    };
    prepare(&mut s, 1, 99, 100, 13);
    prepare(&mut s, 2, 42, 99, 13);
    prepare(&mut s, 3, 42, 100, 99);
    assert_eq!(request_count(&s, "getMessage"), 0);
    prepare(&mut s, 4, 42, 100, 13);
    assert_eq!(request_count(&s, "getMessage"), 1);
    assert_eq!(s.requests.last().unwrap()["chat_id"], 42);
    reply(&mut s, "getMessage", m.clone());
    assert!(
        matches!(s.events.back(),Some(Event::MediaExportPermission{ticket:4,result:Ok(p),..}) if p==&proof)
    );
    prepare(&mut s, 5, 42, 100, 13);
    let mut denied = m.clone();
    denied["can_be_saved"] = json!(false);
    reply(&mut s, "getMessage", denied);
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 5,
            result: Err(_),
            ..
        })
    ));
    prepare(&mut s, 6, 42, 100, 13);
    let mut spoiler = m.clone();
    spoiler["content"]["has_spoiler"] = json!(true);
    reply(&mut s, "getMessage", spoiler);
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 6,
            result: Err(_),
            ..
        })
    ));
    prepare(&mut s, 7, 42, 100, 13);
    s.consume(
        json!({"@type":"updateChatHasProtectedContent","chat_id":42,"has_protected_content":true}),
    );
    reply(&mut s, "getMessage", m);
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 7,
            result: Err(_),
            ..
        })
    ));
    assert_eq!(request_count(&s, "downloadFile"), 0);
    assert_eq!(fs::read(&path).unwrap(), b"abc");
}

#[cfg(target_os = "linux")]
#[test]
fn export_permission_cannot_resume_after_settings_or_a_scope_round_trip() {
    use crate::settings::SettingsCommand;
    let d = Temp::new();
    let path = d.cache().join("fixture.pdf");
    fs::write(&path, b"abc").unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    let mut f = media_file(13);
    f["local"]["is_downloading_completed"] = json!(true);
    f["local"]["path"] = json!(path);
    let mut m = media_msg(42, 100, f);
    m["topic_id"] = Value::Null;
    m["is_outgoing"] = json!(false);
    history(&mut s, vec![m.clone()]);
    let prepare = |s: &mut State, ticket| {
        s.command(Command::PrepareMediaExport {
            ticket,
            chat_id: 42,
            message_id: 100,
            file_id: 13,
        })
    };
    prepare(&mut s, 1);
    assert_eq!(request_count(&s, "getMessage"), 1);
    s.command(Command::Settings(SettingsCommand::Browse { generation: 1 }));
    prepare(&mut s, 2);
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 2,
            result: Err(_),
            ..
        })
    ));
    assert_eq!(request_count(&s, "getMessage"), 1);
    s.command(Command::Settings(SettingsCommand::Dismiss {
        generation: 1,
    }));
    reply(&mut s, "getMessage", m.clone());
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 1,
            result: Err(_),
            ..
        })
    ));
    prepare(&mut s, 3);
    reply(&mut s, "getMessage", m);
    assert!(matches!(
        s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 3,
            result: Ok(_),
            ..
        })
    ));
    assert_eq!(request_count(&s, "downloadFile"), 0);
    assert_eq!(fs::read(path).unwrap(), b"abc");
}

fn sticker_msg(chat: i64, id: i64, file: Value) -> Value {
    json!({"@type":"message","id":id,"chat_id":chat,"date":123,"can_be_saved":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
        "content":{"@type":"messageSticker","is_premium":false,"sticker":{"@type":"sticker",
        "id":"21","set_id":"9","width":128,"height":96,"emoji":"🦊",
        "format":{"@type":"stickerFormatWebp"},"full_type":{"@type":"stickerFullTypeRegular","premium_animation":null},
        "thumbnail":{"@type":"thumbnail","file":media_file(99)},"sticker":file}}})
}
#[test]
fn static_sticker_native_projection_requires_exact_regular_webp_metadata() {
    use crate::media::{MAX_STATIC_STICKER_BYTES, MediaAttachment, MediaKind};
    let base = sticker_msg(42, 100, media_file(13));
    let mut omitted = base.clone();
    omitted["content"]["sticker"]["full_type"]
        .as_object_mut()
        .unwrap()
        .remove("premium_animation");
    assert!(
        MediaAttachment::from_message(&omitted)
            .unwrap()
            .static_sticker()
            .is_some()
    );
    omitted["content"]["sticker"]["full_type"]["premium_animation"] = json!(false);
    assert!(
        MediaAttachment::from_message(&omitted)
            .unwrap()
            .static_sticker()
            .is_none()
    );
    let a = MediaAttachment::from_message(&base).unwrap();
    assert_eq!(a.kind, MediaKind::Sticker);
    let info = a.static_sticker().unwrap();
    assert_eq!(
        (info.width, info.height, info.emoji.as_str()),
        (128, 96, "🦊")
    );
    assert_eq!(a.file().id, 13);
    assert_eq!(a.download_request().unwrap()["file_id"], 13);
    for (path, value) in [
        ("/content/is_premium", json!(true)),
        ("/content/is_premium", Value::Null),
        (
            "/content/sticker/format",
            json!({"@type":"stickerFormatTgs"}),
        ),
        (
            "/content/sticker/format",
            json!({"@type":"stickerFormatWebm"}),
        ),
        ("/content/sticker/format", Value::Null),
        (
            "/content/sticker/full_type",
            json!({"@type":"stickerFullTypeMask","mask_position":null}),
        ),
        (
            "/content/sticker/full_type",
            json!({"@type":"stickerFullTypeCustomEmoji","custom_emoji_id":"42","needs_repainting":true}),
        ),
        (
            "/content/sticker/full_type/premium_animation",
            media_file(88),
        ),
        ("/content/sticker/width", json!(513)),
        ("/content/sticker/height", json!(0)),
        (
            "/content/sticker/sticker/size",
            json!(MAX_STATIC_STICKER_BYTES + 1),
        ),
    ] {
        let mut item = base.clone();
        *item.pointer_mut(path).unwrap() = value;
        let a = MediaAttachment::from_message(&item).unwrap();
        assert!(
            a.static_sticker().is_none(),
            "unsupported metadata at {path}"
        );
    }
    let mut item = base.clone();
    item["content"]["sticker"]["emoji"] = json!("\u{202e}🦊\n\u{2067}🦊");
    assert_eq!(
        MediaAttachment::from_message(&item)
            .unwrap()
            .static_sticker()
            .unwrap()
            .emoji,
        "🦊🦊"
    );
    item["can_be_saved"] = json!(false);
    assert!(
        MediaAttachment::from_message(&item)
            .unwrap()
            .download_request()
            .is_err()
    );
    item["self_destruct_type"] =
        json!({"@type":"messageSelfDestructTypeTimer","self_destruct_time":1});
    assert!(MediaAttachment::from_message(&item).is_none());
}
#[test]
fn static_sticker_projection_never_auto_fetches_thumbnail_or_file_and_requires_owned_target() {
    let mut s = ready();
    open(&mut s, true, true);
    history(&mut s, vec![sticker_msg(42, 100, media_file(13))]);
    assert_eq!(request_count(&s, "downloadFile"), 0);
    assert!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .static_sticker()
            .is_some()
    );
    assert!(s.view.rows[&100].local_media.is_none());
    download(&mut s, 42, 100, 99, false);
    download(&mut s, 42, 101, 13, false);
    download(&mut s, 43, 100, 13, false);
    assert_eq!(request_count(&s, "downloadFile"), 0);
    download(&mut s, 42, 100, 13, false);
    assert_eq!(request_count(&s, "downloadFile"), 1);
    let q = s
        .requests
        .iter()
        .find(|v| v["@type"] == "downloadFile")
        .unwrap();
    assert_eq!(q["file_id"], 13);
    // Metadata changing to an oversized cached file removes static viewer
    // eligibility even when the transfer preserves the same native file ID.
    let mut file = media_file(13);
    file["size"] = json!(crate::media::MAX_STATIC_STICKER_BYTES + 1);
    file_update(&mut s, file);
    assert!(
        s.view.rows[&100]
            .media
            .as_ref()
            .unwrap()
            .static_sticker()
            .is_none()
    );
}

#[test]
fn expiring_media_labels_never_project_generic_transfer_actions() {
    let mut s = ready();
    open(&mut s, true, true);
    let mut immediately = media_msg(42, 100, media_file(13));
    immediately["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
    let mut timer = media_msg(42, 101, media_file(14));
    timer["self_destruct_type"] =
        json!({"@type":"messageSelfDestructTypeTimer","self_destruct_time":60});
    let mut secret = media_msg(42, 102, media_file(15));
    secret["content"]["is_secret"] = json!(true);
    let mut malformed = media_msg(42, 103, media_file(16));
    malformed
        .as_object_mut()
        .unwrap()
        .remove("ephemeral_message_id");
    let mut expired = media_msg(42, 104, media_file(17));
    expired["content"] = json!({"@type":"messageExpiredVideo"});
    history(&mut s, vec![immediately, timer, secret, malformed, expired]);
    for (id, file, label) in [
        (100, 13, "View-once media unavailable"),
        (101, 14, "Self-destructing media unavailable"),
        (102, 15, "Secret media unavailable"),
        (103, 16, "Media lifetime unverified; preview unavailable"),
        (104, 17, "Expired media unavailable"),
    ] {
        let row = &s.view.rows[&id];
        assert_eq!(row.text, label);
        assert!(!row.is_text && row.media.is_none() && row.local_media.is_none());
        assert!(s.view.contexts[&id].ephemeral);
        download(&mut s, 42, id, file, false);
        s.command(Command::PrepareMediaExport {
            ticket: id as u64,
            chat_id: 42,
            message_id: id,
            file_id: file,
        });
    }
    assert_eq!(request_count(&s, "downloadFile"), 0);
    assert_eq!(request_count(&s, "getMessage"), 0);
    assert_eq!(request_count(&s, "viewMessages"), 0);
    assert_eq!(request_count(&s, "openMessageContent"), 0);
}

#[test]
fn unsent_download_is_withdrawn_when_source_expires_and_later_snapshot_cannot_restore() {
    let mut s = ready();
    open(&mut s, true, true);
    let old = media_msg(42, 100, media_file(13));
    history(&mut s, vec![old.clone()]);
    download(&mut s, 42, 100, 13, false);
    let generation = s.jobs.download_generation(13).unwrap();
    assert_eq!(request_count(&s, "downloadFile"), 1);
    s.events.clear();
    s.consume(
        json!({"@type":"updateMessageContent","chat_id":42,"message_id":100,
        "new_content":{"@type":"messageExpiredPhoto"}}),
    );
    assert_eq!(s.view.rows[&100].text, "Expired media unavailable");
    assert!(!s.jobs.active_transfers());
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e,Event::MediaDownloadSettled{generation:g,..}if *g==generation))
    );
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::MediaFailed{generation:g,cancel:false,..}if *g==generation))
    );
    // The queued original and a meaningless native cancellation never reach TDLib.
    let wires: Vec<_> = std::iter::from_fn(|| s.next_native_request()).collect();
    assert!(
        !wires
            .iter()
            .any(|v| matches!(kind(v), "downloadFile" | "cancelDownloadFile"))
    );
    s.consume(json!({"@type":"updateMessageContent","chat_id":42,"message_id":100,"new_content":old["content"]}));
    s.consume(json!({"@type":"updateNewMessage","message":old}));
    assert_eq!(s.view.rows[&100].text, "Expired media unavailable");
    assert!(s.view.rows[&100].media.is_none());
}

#[test]
fn ordinary_download_physically_rechecks_exact_current_source_after_navigation() {
    let mut allowed = ready();
    open(&mut allowed, true, true);
    history(&mut allowed, vec![media_msg(42, 100, media_file(13))]);
    download(&mut allowed, 42, 100, 13, false);
    let wires: Vec<_> = std::iter::from_fn(|| allowed.next_native_request()).collect();
    assert_eq!(
        wires
            .iter()
            .filter(|raw| kind(raw) == "downloadFile")
            .count(),
        1
    );
    assert!(allowed.jobs.active_transfers());
    let mut s = ready();
    open(&mut s, true, true);
    history(&mut s, vec![media_msg(42, 100, media_file(13))]);
    download(&mut s, 42, 100, 13, false);
    let generation = s.jobs.download_generation(13).unwrap();
    s.command(Command::OpenChat(99));
    let wires: Vec<_> = std::iter::from_fn(|| s.next_native_request()).collect();
    assert!(!wires.iter().any(|raw| kind(raw) == "downloadFile"));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::MediaFailed{generation:g,cancel:false,..}if *g==generation))
    );
    assert!(!s.jobs.active_transfers());
}

#[cfg(target_os = "linux")]
#[test]
fn live_expiry_revokes_verified_cached_proof_and_queued_save_permission() {
    let d = Temp::new();
    let path = d.cache().join("fixture.pdf");
    fs::write(&path, b"abc").unwrap();
    let mut s = ready();
    s.options.data_dir = d.0.clone();
    open(&mut s, true, true);
    let mut f = media_file(13);
    f["local"]["is_downloading_completed"] = json!(true);
    f["local"]["path"] = json!(path);
    let mut m = media_msg(42, 100, f);
    m["is_outgoing"] = json!(false);
    history(&mut s, vec![m.clone()]);
    assert!(s.view.rows[&100].local_media.is_some());
    s.command(Command::PrepareMediaExport {
        ticket: 1,
        chat_id: 42,
        message_id: 100,
        file_id: 13,
    });
    assert_eq!(request_count(&s, "getMessage"), 1);
    m["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
    s.consume(json!({"@type":"updateNewMessage","message":m}));
    assert_eq!(s.view.rows[&100].text, "View-once media unavailable");
    assert!(s.view.rows[&100].media.is_none() && s.view.rows[&100].local_media.is_none());
    let wires: Vec<_> = std::iter::from_fn(|| s.next_native_request()).collect();
    assert!(!wires.iter().any(|raw| kind(raw) == "getMessage"));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::MediaExportPermission {
            ticket: 1,
            result: Err(_),
            ..
        }
    )));
    assert_eq!(fs::read(path).unwrap(), b"abc");
}
