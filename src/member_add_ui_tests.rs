//! Interaction with actual Kit controls; synthetic contacts and command sink.
use super::{PaintedTree, active, chat};
use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    contact::{Contact, ContactCommand as DC, ContactEvent as DE},
    member_add::{Command as C, Event as E, Outcome},
    members::MemberKind,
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
fn single_member_native_selection_review_and_exact_confirm(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.activate_window();
        app.update(cx, |ui, cx| {
            let mut group = chat(-300, true);
            group.member_kind = Some(MemberKind::BasicGroup);
            group.title = "Projects".into();
            ui.receive(Event::Chats(vec![group]), w, cx);
            ui.open_chat(-300, w, cx);
            ui.receive(
                Event::HistorySettled {
                    chat_id: -300,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(-300))));
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    visual.update(|w, cx| app.update(cx, |ui, cx| ui.show_contacts(w, cx)));
    let Ok(Command::Contacts(DC::Browse {
        generation: directory,
        query,
    })) = rx.try_recv()
    else {
        panic!("explicit contacts");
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
        assert!(w.find("add-group-member").visible());
        w.click("add-group-member", cx);
        w.render_frame(cx);
        assert!(w.find("member-add-review").visible());
        w.click(("member-add-select", 71u64), cx);
        w.render_frame(cx);
        w.click(("member-add-select", 72u64), cx);
        w.render_frame(cx);
        assert!(rx.try_recv().is_err());
        w.click("member-add-review", cx);
        w.render_frame(cx);
    });
    let Ok(Command::MemberAdd(C::Review {
        generation,
        directory: d,
        chat,
        title,
        contact,
        permit,
    })) = rx.try_recv()
    else {
        panic!("exact reviewed member")
    };
    assert_eq!(d, directory);
    assert_eq!(chat, -300);
    assert_eq!(title, "Projects");
    assert!(contact == person(72));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(Event::MemberAdd(E::Review { generation }), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("member-add-confirm").visible());
        assert!(rx.try_recv().is_err());
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("member-add-confirm", cx);
        w.render_frame(cx);
        assert!(w.try_find("member-add-confirm").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::MemberAdd(C::Confirm{generation:g,..}))if g==generation)
    );
    assert!(rx.try_recv().is_err());
    permit.revoke();
    visual.update(|w,cx|{
        app.update(cx,|ui,cx|ui.receive(Event::MemberAdd(E::Settled{generation,outcome:Outcome::NotAdded}),w,cx));w.render_frame(cx);
        assert!(w.find("member-add-status").visible());
        assert!(PaintedTree::capture(w,cx).label_values("Telegram reported that the contact was not added. No alternative invitation was sent.")>0);
        assert_eq!(app.read(cx).conversation.chat_id,Some(-300));
    });
    assert!(rx.try_recv().is_err());
}
