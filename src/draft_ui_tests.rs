//! Actual GPUI widgets with a synthetic private-draft command transport.
use super::{active, chat, enter_writable_forum};
use crate::private_drafts::chat_key;
use gpui_kit::{EntityInputHandler as _, Focusable as _, TestAppContext, test::TestWindowExt as _};
use telegram_core::{
    AuthStage, Command, Event, TextKind, TextSpan,
    drafts::{DraftCommand as C, DraftEvent as E, DraftSnapshot, DraftText},
    forum::{ConversationKey as K, ForumCommand as F, ForumEvent as FE, TopicSendOutcome},
    settings::SettingsCommand as S,
};

fn status(generation: u64, enabled: bool, values: Vec<(K, DraftText)>) -> Event {
    Event::PrivateDrafts(E::Status {
        generation,
        result: Ok(DraftSnapshot { enabled, values }),
    })
}
fn written(generation: u64, key: K, revision: u64) -> Event {
    Event::PrivateDrafts(E::Written {
        generation,
        key,
        revision,
        result: Ok(()),
    })
}
fn settle_capture(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
}
fn receive_write(
    rx: &async_channel::Receiver<Command>,
    generation: u64,
    expected: K,
    text: &str,
) -> (u64, Vec<TextSpan>) {
    let Ok(Command::PrivateDrafts(C::Write {
        generation: g,
        key,
        revision,
        draft: Some(draft),
    })) = rx.try_recv()
    else {
        panic!("expected scoped device write")
    };
    assert_eq!((g, key), (generation, expected));
    assert!(revision > 0);
    assert_eq!(draft.text, text);
    (revision, draft.spans)
}
#[gpui_kit::test]
fn opt_in_settings_future_edits_restore_and_disable_without_hidden_changes(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(status(0, false, vec![]), w, cx)));
    visual.simulate_input("Old memory text");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-drafts-tab", cx);
        w.render_frame(cx);
        assert!(w.find("enable-private-drafts").visible());
        w.click("enable-private-drafts", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::PrivateDrafts(C::Configure {
            generation: 1,
            enabled: true
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(status(1, true, vec![]), w, cx));
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { .. }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "enabling and focus restoration alone do not retain old memory"
    );
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("New committed fixture");
    settle_capture(cx);
    let (revision, spans) = receive_write(&rx, 1, chat_key(11), "New committed fixture");
    assert!(spans.is_empty());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(1, chat_key(11), revision), w, cx);
            v.show_settings(w, cx);
        });
        w.render_frame(cx);
        w.click("settings-drafts-tab", cx);
        w.render_frame(cx);
        w.click("disable-private-drafts", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-disable-drafts").visible());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "reviewing does not delete saved drafts"
    );
    visual.update(|w, cx| w.click("cancel-disable-drafts", cx));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("disable-private-drafts", cx);
        w.render_frame(cx);
        w.click("confirm-disable-drafts", cx)
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::PrivateDrafts(C::Configure {
            generation: 2,
            enabled: false
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(status(2, false, vec![]), w, cx));
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "New committed fixture"
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { .. }))
    ));
    visual.simulate_input(" local only");
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn persistence_ignores_programmatic_restore_and_preedit_then_retains_committed_unicode_and_format(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(status(0, true, vec![]), w, cx);
            v.composer.update(cx, |s, cx| s.set_value("seed", w, cx));
        })
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("word");
    settle_capture(cx);
    let (r1, _) = receive_write(&rx, 0, chat_key(11), "word");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(0, chat_key(11), r1), w, cx);
            v.composer.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx)
            });
        })
    });
    assert!(rx.try_recv().is_err(), "uncommitted preedit never persists");
    visual.simulate_keystrokes("enter");
    settle_capture(cx);
    let (r2, _) = receive_write(&rx, 0, chat_key(11), "wordあ");
    assert!(r2 > r1);
    assert!(
        rx.try_recv().is_err(),
        "IME acceptance never sends a message"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(0, chat_key(11), r2), w, cx);
            v.composer
                .update(cx, |s, cx| s.set_selected_range(0..4, cx))
        });
        w.render_frame(cx);
        w.click("format-selection", cx);
        w.render_frame(cx);
        w.click(("draft-style", TextKind::Spoiler as usize), cx);
    });
    settle_capture(cx);
    let (r3, spans) = receive_write(&rx, 0, chat_key(11), "wordあ");
    assert!(r3 > r2);
    assert_eq!(
        spans,
        vec![TextSpan {
            range: 0..4,
            kind: TextKind::Spoiler
        }]
    );
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(written(0, chat_key(11), r3), w, cx)));
    visual.simulate_keystrokes("enter");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SendFormattedText { chat_id: 11, .. })
    ));
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(Event::Sent { chat_id: 11 }, w, cx)));
    assert!(
        matches!(rx.try_recv(),Ok(Command::PrivateDrafts(C::Write{generation:0,key,revision,draft:None})) if key==chat_key(11)&&revision>r3)
    );
}
#[gpui_kit::test]
fn late_snapshot_never_overwrites_live_text_and_scope_restore_preserves_format(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Current unsaved");
    let saved = DraftText {
        text: "Old fixture".into(),
        spans: vec![],
    };
    let restored = DraftText {
        text: "αβ old".into(),
        spans: vec![TextSpan {
            range: 0..2,
            kind: TextKind::Italic,
        }],
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                status(
                    0,
                    true,
                    vec![(chat_key(11), saved), (chat_key(22), restored.clone())],
                ),
                w,
                cx,
            );
            assert_eq!(v.composer.read(cx).value().as_ref(), "Current unsaved");
        });
        w.render_frame(cx);
        assert!(w.find("restore-private-draft").visible());
        assert_eq!(w.find("restore-private-draft").disabled(), Some(true));
    });
    visual.simulate_input(" more");
    assert!(
        rx.try_recv().is_err(),
        "unresolved saved snapshot is not overwritten"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Chats(vec![chat(11, true), chat(22, true)]), w, cx);
            v.open_chat(22, w, cx);
            assert_eq!(v.composer.read(cx).value().as_ref(), restored.text);
            assert_eq!(v.rich.spans(22, &restored.text).unwrap(), restored.spans);
            v.open_chat(11, w, cx);
            assert_eq!(v.composer.read(cx).value().as_ref(), "Current unsaved more");
        });
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(rx.try_recv().is_err(), "scope restoration emits no write");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("discard-private-draft", cx);
        w.render_frame(cx);
        w.click("confirm-discard-draft", cx)
    });
    let Ok(Command::PrivateDrafts(C::Write {
        generation: 0,
        key,
        revision,
        draft: None,
    })) = rx.try_recv()
    else {
        panic!("expected explicit discard")
    };
    assert_eq!(key, chat_key(11));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PrivateDrafts(E::Written {
                    generation: 0,
                    key,
                    revision,
                    result: Err("fixture failure".into()),
                }),
                w,
                cx,
            )
        })
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("restore-private-draft").visible())
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn topic_write_and_exact_delivery_leave_ordinary_draft_untouched(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = enter_writable_forum(cx);
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(status(0, true, vec![]), w, cx);
            v.receive(
                Event::Forum(FE::WriteAccess {
                    key,
                    generation: 2,
                    allowed: true,
                }),
                w,
                cx,
            );
            v.forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
    });
    visual.simulate_input("For this topic");
    settle_capture(cx);
    let (r, spans) = receive_write(&rx, 0, key, "For this topic");
    assert!(spans.is_empty());
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(written(0, key, r), w, cx)));
    visual.simulate_keystrokes("enter");
    let Ok(Command::Forum(F::SendText {
        key: k,
        generation: 2,
        operation,
        draft_revision,
        text,
    })) = rx.try_recv()
    else {
        panic!("expected exact topic send")
    };
    assert_eq!((k, text.as_str()), (key, "For this topic"));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(FE::SendResult {
                    key,
                    operation,
                    draft_revision,
                    outcome: TopicSendOutcome::Delivered { message_id: 77 },
                }),
                w,
                cx,
            )
        })
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::PrivateDrafts(C::Write{generation:0,key:k,revision,draft:None}))if k==key&&revision>r)
    );
    visual.update(|_, cx| assert_eq!(app.read(cx).conversation.draft(11), "Ordinary chat draft"));
}
#[gpui_kit::test]
fn same_text_aba_and_stale_written_event_cannot_clear_newer_retention(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(status(0, true, vec![]), w, cx)));
    visual.simulate_input("Same");
    settle_capture(cx);
    let (r, _) = receive_write(&rx, 0, chat_key(11), "Same");
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(written(0, chat_key(11), r), w, cx)));
    visual.simulate_keystrokes("enter");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SendText { chat_id: 11, .. })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // Deliberate model-level ABA while native send is pending; ordinary
            // editor is readonly. An old delivery may not clear restored content.
            v.conversation.record_edit(11, "Different".into());
            v.conversation.record_edit(11, "Same".into());
            v.receive(Event::Sent { chat_id: 11 }, w, cx);
            assert_eq!(v.conversation.draft(11), "Same");
        })
    });
    assert!(
        rx.try_recv().is_err(),
        "old send does not remove the current local copy"
    );
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(Event::Auth(AuthStage::Closed), w, cx)));
}

#[gpui_kit::test]
fn rapid_committed_edits_flush_before_send_and_normal_shutdown(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(status(0, true, vec![]), w, cx)));
    visual.simulate_input("Rapid input");
    assert!(
        rx.try_recv().is_err(),
        "coalescing keeps raw key events out of durable-write mailbox"
    );
    visual.simulate_keystrokes("enter");
    let (revision, _) = receive_write(&rx, 0, chat_key(11), "Rapid input");
    assert!(matches!(rx.try_recv(),Ok(Command::SendText{chat_id:11,text})if text=="Rapid input"));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(0, chat_key(11), revision), w, cx);
            v.receive(
                Event::SendFailed {
                    chat_id: 11,
                    reason: "fixture offline".into(),
                },
                w,
                cx,
            );
        })
    });
    visual.update(|w, cx| w.render_frame(cx));
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Keep on normal close");
    visual.update(|_, cx| {
        app.update(cx, |v, cx| {
            assert!(v.command(Command::Shutdown, cx));
        })
    });
    let (new_revision, _) = receive_write(&rx, 0, chat_key(11), "Keep on normal close");
    assert!(new_revision > revision);
    assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
    settle_capture(cx);
    assert!(
        rx.try_recv().is_err(),
        "cancelled timer cannot resubmit older content"
    );
}
#[gpui_kit::test]
fn coalesced_drafts_keep_the_scope_of_committed_input_across_chat_switch(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(status(0, true, vec![]), w, cx);
            v.receive(Event::Chats(vec![chat(11, true), chat(22, true)]), w, cx);
        })
    });
    visual.simulate_input("First conversation");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        w.render_frame(cx)
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    visual.simulate_input("Second conversation");
    settle_capture(cx);
    let mut keys = std::collections::HashMap::new();
    for _ in 0..2 {
        let Ok(Command::PrivateDrafts(C::Write {
            generation: 0,
            key,
            draft: Some(draft),
            ..
        })) = rx.try_recv()
        else {
            panic!("expected exact committed scope")
        };
        keys.insert(key, draft.text);
    }
    assert_eq!(keys[&chat_key(11)], "First conversation");
    assert_eq!(keys[&chat_key(22)], "Second conversation");
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn local_draft_write_keeps_typing_lease_but_hidden_poll_and_comments_cannot_edit_it(
    cx: &mut TestAppContext,
) {
    use telegram_core::{thread::ThreadCommand, typing::Command as T};
    let (app, mut visual, rx) = super::typing_ui_tests::normal_typing_fixture(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(status(0, true, vec![]), w, cx);
            v.receive(Event::Message(super::stop_poll_fixture(901)), w, cx);
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Retained ordinary");
    let Ok(Command::Typing(T::Pulse { lease, permit, .. })) = rx.try_recv() else {
        panic!("real visible edit starts a typing lease")
    };
    settle_capture(cx);
    let (revision, _) = receive_write(&rx, 0, chat_key(11), "Retained ordinary");
    assert!(permit.is_allowed(), "local storage must not revoke typing");
    assert!(
        rx.try_recv().is_err(),
        "local storage cannot send or restart typing"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(0, chat_key(11), revision), w, cx)
        });
        super::open_stop_review(&app, w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(super::stop_ready_event(901, 1, Ok(99)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("confirm-stop-poll").visible());
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| {
                s.replace_text_in_range(Some(0..17), "Hidden poll text", w, cx)
            });
            v.capture_ordinary_draft(11, cx);
        });
        assert_eq!(app.read(cx).conversation.draft(11), "Retained ordinary");
    });
    assert!(!permit.is_allowed());
    assert!(
        matches!(rx.try_recv(), Ok(Command::Typing(T::Stop{chat_id:11,lease:l,..}))if l==lease)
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
            ..
        })
    ));
    settle_capture(cx);
    assert!(
        rx.try_recv().is_err(),
        "hidden poll editor callback cannot retain or send anything"
    );
    visual.update(|w, cx| {
        // GPUI dispatches InputEditsEvent after the originating view update.
        // Verify the actual retained widget after that callback has drained.
        assert_eq!(app.read(cx).conversation.draft(11), "Retained ordinary");
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Retained ordinary"
        );
        w.click("cancel-stop-poll", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(super::channel_post_fixture(11, 2, Some(0))),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("actions", 2u64), cx);
        app.update(cx, |v, cx| {
            v.receive(super::comment_grants(11, 2, true), w, cx)
        });
        w.render_frame(cx);
        w.click("comments-action", cx);
        w.render_frame(cx);
        assert!(w.find("thread-pane").visible());
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| {
                s.replace_text_in_range(Some(0..17), "Hidden comments", w, cx)
            });
            v.capture_ordinary_draft(11, cx);
        });
        assert_eq!(app.read(cx).conversation.draft(11), "Retained ordinary");
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollStop {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 2
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Thread(ThreadCommand::Open { .. }))
    ));
    settle_capture(cx);
    assert!(
        rx.try_recv().is_err(),
        "read-only comments cannot retain ordinary editor mutations"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("thread-back-channel", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Retained ordinary"
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Thread(ThreadCommand::Close { .. }))
    ));
    settle_capture(cx);
    assert!(
        rx.try_recv().is_err(),
        "programmatic restoration never emits draft writes or typing"
    );
}

#[gpui_kit::test]
fn accepted_silent_and_scheduled_delivery_clear_only_the_exact_encrypted_draft_owner(
    cx: &mut TestAppContext,
) {
    use super::{delivery_chat, delivery_ready, fixture_set_schedule, open_delivery_option};
    use telegram_core::{TextDeliveryMode as Mode, TextDeliveryOutcome as Outcome};
    for scheduled in [false, true] {
        let (app, mut visual, rx) = active(cx);
        let now = jiff::Timestamp::now().as_second();
        let send_at = (now + 600 + 59).div_euclid(60) * 60;
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(status(0, true, vec![]), w, cx);
                v.receive(
                    Event::Chats(vec![delivery_chat(11, true, Some(true))]),
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
        });
        visual.simulate_input("Private ordinary draft");
        settle_capture(cx);
        let (revision, _) = receive_write(&rx, 0, chat_key(11), "Private ordinary draft");
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(written(0, chat_key(11), revision), w, cx)
            })
        });
        visual.update(|w, cx| {
            open_delivery_option(w, cx, usize::from(scheduled));
            app.update(cx, |v, cx| v.receive(delivery_ready(11, 1, 42, now), w, cx));
            w.render_frame(cx);
            if scheduled {
                fixture_set_schedule(&app, send_at, w, cx);
                w.render_frame(cx);
            }
            w.click("delivery-confirm", cx);
            w.render_frame(cx);
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::RequestTextDelivery {
                chat_id: 11,
                generation: 1
            })
        ));
        let expected = if scheduled {
            Mode::Scheduled {
                send_date: send_at,
                silent: false,
            }
        } else {
            Mode::Silent
        };
        assert!(
            matches!(rx.try_recv(),Ok(Command::SendTextWithOptions{chat_id:11,generation:1,token:42,mode,text,..}) if mode==expected&&text=="Private ordinary draft")
        );
        assert!(rx.try_recv().is_err());
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                // Nonmatching or generic outcomes never delete a retained draft.
                v.receive(Event::Sent { chat_id: 11 }, w, cx);
                v.receive(
                    Event::TextDeliveryResult {
                        chat_id: 11,
                        generation: 1,
                        token: 43,
                        outcome: Outcome::Sent,
                    },
                    w,
                    cx,
                );
                assert_eq!(v.conversation.draft(11), "Private ordinary draft");
                let outcome = if scheduled {
                    Outcome::Scheduled {
                        message_id: 555,
                        send_date: send_at,
                    }
                } else {
                    Outcome::Sent
                };
                v.receive(
                    Event::TextDeliveryResult {
                        chat_id: 11,
                        generation: 1,
                        token: 42,
                        outcome,
                    },
                    w,
                    cx,
                );
                assert!(v.conversation.draft(11).is_empty());
            });
            w.render_frame(cx);
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::PrivateDrafts(C::Write{generation:0,key,revision:r,draft:None}))if key==chat_key(11)&&r>revision)
        );
        assert!(rx.try_recv().is_err());
    }
}

#[gpui_kit::test]
fn uncertain_scheduled_delivery_cannot_delete_a_newer_private_draft(cx: &mut TestAppContext) {
    use super::{delivery_chat, delivery_ready, fixture_set_schedule, open_delivery_option};
    use telegram_core::{TextDeliveryMode as Mode, TextDeliveryOutcome as Outcome};
    let (app, mut visual, rx) = active(cx);
    let now = jiff::Timestamp::now().as_second();
    let send_at = (now + 600 + 59).div_euclid(60) * 60;
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(status(0, true, vec![]), w, cx);
            v.receive(
                Event::Chats(vec![delivery_chat(11, true, Some(true))]),
                w,
                cx,
            );
        })
    });
    visual.simulate_input("Older retained text");
    settle_capture(cx);
    let (old_revision, _) = receive_write(&rx, 0, chat_key(11), "Older retained text");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(0, chat_key(11), old_revision), w, cx)
        })
    });
    visual.update(|w, cx| {
        open_delivery_option(w, cx, 1);
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 1, 42, now), w, cx));
        fixture_set_schedule(&app, send_at, w, cx);
        w.render_frame(cx);
        w.click("delivery-confirm", cx);
        w.render_frame(cx);
        // Closing reviewed submission hides the modal, not its native owner.
        w.click("delivery-cancel", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(
        matches!(rx.try_recv(),Ok(Command::SendTextWithOptions{chat_id:11,generation:1,token:42,mode:Mode::Scheduled{send_date,..},..}) if send_date==send_at)
    );
    visual.update(|w, cx| app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx))));
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("New retained text");
    settle_capture(cx);
    let (new_revision, _) = receive_write(&rx, 0, chat_key(11), "New retained text");
    assert!(new_revision > old_revision);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(written(0, chat_key(11), new_revision), w, cx);
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 42,
                    outcome: Outcome::Unverified("Unknown scheduling result".into()),
                },
                w,
                cx,
            );
            assert_eq!(v.conversation.draft(11), "New retained text");
            assert!(v.text_delivery.submitted_in(11));
        })
    });
    assert!(
        rx.try_recv().is_err(),
        "no private-draft deletion on uncertainty"
    );
}

#[gpui_kit::test]
fn encrypted_retention_excludes_comments_and_delivery_preserves_new_preedit_and_hidden_revision(
    cx: &mut TestAppContext,
) {
    use crate::thread_view::CommentDraftKey;
    use telegram_core::thread::{ThreadCommand as TC, ThreadEvent as TE, ThreadSource};
    let (app, mut visual, rx) = active(cx);
    // Represents the authoritative already-opted-in device preference.
    visual.update(|w, cx| app.update(cx, |v, cx| v.receive(status(0, true, vec![]), w, cx)));
    let target = CommentDraftKey {
        source: ThreadSource {
            chat_id: 11,
            message_id: 1,
        },
        key: K::thread(77, 700),
    };
    super::open_writable_comment_fixture(&app, &mut visual, &rx, target, 1);
    visual.simulate_input("Comment");
    settle_capture(cx);
    assert!(
        rx.try_recv().is_err(),
        "Comment drafts are never device-retained"
    );
    visual.simulate_keystrokes("enter");
    let Ok(Command::Thread(TC::SendText {
        source,
        key,
        operation,
        draft_revision,
        text,
        ..
    })) = rx.try_recv()
    else {
        panic!("expected exact comment send");
    };
    assert_eq!(
        (source, key, text.as_str()),
        (target.source, target.key, "Comment")
    );
    let editor = visual.update(|_, cx| app.read(cx).thread_view.editor(target, 1).unwrap());
    visual.update(|w, cx| {
        editor.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, " more", Some(5..5), w, cx)
        });
        assert!(editor.read(cx).is_composing());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(TE::SendResult {
                    source,
                    key,
                    operation,
                    draft_revision,
                    outcome: TopicSendOutcome::Delivered { message_id: 903 },
                }),
                w,
                cx,
            )
        });
        assert!(editor.read(cx).is_composing());
        assert_eq!(editor.read(cx).value().as_ref(), "Comment more");
        assert_eq!(app.read(cx).thread_view.draft(target), "Comment");
    });
    visual.simulate_keystrokes("enter");
    settle_capture(cx);
    assert!(
        rx.try_recv().is_err(),
        "IME commit sends neither comments nor draft writes"
    );
    visual.update(|w, cx| {
        assert_eq!(app.read(cx).thread_view.draft(target), "Comment more");
        app.update(cx, |v, cx| v.show_settings(w, cx));
        editor.update(cx, |s, cx| {
            s.replace_text_in_range(Some(0..12), "Hidden mutation", w, cx)
        });
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    settle_capture(cx);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        assert_eq!(app.read(cx).thread_view.draft(target), "Comment more");
        assert_eq!(editor.read(cx).value().as_ref(), "Comment more");
        w.render_frame(cx);
        assert!(w.try_find("send-comment").is_none());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(editor.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(editor.read(cx).value().as_ref(), "Comment more");
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { .. }))
    ));
    assert!(rx.try_recv().is_err());
}
