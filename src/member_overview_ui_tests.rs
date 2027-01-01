//! Actual contextual GPUI controls over isolated fixture transport. No account.
use super::{Desktop, PaintedTree, active, chat};
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, component::WindowExt as _, test::TestWindowExt as _,
};
use telegram_core::{
    AuthStage, ChatList, Command, Event,
    members::{MemberCommand as C, MemberEvent as E, MemberKind as K, MemberRole as R, MemberRow},
};

pub(super) fn rows() -> Vec<MemberRow> {
    vec![
        MemberRow {
            name: "Ada Fixture".into(),
            role: R::Owner,
            bot: false,
            is_self: false,
        },
        MemberRow {
            name: "Mira Fixture".into(),
            role: R::Administrator,
            bot: false,
            is_self: true,
        },
        MemberRow {
            name: "Welcome Bot".into(),
            role: R::Member,
            bot: true,
            is_self: false,
        },
        MemberRow {
            name: "Robin Fixture".into(),
            role: R::Member,
            bot: false,
            is_self: false,
        },
        MemberRow {
            name: "Nora Fixture".into(),
            role: R::Restricted,
            bot: false,
            is_self: false,
        },
    ]
}
pub(super) fn page(g: u64, kind: K, mut rows: Vec<MemberRow>, limited: bool, more: bool) -> Event {
    if limited {
        rows.retain(|r| matches!(r.role, R::Owner | R::Administrator) || r.bot);
        rows.iter_mut().for_each(|r| r.is_self = false);
    }
    let loaded = rows.len();
    Event::Members(E::Page {
        chat_id: 11,
        generation: g,
        kind,
        count: Some(320),
        rows,
        loaded,
        unavailable: 0,
        limited,
        more,
        capped: false,
    })
}
fn open_actions(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    kind: Option<K>,
) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut c = chat(11, true);
            c.member_kind = kind;
            c.title = "Community Fixture".into();
            v.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("chat-actions", cx);
    });
    let Ok(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation,
    }) = rx.try_recv()
    else {
        panic!("chat actions")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::ChatOrganization {
                    chat_id: 11,
                    list: ChatList::Main,
                    generation,
                    actions: vec![],
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(w.try_find("open-member-overview").is_some(), kind.is_some());
    });
}
pub(super) fn open_members(
    app: &Entity<Desktop>,
    visual: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
    kind: K,
) -> u64 {
    open_actions(app, visual, rx, Some(kind));
    visual.update(|w, cx| w.click("open-member-overview", cx));
    let Ok(Command::Members(C::Browse {
        chat_id: 11,
        generation,
    })) = rx.try_recv()
    else {
        panic!("exact explicit member overview")
    };
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("members-loading").visible());
        assert!(w.try_find(("member-row", 0u64)).is_none());
    });
    generation
}
#[gpui_kit::test]
fn read_only_member_controls_page_refresh_and_dismiss_match_exact_generation(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_input("retained draft");
    open_actions(&app, &mut visual, &rx, None);
    visual.update(|w, cx| w.close_dialog(cx));
    assert!(rx.try_recv().is_err());
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(460.), gpui_kit::px(620.)));
    let g = open_members(&app, &mut visual, &rx, K::Supergroup);
    visual.update(|_, cx| {
        app.update(cx, |v, cx| {
            assert!(!v.command(
                Command::SendText {
                    chat_id: 11,
                    text: "hidden composer".into()
                },
                cx
            ));
            assert!(!v.command(
                Command::Thread(telegram_core::thread::ThreadCommand::Open {
                    source: telegram_core::thread::ThreadSource {
                        chat_id: 11,
                        message_id: 1
                    },
                    generation: 1
                }),
                cx
            ));
            assert!(!v.command(
                Command::Forum(telegram_core::forum::ForumCommand::Browse {
                    chat_id: 11,
                    generation: 1,
                    query: String::new()
                }),
                cx
            ));
            assert!(!v.command(
                Command::Voice(telegram_core::voice::Intent::Check {
                    chat_id: 11,
                    generation: 1
                }),
                cx
            ));
            assert!(!v.command(
                Command::RequestTextDelivery {
                    chat_id: 11,
                    generation: 1
                },
                cx
            ));
            assert!(!v.command(
                Command::RequestScheduledMessages {
                    chat_id: 11,
                    generation: 1
                },
                cx
            ));
        })
    });
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "opening member overview never implicitly pages or opens a user"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g + 1, K::Supergroup, rows(), false, true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("member-row", 0u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(page(g, K::Supergroup, rows(), false, true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("member-row", 0u64)).visible());
        let tree = PaintedTree::capture(w, cx);
        let list = tree.named("List", "Visible members");
        let entries = tree.descendants(list);
        for label in [
            "Ada Fixture, Owner",
            "Mira Fixture, Administrator · You",
            "Welcome Bot, Member · Bot",
        ] {
            let item = tree.named("ListItem", label);
            assert!(entries.contains(&item));
            assert!(
                tree.node(item)["aria"]["on_action"]
                    .as_array()
                    .is_none_or(|actions| !actions.iter().any(|action| matches!(
                        action.as_str(),
                        Some("Click" | "Default" | "ShowContextMenu")
                    ))),
                "member rows have no hidden actions"
            );
        }
        assert!(w.find("members-more").visible());
        w.click("members-more", cx);
        w.render_frame(cx);
        assert!(w.find("members-loading").visible());
        assert_eq!(w.find("members-more").disabled(), Some(true));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Members(C::More{chat_id:11,generation}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Members(E::Unavailable {
                    chat_id: 11,
                    generation: g,
                    reason: "Telegram changed member-list permission.".into(),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("members-unavailable").visible());
        assert!(w.try_find(("member-row", 0u64)).is_none());
        let tree = PaintedTree::capture(w, cx);
        assert!(tree.lacks_name("List", "Visible members"));
        assert!(tree.lacks_text("Ada Fixture"));
        assert_eq!(
            tree.label_values("Telegram changed member-list permission."),
            1
        );
        w.click("members-refresh", cx);
    });
    let Ok(Command::Members(C::Browse {
        chat_id: 11,
        generation: g2,
    })) = rx.try_recv()
    else {
        panic!("explicit refresh")
    };
    assert!(g2 > g);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(page(g, K::Supergroup, rows(), false, true), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find(("member-row", 0u64)).is_none());
        app.update(cx, |v, cx| {
            v.receive(page(g2, K::Supergroup, rows(), true, false), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find(("member-row", 0u64)).visible());
        assert!(w.try_find("members-more").is_none());
        let tree = PaintedTree::capture(w, cx);
        assert!(tree.lacks_text("Robin Fixture"));
        assert!(tree.lacks_text("Nora Fixture"));
        assert!(tree.lacks_name("ListItem", "Mira Fixture, Administrator · You"));
        let _ = tree.named("ListItem", "Mira Fixture, Administrator");
        // Rows are plain display elements. Clicking one has no chat action.
        w.click(("member-row", 0u64), cx);
        w.click("members-close", cx);
        w.render_frame(cx);
        assert!(!w.has_active_dialog(cx));
        app.update(cx, |v, cx| {
            assert_eq!(v.composer.read(cx).value().as_ref(), "retained draft")
        });
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Members(C::Dismiss{chat_id:11,generation}))if generation==g2)
    );
    assert!(
        rx.try_recv().is_err(),
        "no member selection, invite, message or export"
    );
}
#[gpui_kit::test]
fn channel_unavailable_and_auth_quarantine_never_show_late_rows(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_accessibility_activation();
    let g = open_members(&app, &mut visual, &rx, K::Channel);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Members(E::Unavailable {
                    chat_id: 11,
                    generation: g,
                    reason: "Telegram permits the subscriber list only to channel administrators."
                        .into(),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("members-unavailable").visible());
        assert!(w.try_find(("member-row", 0u64)).is_none());
        assert!(w.try_find("members-more").is_none());
        w.click("members-refresh", cx);
    });
    let Ok(Command::Members(C::Browse {
        chat_id: 11,
        generation: g2,
    })) = rx.try_recv()
    else {
        panic!("refresh")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Auth(AuthStage::Unsupported("Account changed".into())),
                w,
                cx,
            );
            v.receive(page(g2, K::Channel, rows(), false, true), w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find(("member-row", 0u64)).is_none());
        assert!(!w.has_active_dialog(cx));
        assert!(!app.read(cx).member_overview.active());
        let tree = PaintedTree::capture(w, cx);
        assert!(tree.lacks_name("List", "Visible subscribers"));
        assert!(tree.lacks_text("Ada Fixture"));
    });
}

#[cfg(unix)]
#[gpui_kit::test]
fn member_overview_blocks_static_sticker_view_and_hidden_media_commands(cx: &mut TestAppContext) {
    use crate::{attachments::MediaTarget, photo_viewer::fixtures::StickerFixture};
    let sticker = StickerFixture::new();
    let (app, mut visual, rx) = active(cx);
    let target = MediaTarget {
        chat: 11,
        message: 1,
        file: 62,
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![sticker.message(1, true, true, "stickerFormatWebp")],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find(("view-sticker", 1u64)).visible());
    });
    let g = open_members(&app, &mut visual, &rx, K::Supergroup);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            assert!(v.member_overview.active());
            v.view_sticker(target, w, cx);
            assert!(!v.photo_viewer.viewing());
            assert!(!v.command(
                Command::DownloadMedia {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 62,
                    generation: 1
                },
                cx
            ));
        });
        w.render_frame(cx);
        assert!(w.try_find("downloaded-sticker").is_none());
        assert!(w.find("members-loading").visible());
        assert!(
            rx.try_recv().is_err(),
            "A hidden viewer cannot dispatch download or other actions"
        );
        app.update(cx, |v, cx| v.close_member_overview(w, cx));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Members(C::Dismiss{chat_id:11,generation}))if generation==g)
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click(("view-sticker", 1u64), cx);
    });
    cx.run_until_parked();
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(app.read(cx).photo_viewer.ready());
        assert!(w.find("downloaded-sticker").visible());
        assert!(app.read(cx).member_overview_available(11, cx).is_none());
    });
    assert!(
        rx.try_recv().is_err(),
        "Only explicit local decode after member dismissal"
    );
}
