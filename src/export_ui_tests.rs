//! Actual native save-picker UI flow with only synthetic fixture data and a
//! local mock TDLib command channel. The anonymous copy/publication is real.
use super::{active, message};
use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use telegram_core::{
    Command, Event, Message,
    media::{LocalMedia, MediaAttachment},
};
struct Fixture {
    root: PathBuf,
    files: PathBuf,
    source: PathBuf,
    output: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "sedge-export-ui-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let profile = root.join("profile");
        let files = profile.join("files");
        let output = root.join("output");
        for p in [&root, &profile, &files, &output] {
            fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        }
        let source = files.join("fixture.txt");
        fs::write(&source, b"Synthetic export fixture.").unwrap();
        Self {
            root,
            files,
            source,
            output,
        }
    }
    fn path(&self) -> PathBuf {
        self.output.join("chosen.txt")
    }
    fn message(&self, id: i64, can_save: bool, spoiler: bool, outgoing: bool) -> Message {
        let size = fs::metadata(&self.source).unwrap().len();
        let raw = format!(
            r#"{{"@type":"message","can_be_saved":{can_save},"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{{"@type":"messageDocument","has_spoiler":{spoiler},"document":{{"@type":"document","file_name":"Fixture.txt","mime_type":"text/plain","document":{{"@type":"file","id":61,"size":{size},"local":{{"@type":"localFile","is_downloading_completed":true}},"remote":{{"@type":"remoteFile"}}}}}},"caption":{{"@type":"formattedText","text":"Synthetic file","entities":[]}}}}}}"#
        );
        Message {
            id,
            chat_id: 11,
            outgoing,
            is_text: false,
            text: "File".into(),
            media: Some(MediaAttachment::from_message(&raw.parse().unwrap()).unwrap()),
            album: None,
            static_location: None,
            local_media: LocalMedia::verified_test_download(&self.files, &self.source, 61),
            ..message()
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[gpui_kit::test]
fn native_save_picker_fresh_permission_real_copy_then_saved(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let selected = fixture.path();
    let (app, mut visual, rx) = active(cx);
    let m = fixture.message(101, true, false, false);
    let proof = m.local_media.clone().unwrap();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![m],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("save-attachment", 101u64)).visible());
        w.click(("save-attachment", 101u64), cx);
        w.render_frame(cx);
    });
    assert!(cx.did_prompt_for_new_path());
    assert!(!selected.exists() && rx.try_recv().is_err());
    cx.simulate_new_path_selection(|_| Some(selected.clone()));
    cx.run_until_parked();
    let Ok(Command::PrepareMediaExport {
        ticket,
        chat_id: 11,
        message_id: 101,
        file_id: 61,
    }) = rx.try_recv()
    else {
        panic!("fresh native permission must precede copy");
    };
    assert!(!selected.exists());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaExportPermission {
                    ticket,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61,
                    result: Ok(proof.clone()),
                },
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert!(
        !selected.exists(),
        "the anonymous copy is not yet published"
    );
    let Ok(Command::PrepareMediaExport {
        ticket: confirmation,
        chat_id: 11,
        message_id: 101,
        file_id: 61,
    }) = rx.try_recv()
    else {
        panic!("fresh permission after staging");
    };
    assert_ne!(confirmation, ticket);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaExportPermission {
                    ticket: confirmation,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61,
                    result: Ok(proof),
                },
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(
        fs::read(&selected).unwrap(),
        fs::read(&fixture.source).unwrap()
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(("save-status", 101u64)).visible());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn save_cancel_and_stale_scope_never_write_or_request_download(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let selected = fixture.path();
    let (app, mut visual, rx) = active(cx);
    let m = fixture.message(101, true, false, false);
    let proof = m.local_media.clone().unwrap();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![m.clone()],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("save-attachment", 101u64), cx);
    });
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert!(rx.try_recv().is_err() && !selected.exists());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("save-attachment", 101u64), cx);
        // A switch while the OS dialog is outstanding invalidates its callback.
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    cx.simulate_new_path_selection(|_| Some(selected.clone()));
    cx.run_until_parked();
    assert!(rx.try_recv().is_err() && !selected.exists());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.open_chat(11, w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![m],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click(("save-attachment", 101u64), cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    cx.simulate_new_path_selection(|_| Some(selected.clone()));
    cx.run_until_parked();
    let Ok(Command::PrepareMediaExport { ticket, .. }) = rx.try_recv() else {
        panic!("permission");
    };
    // A new authorization stage invalidates an already returned destination.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(telegram_core::AuthStage::Closed), w, cx);
            v.receive(
                Event::MediaExportPermission {
                    ticket,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61,
                    result: Ok(proof),
                },
                w,
                cx,
            );
        })
    });
    cx.run_until_parked();
    assert!(!selected.exists() && rx.try_recv().is_err());
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 0);
}
#[gpui_kit::test]
fn save_controls_hide_outgoing_spoiler_and_revoked_attachments(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![
                        fixture.message(101, true, false, true),
                        fixture.message(102, true, true, false),
                        fixture.message(103, false, false, false),
                        fixture.message(104, true, false, false),
                    ],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        for id in [101u64, 102, 103] {
            assert!(w.try_find(("save-attachment", id)).is_none());
        }
        assert!(w.find(("save-attachment", 104u64)).visible());
        w.click(("save-attachment", 104u64), cx);
        // Revocation after prompt: no preflight, even if the chooser returns.
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(fixture.message(104, false, false, false)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    cx.simulate_new_path_selection(|_| Some(fixture.path()));
    cx.run_until_parked();
    assert!(rx.try_recv().is_err() && !fixture.path().exists());
}

#[gpui_kit::test]
fn stale_final_permission_drops_the_staged_anonymous_copy(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let selected = fixture.path();
    let (app, mut visual, rx) = active(cx);
    let m = fixture.message(101, true, false, false);
    let proof = m.local_media.clone().unwrap();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![m],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("save-attachment", 101u64), cx);
    });
    cx.simulate_new_path_selection(|_| Some(selected.clone()));
    cx.run_until_parked();
    let Ok(Command::PrepareMediaExport { ticket, .. }) = rx.try_recv() else {
        panic!("first permission");
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaExportPermission {
                    ticket,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61,
                    result: Ok(proof.clone()),
                },
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    let Ok(Command::PrepareMediaExport {
        ticket: confirmation,
        ..
    }) = rx.try_recv()
    else {
        panic!("final permission");
    };
    assert_ne!(confirmation, ticket);
    assert!(!selected.exists());
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 0);
    // Even if a successful fresh permission is subsequently delivered,
    // changing the visible workspace revokes the staged publication.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.show_settings(w, cx);
            v.receive(
                Event::MediaExportPermission {
                    ticket: confirmation,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61,
                    result: Ok(proof),
                },
                w,
                cx,
            );
        })
    });
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Command::Settings(_))));
    assert!(!selected.exists());
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 0);
}

fn stage_with_rows(
    cx: &mut TestAppContext,
    fixture: &Fixture,
    mut rows: Vec<Message>,
    retain_draft: bool,
) -> (
    gpui_kit::Entity<super::Desktop>,
    gpui_kit::VisualTestContext,
    async_channel::Receiver<Command>,
    LocalMedia,
    u64,
) {
    let (app, mut visual, rx) = active(cx);
    if retain_draft {
        visual.simulate_input("Retained ordinary draft");
    }
    let m = fixture.message(101, true, false, false);
    let proof = m.local_media.clone().unwrap();
    rows.push(m);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: rows,
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            let row = v
                .conversation
                .messages
                .iter()
                .position(|m| m.id == 101)
                .unwrap();
            v.history.update(cx, |s, cx| s.scroll_to_item(row, cx));
        });
        w.render_frame(cx);
        w.click(("save-attachment", 101u64), cx);
    });
    let destination = fixture.path();
    cx.simulate_new_path_selection(|_| Some(destination.clone()));
    cx.run_until_parked();
    let Ok(Command::PrepareMediaExport { ticket, .. }) = rx.try_recv() else {
        panic!("first native export permission")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaExportPermission {
                    ticket,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61,
                    result: Ok(proof.clone()),
                },
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    let Ok(Command::PrepareMediaExport {
        ticket: confirmation,
        ..
    }) = rx.try_recv()
    else {
        panic!("post-copy native export confirmation")
    };
    assert_ne!(ticket, confirmation);
    assert!(!destination.exists());
    (app, visual, rx, proof, confirmation)
}
fn delayed_grant(ticket: u64, proof: LocalMedia) -> Event {
    Event::MediaExportPermission {
        ticket,
        chat_id: 11,
        message_id: 101,
        file_id: 61,
        result: Ok(proof),
    }
}
#[gpui_kit::test]
fn channel_comments_revoke_staged_export_and_keep_ordinary_draft(cx: &mut TestAppContext) {
    use telegram_core::thread::{ThreadCommand as T, ThreadSource};
    let fixture = Fixture::new();
    let (app, mut visual, rx, proof, ticket) = stage_with_rows(
        cx,
        &fixture,
        vec![super::channel_post_fixture(11, 1, Some(0))],
        true,
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let row = v
                .conversation
                .messages
                .iter()
                .position(|m| m.id == 1)
                .unwrap();
            v.history.update(cx, |s, cx| s.scroll_to_item(row, cx));
        });
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(super::comment_grants(11, 1, true), w, cx)
        });
        w.render_frame(cx);
        w.click("comments-action", cx);
        w.render_frame(cx);
        assert!(w.find("thread-pane").visible());
        assert!(w.try_find(("save-attachment", 101u64)).is_none());
        app.update(cx, |v, cx| {
            assert!(!v.command(
                Command::PrepareMediaExport {
                    ticket: 99,
                    chat_id: 11,
                    message_id: 101,
                    file_id: 61
                },
                cx
            ));
            v.receive(delayed_grant(ticket, proof), w, cx);
            assert_eq!(v.conversation.draft(11), "Retained ordinary draft");
        });
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Thread(T::Open {
            source: ThreadSource {
                chat_id: 11,
                message_id: 1
            },
            ..
        }))
    ));
    cx.run_until_parked();
    assert!(!fixture.path().exists());
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 0);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("thread-back-channel", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retained ordinary draft"
        );
    });
}
#[gpui_kit::test]
fn starting_new_local_audio_revokes_export_confirmation_without_mutating_file(
    cx: &mut TestAppContext,
) {
    use crate::{attachments::MediaTarget, audio_player::fixtures::AudioFixture};
    use telegram_core::audio::{Playback, PlaybackCommand};
    let audio = AudioFixture::new();
    let fixture = Fixture::new();
    let (app, mut visual, rx, proof, ticket) =
        stage_with_rows(cx, &fixture, vec![audio.message(2, true)], false);
    let (tx, audio_rx) = async_channel::bounded(8);
    let (_evt, events) = async_channel::bounded(8);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: events.clone(),
                })
            });
            v.start_local_audio(
                MediaTarget {
                    chat: 11,
                    message: 2,
                    file: 77,
                },
                w,
                cx,
            );
            assert!(v.audio_player.has_session());
            v.receive(delayed_grant(ticket, proof), w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find(("save-attachment", 101u64)).is_none());
        app.update(cx, |v, cx| v.dismiss_audio(cx));
    });
    assert_eq!(audio_rx.try_recv().unwrap(), PlaybackCommand::Stop);
    assert!(!fixture.path().exists());
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 0);
    assert!(rx.try_recv().is_err());
}
#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn opening_real_local_video_revokes_earlier_export_publication(cx: &mut TestAppContext) {
    use crate::{attachments::MediaTarget, video_viewer::fixtures::Fixture as VideoFixture};
    let video = VideoFixture::new();
    let fixture = Fixture::new();
    let (app, mut visual, rx, proof, ticket) =
        stage_with_rows(cx, &fixture, vec![video.message(3, true)], false);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: 3,
                    file: 81,
                },
                w,
                cx,
            );
            assert!(v.video_viewer.active());
            v.receive(delayed_grant(ticket, proof), w, cx);
            v.dismiss_video(w, cx);
        });
    });
    cx.run_until_parked();
    assert!(!fixture.path().exists());
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 0);
    assert!(rx.try_recv().is_err());
}
