//! Native-shaped read-only fixtures. No Telegram login, connection or file request.
use super::*;
use crate::profile_photos::{self as p, Command as C, Event as E, Permit};
const CHAT: i64 = 71;
fn user(typ: &str, photo: i64) -> Value {
    json!({"@type":"user","id":CHAT,"first_name":"Ada","last_name":"Fixture","type":{"@type":typ},"have_access":true,"is_support":false,"restriction_info":null,
        "profile_photo":{"@type":"profilePhoto","id":photo.to_string()}})
}
fn chat() -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Ada Fixture","type":{"@type":"chatTypePrivate","user_id":CHAT},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true}})
}
fn fixture() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateUser","user":user("userTypeRegular",501)}));
    s.consume(json!({"@type":"updateNewChat","chat":chat()}));
    s.command(Command::OpenChat(CHAT));
    assert_eq!(s.view.chat, CHAT);
    s.requests.clear();
    s.pending.clear();
    s.events.clear();
    s
}
fn open(s: &mut State, g: u64) -> Permit {
    let permit = Permit::new(g);
    s.command(Command::ProfilePhotos(C::Browse {
        chat: CHAT,
        generation: g,
        permit: permit.clone(),
    }));
    permit
}
fn physical(s: &mut State, ty: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        if kind(&q) == ty {
            return q;
        }
        assert!(!matches!(
            kind(&q),
            "getUserProfilePhotos"
                | "downloadFile"
                | "getFile"
                | "openMessageContent"
                | "viewMessages"
                | "sendMessage"
        ));
    }
    panic!("missing {ty}");
}
fn answer(s: &mut State, ty: &str, v: Value) {
    let q = physical(s, ty);
    wire_reply(s, &q, v);
}
fn file(id: i32, size: u64, complete: bool, path: &str) -> Value {
    json!({"@type":"file","id":id,"size":size,"expected_size":size,
    "local":{"@type":"localFile","path":path,"can_be_downloaded":true,"is_downloading_active":false,"is_downloading_completed":complete,"download_offset":0,"downloaded_prefix_size":if complete{size}else{0},"downloaded_size":if complete{size}else{0}},
    "remote":{"@type":"remoteFile","id":format!("remote-{id}"),"unique_id":format!("unique-{id}"),"is_uploading_completed":true}})
}
fn photo(id: i64, file_id: i32) -> Value {
    json!({"@type":"chatPhoto","id":id.to_string(),"added_date":1780000000,"sizes":[{"@type":"photoSize","width":320,"height":180,"photo":file(file_id,10,false,"")}],"animation":null,"small_animation":null,"sticker":null})
}
fn page(total: u32, photos: Vec<Value>) -> Value {
    json!({"@type":"chatPhotos","total_count":total,"photos":photos})
}
fn begin(s: &mut State, g: u64, raw: Value) -> Permit {
    let p = open(s, g);
    answer(s, "getChat", chat());
    answer(s, "getUser", user("userTypeRegular", 501));
    let q = physical(s, "getUserProfilePhotos");
    assert_eq!(q["user_id"], CHAT);
    assert_eq!(q["offset"], 0);
    assert_eq!(q["limit"], p::PAGE_SIZE);
    wire_reply(s, &q, raw);
    p
}
fn choose(s: &mut State, g: u64, ordinal: u32) {
    s.command(Command::ProfilePhotos(C::View {
        generation: g,
        ordinal,
    }));
    let q = physical(s, "getUser");
    assert_eq!(q["user_id"], CHAT);
    wire_reply(s, &q, user("userTypeRegular", 501));
}
fn no_photo_fetch(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert!(!matches!(
            kind(&q),
            "getUserProfilePhotos"
                | "downloadFile"
                | "getFile"
                | "openMessageContent"
                | "viewMessages"
                | "sendMessage"
        ));
    }
}
fn closed(s: &State, g: u64) -> bool {
    s.events
        .iter()
        .any(|e| matches!(e,Event::ProfilePhotos(E::Closed{generation,..})if *generation==g))
}
#[test]
fn explicit_bounded_page_and_one_exact_file_are_independently_requested() {
    let mut s = fixture();
    begin(
        &mut s,
        1,
        page(3, vec![photo(501, 61), photo(502, 62), photo(503, 63)]),
    );
    assert!(s.events.iter().any(
        |e| matches!(e,Event::ProfilePhotos(E::Page{rows,total:3,more:false,..})if rows.len()==3)
    ));
    no_photo_fetch(&mut s);
    choose(&mut s, 1, 2);
    let q = physical(&mut s, "getFile");
    assert_eq!(q["file_id"], 62);
    wire_reply(&mut s, &q, file(62, 10, false, ""));
    let q = physical(&mut s, "downloadFile");
    assert_eq!(q["file_id"], 62);
    assert_eq!(q["limit"], p::MAX_BYTES);
    assert_eq!(q["offset"], 0);
    assert_eq!(q["synchronous"], true);
    // This local fixture is a verified cache file. It is not a cloud download.
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::DirBuilderExt};
        let root = std::env::temp_dir().join(format!(
            "sedge-profile-photo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let _cleanup = Temp(root.clone());
        let files = root.join("files");
        fs::DirBuilder::new().mode(0o700).create(&files).unwrap();
        let path = files.join("photo");
        let bytes = b"TEST-BYTES";
        fs::write(&path, bytes).unwrap();
        s.options.data_dir = root;
        wire_reply(&mut s, &q, file(62, 10, true, path.to_str().unwrap()));
        let ready = s
            .events
            .iter()
            .find_map(|e| match e {
                Event::ProfilePhotos(E::Photo {
                    ordinal: 2,
                    result: Ok(x),
                    ..
                }) => Some(x),
                _ => None,
            })
            .expect("exact local file");
        assert_eq!(ready.file_id, 62);
        assert_eq!(ready.proof.read_verified(62, p::MAX_BYTES).unwrap(), bytes);
        // A changed native cache update revokes the visible image; it never creates a new proof.
        s.consume(json!({"@type":"updateFile","file":file(62,10,false,"")}));
        assert!(closed(&s, 1));
    }
    #[cfg(not(unix))]
    {
        wire_reply(&mut s, &q, file(62, 10, false, ""));
    }
    no_photo_fetch(&mut s);
}
#[test]
fn explicit_next_page_respects_offsets_cap_and_duplicate_ids() {
    let mut s = fixture();
    begin(
        &mut s,
        1,
        page(70, (0..10).map(|n| photo(501 + n, 61 + n as i32)).collect()),
    );
    no_photo_fetch(&mut s);
    for offset in [10, 20, 30, 40] {
        s.command(Command::ProfilePhotos(C::More { generation: 1 }));
        answer(&mut s, "getUser", user("userTypeRegular", 501));
        let q = physical(&mut s, "getUserProfilePhotos");
        assert_eq!(q["offset"], offset);
        assert_eq!(q["limit"], 10);
        wire_reply(
            &mut s,
            &q,
            page(
                70,
                (offset..offset + 10)
                    .map(|n| photo(501 + n, 61 + n as i32))
                    .collect(),
            ),
        );
        no_photo_fetch(&mut s);
    }
    assert!(s.events.iter().any(|e|matches!(e,Event::ProfilePhotos(E::Page{rows,capped:true,more:false,..})if rows.len()==50)));
    s.command(Command::ProfilePhotos(C::More { generation: 1 }));
    no_photo_fetch(&mut s);
    let mut s = fixture();
    begin(&mut s, 1, page(5, vec![photo(501, 61), photo(502, 62)]));
    s.command(Command::ProfilePhotos(C::More { generation: 1 }));
    answer(&mut s, "getUser", user("userTypeRegular", 501));
    answer(
        &mut s,
        "getUserProfilePhotos",
        page(5, vec![photo(502, 62)]),
    );
    assert!(closed(&s, 1));
    no_photo_fetch(&mut s);
}
#[test]
fn foreign_file_or_oversized_unavailable_photo_is_not_downloaded() {
    let mut s = fixture();
    let mut giant = photo(503, 63);
    giant["sizes"][0]["photo"]["size"] = json!(p::MAX_BYTES + 1);
    begin(
        &mut s,
        1,
        page(3, vec![photo(501, 61), photo(502, 62), giant]),
    );
    assert!(
        s.events.iter().any(
            |e| matches!(e,Event::ProfilePhotos(E::Page{unavailable:1,rows,..})if rows.len()==2)
        )
    );
    s.command(Command::ProfilePhotos(C::View {
        generation: 1,
        ordinal: 3,
    }));
    no_photo_fetch(&mut s);
    choose(&mut s, 1, 1);
    answer(&mut s, "getFile", file(62, 10, false, ""));
    no_photo_fetch(&mut s);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ProfilePhotos(E::Photo {
            ordinal: 1,
            result: Err(_),
            ..
        })
    )));
    choose(&mut s, 1, 2);
    let mut changed = file(62, 10, false, "");
    changed["remote"]["unique_id"] = "different".into();
    answer(&mut s, "getFile", changed);
    no_photo_fetch(&mut s);
}
#[test]
fn revoked_view_drops_queued_requests_and_late_download_cannot_restore_photo() {
    let mut s = fixture();
    let permit = begin(&mut s, 1, page(1, vec![photo(501, 61)]));
    choose(&mut s, 1, 1);
    answer(&mut s, "getFile", file(61, 10, false, ""));
    permit.revoke();
    no_photo_fetch(&mut s);
    assert!(closed(&s, 1));
    let mut s = fixture();
    begin(&mut s, 1, page(1, vec![photo(501, 61)]));
    choose(&mut s, 1, 1);
    answer(&mut s, "getFile", file(61, 10, false, ""));
    let q = physical(&mut s, "downloadFile");
    s.command(Command::ProfilePhotos(C::Dismiss { generation: 1 }));
    open(&mut s, 2);
    assert!(closed(&s, 2));
    wire_reply(&mut s, &q, file(61, 10, false, ""));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::ProfilePhotos(E::Photo { .. })))
    );
    let _ = open(&mut s, 3);
    assert!(matches!(kind(&physical(&mut s, "getChat")), "getChat"));
}
#[test]
fn native_peer_change_protected_chat_and_empty_history_are_distinct() {
    let mut s = fixture();
    open(&mut s, 1);
    let mut changed = chat();
    changed["has_protected_content"] = true.into();
    answer(&mut s, "getChat", changed);
    assert!(closed(&s, 1));
    no_photo_fetch(&mut s);
    let mut s = fixture();
    open(&mut s, 1);
    answer(&mut s, "getChat", chat());
    answer(&mut s, "getUser", user("userTypeBot", 501));
    assert!(closed(&s, 1));
    no_photo_fetch(&mut s);
    let mut s = fixture();
    begin(&mut s, 1, page(0, vec![]));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::ProfilePhotos(E::Page{total:0,rows,..})if rows.is_empty()))
    );
    no_photo_fetch(&mut s);
    s.consume(json!({"@type":"updateUser","user":user("userTypeRegular",502)}));
    assert!(closed(&s, 1));
}

#[test]
fn profile_download_still_requires_exact_native_file_owner() {
    let mut s = fixture();
    begin(&mut s, 1, page(1, vec![photo(501, 61)]));
    choose(&mut s, 1, 1);
    answer(&mut s, "getFile", file(61, 10, false, ""));
    // Any changed or unowned ordinary request must still be rejected by the
    // media dispatcher, independently of a profile gallery being open.
    let q = s
        .requests
        .iter_mut()
        .find(|r| kind(r) == "downloadFile")
        .unwrap();
    q["file_id"] = json!(62);
    no_photo_fetch(&mut s);
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::ProfilePhotos(E::Photo { result: Ok(_), .. })))
    );
}
