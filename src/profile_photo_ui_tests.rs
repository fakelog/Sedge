//! Actual contextual controls and local synthetic image proof, no account.
use super::{Desktop, active, chat};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, test::TestWindowExt as _};
use telegram_core::{
    ChatList, Command, Event,
    profile_photos::{Command as C, Event as E, Permit, ReadyPhoto, Row},
};

pub(super) fn row(ordinal: u32) -> Row {
    Row {
        ordinal,
        width: 300,
        height: 180,
        added_date: 1780000000,
    }
}
pub(super) fn page(generation: u64, rows: Vec<Row>, total: u32, more: bool) -> Event {
    Event::ProfilePhotos(E::Page {
        generation,
        rows,
        total,
        more,
        capped: false,
        unavailable: 0,
    })
}
fn open(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) -> (u64, Permit) {
    visual.update(|w, cx| {
        w.activate_window();
        app.update(cx, |ui, cx| {
            let mut c = chat(11, true);
            c.can_view_profile_photos = true;
            c.title = "Ada Fixture".into();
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
        panic!("chat actions");
    };
    visual.update(|w, cx| {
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
        assert!(w.find("open-profile-photos").visible());
        w.click("open-profile-photos", cx);
    });
    let Ok(Command::ProfilePhotos(C::Browse {
        chat: 11,
        generation,
        permit,
    })) = rx.try_recv()
    else {
        panic!("explicit profile photos");
    };
    assert!(permit.active());
    assert!(rx.try_recv().is_err());
    (generation, permit)
}

#[cfg(unix)]
#[gpui_kit::test]
fn native_profile_photo_page_selection_and_verified_image_are_explicit(cx: &mut TestAppContext) {
    use crate::photo_viewer::fixtures::Fixture;
    let fixture = Fixture::new();
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    let (generation, permit) = open(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(page(generation, vec![row(1)], 2, true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("profile-photo-row", 1u64)).visible());
        assert!(w.find("more-profile-photos").visible());
        assert!(rx.try_recv().is_err());
        w.click("more-profile-photos", cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ProfilePhotos(C::More{generation:g}))if g==generation)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(page(generation, vec![row(1), row(2)], 2, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("more-profile-photos").is_none());
        w.click(("profile-photo-row", 2u64), cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ProfilePhotos(C::View{generation:g,ordinal:2}))if g==generation)
    );
    assert!(rx.try_recv().is_err());
    let result = ReadyPhoto {
        row: row(2),
        file_id: 61,
        proof: fixture.message(1, true, false).local_media.unwrap(),
    };
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ProfilePhotos(E::Photo {
                    generation,
                    ordinal: 2,
                    result: Ok(result.clone()),
                }),
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("profile-photo-image").visible());
        assert!(app.read(cx).profile_photos.active());
        w.click("back-profile-photos", cx);
        w.render_frame(cx);
        assert!(w.try_find("profile-photo-image").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::ProfilePhotos(C::Back{generation:g}))if g==generation)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.click("close-profile-photos", cx);
        w.render_frame(cx);
        assert!(!app.read(cx).profile_photos.active());
    });
    assert!(!permit.active());
    assert!(
        matches!(rx.try_recv(),Ok(Command::ProfilePhotos(C::Dismiss{generation:g}))if g==generation)
    );
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::ProfilePhotos(E::Photo {
                    generation,
                    ordinal: 2,
                    result: Ok(result),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.try_find("profile-photo-image").is_none());
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn empty_history_does_not_claim_no_profile_photo(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    let (generation, _) = open(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(page(generation, vec![], 0, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("profile-photo-empty").visible());
        assert_eq!(
            w.find("profile-photo-empty").value(),
            Some("No profile photo history is available.")
        );
        assert!(w.try_find(("profile-photo-row", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn hidden_profile_gallery_revokes_before_late_page(cx: &mut TestAppContext) {
    use gpui_kit::WindowVisibility;
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    let (generation, permit) = open(&app, &mut visual, &rx);
    let handle = visual.update(|w, _| w.window_handle());
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    assert!(!permit.active());
    assert!(
        matches!(rx.try_recv(),Ok(Command::ProfilePhotos(C::Dismiss{generation:g}))if g==generation)
    );
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(page(generation, vec![row(1)], 1, false), w, cx)
        });
        w.render_frame(cx);
        assert!(!app.read(cx).profile_photos.active());
        assert!(w.try_find(("profile-photo-row", 1u64)).is_none());
    });
    assert!(rx.try_recv().is_err());
}
