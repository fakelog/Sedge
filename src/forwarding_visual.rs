//! Production dialog rendered with in-process fixture events, never a Telegram session.
use super::{Desktop, chat, message};
use crate::message_actions::Target;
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
use telegram_core::{AuthStage, Event, TextFormatting, TextKind, TextSpan};

#[test]
#[ignore = "Requires the native offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_forwarding_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for (name, width, height, dark, review) in [
        ("forward-choose-compact-dark-fixture", 460, 620, true, false),
        (
            "forward-review-desktop-light-fixture",
            1000,
            720,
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
        // A reproducible resting-state image, not the initial transparent animation frame.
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
            panic!("Native window did not open")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, _rx) = async_channel::bounded(16);
        app.update_window(handle,|_,w,cx|view.update(cx,|ui,cx|{
            ui.commands=Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready),w,cx);
            let rows=[(11,"Design review","Review these changes"),(22,"Interface notes","Spacing and alignment"),(33,"Reading list","Two items for later")]
                .map(|(id,title,last)|{let mut c=chat(id,true);c.title=title.into();c.last_message=last.into();c});
            ui.receive(Event::Chats(rows.to_vec()),w,cx);
            ui.receive(Event::ChatPage{has_more:false},w,cx);
            ui.open_chat(11,w,cx);
            let mut source=message();source.timestamp=1_798_688_000;source.text="The layout should keep the message and its recipient visible together. Use calm typography and one clear action.".into();
            let start=source.text.find("recipient").unwrap();
            source.formatting=TextFormatting::Styled(vec![TextSpan{range:start..start+"recipient".len(),kind:TextKind::Spoiler}]);
            ui.receive(Event::Messages{chat_id:11,messages:vec![source],replace:true,has_more:false},w,cx);
            ui.receive(Event::HistorySettled{chat_id:11,from_message_id:0},w,cx);
            let target=Target{chat:11,message:1};
            ui.open_message_actions(target,w,cx);
            ui.receive(Event::MessageActions{chat_id:11,message_id:1,can_reply:true,can_edit:false,can_forward:true, can_react: false, can_comments: false,can_read_date:false,delete_self:false,delete_all:false},w,cx);
            ui.start_forward(target,w,cx);
            ui.receive(Event::ForwardReady{token:7,source_chat_id:11,message_id:1},w,cx);
        })).unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("forward-recipient", 22u64)).visible());
            assert_eq!(w.find("forward-source-preview").value(),Some("The layout should keep the message and its [Spoiler] visible together. Use calm typography and one clear action."));
            assert!(w.find("cancel-forward").visible());
            if review {
                // Headless renderer has no native focused window. Pointer and
                // keyboard dispatch are covered by separate lifecycle tests.
                view.update(cx, |ui, cx| {
                    ui.choose_forward_for_visual_fixture(22, w, cx);
                    let mut c = chat(22, true);
                    c.title = "Interface notes".into();
                    ui.receive(
                        Event::ForwardTargetReady {
                            token: 7,
                            source_chat_id: 11,
                            message_id: 1,
                            target_chat: c,
                        },
                        w,
                        cx,
                    )
                });
                w.render_frame(cx);
                assert!(w.find("confirm-forward").visible());
                assert_eq!(w.find("forward-source-preview").value(),Some("The layout should keep the message and its [Spoiler] visible together. Use calm typography and one clear action."));
                assert!(w.find("cancel-forward").visible());
            }
        })
        .unwrap();
        app.run_until_parked();
        let frame = app.capture_screenshot(handle).expect("Native frame");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save frame");
    }
}
