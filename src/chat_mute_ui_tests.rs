//! Actual GPUI controls for bounded explicit notification duration selection.
use super::active;
use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use telegram_core::{
    ChatList, ChatOrganizationAction as A, ChatOrganizationOutcome as O, Command, Event,
    MuteDuration as D, NotificationChoice as N,
};

pub(super) fn actions() -> Vec<A> {
    let mut v = vec![
        A::MoveTo(ChatList::Archive),
        A::SetPinned(true),
        A::MarkUnread,
        A::Notifications(N::Mute),
        A::Notifications(N::Default),
    ];
    v.extend(D::ALL.map(|d| A::Notifications(N::MuteFor(d))));
    v
}
#[gpui_kit::test]
fn chat_mute_duration_is_separate_explicit_native_choice(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    let Ok(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation,
    }) = rx.try_recv()
    else {
        panic!("chat action");
    };
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation,
                    actions: actions(),
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("choose-mute-duration").visible());
        assert!(w.find("mute-chat").visible());
        assert!(w.try_find("mute-for-hour").is_none());
        w.click("choose-mute-duration", cx);
        w.render_frame(cx);
        assert!(w.find("mute-for-hour").visible());
        assert_eq!(w.find("confirm-mute-duration").disabled(), Some(true));
        assert!(rx.try_recv().is_err());
        w.click("mute-for-hour", cx);
        w.render_frame(cx);
        assert!(rx.try_recv().is_err());
        w.click("back-mute-duration", cx);
        w.render_frame(cx);
        assert!(w.find("choose-mute-duration").visible());
        w.click("choose-mute-duration", cx);
        w.render_frame(cx);
        assert_eq!(w.find("confirm-mute-duration").disabled(), Some(true));
        w.click("mute-for-week", cx);
        w.render_frame(cx);
        w.click("mute-for-eight-hours", cx);
        w.render_frame(cx);
        assert!(rx.try_recv().is_err());
        assert_ne!(w.find("confirm-mute-duration").disabled(), Some(true));
        w.click("confirm-mute-duration", cx);
        w.render_frame(cx);
        assert!(w.try_find("confirm-mute-duration").is_none());
    });
    let action = A::Notifications(N::MuteFor(D::EightHours));
    assert!(
        matches!(rx.try_recv(),Ok(Command::ChangeChatOrganization{chat_id:11,list:ChatList::Main,generation:g,action:a})if g==generation&&a==action)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ChatOrganizationResult {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation,
                    action,
                    outcome: O::Applied,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("chat-organization-result").visible());
        let result = w.find("chat-organization-result");
        let text = result.value().unwrap();
        assert!(
            text.contains("Muted for 8 hours")
                && text.contains("server synchronization is not independently confirmed")
        );
        assert!(w.find("close-chat-actions").visible());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn dense_compact_chat_actions_keep_mute_and_contact_controls_reachable(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, point, px, size};
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        w.activate_window();
        crate::theme::InterfaceScale::Large.apply(cx);
        app.update(cx, |ui, cx| {
            let mut c = super::chat(11, true);
            c.can_add_contact = true;
            c.can_block_user = true;
            c.can_view_profile_photos = true;
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
    });
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    visual.simulate_resize(size(px(460.), px(620.)));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    let Ok(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation,
    }) = rx.try_recv()
    else {
        panic!("actions");
    };
    visual.update(|w, cx| {
        let mut choices = actions();
        choices.push(A::Notifications(N::Unmute));
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation,
                    actions: choices,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("choose-mute-duration").visible());
        let area = w.find("chat-actions-scroll").bounds();
        assert!(area.bottom() <= px(620.));
        if w.find("block-user-action").bounds().bottom() > area.bottom() {
            w.scroll(
                "chat-actions-scroll",
                ScrollDelta::Pixels(point(px(0.), px(-500.))),
                cx,
            );
            w.render_frame(cx);
        }
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("chat-actions-scroll").bounds();
        let block = w.find("block-user-action").bounds();
        assert!(block.bottom() <= area.bottom() && block.origin.y >= area.origin.y);
    });
    assert!(rx.try_recv().is_err());
}
