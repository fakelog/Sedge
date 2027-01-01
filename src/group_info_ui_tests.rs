//! Actual GPUI controls. Native events are isolated synthetic fixtures only.
use super::{Desktop, PaintedTree, active, chat};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::WindowExt as _, test::TestWindowExt as _,
};
use telegram_core::{
    AuthStage, ChatList, Command, Event,
    group_info::{Command as C, Event as E, Field, Info, Outcome, Review},
    members::MemberKind as K,
};
const TITLE: &str = "Garden group";
const DESC: &str = "A quiet place for gardeners.";
pub(super) fn info(kind: K, editable: bool) -> Info {
    Info {
        kind,
        title: TITLE.into(),
        description: DESC.into(),
        editable,
    }
}
pub(super) fn ready(generation: u64, info: Info) -> Event {
    Event::GroupInfo(E::Ready {
        chat_id: 11,
        generation,
        result: Ok(info),
    })
}
pub(super) fn reviewed(generation: u64, field: Field, before: &str, after: &str) -> Event {
    Event::GroupInfo(E::Review {
        chat_id: 11,
        generation,
        review: Review {
            token: 41,
            field,
            before: before.into(),
            after: after.into(),
        },
    })
}
pub(super) fn open(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    kind: K,
) -> u64 {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let mut c = chat(11, true);
            c.title = TITLE.into();
            c.member_kind = Some(kind);
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    let Ok(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation,
    }) = rx.try_recv()
    else {
        panic!("chat actions")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation,
                    actions: vec![],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("open-group-info").visible());
        w.click("open-group-info", cx);
    });
    let Ok(Command::GroupInfo(C::Browse {
        chat_id: 11,
        generation,
    })) = rx.try_recv()
    else {
        panic!("explicit group info")
    };
    v.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("group-info-loading").visible());
    });
    generation
}
#[gpui_kit::test]
fn group_title_review_never_saves_on_enter_and_preserves_draft(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retained message draft");
    visual.simulate_accessibility_activation();
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    let g = open(&app, &mut visual, &rx, K::Supergroup);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(ready(g + 1, info(K::Supergroup, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("group-info-loading").visible());
        app.update(cx, |v, cx| {
            v.receive(ready(g, info(K::Supergroup, true)), w, cx)
        });
        w.render_frame(cx);
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values(TITLE), 1);
        assert_eq!(tree.label_values(DESC), 1);
        w.click("edit-group-title", cx);
        w.render_frame(cx);
        assert_eq!(w.find("review-group-change").disabled(), Some(true));
        w.click("group-title-input", cx);
    });
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Garden club");
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("review-group-change").disabled(), Some(true));
        w.click("review-group-change", cx);
        w.render_frame(cx);
        assert!(w.find("group-info-reviewing").visible());
        assert!(w.try_find("confirm-group-change").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::GroupInfo(C::Review{chat_id:11,generation,field:Field::Title,desired}))if generation==g&&desired=="Garden club")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(reviewed(g, Field::Title, TITLE, "Other change"), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-group-change").is_none());
        app.update(cx, |v, cx| {
            v.receive(reviewed(g, Field::Title, TITLE, "Garden club"), w, cx)
        });
        w.render_frame(cx);
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values(TITLE), 1);
        assert_eq!(tree.label_values("Garden club"), 1);
        let button = tree.named("Button", "Save to Telegram");
        tree.has_action(button, "Click");
        app.update(cx, |v, cx| {
            assert!(!v.command(
                Command::MessageReadDate(telegram_core::message_read_date::Command::Lookup {
                    chat_id: 11,
                    message_id: 5 << 20,
                    generation: 1
                }),
                cx
            ));
            assert!(!v.command(
                Command::SendText {
                    chat_id: 11,
                    text: "hidden".into()
                },
                cx
            ));
            assert!(!v.command(
                Command::Members(telegram_core::members::MemberCommand::Browse {
                    chat_id: 11,
                    generation: 1
                }),
                cx
            ));
        });
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "dialog Enter is not a native mutation"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("confirm-group-change", cx);
        w.render_frame(cx);
        assert!(w.find("group-info-saving").visible());
        assert!(w.try_find("group-info-saved").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::GroupInfo(C::Confirm{chat_id:11,generation,token:41}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        let mut new = info(K::Supergroup, true);
        new.title = "Garden club".into();
        app.update(cx, |v, cx| {
            v.receive(
                Event::GroupInfo(E::Settled {
                    chat_id: 11,
                    generation: g,
                    outcome: Outcome::Saved(new),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("group-info-saved").visible());
        w.click("close-group-info", cx);
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Retained message draft"
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::GroupInfo(C::Dismiss{chat_id:11,generation}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn description_clear_has_exact_review_and_permission_loss_hides_confirmation(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    let g = open(&app, &mut v, &rx, K::BasicGroup);
    v.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(ready(g, info(K::BasicGroup, true)), w, cx)
        });
        w.render_frame(cx);
        w.click("edit-group-description", cx);
        w.render_frame(cx);
        w.click("group-description-input", cx);
    });
    v.simulate_keystrokes("ctrl-a backspace");
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("review-group-change").disabled(), Some(true));
        w.click("review-group-change", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::GroupInfo(C::Review{chat_id:11,generation,field:Field::Description,desired}))if generation==g&&desired=="")
    );
    v.update(|w, cx| {
        app.update(cx, |a, cx| {
            a.receive(reviewed(g, Field::Description, DESC, ""), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("confirm-group-change").visible());
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values("Empty (clear description)"), 1);
        app.update(cx, |a, cx| {
            a.receive(
                Event::GroupInfo(E::Settled {
                    chat_id: 11,
                    generation: g,
                    outcome: Outcome::Rejected("Group permission changed.".into()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("group-info-error").visible());
        assert!(w.try_find("confirm-group-change").is_none());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn channel_is_read_only_and_auth_exit_removes_profile_metadata(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    let g = open(&app, &mut v, &rx, K::Channel);
    v.update(|w, cx| {
        app.update(cx, |a, cx| {
            a.receive(ready(g, info(K::Channel, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("group-info-read-only").visible());
        assert!(w.try_find("edit-group-title").is_none());
        assert!(w.try_find("edit-group-description").is_none());
        app.update(cx, |a, cx| {
            a.receive(
                Event::Auth(AuthStage::Unsupported("Auth changed".into())),
                w,
                cx,
            );
            a.receive(ready(g, info(K::Channel, true)), w, cx);
        });
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        assert!(!app.read(cx).group_info.active());
        let tree = PaintedTree::capture(w, cx);
        assert!(tree.lacks_text(DESC));
    });
}
