//! Real GPUI controls with synthetic native profile events only.
use super::{
    active,
    settings_ui_tests::{fixture_devices, fixture_profile},
};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    self_profile::{Command as C, Event as E, Field, Outcome, Snapshot, Value},
    settings::{SettingsCommand as S, SettingsEvent as SE},
};
fn start(
    cx: &mut TestAppContext,
) -> (
    Entity<super::Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retained chat draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.show_settings(w, cx));
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Profile {
                    generation: 1,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            )
        });
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Devices {
                    generation: 1,
                    result: Ok(fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::BusinessBot {
                    generation: 1,
                    result: Ok(None),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    (app, visual, rx)
}
fn ready(serial: u64, value: Value, limit: Option<u32>) -> Event {
    Event::Settings(SE::SelfProfile {
        generation: 1,
        event: E::Ready {
            serial,
            field: value.field(),
            result: Ok(Snapshot {
                owner: 55,
                value,
                bio_limit: limit,
            }),
        },
    })
}
fn settled(serial: u64, outcome: Outcome) -> Event {
    Event::Settings(SE::SelfProfile {
        generation: 1,
        event: E::Settled { serial, outcome },
    })
}
fn old_name() -> Value {
    Value::Name {
        first: "Linden".into(),
        last: "Test".into(),
    }
}
#[gpui_kit::test]
fn explicit_name_edit_review_and_verified_result_never_sends_from_enter(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = start(cx);
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| {
        assert!(w.find("edit-own-name").visible());
        w.click("edit-own-name", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 1,
                field: Field::Name
            }
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(ready(1, old_name(), None), w, cx));
        w.render_frame(cx);
        assert!(w.find("profile-first-name").visible());
        assert_eq!(w.find("review-profile-change").disabled(), Some(true));
        w.click("profile-first-name", cx);
    });
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("River");
    visual.simulate_keystrokes("enter");
    assert!(
        rx.try_recv().is_err(),
        "Enter in a profile field never submits"
    );
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("review-profile-change").disabled(), Some(true));
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        assert!(w.find("confirm-profile-change").visible());
        let actual = super::PaintedTree::capture(w, cx);
        let button = actual.named("Button", "Save to Telegram");
        actual.has_action(button, "Click");
        actual.has_action(button, "Focus");
        assert!(actual.lacks_name("Button", "Review change"));
    });
    assert!(rx.try_recv().is_err(), "before/after review is local only");
    visual.update(|w, cx| {
        w.click("revise-profile-change", cx);
        w.render_frame(cx);
        assert!(w.find("profile-first-name").visible());
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        w.click("confirm-profile-change", cx);
        w.render_frame(cx);
        assert!(w.try_find("close-profile-editor").is_none());
        assert_eq!(w.find("back-settings").disabled(), Some(true));
    });
    let desired = Value::Name {
        first: "River".into(),
        last: "Test".into(),
    };
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{generation:1,action:C::Confirm{serial:1,base,desired:d}}))if base.owner==55&&base.value==old_name()&&d==desired)
    );
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        let mut p = fixture_profile();
        p.name = "River Test".into();
        app.update(cx, |v, cx| {
            v.receive(
                Event::Settings(SE::Profile {
                    generation: 1,
                    result: Ok(p),
                }),
                w,
                cx,
            );
            v.receive(settled(1, Outcome::Verified(desired.clone())), w, cx);
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
        assert!(w.find("edit-own-name").visible());
        w.click("back-settings", cx);
        w.render_frame(cx);
        assert_eq!(
            app.read(cx).composer.read(cx).value().as_ref(),
            "Retained chat draft"
        );
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Dismiss { generation: 1 }))
    ));
    assert!(rx.try_recv().is_err());
}
#[gpui_kit::test]
fn bio_dynamic_limit_explicit_empty_change_uncertain_result_and_stale_read(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = start(cx);
    visual.update(|w, cx| {
        w.click("edit-own-bio", cx);
        w.render_frame(cx);
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 1,
                field: Field::Bio
            }
        }))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Cancel { serial: 1 }
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(ready(1, Value::Bio("Stale".into()), Some(1)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.try_find("profile-bio").is_none());
        w.click("edit-own-bio", cx);
        app.update(cx, |v, cx| {
            v.receive(ready(2, Value::Bio("X".into()), Some(1)), w, cx)
        });
        w.render_frame(cx);
        assert!(w.find("profile-bio").visible());
        w.click("profile-bio", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 2,
                field: Field::Bio
            }
        }))
    ));
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input("Too long");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("review-profile-change").disabled(), Some(true));
    });
    assert!(rx.try_recv().is_err());
    visual.simulate_keystrokes("ctrl-a backspace");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("review-profile-change").disabled(), Some(true));
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        w.click("confirm-profile-change", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{generation:1,action:C::Confirm{serial:2,base,desired:Value::Bio(t)}}))if base.bio_limit==Some(1)&&base.value==Value::Bio("X".into())&&t.is_empty())
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                settled(1, Outcome::Verified(Value::Bio("Stale".into()))),
                w,
                cx,
            );
            v.receive(
                settled(
                    2,
                    Outcome::Unverified("Fixture: unknown; refresh before another change".into()),
                ),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert!(w.find("profile-change-result").visible());
        w.click("close-profile-editor", cx);
        w.render_frame(cx);
        assert!(w.find("edit-own-bio").visible());
        assert_eq!(w.find("edit-own-bio").disabled(), Some(true));
        assert_ne!(w.find("refresh-settings").disabled(), Some(true));
    });
    assert!(
        rx.try_recv().is_err(),
        "unknown profile outcome never retries"
    );
}

#[gpui_kit::test]
fn own_profile_waits_for_exact_offscreen_download_settlement(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::Messages {
                    chat_id: 11,
                    messages: vec![super::media_message(1, false, false)],
                    replace: true,
                    has_more: false,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click(("media-action", 1u64), cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::DownloadMedia {
            chat_id: 11,
            message_id: 1,
            file_id: 42,
            generation: 1
        })
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.show_settings(w, cx);
            v.receive(
                Event::Settings(SE::Profile {
                    generation: 1,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Devices {
                    generation: 1,
                    result: Ok(fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::BusinessBot {
                    generation: 1,
                    result: Ok(None),
                }),
                w,
                cx,
            );
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 12,
                    message_id: 1,
                    file_id: 42,
                    generation: 1,
                },
                w,
                cx,
            );
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 42,
                    generation: 2,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        assert!(w.try_find("profile-first-name").is_none());
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        // The source row is not mounted in Settings, and no replacement
        // message or local path is needed to settle the exact actor owner.
        app.update(cx, |v, cx| {
            v.receive(
                Event::MediaDownloadSettled {
                    chat_id: 11,
                    message_id: 1,
                    file_id: 42,
                    generation: 1,
                },
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert_ne!(w.find("edit-own-name").disabled(), Some(true));
        w.click("edit-own-name", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 1,
                field: Field::Name
            }
        }))
    ));
    assert!(rx.try_recv().is_err());
}

#[cfg(all(unix, feature = "native-video"))]
#[gpui_kit::test]
fn own_profile_waits_for_exact_offscreen_video_terminal_without_overwriting_ordinary_draft(
    cx: &mut TestAppContext,
) {
    use super::video_upload_ui_tests::Clip;
    use telegram_core::video_upload::{Command as V, Event as VE, Outcome as VO};
    let clip = Clip::new();
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retained ordinary draft");
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            let mut chat = super::chat(11, true);
            chat.can_send_video = Some(true);
            v.receive(Event::OpenChatDetails(chat), w, cx);
            v.review_video_fixture(11, clip.path.clone(), w, cx)
                .unwrap();
        });
        w.render_frame(cx);
    });
    let Ok(Command::VideoUpload(V::Review {
        chat_id: 11,
        generation,
        permit,
        ..
    })) = rx.try_recv()
    else {
        panic!("reviewed real fixture")
    };
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::VideoUpload(VE::Ready {
                    chat_id: 11,
                    generation,
                    result: Ok(91),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        w.click("send-video", cx);
        w.render_frame(cx);
        app.update(cx, |v, cx| {
            v.show_settings(w, cx);
            v.receive(
                Event::Settings(SE::Profile {
                    generation: 1,
                    result: Ok(fixture_profile()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::Devices {
                    generation: 1,
                    result: Ok(fixture_devices()),
                }),
                w,
                cx,
            );
            v.receive(
                Event::Settings(SE::BusinessBot {
                    generation: 1,
                    result: Ok(None),
                }),
                w,
                cx,
            );
            v.receive(
                Event::VideoUpload(VE::Result {
                    chat_id: 11,
                    generation,
                    token: 92,
                    outcome: VO::Sent,
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        assert!(!permit.is_allowed());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Confirm{chat_id:11,generation:g,token:91,..}))if g==generation)
    );
    assert!(
        matches!(rx.try_recv(),Ok(Command::VideoUpload(V::Cancel{chat_id:11,generation:g}))if g==generation)
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::Browse { generation: 1 }))
    ));
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::VideoUpload(VE::Result {
                    chat_id: 11,
                    generation,
                    token: 91,
                    outcome: VO::Unverified("Native result unavailable".into()),
                }),
                w,
                cx,
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find("edit-own-name").disabled(), Some(true));
        app.update(cx, |v, cx| {
            v.receive(
                Event::VideoUpload(VE::Result {
                    chat_id: 11,
                    generation,
                    token: 91,
                    outcome: VO::Sent,
                }),
                w,
                cx,
            );
            assert_eq!(v.conversation.draft(11), "Retained ordinary draft");
        });
        w.render_frame(cx);
        assert_ne!(w.find("edit-own-name").disabled(), Some(true));
        w.click("edit-own-name", cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            generation: 1,
            action: C::Begin {
                serial: 1,
                field: Field::Name
            }
        }))
    ));
    assert!(rx.try_recv().is_err());
}

#[gpui_kit::test]
fn own_username_checks_only_on_click_before_before_after_review(cx: &mut TestAppContext) {
    let (app, mut visual, rx) = start(cx);
    visual.update(|w, cx| {
        w.click("edit-own-username", cx);
        w.render_frame(cx);
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Settings(S::SelfProfile {
            action: C::Begin {
                field: Field::Username,
                ..
            },
            ..
        }))
    ));
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(ready(1, Value::Username(String::new()), None), w, cx)
        });
        w.render_frame(cx);
        w.click("profile-username", cx);
    });
    visual.simulate_input("sample_user");
    visual.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        w.render_frame(cx);
        w.click("review-profile-change", cx);
        w.render_frame(cx);
        assert!(w.try_find("confirm-profile-change").is_none());
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{action:C::CheckUsername{serial:1,base,candidate},..})) if base.value==Value::Username(String::new()) && candidate=="sample_user")
    );
    visual.update(|w, cx| {
        let checked = |name: &str| {
            Event::Settings(SE::SelfProfile {
                generation: 1,
                event: E::UsernameChecked {
                    serial: 1,
                    candidate: name.to_string(),
                    result: Ok(()),
                },
            })
        };
        app.update(cx, |v, cx| v.receive(checked("wrong_user"), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("confirm-profile-change").is_none());
        app.update(cx, |v, cx| v.receive(checked("sample_user"), w, cx));
        w.render_frame(cx);
        assert!(w.find("confirm-profile-change").visible());
    });
    assert!(
        rx.try_recv().is_err(),
        "positive availability is not a request to save"
    );
    visual.update(|w, cx| {
        w.click("confirm-profile-change", cx);
        w.render_frame(cx);
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::Settings(S::SelfProfile{action:C::Confirm{serial:1,desired:Value::Username(s),..},..})) if s=="sample_user")
    );
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[path = "self_photo_ui_tests.rs"]
mod self_photo_ui_tests;

#[cfg(unix)]
#[path = "self_photo_visual.rs"]
mod self_photo_visual;

#[path = "self_birthday_ui_tests.rs"]
mod self_birthday_ui_tests;
#[path = "self_birthday_visual.rs"]
mod self_birthday_visual;
