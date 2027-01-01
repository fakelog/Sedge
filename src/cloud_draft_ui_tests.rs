//! Actual GPUI review/copy; no real account, transport or draft publication.
use super::{Desktop, active, chat};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, px, size, test::TestWindowExt as _};
use telegram_core::{
    ChatList, Command, Event,
    cloud_draft::{Command as C, Event as E, Permit, TextDraft},
    drafts::{DraftEvent, DraftSnapshot, DraftText},
};
pub(super) fn native(text: &str) -> TextDraft {
    TextDraft {
        text: text.into(),
        date: 1709251200,
        previews_disabled: false,
    }
}
pub(super) fn status(values: Vec<(telegram_core::forum::ConversationKey, DraftText)>) -> Event {
    Event::PrivateDrafts(DraftEvent::Status {
        generation: 0,
        result: Ok(DraftSnapshot {
            enabled: !values.is_empty(),
            values,
        }),
    })
}
fn open(
    app: &Entity<Desktop>,
    v: &mut VisualTestContext,
    rx: &async_channel::Receiver<Command>,
) -> (u64, Permit) {
    v.update(|w, _| w.activate_window());
    v.simulate_accessibility_activation();
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            let mut c = chat(11, true);
            c.can_send_reviewed_basic = true;
            c.title = "Design fixture".into();
            ui.receive(Event::OpenChatDetails(c), w, cx);
        });
        w.render_frame(cx);
        w.click("chat-actions", cx);
        w.render_frame(cx);
    });
    let Ok(Command::InspectChatOrganization {
        chat_id: 11,
        list: ChatList::Main,
        generation,
    }) = rx.try_recv()
    else {
        panic!("chat actions")
    };
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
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
        assert!(w.find("view-cloud-draft").visible());
        w.click("view-cloud-draft", cx);
        w.render_frame(cx);
    });
    let Ok(Command::CloudDraft(C::Review {
        chat: 11,
        generation,
        permit,
    })) = rx.try_recv()
    else {
        panic!("explicit native draft review")
    };
    assert!(permit.active());
    assert!(rx.try_recv().is_err());
    (generation, permit)
}
fn preview(app: &Entity<Desktop>, v: &mut VisualTestContext, g: u64, draft: TextDraft) {
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::CloudDraft(E::Ready {
                    chat: 11,
                    generation: g,
                    draft: Some(draft),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
    });
}
#[gpui_kit::test]
fn native_cloud_draft_ui_review_then_copy_only_into_empty_local_composer(cx: &mut TestAppContext) {
    let (app, mut v, rx) = active(cx);
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::PrivateDrafts(DraftEvent::Status {
                    generation: 0,
                    result: Ok(DraftSnapshot {
                        enabled: true,
                        values: vec![],
                    }),
                }),
                w,
                cx,
            )
        })
    });
    let (g, p) = open(&app, &mut v, &rx);
    let d = native("Synthetic line one\nline two 🙂");
    preview(&app, &mut v, g, d.clone());
    v.update(|w, cx| {
        assert!(w.find("cloud-draft-text").visible());
        assert_eq!(app.read(cx).composer.read(cx).value(), "");
        assert_eq!(app.read(cx).conversation.draft(11), "");
        assert_ne!(w.find("copy-cloud-draft").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        w.click("copy-cloud-draft", cx);
        w.render_frame(cx);
        assert!(w.try_find("copy-cloud-draft").is_none());
        assert_eq!(app.read(cx).composer.read(cx).value(), "");
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Copy{chat:11,generation,..}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        app.update(cx, |ui, cx| {
            ui.receive(
                Event::CloudDraft(E::Copy {
                    chat: 11,
                    generation: g,
                    draft: d.clone(),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            d.text.as_str()
        );
        assert_eq!(app.read(cx).conversation.draft(11), d.text);
        assert!(w.try_find("copy-cloud-draft").is_none());
    });
    assert!(!p.active());
    assert!(
        matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Dismiss{generation}))if generation==g)
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert!(
        rx.try_recv().is_err(),
        "no native send, cloud write, typing, view, or private retention from copy"
    );
}
#[gpui_kit::test]
fn native_cloud_draft_ui_never_overwrites_visible_local_or_retained_device_copy(
    cx: &mut TestAppContext,
) {
    for saved in [false, true] {
        let (app, mut v, rx) = active(cx);
        let values = if saved {
            vec![(
                crate::private_drafts::chat_key(11),
                DraftText {
                    text: "Earlier device draft".into(),
                    spans: vec![],
                },
            )]
        } else {
            vec![]
        };
        v.update(|w, cx| app.update(cx, |ui, cx| ui.receive(status(values), w, cx)));
        if !saved {
            v.simulate_input("Current local draft");
        }
        let (g, p) = open(&app, &mut v, &rx);
        let text = native("Native draft should not replace anything");
        preview(&app, &mut v, g, text.clone());
        v.update(|w, cx| {
            assert_eq!(w.find("copy-cloud-draft").disabled(), Some(true));
            w.click("close-cloud-draft", cx);
            w.render_frame(cx);
            if !saved {
                assert_eq!(app.read(cx).conversation.draft(11), "Current local draft");
            } else {
                assert!(
                    app.read(cx)
                        .draft_notice_visible(crate::private_drafts::chat_key(11))
                );
            }
        });
        assert!(!p.active());
        assert!(
            matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Dismiss{generation}))if generation==g)
        );
        assert!(rx.try_recv().is_err());
    }
}
#[gpui_kit::test]
fn native_cloud_draft_ui_late_copy_cannot_replace_changed_revision_or_revoked_review(
    cx: &mut TestAppContext,
) {
    for changed in [true, false] {
        let (app, mut v, rx) = active(cx);
        v.update(|w, cx| app.update(cx, |ui, cx| ui.receive(status(vec![]), w, cx)));
        let (g, p) = open(&app, &mut v, &rx);
        let d = native("Reviewed old native text");
        preview(&app, &mut v, g, d.clone());
        v.update(|w, cx| {
            w.click("copy-cloud-draft", cx);
            w.render_frame(cx);
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::CloudDraft(C::Copy { .. }))
        ));
        if !changed {
            p.revoke();
        }
        v.update(|w, cx| {
            app.update(cx, |ui, cx| {
                if changed {
                    ui.conversation.record_edit(11, "New local draft".into());
                    ui.sync_composer(11, w, cx);
                }
                ui.receive(
                    Event::CloudDraft(E::Copy {
                        chat: 11,
                        generation: g,
                        draft: d,
                    }),
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
            assert_eq!(
                app.read(cx).conversation.draft(11),
                if changed { "New local draft" } else { "" }
            );
            assert!(w.try_find("copy-cloud-draft").is_none());
        });
        assert!(
            matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Dismiss{generation}))if generation==g)
        );
        assert!(rx.try_recv().is_err());
    }
}
#[gpui_kit::test]
fn compact_large_cloud_draft_review_keeps_text_region_and_copy_controls_inside_window(
    cx: &mut TestAppContext,
) {
    let (app, mut v, rx) = active(cx);
    v.update(|w, cx| {
        w.activate_window();
        crate::theme::InterfaceScale::Large.apply(cx);
        app.update(cx, |ui, cx| ui.receive(status(vec![]), w, cx));
    });
    cx.run_until_parked();
    v.simulate_resize(size(px(460.), px(620.)));
    v.simulate_accessibility_activation();
    let (g, p) = open(&app, &mut v, &rx);
    let d = native(
        &(1..=20)
            .map(|i| format!("Synthetic draft row {i}: longer review text"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let full = d.text.clone();
    preview(&app, &mut v, g, d);
    v.update(|w, cx| {
        let preview = app.read(cx).cloud_draft_preview_fixture().unwrap();
        preview.update(cx, |s, cx| s.focus(w, cx));
        assert_eq!(preview.read(cx).value().as_ref(), full.as_str());
    });
    v.simulate_keystrokes("ctrl-end");
    v.simulate_input("must not edit preview");
    v.update(|w, cx| {
        w.render_frame(cx);
        let preview = app.read(cx).cloud_draft_preview_fixture().unwrap();
        assert_eq!(preview.read(cx).value().as_ref(), full.as_str());
        assert_eq!(preview.read(cx).selected_range().end, full.len());
    });
    assert!(rx.try_recv().is_err());
    v.update(|w, cx| {
        for id in ["cloud-draft-text", "copy-cloud-draft", "close-cloud-draft"] {
            let b = w.find(id).bounds();
            assert!(
                b.origin.x >= px(0.)
                    && b.origin.y >= px(0.)
                    && b.right() <= px(460.)
                    && b.bottom() <= px(620.),
                "{id}: {b:?}"
            );
        }
        w.click("close-cloud-draft", cx);
        w.render_frame(cx);
    });
    assert!(!p.active());
    assert!(
        matches!(rx.try_recv(),Ok(Command::CloudDraft(C::Dismiss{generation}))if generation==g)
    );
    assert!(rx.try_recv().is_err());
}
