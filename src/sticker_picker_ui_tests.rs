//! Actual native GPUI sticker controls with synthetic installed-pack metadata.
//! No TDLib worker, account, download, or message submission to Telegram.
use super::*;
use gpui_kit::{px, size};
use telegram_core::sticker_picker::{
    Cached, Choice, Command as C, Event as E, Outcome as O, Pack, Page, Permit, Review,
};
pub(super) fn sticker_chat(id: i64, allowed: Option<bool>) -> Chat {
    let mut c = chat(id, true);
    c.can_send_sticker = allowed;
    c.forum_available = Some(false);
    c
}
pub(super) fn pack(id: i64) -> Pack {
    Pack {
        id,
        title: if id == 101 {
            "Woodland expressions".into()
        } else {
            "Everyday gestures".into()
        },
        count: 12,
    }
}
pub(super) fn choice(id: i64, ordinal: usize) -> Choice {
    Choice {
        id,
        ordinal,
        emoji: if ordinal == 1 {
            "🦊".into()
        } else {
            "🌿".into()
        },
        width: 160,
        height: 144,
        size: Some(4096),
        sendable: true,
    }
}
pub(super) fn packs(generation: u64, offset: usize) -> Event {
    Event::StickerPicker(E::Packs {
        chat_id: 11,
        generation,
        result: Ok(Page {
            rows: vec![pack(101 + offset as i64)],
            offset,
            total: 2,
            native_count: 2,
            next: (offset == 0).then_some(1),
            previous: (offset == 1).then_some(0),
            limited: false,
        }),
    })
}
pub(super) fn choices(generation: u64, pack_id: i64, offset: usize) -> Event {
    Event::StickerPicker(E::Stickers {
        chat_id: 11,
        generation,
        pack_id,
        result: Ok(Page {
            rows: vec![choice(501 + offset as i64, offset + 1)],
            offset,
            total: 2,
            native_count: 12,
            next: (offset == 0).then_some(1),
            previous: (offset == 1).then_some(0),
            limited: true,
        }),
    })
}
pub(super) fn reviewed(generation: u64, token: u64, cached: Option<Cached>) -> Event {
    Event::StickerPicker(E::Review {
        chat_id: 11,
        generation,
        result: Ok(Review {
            pack: pack(101),
            choice: choice(501, 1),
            token,
            cached,
            explanation: None,
        }),
    })
}
fn outcome(generation: u64, token: u64, outcome: O) -> Event {
    Event::StickerPicker(E::Delivery {
        chat_id: 11,
        generation,
        token,
        outcome,
    })
}
fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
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
    cx.run_until_parked();
    (app, visual, rx)
}
fn open(visual: &mut VisualTestContext, rx: &async_channel::Receiver<Command>) -> (u64, Permit) {
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("attach-document", cx);
        w.render_frame(cx);
        assert!(w.find("choose-stickers").visible());
        w.click("choose-stickers", cx);
        w.render_frame(cx);
        assert!(w.find("sticker-picker-loading").visible());
    });
    let Ok(Command::StickerPicker(C::Open {
        chat_id: 11,
        generation,
        permit,
    })) = rx.try_recv()
    else {
        panic!("exact installed pack query")
    };
    assert!(permit.is_allowed());
    (generation, permit)
}
fn feed(app: &Entity<Desktop>, visual: &mut VisualTestContext, event: Event) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(event, w, cx));
        w.render_frame(cx);
    });
}
fn select_review(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    generation: u64,
) {
    feed(app, visual, packs(generation, 0));
    visual.update(|w, cx| w.click(("sticker-pack", 101u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::OpenPack{chat_id:11,generation:g,pack_id:101}))if g==generation)
    );
    feed(app, visual, choices(generation, 101, 0));
    visual.update(|w, cx| w.click(("sticker-choice", 501u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Review{chat_id:11,generation:g,pack_id:101,sticker_id:501}))if g==generation)
    );
}
#[gpui_kit::test]
fn actual_sticker_catalog_pages_metadata_explicit_review_and_exact_send(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = setup(cx);
    visual.simulate_input("Independent ordinary draft");
    feed(
        &app,
        &mut visual,
        Event::OpenChatDetails(sticker_chat(11, Some(false))),
    );
    let (read_only, read_lease) = open(&mut visual, &rx);
    feed(&app, &mut visual, packs(read_only, 0));
    visual.update(|w, cx| {
        assert!(w.find("sticker-read-only").visible());
        w.click(("sticker-pack", 101u64), cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::OpenPack{generation,pack_id:101,..}))if generation==read_only)
    );
    let mut readonly_choices = choices(read_only, 101, 0);
    if let Event::StickerPicker(E::Stickers {
        result: Ok(page), ..
    }) = &mut readonly_choices
    {
        page.rows[0].sendable = false;
    }
    feed(&app, &mut visual, readonly_choices);
    visual.update(|w, cx| w.click(("sticker-choice", 501u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Review{generation,sticker_id:501,..}))if generation==read_only)
    );
    let mut readonly_review = reviewed(read_only, 76, None);
    if let Event::StickerPicker(E::Review { result: Ok(r), .. }) = &mut readonly_review {
        r.choice.sendable = false;
        r.explanation = Some("Permission to send stickers is not verified.".into());
    }
    feed(&app, &mut visual, readonly_review);
    visual.update(|w, cx| {
        assert_eq!(w.find("sticker-send").disabled(), Some(true));
        w.click("sticker-close", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Close{generation,..}))if generation==read_only)
    );
    assert!(!read_lease.is_allowed());
    feed(
        &app,
        &mut visual,
        Event::OpenChatDetails(sticker_chat(11, Some(true))),
    );
    let (g, permit) = open(&mut visual, &rx);
    feed(&app, &mut visual, packs(g - 1, 0));
    visual.update(|w, _| assert!(w.try_find(("sticker-pack", 101u64)).is_none()));
    feed(&app, &mut visual, packs(g, 0));
    visual.update(|w, cx| w.click("sticker-next", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::PagePacks{chat_id:11,generation,offset:1}))if generation==g)
    );
    feed(&app, &mut visual, packs(g, 0));
    visual.update(|w, _| assert!(w.find("sticker-picker-loading").visible()));
    feed(&app, &mut visual, packs(g, 1));
    visual.update(|w, cx| {
        assert!(w.find(("sticker-pack", 102u64)).visible());
        w.click("sticker-previous", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::PagePacks{generation,offset:0,..}))if generation==g)
    );
    feed(&app, &mut visual, packs(g, 0));
    visual.update(|w, cx| w.click(("sticker-pack", 101u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::OpenPack{generation,pack_id:101,..}))if generation==g)
    );
    feed(&app, &mut visual, choices(g, 102, 0));
    visual.update(|w, _| assert!(w.try_find(("sticker-choice", 501u64)).is_none()));
    feed(&app, &mut visual, choices(g, 101, 0));
    visual.update(|w, cx| w.click("sticker-next", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::PageStickers{generation,pack_id:101,offset:1,..}))if generation==g)
    );
    feed(&app, &mut visual, choices(g, 101, 1));
    visual.update(|w, cx| {
        assert!(w.find(("sticker-choice", 502u64)).visible());
        w.click("sticker-previous", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::PageStickers{generation,pack_id:101,offset:0,..}))if generation==g)
    );
    feed(&app, &mut visual, choices(g, 101, 0));
    visual.update(|w, cx| w.click(("sticker-choice", 501u64), cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Review{generation,pack_id:101,sticker_id:501,..}))if generation==g)
    );
    let mut wrong = reviewed(g, 77, None);
    if let Event::StickerPicker(E::Review { result: Ok(r), .. }) = &mut wrong {
        r.choice.id = 502;
    }
    feed(&app, &mut visual, wrong);
    visual.update(|w, _| assert!(w.try_find("sticker-send").is_none()));
    feed(&app, &mut visual, reviewed(g, 77, None));
    visual.update(|w, cx| {
        assert!(w.find("sticker-review-label").visible());
        assert!(w.try_find("sticker-cached-image").is_none());
        assert!(w.try_find("sticker-cached-preview").is_none());
        assert!(!PaintedTree::capture(w, cx).lacks_text("No verified image in the local cache."));
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Enter from review loading cannot confirm or start a download"
    );
    visual.update(|w, cx| w.click("sticker-send", cx));
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Confirm{chat_id:11,generation,token:77,permit:ref p}))if generation==g&&p.is_allowed())
    );
    assert!(rx.try_recv().is_err());
    feed(&app, &mut visual, outcome(g, 77, O::Pending));
    visual.update(|w, cx| {
        assert!(w.find("sticker-delivery-state").visible());
        assert!(w.try_find("sticker-send").is_none());
        w.click("sticker-close", cx);
        w.render_frame(cx);
        assert!(app.read(cx).attachments.sending(11));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Close{chat_id:11,generation}))if generation==g)
    );
    assert!(!permit.is_allowed());
    feed(
        &app,
        &mut visual,
        outcome(
            g,
            78,
            O::Delivered {
                message_id: 17 << 20,
            },
        ),
    );
    visual.update(|_, cx| assert!(app.read(cx).attachments.sending(11)));
    feed(
        &app,
        &mut visual,
        outcome(g, 77, O::Unverified("Awaiting native state".into())),
    );
    visual.update(|w, cx| {
        assert!(app.read(cx).attachments.sending(11));
        assert!(
            app.read(cx).profile_switch_busy(),
            "unknown sticker owner must survive a profile switch attempt"
        );
        assert!(w.find("sticker-send-status").visible());
        assert!(w.try_find("send-message").is_none());
    });
    feed(
        &app,
        &mut visual,
        outcome(
            g,
            77,
            O::Delivered {
                message_id: 18 << 20,
            },
        ),
    );
    visual.update(|w, cx| {
        assert!(!app.read(cx).attachments.sending(11));
        assert!(w.find("sticker-send-status").visible());
        assert_eq!(
            app.read(cx).conversation.draft(11),
            "Independent ordinary draft"
        );
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn sticker_permission_and_window_scope_revoke_exact_lease_and_ignore_late_review(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = setup(cx);
    let (g, p) = open(&mut visual, &rx);
    select_review(&app, &mut visual, &rx, g);
    feed(
        &app,
        &mut visual,
        Event::OpenChatDetails(sticker_chat(11, Some(false))),
    );
    assert!(!p.is_allowed());
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Close{chat_id:11,generation}))if generation==g)
    );
    feed(&app, &mut visual, reviewed(g, 77, None));
    visual.update(|w, cx| {
        assert!(w.try_find("sticker-send").is_none());
        assert!(!w.has_active_dialog(cx));
    });
    feed(
        &app,
        &mut visual,
        Event::OpenChatDetails(sticker_chat(11, Some(true))),
    );
    let (g2, p2) = open(&mut visual, &rx);
    assert!(g2 > g);
    select_review(&app, &mut visual, &rx, g2);
    feed(&app, &mut visual, reviewed(g2, 78, None));
    let handle = visual.update(|w, _| w.window_handle());
    cx.simulate_window_visibility_change(handle, gpui_kit::WindowVisibility::Hidden);
    cx.run_until_parked();
    assert!(!p2.is_allowed());
    assert!(
        matches!(rx.try_recv(),Ok(Command::StickerPicker(C::Close{chat_id:11,generation}))if generation==g2)
    );
    assert!(rx.try_recv().is_err());
}
#[cfg(unix)]
#[gpui_kit::test]
fn explicit_verified_cached_sticker_preview_decodes_local_webp_without_native_download(
    cx: &mut TestAppContext,
) {
    let fixture = crate::photo_viewer::fixtures::StickerFixture::new();
    let proof = fixture
        .message(1, true, true, "stickerFormatWebp")
        .local_media
        .unwrap();
    let (app, mut visual, rx) = setup(cx);
    let (g, _) = open(&mut visual, &rx);
    select_review(&app, &mut visual, &rx, g);
    feed(
        &app,
        &mut visual,
        reviewed(g, 77, Some(Cached { file_id: 62, proof })),
    );
    visual.update(|w, cx| {
        assert!(w.try_find("sticker-cached-image").is_none());
        assert!(w.find("sticker-cached-preview").visible());
        w.click("sticker-cached-preview", cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("sticker-cached-image").visible());
        PaintedTree::capture(w, cx)
            .named("Image", "Verified cached Sticker 1 · 🦊, 160 by 144 pixels");
    });
    assert!(
        rx.try_recv().is_err(),
        "local preview is not a native download, send or content-open"
    );
}
