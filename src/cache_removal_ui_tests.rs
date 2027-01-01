//! Real GPUI controls, synthetic private file and isolated actor channel.
use super::{
    Desktop, PaintedTree, active, message,
    message_read_date_ui_tests::{MID, grants},
};
use gpui_kit::{Context, TestAppContext, Window, test::TestWindowExt as _};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};
use telegram_core::{
    Command, Event, Message,
    media::{
        LocalMedia, MediaAttachment,
        cache_removal::{Command as C, Event as E, Status},
    },
};
pub(super) struct Fixture(PathBuf);
impl Fixture {
    pub(super) fn new() -> Self {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        let root =
            std::env::temp_dir().join(format!("sedge-cache-ui-{:x}", u128::from_le_bytes(id)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::write(root.join("fixture"), b"example").unwrap();
        Self(root)
    }
    pub(super) fn source(&self, app: &mut Desktop, w: &mut Window, cx: &mut Context<Desktop>) {
        let p = self.0.join("fixture");
        let native = serde_json::json!({"@type":"message","id":MID,"chat_id":11,"can_be_saved":true,"is_outgoing":false,"is_channel_post":false,
        "paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,
        "media_album_id":"0","ephemeral_message_id":0,"self_destruct_in":0.0,
        "content":{"@type":"messageDocument","document":{"@type":"document","file_name":"Meeting notes.txt","mime_type":"text/plain","document":{
        "@type":"file","id":8,"size":7,"local":{"@type":"localFile","path":p,"can_be_deleted":true,"can_be_downloaded":true,"is_downloading_active":false,"is_downloading_completed":true},
        "remote":{"@type":"remoteFile","id":"fixture","unique_id":"fixture_unique","is_uploading_active":false,"is_uploading_completed":true}}}}});
        let m = Message {
            id: MID,
            is_text: false,
            outgoing: false,
            text: "Meeting notes".into(),
            media: MediaAttachment::from_message(&native),
            local_media: LocalMedia::verified_test_download(&self.0, &p, 8),
            ..message()
        };
        app.receive(
            Event::Messages {
                chat_id: 11,
                messages: vec![m],
                replace: true,
                has_more: false,
            },
            w,
            cx,
        );
        app.receive(
            Event::HistorySettled {
                chat_id: 11,
                from_message_id: 0,
            },
            w,
            cx,
        );
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[gpui_kit::test]
fn cache_review_is_contextual_cancel_is_safe_confirm_explicit_and_single(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_input("Keep this draft");
    visual.update(|w, _| w.activate_window());
    visual.run_until_parked();
    visual.update(|w, cx| {
        assert!(w.is_window_active());
        app.update(cx, |v, cx| f.source(v, w, cx));
        w.render_frame(cx);
        assert!(w.try_find("cache-review-open").is_none());
        w.click(("actions", MID as u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::SelectMessage {
            message_id: MID,
            ..
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(grants(false), w, cx));
        w.render_frame(cx);
        w.click("cache-review-open", cx);
        w.render_frame(cx);
        assert!(w.try_find("cache-review-confirm").is_none());
    });
    let Ok(Command::CacheRemoval(C::Review(first))) = rx.try_recv() else {
        panic!("review before any mutation")
    };
    visual.update(|w, cx| {
        w.click("cache-review-back", cx);
        w.render_frame(cx);
        w.click("cache-review-open", cx);
    });
    let Ok(Command::CacheRemoval(C::Review(second))) = rx.try_recv() else {
        panic!("new review")
    };
    assert!(!first.same(&second));
    visual.update(|w,cx|{
        app.update(cx,|v,cx|v.receive(Event::CacheRemoval(E{review:first.clone(),status:Status::Ready}),w,cx));
        w.render_frame(cx);assert!(w.try_find("cache-review-confirm").is_none());
        app.update(cx,|v,cx|v.receive(Event::CacheRemoval(E{review:second.clone(),status:Status::Ready}),w,cx));w.render_frame(cx);
        assert_eq!(PaintedTree::capture(w,cx).label_values("Remove the 7 B cached copy? Your messages and saved files stay. Other messages using this file may need to download it again."),1);
        w.click("cache-review-confirm",cx);w.render_frame(cx);assert!(w.try_find("cache-review-confirm").is_none());
    });
    let Ok(Command::CacheRemoval(C::Confirm(claim))) = rx.try_recv() else {
        panic!("the explicit confirmation")
    };
    assert!(claim.same(&second));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::CacheRemoval(E {
                    review: second,
                    status: Status::Unknown,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            PaintedTree::capture(w, cx)
                .label_values("Removal could not be verified. No second removal was sent."),
            1
        );
        assert!(w.try_find("cache-review-confirm").is_none());
        assert_eq!(app.read(cx).conversation.draft(11), "Keep this draft");
    });
    visual.simulate_keystrokes("escape");
    assert!(rx.try_recv().is_err());
    assert!(f.0.join("fixture").is_file());
}
