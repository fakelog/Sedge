//! Actual native controls with synthetic contacts and exact command channel.
use super::{PaintedTree, active};
use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    contact::{Contact, ContactCommand as DC, ContactEvent as DE},
    group_creation::{Command as C, Event as E, Outcome, Review},
};
fn person(id: i64) -> Contact {
    Contact {
        user_id: id,
        name: format!("Person {id}"),
        username: Some(format!("person_{id}")),
        can_remove: true,
    }
}
#[gpui_kit::test]
fn new_group_native_review_requires_explicit_selection_and_confirm(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    visual.update(|w, cx| app.update(cx, |ui, cx| ui.show_contacts(w, cx)));
    let Ok(Command::Contacts(DC::Browse {
        generation: directory,
        query,
    })) = rx.try_recv()
    else {
        panic!("user explicitly opened contacts")
    };
    assert!(query.is_empty());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Contacts(DE::Page {
                    generation: directory,
                    rows: vec![person(71), person(72)],
                    more: false,
                    truncated: false,
                    unavailable: 0,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("new-private-group").visible());
        w.click("new-private-group", cx);
        w.render_frame(cx);
    });
    let Ok(Command::GroupCreation(C::Open {
        generation,
        directory: found,
        visible,
        permit,
    })) = rx.try_recv()
    else {
        panic!("review only");
    };
    assert_eq!(found, directory);
    assert!(visible == vec![person(71), person(72)]);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::GroupCreation(E::Ready {
                    generation,
                    result: Ok(Review {
                        directory,
                        candidates: visible,
                        chosen_limit: 2,
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        let input = app.read(cx).group_name_fixture().unwrap();
        input.update(cx, |s, cx| s.set_value("Projects", w, cx));
        w.render_frame(cx);
        w.click(("group-member", 71u64), cx);
        w.render_frame(cx);
        w.click("review-group", cx);
        w.render_frame(cx);
        assert!(w.find("create-group-confirm").visible());
        assert!(rx.try_recv().is_err());
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("create-group-confirm", cx);
        w.render_frame(cx);
        assert!(w.try_find("create-group-confirm").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::GroupCreation(C::Confirm{generation:g,title,selected,..}))if g==generation&&title=="Projects"&&selected==vec![person(71)])
    );
    assert!(rx.try_recv().is_err());
    permit.revoke();
    visual.update(|w,cx|{
        app.update(cx,|ui,cx|ui.receive(Event::GroupCreation(E::Result{generation,outcome:Outcome::Created{title:"Projects".into(),added:0,not_added:vec!["Person 71 (@person_71)".into()]}}),w,cx));
        w.render_frame(cx);assert!(w.find("group-create-result").visible());
        assert!(PaintedTree::capture(w,cx).label_values("Created Projects with 0 added contacts. Telegram could not add:\nPerson 71 (@person_71)\nNo invitation links were shared.")>0);
        assert_eq!(app.read(cx).conversation.chat_id,Some(11));
    });
    assert!(rx.try_recv().is_err());
}
