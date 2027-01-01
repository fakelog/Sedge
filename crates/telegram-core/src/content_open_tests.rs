use super::*;
use crate::content_open::{Binding, Command as C, Event as E, Proof, Scope, Target};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
const MID: i64 = 5 << 20;
const SECOND: i64 = 6 << 20;
const TONE: &[u8] = include_bytes!("../tests/fixtures/synthetic-tone.opus");
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn voice(id: i64, path: &std::path::Path) -> Value {
    let mut r = raw(11, id, "voice");
    // Signed JSON serializer omits null custom pointers. This is the actual
    // ordinary native wire shape, not fabricated explicit nulls.
    r["self_destruct_in"] = json!(0.0);
    r["ephemeral_message_id"] = json!(0);
    r["paid_message_star_count"] = json!(0);
    r["is_channel_post"] = json!(false);
    r["is_paid_star_suggested_post"] = json!(false);
    r["is_paid_gram_suggested_post"] = json!(false);
    r["can_be_saved"] = json!(true);
    r["content"] = json!({"@type":"messageVoiceNote","is_listened":false,"caption":{"@type":"formattedText","text":"","entities":[]},"voice_note":{"@type":"voiceNote","duration":1,"mime_type":"audio/ogg","voice":{"@type":"file","id":77,"size":TONE.len(),"local":{"@type":"localFile","path":path,"is_downloading_completed":true},"remote":{"@type":"remoteFile"}}}});
    r
}
fn fixture() -> (State, Temp, Value) {
    use std::os::unix::fs::DirBuilderExt;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "sedge-content-{:032x}",
        u128::from_le_bytes(random)
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir.join("files"))
        .unwrap();
    let path = dir.join("files/tone.opus");
    fs::write(&path, TONE).unwrap();
    let mut s = typing_fixture();
    s.options.data_dir = dir.clone();
    // Already-read chat: content-open reporting must work independently of
    // ordinary inbox watermark and unread-marker scope.
    s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Voice fixture","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":SECOND,"unread_count":0,"is_marked_as_unread":true}}));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let row = voice(MID, &path);
    history(&mut s, vec![row.clone(), voice(SECOND, &path)]);
    // No receipt command is emitted by a download, page or native open.
    assert!(!has_open(&s));
    (s, Temp(dir), row)
}
fn scope(s: &State) -> Scope {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ContentOpen(E::Context { scope: Some(s) }) => Some(*s),
            _ => None,
        })
        .unwrap()
}
// Isolated actor fixture only. Actual native ALSA-null tests separately
// prove the sealed constructor is reached by real consumed PCM.
fn proof(s: &State, id: i64, sc: Scope) -> Proof {
    let row = &s.view.rows[&id];
    let t = Target {
        chat_id: 11,
        message_id: id,
        file_id: 77,
    };
    Binding::new(sc, t)
        .unwrap()
        .attest(row.local_media.as_ref().unwrap())
        .unwrap()
}
fn heard(s: &mut State, p: Proof) {
    s.command(Command::ContentOpen(C::Heard(p)));
}
fn has_open(s: &State) -> bool {
    s.requests
        .iter()
        .any(|v| v["@type"] == "openMessageContent")
}
fn listened(s: &State, id: i64) -> Option<bool> {
    s.view.rows[&id].media.as_ref().unwrap().voice_listened()
}

#[test]
fn received_voice_native_exact_content_owner_does_not_change_inbox_or_listened_optimistically() {
    let (mut s, _tmp, _) = fixture();
    let sc = scope(&s);
    let p = proof(&s, MID, sc);
    heard(&mut s, p.clone());
    let request = dispatch(&mut s, "openMessageContent");
    assert_eq!(request["chat_id"], 11);
    assert_eq!(request["message_id"], MID);
    assert_eq!(request.as_object().unwrap().len(), 4);
    assert!(s.allow_native_content_dispatch(&request, Instant::now()));
    assert!(!s.allow_native_content_dispatch(&request, Instant::now()));
    assert!(!p.binding().pending());
    assert_eq!(listened(&s, MID), Some(false));
    assert_eq!(s.chats[&11].marked_unread, Some(true));
    wire_reply(&mut s, &request, json!({"@type":"ok"}));
    assert_eq!(listened(&s, MID), Some(false));
    let p = proof(&s, MID, sc);
    heard(&mut s, p);
    assert!(
        !has_open(&s),
        "No native repeat before or after acknowledgement"
    );
    // Actual exact TDLib event, not success response.
    s.consume(json!({"@type":"updateMessageContentOpened","chat_id":22,"message_id":MID}));
    assert_eq!(listened(&s, MID), Some(false));
    s.consume(json!({"@type":"updateMessageContentOpened","chat_id":11,"message_id":MID}));
    assert_eq!(listened(&s, MID), Some(true));
    assert_eq!(listened(&s, SECOND), Some(false));
    assert_eq!(s.chats[&11].unread_count, 0);
    assert_eq!(s.chats[&11].marked_unread, Some(true));
    assert!(s.events.iter().any(|e|matches!(e,Event::Message(m) if m.id==MID && m.media.as_ref().and_then(|a|a.voice_listened())==Some(true))));
}
#[test]
fn received_voice_native_fresh_exact_binding_rejects_wrong_row_permission_and_context() {
    for change in [
        "revoked",
        "expired",
        "settings",
        "same-chat reopen",
        "connection",
        "identity",
        "signout",
        "deleted",
        "protected",
        "changed media",
        "native listened",
        "tampered",
        "retagged method",
    ] {
        let (mut s, _tmp, row) = fixture();
        let p = proof(&s, MID, scope(&s));
        heard(&mut s, p.clone());
        let mut wire = dispatch(&mut s, "openMessageContent");
        match change {
            "revoked"=>p.revoke(),
            "expired"=>{},
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "same-chat reopen"=>s.command(Command::OpenChat(11)),
            "connection"=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            "identity"=>s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}})),
            "signout"=>s.command(Command::SignOut),
            "deleted"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":11,"message_ids":[MID],"is_permanent":true,"from_cache":false})),
            "protected"=>s.consume(json!({"@type":"updateChatHasProtectedContent","chat_id":11,"has_protected_content":true})),
            "changed media"=>{ let mut c=row["content"].clone(); c["voice_note"]["voice"]["id"]=json!(88); s.consume(json!({"@type":"updateMessageContent","chat_id":11,"message_id":MID,"new_content":c})); },
            "native listened"=>s.consume(json!({"@type":"updateMessageContentOpened","chat_id":11,"message_id":MID})),
            "tampered"=>wire["message_id"]=json!(SECOND),
            "retagged method"=>wire["@type"]=json!("getChat"),
            _=>unreachable!()
        }
        let now = if change == "expired" {
            Instant::now() + Duration::from_secs(1)
        } else {
            Instant::now()
        };
        assert!(!s.allow_native_content_dispatch(&wire, now), "{change}");
        assert!(
            !p.binding().pending(),
            "{change}: detached proof must revoke"
        );
    }
}
#[test]
fn received_voice_native_expiring_replacement_revokes_ordinary_proof_and_stays_unavailable() {
    for restriction in [
        "expired voice",
        "view once",
        "missing lifetime",
        "missing ephemeral",
    ] {
        let (mut s, _tmp, row) = fixture();
        let p = proof(&s, MID, scope(&s));
        heard(&mut s, p.clone());
        let wire = dispatch(&mut s, "openMessageContent");
        match restriction {
            "expired voice" => s.consume(json!({"@type":"updateMessageContent","chat_id":11,"message_id":MID,"new_content":{"@type":"messageExpiredVoiceNote"}})),
            "view once" => {
                let mut replacement=row.clone();
                replacement["self_destruct_type"]=json!({"@type":"messageSelfDestructTypeImmediately"});
                s.consume(json!({"@type":"updateNewMessage","message":replacement}));
            }
            "missing lifetime" | "missing ephemeral" => {
                let mut replacement=row.clone();
                replacement.as_object_mut().unwrap().remove(if restriction=="missing lifetime" { "self_destruct_in" } else { "ephemeral_message_id" });
                s.consume(json!({"@type":"updateNewMessage","message":replacement}));
            }
            _=>unreachable!(),
        }
        let current = &s.view.rows[&MID];
        assert!(
            current.media.is_none() && current.local_media.is_none(),
            "{restriction}"
        );
        assert!(
            !s.view.contexts[&MID].ordinary_media_lifetime,
            "{restriction}"
        );
        assert!(
            s.view.contexts[&MID].unavailable_reason.is_some(),
            "{restriction}"
        );
        assert!(
            !s.view.contexts[&MID].content_voice_candidate,
            "{restriction}"
        );
        assert!(
            !s.allow_native_content_dispatch(&wire, Instant::now()),
            "{restriction}"
        );
        assert!(!p.binding().pending(), "{restriction}");
        // Neither a late native content-open update nor an older ordinary
        // message snapshot restores playback/proof in this same sticky view.
        s.consume(json!({"@type":"updateMessageContentOpened","chat_id":11,"message_id":MID}));
        s.consume(json!({"@type":"updateNewMessage","message":row}));
        let current = &s.view.rows[&MID];
        assert!(
            current.media.is_none() && current.local_media.is_none(),
            "{restriction}"
        );
        assert!(s.view.contexts[&MID].ephemeral && !s.view.contexts[&MID].ordinary_media_lifetime);
        assert!(!s.view.contexts[&MID].content_voice_candidate);
        assert!(Target::from_voice(current).is_none());
        assert!(!has_open(&s));
    }
}
#[test]
fn received_voice_native_canonical_omitted_or_explicit_null_objects() {
    for explicit_null in [false, true] {
        let (mut s, _tmp, mut row) = fixture();
        if explicit_null {
            for key in [
                "topic_id",
                "sending_state",
                "scheduling_state",
                "self_destruct_type",
            ] {
                row[key] = Value::Null;
            }
            s.consume(json!({"@type":"updateNewMessage","message":row}));
        }
        let p = proof(&s, MID, scope(&s));
        heard(&mut s, p);
        assert!(has_open(&s));
    }
}
#[test]
fn received_voice_native_rejects_missing_exact_native_facts_and_wrong_scope() {
    for change in [
        "outgoing",
        "unknown outgoing",
        "channel",
        "topic",
        "malformed topic",
        "ephemeral",
        "scheduled",
        "paid",
        "unknown listened",
        "unknown paid count",
        "unknown self-destruct lifetime",
        "listened",
        "spoiler",
        "malformed self-destruct",
        "impossible album",
    ] {
        let (mut s, _tmp, mut row) = fixture();
        match change {
            "outgoing" => row["is_outgoing"] = json!(true),
            "unknown outgoing" => {
                row.as_object_mut().unwrap().remove("is_outgoing");
            }
            "channel" => row["is_channel_post"] = json!(true),
            "topic" => row["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":1}),
            "malformed topic" => row["topic_id"] = json!({}),
            "ephemeral" => row["ephemeral_message_id"] = json!(1),
            "scheduled" => {
                row["scheduling_state"] =
                    json!({"@type":"messageSchedulingStateSendAtDate","send_date":123})
            }
            "paid" => row["paid_message_star_count"] = json!(1),
            "unknown listened" => {
                row["content"]
                    .as_object_mut()
                    .unwrap()
                    .remove("is_listened");
            }
            "unknown paid count" => {
                row.as_object_mut()
                    .unwrap()
                    .remove("paid_message_star_count");
            }
            "unknown self-destruct lifetime" => {
                row.as_object_mut().unwrap().remove("self_destruct_in");
            }
            "listened" => row["content"]["is_listened"] = json!(true),
            "spoiler" => row["content"]["has_spoiler"] = json!(true),
            "malformed self-destruct" => row["self_destruct_type"] = json!({"@type":"unknown"}),
            "impossible album" => row["media_album_id"] = json!("923"),
            _ => unreachable!(),
        }
        // Start with genuine verified-file proof of the old unlistened row;
        // then an authoritative update may replace the retained source.
        let p = proof(&s, MID, scope(&s));
        if change == "scheduled" {
            // Raw scheduled updates cannot enter ordinary history at all.
            s.view.rows.remove(&MID);
        }
        s.consume(json!({"@type":"updateNewMessage","message":row}));
        heard(&mut s, p.clone());
        assert!(!has_open(&s), "{change}");
        assert!(!p.binding().pending(), "{change}");
    }
    let (mut s, _tmp, _) = fixture();
    let stale = Scope {
        epoch: 0x12345,
        chat_id: 11,
    };
    let p = proof(&s, MID, stale);
    heard(&mut s, p.clone());
    assert!(!has_open(&s) && !p.binding().pending());
    assert!(!s.allow_native_content_dispatch(
        &json!({"@type":"openMessageContent","chat_id":11,"message_id":MID,"@extra":"9999"}),
        Instant::now()
    ));
}
#[test]
fn received_voice_native_update_before_page_is_authoritative_and_error_never_retries() {
    let (mut s, _tmp, row) = fixture();
    s.command(Command::OpenChat(11));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    s.consume(json!({"@type":"updateMessageContentOpened","chat_id":11,"message_id":MID}));
    history(&mut s, vec![row.clone()]);
    assert_eq!(listened(&s, MID), Some(true));
    // A stale page/live snapshot cannot revert the actual content-open event.
    s.consume(json!({"@type":"updateNewMessage","message":row}));
    assert_eq!(listened(&s, MID), Some(true));

    let (mut s, _tmp, _) = fixture();
    let sc = scope(&s);
    let p = proof(&s, MID, sc);
    heard(&mut s, p);
    let wire = dispatch(&mut s, "openMessageContent");
    assert!(s.allow_native_content_dispatch(&wire, Instant::now()));
    wire_reply(
        &mut s,
        &wire,
        json!({"@type":"error","code":500,"message":"fixture failure"}),
    );
    assert_eq!(listened(&s, MID), Some(false));
    assert!(s.events.iter().any(
        |e| matches!(e,Event::ContentOpen(E::AttemptFailed{binding}) if binding.target().message_id==MID)
    ));
    let p = proof(&s, MID, sc);
    heard(&mut s, p);
    assert!(!has_open(&s));
}

#[test]
fn global_query_revokes_queued_voice_proof_and_preview_never_opens_content() {
    let (mut s, _tmp, row) = fixture();
    let old_scope = scope(&s);
    let pending = proof(&s, MID, old_scope);
    heard(&mut s, pending.clone());
    assert!(has_open(&s));
    let search = |s: &mut State, generation| {
        s.command(Command::SearchGlobalMessages {
            generation,
            query: "voice".into(),
            offset: String::new(),
            dates: Default::default(),
        });
    };
    search(&mut s, 0);
    assert!(pending.binding().pending());
    assert!(has_open(&s));
    search(&mut s, 1);
    assert!(s.search.global_active());
    assert!(!pending.binding().pending());
    assert!(!has_open(&s));
    let native = loop {
        let q = s.next_native_request().expect("current global search");
        assert_ne!(q["@type"], "openMessageContent");
        if q["@type"] == "searchMessages" {
            break q;
        }
    };
    wire_reply(
        &mut s,
        &native,
        json!({"@type":"foundMessages","messages":[row.clone()],"next_offset":""}),
    );
    assert!(s.events.iter().any(|e| matches!(e, Event::GlobalMessageSearch { generation: 1, hits, .. } if hits.iter().any(|h| h.message_id==MID))));
    let hidden = proof(&s, MID, old_scope);
    heard(&mut s, hidden.clone());
    assert!(!hidden.binding().pending());
    assert!(!has_open(&s));
    assert_eq!(listened(&s, MID), Some(false));
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: 11,
        message_id: MID,
        destination: crate::GlobalSearchDestination::Message,
    });
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(&mut s, vec![row]);
    assert!(s.view.global_anchor_verified);
    // Exact ordinary anchor permits only normal receipt eligibility. A
    // separate latest-history content scope and actual playback are required.
    assert!(s.content_native_context().is_none());
    let hidden = proof(&s, MID, old_scope);
    heard(&mut s, hidden.clone());
    assert!(!hidden.binding().pending());
    assert!(!has_open(&s));
    assert_eq!(listened(&s, MID), Some(false));
}

#[test]
fn contextual_information_revokes_unwired_received_voice_proof_and_fresh_scope_returns_on_close() {
    use crate::{group_info::Command as G, message_read_date::Command as RD};
    for (group_info, expire) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut s, _tmp, row) = fixture();
        if group_info {
            s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Group voice fixture","type":{"@type":"chatTypeBasicGroup","basic_group_id":77},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":SECOND,"unread_count":0,"is_marked_as_unread":true}}));
            s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":77,"is_active":true,"upgraded_to_supergroup_id":0,"status":{"@type":"chatMemberStatusMember"}}}));
            s.command(Command::OpenChat(11));
            reply(&mut s, "openChat", json!({"@type":"ok"}));
            history(&mut s, vec![row]);
        } else {
            use super::message_read_date_tests::{outgoing, person};
            s.consume(json!({"@type":"updateUser","user":person("userTypeRegular")}));
            let mut m = outgoing();
            m["id"] = json!(7 << 20);
            s.consume(json!({"@type":"updateNewMessage","message":m}));
            s.command(Command::SelectMessage {
                chat_id: 11,
                message_id: 7 << 20,
            });
            reply(
                &mut s,
                "getMessageProperties",
                json!({"@type":"messageProperties","can_get_read_date":true}),
            );
        }
        let old = scope(&s);
        let p = proof(&s, MID, old);
        heard(&mut s, p.clone());
        let detached = dispatch(&mut s, "openMessageContent");
        s.command(if group_info {
            Command::GroupInfo(G::Browse {
                chat_id: 11,
                generation: 1,
            })
        } else {
            Command::MessageReadDate(RD::Lookup {
                chat_id: 11,
                message_id: 7 << 20,
                generation: 1,
            })
        });
        assert_eq!(s.group_info_open(), group_info);
        assert_eq!(s.read_date_active(), !group_info);
        assert!(!s.allow_native_content_dispatch(&detached, Instant::now()));
        let stale = proof(&s, MID, old);
        heard(&mut s, stale);
        assert!(!has_open(&s));
        assert_eq!(listened(&s, MID), Some(false));
        if expire {
            s.tick_settings(Instant::now() + Duration::from_secs(60));
        } else {
            s.command(if group_info {
                Command::GroupInfo(G::Dismiss {
                    chat_id: 11,
                    generation: 1,
                })
            } else {
                Command::MessageReadDate(RD::Dismiss {
                    chat_id: 11,
                    message_id: 7 << 20,
                    generation: 1,
                })
            });
        }
        assert!(!s.group_info_open() && !s.read_date_active());
        let new = scope(&s);
        assert_ne!(old, new);
        let fresh = proof(&s, MID, new);
        heard(&mut s, fresh);
        assert!(
            std::iter::from_fn(|| s.next_native_request())
                .any(|q| q["@type"] == "openMessageContent")
        );
        assert_eq!(listened(&s, MID), Some(false));
        assert_eq!(s.chats[&11].marked_unread, Some(true));
    }
}

const NOTE_FILE: i32 = 83;
const NOTE: &[u8] = include_bytes!("../tests/fixtures/synthetic-video-note.mp4");
fn note(id: i64, path: &std::path::Path) -> Value {
    let mut row = raw(11, id, "video note");
    row["self_destruct_in"] = json!(0.0);
    row["ephemeral_message_id"] = json!(0);
    row["paid_message_star_count"] = json!(0);
    row["is_channel_post"] = json!(false);
    row["is_paid_star_suggested_post"] = json!(false);
    row["is_paid_gram_suggested_post"] = json!(false);
    row["media_album_id"] = json!("0");
    row["can_be_saved"] = json!(true);
    row["content"] = json!({"@type":"messageVideoNote","is_viewed":false,"is_secret":false,
        "video_note":{"@type":"videoNote","length":160,"duration":2,"waveform":"",
            "video":{"@type":"file","id":NOTE_FILE,"size":NOTE.len(),
                "local":{"@type":"localFile","path":path,"is_downloading_completed":true},
                "remote":{"@type":"remoteFile"}}}});
    row
}
fn note_fixture() -> (State, Temp, Value) {
    use std::os::unix::fs::DirBuilderExt;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "sedge-note-content-{:032x}",
        u128::from_le_bytes(random)
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir.join("files"))
        .unwrap();
    let path = dir.join("files/note.mp4");
    fs::write(&path, NOTE).unwrap();
    let mut s = typing_fixture();
    s.options.data_dir = dir.clone();
    s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Note fixture","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":SECOND,"unread_count":0,"is_marked_as_unread":true}}));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let row = note(MID, &path);
    history(&mut s, vec![row.clone(), note(SECOND, &path)]);
    assert!(!has_open(&s));
    (s, Temp(dir), row)
}
fn viewed(s: &State, id: i64) -> Option<bool> {
    s.view
        .rows
        .get(&id)?
        .media
        .as_ref()?
        .video_note()
        .map(|n| n.viewed())
}
fn note_metadata() -> crate::video::Metadata {
    crate::video::Metadata {
        width: 160,
        height: 160,
        duration_us: 2_000_000,
        audio_frames: None,
    }
}
fn note_frame(pts: u64) -> crate::video::VideoFrame {
    crate::video::VideoFrame {
        position_us: pts,
        pixels: vec![0; 160 * 160 * 4],
    }
}
fn note_state(phase: crate::video::Phase, pts: u64) -> crate::video::Snapshot {
    crate::video::Snapshot {
        phase,
        metadata: note_metadata(),
        position_us: pts,
    }
}
/// Isolated actor witness fixture only. Real native decoder and actual GPUI
/// frame paint tests separately establish the production worker/UI entry.
fn note_proof(s: &State, id: i64) -> (crate::video_content::Tracker, crate::video_content::Proof) {
    use crate::video_content::{Binding, Source, Tracker};
    let m = &s.view.rows[&id];
    let binding = Binding::new(
        scope(s),
        Source::from_message(m).expect("exact ordinary note"),
    )
    .unwrap();
    let mut tracker = Tracker::new(m.local_media.clone().expect("scoped local file"), NOTE_FILE);
    assert!(tracker.begin(binding, 0, note_metadata()));
    std::thread::sleep(Duration::from_millis(24));
    let witness = tracker
        .witness(
            note_state(crate::video::Phase::Playing, 80_000),
            &note_frame(80_000),
        )
        .unwrap();
    let proof = witness.present().unwrap();
    assert!(witness.present().is_none());
    (tracker, proof)
}

#[test]
fn received_video_note_exact_one_use_typed_content_owner_and_authoritative_viewed_only() {
    let (mut s, _tmp, _) = note_fixture();
    assert_eq!(viewed(&s, MID), Some(false));
    let (_tracker, proof) = note_proof(&s, MID);
    s.command(Command::ContentOpen(C::Viewed(proof.clone())));
    let wire = dispatch(&mut s, "openMessageContent");
    assert_eq!(wire["chat_id"], 11);
    assert_eq!(wire["message_id"], MID);
    assert_eq!(wire.as_object().unwrap().len(), 4);
    assert!(s.allow_native_content_dispatch(&wire, Instant::now()));
    assert!(!s.allow_native_content_dispatch(&wire, Instant::now()));
    assert!(!proof.binding().pending());
    assert_eq!(viewed(&s, MID), Some(false));
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert_eq!(viewed(&s, MID), Some(false));
    let (_second, again) = note_proof(&s, MID);
    s.command(Command::ContentOpen(C::Viewed(again)));
    assert!(!has_open(&s));
    s.consume(json!({"@type":"updateMessageContentOpened","chat_id":22,"message_id":MID}));
    assert_eq!(viewed(&s, MID), Some(false));
    s.consume(json!({"@type":"updateMessageContentOpened","chat_id":11,"message_id":MID}));
    assert_eq!(viewed(&s, MID), Some(true));
    assert_eq!(viewed(&s, SECOND), Some(false));
    assert_eq!(s.chats[&11].unread_count, 0);
    assert_eq!(s.chats[&11].marked_unread, Some(true));
}

#[test]
fn received_video_note_prefetch_seek_and_fabricated_positions_cannot_mint_a_frame_witness() {
    use crate::{
        video::Phase,
        video_content::{Binding, Source, Tracker},
    };
    let (s, _tmp, _) = note_fixture();
    let m = &s.view.rows[&MID];
    let local = m.local_media.as_ref().unwrap();
    let mut tracker = Tracker::new(local.clone(), NOTE_FILE);
    let source = Source::from_message(m).unwrap();
    let b = Binding::new(scope(&s), source).unwrap();
    assert!(
        tracker
            .witness(note_state(Phase::Playing, 100_000), &note_frame(100_000))
            .is_none()
    );
    assert!(tracker.begin(b.clone(), 200_000, note_metadata()));
    std::thread::sleep(Duration::from_millis(24));
    assert!(
        tracker
            .witness(note_state(Phase::Paused, 300_000), &note_frame(300_000))
            .is_none()
    );
    assert!(
        tracker
            .witness(note_state(Phase::Playing, 200_000), &note_frame(200_000))
            .is_none()
    );
    assert!(
        tracker
            .witness(note_state(Phase::Playing, 300_000), &note_frame(200_000))
            .is_none()
    );
    assert!(
        tracker
            .witness(note_state(Phase::Playing, 300_000), &note_frame(350_000))
            .is_none()
    );
    let mut malformed = note_frame(300_000);
    malformed.pixels.truncate(5);
    assert!(
        tracker
            .witness(note_state(Phase::Playing, 300_000), &malformed)
            .is_none()
    );
    let witness = tracker
        .witness(note_state(Phase::Playing, 300_000), &note_frame(300_000))
        .unwrap();
    assert!(witness.matches(
        &b,
        local,
        note_state(Phase::Playing, 300_000),
        &note_frame(300_000)
    ));
    assert!(!witness.matches(
        &b,
        local,
        note_state(Phase::Playing, 300_000),
        &note_frame(290_000)
    ));
    // Seek/Pause invalidates the play epoch and any frame received before it.
    tracker.clear();
    assert!(!b.pending());
    assert!(witness.present().is_none());
    assert!(
        tracker
            .witness(note_state(Phase::Playing, 500_000), &note_frame(500_000))
            .is_none()
    );
    let next = Binding::new(scope(&s), source).unwrap();
    assert!(tracker.begin(next.clone(), 500_000, note_metadata()));
    std::thread::sleep(Duration::from_millis(24));
    let witness = tracker
        .witness(note_state(Phase::Playing, 600_000), &note_frame(600_000))
        .unwrap();
    let proof = witness.present().unwrap();
    assert_eq!(proof.binding(), &next);
    assert!(witness.present().is_none());
    tracker.clear();
    assert!(!proof.live_at(Instant::now()));
}

#[test]
fn received_video_note_detached_scope_or_changed_row_never_dispatches() {
    for cause in [
        "revoked",
        "expiry",
        "settings",
        "connection",
        "identity",
        "native viewed",
        "changed source",
        "protected",
        "wrong method",
        "wrong target",
        "deleted",
        "signout",
    ] {
        let (mut s, _tmp, row) = note_fixture();
        let (_tracker, proof) = note_proof(&s, MID);
        s.command(Command::ContentOpen(C::Viewed(proof.clone())));
        let mut wire = dispatch(&mut s, "openMessageContent");
        match cause {
            "revoked"=>proof.revoke(),
            "expiry"=>{},
            "settings"=>s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "connection"=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            "identity"=>s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}})),
            "native viewed"=>s.consume(json!({"@type":"updateMessageContentOpened","chat_id":11,"message_id":MID})),
            "changed source"=>{
                let mut changed=row;
                changed["content"]["video_note"]["duration"]=json!(3);
                s.consume(json!({"@type":"updateNewMessage","message":changed}));
            }
            "protected"=>s.consume(json!({"@type":"updateChatHasProtectedContent","chat_id":11,"has_protected_content":true})),
            "wrong method"=>wire["@type"]=json!("getChat"),
            "wrong target"=>wire["message_id"]=json!(SECOND),
            "deleted"=>s.consume(json!({"@type":"updateDeleteMessages","chat_id":11,"message_ids":[MID],"is_permanent":true,"from_cache":false})),
            "signout"=>s.command(Command::SignOut),
            _=>unreachable!(),
        }
        let now = if cause == "expiry" {
            Instant::now() + Duration::from_secs(1)
        } else {
            Instant::now()
        };
        assert!(!s.allow_native_content_dispatch(&wire, now), "{cause}");
        assert!(!proof.binding().pending(), "{cause}");
    }
}

#[test]
fn received_video_note_and_voice_witnesses_are_not_interchangeable() {
    let (mut s, _tmp, _) = note_fixture();
    let note_row = &s.view.rows[&MID];
    let false_voice = Binding::new(
        scope(&s),
        Target {
            chat_id: 11,
            message_id: MID,
            file_id: NOTE_FILE,
        },
    )
    .unwrap()
    .attest(note_row.local_media.as_ref().unwrap())
    .unwrap();
    heard(&mut s, false_voice.clone());
    assert!(!has_open(&s));
    assert!(!false_voice.binding().pending());

    let (_tracker, proof) = note_proof(&s, MID);
    let path = s.view.rows[&MID]
        .local_media
        .as_ref()
        .unwrap()
        .as_path()
        .to_owned();
    let mut changed = voice(MID, &path);
    changed["content"]["voice_note"]["voice"]["id"] = json!(NOTE_FILE);
    changed["content"]["voice_note"]["voice"]["size"] = json!(NOTE.len());
    s.consume(json!({"@type":"updateNewMessage","message":changed}));
    s.command(Command::ContentOpen(C::Viewed(proof.clone())));
    assert!(!has_open(&s));
    assert!(!proof.binding().pending());
}
