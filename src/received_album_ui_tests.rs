//! Native shape fixtures and original local JPEGs only. No Telegram account.
use super::album_ui_tests::Photos;
use super::*;
use gpui_kit::{px, size};
use serde_json::{Value, json};
use telegram_core::{
    media::{LocalMedia, MediaAttachment},
    received_album::AlbumMembership,
};
pub(super) const IDS: [i64; 3] = [3 << 20, 7 << 20, 9 << 20];
pub(super) struct AlbumFixture {
    photos: Photos,
}
impl AlbumFixture {
    pub(super) fn new() -> Self {
        Self {
            photos: Photos::new(),
        }
    }
    fn native(&self, index: usize, downloaded: bool, save: bool, spoiler: bool) -> Value {
        let size = std::fs::metadata(&self.photos.paths[index]).unwrap().len();
        let photo = json!({"@type":"photo","sizes":[{"@type":"photoSize","type":"x","width":96+index as u32*20,"height":72+index as u32*6,
              "photo":{"@type":"file","id":61+index as i32,"size":size,"expected_size":size,
                 "local":{"@type":"localFile","can_be_downloaded":!downloaded,"is_downloading_completed":downloaded},
                 "remote":{"@type":"remoteFile","id":"synthetic"}}}]});
        let content = json!({"@type":"messagePhoto","video":null,"is_secret":false,"has_spoiler":spoiler,
            "caption":{"@type":"formattedText","text":if index==0{"Three color studies"}else{""},"entities":[]},"photo":photo});
        json!({"@type":"message","id":IDS[index],"chat_id":11,"sender_id":{"@type":"messageSenderUser","user_id":77},
          "media_album_id":"-123456789012345","date":1798688000+index as i64,
          "is_outgoing":false,"is_channel_post":false,"can_be_saved":save,"sending_state":null,"scheduling_state":null,
          "topic_id":null,"restriction_info":null,"suggested_post_info":null,"self_destruct_type":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
          "paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"content":content})
    }
    pub(super) fn row(&self, index: usize, downloaded: bool, save: bool, spoiler: bool) -> Message {
        let raw = self.native(index, downloaded, save, spoiler);
        let mut m = message();
        m.id = IDS[index];
        m.timestamp = 1798688000 + index as i64;
        m.sender = "Reviewer".into();
        m.text = "Photo".into();
        m.outgoing = false;
        m.is_text = false;
        m.formatting = Default::default();
        m.media = MediaAttachment::from_message(&raw);
        m.album = AlbumMembership::from_message(&raw, m.media.as_ref());
        m.local_media = if downloaded && save {
            let p = &self.photos.paths[index];
            LocalMedia::verified_test_download(p.parent().unwrap(), p, 61 + index as i32)
        } else {
            None
        };
        m
    }
}
fn receive_page(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rows: Vec<Message>,
    replace: bool,
    more: bool,
) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: rows,
                    replace,
                    has_more: more,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
}
#[gpui_kit::test]
fn received_album_loaded_page_updates_exact_rows_and_explicit_per_photo_download_view_actions(
    cx: &mut TestAppContext,
) {
    let f = AlbumFixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(1000.), px(720.)));
    let second = f.row(1, true, true, false);
    let third = f.row(2, false, true, false);
    receive_page(
        &app,
        &mut visual,
        vec![third.clone(), second.clone()],
        true,
        true,
    );
    visual.update(|w, cx| {
        assert_eq!(
            w.find(("received-album", IDS[1] as u64)).value().unwrap(),
            "Photo album · 2 loaded photos"
        );
        assert_eq!(app.read(cx).history.read(cx).item_count(), 2);
        assert!(w.find(("view-photo", IDS[1] as u64)).visible());
        assert!(w.find(("media-action", IDS[2] as u64)).visible());
        assert!(!app.read(cx).photo_viewer.ready());
    });
    assert!(
        rx.try_recv().is_err(),
        "history painting never downloads or opens a group"
    );
    receive_page(
        &app,
        &mut visual,
        vec![f.row(0, false, true, false)],
        false,
        false,
    );
    visual.update(|w, cx| {
        assert_eq!(
            w.find(("received-album", IDS[0] as u64)).value().unwrap(),
            "Photo album · 3 loaded photos"
        );
        assert!(w.try_find(("received-album", IDS[1] as u64)).is_none());
        let v = app.read(cx);
        assert_eq!(v.history.read(cx).item_count(), 3);
        assert_eq!(
            v.conversation
                .messages
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>(),
            IDS
        );
        for id in IDS {
            assert!(w.find(("actions", id as u64)).visible());
        }
        // Actual per-item Download remains tied to the third native ID/file,
        // never the leader or a group-wide synthesized download.
        w.click(("media-action", IDS[2] as u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::DownloadMedia{chat_id:11,message_id,file_id:63,generation:1})if message_id==IDS[2])
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("view-photo", IDS[1] as u64), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).photo_viewer.ready());
        assert!(w.find("downloaded-photo").visible());
    });
    assert!(
        rx.try_recv().is_err(),
        "explicit local view never opens message content or generates reads"
    );
    // An actual protected source update invalidates this exact local viewer
    // and makes the previously grouped album independent, not a stale grid.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Message(f.row(1, false, false, false)), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).photo_viewer.ready());
        assert!(w.try_find(("received-album", IDS[0] as u64)).is_none());
        assert!(w.try_find(("view-photo", IDS[1] as u64)).is_none());
        assert_eq!(app.read(cx).history.read(cx).item_count(), 3);
        w.click(("actions", IDS[0] as u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::SelectMessage{chat_id:11,message_id})if message_id==IDS[0])
    );
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn received_album_cannot_merge_spoiler_or_unavailable_member_and_each_photo_keeps_its_own_actions(
    cx: &mut TestAppContext,
) {
    let f = AlbumFixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(460.), px(700.)));
    receive_page(
        &app,
        &mut visual,
        vec![
            f.row(0, false, true, false),
            f.row(1, true, true, true),
            f.row(2, false, true, false),
        ],
        true,
        false,
    );
    visual.update(|w, cx| {
        assert!(w.try_find(("received-album", IDS[0] as u64)).is_none());
        assert!(w.try_find(("received-album", IDS[1] as u64)).is_none());
        assert!(w.try_find(("received-album", IDS[2] as u64)).is_none());
        assert!(w.find(("view-photo", IDS[1] as u64)).visible());
        assert!(!app.read(cx).photo_viewer.ready());
        assert_eq!(app.read(cx).history.read(cx).item_count(), 3);
        // Withdraw the spoiler's underlying source without opening any photo.
        app.update(cx, |v, cx| {
            v.receive(Event::Message(f.row(1, false, false, true)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("view-photo", IDS[1] as u64)).is_none());
        assert!(w.try_find(("received-album", IDS[0] as u64)).is_none());
        assert!(w.find(("media-action", IDS[2] as u64)).visible());
    });
    assert!(
        rx.try_recv().is_err(),
        "preview/group rendering has no native side effects"
    );
}

#[gpui_kit::test]
fn actual_visible_nontext_album_cannot_earn_an_ordinary_painted_text_receipt(
    cx: &mut TestAppContext,
) {
    use gpui_kit::Modifiers;
    use std::time::Duration;
    use telegram_core::read_receipts::{Event as RE, Scope};
    let f = AlbumFixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(1000.), px(720.)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.forum_available = Some(false);
            c.unread_count = 3;
            v.receive(Event::OpenChatDetails(c), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![
                        f.row(0, false, true, false),
                        f.row(1, true, true, false),
                        f.row(2, false, true, false),
                    ],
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
        });
        w.activate_window();
        w.render_frame(cx);
    });
    cx.run_until_parked();
    // Focus and layout settle first; only then move the actual pointer to
    // the current painted transcript, not a geometry from the old frame.
    let pointer = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.composer.update(cx, |s, cx| s.focus(w, cx));
            v.history.update(cx, |s, cx| s.scroll_to_item(0, cx));
            v.receive(
                Event::ReadReceipts(RE::Context {
                    scope: Some(Scope {
                        epoch: 1,
                        chat_id: 11,
                        after_message_id: 0,
                        clears_marker: false,
                    }),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(("received-album", IDS[0] as u64)).visible());
        w.find("transcript").bounds().center()
    });
    visual.simulate_mouse_move(pointer, None, Modifiers::default());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).read_receipts.active());
        assert!(
            app.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        let clip = w.find("transcript").bounds();
        assert!(
            clip.contains(&w.mouse_position()),
            "pointer {:?}, actual clip {:?}",
            w.mouse_position(),
            clip
        );
    });
    for _ in 0..30 {
        cx.executor().advance_clock(Duration::from_millis(50));
        visual.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.render_frame(cx)
        });
        cx.run_until_parked();
    }
    assert!(
        rx.try_recv().is_err(),
        "actual foreground album photos do not become text/mention/content read proofs"
    );
}

#[gpui_kit::test]
fn incoming_album_update_behind_sticker_picker_keeps_explicit_media_actions_scoped(
    cx: &mut TestAppContext,
) {
    use super::sticker_picker_ui_tests::{packs, sticker_chat};
    use crate::attachments::MediaTarget;
    use telegram_core::sticker_picker::Command as StickerCommand;

    let f = AlbumFixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_resize(size(px(1000.), px(720.)));
    visual.update(|w, cx| {
        w.activate_window();
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(sticker_chat(11, Some(true))), w, cx)
        });
        w.render_frame(cx);
    });
    receive_page(
        &app,
        &mut visual,
        vec![f.row(1, true, true, false), f.row(2, false, true, false)],
        true,
        true,
    );
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        w.click("choose-stickers", cx);
        w.render_frame(cx);
        assert!(w.find("sticker-picker-loading").visible());
    });
    let Ok(Command::StickerPicker(StickerCommand::Open {
        chat_id: 11,
        generation,
        permit,
    })) = rx.try_recv()
    else {
        panic!("explicit installed pack catalog request");
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(packs(generation, 0), w, cx));
        w.render_frame(cx);
        assert!(w.find(("sticker-pack", 101u64)).visible());
    });

    // An actual older page completes another loaded photo in the displayed
    // group. It may update its virtual rows, not open native content, fetch
    // media or restart the exact active sticker query.
    receive_page(
        &app,
        &mut visual,
        vec![f.row(0, false, true, false)],
        false,
        false,
    );
    visual.update(|w, cx| {
        assert!(w.find(("sticker-pack", 101u64)).visible());
        assert!(permit.is_allowed());
        assert_eq!(app.read(cx).history.read(cx).item_count(), 3);
        assert!(
            w.try_find(("media-action", IDS[2] as u64))
                .is_none_or(|el| !el.visible() || el.disabled() == Some(true))
        );
        // A late callback for the original photo row cannot replace the
        // visible sticker dialog, even with a valid local JPEG proof.
        app.update(cx, |v, cx| {
            v.view_photo(
                MediaTarget {
                    chat: 11,
                    message: IDS[1],
                    file: 62,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(!app.read(cx).photo_viewer.viewing());
        assert!(w.find(("sticker-pack", 101u64)).visible());
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("sticker-close", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::StickerPicker(StickerCommand::Close{chat_id:11,generation:g,..})) if g==generation)
    );
    assert!(!permit.is_allowed());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("received-album", IDS[0] as u64)).value().unwrap(),
            "Photo album · 3 loaded photos"
        );
        w.click(("view-photo", IDS[1] as u64), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).photo_viewer.ready());
    });
    assert!(
        rx.try_recv().is_err(),
        "only the explicit picker request and close touched the actor"
    );
}
