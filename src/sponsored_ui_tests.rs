//! Actual GPUI native-window clicks and paint, with a synthetic actor channel.
//! No account, getSponsoredMessages, click report, or browser is invoked.
use super::{Desktop, active, chat, message};
use gpui_kit::{
    Entity, Modifiers, TestAppContext, VisualTestContext, component::WindowExt as _, point, px,
    size, test::TestWindowExt as _,
};
use std::time::{Duration, Instant};
use telegram_core::{
    Command, Event,
    sponsored::{Command as C, Content, Event as E, Feed, Row, Target, TextAd},
};

const ID: i64 = ((i32::MAX as i64) << 20) + 2;

fn frame(cx: &mut TestAppContext, visual: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(40));
    visual.update(|w, cx| {
        w.simulate_next_frame(cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
}
fn commands(rx: &async_channel::Receiver<Command>) -> Vec<Command> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}
fn target(ui_generation: u64) -> Target {
    Target {
        chat_id: 11,
        view_generation: 1,
        ui_generation,
        message_id: ID,
    }
}
fn feed(target: Target, content: Content) -> E {
    let expires_at = Instant::now() + Duration::from_secs(300);
    E::Feed {
        chat_id: target.chat_id,
        view_generation: target.view_generation,
        ui_generation: target.ui_generation,
        feed: Ok(Feed {
            messages_between: 0,
            rows: vec![Row {
                target,
                recommended: false,
                can_be_reported: false,
                content,
                expires_at,
            }],
            expires_at,
        }),
    }
}
fn text_ad(text: String) -> Content {
    Content::Text(TextAd {
        title: "Synthetic sponsor".into(),
        text,
        sponsor_info: "Fixture advertiser".into(),
        additional_info: "Sponsored fixture, no external interaction.".into(),
        button_text: "Learn more".into(),
        url: Some("https://example.com/sedge-fixture".into()),
    })
}
fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    let handle = visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut channel = chat(11, false);
            channel.forum_available = Some(false);
            v.receive(Event::Chats(vec![channel, chat(22, true)]), w, cx);
            v.receive(Event::Connection("Connected".into()), w, cx);
            let mut row = message();
            row.id = 1 << 20;
            row.text = "Ordinary channel post".into();
            row.outgoing = false;
            row.channel_post = true;
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![row],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.activate_window();
        w.window_handle()
    });
    cx.simulate_window_resize(handle, size(px(1000.), px(760.)));
    cx.run_until_parked();
    visual.simulate_mouse_move(point(px(8.), px(8.)), None, Modifiers::default());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.reading_focus.focus(w, cx));
        w.render_frame(cx);
    });
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(_)))
    );
    (app, visual, rx)
}
fn bind(
    cx: &mut TestAppContext,
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) -> Target {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Sponsored(E::Scope {
                    chat_id: 11,
                    view_generation: 1,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    frame(cx, visual);
    let binds: Vec<_> = commands(rx)
        .into_iter()
        .filter_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                ..
            }) => Some(ui_generation),
            _ => None,
        })
        .collect();
    assert_eq!(
        binds.len(),
        1,
        "one foreground bind for the acknowledged native channel"
    );
    target(binds[0])
}
fn receive_feed(
    cx: &mut TestAppContext,
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    event: E,
) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Sponsored(event), w, cx));
        w.render_frame(cx);
    });
    frame(cx, visual);
}

#[gpui_kit::test]
fn sponsored_full_native_paint_only_exact_ordinary_placement_and_no_hidden_fetch(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = setup(cx);
    let t = bind(cx, &app, &mut visual, &rx);
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(target(t.ui_generation + 1), text_ad("Stale.".into())),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(("sponsored-card", ID as u64)).is_none());
    });
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::View { .. })))
    );
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(t, text_ad("A short synthetic message.".into())),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        let v = app.read(cx);
        assert_eq!(v.conversation.messages.len(), 1);
        assert_eq!(v.conversation.messages[0].id, 1 << 20);
        assert_eq!(v.history.read(cx).item_count(), 1);
        assert!(w.find(("sponsored-card", ID as u64)).visible());
        let (viewport, rows) = v
            .sponsored
            .last_measurement
            .as_ref()
            .expect("actual fresh independent ancestor and body paint");
        let (_, body, full) = rows
            .iter()
            .find(|(target, _, _)| *target == t)
            .expect("native body measured");
        assert_eq!(*body, w.find(("sponsored-body", ID as u64)).bounds());
        assert!(
            *full,
            "body must be completely visible: viewport {viewport:?}, body {body:?}"
        );
    });
    let views: Vec<_> = commands(&rx)
        .into_iter()
        .filter_map(|cmd| match cmd {
            Command::Sponsored(C::View { target, permit }) => Some((target, permit.serial())),
            _ => None,
        })
        .collect();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].0, t);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Sponsored(E::ViewDisposition {
                    target: t,
                    serial: views[0].1,
                    dispatched: true,
                }),
                w,
                cx,
            )
        });
    });
    frame(cx, &mut visual);
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::View { .. })))
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    assert!(commands(&rx).iter().any(|c|matches!(c,Command::Sponsored(C::Unbind{chat_id:11,view_generation:1,ui_generation}) if *ui_generation==t.ui_generation)));
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(t, text_ad("Late hidden reply.".into())),
    );
    visual.update(|w, _cx| {
        assert!(w.try_find(("sponsored-card", ID as u64)).is_none());
    });
    assert!(!commands(&rx).iter().any(|c| matches!(
        c,
        Command::Sponsored(C::Bind { .. } | C::View { .. } | C::Refresh { .. })
    )));
}

#[gpui_kit::test]
fn sponsored_tall_partial_and_unsupported_native_rows_never_report(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = setup(cx);
    let t = bind(cx, &app, &mut visual, &rx);
    let handle = visual.update(|w, _| w.window_handle());
    cx.simulate_window_resize(handle, size(px(470.), px(440.)));
    cx.run_until_parked();
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(
            t,
            text_ad("A long fixture body for actual clipping.\n".repeat(40)),
        ),
    );
    visual.update(|w, cx| {
        let v = app.read(cx);
        let (clip, rows) = v
            .sponsored
            .last_measurement
            .as_ref()
            .expect("actual clipped body measurement");
        let (_, body, full) = rows
            .iter()
            .find(|(target, _, _)| *target == t)
            .expect("partial virtual row paint");
        assert!(body.size.height > clip.size.height);
        assert!(!full);
        assert!(w.find(("sponsored-card", ID as u64)).visible());
    });
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::View { .. })))
    );
    receive_feed(cx, &app, &mut visual, feed(t, Content::Unsupported));
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(("sponsored-card", ID as u64)).visible());
        assert!(w.try_find(("sponsored-body", ID as u64)).is_none());
        assert!(w.try_find(("sponsored-action", ID as u64)).is_none());
    });
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::View { .. } | C::Click { .. })))
    );
}

#[gpui_kit::test]
fn sponsored_click_review_requires_exact_confirmation_and_late_close_is_inert(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = setup(cx);
    let t = bind(cx, &app, &mut visual, &rx);
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(t, text_ad("A short synthetic message.".into())),
    );
    let initial = commands(&rx);
    for cmd in initial {
        if let Command::Sponsored(C::View { target, permit }) = cmd {
            visual.update(|w, cx| {
                app.update(cx, |v, cx| {
                    v.receive(
                        Event::Sponsored(E::ViewDisposition {
                            target,
                            serial: permit.serial(),
                            dispatched: true,
                        }),
                        w,
                        cx,
                    )
                });
            });
        }
    }
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("sponsored-action", ID as u64), cx);
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::Click { .. })))
    );
    visual.update(|w, cx| {
        assert!(w.has_active_dialog(cx));
        assert!(w.find("sponsored-review-url").visible());
        assert!(app.read(cx).sponsored.opened_fixture.is_none());
        w.click("confirm-sponsored-link", cx);
    });
    frame(cx, &mut visual);
    let clicks: Vec<_> = commands(&rx)
        .into_iter()
        .filter_map(|c| match c {
            Command::Sponsored(C::Click {
                target,
                serial,
                url,
                ..
            }) => Some((target, serial, url)),
            _ => None,
        })
        .collect();
    assert_eq!(clicks.len(), 1);
    let (actual, serial, url) = clicks.into_iter().next().unwrap();
    assert_eq!(actual, t);
    assert_eq!(url, "https://example.com/sedge-fixture");
    receive_feed(
        cx,
        &app,
        &mut visual,
        E::LinkDisposition {
            target: t,
            serial: serial + 1,
            result: Ok(url.clone()),
        },
    );
    visual.update(|_, cx| assert!(app.read(cx).sponsored.opened_fixture.is_none()));
    receive_feed(
        cx,
        &app,
        &mut visual,
        E::LinkDisposition {
            target: t,
            serial,
            result: Ok(url.clone()),
        },
    );
    visual.update(|w, cx| {
        assert_eq!(
            app.read(cx).sponsored.opened_fixture,
            Some((t, serial, url.clone()))
        );
        assert!(!w.has_active_dialog(cx));
    });
    frame(cx, &mut visual);
    visual.update(|w, cx| {
        w.click(("sponsored-action", ID as u64), cx);
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    visual.update(|w, cx| w.click("confirm-sponsored-link", cx));
    frame(cx, &mut visual);
    let next = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Click {
                target,
                serial,
                url,
                ..
            }) => Some((target, serial, url)),
            _ => None,
        })
        .expect("second deliberate review");
    assert!(next.1 > serial);
    visual.update(|w, cx| w.click("cancel-sponsored-link", cx));
    frame(cx, &mut visual);
    receive_feed(
        cx,
        &app,
        &mut visual,
        E::LinkDisposition {
            target: next.0,
            serial: next.1,
            result: Ok(next.2),
        },
    );
    visual.update(|_, cx| {
        assert_eq!(
            app.read(cx).sponsored.opened_fixture,
            Some((t, serial, url))
        )
    });
}

#[gpui_kit::test]
fn sponsored_revoked_native_binding_retries_only_on_explicit_user_action(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = setup(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Sponsored(E::Scope {
                    chat_id: 11,
                    view_generation: 1,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let (t, permit) = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                permit,
            }) => Some((target(ui_generation), permit)),
            _ => None,
        })
        .expect("foreground native bind");
    assert!(permit.is_live());
    // The actual actor revokes the shared capability on denied binding.
    permit.revoke();
    receive_feed(
        cx,
        &app,
        &mut visual,
        E::Feed {
            chat_id: t.chat_id,
            view_generation: t.view_generation,
            ui_generation: t.ui_generation,
            feed: Err("The visible channel scope changed.".into()),
        },
    );
    frame(cx, &mut visual);
    assert!(!commands(&rx).iter().any(|c| matches!(
        c,
        Command::Sponsored(C::Bind { .. } | C::Refresh { .. } | C::View { .. })
    )));
    visual.update(|w, cx| {
        assert!(w.find("refresh-sponsored").visible());
        w.click("refresh-sponsored", cx);
    });
    frame(cx, &mut visual);
    let retry = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                permit,
            }) => Some((target(ui_generation), permit)),
            _ => None,
        })
        .expect("explicit new exact binding");
    assert!(retry.0.ui_generation > t.ui_generation);
    assert!(retry.1.is_live());
    assert!(!permit.is_live());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        w.render_frame(cx);
    });
    // Synchronous foreground revocation does not depend on draining Unbind.
    assert!(!retry.1.is_live());
}

#[gpui_kit::test]
fn sponsored_binding_revoked_by_actual_member_roster_and_old_results_cannot_open_link(
    cx: &mut TestAppContext,
) {
    sponsored_information_modal(cx, false);
}

#[gpui_kit::test]
fn sponsored_binding_revoked_by_actual_channel_info_and_old_results_cannot_open_link(
    cx: &mut TestAppContext,
) {
    sponsored_information_modal(cx, true);
}

fn sponsored_information_modal(cx: &mut TestAppContext, group_info: bool) {
    use telegram_core::{
        ChatList,
        group_info::Command as G,
        members::{MemberCommand, MemberKind},
    };
    let (app, mut visual, rx) = setup(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, false);
            c.member_kind = Some(MemberKind::Channel);
            c.forum_available = Some(false);
            v.receive(Event::OpenChatDetails(c), w, cx);
            v.receive(
                Event::Sponsored(E::Scope {
                    chat_id: 11,
                    view_generation: 1,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let (ui, lease) = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                permit,
            }) => Some((ui_generation, permit)),
            _ => None,
        })
        .expect("visible channel binding");
    assert!(lease.is_live());
    let t = target(ui);
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(t, text_ad("A synthetic sponsored message.".into())),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(("sponsored-card", ID as u64)).visible());
    });
    let _ = commands(&rx);

    // Actual chat-actions button suspends the binding synchronously; the
    // information modal then replaces that dialog with its own native context.
    visual.update(|w, cx| w.click("chat-actions", cx));
    assert!(!lease.is_live());
    let cmds = commands(&rx);
    assert!(cmds.iter().any(|c| matches!(c,Command::Sponsored(C::Unbind{
        chat_id:11,view_generation:1,ui_generation}) if *ui_generation==ui)));
    let menu_generation = cmds
        .into_iter()
        .find_map(|c| match c {
            Command::InspectChatOrganization {
                chat_id: 11,
                list: ChatList::Main,
                generation,
            } => Some(generation),
            _ => None,
        })
        .expect("actual chat-action review");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation: menu_generation,
                    actions: vec![],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(
            if group_info {
                "open-group-info"
            } else {
                "open-member-overview"
            },
            cx,
        );
        w.render_frame(cx);
        assert!(
            w.find(if group_info {
                "group-info-loading"
            } else {
                "members-loading"
            })
            .visible()
        );
    });
    let g = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Members(MemberCommand::Browse {
                chat_id: 11,
                generation,
            }) if !group_info => Some(generation),
            Command::GroupInfo(G::Browse {
                chat_id: 11,
                generation,
            }) if group_info => Some(generation),
            _ => None,
        })
        .expect("native information modal explicitly opened");
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(
            t,
            text_ad("Stale advertisement from an older binding.".into()),
        ),
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Sponsored(E::LinkDisposition {
                    target: t,
                    serial: 1,
                    result: Ok("https://example.com/sedge-fixture".into()),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(app.read(cx).member_overview.active(), !group_info);
        assert_eq!(app.read(cx).group_info.active(), group_info);
        assert!(app.read(cx).sponsored.opened_fixture.is_none());
        assert!(w.try_find(("sponsored-card", ID as u64)).is_none());
    });
    frame(cx, &mut visual);
    assert!(!commands(&rx).iter().any(|c| matches!(
        c,
        Command::Sponsored(C::Bind { .. } | C::View { .. } | C::Click { .. })
    )));
    visual.update(|w, cx| {
        w.click(
            if group_info {
                "close-group-info"
            } else {
                "members-close"
            },
            cx,
        );
        w.render_frame(cx);
        assert!(!app.read(cx).member_overview.active() && !app.read(cx).group_info.active());
    });
    frame(cx, &mut visual);
    let cmds = commands(&rx);
    assert!(cmds.iter().any(|c| match c {
        Command::Members(MemberCommand::Dismiss {
            chat_id: 11,
            generation,
        }) if !group_info => *generation == g,
        Command::GroupInfo(G::Dismiss {
            chat_id: 11,
            generation,
        }) if group_info => *generation == g,
        _ => false,
    }));
    assert!(cmds.iter().any(|c| matches!(c,Command::Sponsored(C::Bind{
        chat_id:11,view_generation:1,ui_generation,..}) if *ui_generation>ui)));
}

#[gpui_kit::test]
fn same_native_view_reconnect_rebinds_only_new_visible_generation(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = setup(cx);
    let scope = E::Scope {
        chat_id: 11,
        view_generation: 1,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::Sponsored(scope.clone()), w, cx)
        });
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let (old_ui, old_permit) = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                permit,
            }) => Some((ui_generation, permit)),
            _ => None,
        })
        .expect("initial visible binding");
    let old = target(old_ui);
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(old, text_ad("Initial synthetic message.".into())),
    );
    let _ = commands(&rx);
    old_permit.revoke();
    receive_feed(
        cx,
        &app,
        &mut visual,
        E::Feed {
            chat_id: 11,
            view_generation: 1,
            ui_generation: old_ui,
            feed: Err("Synthetic disconnected native scope.".into()),
        },
    );
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::Bind { .. })))
    );
    // Native connection protection has recovered, but the underlying
    // ordinary view generation need not change. Only a new live UI bind
    // can consume the name of that native scope.
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Sponsored(scope), w, cx));
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let (new_ui, new_permit) = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                permit,
            }) => Some((ui_generation, permit)),
            _ => None,
        })
        .expect("fresh visible binding on reconnect");
    assert!(new_ui > old_ui && new_permit.is_live() && !old_permit.is_live());
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(old, text_ad("Old synthetic result.".into())),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(("sponsored-card", ID as u64)).is_none());
    });
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::Sponsored(C::View { .. } | C::Click { .. })))
    );
    let new = target(new_ui);
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(new, text_ad("Reconnected synthetic message.".into())),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(("sponsored-card", ID as u64)).visible());
    });
    assert!(
        commands(&rx)
            .iter()
            .all(|c| !matches!(c,Command::Sponsored(C::View{target,..})if *target!=new))
    );
}

#[gpui_kit::test]
fn actual_global_result_search_suspends_sponsor_and_exact_anchor_never_rebinds(
    cx: &mut TestAppContext,
) {
    use telegram_core::{GlobalSearchDestination as D, GlobalSearchHit};
    let (app, mut visual, rx) = setup(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Sponsored(E::Scope {
                    chat_id: 11,
                    view_generation: 1,
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let (ui, lease) = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 1,
                ui_generation,
                permit,
            }) => Some((ui_generation, permit)),
            _ => None,
        })
        .expect("actual initially visible channel binding");
    let t = target(ui);
    receive_feed(
        cx,
        &app,
        &mut visual,
        feed(t, text_ad("Visible synthetic sponsor.".into())),
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(("sponsored-card", ID as u64)).visible());
    });
    let _ = commands(&rx);
    visual.update(|w, cx| w.click("find-chats", cx));
    assert!(
        !lease.is_live(),
        "ordinary binding revoked synchronously on actual search entry"
    );
    frame(cx, &mut visual);
    assert!(commands(&rx).iter().any(|c|matches!(c,Command::Sponsored(C::Unbind{chat_id:11,view_generation:1,ui_generation})if *ui_generation==ui)));
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("search-mode-messages", cx);
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let cmds = commands(&rx);
    assert!(cmds.iter().any(|c| matches!(c, Command::ClearSearch)));
    assert!(!cmds.iter().any(|c| matches!(
        c,
        Command::Sponsored(C::Bind { .. } | C::View { .. } | C::Click { .. })
    )));
    visual.simulate_input("anchor");
    visual.simulate_keystrokes("enter");
    assert!(
        commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::SearchGlobalMessages { generation: 1, .. }))
    );
    let anchor = 1 << 20;
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut ch = chat(11, false);
            ch.forum_available = Some(false);
            v.receive(
                Event::GlobalMessageSearch {
                    generation: 1,
                    query: "anchor".into(),
                    hits: vec![GlobalSearchHit {
                        chat_id: 11,
                        message_id: anchor,
                        chat_title: ch.title.clone(),
                        sender: "Synthetic".into(),
                        timestamp: 1_798_688_000,
                        outgoing: false,
                        preview: "Actual ordinary result".into(),
                        destination: D::Message,
                    }],
                    chats: vec![ch],
                    next_offset: String::new(),
                    limited: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::Sponsored(feed(t, text_ad("Stale hidden ad.".into()))),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find(format!("global-result-11-{anchor}")).visible());
        assert!(w.try_find(("sponsored-card", ID as u64)).is_none());
    });
    frame(cx, &mut visual);
    assert!(!commands(&rx).iter().any(|c| matches!(
        c,
        Command::Sponsored(C::Bind { .. } | C::View { .. } | C::Click { .. })
            | Command::ReadReceipts(_)
    )));
    visual.update(|w, cx| w.click(format!("global-result-11-{anchor}"), cx));
    let opened = commands(&rx);
    assert!(opened.iter().any(|c|matches!(c,Command::OpenGlobalSearchResult{generation:1,chat_id:11,message_id,destination:D::Message}if *message_id==anchor)));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            // Even a hypothetical higher stale channel capability cannot
            // bind while explicit global history is pending/anchored.
            v.receive(
                Event::Sponsored(E::Scope {
                    chat_id: 11,
                    view_generation: 2,
                }),
                w,
                cx,
            );
            let mut row = message();
            row.id = anchor;
            row.chat_id = 11;
            row.channel_post = true;
            row.outgoing = false;
            row.text = "Actual native history anchor".into();
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![row],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: anchor,
                },
                w,
                cx,
            );
            v.receive(
                Event::MessageAnchor {
                    chat_id: 11,
                    message_id: anchor,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(
            app.read(cx)
                .discovery
                .location
                .is_some_and(|l| l.global && l.reached)
        );
        assert!(w.try_find(("sponsored-card", ID as u64)).is_none());
    });
    frame(cx, &mut visual);
    assert!(!commands(&rx).iter().any(|c| matches!(
        c,
        Command::Sponsored(C::Bind { .. } | C::View { .. } | C::Click { .. })
            | Command::ReadReceipts(_)
    )));
    visual.update(|w, cx| w.click("return-latest", cx));
    assert!(
        commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::OpenChat(11)))
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Sponsored(E::Scope {
                    chat_id: 11,
                    view_generation: 3,
                }),
                w,
                cx,
            );
            let mut row = message();
            row.id = 3 << 20;
            row.chat_id = 11;
            row.channel_post = true;
            row.outgoing = false;
            row.text = "Latest ordinary post".into();
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![row],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            );
            v.receive(
                Event::HistorySettled {
                    chat_id: 11,
                    from_message_id: 0,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    let rebound = commands(&rx)
        .into_iter()
        .find_map(|c| match c {
            Command::Sponsored(C::Bind {
                chat_id: 11,
                view_generation: 3,
                ui_generation,
                permit,
            }) => Some((ui_generation, permit)),
            _ => None,
        })
        .expect("only actual latest ordinary surface may bind new native generation");
    assert!(rebound.0 > ui && rebound.1.is_live());
}
