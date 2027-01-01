//! Native GPUI component actions against a closed synthetic command channel.
use super::{Desktop, PaintedTree, active, chat, message};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    contact_card::{Card, Command as C, Event as E, Outcome, Permit, Received, Review},
};

pub(super) fn card() -> Card {
    Card::manual("Synthetic", "Gardener", "+12025550123").unwrap()
}
pub(super) fn row() -> telegram_core::Message {
    let mut m = message();
    m.id = 1 << 20;
    m.outgoing = false;
    m.is_text = false;
    m.text = "Contact card".into();
    m.contact_card = Received::fixture(&serde_json::json!({
        "@type":"message","id":m.id,"is_outgoing":false,"is_channel_post":false,"can_be_saved":true,"topic_id":null,
        "sending_state":null,"scheduling_state":null,"restriction_info":null,"self_destruct_in":0.0,
        "ephemeral_message_id":0,"paid_message_star_count":0,"is_paid_star_suggested_post":false,
        "is_paid_gram_suggested_post":false,
        "content":{"@type":"messageContact","contact":{"@type":"contact","first_name":"Synthetic",
            "last_name":"Gardener","phone_number":"12025550123","vcard":"Synthetic ignored","user_id":123}}
    }));
    assert!(m.contact_card.is_some());
    m
}
pub(super) fn select(app: &Entity<Desktop>, v: &mut VisualTestContext) {
    v.update(|w, _| w.activate_window());
    v.run_until_parked();
    v.update(|w, cx| {
        assert!(w.is_window_active(), "natural foreground event settled");
        app.update(cx, |ui, cx| {
            let mut c = chat(11, true);
            c.can_send_reviewed_basic = true;
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.find("choose-contact-card").visible());
        w.click("choose-contact-card", cx);
        w.render_frame(cx);
        assert!(w.find("contact-card-first").visible());
        assert_eq!(w.find("review-contact-card").disabled(), Some(true));
    });
}
pub(super) fn fill(v: &mut VisualTestContext) {
    for (id, text) in [
        ("contact-card-first", "Synthetic"),
        ("contact-card-last", "Gardener"),
        ("contact-card-phone", "+12025550123"),
    ] {
        v.update(|w, cx| w.click(id, cx));
        v.simulate_input(text);
    }
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("review-contact-card").disabled(), Some(true));
        assert!(w.find("review-contact-card").visible());
    });
}
pub(super) fn review(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) -> (u64, Permit) {
    v.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "form Enter never transmits any contact action"
    );
    v.update(|w, cx| w.click("review-contact-card", cx));
    let Ok(Command::ContactCard(C::Review {
        chat_id: 11,
        generation,
        permit,
        card: c,
    })) = rx.try_recv()
    else {
        panic!("actual Review action")
    };
    assert_eq!(c, card());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Ready {
                    chat_id: 11,
                    generation: generation + 1,
                    result: Ok(Review {
                        token: 42,
                        recipient: "Wrong generation".into(),
                        card: card(),
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-card-checking").visible());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Ready {
                    chat_id: 11,
                    generation,
                    result: Ok(Review {
                        token: 42,
                        recipient: "Conversation 11".into(),
                        card: card(),
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-card-recipient").visible());
        assert!(w.find("contact-card-reviewed-phone").visible());
    });
    assert!(rx.try_recv().is_err());
    (generation, permit)
}
#[gpui_kit::test]
fn card_form_review_and_single_send_preserve_native_draft_and_ignore_stale_results(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.simulate_input("unsent message draft");
    v.simulate_accessibility_activation();
    select(&app, &mut v);
    fill(&mut v);
    let (g, p) = review(&app, &mut v, &rx);
    v.update(|w, cx| {
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values("Conversation 11"), 1);
        assert_eq!(tree.label_values("+12025550123"), 1);
        w.click("confirm-contact-card", cx);
        w.render_frame(cx);
        assert!(w.find("contact-card-sending").visible());
        assert!(w.try_find("confirm-contact-card").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ContactCard(C::Confirm{chat_id:11,generation,token:42, ..}))if generation==g)
    );
    assert!(p.active());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Result {
                    chat_id: 11,
                    generation: g,
                    token: 43,
                    outcome: Outcome::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-card-sending").visible());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Result {
                    chat_id: 11,
                    generation: g,
                    token: 42,
                    outcome: Outcome::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-card-sent").visible());
        w.click("close-contact-card", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).conversation.draft(11), "unsent message draft");
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn contact_review_loses_real_foreground_and_no_hidden_send(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    select(&app, &mut v);
    fill(&mut v);
    let (g, p) = review(&app, &mut v, &rx);
    v.deactivate_window();
    v.update(|w, cx| w.render_frame(cx));
    assert!(!p.active());
    assert!(
        matches!(rx.try_recv(),Ok(Command::ContactCard(C::Cancel{chat_id:11,generation}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn unknown_contact_result_does_not_unlock_on_contradictory_late_sent(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    select(&app, &mut v);
    fill(&mut v);
    let (g, _) = review(&app, &mut v, &rx);
    v.update(|w, cx| w.click("confirm-contact-card", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::ContactCard(C::Confirm{chat_id:11,generation,token:42,..}))if generation==g)
    );
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Result {
                    chat_id: 11,
                    generation: g,
                    token: 42,
                    outcome: Outcome::Unverified("Delivery unverified.".into()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-card-unverified").visible());
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ContactCard(E::Result {
                    chat_id: 11,
                    generation: g,
                    token: 42,
                    outcome: Outcome::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("contact-card-unverified").visible());
        w.click("close-contact-card", cx);
        w.render_frame(cx);
        assert!(app.read(cx).contact_cards.busy(11));
        assert!(!app.read(cx).may_contact_card(11, cx));
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn received_card_is_plain_accessible_name_and_number_not_a_phone_or_import_action(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![row()],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("received-contact-name", 1u64 << 20)).visible());
        assert!(w.find(("received-contact-phone", 1u64 << 20)).visible());
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values("Synthetic Gardener"), 1);
        assert_eq!(tree.label_values("+12025550123"), 1);
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn compact_attach_owns_only_one_reviewed_basic_form_and_unknown_cannot_open_other(
    cx: &mut TestAppContext,
) {
    use telegram_core::location::{Command as L, Event as LE, Status};
    let (app, mut v, rx) = active(cx);
    v.simulate_input("Independent draft");
    v.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    v.update(|w, _| w.activate_window());
    v.run_until_parked();
    v.update(|w, cx| {
        assert!(w.is_window_active(), "natural foreground event settled");
        app.update(cx, |ui, cx| {
            let mut c = chat(11, true);
            c.can_send_reviewed_basic = true;
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.find("choose-location").visible());
        assert!(w.find("choose-contact-card").visible());
        w.click("choose-location", cx);
        w.render_frame(cx);
        assert!(w.find("location-latitude").visible());
        // The other exact action cannot replace even a not-yet-reviewed form.
        assert!(!app.read(cx).may_contact_card(11, cx));
        app.update(cx, |ui, cx| ui.open_contact_card(11, w, cx));
        w.render_frame(cx);
        assert!(w.try_find("contact-card-first").is_none());
        app.update(cx, |ui, cx| {
            ui.set_location_fixture("12.123456", "-34.5", w, cx)
        });
        w.render_frame(cx);
        w.click("location-review", cx);
    });
    let Ok(Command::StaticLocation(L::Review(r))) = rx.try_recv() else {
        panic!("actual explicit location review")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::StaticLocation(LE {
                    review: r.clone(),
                    status: Status::Ready {
                        recipient: "Conversation 11".into(),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("location-send", cx);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::StaticLocation(L::Confirm(ref x)))if x.same(&r)));
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::StaticLocation(LE {
                    review: r.clone(),
                    status: Status::Unknown,
                }),
                w,
                cx,
            )
        });
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::StaticLocation(LE {
                    review: r,
                    status: Status::Sent,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("location-close").visible());
        w.click("location-close", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).may_contact_card(11, cx));
        assert!(app.read(cx).locations.busy_in(11));
        assert_eq!(app.read(cx).conversation.draft(11), "Independent draft");
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn contact_form_cannot_be_displaced_by_location_and_deliberate_cancel_releases_form(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    select(&app, &mut v);
    v.update(|w, cx| {
        assert!(!app.read(cx).may_share_location(11, cx));
        app.update(cx, |ui, cx| ui.start_location(11, w, cx));
        w.render_frame(cx);
        assert!(w.try_find("location-latitude").is_none());
        assert!(w.find("contact-card-first").visible());
        w.click("close-contact-card", cx);
        w.render_frame(cx);
        assert!(app.read(cx).may_share_location(11, cx));
    });
    assert!(rx.try_recv().is_err());
}
