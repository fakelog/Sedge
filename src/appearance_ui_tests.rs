//! Production Settings controls, actual GPUI rem geometry and painted
//! accessibility. Only the in-process synthetic command receiver is used.
use super::{PaintedTree, active};
use crate::{desktop::Desktop, theme::InterfaceScale};
use gpui_kit::{
    ScrollDelta, TestAppContext,
    component::{Theme, ThemeMode},
    point, px, size,
    test::TestWindowExt as _,
};
use telegram_core::{Command, settings::SettingsCommand as C};

const DEFAULT: (&str, u64) = ("interface-size", 0);
const LARGE: (&str, u64) = ("interface-size", 1);

#[gpui_kit::test]
fn appearance_selection_changes_real_rem_geometry_and_preserves_conversation(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(840.), px(720.)));
    visual.simulate_accessibility_activation();
    cx.run_until_parked();
    visual.simulate_input("Unsent appearance fixture");
    let display_scale = visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.rem_size(), px(16.));
        assert_eq!(Theme::global(cx).font_size, px(16.));
        assert_eq!(Theme::global(cx).mono_font_size, px(13.));
        assert!(!Desktop::narrow(w));
        assert!(w.find("account-menu").visible());
        assert!(w.find("send-message").visible());
        w.scale_factor()
    });
    visual.update(|w, cx| {
        app.update(cx, |view, cx| view.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-appearance-tab", cx);
        w.render_frame(cx);
    });
    let Ok(Command::Settings(C::Browse { generation })) = rx.try_recv() else {
        panic!("Expected explicit settings browse");
    };
    let default_height = visual.update(|w, cx| {
        assert!(
            w.try_find("refresh-settings").is_none(),
            "Appearance is local"
        );
        assert!(w.try_find("send-message").is_none());
        let actual = PaintedTree::capture(w, cx);
        let standard = actual.named("RadioButton", "Default interface size (100%)");
        let large = actual.named("RadioButton", "Large interface size (125%)");
        assert_eq!(actual.node(standard)["aria"]["selected"], true);
        assert_eq!(actual.node(large)["aria"]["selected"], false);
        let height = w.find(DEFAULT).bounds().size.height;
        assert!(height > px(0.));
        w.click(LARGE, cx);
        height
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(InterfaceScale::current(cx), InterfaceScale::Large);
        assert_eq!(w.rem_size(), px(20.));
        assert_eq!(Theme::global(cx).font_size, px(20.));
        assert_eq!(Theme::global(cx).mono_font_size, px(16.25));
        assert_eq!(
            gpui_kit::base::Theme::global(cx).tokens.typography.md.size,
            px(20.)
        );
        assert_eq!(w.scale_factor(), display_scale);
        assert!(
            Desktop::narrow(w),
            "840px now falls below the 45rem two-pane breakpoint"
        );
        assert!(w.find(DEFAULT).bounds().size.height > default_height);
        let actual = PaintedTree::capture(w, cx);
        let large = actual.named("RadioButton", "Large interface size (125%)");
        let standard = actual.named("RadioButton", "Default interface size (100%)");
        assert_eq!(actual.node(large)["aria"]["selected"], true);
        assert_eq!(actual.node(standard)["aria"]["selected"], false);
        Theme::change(ThemeMode::Dark, Some(w), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(Theme::global(cx).is_dark());
        assert_eq!(
            w.rem_size(),
            px(20.),
            "Palette reload must preserve the chosen size"
        );
        assert_eq!(InterfaceScale::current(cx), InterfaceScale::Large);
        assert_eq!(w.find(LARGE).checked(), Some(true));
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.find("back-chats").visible());
        assert!(w.try_find("account-menu").is_none());
        assert!(w.find("send-message").visible());
        assert_eq!(app.read(cx).conversation.chat_id, Some(11));
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Unsent appearance fixture"
        );
    });
    assert!(
        matches!(rx.try_recv(), Ok(Command::Settings(C::Dismiss { generation: g })) if g == generation)
    );
    assert!(
        rx.try_recv().is_err(),
        "Scale selection never sends a remote/account command"
    );
}

#[gpui_kit::test]
fn large_appearance_is_keyboard_reversible_at_minimum_window(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_resize(size(px(460.), px(620.)));
    visual.simulate_accessibility_activation();
    cx.run_until_parked();
    visual.update(|w, cx| {
        app.update(cx, |view, cx| view.show_settings(w, cx));
        w.render_frame(cx);
        w.click("settings-appearance-tab", cx);
        w.render_frame(cx);
        assert!(w.find(LARGE).visible());
        w.click(LARGE, cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Browse { .. }))
    ));
    cx.run_until_parked();
    visual.simulate_resize(size(px(420.), px(400.)));
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.rem_size(), px(20.));
        assert!(Desktop::narrow(w));
        assert!(w.find("back-settings").visible());
        let viewport = w.find("settings-scroll").bounds();
        // Content may scroll at a small window size; the choice must remain
        // reachable through the actual settings scroll surface.
        if w.find(LARGE).bounds().bottom() > viewport.bottom() {
            w.scroll(
                "settings-scroll",
                ScrollDelta::Pixels(point(px(0.), px(-260.))),
                cx,
            );
            w.render_frame(cx);
        }
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        let viewport = w.find("settings-scroll").bounds();
        assert!(w.find(LARGE).visible());
        let large = w.find(LARGE).bounds();
        assert!(large.top() >= viewport.top() && large.bottom() <= viewport.bottom());
        assert!(large.left() >= viewport.left() && large.right() <= viewport.right());
        assert_eq!(w.find(LARGE).checked(), Some(true));
    });
    let mut found = false;
    for _ in 0..32 {
        if visual.update(|w, cx| {
            w.render_frame(cx);
            w.find(LARGE).focused() == Some(true)
        }) {
            found = true;
            break;
        }
        visual.simulate_keystrokes("tab");
    }
    assert!(
        found,
        "Native tab traversal must reach the currently selected radio"
    );
    visual.update(|w, cx| {
        PaintedTree::capture(w, cx).focused("RadioButton", "Large interface size (125%)");
    });
    visual.simulate_keystrokes("up");
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(InterfaceScale::current(cx), InterfaceScale::Standard);
        assert_eq!(w.rem_size(), px(16.));
        assert_eq!(Theme::global(cx).mono_font_size, px(13.));
        assert_eq!(w.find(DEFAULT).checked(), Some(true));
        let actual = PaintedTree::capture(w, cx);
        actual.focused("RadioButton", "Default interface size (100%)");
        assert!(w.find("back-settings").visible());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert!(w.find("back-chats").visible());
        assert!(w.find("send-message").visible());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(C::Dismiss { .. }))
    ));
    assert!(
        rx.try_recv().is_err(),
        "Neither scaling nor keyboard restoration sends anything"
    );
}
