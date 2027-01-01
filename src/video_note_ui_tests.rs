//! Actual native GPUI controls and local synthetic square MP4; no account/device.
use super::*;
use crate::video_viewer::fixtures::Fixture;
use gpui_kit::{px, size};
pub(super) const NOTE_ID: i64 = 1 << 20;

#[gpui_kit::test]
fn video_note_requires_explicit_download_and_exact_local_proof(cx: &mut TestAppContext) {
    let f = Fixture::note();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(700.), px(650.)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![f.note_message(NOTE_ID, true, false, false)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("media-action", NOTE_ID as u64)).visible());
        assert!(w.try_find(("view-video-note", NOTE_ID as u64)).is_none());
        assert!(!app.read(cx).video_viewer.active());
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click(("media-action", NOTE_ID as u64), cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: NOTE_ID,
            file_id: 83,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(f.note_message(NOTE_ID, true, false, true)),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        #[cfg(feature = "native-video")]
        assert!(
            w.try_find(("view-video-note", NOTE_ID as u64))
                .is_none_or(|el| el.disabled() == Some(true))
        );
        assert!(!app.read(cx).video_viewer.active());
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: NOTE_ID,
                    file_id: 83,
                    generation: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        #[cfg(feature = "native-video")]
        assert!(w.find(("view-video-note", NOTE_ID as u64)).visible());
        #[cfg(not(feature = "native-video"))]
        {
            assert!(w.find(("video-note-unavailable", NOTE_ID as u64)).visible());
            assert!(w.try_find(("view-video-note", NOTE_ID as u64)).is_none());
        }
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(f.note_message(NOTE_ID, false, false, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find(("view-video-note", NOTE_ID as u64)).is_none());
        assert!(!app.read(cx).video_viewer.active());
    });
    assert!(
        rx.try_recv().is_err(),
        "settlement/protection/paint never plays or opens content"
    );
}
#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn actual_received_video_note_local_square_play_pause_and_native_viewed_update(
    cx: &mut TestAppContext,
) {
    use telegram_core::video::{self, Phase};
    let f = Fixture::note();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(760.), px(650.)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![f.note_message(NOTE_ID, true, false, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
        w.click(("view-video-note", NOTE_ID as u64), cx);
    });
    await_video(cx, &mut visual, &app, "note first actual frame", |v| {
        v.ready()
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        let s = app.read(cx).video_viewer.state().unwrap();
        assert_eq!(
            (s.phase, s.metadata.width, s.metadata.height, s.position_us),
            (Phase::Paused, 160, 160, 0)
        );
        assert!(w.find("decoded-video").visible());
        assert!(w.find("video-play").visible());
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "actual playing note", |v| {
        v.state()
            .is_some_and(|s| s.phase == Phase::Playing && s.position_us > 0)
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "paused note", |v| {
        v.state().is_some_and(|s| s.phase == Phase::Paused)
    });
    assert!(
        rx.try_recv().is_err(),
        "local-only playback without a native scoped grant cannot mark viewed"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(f.note_message(NOTE_ID, true, true, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            app.read(cx).video_viewer.ready(),
            "actual native viewed update does not revoke unchanged file playback"
        );
        assert!(
            app.read(cx).conversation.messages[0]
                .media
                .as_ref()
                .unwrap()
                .video_note()
                .unwrap()
                .viewed()
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(f.note_message(NOTE_ID, false, true, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
        assert!(w.try_find("decoded-video").is_none());
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !video::ready_to_open() {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(rx.try_recv().is_err());
}
#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn received_note_mismatched_real_geometry_has_no_frame_or_action(cx: &mut TestAppContext) {
    use telegram_core::video;
    // Real 160x90 bytes are not an authorized square video message.
    let f = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(f.note_message(NOTE_ID, true, false, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("view-video-note", NOTE_ID as u64), cx);
    });
    await_video(cx, &mut visual, &app, "square metadata rejection", |v| {
        v.error().is_some()
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("decoded-video").is_none());
        assert!(w.try_find("video-play").is_none());
        w.click("video-stop", cx);
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !video::ready_to_open() {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(rx.try_recv().is_err());
}

#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn actual_progressed_note_canvas_paint_one_exact_view_proof_and_hidden_revocation(
    cx: &mut TestAppContext,
) {
    use gpui_kit::WindowVisibility;
    use std::time::{Duration, Instant};
    use telegram_core::{
        content_open::{Command as C, Event as E, Scope, Target},
        video::{self, Phase},
    };
    let f = Fixture::note();
    let (app, mut visual, rx) = active(cx);
    let scope = Scope {
        epoch: 25,
        chat_id: 11,
    };
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c, chat(22, false)]), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![f.note_message(NOTE_ID, true, false, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
            v.receive(Event::ContentOpen(E::Context { scope: Some(scope) }), w, cx);
        });
        w.activate_window();
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(720.)));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(("view-video-note", NOTE_ID as u64)).visible());
        w.click(("view-video-note", NOTE_ID as u64), cx);
    });
    await_video(cx, &mut visual, &app, "initial actual decoded note", |v| {
        v.ready()
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
        assert_eq!(w.find("video-back").disabled(), Some(true));
        let bounds = w.find("decoded-video").bounds().size;
        assert_eq!(bounds.width, gpui_kit::px(160.));
        assert_eq!(bounds.height, gpui_kit::px(160.));
        assert_eq!(
            app.read(cx).video_viewer.state().unwrap().phase,
            Phase::Paused
        );
        w.click("video-forward", cx);
    });
    await_video(cx, &mut visual, &app, "seek without Play", |v| {
        v.state()
            .is_some_and(|s| s.phase == Phase::Paused && s.position_us > 0)
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-back", cx);
    });
    await_video(cx, &mut visual, &app, "seek back", |v| {
        v.state()
            .is_some_and(|s| s.phase == Phase::Paused && s.position_us == 0)
    });
    assert!(
        rx.try_recv().is_err(),
        "real opening, painted preview and seek never mark viewed"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-play", cx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let proof = loop {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        visual.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.render_frame(cx);
        });
        cx.run_until_parked();
        match rx.try_recv() {
            Ok(Command::ContentOpen(C::Viewed(proof))) => break proof,
            Ok(_) => panic!("unexpected Telegram action from note"),
            Err(async_channel::TryRecvError::Empty) => {}
            Err(e) => panic!("note command channel closed: {e:?}"),
        }
        assert!(
            Instant::now() < deadline,
            "actual progressed note image did not produce a scoped painted proof"
        );
        std::thread::sleep(Duration::from_millis(4));
    };
    assert_eq!(proof.binding().scope(), scope);
    assert_eq!(
        proof.binding().target(),
        Target {
            chat_id: 11,
            message_id: NOTE_ID,
            file_id: 83
        }
    );
    visual.update(|_, cx| {
        let m = &app.read(cx).conversation.messages[0];
        assert!(proof.matches_local(m.local_media.as_ref().unwrap()));
        assert!(
            !m.media.as_ref().unwrap().video_note().unwrap().viewed(),
            "paint proof alone is not a native viewed update"
        );
    });
    // A real hidden window revokes the queued but unclaimed native proof.
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    assert!(!proof.binding().pending());
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::ContentOpen(E::Context { scope: None }), w, cx)
        });
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(f.note_message(NOTE_ID, true, true, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            app.read(cx).conversation.messages[0]
                .media
                .as_ref()
                .unwrap()
                .video_note()
                .unwrap()
                .viewed()
        );
        if app.read(cx).video_viewer.active() {
            w.click("video-stop", cx);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !video::ready_to_open() {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rx.try_recv().is_err(),
        "no duplicate note view or cumulative receipt"
    );
}

#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn animation_cannot_borrow_note_view_scope_or_transplanted_native_source(cx: &mut TestAppContext) {
    use crate::attachments::MediaTarget;
    use gpui_kit::WindowVisibility;
    use std::time::{Duration, Instant};
    use telegram_core::{
        content_open::{Event as E, Scope},
        video::{self, Phase},
    };
    let note = Fixture::note();
    let animation = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    let animation_id = 3 << 20;
    let copied_id = 2 << 20;
    // The same file, size, shape and cached local proof cannot migrate the
    // native note witness to a different row identity.
    let mut copied = note.note_message(NOTE_ID, true, false, true);
    copied.id = copied_id;
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c, chat(22, false)]), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![
                        note.note_message(NOTE_ID, true, false, true),
                        copied,
                        animation.animation_message(animation_id, true, true, "video/mp4", false),
                    ],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
            v.receive(
                Event::ContentOpen(E::Context {
                    scope: Some(Scope {
                        epoch: 29,
                        chat_id: 11,
                    }),
                }),
                w,
                cx,
            );
        });
        w.activate_window();
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(720.)));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(("view-video-note", copied_id as u64)).is_none());
        app.update(cx, |v, cx| {
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: copied_id,
                    file: 83,
                },
                w,
                cx,
            );
        });
        assert!(!app.read(cx).video_viewer.active());
        assert!(w.find(("view-animation", animation_id as u64)).visible());
        assert!(w.find(("view-video-note", NOTE_ID as u64)).visible());
        w.click(("view-animation", animation_id as u64), cx);
    });
    await_video(cx, &mut visual, &app, "animation first frame", |v| {
        v.ready()
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        let state = app.read(cx).video_viewer.state().unwrap();
        assert_eq!(
            (
                state.metadata.width,
                state.metadata.height,
                state.metadata.audio_frames
            ),
            (160, 90, None)
        );
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "animation native progress", |v| {
        v.state()
            .is_some_and(|s| s.phase == Phase::Playing && s.position_us > 0)
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.simulate_next_frame(cx);
    });
    cx.run_until_parked();
    assert!(
        rx.try_recv().is_err(),
        "a qualified note scope cannot open animation content"
    );
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).video_viewer.active()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !video::ready_to_open() {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.activate_window();
        w.render_frame(cx);
        w.click(("view-video-note", NOTE_ID as u64), cx);
    });
    await_video(
        cx,
        &mut visual,
        &app,
        "distinct square note first frame",
        |v| v.ready(),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        let state = app.read(cx).video_viewer.state().unwrap();
        assert_eq!(
            (state.phase, state.metadata.width, state.metadata.height),
            (Phase::Paused, 160, 160)
        );
        // A native restriction of the current exact note closes its own
        // paused view, independent of the previous animation session.
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(note.note_message(NOTE_ID, false, false, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !video::ready_to_open() {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rx.try_recv().is_err(),
        "transplanted scope, prior animation, and paused note produce no receipt or open"
    );
}

#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn rich_editor_owns_exact_chat_before_stale_note_or_animation_view_can_start(
    cx: &mut TestAppContext,
) {
    use crate::attachments::MediaTarget;
    use std::time::{Duration, Instant};
    use telegram_core::{
        TextEditGrant,
        content_open::{Event as E, Scope},
        video::{self, Phase},
    };
    let note = Fixture::note();
    let animation = Fixture::new();
    let animation_id = 3 << 20;
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("independent ordinary draft");
    visual.simulate_resize(size(px(1000.), px(850.)));
    visual.update(|w, cx| {
        w.activate_window();
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c, chat(22, false)]), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![
                        message(),
                        note.note_message(NOTE_ID, true, false, true),
                        animation.animation_message(animation_id, true, true, "video/mp4", false),
                    ],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
            v.receive(
                Event::ContentOpen(E::Context {
                    scope: Some(Scope {
                        epoch: 31,
                        chat_id: 11,
                    }),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("view-video-note", NOTE_ID as u64)).visible());
        assert!(w.find(("view-animation", animation_id as u64)).visible());
        w.click(("actions", 1u64), cx);
        app.update(cx, |v, cx| {
            v.receive(
                Event::MessageActions {
                    chat_id: 11,
                    message_id: 1,
                    can_reply: true,
                    can_edit: true,
                    can_forward: false,
                    can_react: false,
                    can_comments: false,
                    can_read_date: false,
                    delete_self: false,
                    delete_all: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("edit-action", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    let Ok(Command::RequestTextEdit {
        chat_id: 11,
        message_id: 1,
        generation,
    }) = rx.try_recv()
    else {
        panic!("exact native review request")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).edit_request_in(11));
        assert!(!w.has_active_dialog(cx));
        app.update(cx, |v, cx| {
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: NOTE_ID,
                    file: 83,
                },
                w,
                cx,
            );
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: animation_id,
                    file: 81,
                },
                w,
                cx,
            );
        });
        assert!(!app.read(cx).video_viewer.active());
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextEditReady {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    result: Ok(TextEditGrant {
                        token: 73,
                        text: "Original".into(),
                        spans: vec![],
                    }),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).edit_media_scope_busy(11));
        assert!(!app.read(cx).edit_media_scope_busy(22));
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "Original");
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "independent ordinary draft"
        );
        assert!(
            !w.has_active_dialog(cx),
            "inline editor, not ordinary modal blocking"
        );
        assert_eq!(
            w.find(("view-video-note", NOTE_ID as u64)).disabled(),
            Some(true)
        );
        assert_eq!(
            w.find(("view-animation", animation_id as u64)).disabled(),
            Some(true)
        );
        assert!(w.try_find(("save-attachment", NOTE_ID as u64)).is_none());
        // A stale content context and exact-file callbacks cannot replace the
        // reviewed editor. Do not disturb its ordinary draft or grant.
        app.update(cx, |v, cx| {
            v.receive(
                Event::ContentOpen(E::Context {
                    scope: Some(Scope {
                        epoch: 31,
                        chat_id: 11,
                    }),
                }),
                w,
                cx,
            );
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: NOTE_ID,
                    file: 83,
                },
                w,
                cx,
            );
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: animation_id,
                    file: 81,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
        assert!(app.read(cx).edit_media_scope_busy(11));
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "Original");
    });
    assert!(
        rx.try_recv().is_err(),
        "blocked media callbacks cannot cancel the edit or mark content viewed"
    );
    visual.update(|w, cx| {
        w.click("cancel-compose-intent", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).edit_media_scope_busy(11));
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "independent ordinary draft"
        );
        assert!(w.find(("view-video-note", NOTE_ID as u64)).visible());
        w.click(("view-video-note", NOTE_ID as u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::CancelTextEdit{chat_id:11,generation:g}) if g==generation)
    );
    await_video(
        cx,
        &mut visual,
        &app,
        "actual note after deliberate editor cancellation",
        |v| v.ready(),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).video_viewer.state().unwrap().phase,
            Phase::Paused
        );
        w.click("video-stop", cx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !video::ready_to_open() {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rx.try_recv().is_err(),
        "even explicit paused preview after edit emits no viewed or read"
    );
}
