use super::{active, chat};
use gpui_kit::{
    EntityInputHandler as _, Focusable as _, TestAppContext, px, size, test::TestWindowExt as _,
};
use std::time::Duration;
use telegram_core::{
    Command, Event,
    settings::SettingsCommand as S,
    typing::{Activity, Command as C, Event as E, NORMAL_GENERATION, Sender},
};

#[gpui_kit::test]
fn normal_typing_real_input_idle_cancel_and_scope(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            let mut other = chat(22, true);
            other.forum_available = Some(false);
            v.receive(Event::Chats(vec![c, other]), w, cx);
            v.receive(
                Event::Typing(E::Connection {
                    generation: 1,
                    connected: true,
                }),
                w,
                cx,
            );
            v.receive(Event::Connection("Connected".into()), w, cx);
        });
        w.activate_window();
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(1100.)));
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(w.is_window_active());
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
        w.render_frame(cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "opening or focusing a chat never itself types"
    );
    visual.simulate_input("Private draft");
    let Ok(Command::Typing(C::Pulse {
        generation,
        chat_id: 11,
        lease: initial,
        permit: initial_permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("first deliberate ordinary edit must produce normal typing without settings");
    };
    assert_eq!(generation, NORMAL_GENERATION);
    assert!(initial_permit.is_allowed());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
        w.render_frame(cx);
    });
    assert!(!initial_permit.is_allowed());
    assert!(
        matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease,..})) if lease==initial)
    );
    let Ok(Command::Settings(S::Browse {
        generation: settings,
    })) = rx.try_recv()
    else {
        panic!("settings")
    };
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::Privacy{generation,..})) if generation==settings)
    );
    visual.update(|w, cx| {
        assert!(w.find("typing-status-info").visible());
        assert!(w.try_find("typing-sharing-toggle").is_none());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(S::Dismiss{generation:g})) if g==settings));
    assert!(rx.try_recv().is_err(), "restoring draft is not typing");
    visual.update(|w, cx| app.update(cx, |v, cx| v.sync_composer(11, w, cx)));
    assert!(
        rx.try_recv().is_err(),
        "programmatic text restoration isn't typing"
    );
    visual.simulate_input("x");
    let Ok(Command::Typing(C::Pulse {
        generation: g,
        chat_id: 11,
        lease,
        connection,
        permit,
    })) = rx.try_recv()
    else {
        panic!("actual edit must create pulse")
    };
    assert_eq!(g, generation);
    assert_eq!(connection, 1);
    assert!(permit.is_allowed());
    visual.simulate_input("y");
    assert!(rx.try_recv().is_err(), "rate-limited");
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert!(
        matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{generation:g,chat_id:11,lease:l})) if l==lease && g==generation)
    );
    assert!(rx.try_recv().is_err(), "idle never renews");
    assert!(!permit.is_allowed());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
                assert!(s.is_composing());
            })
        });
        w.render_frame(cx);
    });
    assert!(rx.try_recv().is_err(), "marked text does not send status");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "native IME commit is not permission to emit typing or send"
    );
    visual.simulate_input("z");
    let Ok(Command::Typing(C::Pulse {
        chat_id: 11,
        lease: second,
        permit: second_permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("new burst")
    };
    assert_ne!(second, lease);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease:l,..})) if l==second)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(!second_permit.is_allowed());
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert!(rx.try_recv().is_err(), "old timer cannot act on new chat");
    visual.update(|_, cx| {
        assert!(
            app.read(cx)
                .conversation
                .draft(11)
                .contains("Private draft")
        )
    });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Privacy { .. }))
    ));
    visual.update(|w, cx| {
        assert!(w.find("typing-status-info").visible());
        assert!(w.try_find("typing-sharing-toggle").is_none());
        w.click("back-settings", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { .. }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "return to editor does not emit activity"
    );
    visual.simulate_input("new draft in new chat");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Typing(C::Pulse { chat_id: 22, .. }))
    ));
}

#[gpui_kit::test]
fn typing_indicator_reflects_native_activity_and_exact_cancel(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c]), w, cx);
            v.receive(
                Event::Typing(E::Connection {
                    generation: 1,
                    connected: true,
                }),
                w,
                cx,
            );
            v.receive(Event::Connection("Connected".into()), w, cx);
            v.receive(
                Event::Typing(E::Activity {
                    chat_id: 11,
                    sender: Sender::User(44),
                    name: Some("Fixture sender".into()),
                    activity: Some(Activity::Typing),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("chat-typing-status").visible());
        assert_eq!(
            app.read(cx).typing.label(11).as_deref(),
            Some("Fixture sender is typing…")
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::Typing(E::Activity {
                    chat_id: 22,
                    sender: Sender::User(44),
                    name: Some("Foreign".into()),
                    activity: None,
                }),
                w,
                cx,
            );
        });
        assert!(app.read(cx).typing.label(11).is_some());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Typing(E::Activity {
                    chat_id: 11,
                    sender: Sender::User(44),
                    name: None,
                    activity: None,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("chat-typing-status").is_none());
    });
    assert!(rx.try_recv().is_err());
}

pub(super) fn normal_typing_fixture(
    cx: &mut TestAppContext,
) -> (
    gpui_kit::Entity<super::Desktop>,
    gpui_kit::VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c]), w, cx);
            v.receive(
                Event::Typing(E::Connection {
                    generation: 1,
                    connected: true,
                }),
                w,
                cx,
            );
            v.receive(Event::Connection("Connected".into()), w, cx);
        });
        w.activate_window();
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(1100.)));
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
        w.render_frame(cx);
        assert!(w.is_window_active());
    });
    assert!(rx.try_recv().is_err());
    (app, visual, rx)
}

#[gpui_kit::test]
fn comments_scope_revokes_queued_typing_and_preserves_ordinary_draft(cx: &mut TestAppContext) {
    use telegram_core::thread::{ThreadCommand, ThreadSource};
    let (app, mut visual, rx) = normal_typing_fixture(cx);
    visual.simulate_input("Retained ordinary");
    let Ok(Command::Typing(C::Pulse { lease, permit, .. })) = rx.try_recv() else {
        panic!("actual committed edit")
    };
    assert!(permit.is_allowed());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(super::channel_post_fixture(11, 1, Some(0))),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
    });
    assert!(
        !permit.is_allowed(),
        "revocation crosses the mailbox immediately"
    );
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease:l,..}))if l==lease));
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
        assert!(w.try_find("send-message").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Typing(E::Activity {
                    chat_id: 11,
                    sender: Sender::User(22),
                    name: Some("Fixture".into()),
                    activity: Some(Activity::Typing),
                }),
                w,
                cx,
            )
        });
        assert!(app.read(cx).typing.label(11).is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Thread(ThreadCommand::Open {
            source: ThreadSource {
                chat_id: 11,
                message_id: 1
            },
            ..
        }))
    ));
    visual.simulate_input("hidden");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        assert_eq!(app.read(cx).conversation.draft(11), "Retained ordinary");
        w.render_frame(cx);
        w.click("thread-back-channel", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Thread(ThreadCommand::Close {
            source: ThreadSource {
                chat_id: 11,
                message_id: 1
            },
            ..
        }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "scope restoration never emits typing"
    );
}
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn export_picker_and_audio_activity_revoke_lease_even_before_worker_stop(cx: &mut TestAppContext) {
    use crate::{
        attachments::MediaTarget, audio_player::fixtures::AudioFixture,
        photo_viewer::fixtures::Fixture,
    };
    use telegram_core::audio::{Playback, PlaybackCommand};
    let photo = Fixture::new();
    let audio = AudioFixture::new();
    let (app, mut visual, rx) = normal_typing_fixture(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![photo.message(101, true, false), audio.message(2, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Unsent fixture");
    let Ok(Command::Typing(C::Pulse { lease, permit, .. })) = rx.try_recv() else {
        panic!("pulse")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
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
    assert!(cx.did_prompt_for_new_path());
    assert!(!permit.is_allowed());
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{lease:l,..}))if l==lease));
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert!(rx.try_recv().is_err(), "picker cancel never resumes typing");
    visual.update(|w, cx| app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx))));
    visual.simulate_input(" more");
    let Ok(Command::Typing(C::Pulse {
        lease: second,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("new deliberate edit")
    };
    assert_ne!(lease, second);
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
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    assert!(!permit.is_allowed());
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{lease:l,..}))if l==second));
    visual.simulate_input(" local input only");
    assert!(
        rx.try_recv().is_err(),
        "active audio scope prevents typing even with ordinary editor focused"
    );
    visual.update(|_, cx| app.update(cx, |v, cx| v.dismiss_audio(cx)));
    assert_eq!(audio_rx.try_recv().unwrap(), PlaybackCommand::Stop);
}
#[cfg(feature = "native-video")]
#[gpui_kit::test]
fn real_video_modal_revokes_typing_permit_without_hidden_resume(cx: &mut TestAppContext) {
    use crate::{attachments::MediaTarget, video_viewer::fixtures::Fixture};
    let video = Fixture::new();
    let (app, mut visual, rx) = normal_typing_fixture(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![video.message(3, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Draft with preview");
    let Ok(Command::Typing(C::Pulse { lease, permit, .. })) = rx.try_recv() else {
        panic!("pulse")
    };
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
        });
        w.render_frame(cx);
    });
    assert!(!permit.is_allowed());
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{lease:l,..}))if l==lease));
    visual.update(|w, cx| app.update(cx, |v, cx| v.dismiss_video(w, cx)));
    cx.run_until_parked();
    assert!(
        rx.try_recv().is_err(),
        "closing preview never resumes old typing"
    );
}
#[gpui_kit::test]
fn reconnect_only_allows_a_deliberate_edit_with_new_native_epoch(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = normal_typing_fixture(cx);
    visual.simulate_input("Retained");
    let Ok(Command::Typing(C::Pulse {
        lease,
        connection: 1,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("initial native epoch")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Typing(E::Connection {
                    generation: 2,
                    connected: false,
                }),
                w,
                cx,
            );
            v.receive(Event::Connection("Waiting for network".into()), w, cx);
            v.receive(
                Event::Typing(E::Connection {
                    generation: 3,
                    connected: true,
                }),
                w,
                cx,
            );
            v.receive(Event::Connection("Connected".into()), w, cx);
        })
    });
    assert!(!permit.is_allowed());
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{lease:l,..}))if l==lease));
    assert!(
        rx.try_recv().is_err(),
        "reconnect never replays current text"
    );
    visual.simulate_input(" new");
    let Ok(Command::Typing(C::Pulse {
        lease: next,
        connection: 3,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("new epoch deliberate input")
    };
    assert_ne!(next, lease);
    assert!(permit.is_allowed());
}

#[gpui_kit::test]
fn quiz_and_stop_reviews_revoke_typing_permit_and_pending_work_never_resumes_it(
    cx: &mut TestAppContext,
) {
    use telegram_core::{PollCreationOutcome as CreateOutcome, PollStopOutcome as StopOutcome};
    let (app, mut visual, rx) = normal_typing_fixture(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = super::poll_creation_chat(true, Some(true));
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c]), w, cx);
            v.receive(Event::Message(super::stop_poll_fixture(901)), w, cx);
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Ordinary private draft");
    let Ok(Command::Typing(C::Pulse {
        lease: first,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("explicit typing lease");
    };
    assert!(permit.is_allowed());
    visual.update(|w, cx| {
        super::open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(super::poll_creation_ready(1, 88, 2, false), w, cx)
        });
        w.render_frame(cx);
        w.click("poll-type-quiz", cx);
        w.render_frame(cx);
        app.read(cx)
            .poll_creation_input(0)
            .unwrap()
            .update(cx, |s, cx| s.focus(w, cx));
    });
    assert!(
        !permit.is_allowed(),
        "review immediately revokes queued typing permit"
    );
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease:l,..}))if l==first));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.simulate_input("Quiz question");
    assert!(
        rx.try_recv().is_err(),
        "quiz-specific text is never a typing pulse"
    );
    visual.update(|w, cx| {
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Ordinary private draft"
        );
        for (id, text) in [(1, "One"), (2, "Two")] {
            app.read(cx)
                .poll_creation_input(id)
                .unwrap()
                .update(cx, |s, cx| s.set_value(text, w, cx));
        }
        w.render_frame(cx);
        w.click(("quiz-correct", 1u64), cx);
        w.render_frame(cx);
        w.click("poll-create-submit", cx);
        w.render_frame(cx);
        w.click("poll-create-cancel", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::CreatePoll{chat_id:11,generation:1,token:88,draft})if draft.quiz.is_some())
    );
    assert!(
        rx.try_recv().is_err(),
        "closing a submitted quiz does not restart typing or cancel send"
    );
    visual.simulate_input(" while quiz pending");
    assert!(
        rx.try_recv().is_err(),
        "no pulse while exact poll creation owner pending"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 88,
                    outcome: CreateOutcome::Rejected("Fixture: not sent".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Ordinary private draft while quiz pending"
        );
    });
    assert!(
        rx.try_recv().is_err(),
        "terminal result never resumes typing"
    );
    visual.simulate_input(" then edit");
    let Ok(Command::Typing(C::Pulse {
        lease: second,
        permit: second_permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("fresh deliberate edit after release");
    };
    assert_ne!(first, second);
    visual.update(|w, cx| {
        w.render_frame(cx);
        super::open_stop_review(&app, w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(super::stop_ready_event(901, 1, Ok(99)), w, cx);
            v.receive(
                Event::Typing(E::Activity {
                    chat_id: 11,
                    sender: Sender::User(22),
                    name: Some("Hidden participant".into()),
                    activity: Some(Activity::Typing),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).typing.label(11).is_none());
    });
    assert!(!second_permit.is_allowed());
    assert!(
        matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease:l,..}))if l==second)
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollStop {
            chat_id: 11,
            message_id: 1,
            revision: 901,
            generation: 1,
            ..
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("confirm-stop-poll", cx);
        w.render_frame(cx);
        w.click("cancel-stop-poll", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmPollStop {
            chat_id: 11,
            message_id: 1,
            revision: 901,
            generation: 1,
            token: 99,
            ..
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.simulate_input(" while stop pending");
    assert!(
        rx.try_recv().is_err(),
        "submitted stop keeps same-chat typing blocked"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 901,
                    generation: 1,
                    token: 99,
                    outcome: StopOutcome::Rejected("Fixture: not closed".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Ordinary private draft while quiz pending then edit while stop pending"
        );
    });
    assert!(
        rx.try_recv().is_err(),
        "no stale typing replay on stop result"
    );
    visual.simulate_input(" fresh");
    let Ok(Command::Typing(C::Pulse {
        lease: third,
        permit: third_permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("only deliberate edit after exact stop release renews typing");
    };
    assert_ne!(third, second);
    assert!(third_permit.is_allowed());
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn delivery_reviews_and_native_list_revoke_typing_and_keep_newer_draft(cx: &mut TestAppContext) {
    use telegram_core::{ScheduledList, TextDeliveryMode as M, TextDeliveryOutcome as O};
    let (app, mut visual, rx) = normal_typing_fixture(cx);
    let now = jiff::Timestamp::now().as_second();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = super::delivery_chat(11, true, Some(true));
            c.forum_available = Some(false);
            v.receive(Event::Chats(vec![c]), w, cx);
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Private reviewed text");
    let Ok(Command::Typing(C::Pulse {
        lease: first,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("expected deliberate typing pulse");
    };
    assert!(permit.is_allowed());
    visual.update(|w, cx| {
        super::open_delivery_option(w, cx, 0);
        app.update(cx, |v, cx| {
            v.receive(super::delivery_ready(11, 1, 88, now), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("delivery-confirm").visible());
    });
    assert!(
        !permit.is_allowed(),
        "silent review revokes queued typing permit"
    );
    assert!(matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease:l,..}))if l==first));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        w.click("delivery-confirm", cx);
        w.render_frame(cx);
        w.click("delivery-cancel", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SendTextWithOptions{chat_id:11,generation:1,token:88,text,mode:M::Silent,..})if text=="Private reviewed text")
    );
    assert!(
        rx.try_recv().is_err(),
        "closing submitted review cannot resume or cancel"
    );
    visual.simulate_input(" newer draft");
    assert!(
        rx.try_recv().is_err(),
        "same-chat pending delivery cannot pulse"
    );
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        super::open_delivery_option(w, cx, 3);
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 88,
                    outcome: O::Sent,
                },
                w,
                cx,
            );
            v.receive(
                Event::Typing(E::Activity {
                    chat_id: 11,
                    sender: Sender::User(22),
                    name: Some("Hidden participant".into()),
                    activity: Some(Activity::Typing),
                }),
                w,
                cx,
            );
            v.receive(
                Event::ScheduledMessages {
                    chat_id: 11,
                    generation: 2,
                    result: Ok(ScheduledList {
                        messages: vec![],
                        truncated: false,
                    }),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("scheduled-list-empty").visible());
        assert!(app.read(cx).typing.label(11).is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Private reviewed text newer draft"
        );
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "native list and acknowledgement never replay typing"
    );
    visual.simulate_input(" fresh edit");
    let Ok(Command::Typing(C::Pulse {
        lease: second,
        permit: second_permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("new edit after exact terminal and list close");
    };
    assert_ne!(first, second);
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        super::open_delivery_option(w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(super::delivery_ready(11, 3, 99, now), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("schedule-time-picker").visible());
        assert!(w.find("schedule-utc-review").visible());
        w.click("delivery-cancel", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Private reviewed text newer draft fresh edit"
        );
    });
    assert!(
        !second_permit.is_allowed(),
        "native date selector review revokes exact new lease"
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::Typing(C::Stop{chat_id:11,lease:l,..}))if l==second)
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 3
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelTextDelivery {
            chat_id: 11,
            generation: 3
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "prewire date review cancels without send or typing replay"
    );
}
