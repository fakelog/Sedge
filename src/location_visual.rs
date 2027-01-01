//! Compact and desktop review frames using the actual headless GPUI renderer.
use super::{Desktop, chat, location_ui_tests::fixture};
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
use telegram_core::{
    AuthStage, Command, Event,
    location::{Command as C, Event as E, Status},
};
#[test]
#[ignore = "Requires actual offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_static_location_review_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("location-desktop-light", 1000, 720, false),
        ("location-compact-dark", 460, 620, true),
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
        app.update(|cx| {
            cx.set_reduce_motion(true);
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                None,
                cx,
            );
        });
        let open = app.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(width as f32), px(height as f32)),
                    })),
                    show: true,
                    focus: true,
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
            panic!("native offscreen window");
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            w.activate_window();
            view.update(cx, |v, cx| {
                v.commands = Some(tx);
                v.receive(Event::Auth(AuthStage::Ready), w, cx);
                v.receive(Event::Chats(vec![chat(11, true)]), w, cx);
                v.receive(Event::ChatPage { has_more: false }, w, cx);
                v.open_chat(11, w, cx);
                fixture(v, w, cx)
            })
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            assert!(w.is_window_active() && w.visibility().is_visible());
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            w.click("choose-location", cx);
            w.render_frame(cx);
            assert!(
                w.find("location-latitude").visible() && w.find("location-longitude").visible()
            );
            view.update(cx, |v, cx| {
                v.set_location_fixture("12.123456", "-34.5", w, cx)
            });
            w.render_frame(cx);
            assert!(w.find("location-review").visible());
        })
        .unwrap();
        assert!(
            rx.try_recv().is_err(),
            "filled static point does not submit"
        );
        app.run_until_parked();
        let form = app
            .capture_screenshot(handle)
            .expect("actual static point form");
        assert_eq!(form.dimensions(), (width, height));
        form.save(out.join(format!("{name}-form.png"))).unwrap();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("location-review", cx);
        })
        .unwrap();
        let Ok(Command::StaticLocation(C::Review(review))) = rx.try_recv() else {
            panic!("native explicit review")
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.receive(
                    Event::StaticLocation(E {
                        review,
                        status: Status::Ready {
                            recipient: "Fixture recipient".into(),
                        },
                    }),
                    w,
                    cx,
                )
            })
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("location-send").visible());
        })
        .unwrap();
        assert!(rx.try_recv().is_err());
        let frame = app.capture_screenshot(handle).expect("native frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
