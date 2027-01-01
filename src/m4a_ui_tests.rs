//! Device-independent GPUI interactions; decoder qualification is separate.
use super::*;
use crate::audio_player::fixtures::M4aFixture;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use telegram_core::audio::{
    Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
};

#[gpui_kit::test]
fn m4a_explicit_local_controls_never_download_or_mark_listened(cx: &mut TestAppContext) {
    let fixture = M4aFixture::new();
    let id = 1i64 << 20;
    let (app, mut visual, rx) = active(cx);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let (tx, commands) = async_channel::bounded(8);
    let (events, evrx) = async_channel::bounded(8);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.audio_player.set_test_provider(move |local, file| {
                assert_eq!(file, 78);
                assert_eq!(
                    local
                        .read_verified(file, telegram_core::audio::M4A_MAX_BYTES)
                        .unwrap(),
                    M4aFixture::BYTES
                );
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(Playback {
                    commands: tx.clone(),
                    events: evrx.clone(),
                })
            });
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(id, "audio/mp4", true, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("audio-play", id as u64)).visible());
        assert_eq!(w.find(("audio-play", id as u64)).label(), Some("Play M4A"));
        assert!(w.try_find(("voice-listened", id as u64)).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        w.click(("audio-play", id as u64), cx);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(rx.try_recv().is_err());
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 12000,
            total_frames: 48000,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(app.read(cx).audio_player.phase(), Some(P::Playing));
        assert_eq!(
            w.find(("audio-progress", id as u64)).numeric_value(),
            Some(25.)
        );
        w.click(("audio-play", id as u64), cx);
    });
    assert_eq!(commands.try_recv().unwrap(), A::Pause);
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Paused,
            position_frames: 12000,
            total_frames: 48000,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("audio-forward", id as u64), cx);
        assert_eq!(app.read(cx).audio_player.phase(), Some(P::Paused));
    });
    assert_eq!(commands.try_recv().unwrap(), A::Seek(48000));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("audio-stop", id as u64), cx);
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    events.try_send(E::Closed).unwrap();
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).audio_player.has_session()));
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn m4a_missing_complete_or_current_format_proof_cannot_play_or_keep_owner(cx: &mut TestAppContext) {
    let fixture = M4aFixture::new();
    let id = 1i64 << 20;
    let (app, mut visual, rx) = active(cx);
    let (tx, commands) = async_channel::bounded(8);
    let (_events, events) = async_channel::bounded(8);
    visual.update(|w, cx| {
        app.update(cx, |ui, _cx| {
            ui.audio_player.set_test_provider(move |_, file| {
                assert_eq!(file, 78);
                Ok(Playback {
                    commands: tx.clone(),
                    events: events.clone(),
                })
            })
        });
        for (mime, saving, complete) in [
            ("audio/mpeg", true, true),
            ("audio/mp4", false, true),
            ("audio/mp4", true, false),
        ] {
            app.update(cx, |ui, cx| {
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![fixture.message(id, mime, saving, complete)],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.try_find(("audio-play", id as u64)).is_none());
        }
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(id, "audio/x-m4a", true, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("audio-play", id as u64), cx);
        assert!(app.read(cx).audio_player.has_session());
        // Same logical message/file with stale format metadata must terminate the old playback.
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(id, "audio/mpeg", true, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).audio_player.has_session());
        assert!(w.try_find(("audio-play", id as u64)).is_none());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert!(rx.try_recv().is_err());
}
