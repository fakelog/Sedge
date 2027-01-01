//! Actual native picker and GPUI profile review; only synthetic local images.
use super::*;
use gpui_kit::{px, size};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use telegram_core::self_profile::{PhotoIdentity, PhotoSnapshot};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "sedge-static-photo-ui-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn jpeg(&self, w: u32, h: u32) -> PathBuf {
        let p = self.0.join(format!("synthetic-{w}-{h}.jpg"));
        image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 80])
        })
        .save(&p)
        .unwrap();
        p
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn photo_value(id: i64) -> Value {
    Value::Photo(PhotoSnapshot {
        main: Some(PhotoIdentity {
            id,
            animated: false,
        }),
        public: None,
        sticker: false,
    })
}
fn begin(
    app: &Entity<super::super::Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) {
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("edit-own-photo").visible());
        w.click("edit-own-photo", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 1,
                field: Field::Photo
            }
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(ready(1, photo_value(80), None), w, cx)
        });
        w.render_frame(cx);
    });
}
#[gpui_kit::test]
fn native_photo_picker_is_review_only_and_explicit_set_uses_prepared_image(
    cx: &mut TestAppContext,
) {
    let temp = Temp::new();
    let path = temp.jpeg(256, 256);
    let (app, mut visual, rx) = start(cx);
    begin(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        assert_eq!(w.find("confirm-own-photo").disabled(), Some(true));
        w.click("choose-own-photo", cx);
        w.render_frame(cx);
    });
    assert!(cx.did_prompt_for_paths());
    assert!(rx.try_recv().is_err());
    cx.simulate_path_prompt_response(|o| {
        assert!(o.files && !o.directories && !o.multiple);
        Some(vec![path])
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("own-photo-preview").visible());
        assert_ne!(w.find("confirm-own-photo").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "file selection and focus do not submit"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("confirm-own-photo", cx);
        w.render_frame(cx);
        assert!(w.find("own-photo-preview").visible());
        assert!(w.try_find("confirm-own-photo").is_none());
    });
    let Ok(Command::Settings(S::SelfProfile {
        generation: 1,
        action:
            C::ConfirmPhoto {
                serial: 1,
                base,
                photo,
            },
    })) = rx.try_recv()
    else {
        panic!("explicit photo confirmation")
    };
    assert_eq!(base.value, photo_value(80));
    assert_eq!(base.owner, 55);
    assert_eq!(photo.dimension(), 256);
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(settled(1, Outcome::Verified(photo_value(81))), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
        assert!(w.find("edit-own-photo").visible());
        assert_eq!(app.read(cx).conversation.draft(11), "Retained chat draft");
    });
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn invalid_replacement_and_cancelled_photo_picker_never_reuse_old_selection(
    cx: &mut TestAppContext,
) {
    let temp = Temp::new();
    let valid = temp.jpeg(160, 160);
    let bad = temp.jpeg(240, 160);
    let (app, mut visual, rx) = start(cx);
    begin(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        w.click("choose-own-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| Some(vec![valid]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("own-photo-preview").visible());
        w.click("choose-own-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| Some(vec![bad]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("own-photo-error").visible());
        assert!(w.try_find("own-photo-preview").is_none());
        assert_eq!(w.find("confirm-own-photo").disabled(), Some(true));
        w.click("choose-own-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("own-photo-preview").is_none());
        assert_eq!(w.find("confirm-own-photo").disabled(), Some(true));
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Cancel { serial: 1 }
        }))
    ));
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn compact_large_profile_photo_review_controls_are_reachable(cx: &mut TestAppContext) {
    let temp = Temp::new();
    let path = temp.jpeg(160, 160);
    let (app, mut visual, rx) = start(cx);
    visual.update(|w, cx| {
        w.activate_window();
        crate::theme::InterfaceScale::Large.apply(cx);
    });
    cx.run_until_parked();
    visual.simulate_resize(size(px(460.), px(620.)));
    visual.simulate_accessibility_activation();
    // The account page may scroll, but its contextual photo action is above the profile details.
    begin(&app, &mut visual, &rx);
    visual.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let choose = w.find("choose-own-photo").bounds();
        assert!(choose.bottom() <= area.bottom());
        w.click("choose-own-photo", cx);
    });
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let preview = w.find("own-photo-preview").bounds();
        assert!(preview.origin.y >= area.origin.y && preview.bottom() <= area.bottom());
        let confirm = w.find("confirm-own-photo").bounds();
        assert!(
            confirm.bottom() <= area.bottom(),
            "primary action must not be clipped on a 460x620 large-scale review"
        );
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        let area = w.find("settings-scroll").bounds();
        let confirm = w.find("confirm-own-photo").bounds();
        let cancel = w.find("close-profile-editor").bounds();
        assert!(
            confirm.bottom() <= area.bottom()
                && confirm.origin.y >= area.origin.y
                && cancel.bottom() <= area.bottom()
        );
        assert!(confirm.right() <= area.right());
    });
    assert!(rx.try_recv().is_err());
}
