//! Genuine native offscreen fixtures, no contact directory or account.
use super::{
    Desktop, chat,
    contact_card_ui_tests::{card, row},
};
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
    contact_card::{Command as C, Event as E, Review},
};
#[test]
#[ignore = "Requires native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_contact_card_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (layout, width, height, dark) in [
        ("desktop-light", 1000, 720, false),
        ("compact-dark", 460, 620, true),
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
                    focus: true,
                    show: true,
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
            panic!("native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            w.activate_window();
            view.update(cx, |ui, cx| {
                ui.account.api_id.update(cx, |s, cx| s.set_value("", w, cx));
                ui.account
                    .api_hash
                    .update(cx, |s, cx| s.set_value("", w, cx));
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Garden group fixture".into();
                c.can_send_reviewed_basic = true;
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                ui.receive(
                    Event::Messages {
                        chat_id: 11,
                        messages: vec![row()],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                );
                ui.receive(
                    Event::HistorySettled {
                        chat_id: 11,
                        from_message_id: 0,
                    },
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            assert!(w.find(("received-contact-phone", 1u64 << 20)).visible());
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        app.run_until_parked();
        let frame = app
            .capture_screenshot(handle)
            .expect("native received card");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("contact-card-received-{layout}.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("attach-document", cx);
            w.render_frame(cx);
            w.click("choose-contact-card", cx);
            w.render_frame(cx);
            assert!(w.find("contact-card-first").visible());
            let fields = view
                .read(cx)
                .contact_card_fixture_fields()
                .expect("actual contact form");
            for (state, value) in fields.iter().zip(["Synthetic", "Gardener", "+12025550123"]) {
                state.update(cx, |s, cx| s.set_value(value, w, cx));
            }
            w.render_frame(cx);
            assert!(w.find("review-contact-card").visible());
            assert!(w.find("close-contact-card").visible());
        })
        .unwrap();
        assert!(
            rx.try_recv().is_err(),
            "rendering or filling fields must never send"
        );
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("native form");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("contact-card-form-{layout}.png")))
            .unwrap();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click("review-contact-card", cx)
        })
        .unwrap();
        let Ok(Command::ContactCard(C::Review {
            chat_id: 11,
            generation,
            card: c,
            ..
        })) = rx.try_recv()
        else {
            panic!("explicit native review")
        };
        assert_eq!(c, card());
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::ContactCard(E::Ready {
                        chat_id: 11,
                        generation,
                        result: Ok(Review {
                            token: 42,
                            recipient: "Garden group fixture".into(),
                            card: card(),
                        }),
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("contact-card-recipient").visible());
            assert!(w.find("contact-card-reviewed-phone").visible());
            assert!(w.find("confirm-contact-card").visible());
            assert!(w.find("close-contact-card").visible());
            for control in [
                "contact-card-recipient",
                "contact-card-reviewed-phone",
                "confirm-contact-card",
            ] {
                let b = w.find(control).bounds();
                assert!(b.origin.y >= px(0.) && b.origin.y + b.size.height <= px(height as f32));
                assert!(b.origin.x >= px(0.) && b.origin.x + b.size.width <= px(width as f32));
            }
        })
        .unwrap();
        assert!(
            rx.try_recv().is_err(),
            "offscreen review never sends contact"
        );
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("native review");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(frame.pixels().filter(|p| *p != bg).count() > 1000);
        frame
            .save(out.join(format!("contact-card-review-{layout}.png")))
            .unwrap();
    }
}
