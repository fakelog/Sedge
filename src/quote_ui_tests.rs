//! Actual contextual controls, real native textarea selection, synthetic inbox.
use super::{Desktop, active, chat, message};
use gpui_kit::{Context, TestAppContext, Window, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    quote::{Command as C, Event as E, Target},
};
pub(super) const MID: i64 = 5 << 20;
pub(super) const TEXT: &str = "🍎tap tap";
pub(super) fn seed(ui: &mut Desktop, w: &mut Window, cx: &mut Context<Desktop>) {
    let mut c = chat(11, true);
    c.can_send_with_options = Some(true);
    ui.receive(Event::Chats(vec![c]), w, cx);
    let mut m = message();
    m.id = MID;
    m.text = TEXT.into();
    ui.receive(
        Event::Messages {
            chat_id: 11,
            messages: vec![m],
            replace: true,
            has_more: false,
        },
        w,
        cx,
    );
    ui.receive(
        Event::HistorySettled {
            chat_id: 11,
            from_message_id: 0,
        },
        w,
        cx,
    );
    ui.conversation
        .set_draft(11, "Separate ordinary draft".into());
    ui.composer
        .update(cx, |v, cx| v.set_value("Separate ordinary draft", w, cx));
}
pub(super) fn grants() -> Event {
    Event::MessageActions {
        chat_id: 11,
        message_id: MID,
        can_reply: true,
        can_edit: false,
        can_forward: false,
        can_react: false,
        can_comments: false,
        can_read_date: false,
        delete_self: false,
        delete_all: false,
    }
}
pub(super) fn ready(k: Target) -> Event {
    Event::Quote(E::Ready {
        target: k,
        token: 73,
        text: TEXT.into(),
        max: 3,
    })
}
#[gpui_kit::test]
fn exact_native_selection_review_and_single_confirm_preserve_ordinary_draft(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| seed(ui, w, cx));
        w.render_frame(cx);
        w.click(("actions", MID as u64), cx);
        app.update(cx, |ui, cx| ui.receive(grants(), w, cx));
        w.render_frame(cx);
        w.click("quote-action", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            message_id: MID,
            ..
        })
    ));
    let Ok(Command::Quote(C::Open { target: k, permit })) = rx.try_recv() else {
        panic!("explicit quote request")
    };
    assert!(permit.active());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(ready(k), w, cx));
        w.render_frame(cx);
        let (source, reply) = app.read(cx).quote_editors().unwrap();
        assert!(source.read(cx).selected_range().is_empty());
        reply.update(cx, |s, cx| s.set_value("A separate reply", w, cx));
        w.render_frame(cx);
        w.click("review-quote", cx);
        assert!(rx.try_recv().is_err());
        source.update(cx, |s, cx| s.set_selected_range(8..11, cx));
        w.render_frame(cx);
        w.click("review-quote", cx);
        w.render_frame(cx);
        assert!(rx.try_recv().is_err());
        w.click("send-quote", cx);
        w.render_frame(cx);
        assert!(w.try_find("send-quote").is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Separate ordinary draft"
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Quote(C::Confirm{target,token:73,range,reply})) if target==k && range==(8..11) && reply=="A separate reply")
    );
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-video"))]
#[gpui_kit::test]
fn quote_dialog_lease_and_pending_note_picker_ownership_keep_retained_composer(
    cx: &mut TestAppContext,
) {
    use super::video_upload_ui_tests::Clip;
    let clip = Clip::note();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            seed(ui, w, cx);
            let mut c = chat(11, true);
            c.can_send_with_options = Some(true);
            c.can_send_video_note = Some(true);
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click(("actions", MID as u64), cx);
        app.update(cx, |ui, cx| ui.receive(grants(), w, cx));
        w.render_frame(cx);
        w.click("quote-action", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            message_id: MID,
            ..
        })
    ));
    let Ok(Command::Quote(C::Open { target: k, permit })) = rx.try_recv() else {
        panic!("quote review")
    };
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| ui.receive(ready(k), w, cx));
        w.render_frame(cx);
        let (source, reply) = app.read(cx).quote_editors().unwrap();
        source.update(cx, |s, cx| s.set_selected_range(8..11, cx));
        reply.update(cx, |s, cx| s.set_value("A separate reply", w, cx));
        w.render_frame(cx);
        assert!(
            app.update(cx, |ui, cx| ui.review_note_fixture(
                11,
                clip.path.clone(),
                w,
                cx
            ))
            .is_err()
        );
        assert!(permit.active());
        w.click("review-quote", cx);
        w.render_frame(cx);
        w.click("send-quote", cx);
        w.render_frame(cx);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Quote(C::Confirm{target,..}))if target==k));
    visual.deactivate_window();
    cx.run_until_parked();
    assert!(
        !permit.active(),
        "foreground withdrawal revokes the shared lease immediately"
    );
    assert!(matches!(rx.try_recv(),Ok(Command::Quote(C::Cancel(target)))if target==k));
    visual.update(|w, cx| {
        w.activate_window();
        w.render_frame(cx);
        assert!(app.read(cx).quote_ui.waiting(11));
        assert!(w.try_find("send-quote").is_none());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Separate ordinary draft"
        );
        assert!(
            app.update(cx, |ui, cx| ui.review_note_fixture(
                11,
                clip.path.clone(),
                w,
                cx
            ))
            .is_err()
        );
        assert!(
            rx.try_recv().is_err(),
            "reviewed note remains unavailable while exact quote result is pending"
        );
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::Quote(E::Result {
                    target: k,
                    outcome: telegram_core::TextDeliveryOutcome::Rejected(
                        "Synthetic predispatch withdrawal".into(),
                    ),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(!app.read(cx).quote_ui.waiting(11));
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Separate ordinary draft"
        );
        app.update(cx, |ui, cx| {
            ui.review_note_fixture(11, clip.path.clone(), w, cx)
        })
        .unwrap();
    });
    let Ok(Command::VideoUpload(telegram_core::video_upload::Command::Review { video, .. })) =
        rx.try_recv()
    else {
        panic!("native note review after exact quote terminal")
    };
    assert_eq!(
        video.media_kind(),
        telegram_core::media::MediaKind::VideoNote
    );
    assert!(rx.try_recv().is_err());
}
