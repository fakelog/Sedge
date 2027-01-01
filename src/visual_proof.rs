//! Explicit local proof of the production views, rendered by the real GPUI backend.
//! Test data is in-process only. No Telegram client/session or driver is started.
use super::{Desktop, chat};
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
use telegram_core::{AuthStage, DcMode, Event, Message, TextFormatting, TextKind, TextSpan};

fn completed<T: 'static>(task: gpui_kit::Task<T>) -> T {
    let mut task = std::pin::pin!(task);
    match task.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("window is not ready"),
    }
}

#[test]
#[ignore = "Requires a real offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_sedge_offscreen() {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(
        out.is_absolute() && out.is_dir(),
        "Use an existing absolute output directory"
    );
    for (name, width, height, dark, signed_in) in [
        ("onboarding-light", 1000, 720, false, false),
        ("onboarding-dark", 1000, 720, true, false),
        ("contacts-compact-light-fixture", 460, 620, false, true),
        ("shortcuts-compact-dark-fixture", 460, 620, true, true),
        ("conversation-desktop-light-fixture", 1000, 720, false, true),
        ("conversation-compact-dark-fixture", 460, 620, true, true),
        ("typing-compact-dark-fixture", 460, 620, true, true),
        ("test-dc-onboarding-compact-light", 460, 620, false, false),
        (
            "test-dc-conversation-desktop-dark-fixture",
            1000,
            720,
            true,
            true,
        ),
    ] {
        let dc = if name.starts_with("test-dc-") {
            DcMode::Test
        } else {
            DcMode::Production
        };
        let mut app = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(crate::attachments::SedgeAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        app.update(gpui_kit::init);
        app.update(crate::theme::init);
        app.update(crate::navigation::init);
        app.update(crate::reactions::init);
        let contact_sheet = name.starts_with("contacts-");
        let help_sheet = name.starts_with("shortcuts-");
        let typing_indicator = name.starts_with("typing-");
        if contact_sheet || help_sheet {
            app.update(|cx| cx.set_reduce_motion(true));
        }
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
                move |w, cx| cx.new(|cx| Desktop::new_with_dc(w, cx, dc)),
            )
        });
        app.run_until_parked();
        let (handle, view) = completed(open).expect("open native offscreen window");
        app.simulate_window_scale_factor_change(handle, 1.0);
        app.run_until_parked();
        let (tx, _commands) = async_channel::bounded(8);
        app.update_window(handle, |_, w,cx| {
            view.update(cx, |ui,cx| {
                // Never capture identifying environment-prefilled keys, even when run manually.
                ui.account.api_id.update(cx, |input,cx|input.set_value("",w,cx));
                ui.account.api_hash.update(cx, |input,cx|input.set_value("",w,cx));
                if signed_in {
                    ui.commands = Some(tx);
                    ui.receive(Event::Auth(AuthStage::Ready),w,cx);
                    let rows = [
                        (11, "Design review (test fixture)", "That leaves the [Spoiler] in focus."),
                        (22, "Interface notes", "Keep the spacing consistent."),
                        (33, "Reading list", "Two items for later."),
                    ].into_iter().map(|(id,title,preview)| {
                        let mut c = chat(id,true);
                        c.title = title.into();
                        if typing_indicator {c.forum_available=Some(false);}
                        c.last_message = preview.into();
                        c.unread_count = if id == 22 {2} else {0};
                        c
                    }).collect();
                    ui.receive(Event::Chats(rows), w,cx);
                    ui.receive(Event::ChatPage{has_more:false},w,cx);
                    ui.open_chat(11,w,cx);
                    let messages = [
                        (1, false, "How does the conversation feel in a smaller window?"),
                        (2, false, "The title and back button should stay within reach."),
                        (3, true, "The inbox collapses into its own pane, so there’s room to read and reply."),
                        (4, false, "That leaves the conversation in focus."),
                    ].into_iter().map(|(id,outgoing,text)| Message {
                        id, chat_id:11, timestamp:1_798_688_000+id*57,
                        sender:if outgoing {String::new()} else {"Reviewer".into()},
                        text:text.into(),outgoing,is_text:true,formatting:TextFormatting::Styled(match id {
                            1=>vec![TextSpan{range:13..25,kind:TextKind::Bold}],
                            2=>vec![TextSpan{range:4..25,kind:TextKind::Italic}],
                            3=>vec![TextSpan{range:4..9,kind:TextKind::Underline},TextSpan{range:10..19,kind:TextKind::Strike}],
                            4=>vec![TextSpan{range:16..28,kind:TextKind::Spoiler}],
                            _=>vec![],
                        }),reply_to_id:None, contact_card: None, channel_post: false, comment_count: None,media:None,static_location:None,local_media:None, album:None, reactions:None, poll:None, bot_keyboard:None,
                    }).collect();
                    ui.receive(Event::Messages{chat_id:11,messages,replace:true,has_more:false},w,cx);
                    if typing_indicator {
                        use telegram_core::typing::{Activity,Event as TypingEvent,Sender};
                        ui.receive(Event::Typing(TypingEvent::Connection{generation:1,connected:true}),w,cx);
                        ui.receive(Event::Connection("Connected".into()),w,cx);
                        ui.receive(Event::Typing(TypingEvent::Activity{chat_id:11,sender:Sender::User(77),name:Some("Reviewer".into()),activity:Some(Activity::Typing)}),w,cx);
                    }
                    if contact_sheet {
                        use telegram_core::contact::{Contact,ContactEvent};
                        ui.show_contacts(w,cx);
                        let people=[("Ada Birch",Some("ada_example")),("Jordan Lane",None),("Rowan Lee",Some("rowan_example"))]
                            .into_iter().enumerate().map(|(i,(name,username))|Contact{user_id:70+i as i64,name:name.into(),username:username.map(str::to_owned),can_remove:false}).collect();
                        ui.receive(Event::Contacts(ContactEvent::Page{generation:1,rows:people,more:false,truncated:false,unavailable:0}),w,cx);
                    }
                }
            });
            w.render_frame(cx);
        }).unwrap();
        app.run_until_parked();
        if help_sheet {
            app.update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                view.update(cx, |v, cx| v.show_shortcut_help(w, cx));
                w.render_frame(cx);
            })
            .unwrap();
            app.run_until_parked();
        }
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            if dc == DcMode::Test {
                assert!(w.find("test-dc-banner").visible());
            } else {
                assert!(w.try_find("test-dc-banner").is_none());
            }
            if help_sheet {
                assert!(w.find("close-shortcut-help").visible());
                for ix in 0..6usize {
                    assert!(w.find(("shortcut-row", ix)).visible());
                }
            } else if contact_sheet {
                assert!(w.find("contact-search").visible());
                assert!(w.find(("contact-row", 72u64)).visible());
            } else if signed_in {
                if typing_indicator {
                    assert!(w.find("chat-typing-status").visible());
                }
                assert!(w.find("send-message").visible());
                assert!(
                    w.find(("actions", 4u64)).visible(),
                    "last fixture message is visible"
                );
                assert_eq!(
                    w.find(("body", 4u64)).value(),
                    Some("That leaves the [Spoiler] in focus.")
                );
                if width < 500 {
                    assert!(w.find("back-chats").visible());
                }
            }
        })
        .unwrap();
        let frame = app
            .capture_screenshot(handle)
            .expect("a real platform renderer is required");
        assert_eq!(frame.dimensions(), (width, height));
        let bg = frame.get_pixel(0, 0);
        assert!(
            frame.pixels().filter(|p| *p != bg).count() > 1000,
            "frame cannot be blank"
        );
        frame
            .save(out.join(format!("{name}.png")))
            .expect("write PNG");
    }
}

#[cfg(unix)]
#[test]
#[ignore = "Requires real offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_downloaded_photo_offscreen() {
    use crate::photo_viewer::fixtures::Fixture;
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = Fixture::new();
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    app.update(crate::navigation::init);
    app.update(crate::reactions::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(1000.), px(720.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true, false)],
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
        assert!(w.find(("view-photo", 1u64)).visible());
        #[cfg(target_os = "linux")]
        assert!(w.find(("save-attachment", 1u64)).visible());
    })
    .unwrap();
    app.run_until_parked();
    #[cfg(target_os = "linux")]
    {
        let row = app
            .capture_screenshot(handle)
            .expect("native attachment row");
        assert_eq!(row.dimensions(), (1000, 720));
        row.save(out.join("downloaded-attachment-save-fixture.png"))
            .unwrap();
    }
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        w.click(("view-photo", 1u64), cx);
    })
    .unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(telegram_core::Command::OpenChat(11))
    ));
    app.run_until_parked();
    app.advance_clock(std::time::Duration::from_millis(500));
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert!(
            view.read(cx).photo_viewer.ready(),
            "decoded downloaded photo available"
        );
        assert!(w.find("downloaded-photo").visible());
    })
    .unwrap();
    assert!(rx.try_recv().is_err());
    let frame = app
        .capture_screenshot(handle)
        .expect("native offscreen renderer");
    assert_eq!(frame.dimensions(), (1000, 720));
    // All three known bands must appear in the screenshot with correct channel
    // ordering. This is actual rendered decoded content, not placeholder art.
    for target in [[225i16, 35, 13], [22, 178, 73], [20, 40, 240]] {
        assert!(
            frame
                .pixels()
                .filter(|p| target
                    .iter()
                    .zip(p.0)
                    .take(3)
                    .all(|(a, b)| (*a - i16::from(b)).abs() < 18))
                .count()
                > 1000,
            "decoded color band missing"
        );
    }
    frame
        .save(out.join("downloaded-photo-fixture.png"))
        .unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "Requires real offscreen renderer and SEDGE_VISUAL_DIR"]
fn render_photo_upload_review_offscreen() {
    use crate::photo_viewer::fixtures::Fixture;
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = Fixture::new();
    let path = fixture.jpeg_selection();
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(1000.), px(720.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![],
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
            // The exact production JPEG verification/review path, with a local
            // deterministic selection instead of requesting an OS picker.
            ui.review_photo_fixture(11, path, w, cx)
                .expect("actual verified JPEG review");
        });
        w.render_frame(cx);
        assert!(w.find("selected-photo-preview").visible());
        assert!(w.find("send-photo").visible());
    })
    .unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(telegram_core::Command::OpenChat(11))
    ));
    assert!(rx.try_recv().is_err());
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| w.render_frame(cx))
        .unwrap();
    let frame = app
        .capture_screenshot(handle)
        .expect("native offscreen renderer");
    assert_eq!(frame.dimensions(), (1000, 720));
    for target in [[225i16, 35, 13], [22, 178, 73], [20, 40, 240]] {
        assert!(
            frame
                .pixels()
                .filter(|p| target
                    .iter()
                    .zip(p.0)
                    .take(3)
                    .all(|(a, b)| (*a - i16::from(b)).abs() < 30))
                .count()
                > 300,
            "decoded JPEG preview band missing"
        );
    }
    frame
        .save(out.join("photo-upload-review-fixture.png"))
        .unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "Requires real offscreen renderer and SEDGE_VISUAL_DIR; simulated audio provider only"]
fn render_local_audio_controls_offscreen() {
    use crate::audio_player::fixtures::AudioFixture;
    use telegram_core::audio::{
        Playback, PlaybackEvent as E, PlaybackPhase as P, PlaybackSnapshot,
    };
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = AudioFixture::new();
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(520.), px(650.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    let (audio_tx, _audio_rx) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.audio_player.set_test_provider(move |_, _| {
                Ok(Playback {
                    commands: audio_tx.clone(),
                    events: event_rx.clone(),
                })
            });
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true)],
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
        assert!(w.find(("audio-play", 1u64)).visible());
        w.click(("audio-play", 1u64), cx);
    })
    .unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(telegram_core::Command::OpenChat(11))
    ));
    events
        .try_send(E::State(PlaybackSnapshot {
            phase: P::Playing,
            position_frames: 14400,
            total_frames: 48000,
        }))
        .unwrap();
    app.run_until_parked();
    let luminance = |p: &image::Rgba<u8>| {
        let linear = |v: u8| {
            let v = v as f64 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2])
    };
    let contrast = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| {
        let a = luminance(a);
        let b = luminance(b);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    for (mode, name) in [
        (
            ThemeMode::Light,
            "audio-controls-simulated-provider-fixture",
        ),
        (
            ThemeMode::Dark,
            "audio-controls-dark-simulated-provider-fixture",
        ),
    ] {
        app.update(|cx| Theme::change(mode, None, cx));
        app.run_until_parked();
        let bounds = app
            .update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                let progress = w.find(("audio-progress", 1u64));
                assert!(progress.visible());
                assert!((progress.numeric_value().unwrap() - 30.).abs() < 0.01);
                assert!(w.find(("audio-stop", 1u64)).visible());
                assert_eq!(
                    w.find(("voice-listened", 1u64)).label(),
                    Some("Not listened")
                );
                progress.bounds()
            })
            .unwrap();
        let frame = app
            .capture_screenshot(handle)
            .expect("native GPUI offscreen renderer");
        assert_eq!(frame.dimensions(), (520, 650));
        let x0 = f32::from(bounds.left()).floor() as u32;
        let x1 = f32::from(bounds.right()).ceil() as u32;
        let y0 = f32::from(bounds.top()).floor() as u32;
        let y1 = f32::from(bounds.bottom()).ceil() as u32;
        let x_fill = x0 + (x1 - x0) * 15 / 100;
        let x_track = x0 + (x1 - x0) * 75 / 100;
        let center = (y0 + y1) / 2;
        let bubble = frame.get_pixel(x_track, y0.saturating_sub(2));
        let outline = (y0..y1)
            .map(|y| contrast(frame.get_pixel(x_track, y), bubble))
            .fold(0., f64::max);
        let indicator = contrast(
            frame.get_pixel(x_fill, center),
            frame.get_pixel(x_track, center),
        );
        assert!(
            outline >= 3.0,
            "{name}: measured rail outline/bubble contrast {outline}"
        );
        assert!(
            indicator >= 3.0,
            "{name}: measured indicator/track contrast {indicator}"
        );
        eprintln!("{name}: rail/bubble {outline:.2}:1, indicator/track {indicator:.2}:1");
        frame.save(out.join(format!("{name}.png"))).unwrap();
    }
    app.update_window(handle, |_, w, cx| {
        // Native status projection fixture, not a local playback or receipt
        // acknowledgement. Render the authoritative transition separately.
        view.update(cx, |ui, cx| {
            ui.receive(
                Event::Message(fixture.message_with_status(1, true, true)),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.find(("voice-listened", 1u64)).label(), Some("Listened"));
        assert!(w.find(("audio-progress", 1u64)).visible());
    })
    .unwrap();
    app.run_until_parked();
    let frame = app
        .capture_screenshot(handle)
        .expect("native GPUI offscreen listened status");
    assert_eq!(frame.dimensions(), (520, 650));
    frame
        .save(out.join("audio-authoritative-listened-dark-fixture.png"))
        .unwrap();
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-video"))]
#[test]
#[ignore = "Requires actual FFmpeg and native offscreen renderer; silent synthetic clip only"]
fn render_local_silent_video_offscreen() {
    use crate::video_viewer::fixtures::Fixture;
    use telegram_core::video::Phase;
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = Fixture::new();
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    app.update(crate::navigation::init);
    app.update(crate::reactions::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(760.), px(650.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true)],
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
        assert!(w.find(("view-video", 1u64)).visible());
        w.click(("view-video", 1u64), cx);
    })
    .unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(telegram_core::Command::OpenChat(11))
    ));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.advance_clock(std::time::Duration::from_millis(50));
        app.run_until_parked();
        let ready = app
            .update_window(handle, |_, _, cx| view.read(cx).video_viewer.ready())
            .unwrap();
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "actual H264 frame did not render"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.advance_clock(std::time::Duration::from_millis(350));
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| {
        let state = view.read(cx).video_viewer.state().unwrap();
        assert_eq!(state.phase, Phase::Paused);
        assert_eq!(state.position_us, 0);
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
        assert!(w.find("video-play").visible());
        assert!(w.find("video-stop").visible());
    })
    .unwrap();
    app.run_until_parked();
    let frame = app
        .capture_screenshot(handle)
        .expect("actual native video and GPUI renderer");
    assert_eq!(frame.dimensions(), (760, 650));
    for target in [[255i16, 0, 0], [0, 255, 0], [0, 0, 255]] {
        assert!(
            frame
                .pixels()
                .filter(|p| target
                    .iter()
                    .zip(p.0)
                    .take(3)
                    .all(|(a, b)| (*a - i16::from(b)).abs() < 45))
                .count()
                > 500,
            "actual decoded video color band missing"
        );
    }
    frame
        .save(out.join("silent-h264-native-video-fixture.png"))
        .unwrap();
    app.update_window(handle, |_, w, cx| w.click("video-play", cx))
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.advance_clock(std::time::Duration::from_millis(50));
        app.run_until_parked();
        let advanced = app
            .update_window(handle, |_, _, cx| {
                view.read(cx)
                    .video_viewer
                    .state()
                    .is_some_and(|s| s.phase == Phase::Playing && s.position_us >= 250_000)
            })
            .unwrap();
        if advanced {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "real decoded video did not advance"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        w.click("video-play", cx);
    })
    .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.advance_clock(std::time::Duration::from_millis(50));
        app.run_until_parked();
        let paused = app
            .update_window(handle, |_, _, cx| {
                view.read(cx)
                    .video_viewer
                    .state()
                    .is_some_and(|s| s.phase == Phase::Paused && s.position_us >= 250_000)
            })
            .unwrap();
        if paused {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "real decoded video did not pause"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
    })
    .unwrap();
    app.run_until_parked();
    let advanced = app
        .capture_screenshot(handle)
        .expect("actual subsequent decoded frame");
    // Compare the saturated pixels in the actual image, not just progress
    // text: the moving color bars must change on-screen after real playback.
    let changed = frame
        .pixels()
        .zip(advanced.pixels())
        .filter(|(a, b)| {
            let saturated = |p: &image::Rgba<u8>| {
                p.0[..3].iter().max().unwrap() - p.0[..3].iter().min().unwrap() > 180
            };
            saturated(a)
                && saturated(b)
                && a.0[..3]
                    .iter()
                    .zip(&b.0[..3])
                    .any(|(x, y)| x.abs_diff(*y) > 100)
        })
        .count();
    assert!(
        changed > 500,
        "real subsequent video frame did not move on renderer"
    );
    advanced
        .save(out.join("silent-h264-native-video-played-fixture.png"))
        .unwrap();
    app.update_window(handle, |_, w, cx| {
        w.click("video-stop", cx);
        assert!(!view.read(cx).video_viewer.active());
    })
    .unwrap();
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-video"))]
#[test]
#[ignore = "Requires actual FFmpeg and GPUI renderer; real paused AAC/H264 fixture, no audio device"]
fn render_native_av_preview_offscreen() {
    use crate::video_viewer::fixtures::Fixture;
    use gpui_kit::test::TestQueryExt as _;
    use telegram_core::video::{self, Phase};
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !video::ready_to_open() {
        assert!(
            std::time::Instant::now() < until,
            "previous local media worker did not close"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let fixture = Fixture::audible();
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    app.update(crate::navigation::init);
    app.update(crate::reactions::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(760.), px(650.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true)],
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
        w.click(("view-video", 1u64), cx);
    })
    .unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(telegram_core::Command::OpenChat(11))
    ));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.advance_clock(std::time::Duration::from_millis(50));
        app.run_until_parked();
        if app
            .update_window(handle, |_, _, cx| view.read(cx).video_viewer.ready())
            .unwrap()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "actual paused A/V frame did not render"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.advance_clock(std::time::Duration::from_millis(350));
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| {
        let state = view.read(cx).video_viewer.state().unwrap();
        assert_eq!(state.phase, Phase::Paused);
        assert_eq!(state.metadata.audio_frames, Some(92_160));
        assert_eq!(state.position_us, 0);
        w.render_frame(cx);
        assert!(w.find("decoded-video").visible());
        assert!(w.find_by_label("Play with sound").visible());
    })
    .unwrap();
    let frame = app
        .capture_screenshot(handle)
        .expect("actual native A/V preview and GPUI renderer");
    assert_eq!(frame.dimensions(), (760, 650));
    for target in [[255i16, 0, 0], [0, 255, 0], [0, 0, 255]] {
        assert!(
            frame
                .pixels()
                .filter(|p| target
                    .iter()
                    .zip(p.0)
                    .take(3)
                    .all(|(a, b)| (*a - i16::from(b)).abs() < 45))
                .count()
                > 500,
            "actual decoded preview band missing"
        );
    }
    frame
        .save(out.join("native-aac-av-preview-paused-fixture.png"))
        .unwrap();
    // Never activate Play with sound in a renderer or UI fixture.
    app.update_window(handle, |_, w, cx| {
        w.click("video-stop", cx);
        assert!(!view.read(cx).video_viewer.active());
    })
    .unwrap();
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-voice"))]
#[test]
#[ignore = "Requires native offscreen renderer; simulated microphone provider, synthetic diagnostic fixture only"]
fn render_voice_record_review_offscreen() {
    use telegram_core::{
        Command,
        voice::{
            Capture, CaptureCommand as C, CaptureEvent as E, Intent as I, Permit, Recording,
            Update as U,
        },
    };
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(650.), px(600.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    let (capture_tx, capture_rx) = async_channel::bounded(8);
    let (events, event_rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![],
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
            ui.voice_recorder.set_test_provider(move |_| {
                Ok(Capture {
                    commands: capture_tx.clone(),
                    events: event_rx.clone(),
                })
            });
        });
        w.render_frame(cx);
        w.click("voice-note", cx);
    })
    .unwrap();
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Voice(I::Check {
            chat_id: 11,
            generation: 1
        }))
    ));
    let p = Permit::fixture(11, 1);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.receive(
                Event::Voice(U::Permission {
                    chat_id: 11,
                    generation: 1,
                    result: Ok(p.clone()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("voice-start", cx);
    })
    .unwrap();
    events
        .try_send(E::Recording {
            frames: 49_234,
            peak: 24,
        })
        .ok()
        .unwrap();
    app.advance_clock(std::time::Duration::from_millis(350));
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("voice-recording").visible());
        assert!(w.find("voice-stop").visible());
        assert!(w.try_find("voice-send").is_none());
    })
    .unwrap();
    let frame = app
        .capture_screenshot(handle)
        .expect("Native GPUI voice record indicator");
    assert_eq!(frame.dimensions(), (650, 600));
    frame
        .save(out.join("voice-record-simulated-provider.png"))
        .unwrap();
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        w.click("voice-stop", cx);
    })
    .unwrap();
    assert_eq!(capture_rx.try_recv().unwrap(), C::Stop);
    events
        .try_send(E::Reviewed(Recording::fixture(p.clone())))
        .ok()
        .unwrap();
    app.advance_clock(std::time::Duration::from_millis(350));
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("voice-review").visible());
        assert!(w.find("voice-preview-play").visible());
        assert!(w.find("voice-send").visible());
    })
    .unwrap();
    let frame = app
        .capture_screenshot(handle)
        .expect("Native GPUI voice review with true synthetic waveform");
    assert_eq!(frame.dimensions(), (650, 600));
    frame
        .save(out.join("voice-review-synthetic-fixture.png"))
        .unwrap();
    assert!(rx.try_recv().is_err());
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        w.click("voice-cancel", cx);
    })
    .unwrap();
    assert!(!p.valid());
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Voice(I::Cancel {
            chat_id: 11,
            generation: 1
        }))
    ));
}

#[cfg(unix)]
#[test]
#[ignore = "Requires actual offscreen renderer; original local synthetic WebP only"]
fn render_static_sticker_offscreen() {
    use crate::photo_viewer::fixtures::StickerFixture;
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("Set SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    let fixture = StickerFixture::new();
    let mut app = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::attachments::SedgeAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    app.update(gpui_kit::init);
    app.update(crate::theme::init);
    app.update(crate::navigation::init);
    app.update(crate::reactions::init);
    let open = app.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(650.), px(600.)),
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
    let (handle, view) = completed(open).unwrap();
    app.simulate_window_scale_factor_change(handle, 1.);
    let (tx, rx) = async_channel::bounded(8);
    app.update_window(handle, |_, w, cx| {
        view.update(cx, |ui, cx| {
            ui.commands = Some(tx);
            ui.receive(Event::Auth(AuthStage::Ready), w, cx);
            ui.receive(Event::Chats(vec![chat(11, true)]), w, cx);
            ui.receive(Event::ChatPage { has_more: false }, w, cx);
            ui.open_chat(11, w, cx);
            ui.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![fixture.message(1, true, true, "stickerFormatWebp")],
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
        assert!(w.find(("view-sticker", 1u64)).visible());
        assert!(!view.read(cx).photo_viewer.viewing());
        assert!(w.try_find("downloaded-sticker").is_none());
    })
    .unwrap();
    app.run_until_parked();
    let row = app
        .capture_screenshot(handle)
        .expect("actual compact sticker row");
    assert_eq!(row.dimensions(), (650, 600));
    row.save(out.join("downloaded-sticker-row-fixture.png"))
        .unwrap();
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        w.click(("view-sticker", 1u64), cx);
    })
    .unwrap();
    assert!(matches!(
        rx.try_recv(),
        Ok(telegram_core::Command::OpenChat(11))
    ));
    app.run_until_parked();
    app.advance_clock(std::time::Duration::from_millis(500));
    app.run_until_parked();
    app.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert!(view.read(cx).photo_viewer.ready());
        assert!(w.find("downloaded-sticker").visible());
    })
    .unwrap();
    assert!(rx.try_recv().is_err());
    let frame = app
        .capture_screenshot(handle)
        .expect("actual decoded static sticker");
    assert_eq!(frame.dimensions(), (650, 600));
    // Both original synthetic artwork colors must appear with correct channel
    // ordering. Alpha is independently checked on the real BGRA decode.
    for (target, min) in [
        ([224i16, 104, 44], 400),
        ([255, 237, 196], 250),
        ([74, 42, 31], 50),
    ] {
        assert!(
            frame
                .pixels()
                .filter(|p| target
                    .iter()
                    .zip(p.0)
                    .take(3)
                    .all(|(a, b)| (*a - i16::from(b)).abs() < 18))
                .count()
                > min,
            "Native decoded sticker pixel region is missing: {target:?}"
        );
    }
    frame
        .save(out.join("downloaded-static-sticker-fixture.png"))
        .unwrap();
}
