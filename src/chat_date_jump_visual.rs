use super::{Desktop, chat};
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use std::{
    future::Future as _,
    path::PathBuf,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use telegram_core::{AuthStage, Command, Event};

#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_chat_date_jump_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, large) in [
        ("chat-date-jump-desktop-light-100", 1000, 720, false, false),
        ("chat-date-jump-compact-dark-125", 460, 620, true, true),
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
            if large {
                crate::theme::InterfaceScale::Large.apply(cx);
            }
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
            panic!("Native window unavailable")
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
            })
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("find-messages", cx);
            w.render_frame(cx);
            w.click("jump-to-date", cx);
            w.render_frame(cx);
            assert_eq!(w.rem_size(), px(if large { 20. } else { 16. }));
            assert!(w.find("chat-date-calendar").visible());
            assert_eq!(w.find("date-jump-go").disabled(), Some(true));
        })
        .unwrap();
        app.run_until_parked();
        let initial = app
            .capture_screenshot(handle)
            .expect("Native empty calendar");
        assert_eq!(initial.dimensions(), (width, height));
        initial
            .save(out.join(format!("{name}-initial.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| {
            let calendar = view
                .read(cx)
                .date_jump_calendar_fixture()
                .expect("retained native calendar");
            calendar.update(cx, |s, cx| {
                s.set_date(
                    "2024-02-28".parse::<calendar_jiff::civil::Date>().unwrap(),
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            let selected = w.find_by_label("2024-02-29");
            assert!(selected.visible());
            let grid = w.find("chat-date-calendar").bounds();
            let saturday = w.find_by_label("2024-03-02");
            assert!(saturday.visible());
            let cell = saturday.bounds();
            assert!(cell.origin.x + cell.size.width <= grid.origin.x + grid.size.width);
            w.click(selected.path().last().unwrap().clone(), cx);
            w.render_frame(cx);
            assert_eq!(w.find("date-jump-selected").value(), Some("2024-02-29"));
            let go = w.find("date-jump-go");
            assert!(go.visible());
            assert_ne!(go.disabled(), Some(true));
        })
        .unwrap();
        app.run_until_parked();
        assert!(
            rx.try_recv().is_err(),
            "calendar selection does not query Telegram"
        );
        let frame = app
            .capture_screenshot(handle)
            .expect("Native selected calendar");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
}
