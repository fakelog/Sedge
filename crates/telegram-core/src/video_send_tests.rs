use super::*;

const CHAT: i64 = 42;
fn chat(video: bool) -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Video fixture",
        "type":{"@type":"chatTypeBasicGroup","basic_group_id":7},"block_list":null,
        "has_protected_content":false,"permissions":{"@type":"chatPermissions",
            "can_send_basic_messages":true,"can_send_documents":true,"can_send_photos":true,
            "can_send_videos":video,"can_send_polls":true,"can_send_voice_notes":true},"positions":[]})
}
fn group() -> Value {
    json!({"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}})
}
fn setup() -> State {
    let mut s = ready();
    s.access.own(900);
    s.consume(json!({"@type":"updateNewChat","chat":chat(true)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group()}));
    s.command(Command::OpenChat(CHAT));
    assert_eq!(s.access.can_send_video(CHAT), Some(true));
    s
}
#[test]
fn video_right_is_not_document_photo_or_unknown_paid_scope() {
    let mut s = setup();
    s.consume(
        json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{
        "can_send_documents":true,"can_send_photos":true,"can_send_videos":false}}),
    );
    assert_eq!(s.access.can_send_video(CHAT), Some(false));
    assert_eq!(
        s.access
            .can_send_media(CHAT, crate::media::MediaKind::Document),
        Some(true)
    );
    s.consume(
        json!({"@type":"updateChatPermissions","chat_id":CHAT,"permissions":{
        "can_send_documents":true,"can_send_photos":true}}),
    );
    assert_eq!(s.access.can_send_video(CHAT), None);
    let c = json!({"@type":"chat","id":43,"type":{"@type":"chatTypeSupergroup","supergroup_id":99,"is_channel":false},
        "block_list":null,"permissions":{"can_send_videos":true}});
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    let mut g = json!({"@type":"supergroup","id":99,"is_forum":false,"is_channel":false,
        "is_broadcast_group":false,"is_direct_messages_group":false,"status":{"@type":"chatMemberStatusMember"}});
    s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
    assert_eq!(s.access.can_send_video(43), None);
    g["paid_message_star_count"] = json!(1);
    s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
    assert_eq!(s.access.can_send_video(43), Some(false));
    g["paid_message_star_count"] = json!(0);
    s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
    assert_eq!(s.access.can_send_video(43), Some(true));
    g["is_forum"] = json!(true);
    s.consume(json!({"@type":"updateSupergroup","supergroup":g}));
    assert_eq!(s.access.can_send_video(43), Some(false));
}
#[cfg(not(feature = "native-video"))]
#[test]
fn default_build_cannot_mint_a_video_picker_proof() {
    assert!(!crate::video::available());
    assert!(
        crate::media::SelectedVideo::select_mp4(std::path::Path::new("/nonexistent.mp4")).is_err()
    );
}
#[cfg(all(unix, feature = "native-video"))]
mod native {
    use super::*;
    use crate::{
        media::SelectedVideo,
        video_upload::{Command as V, Event as E, Outcome as O, Permit},
    };
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    const CLIP: &[u8] = include_bytes!("../tests/fixtures/synthetic-bars.mp4");
    const OTHER: &[u8] = include_bytes!("../tests/fixtures/synthetic-av-sync.mp4");
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "sedge-video-upload-test-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Self(dir)
        }
        fn source(&self) -> PathBuf {
            let path = self.0.join("synthetic.mp4");
            fs::write(&path, CLIP).unwrap();
            path
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn setup_video(dir: &Temp) -> (State, SelectedVideo, PathBuf) {
        let mut s = setup();
        s.options.data_dir = dir.0.clone();
        let path = dir.source();
        let proof = SelectedVideo::select_mp4(&path).unwrap();
        assert_eq!(proof.metadata().duration_seconds(), 2);
        (s, proof, path)
    }
    fn open(s: &mut State, proof: SelectedVideo, generation: u64) -> (u64, Permit) {
        let permit = Permit::new(CHAT, generation);
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation,
            permit: permit.clone(),
            video: proof,
        }));
        reply(s, "getChat", chat(true));
        reply(s, "getBasicGroup", group());
        let token = s
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::VideoUpload(E::Ready {
                    chat_id: CHAT,
                    generation: g,
                    result: Ok(t),
                }) if *g == generation => Some(*t),
                _ => None,
            })
            .expect("fresh video review");
        assert!(permit.is_allowed());
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
        (token, permit)
    }
    fn confirm(s: &mut State, generation: u64, token: u64, p: &Permit) {
        s.command(Command::VideoUpload(V::Confirm {
            chat_id: CHAT,
            generation,
            token,
            permit: p.clone(),
            caption: "Reviewed caption".into(),
        }));
        reply(s, "getChat", chat(true));
        reply(s, "getBasicGroup", group());
    }
    fn queued(s: &State) -> &Value {
        s.requests
            .iter()
            .find(|q| q["@type"] == "sendMessage")
            .expect("queued video")
    }
    fn physical_send(s: &mut State) -> Option<Value> {
        while let Some(request) = s.next_native_request() {
            if request["@type"] == "sendMessage" {
                return Some(request);
            }
        }
        None
    }
    fn outcome(s: &State, generation: u64, token: u64) -> Option<&O> {
        s.events.iter().rev().find_map(|e| match e {
            Event::VideoUpload(E::Result {
                chat_id: CHAT,
                generation: g,
                token: t,
                outcome,
            }) if *g == generation && *t == token => Some(outcome),
            _ => None,
        })
    }
    fn file() -> Value {
        json!({"@type":"file","id":88,"size":CLIP.len(),"expected_size":CLIP.len(),
            "local":{"@type":"localFile","path":"","can_be_downloaded":true,"can_be_deleted":true,
            "is_downloading_active":false,"is_downloading_completed":false,"download_offset":0,"downloaded_prefix_size":0,"downloaded_size":0},
            "remote":{"@type":"remoteFile","id":"opaque","unique_id":"88","is_uploading_active":true,
                "is_uploading_completed":false,"uploaded_size":0}})
    }
    fn message(id: i64, token: u64, pending: bool) -> Value {
        json!({"@type":"message","id":id,"chat_id":CHAT,"is_outgoing":true,"date":123,"topic_id":null,
            "self_destruct_in":0.0,"ephemeral_message_id":0,"scheduling_state":null,"sending_state":if pending{json!({"@type":"messageSendingStatePending","sending_id":token})}else{Value::Null},
            "content":{"@type":"messageVideo","is_secret":false,"caption":{"@type":"formattedText","text":"Reviewed caption","entities":[]},
                "video":{"@type":"video","file_name":"synthetic.mp4","mime_type":"video/mp4","width":160,"height":90,"duration":2,
                "supports_streaming":false,"video":file()}}})
    }
    fn staged(q: &Value) -> PathBuf {
        q["input_message_content"]["video"]["video"]["path"]
            .as_str()
            .unwrap()
            .into()
    }
    #[test]
    fn mp4_picker_binds_bytes_beyond_matching_geometry_and_size() {
        let dir = Temp::new();
        let first = dir.0.join("first.mp4");
        let second = dir.0.join("second.mp4");
        let mut a = CLIP.to_vec();
        a.extend_from_slice(b"\0\0\0\x0cfreeaaaa");
        let mut b = a.clone();
        let n = b.len();
        b[n - 4..].copy_from_slice(b"bbbb");
        fs::write(&first, a).unwrap();
        fs::write(&second, b).unwrap();
        let proof = SelectedVideo::select_mp4(&first).unwrap();
        let other = SelectedVideo::select_mp4(&second).unwrap();
        assert_eq!(proof.metadata(), other.metadata());
        assert_eq!(proof.size(), other.size());
        assert!(proof.verified_stage(&first).is_ok());
        assert!(proof.verified_stage(&second).is_err());
        let confusing = dir.0.join("clip\u{202e}.mp4");
        fs::copy(&first, &confusing).unwrap();
        assert!(SelectedVideo::select_mp4(&confusing).is_err());
    }
    #[test]
    fn private_video_free_recipient_is_rechecked_before_review_and_confirmation() {
        let dir = Temp::new();
        let mut s = ready();
        s.options.data_dir = dir.0.clone();
        s.access.own(900);
        s.access.observe_person_own(900);
        let user = json!({"@type":"user","id":77,"first_name":"Fixture","last_name":"Sender",
            "have_access":true,"is_support":false,"is_contact":false,
            "type":{"@type":"userTypeRegular"},"usernames":null});
        let chat = json!({"@type":"chat","id":CHAT,"title":"Private fixture",
            "type":{"@type":"chatTypePrivate","user_id":77},"block_list":null,
            "has_protected_content":false,"permissions":{"can_send_videos":true},"positions":[]});
        s.consume(json!({"@type":"updateUser","user":user}));
        s.consume(json!({"@type":"updateNewChat","chat":chat}));
        s.command(Command::OpenChat(CHAT));
        reply(
            &mut s,
            "canSendMessageToUser",
            json!({"@type":"canSendMessageToUserResultOk"}),
        );
        assert_eq!(s.access.can_send_video(CHAT), Some(true));
        let proof = SelectedVideo::select_mp4(&dir.source()).unwrap();
        let paid = json!({"@type":"canSendMessageToUserResultUserHasPaidMessages","paid_message_star_count":5});
        let check = |s: &mut State, verdict: Value| {
            reply(s, "getChat", chat.clone());
            reply(s, "getUser", user.clone());
            assert!(
                s.requests
                    .iter()
                    .any(|q| q["@type"] == "canSendMessageToUser" && q["only_local"] == false)
            );
            reply(s, "canSendMessageToUser", verdict);
        };
        let review = |s: &mut State, generation| {
            let p = Permit::new(CHAT, generation);
            s.command(Command::VideoUpload(V::Review {
                chat_id: CHAT,
                generation,
                permit: p.clone(),
                video: proof.clone(),
            }));
            p
        };
        let p = review(&mut s, 1);
        check(&mut s, paid.clone());
        assert!(!p.is_allowed());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(E::Ready {
                generation: 1,
                result: Err(_),
                ..
            })
        )));
        let p = review(&mut s, 2);
        check(&mut s, json!({"@type":"canSendMessageToUserResultOk"}));
        let token = s
            .events
            .iter()
            .find_map(|e| match e {
                Event::VideoUpload(E::Ready {
                    generation: 2,
                    result: Ok(token),
                    ..
                }) => Some(*token),
                _ => None,
            })
            .unwrap();
        s.command(Command::VideoUpload(V::Confirm {
            chat_id: CHAT,
            generation: 2,
            token,
            permit: p.clone(),
            caption: "Reviewed caption".into(),
        }));
        check(&mut s, paid);
        assert!(matches!(outcome(&s, 2, token), Some(O::Rejected(_))));
        assert!(!p.is_allowed());
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));

        let p = review(&mut s, 3);
        check(&mut s, json!({"@type":"canSendMessageToUserResultOk"}));
        let token = s
            .events
            .iter()
            .find_map(|e| match e {
                Event::VideoUpload(E::Ready {
                    generation: 3,
                    result: Ok(token),
                    ..
                }) => Some(*token),
                _ => None,
            })
            .unwrap();
        s.command(Command::VideoUpload(V::Confirm {
            chat_id: CHAT,
            generation: 3,
            token,
            permit: p.clone(),
            caption: "Reviewed caption".into(),
        }));
        check(&mut s, json!({"@type":"canSendMessageToUserResultOk"}));
        let q = queued(&s).clone();
        assert_eq!(s.access.add_contact_candidate(CHAT), Some(77));
        assert_eq!(s.access.block_user_candidate(CHAT), Some(77));
        assert!(s.video_blocks_person(77));
        assert!(
            !s.video_blocks_person(78),
            "unrelated private identities are not reserved"
        );
        s.command(Command::ManageContact(
            crate::contact::ManageCommand::Review {
                generation: 1,
                source: crate::contact::ManageSource::PrivateChat { chat_id: CHAT },
            },
        ));
        s.command(Command::BlockUser(
            crate::blocked::BlockUserCommand::Review {
                chat_id: CHAT,
                generation: 1,
            },
        ));
        assert!(!s.contact_management_busy() && !s.context_block_busy());
        assert!(p.is_allowed() && s.video_blocks_person(77));
        assert_eq!(
            queued(&s),
            &q,
            "competing person reviews cannot withdraw the queued exact video"
        );
    }
    #[test]
    fn early_video_delivery_waits_for_exact_pending_identity() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        let (token, p) = open(&mut s, proof, 1);
        confirm(&mut s, 1, token, &p);
        let stage = staged(queued(&s));
        let q = physical_send(&mut s).expect("actual native video dispatch");
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":message(1<<20,token,false)}));
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":message(2<<20,token,false)}));
        assert!(outcome(&s, 1, token).is_none());
        assert!(stage.exists());
        wire_reply(&mut s, &q, message(500, token, true));
        assert!(matches!(outcome(&s, 1, token), Some(O::Sent)));
        assert!(!stage.exists());
    }
    #[test]
    fn mp4_native_review_stages_identical_bytes_and_exact_native_terminal_owns_video() {
        let dir = Temp::new();
        let (mut s, proof, path) = setup_video(&dir);
        let (token, permit) = open(&mut s, proof, 1);
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
        confirm(&mut s, 1, token, &permit);
        let q = queued(&s).clone();
        let c = &q["input_message_content"];
        assert_eq!(c["@type"], "inputMessageVideo");
        assert_eq!(c["video"]["@type"], "inputVideo");
        assert_eq!(c["video"]["duration"], 2);
        assert_eq!(c["video"]["width"], 160);
        assert_eq!(c["video"]["height"], 90);
        assert_eq!(c["video"]["supports_streaming"], false);
        assert!(c["video"]["thumbnail"].is_null() && c["video"]["cover"].is_null());
        assert!(
            q["topic_id"].is_null()
                && q["reply_to"].is_null()
                && q["options"]["scheduling_state"].is_null()
        );
        assert_eq!(q["options"]["sending_id"], token);
        assert_eq!(q["options"]["paid_message_star_count"], 0);
        assert_eq!(c["caption"]["text"], "Reviewed caption");
        let stage = staged(&q);
        assert_ne!(stage, path);
        assert_eq!(fs::read(&stage).unwrap(), CLIP);
        assert!(s.send_busy(CHAT));
        let q = physical_send(&mut s).expect("actual native video dispatch");
        assert!(!s.allow_native_video_dispatch(&q), "one physical dispatch");
        wire_reply(&mut s, &q, message(500, token, true));
        assert!(outcome(&s, 1, token).is_none());
        assert!(stage.exists());
        let mut uploaded = file();
        uploaded["remote"]["is_uploading_completed"] = json!(true);
        uploaded["remote"]["uploaded_size"] = json!(CLIP.len());
        s.consume(json!({"@type":"updateFile","file":uploaded}));
        assert!(outcome(&s, 1, token).is_none(), "uploaded is not delivered");
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":501,"message":message(1<<20,token,false)}));
        assert!(outcome(&s, 1, token).is_none());
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":message(2<<20,token,false)}));
        assert!(matches!(outcome(&s, 1, token), Some(O::Sent)));
        assert!(!s.send_busy(CHAT));
        assert!(!stage.exists());
        assert!(!permit.is_allowed());
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::Sent { chat_id: CHAT } | Event::SendFailed { chat_id: CHAT, .. }
        )));
    }
    #[test]
    fn explicit_global_search_revokes_only_predispatch_video_and_rejects_hidden_review() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
        s.requests.clear();
        let search = |generation| Command::SearchGlobalMessages {
            generation,
            query: "fixture".into(),
            offset: String::new(),
            dates: Default::default(),
        };
        s.command(search(1));
        assert!(s.requests.iter().any(|q| q["@type"] == "searchMessages"));
        let hidden = Permit::new(CHAT, 1);
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 1,
            permit: hidden.clone(),
            video: proof.clone(),
        }));
        assert!(
            !hidden.is_allowed(),
            "a stale video action must not clear the search guard"
        );
        assert!(
            !s.requests
                .iter()
                .any(|q| q["@type"] == "getChat" || q["@type"] == "sendMessage")
        );
        assert!(s.requests.iter().any(|q| q["@type"] == "searchMessages"));
        s.command(Command::ClearSearch);
        let (token, p) = open(&mut s, proof.clone(), 2);
        confirm(&mut s, 2, token, &p);
        let stage = staged(queued(&s));
        let queued_before = queued(&s).clone();
        s.command(search(1));
        s.command(Command::OpenGlobalSearchResult {
            generation: 1,
            chat_id: CHAT,
            message_id: 123,
            destination: crate::GlobalSearchDestination::Message,
        });
        assert!(p.is_allowed() && stage.exists());
        assert_eq!(
            queued(&s),
            &queued_before,
            "obsolete global requests cannot withdraw an unrelated video owner"
        );
        assert!(outcome(&s, 2, token).is_none());
        s.command(search(2));
        assert!(!p.is_allowed());
        assert!(matches!(outcome(&s, 2, token), Some(O::Rejected(_))));
        assert!(!stage.exists());
        assert!(s.requests.iter().any(|q| q["@type"] == "searchMessages"));
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
        s.command(Command::ClearSearch);
        let (token, p) = open(&mut s, proof, 3);
        confirm(&mut s, 3, token, &p);
        let stage = staged(queued(&s));
        let q = physical_send(&mut s).expect("native send already dispatched");
        s.command(search(3));
        assert!(s.requests.iter().any(|q| q["@type"] == "searchMessages"));
        assert!(outcome(&s, 3, token).is_none() && stage.exists() && s.send_busy(CHAT));
        wire_reply(&mut s, &q, message(500, token, true));
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":message(2<<20,token,false)}));
        assert!(matches!(outcome(&s, 3, token), Some(O::Sent)));
        assert!(!stage.exists() && !s.send_busy(CHAT));
    }
    #[test]
    fn native_video_permit_revocation_and_identity_block_before_physical_dispatch() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        let (token, p) = open(&mut s, proof.clone(), 1);
        confirm(&mut s, 1, token, &p);
        let stage = staged(queued(&s));
        p.revoke();
        assert!(physical_send(&mut s).is_none());
        assert!(matches!(outcome(&s, 1, token), Some(O::Rejected(_))));
        assert!(!stage.exists() && !s.send_busy(CHAT));
        let (token, p) = open(&mut s, proof, 2);
        confirm(&mut s, 2, token, &p);
        let stage = staged(queued(&s));
        s.drafts.blocked = true;
        assert!(physical_send(&mut s).is_none());
        assert!(matches!(outcome(&s, 2, token), Some(O::Rejected(_))));
        assert!(!stage.exists());
    }
    #[test]
    fn queued_video_reserves_same_chat_against_ordinary_advanced_and_poll_sends() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        let (token, permit) = open(&mut s, proof, 1);
        confirm(&mut s, 1, token, &permit);
        let q = queued(&s).clone();
        let stage = staged(&q);
        assert!(s.send_busy(CHAT));
        s.command(Command::SendText {
            chat_id: CHAT,
            text: "Second message".into(),
        });
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation: 1,
        });
        s.command(Command::RequestPollCreation {
            chat_id: CHAT,
            generation: 1,
        });
        s.command(Command::Voice(crate::voice::Intent::Check {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::Voice(crate::voice::Update::Permission {
                chat_id: CHAT,
                generation: 1,
                result: Err(_)
            })
        )));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::TextDeliveryReady {
                chat_id: CHAT,
                generation: 1,
                result: Err(_)
            }
        )));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::PollCreationReady {
                chat_id: CHAT,
                generation: 1,
                result: Err(_)
            }
        )));
        assert!(outcome(&s, 1, token).is_none());
        assert_eq!(
            s.requests
                .iter()
                .filter(|q| q["@type"] == "sendMessage")
                .count(),
            1
        );
        assert!(stage.exists() && permit.is_allowed());
        assert_eq!(physical_send(&mut s).unwrap(), q);
        wire_reply(&mut s, &q, message(500, token, true));
        assert!(s.send_busy(CHAT));
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation: 2,
        });
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::TextDeliveryReady {
                chat_id: CHAT,
                generation: 2,
                result: Err(_)
            }
        )));
        s.consume(
            json!({"@type":"updateMessageSendSucceeded","old_message_id":500,
            "message":message(2<<20,token,false)}),
        );
        assert!(matches!(outcome(&s, 1, token), Some(O::Sent)));
        assert!(!s.send_busy(CHAT));
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation: 3,
        });
        assert!(
            s.requests
                .iter()
                .any(|q| q["@type"] == "getOption" && q["name"] == "unix_time")
        );
    }

    #[test]
    fn video_cannot_replace_a_queued_native_schedule_and_clock_guard_keeps_exact_request() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        let now = 1_800_000_000i64;
        let clock = |s: &mut State, t: i64| {
            reply(
                s,
                "getOption",
                json!({"@type":"optionValueInteger","value":t.to_string()}),
            );
        };
        s.command(Command::RequestTextDelivery {
            chat_id: CHAT,
            generation: 1,
        });
        clock(&mut s, now);
        let token = s
            .events
            .iter()
            .find_map(|e| match e {
                Event::TextDeliveryReady {
                    chat_id: CHAT,
                    generation: 1,
                    result: Ok(limit),
                } => Some(limit.token),
                _ => None,
            })
            .unwrap();
        s.command(Command::SendTextWithOptions {
            chat_id: CHAT,
            generation: 1,
            token,
            text: "Reviewed schedule".into(),
            spans: vec![],
            mode: crate::TextDeliveryMode::Scheduled {
                send_date: now + 600,
                silent: false,
            },
        });
        reply(&mut s, "getChat", chat(true));
        reply(&mut s, "getBasicGroup", group());
        clock(&mut s, now + 1);
        let q = queued(&s).clone();
        assert_eq!(q["input_message_content"]["@type"], "inputMessageText");
        let permit = Permit::new(CHAT, 1);
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 1,
            permit: permit.clone(),
            video: proof,
        }));
        assert!(!permit.is_allowed());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(E::Ready {
                generation: 1,
                result: Err(_),
                ..
            })
        )));
        assert!(s.send_busy(CHAT));
        assert_eq!(
            physical_send(&mut s).unwrap(),
            q,
            "the actual schedule still owns the physical request"
        );
    }
    #[test]
    fn video_does_not_withdraw_an_approved_voice_review_or_device_permit() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        s.command(Command::Voice(crate::voice::Intent::Check {
            chat_id: CHAT,
            generation: 1,
        }));
        reply(&mut s, "getChat", chat(true));
        reply(&mut s, "getBasicGroup", group());
        let voice = s
            .events
            .iter()
            .find_map(|e| match e {
                Event::Voice(crate::voice::Update::Permission {
                    chat_id: CHAT,
                    generation: 1,
                    result: Ok(permit),
                }) => Some(permit.clone()),
                _ => None,
            })
            .expect("actual native voice permission, no device opened");
        let permit = Permit::new(CHAT, 1);
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 1,
            permit: permit.clone(),
            video: proof.clone(),
        }));
        assert!(!permit.is_allowed());
        assert!(voice.valid() && s.voice_record.review_active());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(E::Ready {
                generation: 1,
                result: Err(_),
                ..
            })
        )));
        s.command(Command::Voice(crate::voice::Intent::Cancel {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(!voice.valid());
        let (_, permit) = open(&mut s, proof, 2);
        assert!(permit.is_allowed());
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    }

    #[test]
    fn own_profile_cannot_edit_during_physically_owned_video_and_new_media_waits_for_profile() {
        use crate::{
            self_profile::{Command as P, Event as PE, Field},
            settings::{SettingsCommand as S, SettingsEvent as SE},
        };
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        s.access.observe_person_own(900);
        let (token, p) = open(&mut s, proof.clone(), 1);
        confirm(&mut s, 1, token, &p);
        let stage = staged(queued(&s));
        let request = physical_send(&mut s).unwrap();
        wire_reply(&mut s, &request, message(500, token, true));
        s.command(Command::Settings(S::Browse { generation: 1 }));
        assert!(!p.is_allowed() && stage.exists());
        assert!(s.video_upload.active_work());
        let own = json!({"@type":"user","id":900,"type":{"@type":"userTypeRegular"},
            "first_name":"Fixture","last_name":"Owner","phone_number":"12345678"});
        reply(&mut s, "getMe", own);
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
        let begin = |s: &mut State, serial| {
            s.command(Command::Settings(S::SelfProfile {
                generation: 1,
                action: P::Begin {
                    serial,
                    field: Field::Name,
                },
            }))
        };
        begin(&mut s, 1);
        assert!(s.events.iter().any(|e| matches!(e,Event::Settings(SE::SelfProfile{
            generation:1,event:PE::Ready{serial:1,result:Err(reason),..}}) if reason.contains("attachment transfer"))));
        assert!(!s.self_profile_edit_active());
        assert!(stage.exists());
        s.consume(json!({"@type":"updateMessageSendSucceeded","old_message_id":500,"message":message(2<<20,token,false)}));
        assert!(matches!(outcome(&s, 1, token), Some(O::Sent)));
        assert!(!stage.exists() && !s.video_upload.active_work());
        begin(&mut s, 2);
        assert!(s.self_profile_edit_active());
        let permit = Permit::new(CHAT, 2);
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 2,
            permit: permit.clone(),
            video: proof,
        }));
        assert!(!permit.is_allowed());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(E::Ready {
                generation: 2,
                result: Err(_),
                ..
            })
        )));
        s.command(Command::Voice(crate::voice::Intent::Check {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::Voice(crate::voice::Update::Permission {
                generation: 1,
                result: Err(_),
                ..
            })
        )));
        assert!(s.self_profile_edit_active());
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    }

    #[test]
    fn fresh_video_permission_and_selected_identity_are_checked_again_before_staging() {
        let dir = Temp::new();
        let (mut s, proof, path) = setup_video(&dir);
        let (token, p) = open(&mut s, proof.clone(), 1);
        s.command(Command::VideoUpload(V::Confirm {
            chat_id: CHAT,
            generation: 1,
            token,
            permit: p,
            caption: "Reviewed caption".into(),
        }));
        reply(&mut s, "getChat", chat(false));
        assert!(matches!(outcome(&s, 1, token), Some(O::Rejected(_))));
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
        let (token, p) = open(&mut s, proof, 2);
        fs::write(path, OTHER).unwrap();
        confirm(&mut s, 2, token, &p);
        assert!(matches!(outcome(&s, 2, token), Some(O::Rejected(_))));
        assert!(!s.requests.iter().any(|q| q["@type"] == "sendMessage"));
    }
    #[test]
    fn dispatched_video_cancel_does_not_delete_stage_or_optimistically_release_unknown() {
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        let (token, p) = open(&mut s, proof.clone(), 1);
        confirm(&mut s, 1, token, &p);
        let stage = staged(queued(&s));
        let q = physical_send(&mut s).expect("actual native video dispatch");
        s.command(Command::VideoUpload(V::Cancel {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(stage.exists() && s.send_busy(CHAT));
        assert!(!p.is_allowed());
        assert!(outcome(&s, 1, token).is_none());
        let mut wrong = message(500, token, true);
        wrong["sending_state"]["sending_id"] = json!(token + 1);
        wire_reply(&mut s, &q, wrong);
        assert!(matches!(outcome(&s, 1, token), Some(O::Unverified(_))));
        assert!(stage.exists() && s.send_busy(CHAT));
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 2,
            permit: Permit::new(CHAT, 2),
            video: proof,
        }));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::VideoUpload(E::Ready {
                generation: 2,
                result: Err(_),
                ..
            })
        )));
        assert!(stage.exists());
        authorize(&mut s, "authorizationStateClosed");
        assert!(!stage.exists());
    }
    #[test]
    fn member_overview_preserves_review_queued_and_uncertain_video_owner() {
        use crate::members::MemberCommand as M;
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        s.access.observe_person_own(900);
        let (token, p) = open(&mut s, proof.clone(), 1);
        s.command(Command::Members(M::Browse {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(!s.members_open());
        assert!(p.is_allowed());
        confirm(&mut s, 1, token, &p);
        let path = staged(queued(&s));
        s.command(Command::Members(M::Browse {
            chat_id: CHAT,
            generation: 2,
        }));
        assert!(!s.members_open());
        assert!(p.is_allowed() && path.exists());
        let q = physical_send(&mut s).expect("actual native video owner");
        s.command(Command::Members(M::Browse {
            chat_id: CHAT,
            generation: 3,
        }));
        assert!(!s.members_open());
        assert!(p.is_allowed() && path.exists() && s.send_busy(CHAT));
        let mut wrong = message(500, token, true);
        wrong["sending_state"]["sending_id"] = json!(token + 1);
        wire_reply(&mut s, &q, wrong);
        assert!(matches!(outcome(&s, 1, token), Some(O::Unverified(_))));
        s.command(Command::Members(M::Browse {
            chat_id: CHAT,
            generation: 4,
        }));
        assert!(!s.members_open());
        assert!(path.exists() && s.send_busy(CHAT));
        assert!(matches!(outcome(&s, 1, token), Some(O::Unverified(_))));
        authorize(&mut s, "authorizationStateClosed");
        assert!(!path.exists());

        let mut s = setup();
        s.access.observe_person_own(900);
        s.command(Command::Members(M::Browse {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(s.members_open());
        let before = s.requests.len();
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 1,
            permit: Permit::new(CHAT, 1),
            video: proof,
        }));
        assert!(s.members_open());
        assert_eq!(s.requests.len(), before);
        assert!(matches!(
            s.events.back(),
            Some(Event::VideoUpload(E::Ready {
                generation: 1,
                result: Err(_),
                ..
            }))
        ));
    }
    #[test]
    fn group_info_cannot_revoke_queued_or_uncertain_video_owner_or_open_hidden_upload() {
        use crate::group_info::Command as G;
        let dir = Temp::new();
        let (mut s, proof, _) = setup_video(&dir);
        s.access.observe_person_own(900);
        let (token, p) = open(&mut s, proof.clone(), 1);
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(!s.group_info_open());
        assert!(p.is_allowed());
        confirm(&mut s, 1, token, &p);
        let path = staged(queued(&s));
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 2,
        }));
        assert!(!s.group_info_open());
        assert!(p.is_allowed() && path.exists());
        let q = physical_send(&mut s).expect("actual native video dispatch");
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 3,
        }));
        assert!(!s.group_info_open());
        assert!(p.is_allowed() && s.send_busy(CHAT) && path.exists());
        let mut wrong = message(500, token, true);
        wrong["sending_state"]["sending_id"] = json!(token + 1);
        wire_reply(&mut s, &q, wrong);
        assert!(matches!(outcome(&s, 1, token), Some(O::Unverified(_))));
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 4,
        }));
        assert!(!s.group_info_open());
        assert!(path.exists() && s.send_busy(CHAT));
        assert!(matches!(outcome(&s, 1, token), Some(O::Unverified(_))));
        authorize(&mut s, "authorizationStateClosed");
        assert!(!path.exists());
        let mut s = setup();
        s.access.observe_person_own(900);
        s.command(Command::GroupInfo(G::Browse {
            chat_id: CHAT,
            generation: 1,
        }));
        assert!(s.group_info_open());
        let before = s.requests.len();
        s.command(Command::VideoUpload(V::Review {
            chat_id: CHAT,
            generation: 1,
            permit: Permit::new(CHAT, 1),
            video: proof,
        }));
        assert_eq!(s.requests.len(), before);
        assert!(s.group_info_open());
        assert!(matches!(
            s.events.back(),
            Some(Event::VideoUpload(E::Ready {
                generation: 1,
                result: Err(_),
                ..
            }))
        ));
    }

    mod prepared_notes {
        include!("video_note_send_tests.rs");
    }
}
