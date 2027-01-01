//! Actual native offscreen GPUI rendering of synthetic public-peer search.
use super::{Desktop, chat, peer_ads_ui_tests as fixture};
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
use telegram_core::{AuthStage, Command, Event, sponsored_peers::Command as C};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_sponsored_peers_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("public-peer-search-light-fixture", 1000, 720, false),
        ("public-peer-review-dark-fixture", 460, 620, true),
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
        let opened = app.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(width as f32), px(height as f32)),
                    })),
                    focus: true,
                    show: true,
                    ..Default::default()
                },
                cx,
                |w, cx| cx.new(|cx| Desktop::new(w, cx)),
            )
        });
        app.run_until_parked();
        let mut opened = std::pin::pin!(opened);
        let Poll::Ready(Ok((handle, view))) = opened
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("Native search window not ready")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.begin_search(crate::discovery::SearchScope::Chats, w, cx);
            });
            w.activate_window();
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            assert!(w.is_window_active() && w.visibility().is_visible());
            view.read(cx)
                .search_input
                .clone()
                .update(cx, |s, cx| s.set_value(fixture::QUERY, w, cx));
            w.render_frame(cx);
            w.click("submit-search", cx);
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(fixture::ordinary(1), w, cx);
                ui.receive(fixture::result(fixture::peer()), w, cx);
            });
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(fixture::ROW).visible());
        })
        .unwrap();
        app.run_until_parked();
        if dark {
            app.update_window(handle, |_, w, cx| {
                w.click(fixture::ROW, cx);
                w.render_frame(cx);
            })
            .unwrap();
            app.run_until_parked();
            app.update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.find("confirm-sponsored-peer").visible());
                assert!(w.find("sponsored-peer-review-details").visible());
            })
            .unwrap();
        }
        app.run_until_parked();
        let requests: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(requests.iter().any(|c|matches!(c,Command::SearchPublicPeers{generation:1,query,..}if query==fixture::QUERY)));
        assert!(requests.iter().any(|c|matches!(c,Command::SponsoredPeers(C::View{target,..})if *target==fixture::peer().target)));
        assert!(!requests.iter().any(|c| matches!(
            c,
            Command::SponsoredPeers(C::Open { .. }) | Command::OpenChat(77)
        )));
        let frame = app
            .capture_screenshot(handle)
            .expect("Actual sponsored public-peer screenshot");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
