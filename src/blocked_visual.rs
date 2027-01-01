//! Native offscreen main block-list fixtures, no live accounts.
use super::{
    Desktop,
    blocked_ui_tests::{blocked_fixture, page},
    chat,
};
use crate::settings_workspace::Tab;
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, size,
    test::TestWindowExt as _,
};
use std::{
    future::Future as _,
    path::PathBuf,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use telegram_core::{AuthStage, Event};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_blocked_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, review) in [
        ("blocked-desktop-light-fixture", 1000, 720, false, false),
        ("blocked-compact-dark-fixture", 460, 620, true, false),
        (
            "blocked-review-compact-light-fixture",
            460,
            620,
            false,
            true,
        ),
    ] {
        let mut app = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(crate::attachments::SedgeAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        app.update(gpui_kit::init);
        app.update(crate::theme::init);
        app.update(crate::navigation::init);
        app.update(crate::reactions::init);
        app.update(|cx| cx.set_reduce_motion(true));
        app.update(|cx| {
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                None,
                cx,
            )
        });
        let open = app.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(width as f32), px(height as f32)),
                    })),
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                |w, cx| cx.new(|cx| Desktop::new(w, cx)),
            )
        });
        app.run_until_parked();
        let mut open = std::pin::pin!(open);
        let Poll::Ready(Ok((handle, view))) =
            open.as_mut().poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("Window unavailable")
        };
        app.simulate_window_scale_factor_change(handle, 1.0);
        let (tx, _rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.account
                    .api_id
                    .update(cx, |input, cx| input.set_value("", w, cx));
                ui.account
                    .api_hash
                    .update(cx, |input, cx| input.set_value("", w, cx));
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
                ui.open_chat(11, w, cx);
                ui.show_settings(w, cx);
                ui.change_settings_tab(Tab::Blocked, cx);
                let rows = blocked_fixture();
                let target = rows[0].sender;
                ui.receive(page(1, 7, rows, false), w, cx);
                if review {
                    ui.open_unblock_review(target, w, cx);
                }
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("settings-blocked-tab").visible());
            assert!(
                w.find(("unblock-user", super::blocked_ui_tests::USER as u64))
                    .visible()
            );
            if review {
                assert!(w.find("confirm-unblock").visible());
            }
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("native frame");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
