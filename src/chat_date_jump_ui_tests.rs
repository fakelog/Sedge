use super::{active, message};
use gpui_kit::{
    TestAppContext, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use telegram_core::{Command, DateJumpAnchor, DateJumpCutoff, Event};
const ID: i64 = 8 << 20;

#[gpui_kit::test]
fn calendar_selection_never_queries_only_go_authorizes_matching_ordinary_anchor(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.activate_window();
        w.click("find-messages", cx);
        w.render_frame(cx);
    });
    visual.simulate_input("Retained search");
    visual.update(|w, cx| {
        w.click("jump-to-date", cx);
        w.render_frame(cx);
        assert_eq!(w.find("date-jump-go").disabled(), Some(true));
        assert!(w.find("chat-date-calendar").visible());
        let today = calendar_jiff::tz::TimeZone::UTC
            .to_datetime(calendar_jiff::Timestamp::now())
            .date()
            .to_string();
        let day = w.find_by_label(&today);
        assert!(day.visible());
        w.click(day.path().last().unwrap().clone(), cx);
        w.render_frame(cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "choosing a native calendar day never sends a command"
    );
    visual.update(|w, cx| {
        assert_ne!(w.find("date-jump-go").disabled(), Some(true));
        w.click("date-jump-go", cx);
        w.render_frame(cx);
    });
    let Command::JumpToDate {
        generation,
        chat_id: 11,
        cutoff,
    } = rx.try_recv().unwrap()
    else {
        panic!("explicit Go command")
    };
    assert_eq!(i64::from(cutoff.seconds()) % 86400, 86399);
    assert!(rx.try_recv().is_err(), "Go awaits exact native reply");
    let anchor = DateJumpAnchor {
        message_id: ID,
        timestamp: cutoff.seconds() - 20,
    };
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DateJumpResult {
                    generation: generation - 1,
                    chat_id: 11,
                    cutoff,
                    result: Ok(anchor),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("date-jump-go").visible());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DateJumpResult {
                    generation,
                    chat_id: 11,
                    cutoff,
                    result: Ok(anchor),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("date-jump-go").is_none());
        assert_eq!(app.read(cx).conversation.history_from, Some(ID));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::OpenSearchMessage{generation:g,chat_id:11,message_id:ID})if g==generation)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(rx.try_recv().is_err());
    let mut row = message();
    row.id = ID;
    row.timestamp = i64::from(anchor.timestamp);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![row],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            ui.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: ID,
                },
                w,
                cx,
            );
            ui.receive(
                Event::MessageAnchor {
                    chat_id: 11,
                    message_id: ID,
                },
                w,
                cx,
            );
            assert!(ui.discovery.location.is_some());
        })
    });
}
#[gpui_kit::test]
fn cancel_pending_date_keeps_query_and_late_answer_does_not_open(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(460.), px(620.)));
    visual.update(|_, cx| crate::theme::InterfaceScale::Large.apply(cx));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.rem_size(), px(20.));
        assert!(super::Desktop::narrow(w));
        w.click("find-messages", cx);
    });
    visual.simulate_input("Keep query");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("jump-to-date", cx);
        w.render_frame(cx);
        assert!(w.find("chat-date-calendar").visible());
        assert!(w.find("date-jump-go").visible());
        assert!(w.find("date-jump-cancel").visible());
        w.click("date-jump-today", cx);
        w.render_frame(cx);
        let today = calendar_jiff::tz::TimeZone::UTC
            .to_datetime(calendar_jiff::Timestamp::now())
            .date()
            .to_string();
        assert_eq!(w.find("date-jump-selected").value(), Some(today.as_str()));
    });
    assert!(rx.try_recv().is_err());
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("calendar-YearToggle", cx);
        w.render_frame(cx);
        // Navigate via the native year pages, rather than injecting a date
        // into a control whose pointer focus can still belong to Today.
        for _ in 0..4 {
            if w.try_find("calendar-year-2024").is_some() {
                break;
            }
            w.click("calendar-prev", cx);
            w.render_frame(cx);
        }
        w.click("calendar-year-2024", cx);
        w.render_frame(cx);
        w.click("calendar-MonthToggle", cx);
        w.render_frame(cx);
        w.click("calendar-month-2", cx);
        w.render_frame(cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "calendar month/year navigation is only local"
    );
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        let leap = w.find_by_label("2024-02-29");
        assert!(leap.visible());
        let grid = w.find("chat-date-calendar").bounds();
        let saturday = w.find_by_label("2024-03-02");
        assert!(saturday.visible());
        let cell = saturday.bounds();
        assert!(cell.origin.x + cell.size.width <= grid.origin.x + grid.size.width);
        w.click(leap.path().last().unwrap().clone(), cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("date-jump-selected").value(),
            Some("2024-02-29"),
            "calendar grid={grid:?} leap={:?} footer={:?}",
            leap.bounds(),
            w.find("date-jump-go").bounds()
        );
        assert_ne!(w.find("date-jump-go").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| w.click("date-jump-go", cx));
    let Command::JumpToDate {
        generation,
        chat_id: 11,
        cutoff,
    } = rx.try_recv().unwrap()
    else {
        panic!("Go")
    };
    assert_eq!(cutoff, DateJumpCutoff::from_seconds(1709251199).unwrap());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("date-jump-today").disabled(), Some(true));
        assert_eq!(w.find_by_label("2024-02-28").disabled(), Some(true));
        assert_eq!(w.find("date-jump-go").disabled(), Some(true));
        w.click("date-jump-cancel", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).search_input.read(cx).value().as_ref(),
            "Keep query"
        );
    });
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::DateJumpResult {
                    generation,
                    chat_id: 11,
                    cutoff,
                    result: Ok(DateJumpAnchor {
                        message_id: ID,
                        timestamp: 1709251000,
                    }),
                },
                w,
                cx,
            )
        })
    });
    assert!(
        rx.try_recv().is_err(),
        "a late date result cannot open another view"
    );
}
