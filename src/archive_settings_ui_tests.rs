//! Actual native controls with synthetic signed-schema settings events only.
use super::*;
use gpui_kit::{ScrollDelta, point};
use telegram_core::privacy::{ArchiveMode as M, ArchiveSettings as A, ArchiveSnapshot};
pub(super) fn flags(unknown: bool, all: bool, folders: bool) -> A {
    A {
        archive_and_mute_unknown: unknown,
        keep_unmuted: all,
        keep_folder_chats: folders,
    }
}
pub(super) fn archive(g: u64, revision: u64, settings: A, can_change: bool) -> Event {
    Event::Settings(SE::Privacy {
        generation: g,
        event: E::ArchiveSnapshot {
            result: Ok(ArchiveSnapshot {
                revision,
                settings,
                can_change,
            }),
        },
    })
}
fn settled(g: u64, revision: u64, requested: M, outcome: Outcome) -> Event {
    Event::Settings(SE::Privacy {
        generation: g,
        event: E::ArchiveChanged {
            revision,
            requested,
            outcome,
        },
    })
}
fn expose(v: &mut VisualTestContext, cx: &mut TestAppContext) {
    v.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let b = w.find("archive-settings-action").bounds();
        if b.bottom() > area.bottom() {
            w.scroll(
                "settings-scroll",
                ScrollDelta::Pixels(point(px(0.), px(-1600.))),
                cx,
            );
            w.render_frame(cx);
        }
    });
    cx.run_until_parked();
    v.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let b = w.find("archive-settings-action").bounds();
        assert!(b.bottom() <= area.bottom() && b.origin.y >= area.origin.y);
    });
}
fn load(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    g: u64,
    settings: A,
) {
    v.update(|w, cx| {
        assert_eq!(w.find("archive-settings-value").value(), Some("Not loaded"));
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
        assert!(w.find("archive-settings-action").disabled() == Some(true));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::ReadArchive}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(archive(g, 1, settings, true), w, cx)
        });
        w.render_frame(cx);
    });
}
#[gpui_kit::test]
fn archive_ui_explicit_load_review_one_native_request_and_exact_settlement(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx, g) = setup(cx);
    expose(&mut v, cx);
    assert!(
        rx.try_recv().is_err(),
        "opening privacy alone does not load archive preferences"
    );
    let base = flags(true, false, true);
    load(&app, &mut v, &rx, g, base);
    v.update(|w, cx| {
        assert_eq!(
            w.find("archive-settings-value").value(),
            Some("Keep folder chats archived")
        );
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
        assert_eq!(w.find("archive-keep-folders").checked(), Some(true));
        assert!(w.find("archive-preserve-unknown").visible());
        assert_eq!(w.find("confirm-archive-settings").disabled(), Some(true));
        w.click("archive-keep-all", cx);
        w.render_frame(cx);
        assert_eq!(w.find("archive-keep-all").checked(), Some(true));
        assert_ne!(w.find("confirm-archive-settings").disabled(), Some(true));
    });
    assert!(
        rx.try_recv().is_err(),
        "Radio selection is not a native archive action"
    );
    v.update(|w, cx| {
        w.click("confirm-archive-settings", cx);
        w.render_frame(cx);
        assert!(w.find("archive-settings-pending").visible());
        assert_eq!(w.find("archive-settings-action").disabled(), Some(true));
        assert_eq!(w.find("change-read-date-privacy").disabled(), Some(true));
        assert_eq!(
            w.find("archive-settings-value").value(),
            Some("Keep folder chats archived")
        );
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::ApplyArchive{revision:1,previous,requested:M::KeepAll}}))if generation==g&&previous==base)
    );
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(settled(g + 1, 1, M::KeepAll, Outcome::Verified), w, cx);
            ui.receive(settled(g, 1, M::ReturnUnmuted, Outcome::Verified), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("archive-settings-pending").visible());
        app.update(cx, |ui, cx| {
            ui.receive(archive(g, 2, flags(true, true, true), true), w, cx);
            ui.receive(settled(g, 1, M::KeepAll, Outcome::Verified), w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find("archive-settings-pending").is_none());
        assert!(w.find("archive-settings-result").visible());
        assert_eq!(
            w.find("archive-settings-value").value(),
            Some("Keep all chats archived")
        );
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(app.read(cx).composer.read(cx).value().as_ref(), DRAFT);
    });
    assert!(matches!(rx.try_recv(),Ok(Command::Settings(SC::Dismiss{generation}))if generation==g));
    assert!(
        rx.try_recv().is_err(),
        "preference review did not move chats or change receipts"
    );
}
#[gpui_kit::test]
fn archive_ui_cancel_stale_review_and_uncertain_result_require_explicit_refresh(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx, g) = setup(cx);
    expose(&mut v, cx);
    load(&app, &mut v, &rx, g, flags(false, true, false));
    v.update(|w, cx| {
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
        assert_eq!(w.find("archive-keep-all").checked(), Some(true));
        w.click("archive-return-unmuted", cx);
        w.render_frame(cx);
        w.click("cancel-archive-settings", cx);
        w.render_frame(cx);
        assert!(w.try_find("confirm-archive-settings").is_none());
    });
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
        w.click("archive-keep-folders", cx);
        app.update(cx, |ui, cx| {
            ui.receive(archive(g, 2, flags(true, true, false), true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("confirm-archive-settings").is_none());
    });
    assert!(rx.try_recv().is_err());
    expose(&mut v, cx);
    v.update(|w, cx| {
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
        w.click("archive-keep-folders", cx);
        w.render_frame(cx);
        w.click("confirm-archive-settings", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::ApplyArchive{revision:2,requested:M::KeepFolderChats,previous}}))if generation==g&&previous==flags(true,true,false))
    );
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(archive(g, 3, flags(true, true, false), false), w, cx);
            ui.receive(
                settled(
                    g,
                    2,
                    M::KeepFolderChats,
                    Outcome::Unverified("Native readback unknown".into()),
                ),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("archive-settings-result").visible());
        assert!(w.try_find("archive-settings-pending").is_none());
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(SC::Privacy{generation,action:C::ReadArchive}))if generation==g)
    );
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(archive(g, 4, flags(true, true, false), false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("archive-settings-readonly").visible());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn compact_large_archive_radio_review_keeps_primary_controls_visible(cx: &mut TestAppContext) {
    let (app, mut v, rx, g) = setup(cx);
    v.update(|w, cx| {
        w.activate_window();
        crate::theme::InterfaceScale::Large.apply(cx);
    });
    cx.run_until_parked();
    v.simulate_resize(size(px(460.), px(620.)));
    v.simulate_accessibility_activation();
    expose(&mut v, cx);
    load(&app, &mut v, &rx, g, flags(true, false, false));
    v.update(|w, cx| {
        w.click("archive-settings-action", cx);
        w.render_frame(cx);
        assert_eq!(w.find("archive-return-unmuted").checked(), Some(true));
        w.click("archive-keep-folders", cx);
        w.render_frame(cx);
        for id in [
            "archive-return-unmuted",
            "archive-keep-folders",
            "archive-keep-all",
            "cancel-archive-settings",
            "confirm-archive-settings",
        ] {
            let b = w.find(id).bounds();
            assert!(
                b.origin.x >= px(0.)
                    && b.right() <= px(460.)
                    && b.origin.y >= px(0.)
                    && b.bottom() <= px(620.),
                "{id}: {b:?}"
            );
        }
        assert_ne!(w.find("confirm-archive-settings").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
}
