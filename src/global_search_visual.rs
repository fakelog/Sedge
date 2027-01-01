//! Actual offscreen desktop and compact global-message search, no account.
use super::{Desktop, chat, global_search_ui_tests::page, message};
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
use telegram_core::{AuthStage, Command, Event, GlobalSearchDestination as D, GlobalSearchHit};
fn row(
    chat_id: i64,
    message_id: i64,
    title: &str,
    preview: &str,
    destination: D,
) -> GlobalSearchHit {
    GlobalSearchHit {
        chat_id,
        message_id,
        chat_title: title.into(),
        sender: "Reviewer".into(),
        timestamp: 1800000000,
        outgoing: false,
        preview: preview.into(),
        destination,
    }
}
#[test]
#[ignore = "Requires actual native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_global_search_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark) in [
        ("global-messages-desktop-light-fixture", 1000, 720, false),
        ("global-messages-compact-dark-fixture", 460, 620, true),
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
            panic!("Native window did not open")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Design review".into();
                ui.receive(Event::Chats(vec![c, chat(22, false)]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.text = "Let's review the updated layout tomorrow.".into();
                m.timestamp = 1_799_996_400;
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![m],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                );
                ui.begin_search(crate::discovery::SearchScope::Chats, w, cx);
            });
            w.render_frame(cx);
            w.click("search-mode-messages", cx);
            w.render_frame(cx);
            view.read(cx)
                .search_input
                .clone()
                .update(cx, |s, cx| s.set_value("review", w, cx));
            w.render_frame(cx);
            w.click("submit-search", cx);
            w.render_frame(cx);
            view.update(cx, |ui, cx| {
                let mut event = page(
                    1,
                    "review",
                    vec![
                        row(
                            11,
                            7,
                            "Design review",
                            "[Spoiler] visible context",
                            D::Message,
                        ),
                        row(
                            22,
                            7,
                            "Project planning",
                            "Review notes for the group",
                            D::Chat,
                        ),
                        row(
                            11,
                            9,
                            "Design review",
                            "The updated layouts are ready.",
                            D::Message,
                        ),
                    ],
                    "opaque-next",
                    false,
                );
                if let Event::GlobalMessageSearch { chats, .. } = &mut event {
                    for chat in chats {
                        chat.title = if chat.id == 11 {
                            "Design review".into()
                        } else {
                            "Project planning".into()
                        };
                    }
                }
                ui.receive(event, w, cx);
            });
            w.render_frame(cx);
            assert!(w.find("search-mode-messages").visible());
            assert!(w.find("global-result-11-7").visible());
            assert!(w.find("global-result-22-7").visible());
            assert!(w.find("more-results").visible());
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
        assert!(
            matches!(rx.try_recv(),Ok(Command::SearchGlobalMessages{generation:1,query,offset,dates})if dates==Default::default()&&query=="review"&&offset.is_empty())
        );
        assert!(
            rx.try_recv().is_err(),
            "visual fixture never auto-opens a search result or sends a message"
        );
        let frame = app
            .capture_screenshot(handle)
            .expect("Actual global search frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame.save(out.join(format!("{name}.png"))).unwrap();
        // Keep the already loaded rows but temporarily block selection while
        // the user edits a local, unapplied calendar filter.
        app.update_window(handle, |_, w, cx| {
            w.click("global-date-edit", cx);
            w.render_frame(cx);
            assert!(w.find("global-date-from").visible());
            assert!(w.find("global-date-to").visible());
            assert!(w.find("global-date-apply").visible());
        })
        .unwrap();
        app.run_until_parked();
        let dates = app
            .capture_screenshot(handle)
            .expect("Actual UTC date-filter editor");
        assert_eq!(dates.dimensions(), (width, height));
        dates
            .save(out.join(format!("{name}-date-filter.png")))
            .unwrap();
        assert!(
            rx.try_recv().is_err(),
            "opening date editor cannot send a query"
        );
    }
}
