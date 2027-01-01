//! Native, offscreen review and real-result schedule-list fixtures.
use super::{Desktop, delivery_chat, delivery_ready, message};
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode, date_picker::DateTime as PickerDateTime},
    px, size,
    test::TestWindowExt as _,
};
use jiff::{Timestamp, tz::TimeZone};
use std::{
    future::Future as _,
    path::PathBuf,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use telegram_core::{
    AuthStage, Command, Event, ScheduledList, ScheduledMessage, ScheduledRemovalGrant,
    ScheduledStatus as S, ScheduledTimeEditLimits, ScheduledWhen as W,
};

#[test]
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_text_delivery_offscreen() {
    // 0 schedule review, 1 selector open, 2 native scheduled list, 3 silent review.
    render_delivery_fixtures(&[
        (
            "scheduled-review-desktop-light-fixture",
            1000,
            720,
            false,
            0,
        ),
        ("scheduled-picker-compact-dark-fixture", 460, 620, true, 1),
        ("scheduled-list-compact-light-fixture", 460, 620, false, 2),
        ("silent-review-desktop-dark-fixture", 1000, 720, true, 3),
    ]);
}

#[test]
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_scheduled_retime_offscreen() {
    // Both final review sizes, plus the real DatePicker on compact.
    render_delivery_fixtures(&[
        (
            "scheduled-retime-review-desktop-light-fixture",
            1000,
            720,
            false,
            4,
        ),
        (
            "scheduled-retime-review-compact-dark-fixture",
            460,
            620,
            true,
            5,
        ),
        (
            "scheduled-retime-picker-compact-dark-fixture",
            460,
            620,
            true,
            6,
        ),
    ]);
}

#[test]
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_scheduled_removal_offscreen() {
    // Exact native review at both sizes, plus the ordinary scheduled list
    // with the two distinct contextual actions. No destructive confirmation.
    render_delivery_fixtures(&[
        (
            "scheduled-removal-review-desktop-light-fixture",
            1000,
            720,
            false,
            7,
        ),
        (
            "scheduled-removal-review-compact-dark-fixture",
            460,
            620,
            true,
            8,
        ),
        (
            "scheduled-removal-list-compact-light-fixture",
            460,
            620,
            false,
            9,
        ),
    ]);
}

fn render_delivery_fixtures(cases: &[(&str, u32, u32, bool, u8)]) {
    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    for &(name, width, height, dark, kind) in cases {
        let retime = (4..=6).contains(&kind);
        let removal = (7..=9).contains(&kind);
        let scheduled_list = kind == 2 || retime || removal;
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
            panic!("No native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(16);
        let now: i64 = 1_798_688_000;
        let old = now + 86_400;
        let new = old - old.rem_euclid(60) + 3_600;
        let scheduled_id = if retime || removal {
            ((old - (1 << 30)) << 21) | (313 << 3) | 4
        } else {
            80
        };
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                let mut c = delivery_chat(11, true, Some(true));
                c.title = "Design review".into();
                c.last_message = "Let's discuss tomorrow.".into();
                ui.receive(Event::Chats(vec![c]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(11, w, cx);
                let mut m = message();
                m.timestamp = now;
                m.outgoing = false;
                m.sender = "Reviewer".into();
                m.text = "Let's discuss tomorrow.".into();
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
                if !scheduled_list {
                    let text = "I can share the updated layouts after lunch.";
                    ui.conversation.set_draft(11, text.into());
                    ui.composer.update(cx, |s, cx| s.set_value(text, w, cx));
                }
            });
            w.render_frame(cx);
            view.update(cx, |ui, cx| {
                if scheduled_list {
                    ui.open_scheduled_list_fixture(11, w, cx);
                    ui.receive(
                        Event::ScheduledMessages {
                            chat_id: 11,
                            generation: 1,
                            result: Ok(ScheduledList {
                                messages: vec![
                                    ScheduledMessage {
                                        may_edit_time: retime || removal,
                                        may_remove: retime || removal,
                                        message_id: scheduled_id,
                                        preview: "The updated layout is ready for review.".into(),
                                        when: W::AtDate {
                                            send_date: old,
                                            repeat_period: 0,
                                        },
                                        status: S::Scheduled,
                                    },
                                    ScheduledMessage {
                                        may_edit_time: false,
                                        may_remove: false,
                                        message_id: 81,
                                        preview: "Could you send your comments?".into(),
                                        when: W::WhenOnline,
                                        status: S::Scheduled,
                                    },
                                    ScheduledMessage {
                                        may_edit_time: false,
                                        may_remove: false,
                                        message_id: 82,
                                        preview: "Follow-up meeting notes".into(),
                                        when: W::AtDate {
                                            send_date: now + 172800,
                                            repeat_period: 0,
                                        },
                                        status: S::Failed,
                                    },
                                ],
                                truncated: false,
                            }),
                        },
                        w,
                        cx,
                    );
                } else {
                    ui.open_delivery_visual_fixture(11, kind != 3, w, cx);
                    ui.receive(delivery_ready(11, 1, 55, now), w, cx);
                }
            });
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            if scheduled_list {
                assert!(w.find(("scheduled-row", scheduled_id as u64)).visible());
                assert!(w.find("scheduled-list-refresh").visible());
            } else {
                assert!(w.find("delivery-confirm").visible());
                assert!(w.find("delivery-preview").visible());
                if kind != 3 {
                    assert!(w.find("schedule-utc-review").visible());
                }
                if kind == 1 {
                    let id = view.read(cx).delivery_date_fixture().unwrap().entity_id();
                    w.within("schedule-time-picker")
                        .click(("date-picker", id), cx);
                    w.render_frame(cx);
                    assert_eq!(w.find(("date-picker", id)).expanded(), Some(true));
                }
            }
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(11))));
        if scheduled_list {
            assert!(matches!(
                rx.try_recv(),
                Ok(Command::RequestScheduledMessages {
                    chat_id: 11,
                    generation: 1
                })
            ));
        } else {
            assert!(matches!(
                rx.try_recv(),
                Ok(Command::RequestTextDelivery {
                    chat_id: 11,
                    generation: 1
                })
            ));
        }
        if retime {
            app.update_window(handle, |_, w, cx| {
                w.click(("change-scheduled-time", scheduled_id as u64), cx);
                w.render_frame(cx);
                assert!(w.find("retime-checking").visible());
                view.update(cx, |ui, cx| {
                    ui.receive(
                        Event::ScheduledTimeEditReady {
                            chat_id: 11,
                            message_id: scheduled_id,
                            generation: 2,
                            result: Ok(ScheduledTimeEditLimits {
                                token: 55,
                                old_send_date: old,
                                native_unix_time: now,
                                earliest_send_at: now + 121,
                                latest_send_at: now + 7 * 86_400,
                            }),
                        },
                        w,
                        cx,
                    );
                });
                w.render_frame(cx);
                assert!(w.find("retime-date-picker").visible());
                assert!(w.try_find("confirm-retime").is_none());
                let picker = view.read(cx).scheduled_retime_date_fixture().unwrap();
                let civil = Timestamp::from_second(new)
                    .unwrap()
                    .to_zoned(TimeZone::system())
                    .datetime();
                picker.update(cx, |s, cx| {
                    s.set_date_time(
                        PickerDateTime::Single(Some(civil.to_string().parse().unwrap())),
                        w,
                        cx,
                    );
                });
                w.render_frame(cx);
                assert!(w.find("retime-new-local").visible());
                assert!(w.find("retime-new-utc").visible());
                if kind == 6 {
                    let id = picker.entity_id();
                    w.within("retime-date-picker")
                        .click(("date-picker", id), cx);
                    w.render_frame(cx);
                    assert_eq!(w.find(("date-picker", id)).expanded(), Some(true));
                }
            })
            .unwrap();
            app.run_until_parked();
            if kind != 6 {
                app.update_window(handle, |_, w, cx| {
                    w.click("review-retime", cx);
                    w.render_frame(cx);
                    assert!(w.find("retime-old-local").visible());
                    assert!(w.find("retime-old-utc").visible());
                    assert!(w.find("retime-new-local").visible());
                    assert!(w.find("retime-new-utc").visible());
                    assert!(w.find("confirm-retime").visible());
                    assert_ne!(w.find("confirm-retime").disabled(), Some(true));
                })
                .unwrap();
                app.run_until_parked();
            }
            assert!(
                matches!(rx.try_recv(), Ok(Command::RequestScheduledTimeEdit { chat_id: 11, message_id, list_generation: 1, generation: 2 }) if message_id == scheduled_id)
            );
        }
        if removal {
            app.update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                assert!(
                    w.find(("change-scheduled-time", scheduled_id as u64))
                        .visible()
                );
                assert!(
                    w.find(("cancel-scheduled-message", scheduled_id as u64))
                        .visible()
                );
                assert!(w.try_find(("cancel-scheduled-message", 81u64)).is_none());
                if kind != 9 {
                    w.click(("cancel-scheduled-message", scheduled_id as u64), cx);
                    w.render_frame(cx);
                    assert!(w.find("scheduled-removal-checking").visible());
                    assert!(w.try_find("confirm-scheduled-removal").is_none());
                    view.update(cx, |ui, cx| {
                        ui.receive(
                            Event::ScheduledRemovalReady {
                                chat_id: 11,
                                message_id: scheduled_id,
                                generation: 2,
                                result: Ok(ScheduledRemovalGrant {
                                    token: 89,
                                    old_send_date: old,
                                    native_unix_time: now,
                                }),
                            },
                            w,
                            cx,
                        )
                    });
                    w.render_frame(cx);
                    assert_eq!(
                        w.find("scheduled-removal-preview").value(),
                        Some("The updated layout is ready for review.")
                    );
                    assert!(w.find("scheduled-removal-old-local").visible());
                    assert!(w.find("scheduled-removal-old-utc").visible());
                    assert!(w.find("scheduled-removal-warning").visible());
                    assert!(w.find("confirm-scheduled-removal").visible());
                    assert_ne!(w.find("confirm-scheduled-removal").disabled(), Some(true));
                    assert!(w.find("scheduled-removal-back").visible());
                }
            })
            .unwrap();
            app.run_until_parked();
            if kind != 9 {
                assert!(
                    matches!(rx.try_recv(),Ok(Command::RequestScheduledRemoval{chat_id:11,message_id,list_generation:1,generation:2}) if message_id==scheduled_id)
                );
            }
        }
        assert!(
            rx.try_recv().is_err(),
            "fixture never sends or changes a native message"
        );
        let frame = app
            .capture_screenshot(handle)
            .expect("Native schedule fixture");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save fixture");
    }
}

/// Inspect actual offscreen native layout at both desktop and narrow widths.
/// The channel/ad data and the actor mailbox are synthetic. No native
/// sponsored request, impression, action or browser is connected to the test.
#[test]
#[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR"]
fn render_channel_sponsored_offscreen() {
    use std::time::{Duration, Instant};
    use telegram_core::sponsored::{Command as C, Content, Event as E, Feed, Row, Target, TextAd};

    let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
    assert!(out.is_absolute() && out.is_dir());
    const CHAT: i64 = 11;
    const ID: i64 = ((i32::MAX as i64) << 20) + 2;
    for (name, width, height, dark) in [
        ("sponsored-channel-desktop-light-fixture", 1000, 720, false),
        ("sponsored-channel-compact-dark-fixture", 460, 620, true),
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
                    // This is TestPlatform's offscreen window, not an OS
                    // window. Actual visibility and activation are required
                    // to authorize the same binding as the production UI.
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
            panic!("No offscreen native window")
        };
        app.simulate_window_scale_factor_change(handle, 1.);
        let (tx, rx) = async_channel::bounded(32);
        app.update_window(handle, |_, w, cx| {
            view.update(cx, |ui, cx| {
                ui.commands = Some(tx);
                ui.receive(Event::Auth(AuthStage::Ready), w, cx);
                ui.receive(Event::Connection("Connected".into()), w, cx);
                let mut channel = delivery_chat(CHAT, false, Some(false));
                channel.title = "Design community".into();
                channel.last_message = "A new collection of UI patterns is ready.".into();
                channel.forum_available = Some(false);
                ui.receive(Event::Chats(vec![channel]), w, cx);
                ui.receive(Event::ChatPage { has_more: false }, w, cx);
                ui.open_chat(CHAT, w, cx);
                let mut row = message();
                row.id = 1 << 20;
                row.chat_id = CHAT;
                row.timestamp = 1_798_688_000;
                row.sender = "Design community".into();
                row.outgoing = false;
                row.channel_post = true;
                row.text = "A new collection of UI patterns is ready.".into();
                ui.receive(
                    Event::Messages {
                        chat_id: CHAT,
                        messages: vec![row],
                        replace: true,
                        has_more: false,
                    },
                    w,
                    cx,
                );
                ui.receive(
                    Event::HistorySettled {
                        chat_id: CHAT,
                        from_message_id: 0,
                    },
                    w,
                    cx,
                );
                ui.reading_focus.focus(w, cx);
            });
            w.activate_window();
            w.render_frame(cx);
        })
        .unwrap();
        app.run_until_parked();
        assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(CHAT))));
        app.update_window(handle, |_, w, cx| {
            assert!(w.is_window_active());
            assert!(w.visibility().is_visible());
            view.update(cx, |ui, cx| {
                ui.receive(
                    Event::Sponsored(E::Scope {
                        chat_id: CHAT,
                        view_generation: 1,
                    }),
                    w,
                    cx,
                )
            });
            w.render_frame(cx);
        })
        .unwrap();
        let mut binding = None;
        for _ in 0..5 {
            app.run_until_parked();
            app.advance_clock(Duration::from_millis(40));
            app.update_window(handle, |_, w, cx| {
                w.simulate_next_frame(cx);
                w.render_frame(cx);
            })
            .unwrap();
            for command in std::iter::from_fn(|| rx.try_recv().ok()) {
                match command {
                    Command::Sponsored(C::Bind {
                        chat_id: CHAT,
                        view_generation: 1,
                        ui_generation,
                        ..
                    }) => {
                        assert!(
                            binding.replace(ui_generation).is_none(),
                            "one visible channel bind"
                        );
                    }
                    _ => panic!("Unexpected command in local sponsored pre-feed render"),
                }
            }
            if binding.is_some() {
                break;
            }
        }
        let target = Target {
            chat_id: CHAT,
            view_generation: 1,
            ui_generation: binding.expect("foreground binding"),
            message_id: ID,
        };
        let expires_at = Instant::now() + Duration::from_secs(300);
        app.update_window(handle,|_,w,cx|{
            view.update(cx,|ui,cx|ui.receive(Event::Sponsored(E::Feed{
                chat_id:CHAT,view_generation:1,ui_generation:target.ui_generation,
                feed:Ok(Feed{
                    messages_between:0,expires_at,
                    rows:vec![Row{
                        target,recommended:dark,can_be_reported:false,expires_at,
                        content:Content::Text(TextAd{
                            title:"Design resources".into(),
                            text:"Explore a collection of practical design resources for your next project.".into(),
                            sponsor_info:"Sponsor: synthetic design studio".into(),
                            additional_info:"Illustrative fixture; no external interaction.".into(),
                            button_text:"Learn more".into(),
                            url:Some("https://example.invalid/sedge-fixture".into()),
                        }),
                    }],
                }),
            }),w,cx));
            w.render_frame(cx);
        }).unwrap();
        for _ in 0..4 {
            app.run_until_parked();
            app.advance_clock(Duration::from_millis(40));
            app.update_window(handle, |_, w, cx| {
                w.simulate_next_frame(cx);
                w.render_frame(cx);
            })
            .unwrap();
        }
        app.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            let ui = view.read(cx);
            assert_eq!(ui.conversation.messages.len(), 1);
            assert_eq!(ui.conversation.messages[0].id, 1 << 20);
            assert_eq!(ui.history.read(cx).item_count(), 1);
            assert!(w.find(("sponsored-card", ID as u64)).visible());
            assert!(w.find(("sponsored-body", ID as u64)).visible());
            assert!(w.find(("sponsored-action", ID as u64)).visible());
        })
        .unwrap();
        let mut views = 0;
        for command in std::iter::from_fn(|| rx.try_recv().ok()) {
            match command {
                Command::Sponsored(C::View { target: t, permit }) => {
                    assert_eq!(t, target);
                    assert_eq!(permit.target(), target);
                    views += 1;
                }
                _ => panic!(
                    "Unexpected command in local sponsored render; no action may be activated"
                ),
            }
        }
        assert!(views <= 1, "no duplicate synthetic view reports");
        let frame = app
            .capture_screenshot(handle)
            .expect("Native sponsored fixture");
        assert_eq!(frame.dimensions(), (width, height));
        frame
            .save(out.join(format!("{name}.png")))
            .expect("Save fixture");
    }
}
