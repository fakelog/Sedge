//! Isolated actual native controls with synthetic permission/read-date events.
use super::{Desktop, PaintedTree, active, chat, message};
use gpui_kit::{
    Context, Entity, TestAppContext, VisualTestContext, Window, test::TestWindowExt as _,
};
use telegram_core::{
    AuthStage, Command, Event,
    message_read_date::{Command as C, Event as E, Result as R},
};
pub(super) const MID: i64 = 5 << 20;
pub(super) const DATE: i64 = 1_798_688_000;
pub(super) fn source(
    v: &mut Desktop,
    w: &mut Window,
    cx: &mut Context<Desktop>,
    outgoing: bool,
    known_person: bool,
) {
    let mut c = chat(11, true);
    c.title = "Ari".into();
    c.forum_available = Some(false);
    c.can_block_user = known_person;
    v.receive(Event::Chats(vec![c, chat(22, false)]), w, cx);
    let mut m = message();
    m.id = MID;
    m.timestamp = DATE;
    m.text = "Thanks for reviewing the sketches.".into();
    m.outgoing = outgoing;
    v.receive(
        Event::Messages {
            chat_id: 11,
            messages: vec![m],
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
}
pub(super) fn grants(allowed: bool) -> Event {
    Event::MessageActions {
        chat_id: 11,
        message_id: MID,
        can_reply: true,
        can_edit: true,
        can_forward: false,
        can_react: false,
        can_comments: false,
        can_read_date: allowed,
        delete_self: false,
        delete_all: false,
    }
}
pub(super) fn result(generation: u64, result: R) -> Event {
    Event::MessageReadDate(E {
        chat_id: 11,
        message_id: MID,
        generation,
        result,
    })
}
fn open(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    allowed: bool,
) {
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click(("actions", MID as u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            chat_id: 11,
            message_id: MID
        })
    ));
    v.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(grants(allowed), w, cx));
        w.render_frame(cx);
    });
    assert!(
        rx.try_recv().is_err(),
        "opening a context menu never fetches read time"
    );
}
#[gpui_kit::test]
fn native_read_time_is_contextual_explicit_correlated_and_removed_on_close(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_input("Keep this draft");
    visual.update(|w, cx| app.update(cx, |v, cx| source(v, w, cx, true, true)));
    open(&app, &mut visual, &rx, true);
    visual.update(|w, cx| {
        assert!(w.find("message-read-date").visible());
        w.click("message-read-date", cx);
        w.render_frame(cx);
        assert!(w.find("message-read-date-result").visible());
        assert!(w.try_find("message-read-date").is_none());
    });
    let Ok(Command::MessageReadDate(C::Lookup {
        chat_id: 11,
        message_id: MID,
        generation: g,
    })) = rx.try_recv()
    else {
        panic!("explicit native read-time lookup")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(result(g + 1, R::PeerPrivacy), w, cx));
        w.render_frame(cx);
        assert_eq!(
            PaintedTree::capture(w, cx).label_values("Checking read time…"),
            1
        );
        app.update(cx, |v, cx| v.receive(result(g, R::Read(DATE + 50)), w, cx));
        w.render_frame(cx);
        let local = jiff::Timestamp::from_second(DATE + 50)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::system());
        assert_eq!(
            PaintedTree::capture(w, cx).label_values(&format!(
                "Read on {}",
                local.strftime("%Y-%m-%d %H:%M:%S %Z")
            )),
            1
        );
    });
    visual.simulate_keystrokes("escape");
    assert!(
        matches!(rx.try_recv(),Ok(Command::MessageReadDate(C::Dismiss{chat_id:11,message_id:MID,generation}))if generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(result(g, R::Read(DATE + 70)), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("message-read-date-result").is_none());
        assert_eq!(app.read(cx).conversation.draft(11), "Keep this draft");
    });
    assert!(
        rx.try_recv().is_err(),
        "no activity or auto-retry on dismissal"
    );
}
#[gpui_kit::test]
fn native_read_date_denied_for_incoming_or_unknown_and_privacy_never_suggests_bypass(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    for (outgoing, known, allowed) in [
        (true, true, false),
        (false, true, true),
        (true, false, true),
    ] {
        visual.update(|w, cx| app.update(cx, |v, cx| source(v, w, cx, outgoing, known)));
        open(&app, &mut visual, &rx, allowed);
        visual.update(|w, _| assert!(w.try_find("message-read-date").is_none()));
        visual.simulate_keystrokes("escape");
        assert!(rx.try_recv().is_err());
    }
    visual.update(|w, cx| app.update(cx, |v, cx| source(v, w, cx, true, true)));
    open(&app, &mut visual, &rx, true);
    visual.update(|w, cx| w.click("message-read-date", cx));
    let Ok(Command::MessageReadDate(C::Lookup { generation: g, .. })) = rx.try_recv() else {
        panic!("explicit lookup")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(result(g, R::PeerPrivacy), w, cx));
        w.render_frame(cx);
        assert_eq!(
            PaintedTree::capture(w, cx)
                .label_values("The other person's privacy settings hide the read time."),
            1
        );
        assert!(w.try_find("message-read-date").is_none());
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("message-read-date-result").is_none());
    });
}
