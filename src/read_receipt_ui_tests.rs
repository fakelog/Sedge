//! Real GPUI test-window frames and native input, isolated command channel.
use super::{Desktop, active, chat, message};
use gpui_kit::{
    Bounds, Entity, EntityInputHandler as _, Focusable as _, Modifiers, ParentElement as _, Pixels,
    ScrollDelta, TestAppContext, VisualTestContext, WindowVisibility, component::WindowExt as _,
    point, px, size, test::TestWindowExt as _,
};
use std::time::Duration;
use telegram_core::{
    Command, Event,
    read_receipts::{Command as C, Event as E, Scope, Stamp},
    settings::SettingsCommand as S,
};

fn frame(cx: &mut TestAppContext, visual: &mut VisualTestContext, millis: u64) {
    cx.executor().advance_clock(Duration::from_millis(millis));
    visual.update(|w, cx| {
        w.simulate_next_frame(cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
}
fn steps(cx: &mut TestAppContext, visual: &mut VisualTestContext, count: usize) {
    for _ in 0..count {
        frame(cx, visual, 50);
    }
}
fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            c.unread_count = 60;
            let mut other = chat(22, true);
            other.forum_available = Some(false);
            v.receive(Event::Chats(vec![c, other]), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            let rows = (1..=60)
                .map(|i| {
                    let mut m = message();
                    m.id = i << 20;
                    m.timestamp = 1_798_688_000 + i * 60;
                    m.outgoing = false;
                    m.sender = if i % 2 == 0 { "Ada" } else { "Mika" }.into();
                    m.text =
                        format!("Message {i}\nA second body line\nA third line for the viewport");
                    m
                })
                .collect();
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
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
            v.history.update(cx, |s, cx| s.scroll_to_item(0, cx));
        });
        w.activate_window();
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(720.)));
    cx.run_until_parked();
    visual.simulate_mouse_move(point(px(8.), px(8.)), None, Modifiers::default());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.reading_focus.focus(w, cx));
        w.render_frame(cx);
    });
    (app, visual, rx)
}
fn default_scope(app: &Entity<Desktop>, visual: &mut VisualTestContext) {
    // The real backend creates this context from native account/open/history
    // replies. The isolated native-window fixture provides just that event;
    // there is no user preference, hidden settings step or network session.
    let pointer = visual.update(|w, cx| {
        w.render_frame(cx);
        let clip = w.find("transcript").bounds();
        point(clip.center().x, clip.top() + px(12.))
    });
    visual.simulate_mouse_move(pointer, None, Modifiers::default());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| s.focus(w, cx));
            v.history.update(cx, |s, cx| s.scroll_to_item(0, cx));
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 1,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        assert!(w.find("transcript").bounds().contains(&w.mouse_position()));
    });
}
fn fraction(body: Bounds<Pixels>, viewport: Bounds<Pixels>) -> f32 {
    let part = body.intersect(&viewport);
    let area = |b: Bounds<Pixels>| b.size.width.as_f32() * b.size.height.as_f32();
    area(part) / area(body)
}
#[gpui_kit::test]
fn actual_painted_body_and_viewport_exclude_virtual_overdraw_and_require_continuous_frames(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = setup(cx);
    steps(cx, &mut visual, 20);
    assert!(
        rx.try_recv().is_err(),
        "no native view context has arrived yet"
    );
    default_scope(&app, &mut visual);
    steps(cx, &mut visual, 3);
    assert!(rx.try_recv().is_err());
    // Virtual clock advances without any painted frames: this is NOT dwell.
    cx.executor().advance_clock(Duration::from_secs(1));
    frame(cx, &mut visual, 0);
    assert!(
        rx.try_recv().is_err(),
        "elapsed time alone is not continuous painted visibility"
    );
    steps(cx, &mut visual, 16);
    assert!(rx.try_recv().is_err(), "less than the conservative dwell");
    let (expected, outside) = visual.update(|w, cx| {
        let view = app.read(cx);
        let (viewport, bodies) = view
            .read_receipts
            .last_measurement
            .as_ref()
            .expect("actual body probes painted");
        assert_eq!(*viewport, w.find("transcript").bounds());
        assert!(
            bodies.len() > 3,
            "virtual list did actually paint multiple text bodies"
        );
        for (id, bounds, measured) in bodies {
            let actual = w.find(("body", *id as u64)).bounds();
            assert_eq!(
                *bounds, actual,
                "probe must be identical to actual native text body geometry"
            );
            assert!(
                *measured <= fraction(actual, *viewport) + 0.001,
                "no overdraw or overlay counted as visible"
            );
        }
        let expected = bodies
            .iter()
            .filter(|(_, _, f)| *f >= 0.5)
            .map(|(id, _, _)| *id)
            .max()
            .expect("at least one actual eligible text");
        let outside = bodies
            .iter()
            .filter(|(id, b, f)| *id > expected && *f == 0. && fraction(*b, *viewport) == 0.)
            .map(|(id, _, _)| *id)
            .max()
            .expect("higher virtual-overdraw text must exist entirely outside actual viewport");
        (expected, outside)
    });
    let submitted = (0..4).find_map(|_| {
        frame(cx, &mut visual, 50);
        rx.try_recv().ok()
    });
    let Some(Command::ReadReceipts(C::View {
        scope,
        message_id,
        stamp,
        permit,
    })) = submitted
    else {
        panic!("expected actual stable visible text receipt");
    };
    assert_eq!(scope.chat_id, 11);
    assert_eq!(message_id, expected);
    assert!(message_id < outside);
    assert_eq!(
        stamp,
        visual.update(|_, cx| Stamp::text_row(
            app.read(cx)
                .conversation
                .messages
                .iter()
                .find(|m| m.id == expected)
                .unwrap()
        )
        .unwrap())
    );
    assert!(permit.is_live());
    // Real native wheel event invalidates the queued permit before scrolling;
    // do not rely on Kit's tail/scrolled-up-only notifications.
    visual.update(|w, cx| {
        w.scroll(
            "transcript",
            ScrollDelta::Pixels(point(px(0.), px(-90.))),
            cx,
        )
    });
    assert!(
        permit.is_revoked(),
        "native scroll immediately revokes queued receipt"
    );
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn hidden_settings_preedit_focus_loss_and_suspended_window_never_send_receipts(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = setup(cx);
    default_scope(&app, &mut visual);
    steps(cx, &mut visual, 5);
    let handle = visual.update(|w, _| w.window_handle());
    cx.simulate_window_resize(handle, size(px(1000.), px(1400.)));
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-privacy-tab", cx);
        w.render_frame(cx);
        assert!(w.find("read-receipts-info").visible());
        assert!(w.try_find("read-receipts-toggle").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { .. }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Privacy { .. }))
    ));
    steps(cx, &mut visual, 30);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("back-settings", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { .. }))
    ));
    cx.simulate_window_resize(handle, size(px(1000.), px(720.)));
    cx.run_until_parked();
    visual.simulate_mouse_move(point(px(8.), px(8.)), None, Modifiers::default());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 2,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
            v.composer.update(cx, |s, cx| {
                s.focus(w, cx);
                s.replace_and_mark_text_in_range(None, "marked", Some(6..6), w, cx);
            });
            assert!(v.composer.read(cx).is_composing());
        })
    });
    steps(cx, &mut visual, 24);
    visual.update(|_, cx| assert!(app.read(cx).composer.read(cx).is_composing()));
    assert!(
        rx.try_recv().is_err(),
        "actual native marked text never authorizes a receipt"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| s.unmark_text(w, cx));
            w.blur(cx);
        })
    });
    steps(cx, &mut visual, 30);
    assert!(
        rx.try_recv().is_err(),
        "unfocused ordinary workspace never implies reading"
    );
    visual.update(|w, cx| app.update(cx, |v, cx| v.reading_focus.focus(w, cx)));
    steps(cx, &mut visual, 5);
    let handle = visual.update(|w, _| w.window_handle());
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    steps(cx, &mut visual, 30);
    assert!(
        rx.try_recv().is_err(),
        "no receipt while window not presented"
    );
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    let submitted = (0..24).find_map(|_| {
        frame(cx, &mut visual, 50);
        rx.try_recv().ok()
    });
    let Some(Command::ReadReceipts(C::View { permit, .. })) = submitted else {
        panic!("fresh dwell after visibility returns");
    };
    visual.update(|w, cx| w.blur(cx));
    assert!(
        permit.is_revoked(),
        "real native focus loss revokes queued receipt"
    );
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn actual_search_dialog_and_inactive_foreground_suppress_visible_text_receipts(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = setup(cx);
    default_scope(&app, &mut visual);
    let modifier = super::primary_modifier(cx);
    visual.simulate_keystrokes(&format!("{modifier}-f"));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(crate::discovery::SearchScope::Messages(11))
        );
    });
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "search view must not produce receipt"
    );
    visual.simulate_keystrokes("escape");
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.reading_focus.focus(w, cx));
        w.open_dialog(cx, |d, _, _| {
            d.title("Fixture dialog")
                .child("An open native modal owns interaction")
        });
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
    });
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "an open native modal excludes underlying transcript"
    );
    visual.update(|w, cx| {
        w.close_dialog(cx);
        app.update(cx, |v, cx| v.reading_focus.focus(w, cx));
    });
    steps(cx, &mut visual, 5);
    visual.deactivate_window();
    visual.update(|w, _| assert!(!w.is_window_active()));
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "unfocused foreground window cannot send"
    );
}

#[gpui_kit::test]
fn actual_member_roster_never_reports_hidden_ordinary_typing_or_reading(cx: &mut TestAppContext) {
    use telegram_core::{
        members::{MemberCommand as MC, MemberKind as MK},
        typing::Event as TE,
    };
    let (app, mut visual, rx) = setup(cx);
    default_scope(&app, &mut visual);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Typing(TE::Connection {
                    generation: 1,
                    connected: true,
                }),
                w,
                cx,
            )
        })
    });
    steps(cx, &mut visual, 5);
    let g = super::member_overview_ui_tests::open_members(&app, &mut visual, &rx, MK::BasicGroup);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut ordinary = chat(11, true);
            ordinary.member_kind = Some(MK::BasicGroup);
            ordinary.forum_available = Some(false);
            ordinary.unread_count = 60;
            ordinary.title = "Community Fixture".into();
            v.receive(Event::OpenChatDetails(ordinary), w, cx);
            v.receive(
                super::member_overview_ui_tests::page(
                    g,
                    MK::BasicGroup,
                    super::member_overview_ui_tests::rows(),
                    false,
                    false,
                ),
                w,
                cx,
            );
            // Even stale ordinary read context and a forced underlying editor
            // focus cannot turn the actual native member dialog into a view.
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 2,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(v.member_overview.active());
        assert_eq!(v.inbox.read(cx).delegate().forum_available(11), Some(false));
        assert_eq!(v.inbox.read(cx).delegate().can_send(11), Some(true));
        assert!(w.find(("member-row", 0u64)).visible());
    });
    visual.simulate_input("Hidden input");
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "actual open member modal never reports underlying typing or view"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("members-close", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Members(MC::Dismiss{chat_id:11,generation})) if generation==g)
    );
    assert!(
        rx.try_recv().is_err(),
        "closing a roster never replays activity"
    );
}

#[gpui_kit::test]
fn actual_group_info_never_reports_hidden_ordinary_typing_or_reading(cx: &mut TestAppContext) {
    use telegram_core::{
        group_info::Command as GC, members::MemberKind as MK, typing::Event as TE,
    };
    let (app, mut visual, rx) = setup(cx);
    default_scope(&app, &mut visual);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Typing(TE::Connection {
                    generation: 1,
                    connected: true,
                }),
                w,
                cx,
            );
        })
    });
    steps(cx, &mut visual, 5);
    let g = super::group_info_ui_tests::open(&app, &mut visual, &rx, MK::BasicGroup);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut ordinary = chat(11, true);
            ordinary.member_kind = Some(MK::BasicGroup);
            ordinary.forum_available = Some(false);
            ordinary.unread_count = 60;
            ordinary.title = "Garden group".into();
            v.receive(Event::OpenChatDetails(ordinary), w, cx);
            v.receive(
                super::group_info_ui_tests::ready(
                    g,
                    super::group_info_ui_tests::info(MK::BasicGroup, true),
                ),
                w,
                cx,
            );
            // Even a stale/new native context and forced underlying focus do
            // not turn the actual information panel into an ordinary view.
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 2,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
        w.render_frame(cx);
        let v = app.read(cx);
        assert!(v.group_info.active());
        assert_eq!(v.inbox.read(cx).delegate().forum_available(11), Some(false));
        assert_eq!(v.inbox.read(cx).delegate().can_send(11), Some(true));
        assert!(w.find("edit-group-description").visible());
    });
    visual.simulate_input("Hidden input");
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "group info never reports underlying typing or viewing"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("close-group-info", cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::GroupInfo(GC::Dismiss {chat_id:11,generation})) if generation == g)
    );
    assert!(
        rx.try_recv().is_err(),
        "closing group info never replays activity"
    );
}

#[gpui_kit::test]
fn normal_marker_reopen_measures_real_already_read_outgoing_text(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = setup(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            c.marked_unread = Some(true);
            v.receive(Event::OpenChatDetails(c), w, cx);
            let rows = (1..=60)
                .map(|i| {
                    let mut m = message();
                    m.id = i << 20;
                    m.timestamp = 1_798_688_000 + i * 60;
                    m.outgoing = true;
                    m.text = format!("Sent message {i}\nAlready read text\nVisible native body");
                    m
                })
                .collect();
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
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
            v.history.update(cx, |s, cx| s.scroll_to_item(0, cx));
            v.composer.update(cx, |s, cx| s.focus(w, cx));
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 1,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: true,
                    }),
                }),
                w,
                cx,
            );
        })
    });
    let result = (0..24).find_map(|_| {
        frame(cx, &mut visual, 50);
        rx.try_recv().ok()
    });
    let Some(Command::ReadReceipts(C::View {
        scope,
        message_id,
        stamp,
        permit,
    })) = result
    else {
        panic!("normal marker view of actual outgoing text after verified reopen")
    };
    assert!(scope.clears_marker && permit.is_live());
    visual.update(|w, cx| {
        let v = app.read(cx);
        let row = v
            .conversation
            .messages
            .iter()
            .find(|m| m.id == message_id)
            .unwrap();
        assert!(row.outgoing && Stamp::text_row(row).is_none());
        assert_eq!(Stamp::viewed_text_row(row, true), Some(stamp));
        let (clip, bodies) = v
            .read_receipts
            .last_measurement
            .as_ref()
            .expect("real measured marker body");
        assert_eq!(*clip, w.find("transcript").bounds());
        let (_, measured, f) = bodies.iter().find(|(id, _, _)| *id == message_id).unwrap();
        assert_eq!(*measured, w.find(("body", message_id as u64)).bounds());
        assert!(*f >= 0.5);
    });
}

#[gpui_kit::test]
fn actual_global_search_preview_never_reads_and_exact_opened_anchor_earns_fresh_paint(
    cx: &mut TestAppContext,
) {
    use telegram_core::{GlobalSearchDestination as D, GlobalSearchHit};
    let (app, mut visual, rx) = setup(cx);
    default_scope(&app, &mut visual);
    let modifier = super::primary_modifier(cx);
    visual.simulate_keystrokes(&format!("{modifier}-shift-f"));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("search-mode-messages", cx);
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.simulate_input("anchor");
    visual.simulate_keystrokes("enter");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SearchGlobalMessages { generation: 1, .. })
    ));
    let id = 9 << 20;
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut chat = chat(11, true);
            chat.forum_available = Some(false);
            v.receive(
                Event::GlobalMessageSearch {
                    generation: 1,
                    query: "anchor".into(),
                    hits: vec![GlobalSearchHit {
                        chat_id: 11,
                        message_id: id,
                        chat_title: chat.title.clone(),
                        sender: "Ada".into(),
                        timestamp: 1_798_688_000,
                        outgoing: false,
                        preview: "Synthetic visible search preview".into(),
                        destination: D::Message,
                    }],
                    chats: vec![chat],
                    next_offset: String::new(),
                    limited: false,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(format!("global-result-11-{id}")).visible());
    });
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "preview or underlying mounted detail is not read history"
    );
    visual.update(|w, cx| w.click(format!("global-result-11-{id}"), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::OpenGlobalSearchResult{generation:1,chat_id:11,message_id,destination:D::Message})if message_id==id)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    let new = Scope {
        epoch: 2,
        chat_id: 11,
        after_message_id: 0,
        clears_marker: false,
    };
    // Even an early/stale scope event cannot authorize an unacknowledged
    // loading placeholder: exact native history and MessageAnchor are owed.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::ReadReceipts(E::Context { scope: Some(new) }), w, cx)
        })
    });
    steps(cx, &mut visual, 24);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut row = message();
            row.id = id;
            row.chat_id = 11;
            row.outgoing = false;
            row.sender = "Ada".into();
            row.text = "Actual ordinary anchor body".into();
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![row],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: id,
                },
                w,
                cx,
            );
            v.receive(
                Event::MessageAnchor {
                    chat_id: 11,
                    message_id: id,
                },
                w,
                cx,
            );
            v.receive(Event::ReadReceipts(E::Context { scope: Some(new) }), w, cx);
            v.reading_focus.focus(w, cx);
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .location
                .is_some_and(|l| l.global && l.reached)
        );
    });
    let pointer = visual.update(|w, cx| {
        w.render_frame(cx);
        let bounds = w.find("transcript").bounds();
        point(bounds.center().x, bounds.bottom() - px(12.))
    });
    visual.simulate_mouse_move(pointer, None, Modifiers::default());
    let mut submitted = None;
    for _ in 0..26 {
        frame(cx, &mut visual, 50);
        if let Ok(command) = rx.try_recv() {
            submitted = Some(command);
            break;
        }
    }
    assert!(
        matches!(submitted,Some(Command::ReadReceipts(C::View{scope,message_id,..}))if scope==new&&message_id==id),
        "only a fresh normal paint of the actual exact anchored history may request a receipt"
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn static_sticker_view_revokes_actual_queued_text_receipt_and_never_reports_hidden_content(
    cx: &mut TestAppContext,
) {
    use crate::{attachments::MediaTarget, photo_viewer::fixtures::StickerFixture};
    let sticker = StickerFixture::new();
    let (app, mut visual, rx) = setup(cx);
    let id = 61_i64 << 20;
    let mut row = sticker.message(id, true, true, "stickerFormatWebp");
    // Keep this synthetic sticker alongside actual visible ordinary text.
    row.timestamp = 1_798_687_990;
    assert!(Stamp::text_row(&row).is_none());
    assert!(
        Stamp::viewed_text_row(&row, true).is_none(),
        "A sticker cannot clear a text-only unread marker"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(row), w, cx));
    });
    default_scope(&app, &mut visual);
    let queued = (0..24).find_map(|_| {
        frame(cx, &mut visual, 50);
        rx.try_recv().ok()
    });
    let Some(Command::ReadReceipts(C::View {
        message_id, permit, ..
    })) = queued
    else {
        panic!("Expected actual visible text receipt permit");
    };
    assert_ne!(message_id, id);
    assert!(
        permit.is_live(),
        "The actual painted text permit is live before opening the viewer"
    );
    visual.update(|w, cx| {
        // Exercise the explicit local action directly before a later frame
        // or pointer capture could revoke the old permit for us.
        app.update(cx, |v, cx| {
            v.view_sticker(
                MediaTarget {
                    chat: 11,
                    message: id,
                    file: 62,
                },
                w,
                cx,
            )
        });
        assert!(
            permit.is_revoked(),
            "Local image modal immediately invalidates the queued text permit"
        );
        assert!(app.read(cx).photo_viewer.viewing());
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).photo_viewer.ready());
        assert!(w.find("downloaded-sticker").visible());
    });
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "Image viewing and hidden text cannot emit native receipt, content-open, or download"
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn opening_album_picker_revokes_real_painted_receipt_and_local_review_never_reads_hidden_chat(
    cx: &mut TestAppContext,
) {
    let photos = super::album_ui_tests::Photos::new();
    let (app, mut visual, rx) = setup(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = super::album_ui_tests::album_chat(11, true);
            c.unread_count = 60;
            v.receive(Event::OpenChatDetails(c), w, cx);
        })
    });
    default_scope(&app, &mut visual);
    let submitted = (0..26).find_map(|_| {
        frame(cx, &mut visual, 50);
        rx.try_recv().ok()
    });
    let Some(Command::ReadReceipts(C::View { permit, .. })) = submitted else {
        panic!("actual visible text earns a receipt before attachment review")
    };
    assert!(permit.is_live());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.find("choose-album").visible());
        assert!(
            permit.is_revoked(),
            "attachment selector immediately interrupts existing painted-view authorization"
        );
        w.click("choose-album", cx);
    });
    cx.simulate_path_prompt_response(|o| {
        assert!(o.multiple);
        Some(photos.paths.clone())
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("review-album").visible());
        app.update(cx, |v, cx| {
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 2,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
            v.composer.update(cx, |s, cx| s.focus(w, cx));
        });
    });
    steps(cx, &mut visual, 26);
    assert!(
        rx.try_recv().is_err(),
        "even stale normal scope and hidden text-editor focus cannot read or type while local album review is active"
    );
}

#[gpui_kit::test]
fn native_sticker_picker_revokes_actual_painted_read_and_never_reports_underlying_chat(
    cx: &mut TestAppContext,
) {
    use super::sticker_picker_ui_tests::{packs, sticker_chat};
    use telegram_core::sticker_picker::Command as SC;
    let (app, mut visual, rx) = setup(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = sticker_chat(11, Some(true));
            c.unread_count = 60;
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
    });
    default_scope(&app, &mut visual);
    let queued = (0..24).find_map(|_| {
        frame(cx, &mut visual, 50);
        rx.try_recv().ok()
    });
    let Some(Command::ReadReceipts(C::View { permit, .. })) = queued else {
        panic!("actual painted text receipt")
    };
    assert!(permit.is_live());
    visual.update(|w, cx| {
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(permit.is_revoked());
        w.click("choose-stickers", cx);
        w.render_frame(cx);
    });
    let Ok(Command::StickerPicker(SC::Open {
        generation,
        permit: lease,
        ..
    })) = rx.try_recv()
    else {
        panic!("explicit sticker picker")
    };
    assert!(lease.is_allowed());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(packs(generation, 0), w, cx);
            v.receive(
                Event::ReadReceipts(E::Context {
                    scope: Some(Scope {
                        epoch: 2,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("sticker-pack", 101u64)).visible());
    });
    steps(cx, &mut visual, 24);
    assert!(
        rx.try_recv().is_err(),
        "a real sticker catalog modal never reads or types for the underlying retained transcript"
    );
}
