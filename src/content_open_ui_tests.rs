//! Actual GPUI audio controls with literal ALSA null playback of the original
//! synthetic fixture; no physical speakers, server account or microphone.
use super::{Desktop, active, chat};
use crate::audio_player::fixtures::AudioFixture;
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, WindowVisibility, px, size, test::TestWindowExt as _,
};
use std::time::{Duration, Instant};
use telegram_core::{
    Command, Event,
    content_open::{Command as C, Event as E, Scope, Target},
};
const MID: i64 = 5 << 20;
fn setup(
    cx: &mut TestAppContext,
    fixture: &AudioFixture,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut row = chat(11, true);
            row.forum_available = Some(false);
            v.receive(Event::Chats(vec![row, chat(22, false)]), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(MID, true)],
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
                        epoch: 25,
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
        assert!(w.find(("audio-play", MID as u64)).visible());
        assert_eq!(
            w.find(("voice-listened", MID as u64)).label(),
            Some("Not listened")
        );
    });
    (app, visual, rx)
}
#[gpui_kit::test]
#[ignore = "Actual libopusfile and literal ALSA null sink through real GPUI controls"]
fn received_voice_ui_real_pcm_proof_and_exact_native_status(cx: &mut TestAppContext) {
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = setup(cx, &fixture);
    visual.update(|w, cx| {
        app.update(cx, |v, _| v.audio_player.use_test_null_audio());
        w.render_frame(cx);
        assert!(
            rx.try_recv().is_err(),
            "Render/downloaded voice does not mark content opened"
        );
        w.click(("audio-play", MID as u64), cx);
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    let proof = loop {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        match rx.try_recv() {
            Ok(Command::ContentOpen(C::Heard(proof))) => break proof,
            Ok(_) => panic!("Unexpected command from voice playback"),
            Err(async_channel::TryRecvError::Empty) => {}
            Err(e) => panic!("Command channel closed {e:?}"),
        }
        assert!(
            Instant::now() < deadline,
            "Actual ALSA null worker did not report consumed native PCM"
        );
        std::thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(
        proof.binding().scope(),
        Scope {
            epoch: 25,
            chat_id: 11
        }
    );
    assert_eq!(
        proof.binding().target(),
        Target {
            chat_id: 11,
            message_id: MID,
            file_id: 77
        }
    );
    let handle = visual.update(|w, cx| {
        // The real local progress and proof cannot mutate message status.
        assert_eq!(
            app.read(cx).conversation.messages[0]
                .media
                .as_ref()
                .unwrap()
                .voice_listened(),
            Some(false)
        );
        w.window_handle()
    });
    // The actual native visibility callback must revoke an already queued
    // yet physically unclaimed proof before another frame or native send.
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    assert!(!proof.binding().pending());
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::ContentOpen(E::Context { scope: None }), w, cx)
        });
        // Native projection fixture, not optimistic playback/open Ok.
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(fixture.message_with_status(MID, true, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            w.find(("voice-listened", MID as u64)).label(),
            Some("Listened")
        );
        app.update(cx, |v, cx| {
            v.control_local_audio(
                crate::attachments::MediaTarget {
                    chat: 11,
                    message: MID,
                    file: 77,
                },
                telegram_core::audio::PlaybackCommand::Stop,
                w,
                cx,
            )
        });
    });
    let stop_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        if visual.update(|_, cx| !app.read(cx).audio_player.has_session()) {
            break;
        }
        assert!(
            Instant::now() < stop_deadline,
            "Native playback worker did not close"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn received_voice_ui_fake_positions_are_not_native_content_open_proof(cx: &mut TestAppContext) {
    use async_channel::bounded;
    use telegram_core::audio::{
        Playback, PlaybackEvent as PE, PlaybackPhase as Phase, PlaybackSnapshot,
    };
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = setup(cx, &fixture);
    let (commands, _worker) = bounded(8);
    let (events, source) = bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, _| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: commands.clone(),
                    events: source.clone(),
                })
            })
        });
        w.render_frame(cx);
        w.click(("audio-play", MID as u64), cx);
    });
    // A plausible seek or fake position is not the sealed worker proof.
    for (phase, position) in [
        (Phase::Buffering, 0),
        (Phase::Paused, 24000),
        (Phase::Playing, 48000),
        (Phase::Ended, 48000),
    ] {
        events
            .try_send(PE::State(PlaybackSnapshot {
                phase,
                position_frames: position,
                total_frames: 48000,
            }))
            .unwrap();
        cx.run_until_parked();
        assert!(rx.try_recv().is_err());
    }
    visual.update(|w, cx| {
        assert_eq!(
            app.read(cx).conversation.messages[0]
                .media
                .as_ref()
                .unwrap()
                .voice_listened(),
            Some(false)
        );
        app.update(cx, |v, cx| v.dismiss_audio(cx));
        w.render_frame(cx);
    });
}

#[gpui_kit::test]
fn received_voice_ui_expired_projection_revokes_active_playback_without_content_open(
    cx: &mut TestAppContext,
) {
    use async_channel::bounded;
    use telegram_core::audio::{
        Playback, PlaybackCommand, PlaybackEvent as PE, PlaybackPhase as Phase, PlaybackSnapshot,
    };
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = setup(cx, &fixture);
    let (commands, worker) = bounded(8);
    let (events, source) = bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, _| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: commands.clone(),
                    events: source.clone(),
                })
            })
        });
        w.render_frame(cx);
        w.click(("audio-play", MID as u64), cx);
    });
    events
        .try_send(PE::State(PlaybackSnapshot {
            phase: Phase::Playing,
            position_frames: 2000,
            total_frames: 48000,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(app.read(cx).audio_player.has_session());
        // Fixture of the actual actor restricted-row projection. No raw
        // expiring bytes, cached proof, or listened status in this message.
        let mut expired = fixture.message(MID, true);
        expired.media = None;
        expired.local_media = None;
        expired.text = "Expired media unavailable".into();
        app.update(cx, |v, cx| v.receive(Event::Message(expired), w, cx));
        w.render_frame(cx);
        assert!(!app.read(cx).audio_player.has_session());
        assert!(w.try_find(("audio-play", MID as u64)).is_none());
        assert!(w.try_find(("voice-listened", MID as u64)).is_none());
    });
    assert!(matches!(worker.try_recv(), Ok(PlaybackCommand::Stop)));
    let _ = events.try_send(PE::State(PlaybackSnapshot {
        phase: Phase::Ended,
        position_frames: 48000,
        total_frames: 48000,
    }));
    events.close();
    cx.run_until_parked();
    assert!(
        rx.try_recv().is_err(),
        "No content-open from a late synthetic position or restricted row"
    );
}
