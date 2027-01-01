// Native MP4 review visual fixture. The selected metadata comes from the real
// bounded FFmpeg inspector; no generated thumbnail, recording, account or send.
use super::{Desktop, chat, message, video_upload_ui_tests::Clip};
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
    video_upload::{Command as V, Event as E},
};

#[test]
#[ignore = "Requires actual native-video FFmpeg and offscreen GPUI renderer, SEDGE_VISUAL_DIR"]
fn render_video_upload_review_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    render_review(false, &out);
}

#[test]
#[ignore = "Requires actual FFmpeg and offscreen GPUI renderer, SEDGE_VISUAL_DIR"]
fn render_prepared_note_review_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    render_review(true, &out);
}

fn render_review(note: bool, out: &std::path::Path) {
    let clip = if note { Clip::note() } else { Clip::new() };
    for (name, width, height, dark) in [
        ("video-send-desktop-light-fixture", 1000, 720, false),
        ("video-send-compact-dark-fixture", 460, 620, true),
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
                    show: false,
                    focus: false,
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
            panic!("No native fixture window")
        };
        app.simulate_window_scale_factor_change(handle, 1.0);
        let (tx, rx) = async_channel::bounded(16);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = chat(11, true);
                c.title = "Design review".into();
                c.last_message = "Could you share a short clip?".into();
                c.can_send_video = Some(!note);
                c.can_send_video_note = Some(note);
                c.forum_available = Some(false);
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.timestamp = 1_798_688_000;
                m.outgoing = false;
                m.sender = "Reviewer".into();
                m.text = "Could you share a short clip?".into();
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
                ui.receive(
                    Event::HistorySettled {
                        chat_id: 11,
                        from_message_id: 0,
                    },
                    w,
                    cx,
                );
                ui.conversation
                    .set_draft(11, "A separate ordinary draft".into());
                ui.composer
                    .update(cx, |s, cx| s.set_value("A separate ordinary draft", w, cx));
            });
            w.render_frame(cx);
            view.update(cx, |ui, cx| {
                if note {
                    ui.review_note_fixture(11, clip.path.clone(), w, cx)
                        .unwrap();
                } else {
                    ui.review_video_fixture(11, clip.path.clone(), w, cx)
                        .unwrap();
                    ui.video_caption_fixture(11).unwrap().update(cx, |s, cx| {
                        s.set_value("A short synthetic layout demo.", w, cx)
                    });
                }
            });
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        let Ok(Command::VideoUpload(V::Review {
            chat_id: 11,
            generation,
            video,
            permit,
        })) = rx.try_recv()
        else {
            panic!("actual picker-probed fixture review")
        };
        assert_eq!(
            (
                video.metadata().width,
                video.metadata().height,
                video.metadata().duration_us
            ),
            if note {
                (64, 64, 2_000_000)
            } else {
                (160, 90, 2_000_000)
            }
        );
        assert!(permit.is_allowed());
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::VideoUpload(E::Ready {
                        chat_id: 11,
                        generation,
                        result: Ok(7),
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
            assert!(w.find("selected-video-metadata").visible());
            assert!(
                w.find("selected-video-metadata")
                    .value()
                    .unwrap()
                    .contains(if note {
                        "Video note · 64 × 64"
                    } else {
                        "160 × 90"
                    })
            );
            assert!(w.find("send-video").visible());
            if note {
                assert!(w.find("selected-note-preview").visible());
            }
            assert!(w.try_find("selected-photo-preview").is_none());
        })
        .unwrap();
        app.run_until_parked();
        assert!(rx.try_recv().is_err(), "visual review sends nothing");
        let shot = app
            .capture_screenshot(handle)
            .expect("actual native fixture frame");
        let name = if note {
            name.replace("video-send", "video-note-send")
        } else {
            name.to_owned()
        };
        shot.save(out.join(format!("{name}.png")))
            .expect("save video review fixture");
    }
}
