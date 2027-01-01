//! Actual GPUI Kit controls and isolated synthetic bot responses. No worker.
use super::{Desktop, PaintedTree, active, message};
use gpui_kit::{
    Context, Entity, TestAppContext, VisualTestContext, Window, test::TestWindowExt as _,
};
use telegram_core::{
    AuthStage, Command, Event,
    bot_keyboard::{
        Button, Command as C, Event as E, Keyboard, Outcome, Permit, Settlement, Target,
    },
};
pub(super) const MID: i64 = 8 << 20;
pub(super) const BUTTON: &str = "bot-button-8388608-0-0";
pub(super) const OTHER: &str = "bot-button-8388608-0-1";
pub(super) fn source(v: &mut Desktop, w: &mut Window, cx: &mut Context<Desktop>, rev: u64) {
    let mut m = message();
    m.id = MID;
    m.timestamp = 1_798_688_000;
    m.outgoing = false;
    m.sender = "Fixture Bot".into();
    m.text = "Choose a color for the garden palette.".into();
    m.bot_keyboard = Some(Keyboard {
        revision: rev,
        uncertain: false,
        rows: vec![
            vec![
                Button {
                    label: "Moss".into(),
                    callback: true,
                },
                Button {
                    label: "Open website".into(),
                    callback: false,
                },
            ],
            vec![Button {
                label: "Fern".into(),
                callback: true,
            }],
        ],
    });
    v.receive(Event::Connection("Connected".into()), w, cx);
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
pub(super) fn ready(target: Target, generation: u64) -> Event {
    Event::BotKeyboard(E::Review {
        target,
        generation,
        bot: "Fixture Bot".into(),
        label: "Moss".into(),
    })
}
pub(super) fn answer(target: Target, generation: u64) -> Event {
    Event::BotKeyboard(E::Finished {
        target,
        generation,
        outcome: Outcome::Answer {
            text: "Garden palette updated.".into(),
            alert: true,
            link_omitted: true,
        },
    })
}
fn open(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    cx: &mut TestAppContext,
) -> (Target, u64, Permit) {
    v.update(|w, cx| {
        w.activate_window();
        app.update(cx, |v, cx| source(v, w, cx, 1));
        w.render_frame(cx);
    });
    cx.run_until_parked();
    v.update(|w, cx| {
        assert!(
            w.is_window_active() && w.visibility().is_visible(),
            "actual bot fixture foreground"
        );
        w.render_frame(cx);
        assert!(w.find(BUTTON).visible());
        assert_eq!(w.find(OTHER).disabled(), Some(true));
        let tree = PaintedTree::capture(w, cx);
        tree.has_action(tree.named("Button", "Bot button: Moss"), "Click");
        w.click(OTHER, cx);
        w.click(BUTTON, cx);
        w.render_frame(cx);
        assert!(w.find("bot-action-checking").visible());
        assert!(w.try_find("confirm-bot-action").is_none());
    });
    let Ok(Command::BotKeyboard(C::Review {
        target,
        generation,
        permit,
    })) = rx.try_recv()
    else {
        panic!("explicit bot review")
    };
    assert_eq!(
        (
            target.chat_id,
            target.message_id,
            target.revision,
            target.row,
            target.column
        ),
        (11, MID, 1, 0, 0)
    );
    (target, generation, permit)
}
#[gpui_kit::test]
fn bot_button_review_is_separate_correlated_explicit_and_draft_is_retained(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    v.simulate_input("Retained private draft");
    let (t, g, _lease) = open(&app, &mut v, &rx, cx);
    v.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(t, g + 1), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("confirm-bot-action").is_none());
        app.update(cx, |v, cx| v.receive(ready(t, g), w, cx));
        w.render_frame(cx);
        assert!(w.find("confirm-bot-action").visible());
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values("Fixture Bot"), 1);
        tree.has_action(tree.named("Button", "Send to bot"), "Click");
    });
    v.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Enter is not native bot confirmation"
    );
    v.update(|w, cx| {
        w.click("confirm-bot-action", cx);
        w.render_frame(cx);
        assert!(w.find("bot-action-pending").visible());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BotKeyboard(C::Confirm{target,generation}))if target==t&&generation==g)
    );
    v.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(answer(t, g), w, cx));
        w.render_frame(cx);
        assert!(w.find("bot-action-answer-title").visible());
        assert_eq!(
            PaintedTree::capture(w, cx).label_values("Garden palette updated."),
            1
        );
        w.click("close-bot-action", cx);
        w.render_frame(cx);
        assert!(w.try_find("bot-action-answer").is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Retained private draft"
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BotKeyboard(C::Dismiss{target,generation}))if target==t&&generation==g)
    );
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn bot_button_review_cancels_on_edit_and_auth_and_ignores_old_reply(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    let (t, g, _lease) = open(&app, &mut v, &rx, cx);
    v.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(t, g), w, cx));
        w.render_frame(cx);
        app.update(cx, |v, cx| source(v, w, cx, 2));
        w.render_frame(cx);
        assert!(w.find("bot-action-changed").visible());
        assert!(w.try_find("confirm-bot-action").is_none());
        app.update(cx, |v, cx| {
            v.receive(Event::Auth(AuthStage::PhoneNumber), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("bot-action-changed").is_none());
        app.update(cx, |v, cx| v.receive(answer(t, g), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("bot-action-answer").is_none());
    });
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|c| matches!(c, Command::BotKeyboard(C::Confirm { .. })))
    );
}

#[gpui_kit::test]
fn bot_review_loses_foreground_without_submitting_and_never_reopens_on_late_reply(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    let (t, g, _lease) = open(&app, &mut visual, &rx, cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(t, g), w, cx));
        w.render_frame(cx);
        assert!(w.find("confirm-bot-action").visible());
    });
    visual.deactivate_window();
    visual.update(|w, cx| {
        assert!(!w.is_window_active());
        w.render_frame(cx);
        assert!(w.try_find("confirm-bot-action").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BotKeyboard(C::Dismiss{target,generation}))if target==t&&generation==g)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(answer(t, g), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("bot-action-answer").is_none());
    });
    assert!(rx.try_recv().is_err());
}

fn settled(target: Target, generation: u64, settlement: Settlement) -> Event {
    Event::BotKeyboard(E::Settled {
        target,
        generation,
        settlement,
    })
}
#[cfg(unix)]
#[gpui_kit::test]
fn bot_profile_switch_waits_for_retired_owner_and_discards_old_worker_answers(
    cx: &mut TestAppContext,
) {
    use std::{os::unix::fs::DirBuilderExt, path::PathBuf};
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).unwrap();
    let root = std::env::temp_dir().join(format!(
        "sedge-bot-profile-switch-{}",
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let fixture = Fixture(root);
    let (app, mut v, rx_a) = active(cx);
    v.simulate_accessibility_activation();
    let (t, g, _lease) = open(&app, &mut v, &rx_a, cx);
    let a_epoch = v.update(|_, cx| app.read(cx).session_id());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.account.profile_base = Ok(fixture.0.join("sedge"));
            assert!(ui.receive_worker_event(a_epoch, ready(t, g), w, cx));
        });
        w.render_frame(cx);
        w.click("confirm-bot-action", cx);
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
    });
    assert!(
        matches!(rx_a.try_recv(),Ok(Command::BotKeyboard(C::Confirm{target,generation}))if target==t&&generation==g)
    );
    v.deactivate_window();
    v.update(|w, cx| {
        w.render_frame(cx);
        assert!(!app.read(cx).bot_keyboard.active());
        assert!(
            app.read(cx).profile_switch_busy(),
            "a hidden native callback owner must block switching"
        );
    });
    assert!(
        matches!(rx_a.try_recv(),Ok(Command::BotKeyboard(C::Dismiss{target,generation}))if target==t&&generation==g)
    );
    v.update(|w, cx| {
        w.activate_window();
        app.update(cx, |ui, cx| {
            // Content-free exact settlement is allowed while the old view is
            // hidden. A raw late answer may not recreate the dialog.
            assert!(ui.receive_worker_event(a_epoch, settled(t, g, Settlement::Answered), w, cx));
            assert!(ui.receive_worker_event(a_epoch, answer(t, g), w, cx));
            assert!(!ui.profile_switch_busy());
            ui.review_profile_switch(w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find("bot-action-answer").is_none());
        w.click("switch-profile-choice", cx);
        w.render_frame(cx);
    });
    v.simulate_keystrokes("down enter");
    v.update(|w, cx| {
        w.render_frame(cx);
        w.click("confirm-profile-switch", cx);
        assert!(app.read(cx).profile_switch.pending());
        assert_eq!(app.read(cx).account.profile, 0);
    });
    assert!(matches!(
        rx_a.try_recv(),
        Ok(Command::CloseForProfileSwitch { .. })
    ));
    assert!(rx_a.try_recv().is_err());
    let (tx_b, rx_b) = async_channel::bounded(32);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            // The actual signed preauth receiver/flock barrier is proven in
            // transport tests. This UI fixture supplies its verified signal,
            // then a separate manually selected synthetic worker channel.
            ui.worker_stopped(true, w, cx);
            assert!(ui.stage.is_none());
            assert!(ui.commands.is_none());
            assert_eq!(ui.account.profile, 1);
            assert!(!ui.account.selected_path().unwrap().exists());
            assert!(!ui.bot_keyboard.switch_busy());
            ui.session_epoch = ui.session_epoch.checked_add(1).unwrap();
            ui.commands = Some(tx_b);
            let b = ui.session_id();
            assert!(ui.receive_worker_event(b, Event::Auth(AuthStage::Ready), w, cx));
            ui.receive_worker_event(b, Event::Chats(vec![super::chat(11, true)]), w, cx);
            ui.open_chat(11, w, cx);
        });
        w.render_frame(cx);
    });
    assert!(matches!(rx_b.try_recv(), Ok(Command::OpenChat(11))));
    let (t_b, g_b, _) = open(&app, &mut v, &rx_b, cx);
    assert_ne!(
        g_b, g,
        "callback generations never alias across local profiles"
    );
    let b_epoch = v.update(|_, cx| app.read(cx).session_id());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            assert!(ui.receive_worker_event(b_epoch, ready(t_b, g_b), w, cx));
        });
        w.render_frame(cx);
        w.click("confirm-bot-action", cx);
        w.render_frame(cx);
        app.update(cx, |ui, cx| {
            // Even a forged old-epoch event carrying B's same source/serial
            // cannot navigate, show text/alert/link, or settle B's owner.
            assert!(!ui.receive_worker_event(a_epoch, answer(t, g), w, cx));
            assert!(!ui.receive_worker_event(a_epoch, answer(t_b, g_b), w, cx));
            assert!(!ui.receive_worker_event(
                a_epoch,
                settled(t_b, g_b, Settlement::Answered),
                w,
                cx
            ));
        });
        w.render_frame(cx);
        assert!(w.find("bot-action-pending").visible());
        assert!(w.try_find("bot-action-answer").is_none());
        assert!(app.read(cx).profile_switch_busy());
        app.update(cx, |ui, cx| {
            assert!(ui.receive_worker_event(
                b_epoch,
                settled(t_b, g_b, Settlement::Answered),
                w,
                cx
            ));
            assert!(ui.receive_worker_event(b_epoch, answer(t_b, g_b), w, cx));
        });
        w.render_frame(cx);
        assert!(w.find("bot-action-answer-title").visible());
        w.click("close-bot-action", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).profile_switch_busy());
    });
    assert!(
        matches!(rx_b.try_recv(),Ok(Command::BotKeyboard(C::Confirm{target,generation}))if target==t_b&&generation==g_b)
    );
    assert!(
        matches!(rx_b.try_recv(),Ok(Command::BotKeyboard(C::Dismiss{target,generation}))if target==t_b&&generation==g_b)
    );
    assert!(rx_b.try_recv().is_err());
}
#[gpui_kit::test]
fn ambiguous_bot_callback_keeps_profile_switch_locked_after_dismiss(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    v.simulate_accessibility_activation();
    let (t, g, _) = open(&app, &mut v, &rx, cx);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(ready(t, g), w, cx));
        w.render_frame(cx);
        w.click("confirm-bot-action", cx);
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
        app.update(cx, |ui, cx| {
            ui.receive(settled(t, g, Settlement::Unverified), w, cx)
        });
        w.render_frame(cx);
        w.click("close-bot-action", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).bot_keyboard.active());
        assert!(app.read(cx).profile_switch_busy());
        app.update(cx, |ui, cx| {
            // A contradictory stale status cannot clear a terminal unknown.
            ui.receive(settled(t, g, Settlement::Answered), w, cx);
            ui.receive(answer(t, g), w, cx);
            ui.review_profile_switch(w, cx);
        });
        w.render_frame(cx);
        assert!(app.read(cx).profile_switch_busy());
        assert!(w.try_find("confirm-profile-switch").is_none());
        assert!(w.try_find("bot-action-answer").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::BotKeyboard(C::Confirm{target,generation}))if target==t&&generation==g)
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::BotKeyboard(C::Dismiss{target,generation}))if target==t&&generation==g)
    );
    assert!(rx.try_recv().is_err());
}
