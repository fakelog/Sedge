//! Genuine GPUI controls, synthetic native search results only.
use super::{Desktop, PaintedTree, active, chat, message};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::IndexPath, px, size,
    test::TestWindowExt as _,
};
use telegram_core::{Command, Event, GlobalSearchDestination as D, GlobalSearchHit};
fn hit(chat_id: i64, id: i64, destination: D) -> GlobalSearchHit {
    GlobalSearchHit {
        chat_id,
        message_id: id,
        chat_title: format!("Conversation {chat_id}"),
        sender: "Reviewer".into(),
        timestamp: 1800000000,
        outgoing: false,
        preview: "[Spoiler] visible context".into(),
        destination,
    }
}
pub(super) fn page(
    generation: u64,
    query: &str,
    hits: Vec<GlobalSearchHit>,
    cursor: &str,
    limited: bool,
) -> Event {
    Event::GlobalMessageSearch {
        generation,
        query: query.into(),
        hits,
        chats: vec![chat(11, true), chat(22, false)],
        next_offset: cursor.into(),
        limited,
    }
}
fn search(
    cx: &mut TestAppContext,
    compact: bool,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retained global search draft");
    if compact {
        visual.simulate_resize(size(px(460.), px(620.)));
        visual.simulate_keystrokes("ctrl-shift-f");
    } else {
        visual.simulate_resize(size(px(1000.), px(720.)));
        visual.update(|w, cx| w.click("find-chats", cx));
    }
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("search-mode-messages", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(crate::discovery::SearchScope::GlobalMessages)
        );
    });
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(rx.try_recv().is_err());
    (app, visual, rx)
}
#[gpui_kit::test]
fn global_search_actual_composite_rows_explicit_more_masked_accesskit_and_anchor(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = search(cx, false);
    visual.simulate_accessibility_activation();
    visual.simulate_input("needle");
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{generation:1,query,offset,dates})if dates==Default::default()&&query=="needle"&&offset.is_empty())
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                page(0, "needle", vec![hit(33, 7, D::Chat)], "bad", false),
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
                page(
                    1,
                    "needle",
                    vec![hit(11, 7, D::Chat), hit(22, 7, D::Message)],
                    "opaque+next",
                    false,
                ),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("global-result-11-7").visible());
        assert!(w.find("global-result-22-7").visible());
        let tree = PaintedTree::capture(w, cx);
        assert!(!tree.lacks_text("[Spoiler] visible context"));
        assert!(!tree.lacks_text("Open chat only"));
        assert!(tree.lacks_text("unmasked hidden fixture"));
        w.click("more-results", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{generation:2,query,offset,dates})if dates==Default::default()&&query=="needle"&&offset=="opaque+next")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                page(
                    2,
                    "needle",
                    vec![hit(11, 7, D::Chat), hit(22, 8, D::Message)],
                    "",
                    true,
                ),
                w,
                cx,
            );
            v.receive(
                Event::GlobalSearchHitInvalidated {
                    generation: 1,
                    chat_id: 22,
                    message_id: 7,
                },
                w,
                cx,
            );
            assert!(
                v.search_results
                    .read(cx)
                    .delegate()
                    .row(IndexPath::new(2))
                    .is_some()
            );
        });
        w.render_frame(cx);
        assert!(w.try_find("more-results").is_none());
        assert!(w.find("global-result-22-7").visible());
        w.click("global-result-22-7", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenGlobalSearchResult {
            generation: 2,
            chat_id: 22,
            message_id: 7,
            destination: D::Message
        })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(
        rx.try_recv().is_err(),
        "no separate implicit native read/open/send"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(app.read(cx).conversation.chat_id, Some(22));
        assert_eq!(app.read(cx).conversation.history_from, Some(7));
        assert!(!app.read(cx).discovery.location.unwrap().reached);
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retained global search draft"
        );
    });
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut m = message();
            m.chat_id = 22;
            m.id = 7;
            v.receive(
                Event::Messages {
                    chat_id: 22,
                    messages: vec![m],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 22,
                    from_message_id: 7,
                },
                w,
                cx,
            );
            v.receive(
                Event::MessageAnchor {
                    chat_id: 22,
                    message_id: 7,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(app.read(cx).discovery.location.unwrap().reached);
    });
}
#[gpui_kit::test]
fn global_search_compact_mode_change_settings_stale_response_and_chat_only_open(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = search(cx, true);
    visual.simulate_input("needle");
    visual.simulate_keystrokes("enter");
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SearchGlobalMessages { generation: 1, .. })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.receive(
                page(1, "needle", vec![hit(22, 7, D::Chat)], "old", false),
                w,
                cx,
            )
        });
        assert!(
            app.read(cx)
                .search_results
                .read(cx)
                .delegate()
                .row(IndexPath::new(0))
                .is_none()
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(
            telegram_core::settings::SettingsCommand::Browse { generation: 1 }
        ))
    ));
    visual.update(|w, cx| {
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).search_input.read(cx).value().as_ref(),
            "needle"
        );
        assert!(w.find("search-mode-messages").visible());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(
            telegram_core::settings::SettingsCommand::Dismiss { generation: 1 }
        ))
    ));
    assert!(
        rx.try_recv().is_err(),
        "return from Settings does not resubmit"
    );
    visual.update(|w, cx| w.click("submit-search", cx));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SearchGlobalMessages { generation: 2, .. })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                page(2, "needle", vec![hit(22, 7, D::Chat)], "", false),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("global-result-22-7", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::OpenGlobalSearchResult {
            generation: 2,
            chat_id: 22,
            message_id: 7,
            destination: D::Chat
        })
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(app.read(cx).conversation.chat_id, Some(22));
        assert!(app.read(cx).discovery.location.is_none());
        assert_eq!(
            app.read(cx).conversation.history_from,
            Some(0),
            "chat-only opens initial native history, not topic anchor"
        );
        app.update(cx, |v, cx| {
            v.receive(
                Event::HistorySettled {
                    chat_id: 22,
                    from_message_id: 0,
                },
                w,
                cx,
            )
        });
        assert!(app.read(cx).conversation.history_from.is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retained global search draft"
        );
    });
}

#[gpui_kit::test]
fn global_message_date_filter_is_explicit_utc_and_resets_old_page_without_query(
    cx: &mut TestAppContext,
) {
    use telegram_core::GlobalSearchDates;
    let (app, mut visual, rx) = search(cx, true);
    visual.simulate_accessibility_activation();
    visual.simulate_input("needle");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("global-date-edit", cx);
        w.render_frame(cx);
        assert!(w.find("global-date-from").visible() && w.find("global-date-to").visible());
        w.click("global-date-from", cx);
    });
    visual.simulate_input("2024-03-01");
    visual.update(|w, cx| w.click("global-date-to", cx));
    visual.simulate_input("2024-02-29");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("global-date-validation").visible());
        assert_eq!(w.find("global-date-apply").disabled(), Some(true));
        w.render_frame(cx);
        assert!(w.find("global-date-from").visible());
        w.click("global-date-clear", cx);
        w.render_frame(cx);
        w.click("global-date-from", cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "invalid range, field edit, clear and opening are all local"
    );
    visual.simulate_input("2024-02-29");
    visual.update(|w, cx| w.click("global-date-to", cx));
    visual.simulate_input("2024-03-01");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Enter in a date field cannot submit search or apply"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("global-date-apply", cx);
        w.render_frame(cx);
        assert!(w.try_find("global-date-from").is_none());
        assert_eq!(
            PaintedTree::capture(w, cx).label_values("2024-02-29 – 2024-03-01 · UTC"),
            1
        );
    });
    assert!(
        rx.try_recv().is_err(),
        "applying dates does not send a query"
    );
    visual.simulate_keystrokes("enter");
    let expected = GlobalSearchDates::new(Some(1709164800), Some(1709337599)).unwrap();
    let Ok(Command::SearchGlobalMessages {
        generation: 1,
        query,
        offset,
        dates,
    }) = rx.try_recv()
    else {
        panic!("explicit dated search");
    };
    assert_eq!(query, "needle");
    assert!(offset.is_empty());
    assert_eq!(dates, expected);
    visual.update(|w, cx| {
        let mut h = hit(22, 7, D::Message);
        h.timestamp = 1709164800;
        app.update(cx, |v, cx| {
            v.receive(page(1, "needle", vec![h], "opaque", false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("more-results").visible());
        app.read(cx).search_results.clone().update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(0)), w, cx)
        });
        w.click("global-date-edit", cx);
        w.render_frame(cx);
        assert!(w.try_find("global-result-22-7").is_none());
        assert!(w.try_find("more-results").is_none());
        w.click("global-date-cancel", cx);
        w.render_frame(cx);
        assert!(w.find("global-result-22-7").visible());
        assert_eq!(
            app.read(cx).search_results.read(cx).selected_index(),
            Some(IndexPath::new(0))
        );
        assert!(w.find("more-results").visible());
        w.click("more-results", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{generation:2,offset,dates,..}) if offset=="opaque"&&dates==expected)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(2, "needle", vec![], "another", false), w, cx)
        });
        w.render_frame(cx);
        w.click("global-date-edit", cx);
        w.render_frame(cx);
        w.click("global-date-clear", cx);
        w.render_frame(cx);
        w.click("global-date-apply", cx);
        w.render_frame(cx);
        assert!(w.try_find("more-results").is_none());
        assert!(w.try_find("global-result-22-7").is_none());
        assert_eq!(PaintedTree::capture(w, cx).label_values("Any date"), 1);
        app.update(cx, |v, cx| {
            v.receive(
                page(2, "needle", vec![hit(22, 7, D::Message)], "stale", false),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("global-result-22-7").is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retained global search draft"
        );
    });
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(
        rx.try_recv().is_err(),
        "new range does not use stale cursor or auto-open a row"
    );
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{generation:3,query,offset,dates})if query=="needle"&&offset.is_empty()&&dates==Default::default())
    );
}
