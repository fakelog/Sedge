//! Actual Kit folder form controls against original synthetic native events.
use super::{PaintedTree, active};
use gpui_kit::{
    TestAppContext,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use telegram_core::{
    ChatList, Command, Event,
    folder_creation::{Candidate, Command as C, Event as E, Outcome, Review},
};
#[gpui_kit::test]
fn native_folder_review_selects_explicit_loaded_chat_preserves_list_and_never_submits_on_enter(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("chat-folder", cx);
        w.render_frame(cx);
        let item = w.find_by_label("New folder…");
        assert!(item.visible());
        w.click(item.path().last().unwrap().clone(), cx);
        w.render_frame(cx);
    });
    let Ok(Command::FolderCreation(C::Open {
        generation,
        list: ChatList::Main,
        visible,
        permit,
    })) = rx.try_recv()
    else {
        panic!("explicit creation review")
    };
    assert_eq!(
        visible
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>(),
        [11, 22]
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
    );
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::FolderCreation(E::Ready {
                    generation,
                    result: Ok(Review {
                        generation,
                        list: ChatList::Main,
                        chosen_limit: 2,
                        candidates: vec![
                            Candidate {
                                chat: 11,
                                title: super::chat(11, true).title,
                            },
                            Candidate {
                                chat: 22,
                                title: super::chat(22, false).title,
                            },
                        ],
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        let input = app
            .read(cx)
            .folder_name_fixture()
            .expect("native folder name input");
        input.update(cx, |s, cx| s.set_value("Projects", w, cx));
        w.render_frame(cx);
        w.click(("folder-chat", 11u64), cx);
        w.render_frame(cx);
        w.click("review-folder", cx);
        w.render_frame(cx);
        assert!(w.find("create-folder-confirm").visible());
        assert!(rx.try_recv().is_err());
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("create-folder-confirm", cx);
        w.render_frame(cx);
        assert!(w.try_find("create-folder-confirm").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::FolderCreation(C::Confirm{generation:g,name,included,..})) if g==generation && name=="Projects" && included==vec![11])
    );
    assert!(rx.try_recv().is_err());
    permit.revoke();
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::FolderCreation(E::Result {
                    generation,
                    outcome: Outcome::Created {
                        folder_id: 8,
                        name: "Projects".into(),
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("folder-create-result").visible());
        assert!(
            PaintedTree::capture(w, cx)
                .label_values("Created Projects. Telegram updates the folder menu.")
                > 0
        );
        assert_eq!(app.read(cx).discovery.list, ChatList::Main);
        assert!(app.read(cx).discovery.folders.is_empty());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        assert!(!permit.active());
    });
    assert!(rx.try_recv().is_err());
}
