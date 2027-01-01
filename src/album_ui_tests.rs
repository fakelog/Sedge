use super::*;
use gpui_kit::{px, size};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use telegram_core::album_upload::{Command as A, Event as E, ItemStatus as I, Outcome as O};
pub(super) struct Photos {
    dir: PathBuf,
    pub(super) paths: Vec<PathBuf>,
}
impl Photos {
    pub(super) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sedge-album-ui-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let paths: Vec<_> = ["Morning.jpg", "River.jpg", "Hills.jpg"]
            .iter()
            .map(|name| dir.join(name))
            .collect();
        // Entirely synthetic three-colored geometrical JPEGs. No user media.
        for (i, p) in paths.iter().enumerate() {
            let image = image::RgbImage::from_fn(96 + i as u32 * 20, 72 + i as u32 * 6, |x, y| {
                let base = [[39, 95, 142], [74, 129, 126], [155, 115, 103]][i];
                if x / 24 + y / 18 > 4 {
                    image::Rgb([base[0] / 2, base[1] / 2, base[2] / 2])
                } else {
                    image::Rgb(base)
                }
            });
            image::codecs::jpeg::JpegEncoder::new_with_quality(fs::File::create(p).unwrap(), 90)
                .encode_image(&image)
                .unwrap();
        }
        Self { dir, paths }
    }
}
impl Drop for Photos {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
pub(super) fn album_chat(id: i64, allowed: bool) -> Chat {
    let mut c = chat(id, true);
    c.can_send_photo = Some(true);
    c.can_send_photo_album = Some(allowed);
    c.forum_available = Some(false);
    c.member_kind = Some(telegram_core::members::MemberKind::BasicGroup);
    c
}
fn ready(generation: u64, token: u64) -> Event {
    Event::AlbumUpload(E::Ready {
        chat_id: 11,
        generation,
        result: Ok(token),
    })
}
fn result(generation: u64, token: u64, outcome: O) -> Event {
    Event::AlbumUpload(E::Result {
        chat_id: 11,
        generation,
        token,
        outcome,
    })
}
#[gpui_kit::test]
fn picker_reorder_explicit_permission_send_and_exact_partial_terminal(cx: &mut TestAppContext) {
    let photos = Photos::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Independent ordinary draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(album_chat(11, false)), w, cx)
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.try_find("choose-album").is_none());
        w.click("cancel-attachment-type", cx);
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(album_chat(11, true)), w, cx)
        });
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.find("choose-album").visible());
        w.click("choose-album", cx);
    });
    cx.simulate_path_prompt_response(|o| {
        assert!(o.files && !o.directories && o.multiple);
        Some(photos.paths.clone())
    });
    cx.run_until_parked();
    assert!(rx.try_recv().is_err(), "picker never reviews or sends");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            w.find(("album-item-status", 0u64))
                .value()
                .unwrap()
                .contains("Morning.jpg")
        );
        w.click(("album-down", 0u64), cx);
        w.render_frame(cx);
        assert!(
            w.find(("album-item-status", 0u64))
                .value()
                .unwrap()
                .contains("River.jpg")
        );
        app.update(cx, |v, cx| {
            v.album_caption_fixture(11)
                .unwrap()
                .update(cx, |s, cx| s.set_value("Photos from the review", w, cx))
        });
    });
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err(), "Enter in album caption never sends");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.album_caption_fixture(11)
                .unwrap()
                .update(cx, |s, cx| s.set_value("Photos from the review", w, cx))
        });
        w.render_frame(cx);
        w.click("review-album", cx);
    });
    let Ok(Command::AlbumUpload(A::Review {
        chat_id: 11,
        generation,
        permit,
        album,
    })) = rx.try_recv()
    else {
        panic!("review exact ordered picker proof")
    };
    assert_eq!(album.len(), 3);
    assert!(permit.is_allowed());
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("send-album").disabled(), Some(true));
        app.update(cx, |v, cx| v.receive(ready(generation + 1, 7), w, cx));
        w.render_frame(cx);
        assert_eq!(w.find("send-album").disabled(), Some(true));
        app.update(cx, |v, cx| v.receive(ready(generation, 8), w, cx));
        w.render_frame(cx);
        assert_ne!(w.find("send-album").disabled(), Some(true));
        assert!(
            app.read(cx).member_overview_available(11, cx).is_none(),
            "an active album review cannot be replaced by opening the roster"
        );
        assert!(
            w.try_find(("album-down", 0u64)).is_none(),
            "ordered proof is frozen"
        );
        w.click("send-album", cx);
        w.render_frame(cx);
        assert!(app.read(cx).attachments.sending(11));
        app.update(cx, |v, cx| v.receive(Event::Sent { chat_id: 11 }, w, cx));
        assert!(
            app.read(cx).attachments.sending(11),
            "generic sent cannot own the album"
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::AlbumUpload(A::Confirm{chat_id:11,generation:g,token:8,caption,..}))if g==generation&&caption=="Photos from the review")
    );
    assert!(rx.try_recv().is_err());
    let partial = vec![
        I::Delivered {
            message_id: 1 << 20,
            album_id: Some(500),
        },
        I::Pending,
        I::Failed("Photo rejected".into()),
    ];
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    generation,
                    9,
                    O::Items {
                        items: partial.clone(),
                        settled: false,
                        grouped: false,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            w.find(("album-item-status", 0u64))
                .value()
                .unwrap()
                .contains("Awaiting Telegram")
        );
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    generation,
                    8,
                    O::Items {
                        items: partial.clone(),
                        settled: false,
                        grouped: false,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            w.find(("album-item-status", 0u64))
                .value()
                .unwrap()
                .contains("Delivered")
        );
        assert!(
            w.find(("album-item-status", 1u64))
                .value()
                .unwrap()
                .contains("Pending")
        );
        assert!(
            w.find(("album-item-status", 2u64))
                .value()
                .unwrap()
                .contains("Failed")
        );
        assert!(app.read(cx).attachments.sending(11));
        let mut settled = partial.clone();
        settled[1] = I::Delivered {
            message_id: 2 << 20,
            album_id: Some(500),
        };
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    generation,
                    8,
                    O::Items {
                        items: settled,
                        settled: true,
                        grouped: false,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(
            w.find("album-status")
                .value()
                .unwrap()
                .contains("2 of 3 delivered")
        );
        assert!(!app.read(cx).attachments.sending(11));
        assert_eq!(
            app.read(cx).conversation.messages.len(),
            1,
            "no fabricated native rows"
        );
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Independent ordinary draft"
        );
        w.click("cancel-album", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).attachments.reviewing(11));
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Independent ordinary draft"
        );
    });
    assert!(rx.try_recv().is_err(), "no retry after partial result");
}
#[gpui_kit::test]
fn album_scope_revokes_exact_permit_but_retains_unknown_native_result(cx: &mut TestAppContext) {
    let photos = Photos::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(album_chat(11, true)), w, cx);
            v.review_album_fixture(11, photos.paths.clone(), w, cx)
                .unwrap();
        });
        w.render_frame(cx);
        w.click("review-album", cx);
    });
    let Ok(Command::AlbumUpload(A::Review {
        chat_id: 11,
        generation,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("review")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(generation, 8), w, cx));
        w.render_frame(cx);
        w.click("send-album", cx);
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("send-album").is_none());
        assert!(app.read(cx).attachments.sending(11));
    });
    assert!(!permit.is_allowed());
    assert!(
        matches!(rx.try_recv(),Ok(Command::AlbumUpload(A::Confirm{generation:g,token:8,..}))if g==generation)
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::AlbumUpload(A::Cancel{generation:g,..}))if g==generation)
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    generation,
                    8,
                    O::Items {
                        items: vec![I::Unverified("No exact native response".into()); 3],
                        settled: false,
                        grouped: false,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).attachments.sending(11));
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(
            w.find("album-status")
                .value()
                .unwrap()
                .contains("Do not resend")
        );
        assert_eq!(w.find("send-album").disabled(), Some(true));
        assert_eq!(w.find("cancel-album").disabled(), Some(true));
    });
}

#[gpui_kit::test]
fn actual_global_search_revokes_album_review_and_stale_hidden_callbacks_are_inert(
    cx: &mut TestAppContext,
) {
    use crate::discovery::SearchScope;
    let photos = Photos::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(1000.), px(720.)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(album_chat(11, true)), w, cx);
            v.review_album_fixture(11, photos.paths.clone(), w, cx)
                .unwrap();
        });
        w.render_frame(cx);
        w.click("review-album", cx);
    });
    let Ok(Command::AlbumUpload(A::Review {
        chat_id: 11,
        generation,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("exact review owner")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(generation, 8), w, cx));
        w.render_frame(cx);
        assert_ne!(w.find("send-album").disabled(), Some(true));
        w.click("find-chats", cx);
        w.render_frame(cx);
        assert!(!permit.is_allowed());
        w.click("search-mode-messages", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(SearchScope::GlobalMessages)
        );
        assert!(w.try_find("send-album").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::AlbumUpload(A::Cancel{chat_id:11,generation:g}))if g==generation)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(rx.try_recv().is_err());
    visual.simulate_input("album reference");
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{query,..})if query=="album reference")
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // These are direct calls to actual button handlers, representing
            // stale callbacks from a former visible ordinary composer.
            v.review_album(11, w, cx);
            v.send_album(11, w, cx);
            v.cancel_album(11, w, cx);
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(SearchScope::GlobalMessages)
        );
        assert!(app.read(cx).attachments.reviewing(11));
        assert!(w.try_find("review-album").is_none());
        assert!(w.try_find("send-album").is_none());
    });
    assert!(
        rx.try_recv().is_err(),
        "hidden actions neither send nor disrupt the exact search"
    );
}

#[gpui_kit::test]
fn exact_album_partial_and_terminal_results_do_not_steal_global_search_focus(
    cx: &mut TestAppContext,
) {
    use crate::discovery::SearchScope;
    use gpui_kit::Focusable as _;
    let photos = Photos::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(1000.), px(720.)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::OpenChatDetails(album_chat(11, true)), w, cx);
            v.review_album_fixture(11, photos.paths.clone(), w, cx)
                .unwrap();
        });
        w.render_frame(cx);
        w.click("review-album", cx);
    });
    let Ok(Command::AlbumUpload(A::Review {
        chat_id: 11,
        generation,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("review")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(generation, 8), w, cx));
        w.render_frame(cx);
        w.click("send-album", cx);
        w.render_frame(cx);
        assert!(app.read(cx).attachments.sending(11));
        w.click("find-chats", cx);
        w.render_frame(cx);
        w.click("search-mode-messages", cx);
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .searching(SearchScope::GlobalMessages)
        );
    });
    assert!(!permit.is_allowed());
    assert!(
        matches!(rx.try_recv(),Ok(Command::AlbumUpload(A::Confirm{chat_id:11,generation:g,token:8,..}))if g==generation)
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::AlbumUpload(A::Cancel{chat_id:11,generation:g}))if g==generation)
    );
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    visual.simulate_input("query remains");
    visual.simulate_keystrokes("enter");
    assert!(
        matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{query,..})if query=="query remains")
    );
    let partial = vec![
        I::Delivered {
            message_id: 1 << 20,
            album_id: Some(7),
        },
        I::Pending,
        I::Failed("Fixture error".into()),
    ];
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    generation,
                    8,
                    O::Items {
                        items: partial.clone(),
                        settled: false,
                        grouped: false,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(app.read(cx).attachments.sending(11));
        assert!(
            app.read(cx)
                .discovery
                .searching(SearchScope::GlobalMessages)
        );
        let mut settled = partial.clone();
        settled[1] = I::Delivered {
            message_id: 2 << 20,
            album_id: Some(7),
        };
        app.update(cx, |v, cx| {
            v.receive(
                result(
                    generation,
                    8,
                    O::Items {
                        items: settled,
                        settled: true,
                        grouped: false,
                    },
                ),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        let view = app.read(cx);
        assert!(!view.attachments.sending(11) && view.attachments.reviewing(11));
        assert!(view.discovery.searching(SearchScope::GlobalMessages));
        assert!(view.search_input.read(cx).focus_handle(cx).is_focused(w));
        assert!(
            w.try_find("album-status").is_none(),
            "no hidden status card or focus steal"
        );
    });
    assert!(rx.try_recv().is_err());
}
