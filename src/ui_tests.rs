//! The real GPUI window and controls, driven against an isolated command channel.
//! No TDLib worker is started; these tests cannot authenticate or contact anyone.
use super::Desktop;
#[path = "accesskit_probe.rs"]
mod accesskit_probe;
use accesskit_probe::PaintedTree;
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext,
    component::WindowExt as _,
    component::{IndexPath, Root},
    test::TestWindowExt as _,
};
use telegram_core::{AuthStage, Chat, Command, Event, Message};

fn window(cx: &mut TestAppContext) -> (Entity<Desktop>, VisualTestContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::init);
    cx.update(crate::navigation::init);
    cx.update(crate::reactions::init);
    let mut app = None;
    let (_root, cx) = cx.add_window_view(|w, cx| {
        let desktop = cx.new(|cx| Desktop::new(w, cx));
        app = Some(desktop.clone());
        Root::new(desktop, w, cx)
    });
    cx.update(|w, cx| w.render_frame(cx));
    (app.unwrap(), cx.clone())
}
fn chat(id: i64, write: bool) -> Chat {
    Chat {
        id,
        title: format!("Conversation {id}"),
        last_message: String::new(),
        unread_count: 0,
        marked_unread: Some(false),
        pinned: Some(false),
        forum_available: None,
        order: id,
        can_send_text: Some(write),
        can_send_document: Some(write),
        can_send_photo: Some(write),
        can_send_video: None,
        can_send_video_note: None,
        can_send_photo_album: None,
        can_send_sticker: None,
        can_send_polls: None,
        can_send_with_options: None,
        can_send_reviewed_basic: false,
        can_add_contact: false,
        can_block_user: false,
        can_view_profile_photos: false,
        member_kind: None,
    }
}
fn message() -> Message {
    Message {
        id: 1,
        chat_id: 11,
        timestamp: 1_000_000,
        outgoing: true,
        sender: String::new(),
        text: "Original".into(),
        is_text: true,
        formatting: Default::default(),
        reply_to_id: None,
        contact_card: None,
        channel_post: false,
        comment_count: None,
        media: None,
        album: None,
        static_location: None,
        local_media: None,
        reactions: None,
        poll: None,
        bot_keyboard: None,
    }
}
fn active(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual) = window(cx);
    let (tx, rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |view, cx| {
            view.commands = Some(tx);
            view.receive(Event::Auth(AuthStage::Ready), w, cx);
            view.receive(Event::Chats(vec![chat(11, true), chat(22, false)]), w, cx);
            view.receive(Event::ChatPage { has_more: false }, w, cx);
            view.open_chat(11, w, cx);
            view.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![message()],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            view.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    (app, visual, rx)
}
#[gpui_kit::test]
fn test_dc_banner_and_isolated_mode_persist_across_native_workspaces(cx: &mut TestAppContext) {
    use telegram_core::DcMode;
    cx.update(gpui_kit::init);
    cx.update(crate::theme::init);
    cx.update(crate::navigation::init);
    cx.update(crate::reactions::init);
    let mut app = None;
    let (_, visual) = cx.add_window_view(|w, cx| {
        let desktop = cx.new(|cx| Desktop::new_with_dc(w, cx, DcMode::Test));
        app = Some(desktop.clone());
        Root::new(desktop, w, cx)
    });
    let app = app.unwrap();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        let view = app.read(cx);
        assert_eq!(view.account.dc, DcMode::Test);
        assert!(view.account.api_id.read(cx).value().is_empty());
        assert!(view.account.api_hash.read(cx).value().is_empty());
        assert!(view.commands.is_none());
        assert!(view.stage.is_none());
        if let Ok(path) = view.account.selected_path() {
            assert_eq!(path.file_name().unwrap(), "sedge-test-dc");
        }
        let (tx, _rx) = async_channel::bounded(16);
        app.update(cx, |v, cx| {
            v.commands = Some(tx);
            v.receive(Event::Auth(AuthStage::Ready), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        app.update(cx, |v, cx| v.receive(Event::Auth(AuthStage::Closed), w, cx));
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
    });
}
#[cfg(unix)]
#[gpui_kit::test]
fn test_dc_badge_and_session_lane_survive_audio_forum_and_notification_settings(
    cx: &mut TestAppContext,
) {
    use crate::audio_player::fixtures::AudioFixture;
    use telegram_core::{
        DcMode,
        audio::{
            Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P,
            PlaybackSnapshot,
        },
        forum::{ConversationKey as K, ForumCommand as C, ForumEvent as F},
    };
    cx.update(gpui_kit::init);
    cx.update(crate::theme::init);
    cx.update(crate::navigation::init);
    cx.update(crate::reactions::init);
    let mut app = None;
    let (_, visual) = cx.add_window_view(|w, cx| {
        let desktop = cx.new(|cx| Desktop::new_with_dc(w, cx, DcMode::Test));
        app = Some(desktop.clone());
        Root::new(desktop, w, cx)
    });
    let app = app.unwrap();
    let mut visual = visual.clone();
    let fixture = AudioFixture::new();
    let (td, rx) = async_channel::bounded(32);
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert_eq!(v.account.dc, DcMode::Test);
            assert!(v.commands.is_none());
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.commands = Some(td);
            v.receive(Event::Auth(AuthStage::Ready), w, cx);
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum]), w, cx);
            v.receive(Event::ChatPage { has_more: false }, w, cx);
            v.open_chat(11, w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true)],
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
        });
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        w.click(("audio-play", 1u64), cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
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
        assert!(w.find("test-dc-banner").visible());
        assert_eq!(app.read(cx).audio_player.phase(), Some(P::Playing));
        w.click("open-forum", cx);
        assert!(!app.read(cx).audio_player.has_session());
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        assert!(w.try_find(("audio-play", 1u64)).is_none());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(C::Browse {
            chat_id: 11,
            generation: 1,
            ..
        }))
    ));
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(F::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![fixture_topic(11, 1, "General", false, 0)],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        assert!(w.try_find(("audio-play", 1u64)).is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::Select{key:k,directory_generation:1,generation:2})) if k==key)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        assert!(w.find("test-dc-banner").visible());
        assert!(w.find("notification-status").visible());
        let v = app.read(cx);
        assert_eq!(v.account.dc, DcMode::Test);
        assert!(v.notifications.sent_fixture().is_none());
        assert!(!v.audio_player.has_session());
        assert!(v.account.api_id.read(cx).value().is_empty());
        assert!(v.account.api_hash.read(cx).value().is_empty());
        if let Ok(path) = v.account.selected_path() {
            assert_eq!(path.file_name().unwrap(), "sedge-test-dc");
        }
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(
            telegram_core::settings::SettingsCommand::Browse { .. }
        ))
    ));
    // Playback is local and the test notification lane is never automatically enabled.
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn account_fields_are_masked_and_enter_moves_focus_without_starting(cx: &mut TestAppContext) {
    let (app, mut visual) = window(cx);
    visual.simulate_keystrokes("enter");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.account.api_hash.read(cx).focus_handle(cx).is_focused(w));
        assert!(v.account.api_hash.read(cx).presentation().is_masked());
        assert!(v.account.code.read(cx).presentation().is_masked());
        assert!(v.account.password.read(cx).presentation().is_masked());
        assert!(v.commands.is_none());
        assert!(v.stage.is_none());
    });
}
#[gpui_kit::test]
fn send_is_explicit_and_scoped_and_denied_in_a_readonly_chat(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w),
            "opened writable conversation must focus its composer"
        )
    });
    visual.simulate_input("hello");
    visual.update(|_, cx| {
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "hello",
            "native input must reach the composer"
        )
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("enter enter");
    let cmd = rx
        .try_recv()
        .expect("explicit Enter should dispatch a Send command");
    let Command::SendText { chat_id, text } = cmd else {
        panic!("expected SendText")
    };
    assert_eq!((chat_id, text.as_str()), (11, "hello"));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::SendFailed {
                    chat_id: 11,
                    reason: "Offline".into(),
                },
                w,
                cx,
            );
            assert_eq!(v.composer.read(cx).value().as_ref(), "hello");
            v.open_chat(22, w, cx);
            v.send_text(cx);
            assert_eq!(v.conversation.draft(11), "hello");
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn message_actions_require_permission_and_an_explicit_edit(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("unsent draft");
    visual.update(|_, cx| {
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "unsent draft",
            "fixture chat must keep its independent draft"
        )
    });
    visual.update(|w, cx| w.click(("actions", 1u64), cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |view, cx| {
            view.receive(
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
    let Ok(Command::RequestTextEdit {
        chat_id: 11,
        message_id: 1,
        generation,
    }) = rx.try_recv()
    else {
        panic!("expected native edit review")
    };
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "unsent draft"
        );
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
        assert!(w.find("text-edit-status").visible());
        assert!(w.find("cancel-edit-check").visible());
        assert!(w.try_find("attach-document").is_none());
        assert!(w.try_find("voice-note").is_none());
        assert!(w.try_find(("chat-send-options", 11u64)).is_none());
        app.update(cx, |view, cx| {
            view.receive(
                Event::TextEditReady {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    result: Ok(telegram_core::TextEditGrant {
                        token: 31,
                        text: "Original".into(),
                        spans: vec![],
                    }),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "Original");
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w),
            "editing should restore composer focus"
        )
    });
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Edited");
    visual.update(|_, cx| {
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Edited",
            "native edit and selection"
        )
    });
    visual.simulate_keystrokes("enter");
    let cmd = rx
        .try_recv()
        .expect("explicit Enter should dispatch an Edit command");
    let Command::SaveTextEdit {
        chat_id,
        message_id,
        generation: g,
        token,
        text,
        spans,
    } = cmd
    else {
        panic!("expected SaveTextEdit")
    };
    assert_eq!(
        (chat_id, message_id, g, token, text.as_str()),
        (11, 1, generation, 31, "Edited")
    );
    assert!(spans.is_empty());
    visual.update(|w, cx| {
        app.update(cx, |view, cx| {
            let mut updated = message();
            updated.text = "Edited".into();
            view.receive(Event::Message(updated), w, cx);
            view.receive(
                Event::TextEditResult {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    token: 31,
                    outcome: telegram_core::TextEditOutcome::Saved,
                },
                w,
                cx,
            );
            assert_eq!(view.composer.read(cx).value().as_ref(), "unsent draft");
        })
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn opening_a_delete_confirmation_then_cancelling_never_deletes(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click(("actions", 1u64), cx));
    assert!(matches!(rx.try_recv(), Ok(Command::SelectMessage { .. })));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MessageActions {
                    chat_id: 11,
                    message_id: 1,
                    can_reply: false,
                    can_edit: false,
                    can_forward: false,
                    can_react: false,

                    can_comments: false,
                    can_read_date: false,
                    delete_self: true,
                    delete_all: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("delete-self-action", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("keep-message", cx);
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn switching_lists_preserves_current_chat_and_rejects_foreign_snapshot(cx: &mut TestAppContext) {
    use telegram_core::{ChatList, Folder};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Folders {
                    folders: vec![Folder {
                        id: 5,
                        name: "Work".into(),
                    }],
                    main_position: 1,
                },
                w,
                cx,
            );
            v.open_list(ChatList::Folder(5), w, cx);
            v.receive(
                Event::ListChats {
                    list: ChatList::Folder(5),
                    chats: vec![chat(33, false)],
                    has_more: false,
                    loading: false,
                },
                w,
                cx,
            );
            // Legacy main events still arrive, even while another folder is selected.
            v.receive(Event::Chats(vec![chat(11, true), chat(22, false)]), w, cx);
            assert_eq!(v.conversation.chat_id, Some(11));
            assert_eq!(
                v.inbox
                    .read(cx)
                    .delegate()
                    .row(IndexPath::new(0))
                    .unwrap()
                    .id,
                33
            );
            assert_eq!(
                v.inbox.read(cx).delegate().title(11),
                Some("Conversation 11")
            );
            v.receive(
                Event::Folders {
                    folders: vec![],
                    main_position: 0,
                },
                w,
                cx,
            );
            assert!(v.discovery.list_error.is_some());
            assert!(v.inbox.read(cx).delegate().is_empty());
        });
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenList(ChatList::Folder(5)))
    ));
    assert!(
        rx.try_recv().is_err(),
        "choosing a folder must not open or send to a chat"
    );
}

#[gpui_kit::test]
fn explicit_server_search_and_exact_generation_anchor(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click("find-messages", cx));
    visual.simulate_input("needle");
    assert!(rx.try_recv().is_err(), "typing never transmits a search");
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(), Ok(Command::SearchMessages{ generation:1, chat_id:11, filter:telegram_core::MessageSearchFilter::All, query, from_message_id:0 }) if query=="needle")
    );
    let result = Message {
        id: 76,
        ..message()
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MessageSearch {
                    generation: 0,
                    chat_id: 11,
                    filter: telegram_core::MessageSearchFilter::All,
                    query: "needle".into(),
                    messages: vec![result.clone()],
                    next_from_message_id: 42,
                },
                w,
                cx,
            );
            assert!(
                v.search_results
                    .read(cx)
                    .delegate()
                    .row(IndexPath::new(0))
                    .is_none()
            );
            v.receive(
                Event::MessageSearch {
                    generation: 1,
                    chat_id: 22,
                    filter: telegram_core::MessageSearchFilter::All,
                    query: "needle".into(),
                    messages: vec![result.clone()],
                    next_from_message_id: 42,
                },
                w,
                cx,
            );
            assert!(
                v.search_results
                    .read(cx)
                    .delegate()
                    .row(IndexPath::new(0))
                    .is_none()
            );
            v.receive(
                Event::MessageSearch {
                    generation: 1,
                    chat_id: 11,
                    filter: telegram_core::MessageSearchFilter::All,
                    query: "needle".into(),
                    messages: vec![result.clone()],
                    next_from_message_id: 42,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click("more-results", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SearchMessages {
            generation: 2,
            chat_id: 11,
            from_message_id: 42,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let other = Message {
                id: 40,
                ..result.clone()
            };
            v.receive(
                Event::MessageSearch {
                    generation: 2,
                    chat_id: 11,
                    filter: telegram_core::MessageSearchFilter::All,
                    query: "needle".into(),
                    messages: vec![result.clone(), other],
                    next_from_message_id: 0,
                },
                w,
                cx,
            );
            assert!(
                v.search_results
                    .read(cx)
                    .delegate()
                    .row(IndexPath::new(2))
                    .is_none(),
                "duplicate messages must not accumulate"
            );
            v.search_results.update(cx, |s, cx| {
                s.set_selected_index(Some(IndexPath::new(0)), w, cx);
                s.focus(w, cx);
            });
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenSearchMessage {
            generation: 2,
            chat_id: 11,
            message_id: 76
        })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![result],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 76,
                },
                w,
                cx,
            );
            v.receive(
                Event::MessageAnchor {
                    chat_id: 22,
                    message_id: 76,
                },
                w,
                cx,
            );
            assert!(!v.discovery.location.unwrap().reached);
            v.receive(
                Event::MessageAnchor {
                    chat_id: 11,
                    message_id: 76,
                },
                w,
                cx,
            );
            assert!(v.discovery.location.unwrap().reached);
        });
        w.render_frame(cx);
        w.click("return-latest", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn server_chat_search_keeps_metadata_when_result_is_outside_selected_list(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.show_inbox = true;
            cx.notify();
        });
        w.render_frame(cx);
        w.click("find-chats", cx);
    });
    visual.simulate_input("other contact");
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchPublicPeers{generation:1,query,..}) if query=="other contact")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatSearch {
                    generation: 1,
                    query: "other contact".into(),
                    chats: vec![chat(77, true)],
                },
                w,
                cx,
            );
            v.search_results.update(cx, |s, cx| {
                s.set_selected_index(Some(IndexPath::new(0)), w, cx);
                s.focus(w, cx);
            });
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(77))));
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            assert_eq!(
                v.inbox.read(cx).delegate().title(77),
                Some("Conversation 77")
            );
            v.receive(Event::OpenChatDetails(chat(77, false)), w, cx);
            assert_eq!(v.inbox.read(cx).delegate().can_send(77), Some(false));
        })
    });
}

#[gpui_kit::test]
fn qr_login_is_an_explicit_alternative_to_phone_sign_in(cx: &mut TestAppContext) {
    let (app, mut visual) = window(cx);
    let (tx, rx) = async_channel::bounded(4);
    visual.update(|w, cx| {
        app.update(cx, |view, cx| {
            view.commands = Some(tx);
            view.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("request-qr").visible());
        assert!(rx.try_recv().is_err());
        w.click("request-qr", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::RequestQr)));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn shift_enter_keeps_an_intentional_newline_and_pointer_send_preserves_it(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Line one");
    visual.simulate_keystrokes("shift-enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Line one\n"
        );
        w.render_frame(cx);
        w.click("send-message", cx);
    });
    let Command::SendText { chat_id, text } = rx.try_recv().expect("clicked Send") else {
        panic!("unexpected command")
    };
    assert_eq!((chat_id, text.as_str()), (11, "Line one\n"));
    assert!(rx.try_recv().is_err());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "visual_proof.rs"]
mod visual_proof;

#[gpui_kit::test]
fn email_steps_require_explicit_valid_submission(cx: &mut TestAppContext) {
    let (app, mut visual) = window(cx);
    let (tx, rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.commands = Some(tx);
            v.receive(Event::Auth(AuthStage::EmailAddress), w, cx);
        });
        w.render_frame(cx);
    });
    visual.simulate_input("reader@example.invalid");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("account-submit", cx));
    assert!(
        matches!(rx.try_recv(), Ok(Command::EmailAddress(email)) if email == "reader@example.invalid")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Auth(AuthStage::EmailCode {
                    pattern: "r***@example.invalid".into(),
                    length: 6,
                }),
                w,
                cx,
            );
            assert!(v.account.email_code.read(cx).presentation().is_masked());
            assert!(v.account.email.read(cx).value().is_empty());
            assert!(!v.auth_pending);
        });
        w.render_frame(cx);
    });
    visual.simulate_input("123");
    visual.update(|w, cx| app.update(cx, |v, cx| v.submit_account(w, cx)));
    assert!(rx.try_recv().is_err());
    visual.simulate_input("456");
    visual.update(|w, cx| w.click("account-submit", cx));
    assert!(matches!(rx.try_recv(),Ok(Command::EmailCode(code)) if code=="123456"));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn registration_is_generation_bound_and_never_submits_from_name_fields(cx: &mut TestAppContext) {
    let (app, mut visual) = window(cx);
    let (tx, rx) = async_channel::bounded(16);
    let terms = |generation| AuthStage::Registration {
        generation,
        terms: format!("Terms revision {generation}"),
        min_age: 18,
        show_popup: true,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.commands = Some(tx);
            v.receive(Event::Auth(terms(1)), w, cx);
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Test");
    visual.simulate_keystrokes("enter");
    visual.simulate_input("Person");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "registration requires the Create account action"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.register_account(1, cx));
        assert!(rx.try_recv().is_err());
        w.render_frame(cx);
        w.click("accept-terms", cx);
        w.click("confirm-min-age", cx);
        app.update(cx, |v, cx| {
            assert!(v.account.accept_terms && v.account.confirm_min_age);
            // Telegram changes the terms while the user is deciding.
            v.receive(Event::Auth(terms(2)), w, cx);
            assert!(!v.account.accept_terms && !v.account.confirm_min_age);
            v.register_account(1, cx);
            v.register_account(2, cx);
        });
        assert!(rx.try_recv().is_err());
        w.render_frame(cx);
        w.click("accept-terms", cx);
        w.click("confirm-min-age", cx);
        w.click("register-account", cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::Register{generation:2,first_name,last_name,accept_terms:true,confirm_min_age:true,disable_notification:false})
        if first_name=="Test" && last_name=="Person")
    );
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn sign_out_is_explicit_and_waits_for_authoritative_completion(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
        w.render_frame(cx);
        w.click("cancel-signout", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
        w.render_frame(cx);
        w.click("confirm-signout", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::SignOut)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.account.signout_pending);
            assert!(!v.account.signed_out);
            v.receive(Event::Auth(AuthStage::SigningOut), w, cx);
            v.receive(Event::SignOutResult(Ok(())), w, cx);
            assert!(v.account.signout_pending && v.account.signed_out);
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            assert!(!v.account.signout_pending && v.account.signed_out);
            assert!(v.commands.is_none());
            assert!(v.conversation.chat_id.is_none());
        });
        w.render_frame(cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "successful sign-out must not reconnect automatically"
    );
}

#[gpui_kit::test]
fn transport_close_alone_never_claims_successful_sign_out(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
        w.render_frame(cx);
        w.click("confirm-signout", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::SignOut)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            assert!(v.account.signout_error.is_some());
            assert!(!v.account.signed_out);
            assert!(!v.account.signout_pending);
        });
        w.render_frame(cx);
    });
}

#[gpui_kit::test]
fn document_picker_reviews_before_sending_and_never_reuses_the_text_draft(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("unsent text");
    visual.update(|w, cx| {
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-document", cx);
    });
    assert!(cx.did_prompt_for_paths());
    // An ordinary local project document is sufficient for metadata; no real actor runs.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    cx.simulate_path_prompt_response(|o| {
        assert!(o.files && !o.directories && !o.multiple);
        Some(vec![path.clone()])
    });
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("send-document").visible());
        assert_eq!(app.read(cx).conversation.draft(11), "unsent text");
    });
    visual.simulate_input("A caption");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Enter in a caption never authorizes an upload"
    );
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Final caption");
    visual.update(|w, cx| w.click("send-document", cx));
    assert!(
        matches!(rx.try_recv(), Ok(Command::SendDocument{chat_id:11,caption,attachment}) if caption=="Final caption" && attachment.size()==std::fs::metadata(&path).unwrap().len())
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.send_document(11, cx);
            v.send_text(cx);
            v.receive(
                Event::SendFailed {
                    chat_id: 11,
                    reason: "Offline".into(),
                },
                w,
                cx,
            );
            assert!(v.attachments.reviewing(11));
            assert_eq!(v.document_error(11).as_deref(), Some("Offline"));
        });
        w.render_frame(cx);
        w.click("send-document", cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::SendDocument{chat_id:11,caption,..}) if caption=="Final caption")
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Sent { chat_id: 11 }, w, cx);
            assert!(!v.attachments.reviewing(11));
            assert_eq!(v.composer.read(cx).value().as_ref(), "unsent text");
        });
        w.render_frame(cx);
        assert!(w.try_find("send-document").is_none());
    });
}

#[gpui_kit::test]
fn document_controls_require_known_document_permission_and_cancel_preserves_text(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("still here");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_send_document = None;
            c.can_send_photo = None;
            v.receive(Event::OpenChatDetails(c), w, cx);
            v.choose_document(11, w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find("attach-document").is_none());
    });
    assert!(!cx.did_prompt_for_paths());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, false);
            c.can_send_document = Some(true);
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("attach-document").visible());
        assert!(w.try_find("send-message").is_none());
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-document", cx);
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_send_document = Some(false);
            v.receive(Event::OpenChatDetails(c), w, cx);
            v.send_document(11, cx);
        });
        w.render_frame(cx);
        w.click("remove-document", cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "still here"
        );
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(chat(11, true)), w, cx)
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-document", cx);
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
    });
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    cx.run_until_parked();
    visual.update(|_, cx| {
        assert!(!app.read(cx).attachments.reviewing(11));
        assert!(!app.read(cx).attachments.reviewing(22));
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(rx.try_recv().is_err());
}

fn media_message(id: i64, active: bool, complete: bool) -> Message {
    let mut msg = message();
    msg.id = id;
    msg.is_text = false;
    msg.text = "File: Trip".into();
    msg.media=telegram_core::media::MediaAttachment::from_message(&format!(r#"{{
        "@type":"message","can_be_saved":true,"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{{"@type":"messageDocument",
        "caption":{{"text":"Trip"}},"document":{{"@type":"document","file_name":"route.txt",
        "document":{{"@type":"file","id":42,"size":1000,"local":{{"@type":"localFile",
        "can_be_downloaded":true,"is_downloading_active":{active},"is_downloading_completed":{complete}}},
        "remote":{{"@type":"remoteFile"}}}}}}}}}}"#).parse().unwrap());
    assert!(msg.media.is_some());
    msg
}
#[gpui_kit::test]
fn media_buttons_request_only_exact_message_and_cancel_only_own_download(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![
                        media_message(1, false, false),
                        media_message(2, false, false),
                    ],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("media-action", 1u64)).visible());
        assert!(rx.try_recv().is_err());
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: 1,
            file_id: 42,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(media_message(1, true, false)), w, cx);
            v.receive(Event::Message(media_message(2, true, false)), w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find(("media-action", 2u64)).is_none());
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelMediaDownload {
            chat_id: 11,
            message_id: 1,
            file_id: 42,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaCancelAccepted {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 42,
                    generation: 1,
                },
                w,
                cx,
            );
            assert!(v.attachments.active_transfers());
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 42,
                    generation: 1,
                },
                w,
                cx,
            );
            assert!(!v.attachments.active_transfers());
            v.receive(Event::Message(media_message(1, false, false)), w, cx);
        });
        w.render_frame(cx);
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: 1,
            file_id: 42,
            generation: 2
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 42,
                    generation: 1,
                },
                w,
                cx,
            );
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 22,
                    message_id: 1,
                    file_id: 42,
                    generation: 2,
                },
                w,
                cx,
            );
            assert!(
                v.attachments.active_transfers(),
                "stale/other download events never release a new intent"
            );
            v.receive(
                Event::MediaFailed {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 42,
                    generation: 2,
                    cancel: false,
                    reason: "Unavailable".into(),
                },
                w,
                cx,
            );
            v.receive(Event::Message(media_message(1, false, true)), w, cx);
            assert!(v.conversation.messages[0].local_media.is_none());
            assert!(
                v.conversation.messages[0]
                    .media
                    .as_ref()
                    .unwrap()
                    .file()
                    .download_completed
            );
        });
        w.render_frame(cx);
        assert!(w.try_find(("media-action", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}

fn open_forward_actions(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    allowed: bool,
) {
    visual.update(|w, cx| w.click(("actions", 1u64), cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MessageActions {
                    chat_id: 11,
                    message_id: 1,
                    can_reply: false,
                    can_edit: false,
                    can_forward: allowed,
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
        if allowed {
            w.click("forward-action", cx);
        } else {
            assert!(w.try_find("forward-action").is_none());
        }
    });
    if allowed {
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::BeginForward {
                chat_id: 11,
                message_id: 1
            })
        ));
    }
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn forwarding_requires_rights_exact_destination_and_separate_confirm(cx: &mut TestAppContext) {
    use telegram_core::{ChatList, ForwardTargetOrigin};
    let (app, mut visual, rx) = active(cx);
    open_forward_actions(&app, &mut visual, &rx, false);
    visual.update(|w, cx| w.close_dialog(cx));
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 101,
                    source_chat_id: 99,
                    message_id: 1,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find(("forward-recipient", 22u64)).is_none());
        assert!(w.try_find("confirm-forward").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 101,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forward-recipient", 22u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChooseForwardTarget {
            token: 101,
            target_chat_id: 22,
            origin: ForwardTargetOrigin::Listed(ChatList::Main)
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardTargetReady {
                    token: 100,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(22, true),
                },
                w,
                cx,
            );
            v.receive(
                Event::ForwardTargetReady {
                    token: 101,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(33, true),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-forward").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardTargetReady {
                    token: 101,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(22, true),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("confirm-forward").visible());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    assert!(rx.try_recv().is_err(), "choosing does not send");
    visual.update(|w, cx| w.click("confirm-forward", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmForward {
            token: 101,
            target_chat_id: 22
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardResult {
                    token: 101,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat_id: Some(33),
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-forward").is_none());
        assert!(w.find("forward-waiting").visible());
        assert!(w.try_find("forward-result").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardResult {
                    token: 101,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat_id: Some(22),
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("forward-result").visible());
        w.click("cancel-forward", cx);
        assert!(!app.read(cx).forwarding.active());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn forwarding_search_is_explicit_and_cancellation_rejects_late_tokens(cx: &mut TestAppContext) {
    use telegram_core::ForwardTargetOrigin;
    let (app, mut visual, rx) = active(cx);
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| w.click("cancel-forward", cx));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 7,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            )
        })
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelForward { token: 7 })
    ));
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 8,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    visual.simulate_input("recipient");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("forward-search", cx));
    let Ok(Command::SearchChats { generation, query }) = rx.try_recv() else {
        panic!("expected submitted search")
    };
    assert_eq!(query, "recipient");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatSearch {
                    generation: generation + 1,
                    query: query.clone(),
                    chats: vec![chat(66, true)],
                },
                w,
                cx,
            );
            v.receive(
                Event::ChatSearch {
                    generation,
                    query: "other".into(),
                    chats: vec![chat(67, true)],
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find(("forward-recipient", 66u64)).is_none());
        assert!(w.try_find(("forward-recipient", 67u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatSearch {
                    generation,
                    query,
                    chats: vec![chat(99, true)],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forward-recipient", 99u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ChooseForwardTarget{token:8,target_chat_id:99,origin:ForwardTargetOrigin::Search{generation:g}}) if g==generation)
    );
    visual.update(|w, cx| w.click("cancel-forward", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelForward { token: 8 })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardTargetReady {
                    token: 8,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(99, true),
                },
                w,
                cx,
            );
            assert!(!v.forwarding.active());
            assert_eq!(v.conversation.chat_id, Some(11));
        })
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn forwarding_failure_and_changed_source_require_new_review(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 51,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forward-recipient", 22u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChooseForwardTarget {
            token: 51,
            target_chat_id: 22,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardTargetReady {
                    token: 51,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(22, true),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            let mut updated = message();
            updated.text = "New source".into();
            v.receive(Event::Message(updated), w, cx);
        });
        w.render_frame(cx);
        w.click("confirm-forward", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardResult {
                    token: 51,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat_id: Some(22),
                    result: Err("Source changed".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("forward-result").visible());
        assert!(w.try_find("confirm-forward").is_none());
        w.click("cancel-forward", cx);
    });
    assert!(rx.try_recv().is_err());
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardResult {
                    token: 52,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat_id: None,
                    result: Err("Permission changed".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("forward-result").visible());
        w.click("cancel-forward", cx);
    });
    assert!(rx.try_recv().is_err());
}

#[path = "forwarding_visual.rs"]
mod forwarding_visual;

#[gpui_kit::test]
fn contacts_open_only_the_selected_server_validated_private_chat(cx: &mut TestAppContext) {
    use telegram_core::contact::{Contact, ContactCommand as C, ContactEvent as E};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_contacts(w, cx));
        w.render_frame(cx);
        assert!(w.find("contact-search").visible());
    });
    let Ok(Command::Contacts(C::Browse {
        generation: g,
        query,
    })) = rx.try_recv()
    else {
        panic!("expected directory request")
    };
    assert!(query.is_empty());
    let who = Contact {
        user_id: 77,
        name: "Ada".into(),
        username: Some("ada_test".into()),
        can_remove: false,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Contacts(E::Page {
                    generation: g,
                    rows: vec![who.clone()],
                    more: false,
                    truncated: false,
                    unavailable: 0,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("contact-row", 77u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Contacts(C::Open{generation,contact})) if generation==g && contact==who)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Contacts(E::Opened {
                    generation: g,
                    user_id: 12,
                    chat: chat(12, true),
                }),
                w,
                cx,
            );
            assert_eq!(v.conversation.chat_id, Some(11));
            v.receive(
                Event::Contacts(E::Opened {
                    generation: g,
                    user_id: 77,
                    chat: chat(77, true),
                }),
                w,
                cx,
            );
            assert_eq!(v.conversation.chat_id, Some(77));
            assert!(v.inbox.read(cx).delegate().title(77).is_some());
        });
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(77))));
    while let Ok(c) = rx.try_recv() {
        assert!(
            matches!(c, Command::ClearSearch),
            "opening a contact must never send a message"
        );
    }
}
#[gpui_kit::test]
fn contacts_search_is_explicit_and_dismissal_invalidates_late_replies(cx: &mut TestAppContext) {
    use telegram_core::contact::{Contact, ContactCommand as C, ContactEvent as E};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| app.update(cx, |v, cx| v.show_contacts(w, cx)));
    let Ok(Command::Contacts(C::Browse {
        generation: old, ..
    })) = rx.try_recv()
    else {
        panic!()
    };
    visual.simulate_input("Ada");
    assert!(
        matches!(rx.try_recv(),Ok(Command::Contacts(C::Dismiss{generation}))if generation==old)
    );
    assert!(rx.try_recv().is_err(), "typing never sends a search query");
    visual.update(|w, cx| w.click("contact-search", cx));
    let Ok(Command::Contacts(C::Browse {
        generation: g,
        query,
    })) = rx.try_recv()
    else {
        panic!("expected explicit search")
    };
    assert_eq!(query, "Ada");
    assert!(g > old);
    visual.update(|w, cx| {
        let row = Contact {
            user_id: 99,
            name: "Wrong".into(),
            username: None,
            can_remove: false,
        };
        app.update(cx, |v, cx| {
            v.receive(
                Event::Contacts(E::Page {
                    generation: old,
                    rows: vec![row],
                    more: false,
                    truncated: false,
                    unavailable: 0,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find(("contact-row", 99u64)).is_none());
        app.update(cx, |v, cx| v.close_contact_view(w, cx, true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::Contacts(E::Opened {
                    generation: g,
                    user_id: 99,
                    chat: chat(99, true),
                }),
                w,
                cx,
            );
            assert_eq!(v.conversation.chat_id, Some(11));
        });
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Contacts(C::Dismiss{generation}))if generation==g));
    assert!(rx.try_recv().is_err());
}

#[path = "settings_ui_tests.rs"]
mod settings_ui_tests;

#[path = "settings_visual.rs"]
mod settings_visual;

#[path = "appearance_ui_tests.rs"]
mod appearance_ui_tests;
#[gpui_kit::test]
fn explicit_format_selection_sends_valid_spans_only_when_entered(cx: &mut TestAppContext) {
    use telegram_core::{TextKind, TextSpan};
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("abcd");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer
                .update(cx, |s, cx| s.set_selected_range(1..3, cx))
        });
        w.render_frame(cx);
        w.click("format-selection", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("draft-style", TextKind::Bold as usize), cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("draft-rich-preview").visible());
    });
    visual.simulate_keystrokes("enter enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::SendFormattedText{chat_id:11,text,spans}) if text=="abcd" && spans==vec![TextSpan{range:1..3,kind:TextKind::Bold}])
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::SendFailed {
                    chat_id: 11,
                    reason: "Offline".into(),
                },
                w,
                cx,
            );
            assert_eq!(
                v.rich.spans(11, "abcd").unwrap(),
                vec![TextSpan {
                    range: 1..3,
                    kind: TextKind::Bold
                }]
            );
            v.open_chat(22, w, cx);
            v.open_chat(11, w, cx);
            assert_eq!(v.composer.read(cx).value().as_ref(), "abcd");
            assert_eq!(
                v.rich.spans(11, "abcd").unwrap(),
                vec![TextSpan {
                    range: 1..3,
                    kind: TextKind::Bold
                }]
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn hidden_spoiler_is_absent_from_native_accessibility_until_explicitly_revealed(
    cx: &mut TestAppContext,
) {
    use telegram_core::{TextFormatting, TextKind, TextSpan};
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    let mut m = message();
    m.text = "Public xSedgeSecret42 words".into();
    m.formatting = TextFormatting::Styled(vec![TextSpan {
        range: 7..21,
        kind: TextKind::Spoiler,
    }]);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        let body = w.find(("body", 1u64));
        assert_eq!(body.value(), Some("Public [Spoiler] words"));
        let actual = PaintedTree::capture(w, cx);
        assert!(actual.label_values("Public [Spoiler] words") >= 1);
        assert!(actual.lacks_text("xSedgeSecret42"));
        let bounds = body.bounds();
        let y = bounds.center().y;
        w.drag(
            gpui_kit::point(bounds.origin.x + gpui_kit::px(1.), y),
            gpui_kit::point(bounds.origin.x + bounds.size.width - gpui_kit::px(1.), y),
            cx,
        );
        w.render_frame(cx);
        let selected = gpui_kit::base::TextSelection::selected_text(w, cx);
        assert!(
            selected.contains("[Spoiler]"),
            "selection uses masked material"
        );
        assert!(!selected.contains("xSedgeSecret42"));
        w.click(("reveal-spoiler", 1u64), cx);
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("body", 1u64)).value(),
            Some("Public xSedgeSecret42 words")
        );
        let actual = PaintedTree::capture(w, cx);
        assert!(actual.label_values("Public xSedgeSecret42 words") >= 1);
        assert!(!actual.lacks_text("xSedgeSecret42"));
        w.click(("reveal-spoiler", 1u64), cx);
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("body", 1u64)).value(),
            Some("Public [Spoiler] words")
        );
        let actual = PaintedTree::capture(w, cx);
        assert!(actual.label_values("Public [Spoiler] words") >= 1);
        assert!(actual.lacks_text("xSedgeSecret42"));
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn forward_choose_review_and_stale_entity_update_never_expose_hidden_text(cx: &mut TestAppContext) {
    use telegram_core::{ChatList, ForwardTargetOrigin, TextFormatting, TextKind, TextSpan};
    let (app, mut visual, rx) = active(cx);
    let mut m = message();
    m.text = "Public secret".into();
    m.formatting = TextFormatting::Styled(vec![TextSpan {
        range: 7..13,
        kind: TextKind::Spoiler,
    }]);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
    });
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 707,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("forward-source-preview").value(),
            Some("Public [Spoiler]")
        );
        w.click(("forward-recipient", 22u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChooseForwardTarget {
            token: 707,
            target_chat_id: 22,
            origin: ForwardTargetOrigin::Listed(ChatList::Main)
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardTargetReady {
                    token: 707,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(22, true),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("forward-source-preview").value(),
            Some("Public [Spoiler]")
        );
        assert!(w.find("confirm-forward").visible());
    });
    assert!(rx.try_recv().is_err());
    // The exact raw message text remains unchanged. Changing only its entity
    // set invalidates review and leaves no obsolete raw preview or enabled send.
    m.formatting = TextFormatting::Styled(vec![
        TextSpan {
            range: 0..6,
            kind: TextKind::Bold,
        },
        TextSpan {
            range: 7..13,
            kind: TextKind::Spoiler,
        },
    ]);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert_eq!(
            w.find("forward-source-preview").value(),
            Some("The source message changed. Cancel and review it again.")
        );
        assert_eq!(w.find("confirm-forward").disabled(), Some(true));
        w.click("confirm-forward", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("cancel-forward", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelForward { token: 707 })
    ));
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn downloaded_photo_view_is_explicit_local_and_revoked_by_new_message_state(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("view-photo", 1u64)).visible());
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(rx.try_recv().is_err());
        w.click(("view-photo", 1u64), cx);
        assert!(app.read(cx).photo_viewer.viewing());
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).photo_viewer.ready());
        assert!(w.find("downloaded-photo").visible());
        assert!(rx.try_recv().is_err()); // no DownloadMedia or remote viewer command
        app.update(cx, |v, cx| {
            v.receive(Event::Message(fixture.message(1, false, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(w.try_find(("view-photo", 1u64)).is_none());
    });
}
#[cfg(unix)]
#[gpui_kit::test]
fn viewer_error_and_dismissal_do_not_resurrect_stale_photo(cx: &mut TestAppContext) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    let m = fixture.message(1, true, false);
    fixture.invalidate();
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
        w.click(("view-photo", 1u64), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).photo_viewer.viewing());
        assert!(app.read(cx).photo_viewer.failed());
        assert!(w.try_find("downloaded-photo").is_none());
        w.click("close-photo", cx);
        assert!(!app.read(cx).photo_viewer.viewing());
    });
    let fresh = Fixture::new();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fresh.message(2, true, false)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.view_photo(
                crate::attachments::MediaTarget {
                    chat: 11,
                    message: 2,
                    file: 61,
                },
                w,
                cx,
            );
            assert!(v.photo_viewer.viewing());
            v.open_chat(22, w, cx);
            assert!(!v.photo_viewer.viewing());
        });
    });
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).photo_viewer.viewing()));
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn photo_view_revokes_on_changed_spoiler_permission_even_with_same_file(cx: &mut TestAppContext) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let ordinary = fixture.message(1, true, false);
    let now_spoiler = fixture.message(1, true, true);
    assert_eq!(ordinary.local_media, now_spoiler.local_media);
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![ordinary],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("view-photo", 1u64), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(app.read(cx).photo_viewer.ready());
        app.update(cx, |v, cx| v.receive(Event::Message(now_spoiler), w, cx));
        w.render_frame(cx);
        assert!(!app.read(cx).photo_viewer.viewing());
    });
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).photo_viewer.viewing()));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn chat_actions_require_matching_grants_and_an_explicit_control(cx: &mut TestAppContext) {
    use telegram_core::{ChatList, ChatOrganizationAction as A, ChatOrganizationOutcome as O};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click("chat-actions", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation: 1
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "opening the action panel never mutates chat state"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 22,
                    list: ChatList::Main,
                    generation: 1,
                    actions: vec![A::MoveTo(ChatList::Archive)],
                },
                w,
                cx,
            );
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 0,
                    actions: vec![A::MoveTo(ChatList::Archive)],
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("archive-chat").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 1,
                    actions: vec![
                        A::MoveTo(ChatList::Archive),
                        A::SetPinned(true),
                        A::MarkUnread,
                    ],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("archive-chat", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChangeChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation: 1,
            action: A::MoveTo(ChatList::Archive)
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.chat_tools.is_pending(11));
            assert!(
                v.inbox.read(cx).delegate().index(11).is_some(),
                "no optimistic archive"
            );
            v.receive(
                Event::ChatOrganizationResult {
                    chat_id: 22,
                    list: ChatList::Main,
                    generation: 1,
                    action: A::MoveTo(ChatList::Archive),
                    outcome: O::Applied,
                },
                w,
                cx,
            );
            assert!(v.chat_tools.is_pending(11));
            v.receive(
                Event::ChatOrganizationResult {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 1,
                    action: A::MoveTo(ChatList::Archive),
                    outcome: O::Failed("Telegram refused this action.".into()),
                },
                w,
                cx,
            );
            assert!(!v.chat_tools.is_pending(11));
            assert!(v.inbox.read(cx).delegate().index(11).is_some());
        });
        w.render_frame(cx);
        w.click("close-chat-actions", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation: 2
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 2,
                    actions: vec![A::SetPinned(true)],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("pin-chat", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChangeChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation: 2,
            action: A::SetPinned(true)
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut pinned = chat(11, true);
            pinned.pinned = Some(true);
            v.receive(Event::Chats(vec![pinned, chat(22, false)]), w, cx);
            v.receive(
                Event::ChatOrganizationResult {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 2,
                    action: A::SetPinned(true),
                    outcome: O::Applied,
                },
                w,
                cx,
            );
            let ix = v.inbox.read(cx).delegate().index(11).unwrap();
            assert_eq!(
                v.inbox.read(cx).delegate().row(ix).unwrap().pinned,
                Some(true)
            );
        });
        w.render_frame(cx);
        w.click("close-chat-actions", cx);
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn read_and_notification_options_are_explicit_commands(cx: &mut TestAppContext) {
    use telegram_core::{
        ChatList, ChatOrganizationAction as A, ChatOrganizationOutcome as O,
        NotificationChoice as N,
    };
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click("chat-actions", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::InspectChatOrganization {
            chat_id: 11,
            generation: 1,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 1,
                    actions: vec![A::MarkRead, A::Notifications(N::Mute)],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            rx.try_recv().is_err(),
            "viewing a chat or its commands must not mark it read"
        );
        w.click("mark-chat-read", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChangeChatOrganization {
            chat_id: 11,
            generation: 1,
            action: A::MarkRead,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganizationResult {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 1,
                    action: A::MarkRead,
                    outcome: O::Applied,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("close-chat-actions", cx);
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::InspectChatOrganization {
            chat_id: 11,
            generation: 2,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 2,
                    actions: vec![A::MarkUnread, A::Notifications(N::Mute)],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("mute-chat", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChangeChatOrganization {
            chat_id: 11,
            generation: 2,
            action: A::Notifications(N::Mute),
            ..
        })
    ));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn contact_navigation_invalidates_old_contextual_chat_actions(cx: &mut TestAppContext) {
    use telegram_core::contact::{Contact, ContactCommand as C, ContactEvent as E};
    use telegram_core::{ChatList, ChatOrganizationAction as A};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click("chat-actions", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 1,
                    actions: vec![A::MoveTo(ChatList::Archive)],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("archive-chat").visible());
        w.close_dialog(cx);
        app.update(cx, |v, cx| v.show_contacts(w, cx));
        w.render_frame(cx);
    });
    let Ok(Command::Contacts(C::Browse { generation: g, .. })) = rx.try_recv() else {
        panic!("contact directory request")
    };
    let selected = Contact {
        user_id: 77,
        name: "Ada".into(),
        username: None,
        can_remove: false,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Contacts(E::Page {
                    generation: g,
                    rows: vec![selected.clone()],
                    more: false,
                    truncated: false,
                    unavailable: 0,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("contact-row", 77u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Contacts(C::Open{generation,contact})) if generation==g&&contact==selected)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Contacts(E::Opened {
                    generation: g,
                    user_id: 77,
                    chat: chat(77, true),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(77))));
    while let Ok(c) = rx.try_recv() {
        assert!(matches!(c, Command::ClearSearch));
    }
    visual.update(|w, cx| w.click("chat-actions", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::InspectChatOrganization {
            chat_id: 77,
            list: ChatList::Main,
            generation: 2
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: 1,
                    actions: vec![A::MoveTo(ChatList::Archive)],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("archive-chat").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 77,
                    list: ChatList::Main,
                    generation: 2,
                    actions: vec![A::MarkUnread],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("mark-chat-unread", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ChangeChatOrganization {
            chat_id: 77,
            list: ChatList::Main,
            generation: 2,
            action: A::MarkUnread
        })
    ));
    assert!(rx.try_recv().is_err());
}

fn open_reaction_actions(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    message_id: i64,
    allowed: bool,
) {
    visual.update(|w, cx| w.click(("actions", message_id as u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::SelectMessage{chat_id:11,message_id:id}) if id==message_id)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MessageActions {
                    chat_id: 11,
                    message_id,
                    can_reply: false,
                    can_edit: false,
                    can_forward: false,
                    can_react: allowed,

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
        if allowed {
            w.click("react-action", cx);
        } else {
            assert!(w.try_find("react-action").is_none());
        }
    });
    if allowed {
        assert!(
            matches!(rx.try_recv(),Ok(Command::RequestReactions{chat_id:11,message_id:id}) if id==message_id)
        );
    }
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn standard_reactions_require_available_choice_and_use_authoritative_counts(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        EmojiReaction, ReactionChoice,
        ReactionOperation::{Add, Remove},
    };
    let (app, mut visual, rx) = active(cx);
    let mut initial = message();
    initial.reactions = Some(vec![]);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(initial.clone()), w, cx)
        })
    });
    open_reaction_actions(&app, &mut visual, &rx, 1, false);
    visual.update(|w, cx| w.close_dialog(cx));
    open_reaction_actions(&app, &mut visual, &rx, 1, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionsReady {
                    token: 70,
                    chat_id: 11,
                    message_id: 2,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("reaction-Add-👍").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionsReady {
                    token: 71,
                    chat_id: 11,
                    message_id: 1,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("reaction-Add-👍").visible());
        assert!(w.try_find("reaction-Add-❤️").is_none());
        assert!(w.try_find(("reaction-summary", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("reaction-Add-👍", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::SetReaction{token:71,chat_id:11,message_id:1,emoji,operation:Add}) if emoji=="👍")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionResult {
                    token: 71,
                    chat_id: 11,
                    message_id: 1,
                    emoji: Some("❤️".into()),
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("reaction-pending").visible());
        assert!(w.try_find("reaction-Add-👍").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionResult {
                    token: 71,
                    chat_id: 11,
                    message_id: 1,
                    emoji: Some("👍".into()),
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("reaction-result").visible());
        // Native acknowledgment is not the new server count or own state.
        assert_eq!(
            app.read(cx).conversation.messages[0].reactions,
            Some(vec![])
        );
        assert!(w.try_find(("reaction-summary", 1u64)).is_none());
        w.click("close-reactions", cx);
        let mut m = initial.clone();
        m.reactions = Some(vec![EmojiReaction {
            emoji: "👍".into(),
            total_count: 4,
            is_chosen: true,
        }]);
        app.update(cx, |v, cx| v.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        assert!(w.find(("reaction-summary", 1u64)).visible());
    });
    assert!(rx.try_recv().is_err());
    open_reaction_actions(&app, &mut visual, &rx, 1, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionsReady {
                    token: 72,
                    chat_id: 11,
                    message_id: 1,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Remove,
                    }],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("reaction-Add-👍").is_none());
        w.click("reaction-Remove-👍", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SetReaction{token:72,chat_id:11,message_id:1,emoji,operation:Remove}) if emoji=="👍")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionResult {
                    token: 72,
                    chat_id: 11,
                    message_id: 1,
                    emoji: Some("👍".into()),
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        assert!(
            app.read(cx).conversation.messages[0]
                .reactions
                .as_ref()
                .unwrap()[0]
                .is_chosen
        );
        w.render_frame(cx);
        w.click("close-reactions", cx);
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn reaction_cancel_and_permission_failure_do_not_leave_old_catalog(cx: &mut TestAppContext) {
    use telegram_core::{ReactionChoice, ReactionOperation::Add};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(chat(11, false)), w, cx)
        })
    });
    // Text-send rights are not reaction rights. The actor may still allow or reject.
    open_reaction_actions(&app, &mut visual, &rx, 1, true);
    visual.update(|w, cx| w.click("close-reactions", cx));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionsReady {
                    token: 81,
                    chat_id: 11,
                    message_id: 1,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            )
        })
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelReactions { token: 81 })
    ));
    open_reaction_actions(&app, &mut visual, &rx, 1, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionsReady {
                    token: 81,
                    chat_id: 11,
                    message_id: 1,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            w.try_find("reaction-Add-👍").is_none(),
            "old same-message token cannot populate new picker"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionResult {
                    token: 82,
                    chat_id: 11,
                    message_id: 1,
                    emoji: None,
                    result: Err("Reactions are not allowed here".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("reaction-result").visible());
        assert!(w.try_find("reaction-Add-👍").is_none());
        w.click("close-reactions", cx);
        assert!(!app.read(cx).reactions.active());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn reactions_are_bound_to_reply_message_and_stale_own_state_invalidates_choice(
    cx: &mut TestAppContext,
) {
    use telegram_core::{EmojiReaction, ReactionChoice, ReactionOperation::Add};
    let (app, mut visual, rx) = active(cx);
    let mut reply = message();
    reply.id = 2;
    reply.timestamp += 1;
    reply.reply_to_id = Some(1);
    reply.text = "A reply".into();
    reply.reactions = Some(vec![]);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(reply.clone()), w, cx));
        w.render_frame(cx);
    });
    open_reaction_actions(&app, &mut visual, &rx, 2, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReactionsReady {
                    token: 91,
                    chat_id: 11,
                    message_id: 1,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            );
            v.receive(
                Event::ReactionsReady {
                    token: 92,
                    chat_id: 11,
                    message_id: 2,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("reaction-Add-👍").visible());
        // A server update of our own reaction invalidates the previously offered Add.
        reply.reactions = Some(vec![EmojiReaction {
            emoji: "❤️".into(),
            total_count: 1,
            is_chosen: true,
        }]);
        app.update(cx, |v, cx| v.receive(Event::Message(reply), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("reaction-Add-👍").is_none());
        assert!(w.find(("reaction-summary", 2u64)).visible());
        assert!(w.try_find(("reaction-summary", 1u64)).is_none());
        w.click("close-reactions", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelReactions { token: 92 })
    ));
    assert!(rx.try_recv().is_err());
}

#[path = "reactions_visual.rs"]
mod reactions_visual;

#[gpui_kit::test]
fn reaction_picker_never_exposes_hidden_spoiler_and_rejects_formatting_revision(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        ReactionChoice, ReactionOperation::Add, TextFormatting, TextKind, TextSpan,
    };
    let (app, mut visual, rx) = active(cx);
    let mut m = message();
    m.text = "Public classified words".into();
    m.formatting = TextFormatting::Styled(vec![TextSpan {
        range: 7..17,
        kind: TextKind::Spoiler,
    }]);
    m.reactions = Some(vec![]);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert_eq!(
            w.find(("body", 1u64)).value(),
            Some("Public [Spoiler] words")
        );
    });
    open_reaction_actions(&app, &mut visual, &rx, 1, true);
    visual.update(|w, cx| {
        w.render_frame(cx);
        let excerpt = w.find("reaction-excerpt");
        assert_eq!(excerpt.value(), Some("Public [Spoiler] words"));
        let bounds = excerpt.bounds();
        let y = bounds.center().y;
        w.drag(
            gpui_kit::point(bounds.origin.x + gpui_kit::px(1.), y),
            gpui_kit::point(bounds.origin.x + bounds.size.width - gpui_kit::px(1.), y),
            cx,
        );
        assert!(!gpui_kit::base::TextSelection::selected_text(w, cx).contains("classified"));
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ReactionsReady {
                    token: 101,
                    chat_id: 11,
                    message_id: 1,
                    choices: vec![ReactionChoice {
                        emoji: "👍".into(),
                        operation: Add,
                    }],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("reaction-Add-👍").visible());
        // Same raw UTF-8 content, new entity boundaries: stale picker cannot act.
        m.formatting = TextFormatting::Styled(vec![TextSpan {
            range: 7..23,
            kind: TextKind::Spoiler,
        }]);
        app.update(cx, |ui, cx| ui.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("reaction-Add-👍").is_none());
        assert!(
            w.try_find("reaction-excerpt").is_none(),
            "an old preview cannot retain newly hidden words"
        );
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("close-reactions", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelReactions { token: 101 })
    ));
    assert!(rx.try_recv().is_err());
}

#[path = "privacy_ui_tests.rs"]
mod privacy_ui_tests;

#[path = "privacy_visual.rs"]
mod privacy_visual;
fn primary_modifier(cx: &mut TestAppContext) -> &'static str {
    if cx.update(|cx| cx.platform_info().is_mac()) {
        "cmd"
    } else {
        "ctrl"
    }
}

#[gpui_kit::test]
fn app_shortcuts_preserve_draft_and_repeat_find_without_reset(cx: &mut TestAppContext) {
    use crate::discovery::SearchScope;
    let modifier = primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(720.)));
    visual.simulate_input("unsent draft");
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.searching(SearchScope::Messages(11)));
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.conversation.draft(11), "unsent draft");
    });
    assert!(rx.try_recv().is_err(), "Search opens without submitting");
    visual.simulate_input("needle");
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert_eq!(v.search_input.read(cx).value().as_ref(), "needle");
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err(), "Repeated find preserves query");
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.search.is_none());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "unsent draft");
    });
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes(&format!("{modifier}-shift-f"));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.searching(SearchScope::Chats));
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.search.is_none());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn compact_shortcuts_mount_the_right_pane_and_restore_search_origin(cx: &mut TestAppContext) {
    use crate::discovery::SearchScope;
    let modifier = primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("back-chats").visible());
        assert!(!app.read(cx).show_inbox);
    });
    visual.simulate_input("draft");
    visual.simulate_keystrokes(&format!("{modifier}-shift-f"));
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(v.show_inbox && v.discovery.searching(SearchScope::Chats));
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
        assert!(w.find("close-chat-search").visible());
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(!v.show_inbox && v.discovery.search.is_none());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "draft");
    });
    visual.simulate_keystrokes("f6");
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(v.show_inbox);
        assert!(v.navigation.inbox.contains_focused(w, cx));
        assert_eq!(v.conversation.chat_id, Some(11));
    });
    assert!(rx.try_recv().is_err(), "Focus change does not reopen chat");
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.show_inbox && v.discovery.searching(SearchScope::Chats));
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
    });
    visual.simulate_keystrokes("escape f6");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(!v.show_inbox);
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "draft");
        // The transcript has its own keyboard focus; Escape returns to Chats
        // without closing the open conversation or clearing its draft.
        v.reading_focus.clone().focus(w, cx);
    });
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.show_inbox);
        assert!(v.navigation.inbox.contains_focused(w, cx));
        assert_eq!(v.conversation.draft(11), "draft");
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn shortcut_modal_focus_and_contacts_dismissal_remain_native(cx: &mut TestAppContext) {
    use telegram_core::contact::ContactCommand as C;
    let modifier = primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("saved draft");
    visual.simulate_keystrokes(&format!("{modifier}-n"));
    let Ok(Command::Contacts(C::Browse { generation, query })) = rx.try_recv() else {
        panic!("Contacts shortcut should open a picker")
    };
    assert_eq!(query, "");
    visual.update(|w, cx| assert!(w.has_active_dialog(cx)));
    visual.simulate_keystrokes(&format!("{modifier}-f {modifier}-shift-f f6 f1"));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        assert!(w.has_active_dialog(cx));
        let v = app.read(cx);
        assert!(v.discovery.search.is_none());
        assert_eq!(v.conversation.draft(11), "saved draft");
    });
    visual.simulate_keystrokes("escape");
    assert!(
        matches!(rx.try_recv(),Ok(Command::Contacts(C::Dismiss{generation:g})) if g==generation)
    );
    visual.update(|w, cx| {
        assert!(!w.has_active_dialog(cx));
        let v = app.read(cx);
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
    });
    visual.simulate_keystrokes("f1");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
        assert!(w.find("close-shortcut-help").visible());
        for ix in 0..6usize {
            let row = w.find(("shortcut-row", ix));
            assert!(row.visible());
            assert!(row.label().is_some_and(|text| text.contains(": ")));
        }
        w.click("close-shortcut-help", cx);
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        assert!(!w.has_active_dialog(cx));
        let v = app.read(cx);
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(v.composer.read(cx).value().as_ref(), "saved draft");
    });
}

#[gpui_kit::test]
fn workspace_escape_does_not_steal_native_ime_or_composer_input(cx: &mut TestAppContext) {
    use crate::discovery::SearchScope;
    use gpui_kit::EntityInputHandler as _;
    let modifier = primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
                assert!(s.is_composing());
            })
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.search.is_none());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(!v.composer.read(cx).is_composing());
        assert_eq!(v.composer.read(cx).value().as_ref(), "draftあ");
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.searching(SearchScope::Messages(11)));
        v.search_input.clone().update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
            assert!(s.is_composing());
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(
            v.discovery.searching(SearchScope::Messages(11)),
            "Marked Enter only commits IME"
        );
        assert!(!v.search_input.read(cx).is_composing());
        assert_eq!(v.search_input.read(cx).value().as_ref(), "あ");
        v.search_input.clone().update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "い", Some(1..1), w, cx)
        });
        w.render_frame(cx);
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(
            v.discovery.searching(SearchScope::Messages(11)),
            "First Escape belongs to IME"
        );
        assert!(!v.search_input.read(cx).is_composing());
        assert!(v.search_input.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.discovery.search.is_none());
        assert_eq!(v.composer.read(cx).value().as_ref(), "draftあ");
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn marked_composer_enter_commits_without_sending_or_inserting_newline(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler as _;
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("word");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx)
            })
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "An IME accept gesture must not send"
    );
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(!v.composer.read(cx).is_composing());
        assert_eq!(v.composer.read(cx).value().as_ref(), "wordあ");
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
    });
    visual.simulate_keystrokes("enter");
    assert!(matches!(rx.try_recv(),Ok(Command::SendText{chat_id:11,text}) if text=="wordあ"));
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn explicit_jpeg_photo_review_permission_cancel_preview_and_send(cx: &mut TestAppContext) {
    use crate::photo_viewer::fixtures::Fixture;
    use telegram_core::media::MediaKind;
    let fixture = Fixture::new();
    let jpg = fixture.jpeg_selection();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep this separate draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_send_document = Some(true);
            c.can_send_photo = Some(false);
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert_ne!(w.find("choose-document").disabled(), Some(true));
        assert_eq!(w.find("choose-photo").disabled(), Some(true));
        w.click("choose-photo", cx);
        w.click("cancel-attachment-type", cx);
    });
    assert!(!cx.did_prompt_for_paths());
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_send_document = Some(false);
            c.can_send_photo = Some(true);
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert_eq!(w.find("choose-document").disabled(), Some(true));
        assert_ne!(w.find("choose-photo").disabled(), Some(true));
        w.click("choose-photo", cx);
    });
    cx.simulate_path_prompt_response(|o| {
        assert!(o.files && !o.multiple && !o.directories);
        Some(vec![jpg.clone()])
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("selected-photo-preview").visible());
        assert!(w.find("send-photo").visible());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this separate draft"
        );
        w.click("remove-photo", cx);
        assert!(!app.read(cx).attachments.reviewing(11));
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| Some(vec![jpg]));
    cx.run_until_parked();
    visual.simulate_input("A separate photo caption");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Caption Enter is not upload consent"
    );
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Reviewed caption");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("send-photo", cx);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this separate draft"
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SendPhoto{chat_id:11,attachment,caption})if attachment.media_kind()==MediaKind::Photo&&caption=="Reviewed caption")
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Sent { chat_id: 11 }, w, cx));
        assert!(!app.read(cx).attachments.reviewing(11));
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Keep this separate draft"
        );
    });
}
#[cfg(unix)]
#[gpui_kit::test]
fn photo_picker_rejects_non_jpeg_and_reviews_never_send_after_rights_revocation(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let non = fixture.non_jpeg_selection();
    let jpg = fixture.jpeg_selection();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| Some(vec![non]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(!app.read(cx).attachments.reviewing(11));
        assert!(
            app.read(cx)
                .document_error(11)
                .is_some_and(|reason| reason.contains("JPEG"))
        );
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| Some(vec![jpg]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_send_photo = Some(false);
            c.can_send_document = Some(true);
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        assert_eq!(w.find("send-photo").disabled(), Some(true));
        w.click("send-photo", cx);
        w.click("remove-photo", cx);
        assert!(!app.read(cx).attachments.reviewing(11));
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn attachment_picker_late_result_and_review_cannot_cover_settings(cx: &mut TestAppContext) {
    use crate::photo_viewer::fixtures::Fixture;
    use telegram_core::settings::SettingsCommand as C;
    let fixture = Fixture::new();
    let jpeg = fixture.jpeg_selection();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-photo", cx);
    });
    assert!(cx.did_prompt_for_paths());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        assert!(app.read(cx).settings.visible());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Browse { .. }))
    ));
    cx.simulate_path_prompt_response(|_| Some(vec![jpeg.clone()]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).settings.visible());
        assert!(!app.read(cx).attachments.reviewing(11));
        assert!(w.try_find("selected-photo-preview").is_none());
        app.update(cx, |v, cx| v.close_settings_view(w, cx, true));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Dismiss { .. }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.review_photo_fixture(11, jpeg, w, cx).unwrap();
            v.show_settings(w, cx);
            assert!(v.settings.visible());
            v.send_photo(11, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find("send-photo").is_none());
        assert!(
            app.read(cx).attachments.reviewing(11),
            "returning to chat preserves the independent review"
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Browse { .. }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "hidden review must not issue photo upload"
    );
}
#[cfg(unix)]
#[gpui_kit::test]
fn active_forward_and_reaction_dialogs_block_attachment_picker_and_review(cx: &mut TestAppContext) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let jpeg = fixture.jpeg_selection();
    let (app, mut visual, rx) = active(cx);
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.forwarding.active());
            v.choose_document(11, w, cx);
            assert!(v.review_photo_fixture(11, jpeg.clone(), w, cx).is_err());
            assert!(!v.attachments.reviewing(11));
        });
    });
    assert!(!cx.did_prompt_for_paths());
    assert!(rx.try_recv().is_err());
    let (app, mut visual, rx) = active(cx);
    open_reaction_actions(&app, &mut visual, &rx, 1, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.reactions.active());
            v.choose_document(11, w, cx);
            assert!(v.review_photo_fixture(11, jpeg, w, cx).is_err());
            assert!(!v.attachments.reviewing(11));
        });
    });
    assert!(!cx.did_prompt_for_paths());
    assert!(rx.try_recv().is_err());
}

fn fixture_topic(
    chat: i64,
    id: i32,
    title: &str,
    closed: bool,
    unread: i32,
) -> telegram_core::forum::ForumTopic {
    telegram_core::forum::ForumTopic {
        key: telegram_core::forum::ConversationKey::forum(chat, id),
        title: title.into(),
        order: 100 - id as i64,
        is_general: id == 1,
        closed,
        hidden: false,
        pinned: false,
        unread_count: unread,
        last_message: "Topic preview".into(),
    }
}
#[gpui_kit::test]
fn forum_controls_show_separate_read_only_topic_without_discarding_normal_draft(
    cx: &mut TestAppContext,
) {
    use telegram_core::forum::{ConversationKey as K, ForumCommand as C, ForumEvent as E};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum, chat(22, true)]), w, cx);
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Keep ordinary chat draft");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("open-forum", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::Browse{chat_id:11,generation:1,query})) if query.is_empty())
    );
    let rows = vec![
        fixture_topic(11, 1, "General", false, 5),
        fixture_topic(11, 2, "Closed discussion", true, 2),
    ];
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.forum_view.active());
            assert_eq!(v.conversation.draft(11), "Keep ordinary chat draft");
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: rows,
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("send-message").is_none());
        assert!(w.try_find("attach-document").is_none());
        assert!(w.find(("forum-topic", 2u64)).visible());
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::Select{key:k,directory_generation:1,generation:2})) if k==key)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // A different scope and an unrelated generation cannot replace General.
            v.receive(
                Event::Forum(E::History {
                    key: K::forum(11, 2),
                    generation: 2,
                    messages: vec![Message {
                        id: 50,
                        ..message()
                    }],
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            assert!(v.forum_view.topic.as_ref().unwrap().messages.is_empty());
            v.receive(
                Event::Forum(E::History {
                    key,
                    generation: 1,
                    messages: vec![Message {
                        id: 51,
                        ..message()
                    }],
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            assert!(v.forum_view.topic.as_ref().unwrap().messages.is_empty());
            let mut m = message();
            m.id = 55;
            m.text = "General message".into();
            v.receive(
                Event::Forum(E::History {
                    key,
                    generation: 2,
                    messages: vec![m],
                    has_more: true,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            assert_eq!(
                v.conversation.messages[0].id, 1,
                "normal transcript retained"
            );
            assert_eq!(v.forum_view.topic.as_ref().unwrap().messages[0].id, 55);
        });
        w.render_frame(cx);
        assert!(w.find(("forum-body", 55u64)).visible());
        assert!(w.try_find(("actions", 55u64)).is_none());
        assert!(w.try_find("chat-actions").is_none());
        assert!(w.try_find("send-message").is_none());
        assert!(w.try_find("attach-document").is_none());
        w.click("forum-earlier", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::Earlier{key:k,generation:2,from_message_id:55})) if k==key)
    );
    visual.update(|w, cx| w.click("forum-back-topics", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::BackToTopics{key:k,generation:2})) if k==key)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("forum-back-chat", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(C::Close {
            chat_id: 11,
            directory_generation: 1
        }))
    ));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("send-message").visible());
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Keep ordinary chat draft"
        );
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn forum_topic_search_and_paging_are_explicit_and_generation_bound(cx: &mut TestAppContext) {
    use telegram_core::forum::{ForumCommand as C, ForumCursor, ForumEvent as E};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum]), w, cx);
        });
        w.render_frame(cx);
        w.click("open-forum", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(C::Browse { generation: 1, .. }))
    ));
    visual.simulate_input("work");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("forum-search", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::Browse{generation:2,query,..})) if query=="work")
    );
    let next = ForumCursor {
        date: 12,
        message_id: 0,
        topic_id: 2,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![fixture_topic(11, 1, "Stale", false, 3)],
                    next: Some(next),
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find(("forum-topic", 1u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 2,
                    topics: vec![fixture_topic(11, 2, "Work", false, 5)],
                    next: Some(next),
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("forum-more", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::More{chat_id:11,generation:2,cursor})) if cursor==next)
    );
    assert!(rx.try_recv().is_err());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "forum_visual.rs"]
mod forum_visual;

#[gpui_kit::test]
fn forum_focus_ime_settings_and_back_never_activate_hidden_chat_controls(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler as _;
    use telegram_core::{
        forum::{ConversationKey as K, ForumCommand as F, ForumEvent as E},
        settings::SettingsCommand as S,
    };
    let modifier = primary_modifier(cx);
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Keep this ordinary draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum, chat(22, true)]), w, cx);
        });
        w.render_frame(cx);
        w.click("open-forum", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Browse { generation: 1, .. }))
    ));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.navigation.conversation.contains_focused(w, cx));
        assert!(v.forum_query.read(cx).focus_handle(cx).is_focused(w));
        v.forum_query.clone().update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
            assert!(s.is_composing());
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Marked Enter is not a topic search submission"
    );
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(!v.forum_query.read(cx).is_composing());
        assert_eq!(v.forum_query.read(cx).value().as_ref(), "あ");
        assert!(v.forum_query.read(cx).focus_handle(cx).is_focused(w));
    });
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(F::Browse{generation:2,query,..}))if query=="あ")
    );
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 2,
                    topics: vec![fixture_topic(11, 1, "General", false, 4)],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Forum(F::Select{key:k,generation:3,..}))if k==key));
    visual.simulate_keystrokes("f6");
    visual.update(|w, cx| {
        assert!(app.read(cx).navigation.inbox.contains_focused(w, cx));
    });
    visual.simulate_keystrokes("f6");
    visual.simulate_keystrokes(&format!("{modifier}-f enter"));
    assert!(
        rx.try_recv().is_err(),
        "Hidden ordinary search/composer not active in topic"
    );
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.reading_focus.is_focused(w));
        assert!(v.discovery.search.is_none());
        assert!(!v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert!(w.try_find("send-message").is_none());
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    visual.simulate_keystrokes(&format!("{modifier}-f enter f6"));
    assert!(rx.try_recv().is_err());
    // Notifications are an account-level setting, not a normal-chat action.
    // Opt in while an actual forum topic is retained behind Settings, then
    // withdraw before going back. This cannot send or change the forum draft.
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
    });
    let Ok(Command::DesktopNotifications {
        generation: notification_enable,
        enabled: true,
    }) = rx.try_recv()
    else {
        panic!("account notification opt-in must work from the retained forum");
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            use telegram_core::notification::{Entry, Update};
            v.receive(
                Event::DesktopNotificationConfig {
                    generation: notification_enable,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            );
            v.receive(
                Event::DesktopNotification(Update::Group {
                    group_id: 1,
                    chat_id: 22,
                    settings_chat_id: 22,
                    total_count: 1,
                    alert: true,
                    added: vec![Entry {
                        id: 1,
                        date: i32::try_from(jiff::Timestamp::now().as_second()).unwrap() + 1,
                        message_id: Some(55),
                    }],
                    removed: vec![],
                }),
                w,
                cx,
            );
            assert!(v.notifications.sent_fixture().is_some());
            assert!(v.forum_view.active() && v.forum_view.topic.is_some());
        });
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
        assert!(app.read(cx).notifications.sent_fixture().is_none());
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    let Ok(Command::DesktopNotifications {
        generation: notification_disable,
        enabled: false,
    }) = rx.try_recv()
    else {
        panic!("explicit disable");
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::DesktopNotificationConfig {
                    generation: notification_disable,
                    enabled: false,
                    result: Ok(()),
                },
                w,
                cx,
            )
        })
    });
    assert!(rx.try_recv().is_err());

    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::History {
                    key,
                    generation: 3,
                    messages: vec![Message {
                        id: 55,
                        ..message()
                    }],
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            )
        });
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(v.reading_focus.is_focused(w));
        assert!(w.find(("forum-body", 55u64)).visible());
        assert_eq!(v.conversation.draft(11), "Keep this ordinary draft");
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    visual.simulate_keystrokes("escape");
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(F::BackToTopics{key:k,generation:3}))if k==key)
    );
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(v.forum_view.topic.is_none());
        assert!(v.navigation.conversation.contains_focused(w, cx));
    });
    visual.simulate_keystrokes("escape");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Close {
            chat_id: 11,
            directory_generation: 2
        }))
    ));
    visual.update(|w, cx| {
        let v = app.read(cx);
        assert!(!v.forum_view.active());
        assert!(v.composer.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(
            v.composer.read(cx).value().as_ref(),
            "Keep this ordinary draft"
        );
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn forum_retains_ordinary_photo_review_but_blocks_upload_and_cancels_scope_on_signout(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::Fixture;
    use telegram_core::forum::{ConversationKey as K, ForumCommand as F, ForumEvent as E};
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Ordinary photo draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum]), w, cx);
            v.review_photo_fixture(11, fixture.jpeg_selection(), w, cx)
                .unwrap();
        });
        w.render_frame(cx);
        assert!(w.find("send-photo").visible());
        w.click("open-forum", cx);
        w.render_frame(cx);
        assert!(w.try_find("send-photo").is_none());
        app.update(cx, |v, cx| {
            assert!(v.attachments.reviewing(11));
            v.send_photo(11, cx);
            v.send_text(cx);
        });
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Browse { generation: 1, .. }))
    ));
    assert!(rx.try_recv().is_err());
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![fixture_topic(11, 1, "General", false, 4)],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Select { generation: 2, .. }))
    ));
    visual.update(|w, cx| {
        w.render_frame(cx);
        app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
        w.render_frame(cx);
        w.click("confirm-signout", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::SignOut)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(!v.forum_view.active());
            v.receive(
                Event::Forum(E::History {
                    key,
                    generation: 2,
                    messages: vec![Message {
                        id: 88,
                        ..message()
                    }],
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            v.receive(
                Event::SignOutResult(Err("Rejected by Telegram".into())),
                w,
                cx,
            );
            assert!(!v.forum_view.active());
            assert!(
                v.attachments.reviewing(11),
                "Failed sign-out does not discard unsent photo"
            );
            assert_eq!(v.conversation.draft(11), "Ordinary photo draft");
        });
        w.render_frame(cx);
        assert!(w.find("send-photo").visible());
        assert!(w.try_find(("forum-body", 88u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}

fn poll_fixture(multi: bool, revision: u64) -> Message {
    use telegram_core::{Poll, PollOption};
    let mut m = message();
    m.is_text = false;
    m.text = "Poll".into();
    m.poll = Some(Poll {
        can_get_voters: false,
        id: "poll-fixture".into(),
        revision,
        question: "When should we meet?".into(),
        description: None,
        options: vec![
            PollOption {
                id: "morning".into(),
                text: "Morning".into(),
                is_chosen: Some(false),
                voter_count: None,
                vote_percentage: None,
                is_correct: None,
            },
            PollOption {
                id: "evening".into(),
                text: "Evening".into(),
                is_chosen: Some(false),
                voter_count: None,
                vote_percentage: None,
                is_correct: None,
            },
        ],
        is_anonymous: true,
        is_quiz: false,
        allows_multiple_answers: multi,
        allows_revoting: true,
        is_closed: false,
        pending: false,
        can_see_results: false,
        total_voter_count: None,
        explanation: None,
        restriction: None,
        can_vote: true,
        can_change: false,
        can_retract: false,
        may_request_stop: false,
    });
    m
}

#[gpui_kit::test]
fn single_poll_requires_explicit_vote_and_authoritative_result(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    let mut m = poll_fixture(false, 41);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert_eq!(
            w.find(("poll-question", 1u64)).value(),
            Some("When should we meet?")
        );
        assert!(w.try_find("poll-result-1-morning").is_none());
        w.click(("poll-vote", 1u64), cx);
        w.click("poll-option-1-morning", cx);
    });
    assert!(rx.try_recv().is_err(), "selection alone cannot submit");
    visual.update(|w, cx| w.click(("poll-vote", 1u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::SubmitPollVote{chat_id:11,message_id:1,poll_id,revision:41,option_ids}) if poll_id=="poll-fixture"&&option_ids==["morning"])
    );
    visual.update(|w, cx| {
        let mut native_pending = m.clone();
        native_pending.poll.as_mut().unwrap().pending = true;
        app.update(cx, |ui, cx| {
            ui.receive(Event::Message(native_pending), w, cx);
            ui.receive(
                Event::PollVoteResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "another-poll".into(),
                    revision: 41,
                    result: Err("Stale result".into()),
                },
                w,
                cx,
            );
            ui.receive(
                Event::PollVoteResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 41,
                    result: Ok(()),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 1u64)).visible());
        assert_eq!(
            app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .options[0]
                .is_chosen,
            Some(false)
        );
        assert!(w.try_find("poll-result-1-morning").is_none());
        w.click(("poll-vote", 1u64), cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "ack and pending cannot produce a duplicate"
    );
    let p = m.poll.as_mut().unwrap();
    p.revision = 42;
    p.can_vote = false;
    p.can_change = true;
    p.can_retract = true;
    p.can_see_results = true;
    p.total_voter_count = Some(5);
    p.options[0].is_chosen = Some(true);
    p.options[0].voter_count = Some(3);
    p.options[0].vote_percentage = Some(60);
    p.options[1].voter_count = Some(2);
    p.options[1].vote_percentage = Some(40);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("poll-pending", 1u64)).is_none());
        assert!(w.find("poll-result-1-morning").visible());
        assert!(w.find(("poll-change", 1u64)).visible());
        w.click(("poll-change", 1u64), cx);
        w.click("poll-option-1-evening", cx);
    });
    assert!(rx.try_recv().is_err(), "change remains a local draft");
    visual.update(|w, cx| w.click(("poll-vote", 1u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::SubmitPollVote{chat_id:11,message_id:1,revision:42,option_ids,..}) if option_ids==["evening"])
    );
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::PollVoteResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 42,
                    result: Err("Voting temporarily unavailable".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("poll-error", 1u64)).visible());
        assert_eq!(
            app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .options[0]
                .is_chosen,
            Some(true)
        );
        w.click(("poll-cancel-draft", 1u64), cx);
        w.click(("poll-retract", 1u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SubmitPollVote{chat_id:11,message_id:1,revision:42,option_ids,..}) if option_ids.is_empty())
    );
    // Native Ok plus a fresh same-revision snapshot can leave the vote
    // unchanged. Unlock only after the native pending phase actually settles.
    visual.update(|w, cx| {
        let mut pending = m.clone();
        pending.poll.as_mut().unwrap().pending = true;
        app.update(cx, |ui, cx| {
            ui.receive(Event::Message(pending), w, cx);
            ui.receive(
                Event::PollVoteResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 42,
                    result: Ok(()),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 1u64)).visible());
        app.update(cx, |ui, cx| ui.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("poll-pending", 1u64)).is_none());
        assert_eq!(
            app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .options[0]
                .is_chosen,
            Some(true)
        );
        assert!(w.find(("poll-retract", 1u64)).visible());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn multiple_poll_local_drafts_survive_actual_count_updates_but_not_new_revision(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    let mut m = poll_fixture(true, 61);
    let p = m.poll.as_mut().unwrap();
    p.can_see_results = true;
    p.options[0].voter_count = Some(1);
    p.options[0].vote_percentage = Some(50);
    p.options[1].voter_count = Some(1);
    p.options[1].vote_percentage = Some(50);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        w.click("poll-option-1-morning", cx);
        w.click("poll-option-1-evening", cx);
    });
    assert!(rx.try_recv().is_err());
    m.poll.as_mut().unwrap().options[0].voter_count = Some(2);
    m.poll.as_mut().unwrap().options[0].vote_percentage = Some(100);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.find("poll-result-1-morning").visible());
        w.click(("poll-vote", 1u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SubmitPollVote{chat_id:11,message_id:1,revision:61,option_ids,..}) if option_ids==["morning","evening"])
    );
    // Terminal preflight failure consumes the pending submission but preserves
    // exact choices until a genuinely changed poll arrives.
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::PollVoteResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 61,
                    result: Err("Poll changed".into()),
                },
                w,
                cx,
            )
        });
        m.poll.as_mut().unwrap().revision = 62;
        m.poll.as_mut().unwrap().question = "Which time works?".into();
        m.poll.as_mut().unwrap().options.reverse();
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        w.click(("poll-vote", 1u64), cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "stale draft cannot be reused after reordering"
    );
    visual.update(|w, cx| {
        w.click("poll-option-1-evening", cx);
        w.click(("poll-vote", 1u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SubmitPollVote{chat_id:11,message_id:1,revision:62,option_ids,..}) if option_ids==["evening"])
    );
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn closed_quiz_and_hidden_results_never_offer_unavailable_actions(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    let mut m = poll_fixture(false, 81);
    let p = m.poll.as_mut().unwrap();
    p.is_quiz = true;
    p.is_closed = true;
    p.can_vote = false;
    p.can_change = false;
    p.can_retract = false;
    // Even if malformed data were to include result detail before disclosure,
    // the presentation must not render it.
    p.can_see_results = false;
    p.explanation = Some("Unrevealed explanation".into());
    p.options[0].is_correct = Some(true);
    p.options[0].vote_percentage = Some(99);
    p.options[0].voter_count = Some(99);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
        assert!(w.try_find(("poll-change", 1u64)).is_none());
        assert!(w.try_find("poll-option-1-morning").is_none());
        assert!(w.try_find("poll-result-1-morning").is_none());
        assert!(w.try_find(("poll-explanation", 1u64)).is_none());
    });
    m.poll.as_mut().unwrap().can_see_results = true;
    m.poll.as_mut().unwrap().revision = 82;
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert!(w.find("poll-result-1-morning").visible());
        assert!(w.find(("poll-explanation", 1u64)).visible());
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
    });
    let p = m.poll.as_mut().unwrap();
    p.revision = 83;
    p.is_closed = false;
    p.is_quiz = false;
    p.can_see_results = false;
    p.restriction = Some("Voting isn't available for you in this poll.".into());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("poll-option-1-morning").is_none());
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
        assert!(w.try_find(("poll-retract", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn poll_drafts_and_pending_votes_respect_modal_settings_and_forum_scopes(cx: &mut TestAppContext) {
    use crate::message_actions::Target;
    use telegram_core::{
        forum::{ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as O},
        settings::SettingsCommand as S,
    };
    let (app, mut visual, rx) = active(cx);
    let mut m = poll_fixture(false, 101);
    let target = Target::of(&m);
    let stale_command = || Command::SubmitPollVote {
        chat_id: 11,
        message_id: 1,
        poll_id: "poll-fixture".into(),
        revision: 101,
        option_ids: vec!["morning".into()],
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum]), w, cx);
            v.receive(Event::Message(m.clone()), w, cx);
        });
        w.render_frame(cx);
        w.click("poll-option-1-morning", cx);
        assert!(rx.try_recv().is_err(), "only a local draft");
        app.update(cx, |v, cx| v.show_shortcut_help(w, cx));
        w.render_frame(cx);
        assert!(w.find("close-shortcut-help").visible());
        // Simulate a stale callback, not simply a click on an inaccessible control.
        app.update(cx, |v, cx| v.submit_poll_fixture(target, w, cx));
        assert!(rx.try_recv().is_err(), "modal blocks stale vote callbacks");
        w.click("close-shortcut-help", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
        assert!(w.try_find("poll-option-1-morning").is_none());
        app.update(cx, |v, cx| {
            v.select_poll_visual_fixture(target, "morning", w, cx);
            v.submit_poll_fixture(target, w, cx);
            assert!(!v.command(stale_command(), cx));
        });
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("back-settings", cx);
        w.render_frame(cx);
        w.click(("poll-vote", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "Settings cleared unsubmitted selection"
    );
    visual.update(|w, cx| {
        w.click("poll-option-1-evening", cx);
        w.click(("poll-vote", 1u64), cx);
        let mut p = m.clone();
        p.poll.as_mut().unwrap().pending = true;
        app.update(cx, |v, cx| v.receive(Event::Message(p), w, cx));
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 1u64)).visible());
        w.click("open-forum", cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::SubmitPollVote { revision: 101, option_ids, .. }) if option_ids==["evening"])
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Browse { generation: 1, .. }))
    ));
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![fixture_topic(11, 1, "General", false, 1)],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            );
            assert!(!v.command(stale_command(), cx));
        });
        w.render_frame(cx);
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::Forum(F::Select { key:k, generation:2,.. })) if k==key)
    );
    visual.update(|w, cx| {
        // Defensive projection with the same identity as the retained ordinary
        // message, despite forum's real backend clearing Poll entirely.
        let mut topic = poll_fixture(false, 101);
        let p = topic.poll.as_mut().unwrap();
        p.is_quiz = true;
        p.question = "Public [Spoiler]".into();
        p.explanation = Some("Never disclose".into());
        p.options[0].is_correct = Some(true);
        p.can_see_results = true;
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::History {
                    key,
                    generation: 2,
                    messages: vec![topic],
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            v.select_poll_visual_fixture(target, "morning", w, cx);
            v.submit_poll_fixture(target, w, cx);
            assert!(!v.command(stale_command(), cx));
            v.receive(
                Event::Forum(E::WriteAccess {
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
        assert!(w.find("send-topic-message").visible());
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
    });
    visual.simulate_input("Independent topic text");
    visual.simulate_keystrokes("enter");
    let Ok(Command::Forum(F::SendText {
        key: k,
        generation: 2,
        operation,
        draft_revision,
        text,
    })) = rx.try_recv()
    else {
        panic!("topic send while vote pending")
    };
    assert_eq!(k, key);
    assert_eq!(text, "Independent topic text");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // The native ordinary vote can settle while the scoped send is pending.
            v.receive(
                Event::PollVoteResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 101,
                    result: Ok(()),
                },
                w,
                cx,
            );
            let p = m.poll.as_mut().unwrap();
            p.revision = 102;
            p.can_vote = false;
            p.can_change = true;
            p.options[1].is_chosen = Some(true);
            v.receive(Event::Message(m.clone()), w, cx);
        });
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(
            v.forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(w),
            "pending vote never moves focus from topic editor"
        );
        assert!(
            v.forum_view.chat_busy(11),
            "poll completion cannot settle topic send"
        );
        assert_eq!(v.forum_view.draft(key), "Independent topic text");
        assert_eq!(w.find("send-topic-message").disabled(), Some(true));
        assert_eq!(
            w.find(("forum-body", 1u64)).value(),
            Some("Quiz: Public [Spoiler]")
        );
        assert!(w.try_find(("poll-question", 1u64)).is_none());
        assert!(w.try_find(("poll-explanation", 1u64)).is_none());
        assert!(w.try_find(("poll-change", 1u64)).is_none());
        assert!(w.try_find("poll-option-1-morning").is_none());
        assert!(w.try_find("poll-result-1-morning").is_none());
        assert!(w.try_find("send-message").is_none());
        w.click("forum-back-topics", cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::Forum(F::BackToTopics { key:k,generation:2 })) if k==key)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("forum-back-chat", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Close {
            chat_id: 11,
            directory_generation: 1
        }))
    ));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(("poll-pending", 1u64)).is_none());
        assert!(app.read(cx).forum_view.chat_busy(11));
        assert_eq!(w.find("send-message").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::SendResult {
                    key,
                    operation,
                    draft_revision,
                    outcome: O::Delivered { message_id: 55 },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).forum_view.chat_busy(11));
        assert_eq!(app.read(cx).forum_view.draft(key), "");
        assert!(
            w.find(("poll-change", 1u64)).visible(),
            "native completion restored actual chosen state"
        );
        assert_eq!(
            app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .options[1]
                .is_chosen,
            Some(true)
        );
        assert!(w.try_find("poll-option-1-morning").is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[path = "polls_visual.rs"]
mod polls_visual;

#[path = "blocked_ui_tests.rs"]
mod blocked_ui_tests;
#[path = "typing_ui_tests.rs"]
mod typing_ui_tests;

#[path = "blocked_visual.rs"]
mod blocked_visual;

fn enter_writable_forum(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    use telegram_core::forum::{ForumCommand as F, ForumEvent as E};
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Ordinary chat draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum]), w, cx);
        });
        w.render_frame(cx);
        w.click("open-forum", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Browse { generation: 1, .. }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![
                        fixture_topic(11, 1, "General", false, 4),
                        fixture_topic(11, 2, "Closed", true, 0),
                        fixture_topic(11, 3, "Work", false, 2),
                    ],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Select { generation: 2, .. }))
    ));
    (app, visual, rx)
}

#[gpui_kit::test]
fn scoped_topic_drafts_and_native_send_events_never_clear_another_or_newer_draft(
    cx: &mut TestAppContext,
) {
    use telegram_core::forum::{
        ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as O,
    };
    let (app, mut visual, rx) = enter_writable_forum(cx);
    let general = K::forum(11, 1);
    let work = K::forum(11, 3);
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            w.try_find("send-topic-message").is_none(),
            "No writable guess from cached chat text permission"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: work,
                    generation: 2,
                    allowed: true,
                }),
                w,
                cx,
            );
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: general,
                    generation: 1,
                    allowed: true,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("send-topic-message").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: general,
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
        assert!(w.find("send-topic-message").visible());
        assert_eq!(w.find("send-topic-message").disabled(), Some(true));
    });
    visual.simulate_input("General text");
    visual.simulate_keystrokes("enter enter");
    let Ok(Command::Forum(F::SendText {
        key,
        generation: 2,
        operation: 1,
        draft_revision: r1,
        text,
    })) = rx.try_recv()
    else {
        panic!("expected exact scoped send")
    };
    assert_eq!(key, general);
    assert_eq!(text, "General text");
    assert!(r1 > 0);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("send-topic-message").disabled(), Some(true));
        assert_eq!(app.read(cx).conversation.draft(11), "Ordinary chat draft");
    });
    visual.simulate_input(" newer");
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("General text"); // same content, newer edit revision
    visual.update(|w, cx| w.click("forum-back-topics", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(F::BackToTopics{key:k,generation:2}))if k==general)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("forum-topic", 3u64), cx);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Forum(F::Select{key:k,generation:3,..}))if k==work));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: work,
                    generation: 3,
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
        assert!(w.find("send-topic-message").visible());
    });
    visual.simulate_input("Work draft");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "One in-flight send per chat across topics"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            for (key, revision) in [(work, r1), (general, r1 + 1)] {
                v.receive(
                    Event::Forum(E::SendResult {
                        key,
                        operation: 1,
                        draft_revision: revision,
                        outcome: O::Delivered { message_id: 55 },
                    }),
                    w,
                    cx,
                );
            }
            assert!(v.forum_view.chat_busy(11));
            v.receive(Event::Sent { chat_id: 11 }, w, cx);
            assert!(
                v.forum_view.chat_busy(11),
                "Ordinary event cannot clear scoped send"
            );
            v.receive(
                Event::Forum(E::SendResult {
                    key: general,
                    operation: 1,
                    draft_revision: r1,
                    outcome: O::Delivered { message_id: 55 },
                }),
                w,
                cx,
            );
            assert!(!v.forum_view.chat_busy(11));
            assert_eq!(
                v.forum_view.draft(general),
                "General text",
                "Re-entered same text has newer revision"
            );
            assert_eq!(v.forum_view.draft(work), "Work draft");
            assert_eq!(v.conversation.draft(11), "Ordinary chat draft");
        });
        w.render_frame(cx);
        assert_ne!(w.find("send-topic-message").disabled(), Some(true));
        w.click("send-topic-message", cx);
    });
    let Ok(Command::Forum(F::SendText {
        key,
        generation: 3,
        operation: 2,
        draft_revision: r2,
        text,
    })) = rx.try_recv()
    else {
        panic!("work send")
    };
    assert_eq!(key, work);
    assert_eq!(text, "Work draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::SendResult {
                    key: work,
                    operation: 2,
                    draft_revision: r2,
                    outcome: O::Failed("Telegram rejected the message.".into()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(app.read(cx).forum_view.draft(work), "Work draft");
        assert_ne!(w.find("send-topic-message").disabled(), Some(true));
        w.click("forum-back-topics", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::BackToTopics { generation: 3, .. }))
    ));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Select { generation: 4, .. }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: general,
                    generation: 4,
                    allowed: true,
                }),
                w,
                cx,
            )
        });
        let v = app.read(cx);
        assert_eq!(
            v.forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .value()
                .as_ref(),
            "General text"
        );
        w.render_frame(cx);
        w.click("forum-back-chat", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::Forum(F::Close { .. }))));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Ordinary chat draft"
        );
        assert!(w.find("send-message").visible());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn topic_editor_ime_settings_and_rights_changes_keep_exact_draft_and_explicit_send(
    cx: &mut TestAppContext,
) {
    use gpui_kit::EntityInputHandler as _;
    use telegram_core::{
        forum::{ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as O},
        privacy::PrivacyCommand,
        settings::SettingsCommand as S,
    };
    let (app, mut visual, rx) = enter_writable_forum(cx);
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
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
    visual.simulate_input("Topic draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .update(cx, |s, cx| {
                    s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
                    assert!(s.is_composing());
                })
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "First Enter only commits IME");
    visual.update(|w, cx| {
        let v = app.read(cx);
        let t = v.forum_view.topic.as_ref().unwrap();
        assert!(!t.editor.read(cx).is_composing());
        assert_eq!(t.editor.read(cx).value().as_ref(), "Topic draftあ");
        assert!(t.editor.read(cx).focus_handle(cx).is_focused(w));
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("send-topic-message").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    visual.simulate_keystrokes("enter f6");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
        w.render_frame(cx);
        assert!(w.try_find("send-topic-message").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Privacy {
            generation: 1,
            action: PrivacyCommand::Read
        }))
    ));
    visual.update(|w, cx| {
        w.click("settings-notifications-tab", cx);
        w.render_frame(cx);
        w.click("toggle-notifications", cx);
        w.render_frame(cx);
        assert!(w.try_find("send-topic-message").is_none());
    });
    let Ok(Command::DesktopNotifications {
        generation,
        enabled: true,
    }) = rx.try_recv()
    else {
        panic!("notification opt-in in account-wide Settings")
    };
    visual.update(|w, cx| {
        app.read(cx).navigation.settings.clone().focus(w, cx);
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter f6");
    assert!(
        rx.try_recv().is_err(),
        "Notifications tab never sends the hidden topic draft"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::DesktopNotificationConfig {
                    generation,
                    enabled: true,
                    result: Ok(()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key,
                    generation: 2,
                    allowed: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("send-topic-message").is_none());
        assert!(app.read(cx).reading_focus.is_focused(w));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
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
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("second");
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("enter");
    let Ok(Command::Forum(F::SendText {
        key: k,
        generation: 2,
        operation: 1,
        draft_revision: r,
        text,
    })) = rx.try_recv()
    else {
        panic!("topic text send")
    };
    assert_eq!(k, key);
    assert_eq!(text, "Topic draftあ\nsecond");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::SendResult {
                    key,
                    operation: 1,
                    draft_revision: r,
                    outcome: O::Unverified("No matching native response.".into()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.find("send-topic-message").disabled(), Some(true));
        assert_eq!(app.read(cx).forum_view.draft(key), "Topic draftあ\nsecond");
        w.click("forum-back-chat", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::Forum(F::Close { .. }))));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("send-message").disabled(), Some(true));
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Ordinary chat draft"
        );
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::SendResult {
                    key,
                    operation: 1,
                    draft_revision: r,
                    outcome: O::Delivered { message_id: 77 },
                }),
                w,
                cx,
            );
            assert_eq!(v.forum_view.draft(key), "");
            assert_eq!(v.conversation.draft(11), "Ordinary chat draft");
        });
        w.render_frame(cx);
        assert_ne!(w.find("send-message").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn closed_topics_never_mount_composer_and_session_close_rejects_late_topic_send_events(
    cx: &mut TestAppContext,
) {
    use telegram_core::forum::{
        ConversationKey as K, ForumCommand as F, ForumEvent as E, TopicSendOutcome as O,
    };
    let (app, mut visual, rx) = enter_writable_forum(cx);
    let general = K::forum(11, 1);
    let closed = K::forum(11, 2);
    visual.update(|w, cx| w.click("forum-back-topics", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::BackToTopics { .. }))
    ));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("forum-topic", 2u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(F::Select{key,generation:3,..}))if key==closed)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: closed,
                    generation: 3,
                    allowed: true,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            w.try_find("send-topic-message").is_none(),
            "Closed topic stays closed even with stale access event"
        );
        w.click("forum-back-topics", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::BackToTopics { .. }))
    ));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Select { generation: 4, .. }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
                    key: general,
                    generation: 4,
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
    visual.simulate_input("Pending account text");
    visual.simulate_keystrokes("enter");
    let Ok(Command::Forum(F::SendText {
        operation,
        draft_revision,
        ..
    })) = rx.try_recv()
    else {
        panic!("send")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
        w.render_frame(cx);
        w.click("confirm-signout", cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::SignOut)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.forum_view.chat_busy(11));
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            v.receive(
                Event::Forum(E::SendResult {
                    key: general,
                    operation,
                    draft_revision,
                    outcome: O::Delivered { message_id: 88 },
                }),
                w,
                cx,
            );
            assert!(!v.forum_view.chat_busy(11));
            assert_eq!(v.forum_view.draft(general), "");
            assert!(!v.forum_view.active());
        });
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(target_os = "linux")]
#[path = "export_ui_tests.rs"]
mod export_ui_tests;
#[cfg(unix)]
#[gpui_kit::test]
fn explicit_local_audio_controls_follow_actual_provider_state_without_receipts(
    cx: &mut TestAppContext,
) {
    use crate::audio_player::fixtures::AudioFixture;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use telegram_core::audio::{
        Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
    };
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = active(cx);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let (audio_tx, audio_rx) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |proof, file| {
                assert_eq!(file, 77);
                assert!(!proof.read_verified(file, 65536).unwrap().is_empty());
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(Playback {
                    commands: audio_tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("audio-play", 1u64)).visible());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(rx.try_recv().is_err());
        w.click(("audio-play", 1u64), cx);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        rx.try_recv().is_err(),
        "Opening audio must never send TDLib receipts or download commands"
    );
    let total = 960000;
    let target = crate::attachments::MediaTarget {
        chat: 11,
        message: 1,
        file: 77,
    };
    for (position, back_disabled, forward_disabled) in [(0, true, false), (total, false, true)] {
        events
            .try_send(E::State(PlaybackSnapshot {
                phase: P::Paused,
                position_frames: position,
                total_frames: total,
            }))
            .unwrap();
        cx.run_until_parked();
        visual.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find(("audio-back", 1u64)).disabled() == Some(true),
                back_disabled
            );
            assert_eq!(
                w.find(("audio-forward", 1u64)).disabled() == Some(true),
                forward_disabled
            );
            // Stale callbacks at either endpoint cannot send a redundant seek.
            app.update(cx, |v, cx| {
                v.seek_local_audio(target, if back_disabled { -10 } else { 10 }, w, cx)
            });
            let progress = w.find(("audio-progress", 1u64));
            assert_eq!(
                progress.label(),
                Some(if back_disabled {
                    "0:00 / 0:20"
                } else {
                    "0:20 / 0:20"
                })
            );
            assert_eq!(
                progress.numeric_value(),
                Some(if back_disabled { 0. } else { 100. })
            );
        });
        assert!(audio_rx.try_recv().is_err());
    }
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 48000,
            total_frames: total,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(app.read(cx).audio_player.phase(), Some(P::Playing));
        assert_eq!(app.read(cx).audio_player.position(), Some(48000));
        assert!(w.find(("audio-progress", 1u64)).visible());
        w.click(("audio-play", 1u64), cx);
        assert_eq!(app.read(cx).audio_player.phase(), Some(P::Playing));
    });
    assert_eq!(audio_rx.try_recv().unwrap(), A::Pause);
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Paused,
            position_frames: 96000,
            total_frames: total,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("audio-forward", 1u64), cx);
        assert_eq!(app.read(cx).audio_player.position(), Some(96000));
    });
    assert_eq!(audio_rx.try_recv().unwrap(), A::Seek(576000));
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Paused,
            position_frames: 576000,
            total_frames: total,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx)
    });
    assert_eq!(audio_rx.try_recv().unwrap(), A::Resume);
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 577000,
            total_frames: total,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("audio-stop", 1u64), cx);
        assert!(app.read(cx).audio_player.has_session());
    });
    assert_eq!(audio_rx.try_recv().unwrap(), A::Stop);
    events.try_send(E::Closed).unwrap();
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).audio_player.has_session()));
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn audio_revoke_dismisses_stale_worker_on_protection_and_chat_switch(cx: &mut TestAppContext) {
    use crate::audio_player::fixtures::AudioFixture;
    use telegram_core::audio::{
        Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
    };
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = active(cx);
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
    });
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 2000,
            total_frames: 48000,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(fixture.message(1, false)), w, cx)
        });
        assert!(!app.read(cx).audio_player.has_session());
        w.render_frame(cx);
        assert!(w.try_find(("audio-play", 1u64)).is_none());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    let _ = events.try_send(E::State(PlaybackSnapshot {
        phase: P::Playing,
        position_frames: 3000,
        total_frames: 48000,
    }));
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).audio_player.has_session()));
    assert!(rx.try_recv().is_err());
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(Event::Message(fixture.message(1, true)), w, cx);
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        assert!(!app.read(cx).audio_player.has_session());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    let _ = events.try_send(E::State(PlaybackSnapshot {
        phase: P::Playing,
        position_frames: 100,
        total_frames: 48000,
    }));
    cx.run_until_parked();
    visual.update(|_, cx| assert!(!app.read(cx).audio_player.has_session()));
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn audio_requires_a_complete_proof_and_reports_unavailable_device_without_false_play(
    cx: &mut TestAppContext,
) {
    use crate::audio_player::fixtures::AudioFixture;
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = active(cx);
    let mut missing = fixture.message(1, true);
    missing.local_media = None;
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![missing],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find(("audio-play", 1u64)).is_none());
        app.update(cx, |v, cx| {
            v.audio_player
                .set_test_provider(|_, _| Err("Audio output device unavailable.".into()));
            v.receive(Event::Message(fixture.message(1, true)), w, cx);
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
        assert_eq!(
            app.read(cx).audio_player.error(),
            Some("Audio output device unavailable.")
        );
        assert!(app.read(cx).audio_player.phase().is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn local_audio_revokes_replaced_proof_spoiler_and_account_and_keeps_native_stop_error(
    cx: &mut TestAppContext,
) {
    use crate::audio_player::fixtures::AudioFixture;
    use telegram_core::audio::{
        Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
    };
    let (a, b) = (AudioFixture::new(), AudioFixture::new());
    let (app, mut visual, rx) = active(cx);
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![a.message(1, true)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
    });
    assert_ne!(
        a.message(1, true).local_media,
        b.message(1, true).local_media
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(b.message(1, true)), w, cx)
        });
        assert!(!app.read(cx).audio_player.has_session());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    let _ = events.try_send(E::State(PlaybackSnapshot {
        phase: P::Playing,
        position_frames: 960,
        total_frames: 48000,
    }));
    cx.run_until_parked();
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, _cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            })
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
        w.render_frame(cx);
        w.click(("audio-stop", 1u64), cx);
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert!(
        !commands.is_closed(),
        "explicit stop awaits actual native result"
    );
    events
        .try_send(E::Failed("Audio device stop failed.".into()))
        .unwrap();
    events.try_send(E::Closed).unwrap();
    cx.run_until_parked();
    visual.update(|_, cx| {
        assert_eq!(
            app.read(cx).audio_player.error(),
            Some("Audio device stop failed.")
        )
    });
    let (tx, commands) = async_channel::bounded(8);
    let (_events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, _cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            })
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
        let mut spoiler = b.message(1, true);
        spoiler.media.as_mut().unwrap().spoiler = true;
        app.update(cx, |v, cx| v.receive(Event::Message(spoiler), w, cx));
        assert!(!app.read(cx).audio_player.has_session());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    let (tx, commands) = async_channel::bounded(8);
    let (_events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(Event::Message(b.message(1, true)), w, cx);
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
        app.update(cx, |v, cx| v.receive(Event::Auth(AuthStage::Closed), w, cx));
        assert!(!app.read(cx).audio_player.has_session());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn audio_never_starts_behind_modal_and_forum_scope_revokes_active_player(cx: &mut TestAppContext) {
    use crate::{attachments::MediaTarget, audio_player::fixtures::AudioFixture};
    use gpui_kit::ParentElement as _;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use telegram_core::{
        audio::{
            Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P,
            PlaybackSnapshot,
        },
        forum::{ConversationKey as K, ForumCommand as C, ForumEvent as F},
    };
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = active(cx);
    let target = MediaTarget {
        chat: 11,
        message: 1,
        file: 77,
    };
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    let calls = Arc::new(AtomicUsize::new(0));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let observed = calls.clone();
            v.audio_player.set_test_provider(move |_, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            let mut forum = chat(11, true);
            forum.forum_available = Some(true);
            v.receive(Event::Chats(vec![forum, chat(22, true)]), w, cx);
            v.receive(Event::Message(fixture.message(1, true)), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find(("audio-play", 1u64)).visible());
        w.open_dialog(cx, |d, _, _| {
            d.title("Fixture modal").child("Modal owns interaction")
        });
        app.update(cx, |v, cx| v.start_local_audio(target, w, cx));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        w.close_dialog(cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 12000,
            total_frames: 48000,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert_eq!(app.read(cx).audio_player.phase(), Some(P::Playing));
        w.render_frame(cx);
        w.click("open-forum", cx);
        assert!(!app.read(cx).audio_player.has_session());
        app.update(cx, |v, cx| v.start_local_audio(target, w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("audio-play", 1u64)).is_none());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(C::Browse {
            chat_id: 11,
            generation: 1,
            ..
        }))
    ));
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(F::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![fixture_topic(11, 1, "General", false, 0)],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(C::Select{key:k,directory_generation:1,generation:2})) if k==key)
    );
    visual.update(|w, cx| {
        // Even a malformed fixture with a local proof in topic history must
        // not mount an ordinary-chat playback control or start its worker.
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(F::History {
                    key,
                    generation: 2,
                    messages: vec![fixture.message(1, true)],
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            v.start_local_audio(target, w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find(("audio-play", 1u64)).is_none());
        assert!(!app.read(cx).audio_player.has_session());
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn audio_settings_revokes_worker_and_stale_modal_controls_cannot_seek(cx: &mut TestAppContext) {
    use crate::{attachments::MediaTarget, audio_player::fixtures::AudioFixture};
    use telegram_core::audio::{
        Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
    };
    let fixture = AudioFixture::new();
    let (app, mut visual, rx) = active(cx);
    let target = MediaTarget {
        chat: 11,
        message: 1,
        file: 77,
    };
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(16);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(Event::Message(fixture.message(1, true)), w, cx);
        });
        w.render_frame(cx);
        w.click(("audio-play", 1u64), cx);
    });
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 5000,
            total_frames: 48000,
        }))
        .unwrap();
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        assert!(!app.read(cx).audio_player.has_session());
        app.update(cx, |v, cx| {
            v.control_local_audio(target, A::Seek(10000), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("audio-play", 1u64)).is_none());
    });
    assert_eq!(commands.try_recv().unwrap(), A::Stop);
    assert!(commands.try_recv().is_err());
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(
            telegram_core::settings::SettingsCommand::Browse { .. }
        ))
    ));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn auth_transition_closes_private_forward_and_message_dialogs_before_closed(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    open_forward_actions(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ForwardReady {
                    token: 901,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).forwarding.active());
        assert!(w.find(("forward-recipient", 22u64)).visible());
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
            assert!(!v.forwarding.active());
            assert!(
                v.target_message(crate::message_actions::Target {
                    chat: 11,
                    message: 1
                })
                .is_none()
            );
            // Late native events from the prior workspace cannot remount its modal.
            v.receive(
                Event::ForwardReady {
                    token: 901,
                    source_chat_id: 11,
                    message_id: 1,
                },
                w,
                cx,
            );
            v.receive(
                Event::ForwardTargetReady {
                    token: 901,
                    source_chat_id: 11,
                    message_id: 1,
                    target_chat: chat(22, true),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        assert!(w.try_find(("forward-recipient", 22u64)).is_none());
        assert!(w.find("account-submit").visible());
        assert!(
            app.read(cx)
                .account
                .phone
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
    });
    assert!(rx.try_recv().is_err());
    // A separate message action dialog without a dedicated retained modal owner.
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click(("actions", 1u64), cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    visual.update(|w, cx| {
        assert!(w.has_active_dialog(cx));
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::SigningOut), w, cx)
        });
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
    });
}

#[cfg(unix)]
#[gpui_kit::test]
fn decoded_photo_and_pending_view_disappear_on_auth_loss_or_explicit_signout(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::Fixture;
    for decoded in [true, false] {
        let fixture = Fixture::new();
        let (app, mut visual, rx) = active(cx);
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![fixture.message(1, true, false)],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            w.click(("view-photo", 1u64), cx);
            assert!(app.read(cx).photo_viewer.viewing());
        });
        if decoded {
            cx.run_until_parked();
            visual.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.find("downloaded-photo").visible());
                app.update(cx, |v, cx| {
                    v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
                });
                w.render_frame(cx);
                assert!(!w.has_active_dialog(cx));
                assert!(w.try_find("downloaded-photo").is_none());
                assert!(w.find("account-submit").visible());
            });
            assert!(rx.try_recv().is_err());
        } else {
            visual.update(|w, cx| {
                app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
                w.render_frame(cx);
                w.click("confirm-signout", cx);
                w.render_frame(cx);
                assert!(app.read(cx).account.signout_pending);
                assert!(!w.has_active_dialog(cx));
                assert!(!app.read(cx).photo_viewer.viewing());
            });
            assert!(matches!(rx.try_recv(), Ok(Command::SignOut)));
        }
        cx.run_until_parked();
        visual.update(|w, cx| {
            w.render_frame(cx);
            assert!(!app.read(cx).photo_viewer.viewing());
            assert!(w.try_find("downloaded-photo").is_none());
            assert!(!w.has_active_dialog(cx));
        });
        assert!(rx.try_recv().is_err());
    }
}

#[cfg(unix)]
#[gpui_kit::test]
fn late_attachment_delivery_does_not_focus_hidden_composer_over_phone_login(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.review_photo_fixture(11, fixture.jpeg_selection(), w, cx)
                .unwrap();
            v.send_photo(11, cx);
        });
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SendPhoto { chat_id: 11, .. })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .account
                .phone
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        app.update(cx, |v, cx| {
            v.receive(Event::Sent { chat_id: 11 }, w, cx);
            assert!(!v.attachments.reviewing(11));
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .account
                .phone
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        assert!(w.find("account-submit").visible());
        assert!(!w.has_active_dialog(cx));
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn ready_exit_and_explicit_signout_stop_audio_worker_before_closed(cx: &mut TestAppContext) {
    use crate::audio_player::fixtures::AudioFixture;
    use telegram_core::audio::{
        Playback, PlaybackCommand as A, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
    };
    for signout in [false, true] {
        let fixture = AudioFixture::new();
        let (app, mut visual, rx) = active(cx);
        let (tx, commands) = async_channel::bounded(8);
        let (events, event_rx) = async_channel::bounded(16);
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.audio_player.set_test_provider(move |_, _| {
                    Ok(Playback {
                        commands: tx.clone(),
                        events: event_rx.clone(),
                    })
                });
                v.receive(Event::Message(fixture.message(1, true)), w, cx);
            });
            w.render_frame(cx);
            w.click(("audio-play", 1u64), cx);
        });
        events
            .try_send(E::State(PlaybackSnapshot {
                phase: P::Playing,
                position_frames: 960,
                total_frames: 48000,
            }))
            .unwrap();
        cx.run_until_parked();
        visual.update(|w, cx| {
            assert!(app.read(cx).audio_player.has_session());
            if signout {
                app.update(cx, |v, cx| v.confirm_sign_out(w, cx));
                w.render_frame(cx);
                w.click("confirm-signout", cx);
                assert!(app.read(cx).account.signout_pending);
            } else {
                app.update(cx, |v, cx| {
                    v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
                });
            }
            w.render_frame(cx);
            assert!(!app.read(cx).audio_player.has_session());
            assert!(w.try_find(("audio-play", 1u64)).is_none());
            assert!(!w.has_active_dialog(cx));
        });
        assert_eq!(commands.try_recv().unwrap(), A::Stop);
        assert!(commands.try_recv().is_err());
        // An already-queued worker status may race with Stop; it must not
        // restore the previous account's player.
        let _ = events.try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 5000,
            total_frames: 48000,
        }));
        cx.run_until_parked();
        visual.update(|_, cx| assert!(!app.read(cx).audio_player.has_session()));
        if signout {
            assert!(matches!(rx.try_recv(), Ok(Command::SignOut)));
        }
        assert!(rx.try_recv().is_err());
    }
}

fn poll_creation_chat(write: bool, allowed: Option<bool>) -> Chat {
    let mut c = chat(11, write);
    c.can_send_polls = allowed;
    c
}

fn poll_creation_ready(
    generation: u64,
    token: u64,
    max_options: usize,
    anonymous_only: bool,
) -> Event {
    Event::PollCreationReady {
        chat_id: 11,
        generation,
        result: Ok(telegram_core::PollCreationLimits {
            token,
            max_options,
            anonymous_only,
        }),
    }
}

fn open_poll_creator(w: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    w.click("attach-document", cx);
    w.render_frame(cx);
    assert!(w.find("choose-poll").visible());
    w.click("choose-poll", cx);
    w.render_frame(cx);
}

#[gpui_kit::test]
fn poll_creation_requires_native_permission_limits_and_exact_generation(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(
            w.try_find("choose-poll").is_none(),
            "unknown cannot authorize poll creation"
        );
        w.click("cancel-attachment-type", cx);
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![poll_creation_chat(true, Some(false))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(
            w.try_find("choose-poll").is_none(),
            "denied permission cannot authorize poll creation"
        );
        w.click("cancel-attachment-type", cx);
        // Poll-only sending permission must still reveal the one attachment menu.
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![poll_creation_chat(false, Some(true))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("send-message").is_none());
        open_poll_creator(w, cx);
        assert!(w.find("poll-create-loading").visible());
        assert!(w.try_find("poll-create-submit").is_none());
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(99, 10, 4, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-loading").visible());
        w.click("poll-create-cancel", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 10, 4, false), w, cx)
        });
        w.render_frame(cx);
        assert!(
            w.try_find("poll-create-question").is_none(),
            "dismissed late grant cannot reopen a form"
        );
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(2, 11, 1, true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-question").visible());
        assert!(w.find(("poll-create-option", 1u64)).visible());
        assert!(w.try_find(("poll-create-option", 2u64)).is_none());
        assert!(
            w.try_find("poll-anonymous").is_none(),
            "channel cannot offer public voting"
        );
        w.click("poll-add-option", cx);
        assert!(w.try_find(("poll-create-option", 2u64)).is_none());
        w.click("poll-create-submit", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(rx.try_recv().is_err(), "blank form cannot submit");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![poll_creation_chat(false, Some(false))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-error").visible());
        assert!(w.try_find("poll-create-submit").is_none());
        w.click("poll-create-retry", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollCreation {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(rx.try_recv().is_err(), "revoked grant cannot retry");
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("poll-create-question").is_none());
        assert!(w.try_find("attach-document").is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn native_poll_form_submits_only_explicitly_and_preserves_exact_text_draft(
    cx: &mut TestAppContext,
) {
    use gpui_kit::EntityInputHandler as _;
    use telegram_core::PollCreationOutcome as O;
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Separate ordinary text");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![poll_creation_chat(true, Some(true))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 55, 3, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-question").visible());
        w.click("poll-create-question", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.simulate_input("When should we meet?");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "question Enter is never create or ordinary message send"
    );
    visual.update(|w, cx| w.click(("poll-create-option", 1u64), cx));
    visual.simulate_input("Morning");
    visual.update(|w, cx| w.click(("poll-create-option", 2u64), cx));
    visual.simulate_input("Remove this option");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("poll-add-option", cx);
        w.render_frame(cx);
        w.click(("poll-create-option", 3u64), cx);
        let field = app.read(cx).poll_creation_input(3).unwrap();
        w.render_frame(cx);
        assert!(
            field.read(cx).focus_handle(cx).is_focused(w),
            "new answer owns native keyboard focus"
        );
        field.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "夕方", Some(2..2), w, cx);
            assert!(s.is_composing());
        });
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "marked Enter completes composition without create"
    );
    visual.update(|w, cx| {
        let field = app.read(cx).poll_creation_input(3).unwrap();
        assert!(!field.read(cx).is_composing());
        assert_eq!(field.read(cx).value().as_ref(), "夕方");
        w.render_frame(cx);
        w.click("poll-add-option", cx);
        assert!(
            app.read(cx).poll_creation_input(4).is_none(),
            "actor option cap"
        );
        w.click(("poll-remove-option", 2u64), cx);
        w.render_frame(cx);
        assert!(w.try_find(("poll-create-option", 2u64)).is_none());
        assert!(w.find(("poll-create-option", 3u64)).visible());
        w.click("poll-anonymous", cx);
        w.click("poll-multiple", cx);
        w.click("poll-revoting", cx);
        w.render_frame(cx);
        assert!(
            rx.try_recv().is_err(),
            "settings and exact choices remain draft"
        );
        app.update(cx, |v, cx| v.send_text(cx));
        assert!(
            rx.try_recv().is_err(),
            "hidden ordinary composer is blocked"
        );
        w.click("poll-create-submit", cx);
    });
    let Ok(Command::CreatePoll {
        chat_id: 11,
        generation: 1,
        token: 55,
        draft,
    }) = rx.try_recv()
    else {
        panic!("Expected exact CreatePoll command")
    };
    assert_eq!(draft.question, "When should we meet?");
    assert_eq!(draft.options, ["Morning", "夕方"]);
    assert!(!draft.is_anonymous);
    assert!(draft.allows_multiple_answers);
    assert!(!draft.allows_revoting);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 99,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-pending").visible());
        assert!(w.try_find("poll-create-submit").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 55,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            w.try_find("poll-create-question").is_none(),
            "exact native send alone closes form"
        );
        assert_eq!(
            app.read(cx).conversation.messages.len(),
            1,
            "no synthetic poll timeline message"
        );
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Separate ordinary text"
        );
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Separate ordinary text"
        );
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn poll_creation_retry_checks_fresh_limits_and_unverified_result_locks_hidden_form(
    cx: &mut TestAppContext,
) {
    use telegram_core::{PollCreationOutcome as O, settings::SettingsCommand as S};
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Ordinary draft survives");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut other = chat(22, true);
            other.can_send_polls = Some(true);
            v.receive(
                Event::Chats(vec![poll_creation_chat(true, Some(true)), other]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 11, 2, false), w, cx)
        });
        w.render_frame(cx);
        let field = app.read(cx).poll_creation_input(0).unwrap();
        field.update(cx, |s, cx| s.set_value("Question", w, cx));
        let field = app.read(cx).poll_creation_input(1).unwrap();
        field.update(cx, |s, cx| s.set_value("Option A ", w, cx));
        let field = app.read(cx).poll_creation_input(2).unwrap();
        field.update(cx, |s, cx| s.set_value("Option B", w, cx));
        w.render_frame(cx);
        w.click("poll-create-submit", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "surrounding whitespace invalid rather than silently trimmed"
    );
    visual.update(|w, cx| {
        let field = app.read(cx).poll_creation_input(1).unwrap();
        field.update(cx, |s, cx| s.set_value("Option A", w, cx));
        w.render_frame(cx);
        w.click("poll-anonymous", cx);
        w.click("poll-create-submit", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CreatePoll {
            generation: 1,
            token: 11,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 11,
                    outcome: O::Rejected("Permission changed".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-error").visible());
        assert!(w.try_find("poll-create-submit").is_none());
        w.click("poll-create-retry", cx);
        w.render_frame(cx);
        assert!(w.find("poll-create-loading").visible());
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(2, 22, 1, true), w, cx)
        });
        w.render_frame(cx);
        assert!(
            w.find(("poll-create-option", 2u64)).visible(),
            "more restrictive grant does not discard answers"
        );
        w.click("poll-create-submit", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "review must satisfy new exact option limit"
    );
    visual.update(|w, cx| {
        w.click(("poll-remove-option", 2u64), cx);
        w.render_frame(cx);
        assert!(w.try_find("poll-anonymous").is_none());
        w.click("poll-create-submit", cx);
    });
    let Ok(Command::CreatePoll {
        chat_id: 11,
        generation: 2,
        token: 22,
        draft,
    }) = rx.try_recv()
    else {
        panic!("Expected deliberate retry")
    };
    assert_eq!(draft.question, "Question");
    assert_eq!(draft.options, ["Option A"]);
    assert!(draft.is_anonymous);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 2,
                    token: 22,
                    outcome: O::Unverified("Waiting for native status".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("poll-create-submit").is_none());
        w.click("poll-create-cancel", cx);
        w.render_frame(cx);
        assert!(w.find("poll-create-status").visible());
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-poll", cx);
        assert!(
            w.try_find("poll-create-question").is_none(),
            "unverified send cannot reopen a duplicate form"
        );
        w.click("cancel-attachment-type", cx);
        app.update(cx, |v, cx| v.send_text(cx));
        assert!(
            rx.try_recv().is_err(),
            "same-chat sends await exact confirmation without discarding text"
        );
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        w.render_frame(cx);
        open_poll_creator(w, cx);
        w.click("poll-create-cancel", cx);
        app.update(cx, |v, cx| v.open_chat(11, w, cx));
        w.render_frame(cx);
        assert!(
            w.find("poll-create-status").visible(),
            "another chat's independent review does not unlock unresolved submission"
        );
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 11,
                    outcome: O::Sent,
                },
                w,
                cx,
            );
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 2,
                    token: 22,
                    outcome: O::Sent,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(
            app.read(cx).navigation.settings.contains_focused(w, cx),
            "hidden terminal result never steals focus"
        );
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.try_find("poll-create-status").is_none());
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Ordinary draft survives"
        );
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(
        matches!(
            rx.try_recv(),
            Ok(Command::CancelPollCreation {
                chat_id: 11,
                generation: 2
            })
        ),
        "actual scope change cancels only the exact queued submission"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 22,
            generation: 3
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollCreation {
            chat_id: 22,
            generation: 3
        })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "modal Close did not cancel and navigation requested exactly one scoped cancellation"
    );
}

#[gpui_kit::test]
fn poll_creation_modal_and_forum_scope_cancel_only_exact_unsubmitted_grant(
    cx: &mut TestAppContext,
) {
    use telegram_core::{PollDraft, forum::ForumCommand as F};
    let (app, mut visual, rx) = active(cx);
    let mut forum = poll_creation_chat(true, Some(true));
    forum.forum_available = Some(true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Chats(vec![forum, chat(22, true)]), w, cx)
        });
        w.render_frame(cx);
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 10, 2, false), w, cx);
            v.show_settings(w, cx);
            v.browse_topics(11, String::new(), w, cx);
            assert!(!v.settings.visible());
            assert!(!v.forum_view.active());
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-question").visible());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "covered chat and Settings actions do not activate"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        w.render_frame(cx);
        assert!(w.try_find("poll-create-question").is_none());
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 10, 2, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("poll-create-question").is_none());
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.open_chat(11, w, cx));
        w.render_frame(cx);
        w.click("open-forum", cx);
        w.render_frame(cx);
        assert!(w.try_find("attach-document").is_none());
        app.update(cx, |v, cx| {
            v.start_poll_creation(11, w, cx);
            v.open_delivery_visual_fixture(11, true, w, cx);
            v.open_scheduled_list_fixture(11, w, cx);
            assert!(!v.command(
                Command::RequestTextDelivery {
                    chat_id: 11,
                    generation: 1
                },
                cx
            ));
            assert!(!v.command(
                Command::RequestScheduledMessages {
                    chat_id: 11,
                    generation: 1
                },
                cx
            ));
            assert!(!v.command(
                Command::RequestPollCreation {
                    chat_id: 11,
                    generation: 2
                },
                cx
            ));
            assert!(!v.command(
                Command::CreatePoll {
                    chat_id: 11,
                    generation: 1,
                    token: 10,
                    draft: PollDraft {
                        question: "Stale question".into(),
                        options: vec!["Stale answer".into()],
                        is_anonymous: true,
                        allows_multiple_answers: false,
                        allows_revoting: true,
                        quiz: None,
                    }
                },
                cx
            ));
        });
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Browse {
            chat_id: 11,
            generation: 1,
            ..
        }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "ordinary poll creation unavailable under topic directory scope"
    );
}

#[gpui_kit::test]
fn queued_poll_scope_change_preserves_writable_topic_and_ordinary_drafts_until_exact_result(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        PollCreationOutcome as O,
        forum::{ConversationKey as K, ForumCommand as F, ForumEvent as E},
    };
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Ordinary chat draft");
    let mut forum = poll_creation_chat(true, Some(true));
    forum.forum_available = Some(true);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Chats(vec![forum]), w, cx));
        w.render_frame(cx);
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 90, 1, false), w, cx)
        });
        w.render_frame(cx);
        for (id, text) in [(0, "Question"), (1, "Answer")] {
            app.read(cx)
                .poll_creation_input(id)
                .unwrap()
                .update(cx, |s, cx| s.set_value(text, w, cx));
        }
        w.render_frame(cx);
        w.click("poll-create-submit", cx);
        w.render_frame(cx);
        w.click("poll-create-cancel", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CreatePoll {
            chat_id: 11,
            generation: 1,
            token: 90,
            ..
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "mere modal Close cannot cancel a submitted poll"
    );
    let key = K::forum(11, 1);
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("open-forum", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Forum(F::Browse {
            chat_id: 11,
            generation: 1,
            ..
        }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::Topics {
                    chat_id: 11,
                    generation: 1,
                    topics: vec![fixture_topic(11, 1, "General", false, 4)],
                    next: None,
                    loading: false,
                    stale: false,
                    truncated: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("forum-topic", 1u64), cx);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Forum(F::Select{key:k,generation:2,..})) if k==key));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::WriteAccess {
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
        assert!(w.find("send-topic-message").visible());
        assert_eq!(w.find("send-topic-message").disabled(), Some(true));
    });
    visual.simulate_input("Topic draft waiting");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "shared same-chat lane remains reserved until exact terminal result"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 999,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.find("send-topic-message").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 90,
                    outcome: O::Rejected("Queued poll canceled when opening topic".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(
            v.forum_view
                .topic
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        assert_eq!(v.forum_view.draft(key), "Topic draft waiting");
        assert_eq!(v.conversation.draft(11), "Ordinary chat draft");
        assert_ne!(w.find("send-topic-message").disabled(), Some(true));
        w.click("send-topic-message", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Forum(F::SendText{key:k,generation:2,text,..}))if k==key&&text=="Topic draft waiting")
    );
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn auth_lane_change_dismisses_poll_form_and_rejects_old_grants_without_remounting(
    cx: &mut TestAppContext,
) {
    use telegram_core::{DcMode, PollCreationOutcome as O, PollDraft};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![poll_creation_chat(true, Some(true))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 91, 2, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("poll-create-question").visible());
        assert!(app.read(cx).account.dc == DcMode::Production);
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
            assert!(!v.poll_creation.modal_active());
            v.receive(poll_creation_ready(1, 91, 2, false), w, cx);
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 91,
                    outcome: O::Sent,
                },
                w,
                cx,
            );
            assert!(!v.command(
                Command::RequestPollCreation {
                    chat_id: 11,
                    generation: 2
                },
                cx
            ));
            assert!(!v.command(
                Command::CreatePoll {
                    chat_id: 11,
                    generation: 1,
                    token: 91,
                    draft: PollDraft {
                        question: "Stale".into(),
                        options: vec!["Stale".into()],
                        is_anonymous: true,
                        allows_multiple_answers: false,
                        allows_revoting: true,
                        quiz: None,
                    }
                },
                cx
            ));
        });
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        assert!(w.try_find("poll-create-question").is_none());
        assert!(w.find("account-submit").visible());
        assert!(
            app.read(cx)
                .account
                .phone
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(rx.try_recv().is_err());
}

#[path = "poll_creation_visual.rs"]
mod poll_creation_visual;

#[path = "draft_ui_tests.rs"]
mod draft_ui_tests;
#[cfg(all(unix, not(feature = "native-video")))]
#[gpui_kit::test]
fn normal_build_does_not_offer_a_fake_video_player(cx: &mut TestAppContext) {
    use crate::{attachments::MediaTarget, video_viewer::fixtures::Fixture};
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(fixture.message(1, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("video-unavailable", 1u64)).visible());
        assert!(w.try_find(("view-video", 1u64)).is_none());
        app.update(cx, |v, cx| {
            v.view_video(
                MediaTarget {
                    chat: 11,
                    message: 1,
                    file: 81,
                },
                w,
                cx,
            )
        });
        assert!(!app.read(cx).video_viewer.active());
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-video"))]
fn await_video(
    cx: &mut TestAppContext,
    visual: &mut VisualTestContext,
    app: &Entity<Desktop>,
    step: &str,
    predicate: impl Fn(&crate::video_viewer::VideoViewer) -> bool,
) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        if visual.update(|_, cx| predicate(&app.read(cx).video_viewer)) {
            return;
        }
        assert!(
            std::time::Instant::now() < until,
            "native video state did not settle at {step}: {:?}",
            visual.update(|_, cx| {
                let v = &app.read(cx).video_viewer;
                (v.active(), v.state(), v.error().map(str::to_owned))
            })
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(all(unix, feature = "native-video"))]
#[gpui_kit::test]
fn local_video_uses_actual_decoded_frames_and_explicit_controls_then_revokes(
    cx: &mut TestAppContext,
) {
    use crate::video_viewer::fixtures::Fixture;
    use telegram_core::video::Phase;
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        let mut no_proof = fixture.message(1, true);
        no_proof.local_media = None;
        app.update(cx, |v, cx| v.receive(Event::Message(no_proof), w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("view-video", 1u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(Event::Message(fixture.message(1, false)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("view-video", 1u64)).is_none());
        let mut spoiler = fixture.message(1, true);
        spoiler.media.as_mut().unwrap().spoiler = true;
        app.update(cx, |v, cx| v.receive(Event::Message(spoiler), w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("view-video", 1u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(Event::Message(fixture.message(1, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("view-video", 1u64)).visible());
        assert!(!app.read(cx).video_viewer.active());
        w.click(("view-video", 1u64), cx);
    });
    await_video(cx, &mut visual, &app, "open", |v| v.ready());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    visual.update(|w, cx| {
        let state = app.read(cx).video_viewer.state().unwrap();
        assert_eq!(state.phase, Phase::Paused);
        assert_eq!(state.position_us, 0);
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
        assert!(w.find("video-play").visible());
        assert!(w.find("video-stop").visible());
        assert!(
            !app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w),
            "the modal must not leave focus in the ordinary composer"
        );
        // A stale target-specific poll action cannot open another modal behind
        // an active video dialog, even with an otherwise writable chat.
        app.update(cx, |v, cx| v.start_poll_creation(11, w, cx));
        assert!(rx.try_recv().is_err());
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "play", |v| {
        v.state()
            .is_some_and(|s| s.phase == Phase::Playing && s.position_us > 0)
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-play", cx);
    });
    await_video(cx, &mut visual, &app, "pause", |v| {
        v.state().is_some_and(|s| s.phase == Phase::Paused)
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-forward", cx);
    });
    await_video(cx, &mut visual, &app, "seek", |v| {
        v.state()
            .is_some_and(|s| s.phase == Phase::Paused && s.position_us == 1_916_667)
    });
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("video-stop", cx);
        assert!(!app.read(cx).video_viewer.active());
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !telegram_core::video::ready_to_open() {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(350));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("view-video", 1u64), cx);
    });
    await_video(cx, &mut visual, &app, "reopen", |v| v.ready());
    // Same file ID but a different verified private proof revokes the old
    // dialog before any subsequent native frame can be exposed.
    let replacement = Fixture::new();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(replacement.message(1, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
        assert!(w.try_find("decoded-video").is_none());
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !telegram_core::video::ready_to_open() {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(350));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("view-video", 1u64), cx);
    });
    await_video(cx, &mut visual, &app, "open before auth change", |v| {
        v.ready()
    });
    // A non-Ready transition must cancel media even without a Closed event.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
        assert!(!w.has_active_dialog(cx));
        assert!(w.try_find("decoded-video").is_none());
    });
    assert!(rx.try_recv().is_err(), "preview emitted a Telegram action");
}

fn channel_post_fixture(chat_id: i64, id: i64, count: Option<u32>) -> Message {
    Message {
        chat_id,
        id,
        channel_post: true,
        comment_count: count,
        text: "Native channel post".into(),
        ..message()
    }
}
fn comment_grants(chat_id: i64, message_id: i64, allowed: bool) -> Event {
    Event::MessageActions {
        chat_id,
        message_id,
        can_reply: false,
        can_edit: false,
        can_forward: false,
        can_react: false,
        can_comments: allowed,
        can_read_date: false,
        delete_self: false,
        delete_all: false,
    }
}
fn comment_message(chat_id: i64, id: i64, text: &str) -> Message {
    Message {
        chat_id,
        id,
        text: text.into(),
        outgoing: false,
        sender: "Discussion member".into(),
        ..message()
    }
}

#[gpui_kit::test]
fn actual_channel_comment_action_and_exact_root_history_navigation_keep_source_draft(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        forum::ConversationKey as K,
        settings::SettingsCommand as S,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    let source = ThreadSource {
        chat_id: 11,
        message_id: 1,
    };
    let key = K::thread(77, 700);
    visual.simulate_input("Retained channel draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(channel_post_fixture(11, 1, Some(0))), w, cx)
        });
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
        w.render_frame(cx);
        assert!(
            w.try_find("comments-action").is_none(),
            "Fresh native properties required"
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, false), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("comments-action").is_none());
        w.close_dialog(cx);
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
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, true), w, cx));
        w.render_frame(cx);
        let b = w.find("comments-action");
        assert!(b.visible());
        assert_eq!(b.label(), Some("Comments · 0"));
        w.click("comments-action", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source:s,generation:1}))if s==source)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("thread-pane").visible());
        assert!(w.try_find("send-message").is_none());
        assert!(w.try_find("send-topic-message").is_none());
        app.update(cx, |v, cx| {
            let history = |g, k: K| {
                Event::Thread(E::History {
                    source,
                    key: k,
                    generation: g,
                    discussion_title: "Linked discussion".into(),
                    comment_count: Some(2),
                    roots: vec![
                        comment_message(k.chat_id, 700, "Exact root one"),
                        comment_message(k.chat_id, 702, "Exact root two"),
                    ],
                    messages: vec![
                        comment_message(k.chat_id, 810, "First comment"),
                        comment_message(11, 999, "Wrong chat"),
                    ],
                    next_from: Some(810),
                    loading: false,
                    failed_from: None,
                })
            };
            v.receive(history(0, key), w, cx);
            assert_eq!(v.thread_view.canonical_chat(), None);
            v.receive(history(1, key), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find(("thread-body", 700u64)).visible());
        assert!(w.find(("thread-body", 702u64)).visible());
        assert!(w.find(("thread-body", 810u64)).visible());
        assert!(w.try_find(("thread-body", 999u64)).is_none());
        assert!(w.try_find(("actions", 810u64)).is_none());
        assert!(w.try_find("attach-document").is_none());
        assert!(w.try_find("send-message").is_none());
        assert!(app.read(cx).navigation.conversation.contains_focused(w, cx));
    });
    let modifier = primary_modifier(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // Simulate a delayed callback from the ordinary source's Retry
            // control. It must not re-open the source behind the discussion.
            v.conversation.history_error = Some("Old source error".into());
            v.conversation.last_request = crate::timeline::HistoryRequest::Initial;
            v.request_history(w, cx);
            assert!(v.thread_view.active());
            v.conversation.history_error = None;
        });
    });
    visual.simulate_keystrokes(&format!("{modifier}-f enter"));
    assert!(
        rx.try_recv().is_err(),
        "No hidden ordinary history, search or composer submit"
    );
    visual.simulate_keystrokes("f6");
    visual.update(|w, cx| assert!(app.read(cx).navigation.inbox.contains_focused(w, cx)));
    visual.simulate_keystrokes("f6");
    visual.update(|w, cx| {
        assert!(app.read(cx).reading_focus.is_focused(w));
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("thread-pane").is_none());
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    visual.simulate_keystrokes("enter f6");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(app.read(cx).reading_focus.is_focused(w));
        assert!(w.find(("thread-body", 810u64)).visible());
        w.click("thread-earlier", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Earlier{source:s,key:k,generation:1,from_message_id:810}))if s==source&&k==key)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::Failed {
                    source,
                    key: Some(key),
                    generation: 1,
                    from_message_id: 810,
                    retryable: true,
                    reason: "History unavailable".into(),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("thread-earlier").visible());
        w.click("thread-earlier", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Thread(C::Earlier {
            from_message_id: 810,
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Linked discussion".into(),
                    comment_count: Some(2),
                    roots: vec![
                        comment_message(77, 700, "Exact root one"),
                        comment_message(77, 702, "Exact root two"),
                    ],
                    messages: vec![
                        comment_message(77, 809, "Earlier comment"),
                        comment_message(77, 810, "First comment"),
                    ],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("thread-refresh", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Refresh{source:s,key:k,generation:1}))if s==source&&k==key)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("thread-back-channel", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Close{source:s,generation:1}))if s==source)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Late".into(),
                    comment_count: Some(3),
                    roots: vec![comment_message(77, 700, "Late root")],
                    messages: vec![comment_message(77, 888, "Late comment")],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("thread-pane").is_none());
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Retained channel draft"
        );
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        assert!(w.find("send-message").visible());
        assert!(w.try_find(("thread-body", 888u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn non_channel_comment_grant_and_stale_scope_after_switch_or_logout_never_open_hidden_actions(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        forum::ConversationKey as K,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click(("actions", 1u64), cx));
    assert!(matches!(rx.try_recv(), Ok(Command::SelectMessage { .. })));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, true), w, cx));
        w.render_frame(cx);
        assert!(
            w.try_find("comments-action").is_none(),
            "A forged grant alone is not an actual channel post"
        );
        w.close_dialog(cx);
        app.update(cx, |v, cx| {
            v.receive(Event::Message(channel_post_fixture(11, 1, None)), w, cx)
        });
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::SelectMessage { .. })));
    let source = ThreadSource {
        chat_id: 11,
        message_id: 1,
    };
    let key = K::thread(77, 700);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, true), w, cx));
        w.render_frame(cx);
        assert_eq!(w.find("comments-action").label(), Some("Comments"));
        w.click("comments-action", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source:s,generation:1}))if s==source)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Unverified".into(),
                    comment_count: Some(5),
                    roots: vec![comment_message(88, 700, "Wrong root group")],
                    messages: vec![comment_message(77, 810, "No verified root")],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            assert_eq!(v.thread_view.canonical_chat(), None);
            v.receive(
                Event::Thread(E::Failed {
                    source,
                    key: None,
                    generation: 1,
                    from_message_id: 0,
                    retryable: false,
                    reason: "Discussion link unavailable".into(),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("thread-back-channel").visible());
        assert!(w.try_find(("thread-body", 810u64)).is_none());
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        w.render_frame(cx);
        assert!(!app.read(cx).thread_view.active());
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let event = || {
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Late".into(),
                    comment_count: None,
                    roots: vec![comment_message(77, 700, "Late root")],
                    messages: vec![comment_message(77, 810, "Late")],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                })
            };
            v.receive(event(), w, cx);
            assert!(!v.thread_view.active());
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
            v.receive(event(), w, cx);
            assert!(!v.thread_view.active());
        });
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "thread_visual.rs"]
mod thread_visual;

#[gpui_kit::test]
fn pending_forum_delivery_does_not_move_comments_focus_or_replace_source_channel_draft(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        forum::{ConversationKey as K, ForumCommand as F, ForumEvent as FE, TopicSendOutcome as O},
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = enter_writable_forum(cx);
    let topic = K::forum(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(FE::WriteAccess {
                    key: topic,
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
    visual.simulate_input("Pending topic message");
    visual.simulate_keystrokes("enter");
    let Ok(Command::Forum(F::SendText {
        operation,
        draft_revision,
        ..
    })) = rx.try_recv()
    else {
        panic!("topic submit")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Chats(vec![chat(11, true), chat(22, true)]), w, cx);
            v.open_chat(22, w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 22,
                    messages: vec![channel_post_fixture(22, 1, Some(1))],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 22,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    visual.simulate_input("Separate channel draft");
    visual.update(|w, cx| w.click(("actions", 1u64), cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 22,
            message_id: 1
        })
    ));
    let source = ThreadSource {
        chat_id: 22,
        message_id: 1,
    };
    let key = K::thread(77, 700);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(comment_grants(22, 1, true), w, cx));
        w.render_frame(cx);
        w.click("comments-action", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source:s,generation:1}))if s==source)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Discussion".into(),
                    comment_count: Some(1),
                    roots: vec![comment_message(77, 700, "Root")],
                    messages: vec![comment_message(77, 810, "Current comment")],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            assert!(v.forum_view.chat_busy(11));
            v.receive(
                Event::Forum(FE::SendResult {
                    key: topic,
                    operation,
                    draft_revision,
                    outcome: O::Delivered { message_id: 501 },
                }),
                w,
                cx,
            );
            assert!(!v.forum_view.chat_busy(11));
            assert_eq!(v.forum_view.draft(topic), "");
            assert_eq!(v.conversation.draft(22), "Separate channel draft");
        });
        w.render_frame(cx);
        assert!(app.read(cx).reading_focus.is_focused(w));
        assert!(w.find(("thread-body", 810u64)).visible());
        assert!(w.try_find("send-message").is_none());
        w.click("thread-back-channel", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Close{source:s,generation:1}))if s==source)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Separate channel draft"
        );
    });
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[gpui_kit::test]
fn comments_scope_revokes_local_media_and_blocks_hidden_poll_creation_and_auth_replies(
    cx: &mut TestAppContext,
) {
    use crate::{
        attachments::MediaTarget, audio_player::fixtures::AudioFixture,
        video_viewer::fixtures::Fixture as VideoFixture,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use telegram_core::{
        audio::{Playback, PlaybackCommand as A},
        forum::ConversationKey as K,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let audio = AudioFixture::new();
    let video = VideoFixture::new();
    let source = ThreadSource {
        chat_id: 11,
        message_id: 1,
    };
    let key = K::thread(77, 700);
    let audio_target = MediaTarget {
        chat: 11,
        message: 2,
        file: 77,
    };
    let video_target = MediaTarget {
        chat: 11,
        message: 3,
        file: 81,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let (tx, media_commands) = async_channel::bounded(8);
    let (_events, event_rx) = async_channel::bounded(8);
    let (app, mut visual, rx) = active(cx);

    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.audio_player.set_test_provider(move |_, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(Playback {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(
                Event::Chats(vec![poll_creation_chat(true, Some(true)), chat(22, true)]),
                w,
                cx,
            );
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![
                        channel_post_fixture(11, 1, Some(0)),
                        audio.message(2, true),
                        video.message(3, true),
                    ],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.start_local_audio(audio_target, w, cx);
        });
        assert!(app.read(cx).audio_player.has_session());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        w.render_frame(cx);
        // Message 1 may be above the viewport in the compact fixture.
        app.update(cx, |v, cx| {
            v.history.update(cx, |s, cx| {
                s.scroll_to_item(0, cx);
            })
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
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, true), w, cx));
        w.render_frame(cx);
        w.click("comments-action", cx);
        w.render_frame(cx);
        assert!(w.find("thread-pane").visible());
        assert!(!app.read(cx).audio_player.has_session());
        app.update(cx, |v, cx| {
            // Delayed controls from the retained ordinary source may not
            // start audio, decode video, or mount a hidden poll review.
            v.start_local_audio(audio_target, w, cx);
            v.view_video(video_target, w, cx);
            v.start_poll_creation(11, w, cx);
            assert!(!v.command(
                Command::RequestPollCreation {
                    chat_id: 11,
                    generation: 2
                },
                cx
            ));
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Discussion".into(),
                    comment_count: Some(1),
                    roots: vec![comment_message(77, 700, "Post")],
                    messages: vec![comment_message(77, 810, "Comment")],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!app.read(cx).video_viewer.active());
        assert!(w.try_find("poll-create-question").is_none());
        assert!(app.read(cx).thread_view.active());
    });
    assert_eq!(media_commands.try_recv().unwrap(), A::Stop);
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source:s,generation:1})) if s==source)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
            assert!(!v.thread_view.active());
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Stale".into(),
                    comment_count: Some(1),
                    roots: vec![comment_message(77, 700, "Old")],
                    messages: vec![],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!app.read(cx).thread_view.active());
        assert!(w.try_find("thread-pane").is_none());
        assert!(w.try_find("poll-create-question").is_none());
        assert!(!app.read(cx).audio_player.has_session());
        assert!(!app.read(cx).video_viewer.active());
    });
    assert!(rx.try_recv().is_err());
}

#[path = "contact_management_ui_tests.rs"]
mod contact_management_ui_tests;

#[path = "block_user_ui_tests.rs"]
mod block_user_ui_tests;
#[path = "block_user_visual.rs"]
mod block_user_visual;
#[path = "contact_management_visual.rs"]
mod contact_management_visual;
#[cfg(all(unix, feature = "native-video"))]
#[gpui_kit::test]
fn audible_video_requires_explicit_sound_play_and_uses_clocked_fixture_state(
    cx: &mut TestAppContext,
) {
    use gpui_kit::test::TestQueryExt as _;
    // UI behavior fixture only; actual AAC conversion, device sample clock
    // and seek/drain are covered by the independent native null PCM tests.
    use crate::video_viewer::fixtures::Fixture;
    use telegram_core::video::{
        self, Command as C, Event as E, Metadata, Phase, Snapshot, VideoFrame,
    };
    let fixture = Fixture::audible();
    let (app, mut visual, rx) = active(cx);
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(8);
    let meta = Metadata {
        width: 160,
        height: 90,
        duration_us: 1_920_000,
        audio_frames: Some(92_160),
    };
    let pixels = || {
        // Explicit simulated provider image, never passed to a real decoder or speaker.
        let mut bytes = vec![0u8; 160 * 90 * 4];
        for p in bytes.chunks_exact_mut(4) {
            p[1] = 80;
            p[3] = 255;
        }
        bytes
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.video_viewer.set_test_provider(move |_, _| {
                Ok(video::Video {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.receive(Event::Message(fixture.message(1, true)), w, cx);
        });
        w.render_frame(cx);
        w.click(("view-video", 1u64), cx);
    });
    assert!(
        commands.try_recv().is_err(),
        "opening a video must not start audible playback"
    );
    events
        .try_send(E::Frame {
            state: Snapshot {
                phase: Phase::Paused,
                metadata: meta,
                position_us: 0,
            },
            frame: VideoFrame {
                position_us: 0,
                pixels: pixels(),
            },
        })
        .ok()
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(350));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
        assert!(w.find_by_label("Play with sound").visible());
        assert!(
            !app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        w.click("video-play", cx);
    });
    assert_eq!(commands.try_recv().unwrap(), C::Play);
    events
        .try_send(E::Frame {
            state: Snapshot {
                phase: Phase::Playing,
                metadata: meta,
                position_us: 100_000,
            },
            frame: VideoFrame {
                position_us: 80_000,
                pixels: pixels(),
            },
        })
        .ok()
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    visual.update(|w, cx| {
        let s = app.read(cx).video_viewer.state().unwrap();
        assert_eq!(s.phase, Phase::Playing);
        assert_eq!(
            s.position_us, 100_000,
            "UI displays actual audio clock rather than BGRA frame PTS"
        );
        w.render_frame(cx);
        w.click("video-play", cx);
    });
    assert_eq!(commands.try_recv().unwrap(), C::Pause);
    events
        .try_send(E::Frame {
            state: Snapshot {
                phase: Phase::Paused,
                metadata: meta,
                position_us: 100_000,
            },
            frame: VideoFrame {
                position_us: 80_000,
                pixels: pixels(),
            },
        })
        .ok()
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find_by_label("Play with sound").visible());
        w.click("video-forward", cx);
    });
    assert_eq!(commands.try_recv().unwrap(), C::Seek(1_919_999));
    // A real non-ready auth event dismisses the exact audible worker, and a
    // subsequent late state cannot recreate the modal or auto-play.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).video_viewer.active());
        assert!(!w.has_active_dialog(cx));
    });
    assert_eq!(commands.try_recv().unwrap(), C::Stop);
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn native_quiz_review_keeps_exact_correct_positions_and_optional_explanation(
    cx: &mut TestAppContext,
) {
    use gpui_kit::EntityInputHandler as _;
    use telegram_core::PollCreationOutcome as O;
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Ordinary unsent draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![poll_creation_chat(true, Some(true))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(1, 77, 3, false), w, cx)
        });
        w.render_frame(cx);
        w.click("poll-type-quiz", cx);
        w.render_frame(cx);
        for (id, text) in [
            (0, "Choose the valid numbers"),
            (1, "Two"),
            (2, "Remove me"),
        ] {
            app.read(cx)
                .poll_creation_input(id)
                .unwrap()
                .update(cx, |s, cx| s.set_value(text, w, cx));
        }
        w.render_frame(cx);
        w.click("poll-add-option", cx);
        app.read(cx)
            .poll_creation_input(3)
            .unwrap()
            .update(cx, |s, cx| s.set_value("Four", w, cx));
        w.render_frame(cx);
        assert!(w.find(("quiz-correct", 1u64)).visible());
        assert_eq!(w.find("poll-create-submit").disabled(), Some(true));
        w.click(("quiz-correct", 1u64), cx);
        w.click(("quiz-correct", 3u64), cx);
        w.click(("poll-remove-option", 2u64), cx);
        w.render_frame(cx);
        assert!(w.try_find(("quiz-correct", 2u64)).is_none());
        // Switching to regular mode does not disclose quiz-only metadata.
        w.click("poll-type-regular", cx);
        w.render_frame(cx);
        assert!(w.try_find(("quiz-correct", 1u64)).is_none());
        assert!(w.try_find("quiz-explanation").is_none());
        w.click("poll-type-quiz", cx);
        w.render_frame(cx);
        let explanation = app.read(cx).quiz_explanation_fixture().unwrap();
        explanation.update(cx, |s, cx| {
            s.set_value("Line one\nLine two\nLine three\nLine four", w, cx)
        });
        w.render_frame(cx);
        assert_eq!(w.find("poll-create-submit").disabled(), Some(true));
        explanation.update(cx, |s, cx| s.set_value(&"x".repeat(201), w, cx));
        w.render_frame(cx);
        assert_eq!(w.find("poll-create-submit").disabled(), Some(true));
        explanation.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx);
        });
        w.render_frame(cx);
        explanation.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "理由", Some(2..2), w, cx);
            assert!(s.is_composing());
        });
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "explanation IME Enter never creates a quiz or sends text"
    );
    visual.update(|_w, cx| {
        let explanation = app.read(cx).quiz_explanation_fixture().unwrap();
        assert!(!explanation.read(cx).is_composing());
        assert_eq!(explanation.read(cx).value().as_ref(), "理由");
    });
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("Two valid answers.");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("poll-create-submit").disabled(), Some(true));
        w.click("poll-create-submit", cx);
    });
    let Ok(Command::CreatePoll {
        chat_id: 11,
        generation: 1,
        token: 77,
        draft,
    }) = rx.try_recv()
    else {
        panic!("Expected explicitly created quiz")
    };
    assert_eq!(draft.options, ["Two", "Four"]);
    assert!(
        !draft.allows_multiple_answers,
        "number of correct answers is independent of voter selection mode"
    );
    let quiz = draft.quiz.expect("Quiz payload");
    assert_eq!(
        quiz.correct_option_ids,
        [0, 1],
        "removed field changed native positions without changing selected identity"
    );
    assert_eq!(quiz.explanation, "理由\nTwo valid answers.");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollCreationResult {
                    chat_id: 11,
                    generation: 1,
                    token: 77,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("quiz-explanation").is_none());
        assert_eq!(
            app.read(cx).conversation.messages.len(),
            1,
            "native result alone never creates a synthetic quiz"
        );
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Ordinary unsent draft"
        );
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        open_poll_creator(w, cx);
        app.update(cx, |v, cx| {
            v.receive(poll_creation_ready(2, 78, 1, false), w, cx)
        });
        w.render_frame(cx);
        w.click("poll-type-quiz", cx);
        w.render_frame(cx);
        for (id, text) in [(0, "Regular question"), (1, "Regular answer")] {
            app.read(cx)
                .poll_creation_input(id)
                .unwrap()
                .update(cx, |s, cx| s.set_value(text, w, cx));
        }
        w.render_frame(cx);
        w.click(("quiz-correct", 1u64), cx);
        app.read(cx)
            .quiz_explanation_fixture()
            .unwrap()
            .update(cx, |s, cx| s.set_value("Unsent quiz explanation", w, cx));
        w.render_frame(cx);
        w.click("poll-type-regular", cx);
        w.render_frame(cx);
        assert!(w.try_find("quiz-explanation").is_none());
        w.click("poll-create-submit", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollCreation {
            chat_id: 11,
            generation: 2
        })
    ));
    let Ok(Command::CreatePoll {
        chat_id: 11,
        generation: 2,
        token: 78,
        draft,
    }) = rx.try_recv()
    else {
        panic!("Expected explicit regular poll")
    };
    assert!(
        draft.quiz.is_none(),
        "hidden prior quiz choices and explanation never enter regular native payload"
    );
    assert_eq!(draft.options, ["Regular answer"]);
    assert!(rx.try_recv().is_err());
}

fn stop_poll_fixture(revision: u64) -> Message {
    let mut m = poll_fixture(false, revision);
    let p = m.poll.as_mut().unwrap();
    p.may_request_stop = true;
    p.is_quiz = true;
    p.question = "Public [Spoiler]".into();
    // Defensive fixture: even if undisclosed result details were present,
    // the inline card and Stop review must not expose them.
    p.can_see_results = false;
    p.options[0].is_correct = Some(true);
    p.explanation = Some("Undisclosed answer explanation".into());
    m
}
fn receive_stop_actions(
    app: &Entity<Desktop>,
    w: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    id: i64,
) {
    app.update(cx, |v, cx| {
        v.receive(
            Event::MessageActions {
                chat_id: 11,
                message_id: id,
                can_reply: false,
                can_edit: false,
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
}
fn open_stop_review(
    app: &Entity<Desktop>,
    w: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    id: i64,
) {
    w.click(("actions", id as u64), cx);
    receive_stop_actions(app, w, cx, id);
    assert!(w.find("stop-poll-action").visible());
    w.click("stop-poll-action", cx);
    w.render_frame(cx);
}
fn stop_ready_event(revision: u64, generation: u64, result: Result<u64, String>) -> Event {
    Event::PollStopReady {
        chat_id: 11,
        message_id: 1,
        poll_id: "poll-fixture".into(),
        revision,
        generation,
        result,
    }
}

#[gpui_kit::test]
fn stop_poll_requires_native_permission_and_stale_review_cannot_close_changed_source(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    let mut m = stop_poll_fixture(111);
    m.poll.as_mut().unwrap().may_request_stop = false;
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
        receive_stop_actions(&app, w, cx, 1);
        assert!(w.try_find("stop-poll-action").is_none(), "candidate denied");
        w.close_dialog(cx);
        m.poll.as_mut().unwrap().may_request_stop = true;
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        open_stop_review(&app, w, cx, 1);
        assert!(w.find("stop-poll-checking").visible());
        assert!(w.try_find("confirm-stop-poll").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                stop_ready_event(111, 1, Err("Telegram denied stop permission".into())),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("stop-poll-error").visible());
        assert!(w.try_find("confirm-stop-poll").is_none());
        w.click("cancel-stop-poll", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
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
            revision: 111,
            generation: 1,
            ..
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        open_stop_review(&app, w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(stop_ready_event(111, 2, Ok(80)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("confirm-stop-poll").visible());
        m.poll.as_mut().unwrap().revision = 112;
        m.poll.as_mut().unwrap().question = "[Spoiler]".into();
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        assert!(
            w.try_find("stop-poll-question").is_none(),
            "stale question not disclosed after source change"
        );
        assert!(w.try_find("confirm-stop-poll").is_none());
        assert!(w.find("stop-poll-error").visible());
        w.click("cancel-stop-poll", cx);
        app.update(cx, |v, cx| {
            v.receive(stop_ready_event(111, 2, Ok(80)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-stop-poll").is_none());
    });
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
            revision: 111,
            generation: 2,
            ..
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollStop {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "native ready never performs destructive action"
    );
}

#[gpui_kit::test]
fn explicit_stop_waits_for_exact_native_closed_projection_without_disclosing_quiz(
    cx: &mut TestAppContext,
) {
    use telegram_core::PollStopOutcome as O;
    let (app, mut visual, rx) = active(cx);
    let mut m = stop_poll_fixture(121);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        open_stop_review(&app, w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(stop_ready_event(121, 99, Ok(69)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-stop-poll").is_none());
        app.update(cx, |v, cx| {
            v.receive(stop_ready_event(121, 1, Ok(70)), w, cx)
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("stop-poll-question").value(),
            Some("Public [Spoiler]")
        );
        assert!(w.find("confirm-stop-poll").visible());
        assert!(w.try_find(("poll-explanation", 1u64)).is_none());
    });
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
            revision: 121,
            generation: 1,
            ..
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.blur(cx);
        w.render_frame(cx);
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "bare Enter never stops a poll");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("confirm-stop-poll", cx);
        w.render_frame(cx);
        assert!(w.find("stop-poll-pending").visible());
        assert!(w.try_find("confirm-stop-poll").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 121,
                    generation: 1,
                    token: 999,
                    outcome: O::Closed,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("stop-poll-pending").visible());
        w.click("cancel-stop-poll", cx);
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 1u64)).visible());
        assert!(
            !app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .is_closed
        );
        w.click(("poll-vote", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmPollStop {
            chat_id: 11,
            message_id: 1,
            revision: 121,
            generation: 1,
            token: 70,
            ..
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "ordinary modal Close does not cancel submitted stop, nor does stale outcome permit a vote"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 121,
                    generation: 1,
                    token: 70,
                    outcome: O::Closed,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            !app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .is_closed
        );
        assert!(
            w.find(("poll-pending", 1u64)).visible(),
            "terminal result without actual updated Message never paints closed"
        );
        let p = m.poll.as_mut().unwrap();
        p.revision = 122;
        p.is_closed = true;
        p.can_vote = false;
        p.may_request_stop = false;
        app.update(cx, |v, cx| v.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        assert!(
            app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .is_closed
        );
        assert!(w.try_find(("poll-pending", 1u64)).is_none());
        assert!(w.try_find(("poll-vote", 1u64)).is_none());
        assert!(
            w.try_find(("poll-explanation", 1u64)).is_none(),
            "closed native state alone does not disclose result if native visibility is false"
        );
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn unresolved_stop_locks_shared_poll_identity_through_scope_change_and_auth(
    cx: &mut TestAppContext,
) {
    use telegram_core::{PollStopOutcome as O, settings::SettingsCommand as S};
    let (app, mut visual, rx) = active(cx);
    let first = stop_poll_fixture(131);
    let mut second = first.clone();
    second.id = 2;
    second.poll.as_mut().unwrap().revision = 132;
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![first, second],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        open_stop_review(&app, w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(stop_ready_event(131, 1, Ok(100)), w, cx)
        });
        w.render_frame(cx);
        w.click("confirm-stop-poll", cx);
        w.render_frame(cx);
        w.click("cancel-stop-poll", cx);
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 1u64)).visible());
        assert!(
            w.find(("poll-pending", 2u64)).visible(),
            "same native poll ID shares pending lock"
        );
        w.click(("actions", 2u64), cx);
        receive_stop_actions(&app, w, cx, 2);
        assert!(w.try_find("stop-poll-action").is_none());
        w.close_dialog(cx);
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 131,
                    generation: 1,
                    token: 100,
                    outcome: O::Unverified("Native result unavailable".into()),
                },
                w,
                cx,
            );
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 131,
                    generation: 1,
                    token: 100,
                    outcome: O::Closed,
                },
                w,
                cx,
            );
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 131,
                    generation: 1,
                    token: 100,
                    outcome: O::Rejected("Contradictory late result".into()),
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 2u64)).visible());
        w.click("poll-option-2-morning", cx);
        w.click(("poll-vote", 2u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestPollStop { generation: 1, .. })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmPollStop {
            generation: 1,
            token: 100,
            ..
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
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollStop {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "no second wire operation on shared unresolved poll"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 131,
                    generation: 1,
                    token: 100,
                    outcome: O::Closed,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("account-submit").visible());
        assert!(!w.has_active_dialog(cx));
        assert!(w.try_find(("poll-pending", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[path = "poll_stop_visual.rs"]
mod poll_stop_visual;

#[gpui_kit::test]
fn pending_poll_stop_cancels_queued_source_on_comments_scope_without_stealing_focus(
    cx: &mut TestAppContext,
) {
    use crate::message_actions::Target;
    use telegram_core::{
        PollStopOutcome as O,
        forum::ConversationKey as K,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    let mut m = stop_poll_fixture(160);
    m.channel_post = true;
    m.comment_count = Some(1);
    let source = ThreadSource {
        chat_id: 11,
        message_id: 1,
    };
    let key = K::thread(77, 700);
    visual.simulate_input("Ordinary source draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        open_stop_review(&app, w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(stop_ready_event(160, 1, Ok(99)), w, cx)
        });
        w.render_frame(cx);
        w.click("confirm-stop-poll", cx);
        w.render_frame(cx);
        w.click("cancel-stop-poll", cx);
        w.render_frame(cx);
        assert!(w.find(("poll-pending", 1u64)).visible());
    });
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
            revision: 160,
            generation: 1,
            ..
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::ConfirmPollStop {
            chat_id: 11,
            message_id: 1,
            revision: 160,
            generation: 1,
            token: 99,
            ..
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "closing submitted review is not cancellation"
    );
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, true), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("stop-poll-action").is_none());
        w.click("comments-action", cx);
        w.render_frame(cx);
        assert!(w.find("thread-pane").visible());
        app.update(cx, |v, cx| {
            v.request_poll_stop(
                Target {
                    chat: 11,
                    message: 1,
                },
                w,
                cx,
            );
            assert!(!v.command(
                Command::RequestPollStop {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 160,
                    generation: 2
                },
                cx
            ));
            v.receive(stop_ready_event(160, 2, Ok(100)), w, cx);
            v.receive(
                Event::PollStopResult {
                    chat_id: 11,
                    message_id: 1,
                    poll_id: "poll-fixture".into(),
                    revision: 160,
                    generation: 1,
                    token: 99,
                    outcome: O::Rejected("Cancelled before dispatch".into()),
                },
                w,
                cx,
            );
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Discussion".into(),
                    comment_count: Some(1),
                    roots: vec![comment_message(77, 700, "Channel post")],
                    messages: vec![comment_message(77, 810, "Reader comment")],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).reading_focus.is_focused(w));
        assert!(w.find(("thread-body", 810u64)).visible());
        assert!(w.try_find("confirm-stop-poll").is_none());
        assert!(w.try_find("send-message").is_none());
        w.click("thread-back-channel", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Ordinary source draft"
        );
        assert!(w.try_find(("poll-pending", 1u64)).is_none());
        assert!(
            !app.read(cx).conversation.messages[0]
                .poll
                .as_ref()
                .unwrap()
                .is_closed
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source:s,generation:1}))if s==source)
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelPollStop {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Close{source:s,generation:1}))if s==source)
    );
    assert!(
        rx.try_recv().is_err(),
        "hidden comments never dispatch Stop or a new poll review"
    );
}

#[path = "member_overview_ui_tests.rs"]
mod member_overview_ui_tests;
#[path = "member_overview_visual.rs"]
mod member_overview_visual;

#[cfg(not(feature = "native-video"))]
#[gpui_kit::test]
fn default_build_never_offers_unimplemented_video_upload(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.can_send_video = Some(true);
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.try_find("choose-video").is_none());
        assert!(w.find("choose-document").visible());
        w.click("cancel-attachment-type", cx);
    });
    assert!(!cx.did_prompt_for_paths());
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-video"))]
mod video_upload_ui_tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    use telegram_core::video_upload::{Command as V, Event as E, Outcome as O};
    pub(super) struct Clip {
        dir: PathBuf,
        pub(super) path: PathBuf,
    }
    impl Clip {
        pub(super) fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "sedge-outgoing-video-ui-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let path = dir.join("design-demo.mp4");
            fs::write(
                &path,
                include_bytes!("../crates/telegram-core/tests/fixtures/synthetic-bars.mp4"),
            )
            .unwrap();
            Self { dir, path }
        }
    }
    impl Clip {
        pub(super) fn note() -> Self {
            let clip = Self::new();
            fs::write(
                &clip.path,
                include_bytes!("../crates/telegram-core/tests/fixtures/note-prepared.mp4"),
            )
            .unwrap();
            clip
        }
    }
    impl Drop for Clip {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
    fn video_chat(id: i64, allowed: bool) -> Chat {
        let mut c = chat(id, true);
        c.can_send_video = Some(allowed);
        c.can_send_document = Some(false);
        c.can_send_photo = Some(false);
        c.forum_available = Some(false);
        c
    }
    fn ready_event(generation: u64, token: u64) -> Event {
        Event::VideoUpload(E::Ready {
            chat_id: 11,
            generation,
            result: Ok(token),
        })
    }
    #[gpui_kit::test]
    fn note_only_picker_masks_first_frame_and_never_sends_without_exact_click(
        cx: &mut TestAppContext,
    ) {
        let clip = Clip::note();
        let (app, mut visual, rx) = active(cx);
        visual.simulate_input("Keep my ordinary draft");
        visual.update(|w, cx| {
            app.update(cx, |d, cx| {
                let mut c = video_chat(11, false);
                c.can_send_video_note = Some(true);
                d.receive(Event::OpenChatDetails(c), w, cx);
            });
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            assert!(w.try_find("choose-video").is_none());
            w.click("choose-video-note", cx);
        });
        cx.simulate_path_prompt_response(|o| {
            assert!(o.files && !o.directories && !o.multiple);
            Some(vec![clip.path.clone()])
        });
        cx.run_until_parked();
        let Ok(Command::VideoUpload(V::Review {
            chat_id: 11,
            generation,
            permit,
            video,
        })) = rx.try_recv()
        else {
            panic!("expected native note review")
        };
        assert_eq!(
            video.media_kind(),
            telegram_core::media::MediaKind::VideoNote
        );
        assert!(permit.is_allowed() && rx.try_recv().is_err());
        visual.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.find("selected-note-preview").visible());
            assert!(
                w.find("selected-video-metadata")
                    .value()
                    .unwrap()
                    .contains("Video note · 64 × 64")
            );
            assert_eq!(w.find("send-video").disabled(), Some(true));
            app.update(cx, |d, cx| {
                d.receive(ready_event(generation + 1, 89), w, cx)
            });
            w.render_frame(cx);
            assert_eq!(w.find("send-video").disabled(), Some(true));
            app.update(cx, |d, cx| d.receive(ready_event(generation, 90), w, cx));
            w.render_frame(cx);
            assert_ne!(w.find("send-video").disabled(), Some(true));
            w.click("send-video", cx);
            w.render_frame(cx);
            assert_eq!(w.find("send-video").disabled(), Some(true));
            app.update(cx, |d, cx| {
                d.receive(Event::Sent { chat_id: 11 }, w, cx);
                d.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 91,
                        outcome: O::Sent,
                    }),
                    w,
                    cx,
                );
                assert!(d.attachments.sending(11));
                d.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 90,
                        outcome: O::Unverified("Unconfirmed; do not resend.".into()),
                    }),
                    w,
                    cx,
                );
                assert!(d.attachments.sending(11));
                assert_eq!(d.conversation.draft(11), "Keep my ordinary draft");
            });
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Confirm{chat_id:11,token:90,caption,..})) if caption.is_empty())
        );
        assert!(rx.try_recv().is_err());
    }
    #[gpui_kit::test]
    fn ordinary_video_right_does_not_offer_note_or_preserve_stale_note_grant(
        cx: &mut TestAppContext,
    ) {
        let clip = Clip::note();
        let (app, mut visual, rx) = active(cx);
        visual.update(|w, cx| {
            app.update(cx, |d, cx| {
                let mut c = video_chat(11, true);
                c.can_send_video_note = Some(false);
                d.receive(Event::OpenChatDetails(c), w, cx)
            });
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            assert!(w.try_find("choose-video-note").is_none());
            assert!(w.find("choose-video").visible());
            w.click("cancel-attachment-type", cx);
            w.render_frame(cx);
            app.update(cx, |d, cx| {
                let mut c = video_chat(11, true);
                c.can_send_video_note = Some(true);
                d.receive(Event::OpenChatDetails(c), w, cx);
                d.review_note_fixture(11, clip.path.clone(), w, cx).unwrap();
            });
        });
        let Ok(Command::VideoUpload(V::Review {
            generation, permit, ..
        })) = rx.try_recv()
        else {
            panic!("expected note review")
        };
        visual.update(|w, cx| {
            app.update(cx, |d, cx| {
                d.receive(ready_event(generation, 87), w, cx);
                let mut c = video_chat(11, true);
                c.can_send_video_note = Some(false);
                d.receive(Event::OpenChatDetails(c), w, cx);
                d.reconcile_outgoing_video(w, cx);
                d.receive(ready_event(generation, 87), w, cx);
            });
            w.render_frame(cx);
            assert!(!permit.is_allowed());
            assert!(
                w.try_find("send-video").is_none() || w.find("send-video").disabled() == Some(true)
            );
        });
        while let Ok(c) = rx.try_recv() {
            assert!(!matches!(c, Command::VideoUpload(V::Confirm { .. })))
        }
    }
    #[gpui_kit::test]
    fn native_picker_probes_video_and_requires_exact_grant_and_explicit_send(
        cx: &mut TestAppContext,
    ) {
        let clip = Clip::new();
        let (app, mut visual, rx) = active(cx);
        visual.simulate_input("Keep ordinary draft");
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                let mut c = chat(11, true);
                c.can_send_video = Some(false);
                v.receive(Event::OpenChatDetails(c), w, cx);
            });
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            assert!(
                w.try_find("choose-video").is_none(),
                "document or photo does not grant video"
            );
            w.click("cancel-attachment-type", cx);
        });
        assert!(!cx.did_prompt_for_paths() && rx.try_recv().is_err());
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(Event::OpenChatDetails(video_chat(11, true)), w, cx)
            });
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            assert!(w.find("choose-video").visible());
            assert_eq!(w.find("choose-document").disabled(), Some(true));
            w.click("choose-video", cx);
        });
        cx.simulate_path_prompt_response(|o| {
            assert!(o.files && !o.directories && !o.multiple);
            Some(vec![clip.path.clone()])
        });
        cx.run_until_parked();
        let Ok(Command::VideoUpload(V::Review {
            chat_id: 11,
            generation,
            permit,
            video,
        })) = rx.try_recv()
        else {
            panic!("actual picker-probed video review");
        };
        assert_eq!(
            (
                video.metadata().width,
                video.metadata().height,
                video.metadata().duration_us
            ),
            (160, 90, 2_000_000)
        );
        assert!(!video.metadata().has_audio);
        assert!(permit.is_allowed() && rx.try_recv().is_err());
        visual.update(|w, cx| {
            w.render_frame(cx);
            assert!(
                w.find("selected-video-metadata")
                    .value()
                    .unwrap()
                    .contains("160 × 90")
            );
            assert!(
                w.find("selected-video-metadata")
                    .value()
                    .unwrap()
                    .contains("2.00 s")
            );
            assert!(w.try_find("selected-photo-preview").is_none());
            assert!(!app.read(cx).video_viewer.active());
            assert_eq!(w.find("send-video").disabled(), Some(true));
            app.update(cx, |v, cx| {
                v.receive(ready_event(generation + 1, 90), w, cx)
            });
            w.render_frame(cx);
            assert_eq!(w.find("send-video").disabled(), Some(true));
            app.update(cx, |v, cx| v.receive(ready_event(generation, 91), w, cx));
            w.render_frame(cx);
            assert_ne!(w.find("send-video").disabled(), Some(true));
        });
        visual.simulate_input("Separate video caption");
        visual.simulate_keystrokes("enter");
        assert!(rx.try_recv().is_err(), "caption Enter never uploads");
        visual.simulate_keystrokes("ctrl-a");
        visual.simulate_input("Reviewed caption");
        visual.update(|w, cx| {
            w.render_frame(cx);
            w.click("send-video", cx);
            w.render_frame(cx);
            assert!(w.find("video-send-status").visible());
            assert!(app.read(cx).attachments.sending(11));
            app.update(cx, |v, cx| {
                v.receive(Event::Sent { chat_id: 11 }, w, cx);
                v.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 92,
                        outcome: O::Sent,
                    }),
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            assert!(app.read(cx).attachments.sending(11));
            assert_eq!(app.read(cx).conversation.draft(11), "Keep ordinary draft");
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Confirm{chat_id:11,generation:g,token:91,caption,..}))if g==generation&&caption=="Reviewed caption")
        );
        assert!(rx.try_recv().is_err());
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 91,
                        outcome: O::Sent,
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(!app.read(cx).attachments.reviewing(11));
            assert_eq!(app.read(cx).conversation.draft(11), "Keep ordinary draft");
            assert_eq!(
                app.read(cx).conversation.messages.len(),
                1,
                "no synthetic video in ordinary transcript"
            );
        });
        assert!(rx.try_recv().is_err());
    }

    #[gpui_kit::test]
    fn video_and_comment_sends_share_exact_canonical_reservation_without_clearing_drafts(
        cx: &mut TestAppContext,
    ) {
        use crate::thread_view::CommentDraftKey;
        use telegram_core::{
            forum::{ConversationKey as K, TopicSendOutcome},
            thread::{ThreadCommand as C, ThreadEvent as T, ThreadSource},
        };
        let clip = Clip::new();
        let (app, mut visual, rx) = active(cx);
        let target = CommentDraftKey {
            source: ThreadSource {
                chat_id: 22,
                message_id: 1,
            },
            key: K::thread(11, 700),
        };
        visual.simulate_input("Ordinary retained draft");
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(
                    Event::Chats(vec![video_chat(11, true), chat(22, false)]),
                    w,
                    cx,
                );
                v.review_video_fixture(11, clip.path.clone(), w, cx)
                    .unwrap();
            });
            w.render_frame(cx);
        });
        let Ok(Command::VideoUpload(V::Review {
            chat_id: 11,
            generation,
            permit,
            ..
        })) = rx.try_recv()
        else {
            panic!("exact selected video")
        };
        visual.update(|w, cx| {
            app.update(cx, |v, cx| v.receive(ready_event(generation, 91), w, cx));
            w.render_frame(cx);
            w.click("send-video", cx);
            w.render_frame(cx);
            app.update(cx, |v, cx| {
                v.open_chat(22, w, cx);
                v.receive(
                    Event::Messages {
                        chat_id: 22,
                        messages: vec![channel_post_fixture(22, 1, Some(0))],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                );
                v.receive(
                    Event::HistorySettled {
                        chat_id: 22,
                        from_message_id: 0,
                    },
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
        });
        assert!(
            matches!(rx.try_recv(), Ok(Command::VideoUpload(V::Confirm{chat_id:11,generation:g,token:91,..}))if g==generation)
        );
        assert!(
            matches!(rx.try_recv(), Ok(Command::VideoUpload(V::Cancel{chat_id:11,generation:g}))if g==generation)
        );
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
        assert!(!permit.is_allowed());
        open_writable_comment_fixture(&app, &mut visual, &rx, target, 1);
        visual.simulate_input("Comment retained draft");
        visual.simulate_keystrokes("enter");
        assert!(rx.try_recv().is_err());
        visual.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("send-comment").disabled(), Some(true));
            app.update(cx, |v, cx| {
                v.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 91,
                        outcome: O::Unverified("Native video unverified".into()),
                    }),
                    w,
                    cx,
                );
                v.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 92,
                        outcome: O::Sent,
                    }),
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            assert_eq!(w.find("send-comment").disabled(), Some(true));
            app.update(cx, |v, cx| {
                v.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation,
                        token: 91,
                        outcome: O::Sent,
                    }),
                    w,
                    cx,
                );
                assert_eq!(v.conversation.draft(11), "Ordinary retained draft");
                assert_eq!(v.thread_view.draft(target), "Comment retained draft");
                assert!(
                    v.thread_view
                        .editor(target, 1)
                        .unwrap()
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(w)
                );
            });
            w.render_frame(cx);
            assert_ne!(w.find("send-comment").disabled(), Some(true));
            w.click("send-comment", cx);
            w.render_frame(cx);
        });
        let Ok(Command::Thread(C::SendText {
            source,
            key,
            operation,
            draft_revision,
            text,
            ..
        })) = rx.try_recv()
        else {
            panic!("exact comment send")
        };
        assert_eq!(
            (source, key, text.as_str()),
            (target.source, target.key, "Comment retained draft")
        );
        visual.update(|w, cx| {
            w.click("thread-back-channel", cx);
            app.update(cx, |v, cx| {
                v.open_chat(11, w, cx);
                v.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![message()],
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
                assert!(v.scoped_chat_busy(11));
                assert!(
                    v.review_video_fixture(11, clip.path.clone(), w, cx)
                        .is_err()
                );
                assert_eq!(v.conversation.draft(11), "Ordinary retained draft");
            });
            w.render_frame(cx);
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::Thread(C::Close{source,generation:1}))if source==target.source)
        );
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(rx.try_recv().is_err());
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(
                    Event::Thread(T::SendResult {
                        source,
                        key,
                        operation,
                        draft_revision,
                        outcome: TopicSendOutcome::Delivered { message_id: 901 },
                    }),
                    w,
                    cx,
                );
                assert!(!v.scoped_chat_busy(11));
                v.review_video_fixture(11, clip.path.clone(), w, cx)
                    .unwrap();
                assert_eq!(v.conversation.draft(11), "Ordinary retained draft");
            });
            w.render_frame(cx);
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::VideoUpload(V::Review { chat_id: 11, .. }))
        ));
        assert!(
            rx.try_recv().is_err(),
            "A fresh explicit Send is still required"
        );
    }

    #[gpui_kit::test]
    fn global_search_revokes_reviewed_video_permit_without_sending_or_losing_draft(
        cx: &mut TestAppContext,
    ) {
        let clip = Clip::new();
        let (app, mut visual, rx) = active(cx);
        visual.simulate_input("Keep ordinary draft");
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(
                    Event::Chats(vec![video_chat(11, true), video_chat(22, true)]),
                    w,
                    cx,
                );
                v.review_video_fixture(11, clip.path.clone(), w, cx)
                    .unwrap();
            });
            w.render_frame(cx);
        });
        let Ok(Command::VideoUpload(V::Review {
            generation, permit, ..
        })) = rx.try_recv()
        else {
            panic!("review")
        };
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.begin_search(crate::discovery::SearchScope::Chats, w, cx)
            });
            w.render_frame(cx);
            assert!(!permit.is_allowed());
            w.click("search-mode-messages", cx);
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Cancel{chat_id:11,generation:g}))if g==generation)
        );
        assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
        visual.simulate_input("review");
        visual.simulate_keystrokes("enter");
        assert!(
            matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{generation:1,query,offset,dates})if dates==Default::default()&&query=="review"&&offset.is_empty())
        );
        visual.update(|w, cx| {
            app.update(cx, |v, cx| v.receive(ready_event(generation, 12), w, cx));
            w.render_frame(cx);
            assert!(!permit.is_allowed());
            assert!(
                app.read(cx)
                    .discovery
                    .searching(crate::discovery::SearchScope::GlobalMessages)
            );
            assert_eq!(app.read(cx).conversation.draft(11), "Keep ordinary draft");
        });
        assert!(
            rx.try_recv().is_err(),
            "no hidden video confirmation or automatic search action"
        );
    }
    #[gpui_kit::test]
    fn video_review_scope_revokes_exact_permit_and_does_not_resume_or_clear_other_chat(
        cx: &mut TestAppContext,
    ) {
        let clip = Clip::new();
        let (app, mut visual, rx) = active(cx);
        visual.simulate_input("Ordinary source draft");
        visual.update(|w, cx| {
            app.update(cx, |v, cx| {
                v.receive(
                    Event::Chats(vec![video_chat(11, true), video_chat(22, true)]),
                    w,
                    cx,
                );
                v.review_video_fixture(11, clip.path.clone(), w, cx)
                    .unwrap();
            });
            w.render_frame(cx);
        });
        let Ok(Command::VideoUpload(V::Review {
            chat_id: 11,
            generation: g1,
            permit: old,
            ..
        })) = rx.try_recv()
        else {
            panic!("review");
        };
        visual.update(|w, cx| {
            app.update(cx, |v, cx| v.open_chat(22, w, cx));
            w.render_frame(cx);
            assert!(!old.is_allowed());
            app.update(cx, |v, cx| v.receive(ready_event(g1, 12), w, cx));
            w.render_frame(cx);
            assert!(w.try_find("send-video").is_none());
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Cancel{chat_id:11,generation:g}))if g==g1)
        );
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
        assert!(rx.try_recv().is_err());
        visual.simulate_input("Second chat draft");
        visual.update(|w, cx| {
            app.update(cx, |v, cx| v.open_chat(11, w, cx));
            w.render_frame(cx);
            assert!(w.find("review-video-again").visible());
            w.click("review-video-again", cx);
        });
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        let Ok(Command::VideoUpload(V::Review {
            chat_id: 11,
            generation: g2,
            permit,
            ..
        })) = rx.try_recv()
        else {
            panic!("explicit rereview");
        };
        assert_ne!(g1, g2);
        assert!(permit.is_allowed());
        visual.update(|w, cx| {
            app.update(cx, |v, cx| v.receive(ready_event(g2, 13), w, cx));
            w.render_frame(cx);
            w.click("send-video", cx);
            w.render_frame(cx);
            app.update(cx, |v, cx| v.open_chat(22, w, cx));
            w.render_frame(cx);
            assert!(!permit.is_allowed());
            app.update(cx, |v, cx| {
                v.receive(
                    Event::VideoUpload(E::Result {
                        chat_id: 11,
                        generation: g2,
                        token: 13,
                        outcome: O::Unverified("Fixture: native unknown".into()),
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert_eq!(
                app.read(cx).composer.read(cx).value().as_ref(),
                "Second chat draft"
            );
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Confirm{chat_id:11,generation:g,token:13,..}))if g==g2)
        );
        assert!(
            matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Cancel{chat_id:11,generation:g}))if g==g2)
        );
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
        assert!(rx.try_recv().is_err());
        visual.update(|w, cx| {
            app.update(cx, |v, cx| v.open_chat(11, w, cx));
            w.render_frame(cx);
            assert_eq!(w.find("send-video").disabled(), Some(true));
            assert!(
                w.find("video-send-status")
                    .value()
                    .unwrap()
                    .contains("Do not resend")
            );
            assert_eq!(app.read(cx).conversation.draft(11), "Ordinary source draft");
            w.click("send-video", cx);
        });
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(rx.try_recv().is_err(), "unknown delivery cannot resend");
    }
}

#[cfg(all(unix, feature = "native-video"))]
#[path = "video_upload_visual.rs"]
mod video_upload_visual;

#[path = "self_profile_ui_tests.rs"]
mod self_profile_ui_tests;
fn delivery_chat(id: i64, write: bool, allowed: Option<bool>) -> Chat {
    let mut c = chat(id, write);
    c.can_send_with_options = allowed;
    c
}
fn delivery_ready(chat_id: i64, generation: u64, token: u64, native: i64) -> Event {
    Event::TextDeliveryReady {
        chat_id,
        generation,
        result: Ok(telegram_core::TextDeliveryLimits {
            token,
            native_unix_time: native,
            earliest_send_at: native + 120,
            latest_send_at: (native + 367 * 86400).min(i64::from(i32::MAX)),
        }),
    }
}
fn open_delivery_option(w: &mut gpui_kit::Window, cx: &mut gpui_kit::App, index: usize) {
    w.within("send-options").click("popup", cx);
    w.render_frame(cx);
    assert!(w.within("popup-menu").find(index).visible());
    w.within("popup-menu").click(index, cx);
    w.render_frame(cx);
}
fn fixture_set_schedule(
    app: &Entity<Desktop>,
    unix: i64,
    w: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    let date = app.read(cx).delivery_date_fixture().unwrap();
    let local = jiff::Timestamp::from_second(unix)
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::system())
        .datetime();
    let value = gpui_kit::component::date_picker::DateTime::Single(Some(
        local.to_string().parse().unwrap(),
    ));
    date.update(cx, |s, cx| s.set_date_time(value, w, cx));
}
#[gpui_kit::test]
fn silent_delivery_is_explicit_capability_checked_and_never_uses_generic_sent(
    cx: &mut TestAppContext,
) {
    use telegram_core::{TextDeliveryMode as M, TextDeliveryOutcome as O};
    let (app, mut visual, rx) = active(cx);
    let now = jiff::Timestamp::now().as_second();
    visual.update(|w, cx| {
        assert!(w.try_find("send-options").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![delivery_chat(11, true, Some(true))]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.within("send-options").click("popup", cx);
        w.render_frame(cx);
        assert_eq!(w.within("popup-menu").find(0usize).disabled(), Some(true));
        assert_eq!(w.within("popup-menu").find(1usize).disabled(), Some(true));
        assert_eq!(
            w.within("popup-menu").find(3usize).label(),
            Some("Scheduled messages…")
        );
    });
    visual.simulate_keystrokes("escape");
    visual.update(|w, cx| app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx))));
    visual.simulate_input("Quiet note");
    visual.update(|w, cx| {
        open_delivery_option(w, cx, 0);
        assert!(w.find("delivery-checking").visible());
        assert!(w.try_find("delivery-confirm").is_none());
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 99, 7, now), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("delivery-confirm").is_none());
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 1, 9, now), w, cx));
        w.render_frame(cx);
        assert_eq!(w.find("delivery-preview").value(), Some("Quiet note"));
        assert!(w.find("delivery-confirm").visible());
        w.blur(cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(rx.try_recv().is_err(), "native review doesn't send");
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "bare Enter doesn't send silently");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("delivery-confirm", cx);
        w.render_frame(cx);
        assert!(w.find("delivery-pending").visible());
        assert!(w.try_find("delivery-confirm").is_none());
        app.update(cx, |v, cx| v.receive(Event::Sent { chat_id: 11 }, w, cx));
        w.render_frame(cx);
        assert!(w.find("delivery-pending").visible());
        assert_eq!(app.read(cx).conversation.draft(11), "Quiet note");
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 999,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("delivery-pending").visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SendTextWithOptions{chat_id:11,generation:1,token:9,text,spans,mode:M::Silent}) if text=="Quiet note"&&spans.is_empty())
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 9,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("delivery-preview").is_none());
        assert!(app.read(cx).conversation.draft(11).is_empty());
        assert!(app.read(cx).composer.read(cx).value().is_empty());
        assert_eq!(
            app.read(cx).conversation.messages.len(),
            1,
            "no synthetic timeline message"
        );
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn scheduled_text_uses_native_picker_exact_utc_and_keeps_newer_formatted_draft_and_real_list(
    cx: &mut TestAppContext,
) {
    use telegram_core::{
        ScheduledList, ScheduledMessage, ScheduledStatus as S, ScheduledWhen as W,
        TextDeliveryMode as M, TextDeliveryOutcome as O, TextKind, TextSpan,
    };
    let (app, mut visual, rx) = active(cx);
    let now = jiff::Timestamp::now().as_second();
    let scheduled = (now + 600 + 59).div_euclid(60) * 60;
    visual.simulate_input("abcd");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![delivery_chat(11, true, Some(true))]),
                w,
                cx,
            );
            v.composer
                .update(cx, |s, cx| s.set_selected_range(1..3, cx));
        });
        w.render_frame(cx);
        w.click("format-selection", cx);
        w.render_frame(cx);
        w.click(("draft-style", TextKind::Spoiler as usize), cx);
        w.render_frame(cx);
        open_delivery_option(w, cx, 1);
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 1, 42, now), w, cx));
        w.render_frame(cx);
        assert_eq!(w.find("delivery-preview").value(), Some("a[Spoiler]d"));
        let id = app.read(cx).delivery_date_fixture().unwrap().entity_id();
        w.within("schedule-time-picker")
            .click(("date-picker", id), cx);
        w.render_frame(cx);
        assert_eq!(w.find(("date-picker", id)).expanded(), Some(true));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "picker Enter never schedules");
    visual.update(|w, cx| {
        w.render_frame(cx);
        let id = app.read(cx).delivery_date_fixture().unwrap().entity_id();
        if w.find(("date-picker", id)).expanded() == Some(true) {
            w.within("schedule-time-picker")
                .click(("date-picker", id), cx);
        }
        // A native calendar value outside the future window cannot be sent.
        fixture_set_schedule(&app, now - 3600, w, cx);
        w.render_frame(cx);
        assert!(w.find("schedule-time-error").visible());
        assert_eq!(w.find("delivery-confirm").disabled(), Some(true));
        // Set the test calendar date, then enter the reviewed minute using
        // the actual native segmented time field, not a direct state write.
        let local = jiff::Timestamp::from_second(scheduled)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::system());
        let minute = local.minute();
        let other_minute = if minute == 0 { 1 } else { 0 };
        let initial = scheduled + i64::from(other_minute - minute) * 60;
        fixture_set_schedule(&app, initial, w, cx);
        w.render_frame(cx);
        w.within("schedule-time-picker")
            .click(("date-picker", id), cx);
        w.render_frame(cx);
        w.within("time").click("minute", cx);
        for key in format!("{minute:02}").chars() {
            w.press(&key.to_string(), cx);
        }
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        let id = app.read(cx).delivery_date_fixture().unwrap().entity_id();
        if w.find(("date-picker", id)).expanded() == Some(true) {
            w.within("schedule-time-picker")
                .click(("date-picker", id), cx);
            w.render_frame(cx);
        }
        assert_eq!(app.read(cx).delivery_selection_fixture(cx), Some(scheduled));
        let expected = jiff::Timestamp::from_second(scheduled)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .strftime("%Y-%m-%d %H:%M UTC")
            .to_string();
        assert_eq!(
            w.find("schedule-utc-review").value(),
            Some(expected.as_str())
        );
        assert!(
            w.find("schedule-local-review")
                .value()
                .unwrap()
                .contains("UTC")
        );
        w.click("schedule-silent", cx);
        w.click("delivery-confirm", cx);
        w.render_frame(cx);
        w.click("delivery-cancel", cx);
        w.render_frame(cx);
        assert!(w.find("text-delivery-status").visible());
        assert_eq!(w.find("send-message").disabled(), Some(true));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SendTextWithOptions{chat_id:11,generation:1,token:42,text,spans,mode:M::Scheduled{send_date,silent:true}})if text=="abcd"&&spans==vec![TextSpan{range:1..3,kind:TextKind::Spoiler}]&&send_date==scheduled)
    );
    assert!(
        rx.try_recv().is_err(),
        "closing submitted review doesn't cancel native schedule"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer
                .update(cx, |s, cx| s.set_selected_range(1..3, cx));
        });
        w.render_frame(cx);
        w.click("format-selection", cx);
        w.render_frame(cx);
        w.click(("draft-style", TextKind::Bold as usize), cx);
        w.render_frame(cx);
        // Same text, newer formatting revision. Actual scheduled outcome
        // must not erase the user's now-newer draft.
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "abcd");
        open_delivery_option(w, cx, 3);
        assert!(w.find("scheduled-list-loading").visible());
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 42,
                    outcome: O::Scheduled {
                        message_id: 555,
                        send_date: scheduled,
                    },
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("scheduled-list-loading").visible());
        assert_eq!(
            app.read(cx).conversation.messages.len(),
            1,
            "no future message invented in ordinary transcript"
        );
        assert_eq!(app.read(cx).conversation.draft(11), "abcd");
        assert!(
            app.read(cx)
                .rich
                .spans(11, "abcd")
                .unwrap()
                .contains(&TextSpan {
                    range: 1..3,
                    kind: TextKind::Bold
                })
        );
        assert!(
            w.try_find(("scheduled-row", 555u64)).is_none(),
            "acknowledgement is not a native list response"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::ScheduledMessages {
                    chat_id: 11,
                    generation: 2,
                    result: Ok(ScheduledList {
                        messages: vec![
                            ScheduledMessage {
                                may_edit_time: false,
                                may_remove: false,
                                message_id: 555,
                                preview: "a[Spoiler]d".into(),
                                when: W::AtDate {
                                    send_date: scheduled,
                                    repeat_period: 0,
                                },
                                status: S::Scheduled,
                            },
                            ScheduledMessage {
                                may_edit_time: false,
                                may_remove: false,
                                message_id: 556,
                                preview: "When online".into(),
                                when: W::WhenOnline,
                                status: S::Pending,
                            },
                        ],
                        truncated: false,
                    }),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("scheduled-row", 555u64)).visible());
        assert!(w.find(("scheduled-row", 556u64)).visible());
        w.click("scheduled-list-refresh", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| {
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
            v.receive(
                Event::ScheduledMessages {
                    chat_id: 11,
                    generation: 3,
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
        w.click("scheduled-list-close", cx);
        w.render_frame(cx);
        assert!(
            w.find("text-delivery-status")
                .value()
                .unwrap()
                .contains("Not delivered yet")
        );
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "abcd");
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestScheduledMessages {
            chat_id: 11,
            generation: 3
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "scheduled list is read-only and explicit"
    );
}

#[gpui_kit::test]
fn delivery_scope_cancels_exact_queued_review_and_late_terminal_never_steals_settings_or_login_focus(
    cx: &mut TestAppContext,
) {
    use telegram_core::{TextDeliveryOutcome as O, settings::SettingsCommand as S};
    let (app, mut visual, rx) = active(cx);
    let now = jiff::Timestamp::now().as_second();
    visual.simulate_input("Original unsent text");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![
                    delivery_chat(11, true, Some(true)),
                    delivery_chat(22, true, Some(true)),
                ]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        open_delivery_option(w, cx, 0);
        assert!(w.find("delivery-checking").visible());
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.open_chat(22, w, cx));
        w.render_frame(cx);
        assert!(w.try_find("delivery-preview").is_none());
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 1, 50, now), w, cx));
        w.render_frame(cx);
        assert!(
            w.try_find("delivery-preview").is_none(),
            "a late old grant cannot remount review"
        );
        app.update(cx, |v, cx| v.open_chat(11, w, cx));
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Original unsent text"
        );
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        open_delivery_option(w, cx, 0);
        assert!(w.find("delivery-checking").visible());
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 2, 51, now), w, cx));
        w.render_frame(cx);
        w.click("delivery-confirm", cx);
        w.render_frame(cx);
        w.click("delivery-cancel", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SendTextWithOptions {
            chat_id: 11,
            generation: 2,
            token: 51,
            ..
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 2,
                    token: 51,
                    outcome: O::Unverified("Native result ambiguous".into()),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(w.find("send-message").disabled(), Some(true));
        assert_eq!(app.read(cx).conversation.draft(11), "Original unsent text");
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 2,
                    token: 51,
                    outcome: O::Sent,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).conversation.draft(11).is_empty());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelTextDelivery {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "actual scope transition requests cancellation once, dispatched result remains exact"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
    });
    visual.simulate_input("New private text");
    visual.update(|w, cx| {
        w.render_frame(cx);
        open_delivery_option(w, cx, 1);
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx);
            v.receive(delivery_ready(11, 3, 52, now), w, cx);
        });
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        assert!(w.try_find("delivery-preview").is_none());
        assert!(w.find("account-submit").visible());
        assert!(
            app.read(cx)
                .account
                .phone
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
    });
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
    assert!(rx.try_recv().is_err());
}

#[path = "text_delivery_visual.rs"]
mod text_delivery_visual;

fn flush_transcript_page(cx: &mut TestAppContext, visual: &mut VisualTestContext) {
    visual.update(|w, cx| w.render_frame(cx));
    cx.run_until_parked();
    visual.update(|w, cx| w.render_frame(cx));
    cx.run_until_parked();
}
fn reading_rows(chat_id: i64, first: i64, count: usize) -> Vec<Message> {
    (0..count)
        .map(|i| {
            let mut m = message();
            m.chat_id = chat_id;
            m.id = first + i as i64;
            m.outgoing = false;
            m.sender = if i % 7 == 0 { "Ada" } else { "Mika" }.into();
            m.timestamp = 1_798_688_000 + i as i64 * 60;
            m.text = format!(
                "Message {} {}",
                i + 1,
                if i % 5 == 0 {
                    "with a little more transcript content\nA second line\nA third line"
                } else {
                    "short note"
                }
            );
            m
        })
        .collect()
}
#[gpui_kit::test]
fn native_tab_reaches_ordinary_transcript_and_pages_only_with_reading_focus(
    cx: &mut TestAppContext,
) {
    use gpui_kit::EntityInputHandler as _;
    use telegram_core::settings::SettingsCommand as S;
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: reading_rows(11, 100, 60),
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.history.update(cx, |s, cx| s.scroll_to_end(cx));
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
    });
    let mut reached = false;
    for _ in 0..80 {
        visual.simulate_keystrokes("shift-tab");
        if visual.update(|w, cx| {
            w.render_frame(cx);
            app.read(cx).reading_focus.is_focused(w)
        }) {
            reached = true;
            break;
        }
    }
    assert!(
        reached,
        "native tab traversal must reach the tracked transcript handle"
    );
    visual.update(|w, cx| {
        let actual = PaintedTree::capture(w, cx);
        actual.focused("Region", "Message history");
        actual.has_action(actual.named("Region", "Message history"), "Focus");
        let items = actual.list_items("Message history");
        assert!(!items.is_empty());
        assert!(items.iter().all(|id| {
            actual.node(id)["aria"]["label"]
                .as_str()
                .is_some_and(|s| s.starts_with("Ada, ") || s.starts_with("Mika, "))
        }));
    });
    visual.simulate_keystrokes("home");
    flush_transcript_page(cx, &mut visual);
    let top = visual.update(|_, cx| app.read(cx).history.read(cx).logical_scroll_top());
    assert_eq!(top.item_ix, 0);
    visual.simulate_keystrokes("pagedown");
    flush_transcript_page(cx, &mut visual);
    let down = visual.update(|_, cx| app.read(cx).history.read(cx).logical_scroll_top());
    assert!(
        down.item_ix > top.item_ix,
        "native PageDown did not advance: {down:?}"
    );
    visual.simulate_keystrokes("end");
    flush_transcript_page(cx, &mut visual);
    assert!(visual.update(|_, cx| app.read(cx).history.read(cx).is_following_tail()));
    visual.simulate_keystrokes("pageup");
    flush_transcript_page(cx, &mut visual);
    let before = visual.update(|_, cx| {
        let history = app.read(cx).history.read(cx);
        assert!(!history.is_following_tail());
        let offset = history.logical_scroll_top();
        assert!(offset.item_ix < 60 && offset.item_ix > 0);
        offset
    });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| {
                s.focus(w, cx);
                s.replace_and_mark_text_in_range(None, "あ", Some(1..1), w, cx);
            });
        });
        assert!(app.read(cx).composer.read(cx).is_composing());
    });
    visual.simulate_keystrokes("home end pageup pagedown");
    flush_transcript_page(cx, &mut visual);
    assert_eq!(
        visual.update(|_, cx| app.read(cx).history.read(cx).logical_scroll_top()),
        before
    );
    assert!(
        rx.try_recv().is_err(),
        "history navigation never sends or requests network"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| s.unmark_text(w, cx));
            v.reading_focus.focus(w, cx);
            v.show_settings(w, cx);
        });
        let actual = PaintedTree::capture(w, cx);
        assert!(actual.lacks_name("Region", "Message history"));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    visual.simulate_keystrokes("home end pageup pagedown");
    flush_transcript_page(cx, &mut visual);
    assert_eq!(
        visual.update(|_, cx| app.read(cx).history.read(cx).logical_scroll_top()),
        before
    );
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn forum_transcript_native_page_keys_leave_ordinary_scroll_state_untouched(
    cx: &mut TestAppContext,
) {
    use telegram_core::forum::{ConversationKey as K, ForumEvent as E};
    let (app, mut visual, rx) = enter_writable_forum(cx);
    visual.simulate_accessibility_activation();
    let key = K::forum(11, 1);
    let ordinary = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Forum(E::History {
                    key,
                    generation: 2,
                    messages: reading_rows(11, 300, 48),
                    has_more: false,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).reading_focus.is_focused(w));
        let actual = PaintedTree::capture(w, cx);
        actual.focused("Region", "Topic history");
        assert!(actual.lacks_name("Region", "Message history"));
        assert!(!actual.list_items("Topic history").is_empty());
        app.read(cx).history.read(cx).logical_scroll_top()
    });
    visual.simulate_keystrokes("home pagedown");
    flush_transcript_page(cx, &mut visual);
    let offset = visual.update(|_, cx| app.read(cx).forum_history.read(cx).logical_scroll_top());
    assert!(
        offset.item_ix > 0 && offset.item_ix < 48,
        "forum page offset {offset:?}"
    );
    visual.simulate_keystrokes("end");
    flush_transcript_page(cx, &mut visual);
    assert!(visual.update(|_, cx| app.read(cx).forum_history.read(cx).is_following_tail()));
    visual.simulate_keystrokes("pageup");
    flush_transcript_page(cx, &mut visual);
    visual.update(|_, cx| {
        assert!(!app.read(cx).forum_history.read(cx).is_following_tail());
        assert_eq!(app.read(cx).history.read(cx).logical_scroll_top(), ordinary);
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn native_comment_count_pointer_and_tab_review_never_infer_access_and_root_grouping_is_real(
    cx: &mut TestAppContext,
) {
    use crate::message_actions::Target;
    use telegram_core::{
        TextFormatting, TextKind, TextSpan,
        forum::ConversationKey as K,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(channel_post_fixture(11, 1, Some(2))), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("review-comments", 1u64)).visible());
        let actual = PaintedTree::capture(w, cx);
        let button = actual.named("Button", "Review comments: 2 comments");
        actual.has_action(button, "Click");
        actual.has_action(button, "Focus");
        w.click(("review-comments", 1u64), cx);
        w.render_frame(cx);
        assert!(w.try_find("comments-action").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(comment_grants(11, 1, false), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("comments-action").is_none());
        w.close_dialog(cx);
        w.render_frame(cx);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            !w.has_active_dialog(cx),
            "the earlier pointer dialog must be fully dismissed before keyboard review"
        );
        app.update(cx, |v, cx| v.composer.update(cx, |s, cx| s.focus(w, cx)));
        w.render_frame(cx);
    });
    let mut focused = false;
    for _ in 0..40 {
        if visual.update(|w, cx| {
            w.render_frame(cx);
            w.find(("review-comments", 1u64)).focused() == Some(true)
        }) {
            focused = true;
            break;
        }
        visual.simulate_keystrokes("tab");
    }
    assert!(focused, "native Tab did not reach the comment count button");
    visual.update(|w, cx| {
        PaintedTree::capture(w, cx).focused("Button", "Review comments: 2 comments");
        w.press("space", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(comment_grants(22, 1, true), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("comments-action").is_none());
        app.update(cx, |v, cx| {
            v.receive(
                Event::MessageActions {
                    chat_id: 11,
                    message_id: 1,
                    can_reply: true,
                    can_edit: false,
                    can_forward: true,
                    can_react: false,
                    can_comments: true,
                    can_read_date: false,
                    delete_self: false,
                    delete_all: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("comments-action").visible());
        assert!(
            w.try_find("reply-action").is_none(),
            "focused review doesn't show other actions"
        );
    });
    assert!(
        rx.try_recv().is_err(),
        "permission alone never opens a discussion"
    );
    visual.update(|w, cx| w.click("comments-action", cx));
    let source = ThreadSource {
        chat_id: 11,
        message_id: 1,
    };
    let key = K::thread(77, 700);
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source:s,generation:1}))if s==source)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut root = comment_message(77, 700, "Root xThreadSecret9");
            root.timestamp = 1_798_688_000;
            root.formatting = TextFormatting::Styled(vec![TextSpan {
                range: 5..19,
                kind: TextKind::Spoiler,
            }]);
            let mut one = comment_message(77, 810, "First comment");
            one.timestamp = root.timestamp + 30;
            one.reply_to_id = Some(700);
            let mut two = comment_message(77, 820, "Second comment");
            two.timestamp = root.timestamp + 60;
            two.reply_to_id = Some(810);
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Discussion".into(),
                    comment_count: Some(2),
                    roots: vec![root],
                    messages: vec![one, two],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            // A delayed pointer/keyboard callback from the now-hidden source.
            v.review_comments(
                Target {
                    chat: 11,
                    message: 1,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("discussion-root-label", 700u64)).visible());
        assert!(w.find(("transcript-day", 700u64)).visible());
        assert!(w.try_find(("transcript-day", 810u64)).is_none());
        assert!(w.find(("scoped-sender", 700u64)).visible());
        assert!(
            w.find(("scoped-sender", 810u64)).visible(),
            "root boundary starts a group"
        );
        assert!(
            w.try_find(("scoped-sender", 820u64)).is_none(),
            "same sender/day/time stays grouped"
        );
        assert!(w.find(("thread-body", 820u64)).visible());
        assert!(w.try_find(("review-comments", 1u64)).is_none());
        let actual = PaintedTree::capture(w, cx);
        let rows = actual.list_items("Channel comments transcript");
        assert_eq!(
            rows.len(),
            3,
            "exact roots and comments are native list items"
        );
        assert!(rows.iter().all(|id| {
            actual.node(id)["aria"]["label"]
                .as_str()
                .is_some_and(|s| s.starts_with("Discussion member, "))
        }));
        assert_eq!(actual.label_values("Discussion post"), 1);
        assert_eq!(actual.label_values("2 comments"), 1);
        assert_eq!(
            actual.label_values("Read-only comments. Refresh to check access and new messages."),
            1
        );
        let day = jiff::Timestamp::from_second(1_798_688_000)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d")
            .to_string();
        assert_eq!(actual.label_values(&day), 1);
        assert!(
            rows.iter()
                .any(|id| actual.item_contains_label(id, "Root [Spoiler]")
                    && actual.item_contains_label(id, "Discussion post"))
        );
        assert!(
            rows.iter()
                .any(|id| actual.item_contains_label(id, "First comment")
                    && actual.item_contains_label(id, "Reply to: Root [Spoiler]"))
        );
        assert!(
            rows.iter()
                .any(|id| actual.item_contains_label(id, "Second comment"))
        );
        assert!(actual.lacks_text("xThreadSecret9"));
        assert!(actual.lacks_name("Button", "Review comments: 2 comments"));
    });
    assert!(rx.try_recv().is_err());
    let ordinary = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source,
                    key,
                    generation: 1,
                    discussion_title: "Discussion".into(),
                    comment_count: Some(40),
                    roots: vec![comment_message(77, 700, "Root")],
                    messages: reading_rows(77, 810, 40),
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).reading_focus.is_focused(w));
        app.read(cx).history.read(cx).logical_scroll_top()
    });
    visual.simulate_keystrokes("end");
    flush_transcript_page(cx, &mut visual);
    assert!(visual.update(|_, cx| app.read(cx).thread_history.read(cx).is_following_tail()));
    visual.simulate_keystrokes("pageup");
    flush_transcript_page(cx, &mut visual);
    visual.update(|_, cx| {
        assert!(!app.read(cx).thread_history.read(cx).is_following_tail());
        assert!(
            app.read(cx)
                .thread_history
                .read(cx)
                .logical_scroll_top()
                .item_ix
                < 41
        );
        assert_eq!(app.read(cx).history.read(cx).logical_scroll_top(), ordinary);
    });
    assert!(rx.try_recv().is_err());
}

fn open_writable_comment_fixture(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    target: crate::thread_view::CommentDraftKey,
    generation: u64,
) {
    use telegram_core::thread::{ThreadCommand as C, ThreadEvent as E};
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(channel_post_fixture(
                    target.source.chat_id,
                    target.source.message_id,
                    Some(0),
                )),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("actions", target.source.message_id as u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SelectMessage{chat_id,message_id})if chat_id==target.source.chat_id&&message_id==target.source.message_id)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                comment_grants(target.source.chat_id, target.source.message_id, true),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("comments-action", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Open{source,generation:g}))if source==target.source&&g==generation)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source: target.source,
                    key: target.key,
                    generation,
                    discussion_title: "Linked discussion".into(),
                    comment_count: Some(0),
                    roots: vec![comment_message(
                        target.key.chat_id,
                        target.key.thread_id().unwrap(),
                        "Post",
                    )],
                    messages: vec![],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            v.receive(
                Event::Thread(E::WriteAccess {
                    source: target.source,
                    key: target.key,
                    generation: generation - 1,
                    allowed: true,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(
            w.try_find("send-comment").is_none(),
            "No stale or inferred write grant"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::WriteAccess {
                    source: target.source,
                    key: target.key,
                    generation,
                    allowed: true,
                }),
                w,
                cx,
            );
            v.thread_view
                .editor(target, generation)
                .unwrap()
                .update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
        assert!(w.find("send-comment").visible());
        assert!(w.try_find("send-topic-message").is_none());
        assert!(w.try_find("send-message").is_none());
    });
}

#[gpui_kit::test]
fn native_comment_composer_keeps_source_key_and_same_text_new_revision_across_settings_and_back(
    cx: &mut TestAppContext,
) {
    use crate::thread_view::CommentDraftKey as D;
    use telegram_core::{
        forum::{ConversationKey as K, TopicSendOutcome as O},
        settings::SettingsCommand as S,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_input("Ordinary channel draft");
    let first = D {
        source: ThreadSource {
            chat_id: 11,
            message_id: 1,
        },
        key: K::thread(77, 700),
    };
    let second = D {
        source: ThreadSource {
            chat_id: 11,
            message_id: 2,
        },
        key: K::thread(77, 800),
    };
    open_writable_comment_fixture(&app, &mut visual, &rx, first, 1);
    visual.update(|w, cx| {
        let actual = PaintedTree::capture(w, cx);
        actual.focused(
            "MultilineTextInput",
            "Comment. Enter to send, Shift Enter for a new line.",
        );
        let rows = actual.list_items("Channel comments transcript");
        assert_eq!(rows.len(), 1);
        assert!(actual.item_contains_label(rows[0], "Post"));
        assert!(actual.item_contains_label(rows[0], "Discussion post"));
        assert_eq!(
            actual.label_values("Text only. Refresh to check for replies."),
            1
        );
        assert!(actual.lacks_name("Region", "Message history"));
    });
    visual.simulate_input("Same comment");
    visual.simulate_keystrokes("enter enter");
    let Ok(Command::Thread(C::SendText {
        source,
        key,
        generation: 1,
        operation: 1,
        draft_revision: r1,
        text,
    })) = rx.try_recv()
    else {
        panic!("expected exact comment send");
    };
    assert_eq!(
        (source, key, text.as_str()),
        (first.source, first.key, "Same comment")
    );
    assert!(r1 > 0);
    assert!(rx.try_recv().is_err());
    visual.simulate_input(" newer");
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Same comment");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("send-comment").is_none());
        assert!(app.read(cx).navigation.settings.contains_focused(w, cx));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .thread_view
                .editor(first, 1)
                .unwrap()
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        assert_eq!(w.find("send-comment").disabled(), Some(true));
        w.click("thread-back-channel", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Close{source,generation:1})) if source==first.source)
    );
    open_writable_comment_fixture(&app, &mut visual, &rx, second, 2);
    visual.simulate_input("Same comment");
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "Shared canonical chat is reserved");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::SendResult {
                    source: second.source,
                    key: first.key,
                    operation: 1,
                    draft_revision: r1,
                    outcome: O::Delivered { message_id: 999 },
                }),
                w,
                cx,
            );
            v.receive(
                Event::Thread(E::SendResult {
                    source: first.source,
                    key: first.key,
                    operation: 1,
                    draft_revision: r1 + 1,
                    outcome: O::Delivered { message_id: 998 },
                }),
                w,
                cx,
            );
            v.receive(Event::Sent { chat_id: 77 }, w, cx);
            assert!(v.thread_view.chat_busy(77));
            v.receive(
                Event::Thread(E::SendResult {
                    source: first.source,
                    key: first.key,
                    operation: 1,
                    draft_revision: r1,
                    outcome: O::Delivered { message_id: 901 },
                }),
                w,
                cx,
            );
            assert!(!v.thread_view.chat_busy(77));
            assert_eq!(
                v.thread_view.draft(first),
                "Same comment",
                "new same-text revision retained"
            );
            assert_eq!(
                v.thread_view.draft(second),
                "Same comment",
                "different source draft retained"
            );
            assert_eq!(v.conversation.draft(11), "Ordinary channel draft");
        });
        w.render_frame(cx);
        assert_ne!(w.find("send-comment").disabled(), Some(true));
        w.click("send-comment", cx);
    });
    let Ok(Command::Thread(C::SendText {
        source,
        key,
        generation: 2,
        operation: 2,
        draft_revision: r2,
        text,
    })) = rx.try_recv()
    else {
        panic!("second exact comment");
    };
    assert_eq!(
        (source, key, text.as_str()),
        (second.source, second.key, "Same comment")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::SendResult {
                    source: second.source,
                    key: second.key,
                    operation: 2,
                    draft_revision: r2,
                    outcome: O::Unverified("Delivery unverified".into()),
                }),
                w,
                cx,
            );
            assert!(v.thread_view.chat_busy(77));
        });
        w.render_frame(cx);
        assert_eq!(w.find("send-comment").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::SendResult {
                    source: second.source,
                    key: second.key,
                    operation: 2,
                    draft_revision: r2,
                    outcome: O::Delivered { message_id: 902 },
                }),
                w,
                cx,
            );
            assert_eq!(v.thread_view.draft(second), "");
            assert_eq!(v.thread_view.draft(first), "Same comment");
        });
        w.render_frame(cx);
        assert_eq!(w.find("send-comment").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn comment_ime_permissions_and_explicit_refresh_never_submit_hidden_or_marked_drafts(
    cx: &mut TestAppContext,
) {
    use crate::thread_view::CommentDraftKey as D;
    use gpui_kit::EntityInputHandler as _;
    use telegram_core::{
        forum::ConversationKey as K,
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    let target = D {
        source: ThreadSource {
            chat_id: 11,
            message_id: 1,
        },
        key: K::thread(77, 700),
    };
    open_writable_comment_fixture(&app, &mut visual, &rx, target, 1);
    visual.simulate_input("Comment ");
    // The native input owns composition; an Enter that commits it is not a send.
    visual.update(|w, cx| {
        let editor = app.read(cx).thread_view.editor(target, 1).unwrap();
        editor.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "marked", Some(6..6), w, cx)
        });
        assert!(editor.read(cx).is_composing());
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::WriteAccess {
                    source: target.source,
                    key: target.key,
                    generation: 1,
                    allowed: false,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("send-comment").is_none());
        assert!(app.read(cx).reading_focus.is_focused(w));
        assert_eq!(app.read(cx).thread_view.draft(target), "Comment marked");
        w.click("thread-refresh", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::Refresh{source,key,generation:1}))if source==target.source&&key==target.key)
    );
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::History {
                    source: target.source,
                    key: target.key,
                    generation: 1,
                    discussion_title: "Linked discussion".into(),
                    comment_count: Some(0),
                    roots: vec![comment_message(77, 700, "Post")],
                    messages: vec![],
                    next_from: None,
                    loading: false,
                    failed_from: None,
                }),
                w,
                cx,
            );
            v.receive(
                Event::Thread(E::WriteAccess {
                    source: target.source,
                    key: target.key,
                    generation: 1,
                    allowed: true,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("send-comment").visible());
        assert_eq!(
            app.read(cx)
                .thread_view
                .editor(target, 1)
                .unwrap()
                .read(cx)
                .value()
                .as_ref(),
            "Comment marked"
        );
        w.click("send-comment", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Thread(C::SendText{source,key,generation:1,text,..}))if source==target.source&&key==target.key&&text=="Comment marked")
    );
    assert!(rx.try_recv().is_err());
}

#[path = "read_receipt_ui_tests.rs"]
mod read_receipt_ui_tests;

#[gpui_kit::test]
fn scheduled_and_comment_sends_share_only_the_exact_canonical_chat_owner(cx: &mut TestAppContext) {
    use crate::thread_view::CommentDraftKey;
    use telegram_core::{
        TextDeliveryMode as M, TextDeliveryOutcome as O,
        forum::{ConversationKey as K, TopicSendOutcome},
        thread::{ThreadCommand as C, ThreadEvent as E, ThreadSource},
    };
    let (app, mut visual, rx) = active(cx);
    let now = jiff::Timestamp::now().as_second();
    let send_at = (now + 600 + 59).div_euclid(60) * 60;
    let target = CommentDraftKey {
        source: ThreadSource {
            chat_id: 22,
            message_id: 1,
        },
        key: K::thread(11, 700),
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Chats(vec![delivery_chat(11, true, Some(true)), chat(22, false)]),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    visual.simulate_input("Scheduled discussion draft");
    visual.update(|w, cx| {
        open_delivery_option(w, cx, 1);
        app.update(cx, |v, cx| v.receive(delivery_ready(11, 1, 42, now), w, cx));
        fixture_set_schedule(&app, send_at, w, cx);
        w.render_frame(cx);
        w.click("delivery-confirm", cx);
        w.render_frame(cx);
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
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SendTextWithOptions { chat_id: 11, generation: 1, token: 42,
            mode: M::Scheduled { send_date, silent: false }, .. })
            if send_date == send_at
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.open_chat(22, w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 22,
                    messages: vec![channel_post_fixture(22, 1, Some(0))],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 22,
                    from_message_id: 0,
                },
                w,
                cx,
            );
            assert!(v.text_delivery.submitted_in(11));
            assert!(!v.text_delivery.submitted_in(22));
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelTextDelivery {
            chat_id: 11,
            generation: 1
        })
    ));
    assert!(rx.try_recv().is_err());
    open_writable_comment_fixture(&app, &mut visual, &rx, target, 1);
    visual.simulate_input("Comment draft");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "The canonical discussion chat is reserved"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("send-comment").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 42,
                    outcome: O::Unverified("Scheduling is unverified.".into()),
                },
                w,
                cx,
            );
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 43,
                    outcome: O::Scheduled {
                        message_id: 555,
                        send_date: send_at,
                    },
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find("send-comment").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::TextDeliveryResult {
                    chat_id: 11,
                    generation: 1,
                    token: 42,
                    outcome: O::Scheduled {
                        message_id: 555,
                        send_date: send_at,
                    },
                },
                w,
                cx,
            );
            assert!(v.conversation.draft(11).is_empty());
            assert_eq!(v.thread_view.draft(target), "Comment draft");
            assert!(
                v.thread_view
                    .editor(target, 1)
                    .unwrap()
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            );
        });
        w.render_frame(cx);
        assert_ne!(w.find("send-comment").disabled(), Some(true));
        w.click("send-comment", cx);
        w.render_frame(cx);
    });
    let Ok(Command::Thread(C::SendText {
        source,
        key,
        operation,
        draft_revision,
        text,
        ..
    })) = rx.try_recv()
    else {
        panic!("expected exact comment send")
    };
    assert_eq!(
        (source, key, text.as_str()),
        (target.source, target.key, "Comment draft")
    );
    visual.update(|w, cx| {
        w.click("thread-back-channel", cx);
        app.update(cx, |v, cx| {
            v.open_chat(11, w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![message()],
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
        });
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::Thread(C::Close { source, generation: 1 })) if source == target.source)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    visual.simulate_input("New ordinary draft");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).scoped_chat_busy(11));
        assert_eq!(w.find("send-message").disabled(), Some(true));
        w.within("send-options").click("popup", cx);
        w.render_frame(cx);
        assert_eq!(w.within("popup-menu").find(0usize).disabled(), Some(true));
        assert_eq!(w.within("popup-menu").find(1usize).disabled(), Some(true));
        // Independent read-only scheduled-list access remains available.
        assert_ne!(w.within("popup-menu").find(3usize).disabled(), Some(true));
    });
    visual.simulate_keystrokes("escape");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Thread(E::SendResult {
                    source,
                    key,
                    operation,
                    draft_revision,
                    outcome: TopicSendOutcome::Delivered { message_id: 901 },
                }),
                w,
                cx,
            );
            assert!(!v.scoped_chat_busy(11));
            assert_eq!(v.conversation.draft(11), "New ordinary draft");
        });
        w.render_frame(cx);
        open_delivery_option(w, cx, 0);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::RequestTextDelivery {
            chat_id: 11,
            generation: 2
        })
    ));
    assert!(
        rx.try_recv().is_err(),
        "Only a new explicit review is requested"
    );
}

#[cfg(feature = "native-voice")]
#[gpui_kit::test]
fn voice_record_review_send_uses_explicit_actions_and_preserves_text_draft(
    cx: &mut TestAppContext,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use telegram_core::audio::{
        Playback, PlaybackCommand as PC, PlaybackEvent as PE, PlaybackPhase, PlaybackSnapshot,
    };
    use telegram_core::drafts::{DraftCommand as DC, DraftEvent as DE, DraftSnapshot};
    use telegram_core::voice::{
        Capture, CaptureCommand as C, CaptureEvent as E, Intent as I, Permit, Recording,
        Update as U,
    };
    let (app, mut visual, rx) = active(cx);
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(8);
    let (preview_tx, preview_commands) = async_channel::bounded(8);
    let (preview_events, preview_rx) = async_channel::bounded(8);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PrivateDrafts(DE::Status {
                    generation: 0,
                    result: Ok(DraftSnapshot {
                        enabled: true,
                        values: vec![],
                    }),
                }),
                w,
                cx,
            )
        })
    });
    visual.simulate_input("Retain this text");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    let Ok(Command::PrivateDrafts(DC::Write {
        generation: 0,
        key,
        revision,
        draft: Some(draft),
    })) = rx.try_recv()
    else {
        panic!("expected encrypted-draft ownership for the committed text")
    };
    assert_eq!(key, crate::private_drafts::chat_key(11));
    assert_eq!(draft.text, "Retain this text");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PrivateDrafts(DE::Written {
                    generation: 0,
                    key,
                    revision,
                    result: Ok(()),
                }),
                w,
                cx,
            )
        })
    });

    visual.update(|w, cx| {
        app.update(cx, |v, _| {
            v.voice_recorder.set_test_provider(move |_| {
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(Capture {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            });
            v.voice_recorder.set_preview_provider(move |_, _| {
                Ok(Playback {
                    commands: preview_tx.clone(),
                    events: preview_rx.clone(),
                })
            });
        });
        w.render_frame(cx);
        w.click("voice-note", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Voice(I::Check {
            chat_id: 11,
            generation: 1
        }))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let permit = Permit::fixture(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Voice(U::Permission {
                    chat_id: 11,
                    generation: 1,
                    result: Ok(permit.clone()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("voice-start").visible());
        assert!(w.try_find("voice-send").is_none());
        assert!(
            !app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        w.click("voice-start", cx);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(commands.try_recv().is_err());
    assert!(rx.try_recv().is_err());
    events
        .try_send(E::Recording {
            frames: 48_000,
            peak: 20,
        })
        .ok()
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("voice-recording").visible());
        assert!(w.try_find("voice-send").is_none());
        w.click("voice-stop", cx);
    });
    assert_eq!(commands.try_recv().unwrap(), C::Stop);
    assert!(rx.try_recv().is_err());
    events
        .try_send(E::Reviewed(Recording::fixture(permit.clone())))
        .ok()
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("voice-review").visible());
        assert!(w.find("voice-send").visible());
        assert!(w.try_find("voice-recording").is_none());
        w.click("voice-preview-play", cx);
    });
    assert!(rx.try_recv().is_err());
    preview_events
        .try_send(PE::State(PlaybackSnapshot {
            phase: PlaybackPhase::Playing,
            position_frames: 4800,
            total_frames: 49234,
        }))
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("voice-preview-status").visible());
        assert_eq!(w.find("voice-send").disabled(), Some(true));
        w.click("voice-preview-stop", cx);
    });
    assert_eq!(preview_commands.try_recv().unwrap(), PC::Stop);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("voice-send").disabled(), Some(true));
        w.click("voice-send", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Voice(I::Send{permit:p,recording:r})) if p.chat_id()==11&&p.generation()==1&&r.frames()==49_234)
    );
    visual.update(|w, cx| {
        use telegram_core::settings::SettingsEvent as SE;
        app.update(cx, |v, cx| {
            v.show_settings(w, cx);
            v.receive(
                Event::Settings(SE::Profile {
                    generation: 1,
                    result: Ok(settings_ui_tests::fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Devices {
                    generation: 1,
                    result: Ok(settings_ui_tests::fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::BusinessBot {
                    generation: 1,
                    result: Ok(None),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        assert_eq!(w.find("edit-own-bio").disabled(), Some(true));
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Voice(I::Cancel {
            chat_id: 11,
            generation: 1
        }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(
            telegram_core::settings::SettingsCommand::Browse { generation: 1 }
        ))
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Voice(U::Result {
                    chat_id: 11,
                    generation: 99,
                    result: Ok(()),
                }),
                w,
                cx,
            )
        });
        assert!(app.read(cx).voice_recorder.sending(11));
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::Voice(U::Result {
                    chat_id: 11,
                    generation: 1,
                    result: Ok(()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).voice_recorder.modal_active());
        assert!(!app.read(cx).voice_recorder.sending(11));
        assert_ne!(w.find("edit-own-name").disabled(), Some(true));
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).composer.read(cx).value(), "Retain this text");
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(
            telegram_core::settings::SettingsCommand::Dismiss { generation: 1 }
        ))
    ));
    assert!(
        rx.try_recv().is_err(),
        "Voice delivery must not delete or change the retained text draft"
    );
    assert!(!permit.valid());
}
#[cfg(feature = "native-voice")]
#[gpui_kit::test]
fn voice_capture_is_canceled_on_permission_or_settings_and_stale_events_do_not_send(
    cx: &mut TestAppContext,
) {
    use telegram_core::voice::{
        Capture, CaptureCommand as C, CaptureEvent as E, Intent as I, Permit, Recording,
        Update as U,
    };
    let (app, mut visual, rx) = active(cx);
    let (tx, commands) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(8);
    visual.update(|w, cx| {
        app.update(cx, |v, _| {
            v.voice_recorder.set_test_provider(move |_| {
                Ok(Capture {
                    commands: tx.clone(),
                    events: event_rx.clone(),
                })
            })
        });
        w.render_frame(cx);
        w.click("voice-note", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Voice(I::Check {
            chat_id: 11,
            generation: 1
        }))
    ));
    let p = Permit::fixture(11, 1);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Voice(U::Permission {
                    chat_id: 11,
                    generation: 1,
                    result: Ok(p.clone()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("voice-start", cx);
    });
    events
        .try_send(E::Recording {
            frames: 1000,
            peak: 2,
        })
        .ok()
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(!app.read(cx).voice_recorder.modal_active());
        assert!(w.try_find("voice-recording").is_none());
    });
    assert!(!p.valid());
    assert_eq!(commands.try_recv().unwrap(), C::Cancel);
    let _ = events.try_send(E::Reviewed(Recording::fixture(p)));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("voice-send").is_none());
    });
    let remaining: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(remaining.iter().any(|c| matches!(
        c,
        Command::Voice(I::Cancel {
            chat_id: 11,
            generation: 1
        })
    )));
    assert!(
        !remaining
            .iter()
            .any(|c| matches!(c, Command::Voice(I::Send { .. })))
    );
}
#[cfg(not(feature = "native-voice"))]
#[gpui_kit::test]
fn ordinary_build_voice_action_is_explicitly_unavailable(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("voice-note").disabled(), Some(true));
        app.update(cx, |v, cx| v.open_voice(11, w, cx));
        assert!(!app.read(cx).voice_recorder.modal_active());
    });
    assert!(rx.try_recv().is_err());
}

#[path = "global_search_ui_tests.rs"]
mod global_search_ui_tests;
#[path = "group_info_ui_tests.rs"]
mod group_info_ui_tests;
#[path = "group_info_visual.rs"]
mod group_info_visual;
#[path = "scheduled_removal_ui_tests.rs"]
mod scheduled_removal_ui_tests;

#[path = "global_search_visual.rs"]
mod global_search_visual;

#[cfg(unix)]
#[gpui_kit::test]
fn static_sticker_explicit_download_view_accessibility_and_same_file_format_revocation(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::StickerFixture;
    let fixture = StickerFixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true, false, "stickerFormatWebp")],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("media-action", 1u64)).visible());
        assert!(w.try_find(("view-sticker", 1u64)).is_none());
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(
            rx.try_recv().is_err(),
            "No automatic download or thumbnail request"
        );
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: 1,
            file_id: 62,
            generation: 1
        })
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::CancelMediaDownload {
            chat_id: 11,
            message_id: 1,
            file_id: 62,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaCancelAccepted {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 62,
                    generation: 1,
                },
                w,
                cx,
            );
            assert!(
                v.attachments.download_pending_file(62),
                "Cancel ACK is not termination"
            );
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 62,
                    generation: 1,
                },
                w,
                cx,
            );
            v.receive(
                Event::Message(fixture.message(1, true, false, "stickerFormatWebp")),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: 1,
            file_id: 62,
            generation: 2
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 62,
                    generation: 1,
                },
                w,
                cx,
            );
            v.receive(
                Event::Message(fixture.message(1, true, true, "stickerFormatWebp")),
                w,
                cx,
            );
            v.view_sticker(
                crate::attachments::MediaTarget {
                    chat: 11,
                    message: 1,
                    file: 62,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).attachments.download_pending_file(62));
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(
            w.try_find(("view-sticker", 1u64)).is_none(),
            "Stale projection cannot unlock a new download owner"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 62,
                    generation: 2,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).attachments.download_pending_file(62));
        assert!(
            w.try_find(("view-sticker", 1u64)).is_none(),
            "Exact settlement is not local proof"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(fixture.message(1, true, true, "stickerFormatWebp")),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("view-sticker", 1u64)).visible());
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(w.try_find("downloaded-sticker").is_none());
        assert!(
            rx.try_recv().is_err(),
            "Download completion cannot auto-open or mark read"
        );
        w.click(("view-sticker", 1u64), cx);
        assert!(app.read(cx).photo_viewer.viewing());
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(app.read(cx).photo_viewer.ready());
        w.render_frame(cx);
        assert!(w.find("downloaded-sticker").visible());
        PaintedTree::capture(w, cx).named("Image", "Downloaded sticker, 🦊, 160 by 144 pixels");
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(fixture.message(1, true, true, "stickerFormatTgs")),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(w.try_find(("view-sticker", 1u64)).is_none());
        assert!(w.try_find("downloaded-sticker").is_none());
        assert!(
            rx.try_recv().is_err(),
            "Changing the source cannot emit an implicit request"
        );
    });
}
#[cfg(unix)]
#[gpui_kit::test]
fn static_sticker_mismatched_or_protected_source_cannot_open_unverified_bytes(
    cx: &mut TestAppContext,
) {
    use crate::photo_viewer::fixtures::StickerFixture;
    let fixture = StickerFixture::new();
    let (app, mut visual, rx) = active(cx);
    let stale = fixture.message(1, true, true, "stickerFormatWebp");
    fixture.invalidate();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![stale],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("view-sticker", 1u64), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        assert!(app.read(cx).photo_viewer.failed());
        w.render_frame(cx);
        assert!(w.try_find("downloaded-sticker").is_none());
        w.click("close-sticker", cx);
        app.update(cx, |v, cx| {
            v.receive(
                Event::Message(fixture.message(1, false, true, "stickerFormatWebp")),
                w,
                cx,
            );
            v.view_sticker(
                crate::attachments::MediaTarget {
                    chat: 11,
                    message: 1,
                    file: 62,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(w.try_find(("view-sticker", 1u64)).is_none());
        assert!(w.try_find(("media-action", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}
#[cfg(unix)]
#[path = "album_ui_tests.rs"]
mod album_ui_tests;
#[cfg(unix)]
#[path = "album_visual.rs"]
mod album_visual;
#[cfg(target_os = "linux")]
#[path = "content_open_ui_tests.rs"]
mod content_open_ui_tests;
#[path = "scheduled_retime_ui_tests.rs"]
mod scheduled_retime_ui_tests;
#[path = "sponsored_ui_tests.rs"]
mod sponsored_ui_tests;

#[path = "sticker_picker_ui_tests.rs"]
mod sticker_picker_ui_tests;
#[path = "sticker_picker_visual.rs"]
mod sticker_picker_visual;

#[path = "message_read_date_ui_tests.rs"]
mod message_read_date_ui_tests;
#[path = "message_read_date_visual.rs"]
mod message_read_date_visual;

#[gpui_kit::test]
fn formatted_edit_preserves_ordinary_draft_and_unknown_is_not_retryable(cx: &mut TestAppContext) {
    use telegram_core::{TextEditGrant, TextEditOutcome, TextFormatting, TextKind, TextSpan};
    let (app, mut v, rx) = active(cx);
    v.simulate_input("ordinary draft");
    let bold = TextSpan {
        range: 0..8,
        kind: TextKind::Bold,
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let mut msg = message();
            msg.formatting = TextFormatting::Styled(vec![bold.clone()]);
            ui.receive(Event::Message(msg), w, cx);
        });
        w.render_frame(cx);
        w.click(("actions", 1u64), cx);
        app.update(cx, |ui, cx| {
            ui.receive(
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
        panic!("expected review")
    };
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::TextEditReady {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    result: Ok(TextEditGrant {
                        token: 73,
                        text: "Original".into(),
                        spans: vec![bold.clone()],
                    }),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
        assert_eq!(app.read(cx).conversation.draft(11), "ordinary draft");
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "Original");
    });
    v.simulate_keystrokes("ctrl-a");
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click("format-selection", cx);
        w.render_frame(cx);
        w.click(("draft-style", TextKind::Bold as usize), cx);
        w.render_frame(cx);
        w.click("send-message", cx);
    });
    let Ok(Command::SaveTextEdit {
        chat_id: 11,
        message_id: 1,
        generation: g,
        token: 73,
        text,
        spans,
    }) = rx.try_recv()
    else {
        panic!("expected explicit formatting-only save")
    };
    assert_eq!(g, generation);
    assert_eq!(text, "Original");
    assert!(spans.is_empty());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::TextEditResult {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    token: 73,
                    outcome: TextEditOutcome::Unverified("Unknown native result".into()),
                },
                w,
                cx,
            );
            ui.receive(
                Event::TextEditResult {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    token: 73,
                    outcome: TextEditOutcome::Saved,
                },
                w,
                cx,
            );
            assert!(ui.edit_lane_busy());
            assert!(ui.edit_readonly(11));
            assert_eq!(ui.conversation.draft(11), "ordinary draft");
            ui.submit_composer(w, cx);
        });
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
    });
    assert!(
        rx.try_recv().is_err(),
        "unknown remains reserved and cannot retry"
    );
}
#[gpui_kit::test]
fn late_edit_grant_after_navigation_does_not_replace_another_draft(cx: &mut TestAppContext) {
    use telegram_core::TextEditGrant;
    let (app, mut v, rx) = active(cx);
    v.simulate_input("old ordinary");
    v.update(|w, cx| {
        w.click(("actions", 1u64), cx);
        app.update(cx, |ui, cx| {
            ui.receive(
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
    assert!(matches!(rx.try_recv(), Ok(Command::SelectMessage { .. })));
    let Ok(Command::RequestTextEdit { generation, .. }) = rx.try_recv() else {
        panic!("expected review")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.open_chat(22, w, cx);
            ui.receive(
                Event::TextEditReady {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    result: Ok(TextEditGrant {
                        token: 81,
                        text: "Original".into(),
                        spans: vec![],
                    }),
                },
                w,
                cx,
            );
            assert_eq!(ui.conversation.chat_id, Some(22));
            assert!(!ui.edit_lane_busy());
            assert_eq!(ui.conversation.draft(11), "old ordinary");
        });
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::CancelTextEdit{chat_id:11,generation:g}) if g==generation)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    assert!(rx.try_recv().is_err());
}

#[path = "read_date_privacy_ui_tests.rs"]
mod read_date_privacy_ui_tests;
#[path = "rich_edit_visual.rs"]
mod rich_edit_visual;

#[cfg(unix)]
#[path = "received_album_ui_tests.rs"]
mod received_album_ui_tests;
#[cfg(unix)]
#[path = "received_album_visual.rs"]
mod received_album_visual;

#[path = "bot_keyboard_ui_tests.rs"]
mod bot_keyboard_ui_tests;
#[path = "bot_keyboard_visual.rs"]
mod bot_keyboard_visual;

#[path = "peer_ads_ui_tests.rs"]
mod peer_ads_ui_tests;
#[path = "peer_ads_visual.rs"]
mod peer_ads_visual;

#[cfg(unix)]
#[path = "received_animation_ui_tests.rs"]
mod received_animation_ui_tests;
#[cfg(all(unix, feature = "native-video"))]
#[path = "received_animation_visual.rs"]
mod received_animation_visual;
#[cfg(unix)]
#[path = "video_note_ui_tests.rs"]
mod video_note_ui_tests;
#[cfg(all(unix, feature = "native-video"))]
#[path = "video_note_visual.rs"]
mod video_note_visual;

#[gpui_kit::test]
fn retired_profile_edit_callbacks_cannot_enter_new_worker_review(cx: &mut TestAppContext) {
    use telegram_core::TextEditGrant;
    let (app, mut v, rx) = active(cx);
    v.simulate_input("Profile A ordinary draft");
    v.update(|w, cx| {
        w.click(("actions", 1u64), cx);
        app.update(cx, |ui, cx| {
            ui.receive(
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
    let Ok(Command::RequestTextEdit { generation, .. }) = rx.try_recv() else {
        panic!("Expected A edit review")
    };
    let mut retired_epoch = 0;
    v.update(|w, cx| {
        retired_epoch = app.read(cx).session_id();
        app.update(cx, |ui, cx| {
            assert!(ui.receive_worker_event(
                retired_epoch,
                Event::TextEditReady {
                    chat_id: 11,
                    message_id: 1,
                    generation,
                    result: Ok(TextEditGrant {
                        token: 73,
                        text: "Original".into(),
                        spans: vec![]
                    })
                },
                w,
                cx
            ));
        });
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
    });
    v.simulate_keystrokes("ctrl-a");
    v.simulate_input("Unsubmitted Profile A edit");
    v.update(|w, cx| {
        // Navigation revokes only the unsubmitted review. The retained
        // interrupted edit must never become another profile's draft.
        app.update(cx, |ui, cx| {
            ui.open_chat(22, w, cx);
            ui.receive(
                Event::HistorySettled {
                    chat_id: 22,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        assert!(!app.read(cx).edit_lane_busy());
        assert!(app.read(cx).message_tools.intents.contains_key(&11));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::CancelTextEdit{chat_id:11,generation:g}) if g==generation)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(22))));
    let (tx, new_rx) = async_channel::bounded(16);
    let mut new_epoch = 0;
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.worker_stopped(true, w, cx);
            assert!(ui.commands.is_none());
            assert!(!ui.message_tools.intents.contains_key(&11));
            assert!(ui.conversation.draft(11).is_empty());
            // A synthetic mailbox represents the separately, explicitly
            // opened new worker, never real auth/profile storage.
            ui.session_epoch = ui.session_epoch.wrapping_add(1);
            new_epoch = ui.session_id();
            ui.commands = Some(tx);
            assert!(ui.receive_worker_event(new_epoch, Event::Auth(AuthStage::Ready), w, cx));
            ui.receive_worker_event(new_epoch, Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive_worker_event(new_epoch, Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive_worker_event(
                new_epoch,
                Event::Messages {
                    chat_id: 11,
                    messages: vec![message()],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            ui.receive_worker_event(
                new_epoch,
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(new_rx.try_recv(), Ok(Command::OpenChat(11))));
    assert_ne!(retired_epoch, new_epoch);
    v.simulate_input("Profile B draft");
    v.update(|w, cx| {
        w.click(("actions", 1u64), cx);
        app.update(cx, |ui, cx| {
            ui.receive_worker_event(
                new_epoch,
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
        new_rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: 1
        })
    ));
    let Ok(Command::RequestTextEdit {
        generation: new_generation,
        ..
    }) = new_rx.try_recv()
    else {
        panic!("Expected B review")
    };
    assert_eq!(
        new_generation, generation,
        "worker-local generation deliberately reused; epoch must fence A"
    );
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let event = || Event::TextEditReady {
                chat_id: 11,
                message_id: 1,
                generation: new_generation,
                result: Ok(TextEditGrant {
                    token: 73,
                    text: "Original".into(),
                    spans: vec![],
                }),
            };
            assert!(!ui.receive_worker_event(retired_epoch, event(), w, cx));
            let mut stale = message();
            stale.text = "Retired A update".into();
            assert!(!ui.receive_worker_event(retired_epoch, Event::Message(stale), w, cx));
            assert_eq!(ui.conversation.draft(11), "Profile B draft");
            assert!(ui.edit_request_in(11));
            assert!(ui.receive_worker_event(new_epoch, event(), w, cx));
        });
        w.render_frame(cx);
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), "Original");
        assert_eq!(app.read(cx).conversation.draft(11), "Profile B draft");
    });
    assert!(new_rx.try_recv().is_err());
    v.simulate_keystrokes("ctrl-a");
    v.simulate_input("Profile B verified change");
    v.simulate_keystrokes("enter");
    assert!(
        matches!(new_rx.try_recv(),Ok(Command::SaveTextEdit {chat_id:11,message_id:1,generation:g,token:73,text,..}) if g==new_generation && text=="Profile B verified change")
    );
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let result = || Event::TextEditResult {
                chat_id: 11,
                message_id: 1,
                generation: new_generation,
                token: 73,
                outcome: telegram_core::TextEditOutcome::Saved,
            };
            assert!(!ui.receive_worker_event(retired_epoch, result(), w, cx));
            assert!(
                ui.message_tools
                    .edits_pending
                    .contains(&crate::message_actions::Target {
                        chat: 11,
                        message: 1
                    })
            );
            assert!(ui.profile_switch_busy());
            let mut m = message();
            m.text = "Profile B verified change".into();
            assert!(ui.receive_worker_event(new_epoch, Event::Message(m), w, cx));
            assert!(ui.receive_worker_event(new_epoch, result(), w, cx));
        });
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Profile B draft"
        );
        assert!(app.read(cx).message_tools.edits_pending.is_empty());
    });
    assert!(new_rx.try_recv().is_err());
}

#[cfg(unix)]
#[path = "cache_removal_ui_tests.rs"]
mod cache_removal_ui_tests;
#[cfg(unix)]
#[path = "cache_removal_visual.rs"]
mod cache_removal_visual;
#[path = "contact_card_ui_tests.rs"]
mod contact_card_ui_tests;
#[path = "notification_action_ui_tests.rs"]
mod notification_action_ui_tests;
#[path = "notification_action_visual.rs"]
mod notification_action_visual;
#[path = "quote_ui_tests.rs"]
mod quote_ui_tests;
#[path = "quote_visual.rs"]
mod quote_visual;

#[path = "contact_card_visual.rs"]
mod contact_card_visual;

#[path = "location_ui_tests.rs"]
mod location_ui_tests;
#[path = "location_visual.rs"]
mod location_visual;

#[path = "message_search_filter_ui_tests.rs"]
mod message_search_filter_ui_tests;
#[path = "message_search_filter_visual.rs"]
mod message_search_filter_visual;
#[path = "poll_voter_ui_tests.rs"]
mod poll_voter_ui_tests;

#[path = "chat_date_jump_ui_tests.rs"]
mod chat_date_jump_ui_tests;
#[path = "chat_date_jump_visual.rs"]
mod chat_date_jump_visual;
#[path = "folder_creation_ui_tests.rs"]
mod folder_creation_ui_tests;

#[path = "folder_creation_visual.rs"]
mod folder_creation_visual;

#[path = "group_creation_ui_tests.rs"]
mod group_creation_ui_tests;
#[cfg(all(unix, feature = "native-video"))]
#[path = "m4a_ui_tests.rs"]
mod m4a_ui_tests;
#[cfg(all(unix, feature = "native-video"))]
#[path = "m4a_visual.rs"]
mod m4a_visual;

#[path = "group_creation_visual.rs"]
mod group_creation_visual;

#[path = "member_add_ui_tests.rs"]
mod member_add_ui_tests;

#[path = "member_add_visual.rs"]
mod member_add_visual;

#[path = "profile_photo_ui_tests.rs"]
mod profile_photo_ui_tests;

#[path = "profile_photo_visual.rs"]
mod profile_photo_visual;

#[path = "chat_mute_ui_tests.rs"]
mod chat_mute_ui_tests;

#[path = "chat_mute_visual.rs"]
mod chat_mute_visual;

#[path = "cloud_draft_ui_tests.rs"]
mod cloud_draft_ui_tests;
#[path = "cloud_draft_visual.rs"]
mod cloud_draft_visual;

#[path = "cloud_queue_visual.rs"]
mod cloud_queue_visual;
