//! Actual native GPUI inputs and buttons with an isolated mock actor. No GPS,
//! account, external URLs, network or automatic location acquisition.
use super::{Desktop, PaintedTree, active, chat};
use gpui_kit::{Context, TestAppContext, Window, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    location::{Command as C, Event as E, Status},
};
pub(super) fn fixture(v: &mut Desktop, w: &mut Window, cx: &mut Context<Desktop>) {
    let mut c = chat(11, true);
    c.title = "Fixture recipient".into();
    c.can_send_with_options = Some(true);
    c.can_send_reviewed_basic = true;
    c.forum_available = Some(false);
    v.receive(Event::Chats(vec![c]), w, cx);
    v.receive(
        Event::HistorySettled {
            chat_id: 11,
            from_message_id: 0,
        },
        w,
        cx,
    );
}
#[gpui_kit::test]
fn native_location_uses_explicit_review_named_inputs_and_preserves_text_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_input("Independent text draft");
    visual.update(|w, _| w.activate_window());
    visual.run_until_parked();
    visual.update(|w, cx| {
        assert!(w.is_window_active());
        app.update(cx, |v, cx| fixture(v, w, cx));
        w.render_frame(cx);
        assert!(w.try_find("choose-location").is_none());
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-location", cx);
        w.render_frame(cx);
        assert!(w.find("location-latitude").visible());
        assert!(w.find("location-longitude").visible());
        w.click("location-latitude", cx);
    });
    visual.simulate_input("12,3");
    visual.update(|w, cx| w.click("location-longitude", cx));
    visual.simulate_input("-34.5");
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("location-review", cx);
        assert!(w.try_find("location-send").is_none());
    });
    assert!(
        rx.try_recv().is_err(),
        "decimal comma must not silently send another point"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.set_location_fixture("12.123456", "-34.5", w, cx)
        });
        w.render_frame(cx);
        w.click("location-review", cx);
        w.render_frame(cx);
        assert!(w.try_find("location-send").is_none());
    });
    let Ok(Command::StaticLocation(C::Review(r))) = rx.try_recv() else {
        panic!("explicit review")
    };
    assert_eq!(r.point().latitude(), "12.123456");
    assert_eq!(r.point().longitude(), "-34.5");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::StaticLocation(E {
                    review: r.clone(),
                    status: Status::Ready {
                        recipient: "Fixture recipient".into(),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            PaintedTree::capture(w, cx).label_values("Send one fixed point to Fixture recipient?"),
            1
        );
        assert!(w.find("location-send").visible());
        w.click("location-send", cx);
        w.render_frame(cx);
        assert!(w.try_find("location-send").is_none());
    });
    let Ok(Command::StaticLocation(C::Confirm(c))) = rx.try_recv() else {
        panic!("explicit confirmation")
    };
    assert!(c.same(&r));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::StaticLocation(E {
                    review: r,
                    status: Status::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            PaintedTree::capture(w, cx).label_values("Static location sent."),
            1
        );
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Independent text draft"
        );
        w.click("location-close", cx);
    });
    assert!(rx.try_recv().is_err());
}
