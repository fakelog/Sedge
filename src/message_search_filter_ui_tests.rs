//! Actual retained native search controls driven only with synthetic messages.
use super::{active, message};
use gpui_kit::{
    App, TestAppContext, Window,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use telegram_core::{Command, Event, Message, MessageSearchFilter as F};

pub(super) fn choose(w: &mut Window, cx: &mut App, label: &str) {
    w.render_frame(cx);
    w.click("chat-search-filter", cx);
    w.render_frame(cx);
    let item = w.find_by_label(label);
    assert!(item.visible());
    w.click(item.path().last().unwrap().clone(), cx);
    w.render_frame(cx);
}
fn page(g: u64, f: F, text: &str, rows: Vec<Message>, next: i64) -> Event {
    Event::MessageSearch {
        generation: g,
        chat_id: 11,
        filter: f,
        query: text.into(),
        messages: rows,
        next_from_message_id: next,
    }
}
#[gpui_kit::test]
fn media_filter_menu_retains_query_and_never_automatically_searches(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| w.click("find-messages", cx));
    visual.simulate_input("trip");
    visual.update(|w, cx| choose(w, cx, "Photos"));
    assert!(
        rx.try_recv().is_err(),
        "choosing a filter with unsent text does not search"
    );
    visual.update(|w, cx| {
        assert_eq!(app.read(cx).search_input.read(cx).value().as_ref(), "trip");
        w.click("submit-search", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchMessages{generation:1,chat_id:11,filter:F::Photos,query,from_message_id:0}) if query=="trip")
    );
    visual.update(|w, cx| {
        choose(w, cx, "Audio");
        assert_eq!(app.read(cx).search_input.read(cx).value().as_ref(), "trip");
    });
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(
        rx.try_recv().is_err(),
        "filter invalidation never submits a new query"
    );
    let row = Message {
        id: 80,
        ..message()
    };
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(page(1, F::Photos, "trip", vec![row.clone()], 0), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("result", 80u64)).is_none());
        w.click("submit-search", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchMessages{generation:2,chat_id:11,filter:F::Audio,query,from_message_id:0}) if query=="trip")
    );
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(page(2, F::Photos, "trip", vec![row.clone()], 0), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("result", 80u64)).is_none());
        app.update(cx, |ui, cx| {
            ui.receive(page(2, F::Audio, "trip", vec![row.clone()], 70), w, cx)
        });
        w.render_frame(cx);
        w.click("more-results", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchMessages{generation:3,chat_id:11,filter:F::Audio,query,from_message_id:70}) if query=="trip")
    );
}
#[gpui_kit::test]
fn media_type_only_search_has_blank_all_disabled_and_explicit_video_browse(
    cx: &mut TestAppContext,
) {
    let (_app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.click("find-messages", cx);
        w.render_frame(cx);
        assert_eq!(w.find("submit-search").disabled(), Some(true));
        choose(w, cx, "Videos");
        assert_ne!(w.find("submit-search").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("submit-search", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchMessages{generation:1,chat_id:11,filter:F::Videos,query,from_message_id:0}) if query.is_empty())
    );
    assert!(rx.try_recv().is_err());
}
