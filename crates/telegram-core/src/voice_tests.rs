use super::*;
use crate::voice::{Intent as I, Permit, Recording, Update as U};
const CHAT: i64 = 42;
fn chat(target: Value, voice: bool) -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Voice chat","type":target,"has_protected_content":false,"block_list":null,"permissions":{"@type":"chatPermissions","can_send_basic_messages":true,"can_send_documents":true,"can_send_voice_notes":voice}})
}
fn basic(voice: bool) -> Value {
    chat(
        json!({"@type":"chatTypeBasicGroup","basic_group_id":7}),
        voice,
    )
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}})
}
fn private() -> Value {
    chat(json!({"@type":"chatTypePrivate","user_id":123}), true)
}
fn open(s: &mut State, c: Value) {
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    s.command(Command::OpenChat(CHAT));
    s.events.clear();
}
fn check(s: &mut State, generation: u64) {
    s.command(Command::Voice(I::Check {
        chat_id: CHAT,
        generation,
    }));
}
fn permission(s: &mut State) -> Option<Permit> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Voice(U::Permission { result: Ok(p), .. }) => Some(p.clone()),
        _ => None,
    })
}
fn group_check(s: &mut State, g: u64) -> Permit {
    check(s, g);
    reply(s, "getChat", basic(true));
    reply(s, "getBasicGroup", group());
    permission(s).expect("fresh native permission")
}
fn send(s: &mut State, p: Permit) {
    let recording = Recording::fixture(p.clone());
    s.command(Command::Voice(I::Send {
        permit: p,
        recording,
    }));
}
#[cfg(unix)]
pub(super) struct Temp(pub(super) std::path::PathBuf);
#[cfg(unix)]
impl Temp {
    pub(super) fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let mut n = [0u8; 8];
        getrandom::fill(&mut n).unwrap();
        let p = std::env::temp_dir().join(format!(
            "sedge-voice-test-{}-{}",
            std::process::id(),
            u64::from_ne_bytes(n)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
}
#[cfg(unix)]
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|q| q["@type"] == typ).count()
}
#[test]
fn private_voice_permission_requires_exact_recipient_restrictions_and_free_send() {
    let mut s = ready();
    open(&mut s, private());
    check(&mut s, 1);
    reply(&mut s, "getChat", private());
    // Opening the ordinary chat also requested a general verdict; it can never
    // by itself authorize voice. Complete that retained request first.
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert!(permission(&mut s).is_none());
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    assert_eq!(
        s.requests
            .iter()
            .find(|r| r["@type"] == "getUserFullInfo")
            .unwrap()["user_id"],
        123
    );
    reply(
        &mut s,
        "getUserFullInfo",
        json!({"@type":"userFullInfo","has_restricted_voice_and_video_note_messages":true}),
    );
    assert!(permission(&mut s).is_none());
    assert!(matches!(
        s.events.back(),
        Some(Event::Voice(U::Permission {
            generation: 1,
            result: Err(_),
            ..
        }))
    ));
    check(&mut s, 2);
    reply(&mut s, "getChat", private());
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    reply(
        &mut s,
        "getUserFullInfo",
        json!({"@type":"userFullInfo","has_restricted_voice_and_video_note_messages":false,"outgoing_paid_message_star_count":3}),
    );
    assert!(permission(&mut s).is_none());
    check(&mut s, 3);
    reply(&mut s, "getChat", private());
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    reply(
        &mut s,
        "getUserFullInfo",
        json!({"@type":"userFullInfo","has_restricted_voice_and_video_note_messages":false,"outgoing_paid_message_star_count":0}),
    );
    let p = permission(&mut s).unwrap();
    assert!(p.valid());
    s.consume(json!({"@type":"updateUserFullInfo","user_id":123,"user_full_info":{"@type":"userFullInfo","has_restricted_voice_and_video_note_messages":true}}));
    assert!(!p.valid());
    assert_eq!(count(&s, "sendMessage"), 0);
}
#[test]
fn group_voice_rights_are_independent_and_forum_paid_unknown_supergroups_fail_closed() {
    let mut s = ready();
    open(&mut s, basic(false));
    check(&mut s, 1);
    reply(&mut s, "getChat", basic(false));
    assert!(permission(&mut s).is_none());
    assert_eq!(count(&s, "getBasicGroup"), 0);
    let superchat = chat(
        json!({"@type":"chatTypeSupergroup","supergroup_id":7,"is_channel":false}),
        true,
    );
    open(&mut s, superchat.clone());
    for (n,flags) in [json!({"is_forum":true,"is_channel":false,"is_direct_messages_group":false,"is_broadcast_group":false,"paid_message_star_count":0}),json!({"is_forum":false,"is_channel":false,"is_direct_messages_group":false,"is_broadcast_group":false,"paid_message_star_count":4}),json!({"is_forum":false,"is_channel":false,"is_direct_messages_group":false,"is_broadcast_group":false})].into_iter().enumerate(){check(&mut s,n as u64+2);reply(&mut s,"getChat",superchat.clone());let mut g=flags;g["@type"]=json!("supergroup");g["id"]=json!(7);g["status"]=json!({"@type":"chatMemberStatusMember"});reply(&mut s,"getSupergroup",g);assert!(permission(&mut s).is_none());}
}
#[cfg(unix)]
#[test]
fn reviewed_voice_stages_only_after_fresh_recheck_and_exact_terminal_cleans() {
    use std::os::unix::fs::MetadataExt;
    let dir = Temp::new();
    let mut s = ready();
    s.options.data_dir = dir.0.clone();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"55"}}));
    open(&mut s, basic(true));
    let p = group_check(&mut s, 1);
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    send(&mut s, p.clone());
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    assert!(s.send_busy(CHAT));
    reply(&mut s, "getChat", basic(true));
    assert_eq!(count(&s, "sendMessage"), 0);
    reply(&mut s, "getBasicGroup", group());
    assert!(!p.valid());
    let q = dispatch(&mut s, "sendMessage");
    let v = &q["input_message_content"];
    assert_eq!(v["@type"], "inputMessageVoiceNote");
    assert_eq!(v["voice_note"]["@type"], "inputVoiceNote");
    assert_eq!(v["voice_note"]["duration"], 2);
    assert_eq!(
        v["voice_note"]["waveform"],
        "xhhjjDHGGGOMMcYYY4wxxhhjjDHmr7XWWmuttdZaa6211lprrbXWWmstIYQQQgghhBBCCCGEEEIIIYQQQggB"
    );
    assert!(v["self_destruct_type"].is_null());
    assert_eq!(q["options"]["paid_message_star_count"], 0);
    let path = std::path::PathBuf::from(v["voice_note"]["voice_note"]["path"].as_str().unwrap());
    assert!(path.starts_with(&dir.0));
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        include_bytes!("../tests/fixtures/synthetic-voice.ogg")
    );
    let msg = json!({"@type":"message","chat_id":CHAT,"id":91,"is_outgoing":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,"sending_state":{"@type":"messageSendingStatePending"},"content":{"@type":"messageVoiceNote","voice_note":{"@type":"voiceNote","duration":2,"voice":{"@type":"file","id":77,"size":4508,"local":{"@type":"localFile"},"remote":{"@type":"remoteFile","is_uploading_active":true,"uploaded_size":100}}}}});
    wire_reply(&mut s, &q, msg.clone());
    assert!(s.events.iter().any(|e|matches!(e,Event::Voice(U::Transfer{chat_id:42,generation:1,transfer})if transfer.id==77)));
    // Settings can display read-only details while a real native upload is
    // already dispatched, but editing the account cannot overlap it.
    use crate::{
        self_profile::{Command as ProfileCommand, Event as ProfileEvent, Field},
        settings::{SettingsCommand as Settings, SettingsEvent},
    };
    s.command(Command::Settings(Settings::Browse { generation: 1 }));
    reply(
        &mut s,
        "getMe",
        json!({"@type":"user","id":55,"type":{"@type":"userTypeRegular"},"first_name":"Linden","last_name":"Test"}),
    );
    reply(
        &mut s,
        "getActiveSessions",
        json!({"@type":"sessions","sessions":[],"inactive_session_ttl_days":30}),
    );
    reply(
        &mut s,
        "getBusinessConnectedBot",
        json!({"@type":"error","code":404}),
    );
    s.command(Command::Settings(Settings::SelfProfile {
        generation: 1,
        action: ProfileCommand::Begin {
            serial: 1,
            field: Field::Name,
        },
    }));
    assert!(matches!(
        s.events.back(),
        Some(Event::Settings(SettingsEvent::SelfProfile {
            generation: 1,
            event: ProfileEvent::Ready {
                serial: 1,
                result: Err(_),
                ..
            }
        }))
    ));
    assert_eq!(count(&s, "getMe"), 0);
    assert_eq!(count(&s, "setName"), 0);
    assert!(path.exists());
    let mut wrong = msg.clone();
    wrong["sending_state"] = Value::Null;
    wrong["id"] = json!(101);
    wrong["content"] =
        json!({"@type":"messageText","text":{"@type":"formattedText","text":"other"}});
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":91,"message":wrong}));
    assert!(path.exists());
    assert!(s.send_busy(CHAT));
    let mut unproven = msg.clone();
    unproven["id"] = json!(102);
    unproven["sending_state"] = json!({"@type":"messageSendingStatePending","sending_id":1});
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":91,"message":unproven}));
    assert!(
        path.exists(),
        "a non-null pending state is not terminal even inside a success envelope"
    );
    assert!(s.send_busy(CHAT));
    let mut scheduled = msg.clone();
    scheduled["id"] = json!(103);
    scheduled["sending_state"] = Value::Null;
    scheduled["scheduling_state"] = json!({"@type":"messageSchedulingStateSendAtDate","send_date":1_800_000_600,"repeat_period":0});
    s.consume(
        json!({"@type":"updateMessageSendSucceeded","old_message_id":91,"message":scheduled}),
    );
    assert!(
        path.exists(),
        "a scheduled message is never ordinary voice delivery"
    );
    assert!(s.send_busy(CHAT));
    let mut done = msg;
    done["id"] = json!(102);
    // Signed TDLib omits successful null sending/scheduling pointers.
    done.as_object_mut().unwrap().remove("sending_state");
    done.as_object_mut().unwrap().remove("scheduling_state");
    s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":91,"message":done}));
    assert!(!path.exists());
    assert!(!s.send_busy(CHAT));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Voice(U::Result {
            chat_id: 42,
            generation: 1,
            result: Ok(())
        })
    )));
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Sent { chat_id: 42 }))
    );
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    s.command(Command::Settings(Settings::SelfProfile {
        generation: 1,
        action: ProfileCommand::Begin {
            serial: 2,
            field: Field::Name,
        },
    }));
    assert_eq!(
        count(&s, "getMe"),
        1,
        "only a new review after terminal voice delivery may begin"
    );
    assert_eq!(count(&s, "setName"), 0);
}
#[cfg(unix)]
#[test]
fn queued_voice_write_revokes_before_dispatch_and_stale_generation_cannot_stage() {
    let dir = Temp::new();
    let mut s = ready();
    s.options.data_dir = dir.0.clone();
    open(&mut s, basic(true));
    let p = group_check(&mut s, 1);
    send(&mut s, p);
    reply(&mut s, "getChat", basic(true));
    reply(&mut s, "getBasicGroup", group());
    assert_eq!(count(&s, "sendMessage"), 1);
    s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{"@type":"chatPermissions","can_send_documents":true,"can_send_voice_notes":false}}));
    assert_eq!(count(&s, "sendMessage"), 0);
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Voice(U::Result {
            generation: 1,
            result: Err(_),
            ..
        })
    )));
    open(&mut s, basic(true));
    check(&mut s, 2);
    let q = dispatch(&mut s, "getChat");
    s.command(Command::OpenChat(88));
    wire_reply(&mut s, &q, basic(true));
    assert_eq!(count(&s, "getBasicGroup"), 0);
    assert_eq!(count(&s, "sendMessage"), 0);
}
#[test]
fn permission_revocation_while_recording_invalidates_exact_memory_proof() {
    let mut s = ready();
    open(&mut s, basic(true));
    let p = group_check(&mut s, 1);
    let clip = Recording::fixture(p.clone());
    s.consume(json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{"@type":"chatPermissions","can_send_voice_notes":false}}));
    assert!(!p.valid());
    s.command(Command::Voice(I::Send {
        permit: p,
        recording: clip,
    }));
    assert_eq!(count(&s, "sendMessage"), 0);
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::Voice(U::Revoked { generation: 1, .. })))
    );
}

#[test]
fn reviewed_advanced_text_revokes_capture_and_is_mutually_exclusive_with_voice_review() {
    let mut s = ready();
    open(&mut s, basic(true));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    assert_eq!(s.access.can_send_with_options(CHAT), Some(true));
    let p = group_check(&mut s, 1);
    let recording = Recording::fixture(p.clone());
    let request = |s: &mut State, generation| {
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation,
        });
    };
    request(&mut s, 1);
    assert!(
        !p.valid(),
        "new explicit text review revokes old capture immediately"
    );
    assert_eq!(count(&s, "sendMessage"), 0);
    assert_eq!(count(&s, "getOption"), 1);
    reply(
        &mut s,
        "getOption",
        json!({"@type":"optionValueInteger","value":"1800000000"}),
    );
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            chat_id: CHAT,
            generation: 1,
            result: Ok(_)
        }
    )));
    let before = count(&s, "getChat");
    check(&mut s, 2);
    assert_eq!(count(&s, "getChat"), before);
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Voice(U::Permission {
            chat_id: CHAT,
            generation: 2,
            result: Err(_)
        })
    )));
    s.command(Command::Voice(I::Send {
        permit: p,
        recording,
    }));
    assert_eq!(count(&s, "sendMessage"), 0);
    s.command(Command::CancelTextDelivery {
        chat_id: CHAT,
        generation: 1,
    });
    let p = group_check(&mut s, 3);
    assert!(p.valid());
    assert_eq!(p.generation(), 3);
    assert_eq!(count(&s, "sendMessage"), 0);
}

#[test]
fn member_overview_never_cancels_existing_voice_review_or_opens_hidden_capture() {
    use crate::members::MemberCommand as M;
    let mut s = ready();
    open(&mut s, basic(true));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    let permit = group_check(&mut s, 1);
    let before = count(&s, "getChat");
    s.command(Command::Members(M::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!s.members_open());
    assert!(permit.valid());
    assert_eq!(count(&s, "getChat"), before);
    s.command(Command::Voice(I::Cancel {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!permit.valid());
    s.command(Command::Members(M::Browse {
        chat_id: CHAT,
        generation: 2,
    }));
    assert!(s.members_open());
    let before = count(&s, "getChat");
    check(&mut s, 2);
    assert!(s.members_open());
    assert_eq!(count(&s, "getChat"), before);
    assert!(matches!(
        s.events.back(),
        Some(Event::Voice(U::Permission {
            generation: 2,
            result: Err(_),
            ..
        }))
    ));
}

#[test]
fn group_info_never_cancels_an_existing_voice_review_or_opens_hidden_capture() {
    use crate::group_info::Command as G;
    let mut s = ready();
    open(&mut s, basic(true));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":900}}));
    let p = group_check(&mut s, 1);
    let before = count(&s, "getChat");
    s.command(Command::GroupInfo(G::Browse {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!s.group_info_open());
    assert!(p.valid());
    assert_eq!(count(&s, "getChat"), before);
    s.command(Command::Voice(I::Cancel {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!p.valid());
    s.command(Command::GroupInfo(G::Browse {
        chat_id: CHAT,
        generation: 2,
    }));
    assert!(s.group_info_open());
    let before = count(&s, "getChat");
    check(&mut s, 2);
    assert_eq!(count(&s, "getChat"), before);
    assert!(s.group_info_open());
    assert!(matches!(
        s.events.back(),
        Some(Event::Voice(U::Permission {
            generation: 2,
            result: Err(_),
            ..
        }))
    ));
}
