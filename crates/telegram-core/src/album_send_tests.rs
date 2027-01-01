use super::*;
use crate::{
    album_upload::{Command as A, Event as E, ItemStatus as I, Outcome as O, Permit},
    media::SelectedAlbum,
};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
const CHAT: i64 = 42;
struct Fixture {
    dir: PathBuf,
    paths: Vec<PathBuf>,
}
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sedge-album-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let paths = vec![
            dir.join("first.jpg"),
            dir.join("second.jpg"),
            dir.join("third.jpg"),
        ];
        for (i, p) in paths.iter().enumerate() {
            let image = image::RgbImage::from_fn(16 + i as u32 * 4, 12 + i as u32 * 2, |x, y| {
                image::Rgb([(x * 5) as u8, (y * 8) as u8, (i * 60) as u8])
            });
            let mut writer = fs::File::create(p).unwrap();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 90)
                .encode_image(&image)
                .unwrap();
        }
        Self { dir, paths }
    }
    fn selection(&self) -> SelectedAlbum {
        SelectedAlbum::select_jpegs(&self.paths).unwrap().0
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
fn chat(allowed: bool) -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Album fixture","type":{"@type":"chatTypeBasicGroup","basic_group_id":7},
         "block_list":null,"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true,
         "can_send_documents":true,"can_send_photos":allowed,"can_send_videos":false,"can_send_voice_notes":true,"can_send_polls":true},"positions":[]})
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}})
}
fn setup(f: &Fixture) -> State {
    let mut s = ready();
    s.options.data_dir = f.dir.clone();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.command(Command::OpenChat(CHAT));
    assert_eq!(s.access.can_send_photo_album(CHAT), Some(true));
    assert_eq!(s.access.can_send_video(CHAT), Some(false));
    s
}
fn review(s: &mut State, album: SelectedAlbum) -> (u64, Permit) {
    let permit = Permit::new(CHAT, 1);
    s.command(Command::AlbumUpload(A::Review {
        chat_id: CHAT,
        generation: 1,
        permit: permit.clone(),
        album,
    }));
    reply(s, "getChat", chat(true));
    reply(s, "getBasicGroup", group());
    let token = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::AlbumUpload(E::Ready {
                chat_id: CHAT,
                generation: 1,
                result: Ok(t),
            }) => Some(*t),
            _ => None,
        })
        .expect("fresh album grant");
    assert!(permit.is_allowed());
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "sendMessageAlbum" || r["@type"] == "sendMessage")
    );
    (token, permit)
}
fn confirm(s: &mut State, t: u64, p: &Permit) {
    s.command(Command::AlbumUpload(A::Confirm {
        chat_id: CHAT,
        generation: 1,
        token: t,
        permit: p.clone(),
        caption: "First photo only".into(),
    }));
    reply(s, "getChat", chat(true));
    reply(s, "getBasicGroup", group());
}
fn queued(s: &State) -> Value {
    s.requests
        .iter()
        .find(|q| q["@type"] == "sendMessageAlbum")
        .unwrap()
        .clone()
}
fn physical(s: &mut State) -> Option<Value> {
    while let Some(q) = s.next_native_request() {
        if q["@type"] == "sendMessageAlbum" {
            return Some(q);
        }
        assert_ne!(q["@type"], "sendMessage");
    }
    None
}
fn outcome(s: &State, t: u64) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::AlbumUpload(E::Result {
            chat_id: CHAT,
            generation: 1,
            token,
            outcome,
        }) if *token == t => Some(outcome),
        _ => None,
    })
}
fn photo(id: i64, caption: &str, group: i64, sending: Value) -> Value {
    json!({"@type":"message","chat_id":CHAT,"id":id,"is_outgoing":true,"date":1_798_688_000,"topic_id":null,"scheduling_state":null,
      "media_album_id":group.to_string(),"sending_state":sending,"self_destruct_in":0.0,"ephemeral_message_id":0,"self_destruct_type":null,
      "content":{"@type":"messagePhoto","is_secret":false,"caption":{"@type":"formattedText","text":caption,"entities":[]}}})
}
fn pending(token: u64) -> Value {
    let messages: Vec<_> = (0..3)
        .map(|i| {
            photo(
                505 + i * 8,
                if i == 0 { "First photo only" } else { "" },
                -934,
                json!({"@type":"messageSendingStatePending","sending_id":token}),
            )
        })
        .collect();
    json!({"@type":"messages","total_count":3,"messages":messages})
}
fn succeeded(old: i64, server: i64, group: i64) -> Value {
    json!({"@type":"updateMessageSendSucceeded","old_message_id":old,"message":photo(server,"",group,Value::Null)})
}
fn failed(old: i64) -> Value {
    json!({"@type":"updateMessageSendFailed","old_message_id":old,"message":photo(old,"",-934,json!({"@type":"messageSendingStateFailed"})),"error":{"@type":"error","code":400,"message":"Fixture photo rejected"}})
}
fn staged(r: &Value) -> Vec<PathBuf> {
    r["input_message_contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| PathBuf::from(p["photo"]["photo"]["path"].as_str().unwrap()))
        .collect()
}
#[test]
fn album_exact_one_group_order_caption_and_individual_partial_results() {
    let fixture = Fixture::new();
    let mut s = setup(&fixture);
    let mut album = fixture.selection();
    assert!(album.swap(0, 2));
    let (t, p) = review(&mut s, album);
    confirm(&mut s, t, &p);
    let q = queued(&s);
    let contents = q["input_message_contents"].as_array().unwrap();
    assert_eq!(contents.len(), 3);
    assert_eq!(q["options"]["sending_id"], t);
    assert_eq!(q["topic_id"], Value::Null);
    assert_eq!(q["reply_to"], Value::Null);
    for (i, (c, w)) in contents.iter().zip([24, 20, 16]).enumerate() {
        assert_eq!(c["@type"], "inputMessagePhoto");
        assert_eq!(c["photo"]["width"], w);
        assert_eq!(
            c["caption"]["text"],
            if i == 0 { "First photo only" } else { "" }
        );
    }
    let paths = staged(&q);
    for (p, source) in paths.iter().zip(fixture.paths.iter().rev()) {
        assert_ne!(p, source);
        assert_eq!(fs::read(p).unwrap(), fs::read(source).unwrap());
    }
    assert_eq!(physical(&mut s), Some(q.clone()));
    assert!(s.send_busy(CHAT));
    // Exact early event may arrive before native reply. A different temporary
    // ID must not settle any requested item.
    s.consume(succeeded(537, 3 << 20, 777));
    s.consume(succeeded(513, 2 << 20, 777));
    wire_reply(&mut s, &q, pending(t));
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,grouped:false})if matches!(&items[0],I::Pending)&&matches!(&items[1],I::Delivered{message_id,..}if *message_id==2<<20)&&matches!(&items[2],I::Pending))
    );
    assert!(!paths[1].exists());
    assert!(paths[0].exists() && paths[2].exists());
    s.consume(failed(505));
    assert!(!paths[0].exists());
    assert!(s.send_busy(CHAT));
    s.consume(succeeded(521, 4 << 20, 777));
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:true,grouped:false})if matches!(&items[0],I::Failed(_))&&matches!(&items[1],I::Delivered{..})&&matches!(&items[2],I::Delivered{..}))
    );
    assert!(paths.iter().all(|p| !p.exists()));
    assert!(!s.send_busy(CHAT));
}
#[test]
fn album_success_requires_all_exact_final_group_and_all_individual_terminals() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).unwrap();
    wire_reply(&mut s, &q, pending(t));
    assert!(matches!(
        outcome(&s, t),
        Some(O::Items {
            settled: false,
            grouped: false,
            ..
        })
    ));
    for i in 0..3 {
        s.consume(succeeded(505 + i * 8, (i + 1) << 20, 778));
    }
    assert!(matches!(
        outcome(&s, t),
        Some(O::Items {
            settled: true,
            grouped: true,
            ..
        })
    ));
    assert!(!s.send_busy(CHAT));
}
#[test]
fn malformed_native_reply_never_infers_sent_or_releases_unverified_items() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).unwrap();
    let paths = staged(&q);
    let mut wrong = pending(t);
    wrong["messages"][1]["sending_state"]["sending_id"] = json!(t + 1);
    wire_reply(&mut s, &q, wrong);
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,grouped:false})if items.iter().all(|i|matches!(i,I::Unverified(_))))
    );
    s.consume(succeeded(505, 1 << 20, 778));
    assert!(s.send_busy(CHAT));
    assert!(paths.iter().all(|p| p.exists()));
    s.command(Command::SendText {
        chat_id: CHAT,
        text: "Not sent while owner is uncertain".into(),
    });
    assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    s.finish_album_session();
    assert!(paths.iter().all(|p| !p.exists()));
    assert!(!s.send_busy(CHAT));
}
#[test]
fn exact_deleted_pending_item_remains_unverified_until_actual_terminal() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).unwrap();
    wire_reply(&mut s, &q, pending(t));
    s.consume(json!({"@type":"updateDeleteMessages","chat_id":CHAT,"message_ids":[505,777],"is_permanent":true,"from_cache":false}));
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,..})if matches!(&items[0],I::Unverified(_))&&matches!(&items[1],I::Pending))
    );
    s.consume(succeeded(505, 1 << 20, 778));
    s.consume(succeeded(513, 2 << 20, 778));
    s.consume(succeeded(521, 3 << 20, 778));
    assert!(matches!(
        outcome(&s, t),
        Some(O::Items {
            settled: true,
            grouped: true,
            ..
        })
    ));
}
#[test]
fn changed_selection_or_revoked_physical_permit_drops_all_prepared_copies() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = queued(&s);
    let paths = staged(&q);
    p.revoke();
    assert!(physical(&mut s).is_none());
    assert!(matches!(outcome(&s, t), Some(O::Rejected(_))));
    assert!(paths.iter().all(|p| !p.exists()));
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    fs::write(&f.paths[1], fs::read(&f.paths[0]).unwrap()).unwrap();
    confirm(&mut s, t, &p);
    assert!(physical(&mut s).is_none());
    assert!(matches!(outcome(&s, t), Some(O::Rejected(_))));
}
#[test]
fn jpeg_order_picker_bounds_and_fresh_permission_are_not_stale_generic_photo_grant() {
    let f = Fixture::new();
    assert!(SelectedAlbum::select_jpegs(&f.paths[..1]).is_err());
    assert!(SelectedAlbum::select_jpegs(&[f.paths[0].clone(), f.paths[0].clone()]).is_err());
    let (_, preview) = SelectedAlbum::select_jpegs(&f.paths).unwrap();
    assert_eq!(
        preview
            .iter()
            .map(|p| (p.width, p.height))
            .collect::<Vec<_>>(),
        vec![(16, 12), (20, 14), (24, 16)]
    );
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    s.command(Command::AlbumUpload(A::Confirm {
        chat_id: CHAT,
        generation: 1,
        token: t,
        permit: p.clone(),
        caption: "First photo only".into(),
    }));
    reply(&mut s, "getChat", chat(false));
    assert!(matches!(outcome(&s, t), Some(O::Rejected(_))));
    assert!(physical(&mut s).is_none());
    assert!(!p.is_allowed());
}

#[test]
fn member_roster_and_album_native_owner_are_mutually_exclusive_without_withdrawing_album() {
    information_scope_keeps_album_owner(false);
}

#[test]
fn group_information_and_album_native_owner_are_mutually_exclusive_without_withdrawal() {
    information_scope_keeps_album_owner(true);
}

fn information_scope_keeps_album_owner(group_info: bool) {
    use crate::{
        group_info::{Command as G, Event as GE},
        members::{MemberCommand as MC, MemberEvent as ME},
    };
    let browse = |s: &mut State, generation| {
        s.command(if group_info {
            Command::GroupInfo(G::Browse {
                chat_id: CHAT,
                generation,
            })
        } else {
            Command::Members(MC::Browse {
                chat_id: CHAT,
                generation,
            })
        })
    };
    let rejected = |s: &State, g: u64| {
        assert!(s.events.iter().any(|e| match e {
            Event::Members(ME::Unavailable {
                chat_id: CHAT,
                generation,
                ..
            }) if !group_info => *generation == g,
            Event::GroupInfo(GE::Ready {
                chat_id: CHAT,
                generation,
                result: Err(_),
            }) if group_info => *generation == g,
            _ => false,
        }))
    };
    let f = Fixture::new();
    let mut s = setup(&f);
    let (token, permit) = review(&mut s, f.selection());
    browse(&mut s, 1);
    rejected(&s, 1);
    assert!(!s.members_open() && !s.group_info_open());
    assert!(
        permit.is_allowed(),
        "rejected roster must not revoke approved album review"
    );
    s.command(Command::MessageReadDate(
        crate::message_read_date::Command::Lookup {
            chat_id: CHAT,
            message_id: 5 << 20,
            generation: 1,
        },
    ));
    assert!(permit.is_allowed() && !s.read_date_active());
    assert!(
        !s.requests
            .iter()
            .any(|q| q["@type"] == "getMessageReadDate")
    );
    confirm(&mut s, token, &permit);
    let q = queued(&s);
    let paths = staged(&q);
    browse(&mut s, 2);
    rejected(&s, 2);
    assert!(permit.is_allowed() && paths.iter().all(|path| path.exists()));
    assert_eq!(physical(&mut s), Some(q.clone()));
    browse(&mut s, 3);
    rejected(&s, 3);
    assert!(s.send_busy(CHAT) && paths.iter().all(|path| path.exists()));
    wire_reply(&mut s, &q, pending(token));
    for i in 0..3 {
        s.consume(succeeded(505 + i * 8, (i + 1) << 20, 778));
    }
    assert!(!s.send_busy(CHAT));
    browse(&mut s, 4);
    assert_eq!(s.members_open(), !group_info);
    assert_eq!(s.group_info_open(), group_info);
    let second = Permit::new(CHAT, 2);
    s.command(Command::AlbumUpload(A::Review {
        chat_id: CHAT,
        generation: 2,
        permit: second.clone(),
        album: f.selection(),
    }));
    assert!(!second.is_allowed());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::AlbumUpload(E::Ready {
            chat_id: CHAT,
            generation: 2,
            result: Err(_)
        })
    )));
    assert_eq!(s.members_open(), !group_info);
    assert_eq!(s.group_info_open(), group_info);
    assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessageAlbum"));
}

#[test]
fn genuine_ordinary_receipt_is_revoked_before_album_review_and_cannot_resume_during_wire_owner() {
    use crate::read_receipts::{Command as RC, Event as RE, Permit as ReadPermit, Stamp};
    const MID: i64 = 5 << 20;
    let f = Fixture::new();
    let mut s = setup(&f);
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let mut current = chat(true);
    current["last_read_inbox_message_id"] = json!(1 << 20);
    current["unread_count"] = json!(2);
    current["is_marked_as_unread"] = json!(false);
    s.consume(json!({"@type":"updateNewChat","chat":current}));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let mut row = raw(CHAT, MID, "Actual fixture text");
    row["topic_id"] = Value::Null;
    history(&mut s, vec![row]);
    let scope = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ReadReceipts(RE::Context { scope }) => Some(*scope),
            _ => None,
        })
        .flatten()
        .expect("ordinary confirmed native read context");
    let stamp = Stamp::text_row(&s.view.rows[&MID]).unwrap();
    let reading = ReadPermit::new();
    s.command(Command::ReadReceipts(RC::View {
        scope,
        message_id: MID,
        stamp,
        permit: reading.clone(),
    }));
    assert!(reading.is_live() && s.requests.iter().any(|q| q["@type"] == "viewMessages"));
    let (token, owner) = review(&mut s, f.selection());
    assert!(reading.is_revoked());
    assert!(!s.requests.iter().any(|q| q["@type"] == "viewMessages"));
    let stale = ReadPermit::new();
    s.command(Command::ReadReceipts(RC::View {
        scope,
        message_id: MID,
        stamp,
        permit: stale.clone(),
    }));
    assert!(stale.is_revoked() && owner.is_allowed());
    confirm(&mut s, token, &owner);
    let q = physical(&mut s).expect("actual album not withdrawn by receipt");
    let paths = staged(&q);
    let stale = ReadPermit::new();
    s.command(Command::ReadReceipts(RC::View {
        scope,
        message_id: MID,
        stamp,
        permit: stale.clone(),
    }));
    assert!(stale.is_revoked() && paths.iter().all(|p| p.exists()) && s.send_busy(CHAT));
    assert!(
        !std::iter::from_fn(|| s.next_native_request()).any(|q| matches!(
            q["@type"].as_str(),
            Some("viewMessages" | "sendMessage" | "sendMessageAlbum")
        )),
        "no hidden ordinary read, no individual photo send"
    );
    wire_reply(&mut s, &q, pending(token));
    for i in 0..3 {
        s.consume(succeeded(505 + i * 8, (i + 1) << 20, 778));
    }
    assert!(!s.send_busy(CHAT));
    assert_eq!(
        s.chats[&CHAT].unread_count, 2,
        "no optimistic read mutation"
    );
    assert!(
        !s.requests.iter().any(|q| q["@type"] == "viewMessages"),
        "native album completion cannot synthesize a view"
    );
}

#[test]
fn native_nullable_album_messages_and_exact_pending_id_tag_are_enforced() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).unwrap();
    let mut response = pending(t);
    for raw in response["messages"].as_array_mut().unwrap() {
        raw.as_object_mut().unwrap().remove("topic_id");
        raw.as_object_mut().unwrap().remove("scheduling_state");
    }
    wire_reply(&mut s, &q, response);
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,..})if items.iter().all(|i|matches!(i,I::Pending)))
    );
    let mut event = succeeded(505, 1 << 20, 777);
    for field in ["topic_id", "scheduling_state", "sending_state"] {
        event["message"].as_object_mut().unwrap().remove(field);
    }
    s.consume(event);
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,..})if matches!(&items[0],I::Delivered{..}))
    );
    // Conflicting final IDs cannot prove two distinct uploads.
    s.consume(succeeded(513, 1 << 20, 777));
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,..})if matches!(&items[1],I::Unverified(_)))
    );
    s.consume(succeeded(513, 2 << 20, 777));
    s.consume(succeeded(521, 3 << 20, 777));
    assert!(matches!(
        outcome(&s, t),
        Some(O::Items {
            settled: true,
            grouped: true,
            ..
        })
    ));

    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).unwrap();
    let mut response = pending(t);
    response["messages"][1]["id"] = json!(517); // tag 101 = scheduled yet-unsent
    wire_reply(&mut s, &q, response);
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,grouped:false})if items.iter().all(|i|matches!(i,I::Unverified(_))))
    );
    assert!(s.send_busy(CHAT));
}

#[test]
fn physical_album_requires_exact_staged_order_and_native_non_ephemeral_identity() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = queued(&s);
    let paths = staged(&q);
    assert!(!s.allow_native_album_dispatch(&json!({"@type":"sendMessageAlbum"})));
    let mut forged = q.clone();
    forged["input_message_contents"][1]["photo"]["photo"]["path"] =
        q["input_message_contents"][0]["photo"]["photo"]["path"].clone();
    assert!(!s.allow_native_album_dispatch(&forged));
    assert!(physical(&mut s).is_none());
    assert!(matches!(outcome(&s, t), Some(O::Rejected(_))));
    assert!(paths.iter().all(|path| !path.exists()));

    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).unwrap();
    let paths = staged(&q);
    let mut raw = pending(t);
    raw["messages"][0]["content"]["is_secret"] = Value::Null;
    wire_reply(&mut s, &q, raw);
    assert!(
        matches!(outcome(&s,t),Some(O::Items{items,settled:false,..})if items.iter().all(|i|matches!(i,I::Unverified(_))))
    );
    assert!(paths.iter().all(|path| path.exists()));
    assert!(s.send_busy(CHAT));
}

#[test]
fn accepted_global_search_withdraws_pre_dispatch_album_but_retains_one_native_group_owner() {
    let f = Fixture::new();
    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    s.command(Command::SearchGlobalMessages {
        generation: 0,
        query: "stale".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(
        p.is_allowed() && !s.search.global_active(),
        "stale query has no scope authority"
    );
    confirm(&mut s, t, &p);
    let queued_album = queued(&s);
    let paths = staged(&queued_album);
    s.command(Command::SearchGlobalMessages {
        generation: 1,
        query: "review".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(s.search.global_active());
    assert!(!p.is_allowed());
    assert!(matches!(outcome(&s, t), Some(O::Rejected(_))));
    assert!(paths.iter().all(|path| !path.exists()));
    let stale = Permit::new(CHAT, 2);
    s.command(Command::AlbumUpload(A::Review {
        chat_id: CHAT,
        generation: 2,
        permit: stale.clone(),
        album: f.selection(),
    }));
    s.command(Command::AlbumUpload(A::Confirm {
        chat_id: CHAT,
        generation: 1,
        token: t,
        permit: p.clone(),
        caption: "Stale hidden caption".into(),
    }));
    assert!(!stale.is_allowed());
    assert!(s.search.global_active());
    assert!(s.requests.iter().any(|r| r["@type"] == "searchMessages"));
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "sendMessageAlbum" || r["@type"] == "sendMessage")
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::AlbumUpload(E::Ready {
            chat_id: CHAT,
            generation: 2,
            result: Err(_)
        })
    )));

    let mut s = setup(&f);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let q = physical(&mut s).expect("native handoff");
    let paths = staged(&q);
    s.command(Command::SearchGlobalMessages {
        generation: 1,
        query: "review".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(
        s.search.global_active() && p.is_allowed(),
        "the native handoff cannot be revoked by navigation"
    );
    // The UI's local lease can still revoke its prewire permission and ask
    // for exact cancellation without changing a handed-off owner.
    p.revoke();
    s.command(Command::AlbumUpload(A::Cancel {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.search.global_active());
    assert!(paths.iter().all(|path| path.exists()) && s.send_busy(CHAT));
    wire_reply(&mut s, &q, pending(t));
    s.consume(succeeded(505, 1 << 20, 777));
    assert!(!paths[0].exists() && paths[1].exists() && paths[2].exists());
    assert!(s.search.global_active() && s.send_busy(CHAT));
    s.consume(failed(513));
    s.consume(succeeded(521, 3 << 20, 777));
    assert!(matches!(
        outcome(&s, t),
        Some(O::Items {
            settled: true,
            grouped: false,
            ..
        })
    ));
    assert!(!s.send_busy(CHAT) && paths.iter().all(|path| !path.exists()));
    assert!(s.search.global_active());
    assert!(!s.requests.iter().any(|r| matches!(
        r["@type"].as_str(),
        Some(
            "sendMessage"
                | "sendMessageAlbum"
                | "viewMessages"
                | "openMessageContent"
                | "getChatSponsoredMessages"
        )
    )));
}

#[test]
fn album_and_scheduled_removal_preserve_exact_shared_owner_in_both_directions() {
    use super::text_delivery_tests as scheduled;
    use crate::ScheduledRemovalOutcome as SR;
    let f = Fixture::new();
    let mut s = scheduled::retime_setup(true);
    s.options.data_dir = f.dir.clone();
    s.consume(json!({"@type":"updateNewChat","chat":chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    const OLD: i64 = 1_800_000_600;
    let list = scheduled::removal_native_list(&mut s, 1, vec![scheduled::retime_source(OLD)]);
    assert!(list.messages[0].may_remove);
    let (t, p) = review(&mut s, f.selection());
    confirm(&mut s, t, &p);
    let exact = queued(&s);
    scheduled::removal_request(&mut s, 1, 1);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::ScheduledRemovalReady {
            generation: 1,
            result: Err(_),
            ..
        }
    )));
    assert!(p.is_allowed() && s.send_busy(CHAT));
    assert_eq!(queued(&s), exact);
    let q = physical(&mut s).expect("native reviewed album survives refused removal");
    wire_reply(&mut s, &q, pending(t));
    for i in 0..3 {
        s.consume(succeeded(505 + i * 8, (i + 1) << 20, 778));
    }
    assert!(!s.send_busy(CHAT));

    let mut s = scheduled::retime_setup(true);
    s.options.data_dir = f.dir.clone();
    s.consume(json!({"@type":"updateNewChat","chat":chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    scheduled::removal_native_list(&mut s, 1, vec![scheduled::retime_source(OLD)]);
    let l = scheduled::removal_review(&mut s, false, 1);
    scheduled::removal_wire(&mut s, false, &l, 1);
    let q = scheduled::actual_native_request(&mut s, "deleteMessages");
    let permit = Permit::new(CHAT, 1);
    s.command(Command::AlbumUpload(A::Review {
        chat_id: CHAT,
        generation: 1,
        permit: permit.clone(),
        album: f.selection(),
    }));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::AlbumUpload(E::Ready {
            chat_id: CHAT,
            generation: 1,
            result: Err(_),
        })
    )));
    assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessageAlbum"));
    assert!(s.send_busy(CHAT));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let readback = scheduled::actual_native_request(&mut s, "getChatScheduledMessages");
    wire_reply(
        &mut s,
        &readback,
        json!({"@type":"messages","total_count":0,"messages":[]}),
    );
    assert_eq!(
        scheduled::removal_result(&s, &l),
        Some(&SR::AcknowledgedRemoval)
    );
    assert!(!s.send_busy(CHAT));
}
