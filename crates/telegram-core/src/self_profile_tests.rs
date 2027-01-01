use super::*;
use crate::{
    self_profile::{Command as C, Event as E, Field, Outcome, Snapshot, Value as P},
    settings::{SettingsCommand as S, SettingsEvent as SE},
};
use std::time::{Duration, Instant};
fn own(id: i64, first: &str, last: &str) -> Value {
    json!({"@type":"user","id":id,"type":{"@type":"userTypeRegular"},"first_name":first,"last_name":last,"phone_number":"12345678"})
}
fn full(text: &str) -> Value {
    json!({"@type":"userFullInfo","bio":{"@type":"formattedText","text":text,"entities":[]}})
}
fn max(n: i64) -> Value {
    json!({"@type":"optionValueInteger","value":n.to_string()})
}
fn identity(s: &mut State, id: i64) {
    s.consume(json!({"@type":"updateOption","name":"my_id","value":max(id)}))
}
fn opened(with_owner: bool) -> State {
    let mut s = ready();
    if with_owner {
        identity(&mut s, 55);
    }
    s.requests.clear();
    s.command(Command::Settings(S::Browse { generation: 1 }));
    reply(&mut s, "getMe", own(55, "Old", "Name"));
    reply(
        &mut s,
        "getActiveSessions",
        json!({"@type":"sessions","sessions":[],"inactive_session_ttl_days":30}),
    );
    reply(
        &mut s,
        "getBusinessConnectedBot",
        json!({"@type":"error","code":404}),
    );
    s.events.clear();
    s
}
fn cmd(s: &mut State, action: C) {
    s.command(Command::Settings(S::SelfProfile {
        generation: 1,
        action,
    }));
}
fn begin_name(s: &mut State, serial: u64) -> Snapshot {
    cmd(
        s,
        C::Begin {
            serial,
            field: Field::Name,
        },
    );
    reply(s, "getMe", own(55, "Old", "Name"));
    snapshot(s)
}
fn snapshot(s: &State) -> Snapshot {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::SelfProfile {
                event: E::Ready { result: Ok(p), .. },
                ..
            }) => Some(p.clone()),
            _ => None,
        })
        .unwrap()
}
fn outcome(s: &State) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Settings(SE::SelfProfile {
            event: E::Settled { outcome, .. },
            ..
        }) => Some(outcome),
        _ => None,
    })
}
fn replacement() -> P {
    P::Name {
        first: "New".into(),
        last: "Name".into(),
    }
}
fn preflight(s: &mut State) -> Snapshot {
    let base = begin_name(s, 1);
    cmd(
        s,
        C::Confirm {
            serial: 1,
            base: base.clone(),
            desired: replacement(),
        },
    );
    reply(s, "getMe", own(55, "Old", "Name"));
    base
}
fn mutations(s: &State) -> usize {
    s.requests
        .iter()
        .filter(|r| matches!(kind(r), "setName" | "setBio" | "setUsername"))
        .count()
}
#[test]
fn name_requires_explicit_review_wire_ack_and_exact_native_projection() {
    let mut s = opened(true);
    let base = begin_name(&mut s, 1);
    assert_eq!(base.owner, 55);
    assert_eq!(mutations(&s), 0);
    cmd(
        &mut s,
        C::Confirm {
            serial: 1,
            base,
            desired: replacement(),
        },
    );
    assert_eq!(mutations(&s), 0);
    // Unrelated own-user status and another user's name aren't conflicts.
    s.consume(json!({"@type":"updateUser","user":own(56,"Other","Person")}));
    reply(&mut s, "getMe", own(55, "Old", "Name"));
    assert_eq!(mutations(&s), 1);
    let r = s
        .next_native_request()
        .expect("one physically selected reviewed name write");
    assert_eq!(r["@type"], "setName");
    assert_eq!(r["first_name"], "New");
    assert_eq!(r["last_name"], "Name");
    assert!(!r.as_object().unwrap().contains_key("user_id"));
    assert!(
        !s.allow_native_profile_dispatch(&r, Instant::now()),
        "the actual selector already marked this write submitted"
    );
    s.consume(json!({"@type":"updateUser","user":own(55,"New","Name")}));
    assert!(outcome(&s).is_none());
    wire_reply(&mut s, &r, json!({"@type":"ok"}));
    assert!(outcome(&s).is_none());
    reply(&mut s, "getMe", own(55, "New", "Name"));
    assert_eq!(outcome(&s), Some(&Outcome::Verified(replacement())));
    assert_eq!(mutations(&s), 0);
    assert!(
        s.events.iter().any(
            |e| matches!(e,Event::Settings(SE::Profile{result:Ok(p),..}) if p.name=="New Name")
        )
    );
}
#[test]
fn stale_name_updates_cancel_queued_write_before_dispatch_and_never_retry() {
    let mut s = opened(true);
    preflight(&mut s);
    let r = s
        .requests
        .iter()
        .find(|v| kind(v) == "setName")
        .unwrap()
        .clone();
    s.consume(json!({"@type":"updateUser","user":own(55,"Changed elsewhere","Name")}));
    assert_eq!(mutations(&s), 0);
    assert!(!s.allow_native_profile_dispatch(&r, Instant::now()));
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    wire_reply(&mut s, &r, json!({"@type":"ok"}));
    assert_eq!(mutations(&s), 0);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn own_identity_required_and_mismatched_reply_and_replayed_serial_fail_closed() {
    let mut s = opened(false);
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Name,
        },
    );
    assert!(s.requests.is_empty());
    identity(&mut s, 55);
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Name,
        },
    );
    assert!(s.requests.is_empty());
    cmd(
        &mut s,
        C::Begin {
            serial: 2,
            field: Field::Name,
        },
    );
    reply(&mut s, "getMe", own(56, "Other", "Name"));
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Settings(SE::SelfProfile {
            event: E::Ready {
                serial: 2,
                result: Err(_),
                ..
            },
            ..
        })
    )));
    assert_eq!(mutations(&s), 0);
    cmd(
        &mut s,
        C::Begin {
            serial: 3,
            field: Field::Name,
        },
    );
    reply(&mut s, "getMe", own(55, "Old", "Name"));
    let base = snapshot(&s);
    cmd(
        &mut s,
        C::Confirm {
            serial: 3,
            base,
            desired: replacement(),
        },
    );
    reply(&mut s, "getMe", own(55, "Old", "Name"));
    let r = s
        .requests
        .iter()
        .find(|v| kind(v) == "setName")
        .unwrap()
        .clone();
    identity(&mut s, 56);
    assert!(s.profile_identity_blocked());
    assert!(!s.allow_native_profile_dispatch(&r, Instant::now()));
    assert_eq!(mutations(&s), 0);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn bio_limit_exact_owner_and_change_to_empty_then_native_read() {
    let mut s = opened(true);
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Bio,
        },
    );
    assert!(
        s.requests
            .iter()
            .any(|r| kind(r) == "getUserFullInfo" && r["user_id"] == 55)
    );
    reply(&mut s, "getOption", max(70));
    reply(&mut s, "getUserFullInfo", full("Existing bio"));
    let base = snapshot(&s);
    assert_eq!(base.bio_limit, Some(70));
    assert_eq!(base.value, P::Bio("Existing bio".into()));
    cmd(
        &mut s,
        C::Confirm {
            serial: 1,
            base,
            desired: P::Bio(String::new()),
        },
    );
    reply(&mut s, "getUserFullInfo", full("Existing bio"));
    assert_eq!(mutations(&s), 0);
    reply(&mut s, "getOption", max(70));
    let r = dispatch(&mut s, "setBio");
    assert_eq!(r["bio"], "");
    assert!(s.allow_native_profile_dispatch(&r, Instant::now()));
    s.consume(
        json!({"@type":"updateUserFullInfo","user_id":56,"user_full_info":full("Unrelated")}),
    );
    s.consume(json!({"@type":"updateUserFullInfo","user_id":55,"user_full_info":full("")}));
    wire_reply(&mut s, &r, json!({"@type":"ok"}));
    reply(&mut s, "getUserFullInfo", full(""));
    assert_eq!(outcome(&s), Some(&Outcome::Verified(P::Bio(String::new()))));
}
#[test]
fn bio_length_change_and_invalid_newline_fail_before_dispatch() {
    let mut s = opened(true);
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Bio,
        },
    );
    reply(&mut s, "getOption", max(4));
    reply(&mut s, "getUserFullInfo", full("Old"));
    let base = snapshot(&s);
    cmd(
        &mut s,
        C::Confirm {
            serial: 1,
            base,
            desired: P::Bio("a\nb".into()),
        },
    );
    assert_eq!(mutations(&s), 0);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    cmd(
        &mut s,
        C::Begin {
            serial: 2,
            field: Field::Bio,
        },
    );
    reply(&mut s, "getOption", max(4));
    reply(&mut s, "getUserFullInfo", full("Old"));
    let base = snapshot(&s);
    cmd(
        &mut s,
        C::Confirm {
            serial: 2,
            base,
            desired: P::Bio("New".into()),
        },
    );
    reply(&mut s, "getOption", max(4));
    reply(&mut s, "getUserFullInfo", full("Old"));
    assert_eq!(mutations(&s), 1);
    s.consume(json!({"@type":"updateOption","name":"bio_length_max","value":max(2)}));
    assert_eq!(mutations(&s), 0);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn acknowledged_but_mismatched_or_expired_profile_is_unverified_not_retried() {
    let mut s = opened(true);
    preflight(&mut s);
    let r = dispatch(&mut s, "setName");
    assert!(s.allow_native_profile_dispatch(&r, Instant::now()));
    wire_reply(&mut s, &r, json!({"@type":"ok"}));
    reply(&mut s, "getMe", own(55, "Server normalized", "Name"));
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert_eq!(mutations(&s), 0);
    let mut s = opened(true);
    preflight(&mut s);
    let r = dispatch(&mut s, "setName");
    assert!(s.allow_native_profile_dispatch(&r, Instant::now()));
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    wire_reply(&mut s, &r, json!({"@type":"ok"}));
    assert_eq!(mutations(&s), 0);
    assert!(s.requests.is_empty());
    cmd(
        &mut s,
        C::Begin {
            serial: 2,
            field: Field::Name,
        },
    );
    assert!(s.requests.is_empty());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Settings(SE::SelfProfile {
            event: E::Ready {
                serial: 2,
                result: Err(_),
                ..
            },
            ..
        })
    )));
    s.command(Command::Settings(S::Browse { generation: 2 }));
    assert!(s.requests.iter().any(|r| kind(r) == "getMe"));
}

#[test]
fn selecting_earlier_native_work_keeps_profile_write_revocable_until_its_own_physical_dispatch() {
    for identity_lost in [false, true] {
        let mut s = opened(true);
        let base = begin_name(&mut s, 1);
        cmd(
            &mut s,
            C::Confirm {
                serial: 1,
                base,
                desired: replacement(),
            },
        );
        let check = s
            .next_native_request()
            .expect("fresh profile preflight read");
        assert_eq!(check["@type"], "getMe");
        // An independent account preference already queued ahead of the
        // mutation must not move the later name write out of the actor queue.
        s.command(Command::DesktopNotifications {
            generation: 1,
            enabled: true,
        });
        wire_reply(&mut s, &check, own(55, "Old", "Name"));
        assert_eq!(mutations(&s), 1);
        let earlier = s.next_native_request().expect("earlier account option");
        assert_eq!(earlier["@type"], "setOption");
        assert_eq!(mutations(&s), 1, "the later write is still withdrawable");
        if identity_lost {
            identity(&mut s, 56);
        } else {
            s.consume(json!({"@type":"updateUser","user":own(55,"Changed elsewhere","Name")}));
        }
        assert_eq!(mutations(&s), 0);
        assert!(s.next_native_request().is_none());
        assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    }
}

fn ordinary_names(s: &str) -> Value {
    json!({"@type":"usernames","active_usernames":[s],"editable_username":s,"disabled_usernames":[],"collectible_usernames":[]})
}
fn owner_with(usernames: Value) -> Value {
    let mut user = own(55, "Old", "Name");
    user["usernames"] = usernames;
    user
}
fn begin_username(s: &mut State, user: Value) -> Snapshot {
    cmd(
        s,
        C::Begin {
            serial: 1,
            field: Field::Username,
        },
    );
    reply(s, "getMe", user);
    snapshot(s)
}
fn check_username(s: &mut State, base: &Snapshot, candidate: &str) -> Value {
    cmd(
        s,
        C::CheckUsername {
            serial: 1,
            base: base.clone(),
            candidate: candidate.into(),
        },
    );
    let r = s
        .next_native_request()
        .expect("explicit availability request");
    assert_eq!(r["@type"], "checkChatUsername");
    assert_eq!(r["chat_id"], base.owner);
    assert_eq!(r["username"], candidate);
    assert!(s.next_native_request().is_none());
    r
}
fn confirm_username(s: &mut State, base: &Snapshot, candidate: &str) {
    cmd(
        s,
        C::Confirm {
            serial: 1,
            base: base.clone(),
            desired: P::Username(candidate.into()),
        },
    );
}
#[test]
fn username_only_exact_checked_candidate_can_pass_fresh_owner_preimage_and_matching_readback() {
    for user in [
        own(55, "Old", "Name"),
        owner_with(ordinary_names("old_name")),
    ] {
        let mut s = opened(true);
        let base = begin_username(&mut s, user.clone());
        assert!(s.requests.is_empty());
        confirm_username(&mut s, &base, "new_name");
        assert!(
            s.requests.is_empty(),
            "neither Begin nor unchecked Confirm probes"
        );
        let r = check_username(&mut s, &base, "new_name");
        confirm_username(&mut s, &base, "new_name");
        assert!(s.requests.is_empty());
        wire_reply(&mut s, &r, json!({"@type":"checkChatUsernameResultOk"}));
        assert!(
            s.requests.is_empty(),
            "availability is not authority to write"
        );
        confirm_username(&mut s, &base, "other_name");
        assert!(s.requests.is_empty());
        confirm_username(&mut s, &base, "new_name");
        assert_eq!(mutations(&s), 0);
        reply(&mut s, "getMe", user);
        let r = s.next_native_request().expect("one exact reviewed write");
        assert_eq!(r["@type"], "setUsername");
        assert_eq!(r["username"], "new_name");
        assert!(!r.as_object().unwrap().contains_key("chat_id"));
        assert!(!s.allow_native_profile_dispatch(&r, Instant::now()));
        assert!(s.next_native_request().is_none());
        wire_reply(&mut s, &r, json!({"@type":"ok"}));
        assert!(outcome(&s).is_none());
        reply(&mut s, "getMe", owner_with(ordinary_names("new_name")));
        assert_eq!(
            outcome(&s),
            Some(&Outcome::Verified(P::Username("new_name".into())))
        );
        assert!(s.events.iter().any(|e| matches!(e,Event::Settings(SE::Profile{ result: Ok(p), ..}) if p.active_usernames == ["new_name"])));
    }
}
#[test]
fn username_requires_simple_native_shape_never_mutates_aliases_collectibles_or_malformed_users() {
    for (field, val) in [
        ("active_usernames", json!(["old_name", "alias_one"])),
        ("active_usernames", json!([])),
        ("disabled_usernames", json!(["alias_one"])),
        ("collectible_usernames", json!(["old_name"])),
        ("editable_username", json!("other_one")),
        ("active_usernames", json!(null)),
        ("@type", json!("futureUsernames")),
        ("disabled_usernames", json!("wrong")),
    ] {
        let mut names = ordinary_names("old_name");
        names[field] = val;
        let mut s = opened(true);
        cmd(
            &mut s,
            C::Begin {
                serial: 1,
                field: Field::Username,
            },
        );
        reply(&mut s, "getMe", owner_with(names));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::Settings(SE::SelfProfile {
                event: E::Ready { result: Err(_), .. },
                ..
            })
        )));
        assert!(s.requests.is_empty());
    }
    for field in [
        "disabled_usernames",
        "collectible_usernames",
        "editable_username",
        "active_usernames",
    ] {
        let mut names = ordinary_names("old_name");
        names.as_object_mut().unwrap().remove(field);
        let mut s = opened(true);
        cmd(
            &mut s,
            C::Begin {
                serial: 1,
                field: Field::Username,
            },
        );
        reply(&mut s, "getMe", owner_with(names));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::Settings(SE::SelfProfile {
                event: E::Ready { result: Err(_), .. },
                ..
            })
        )));
    }
}
#[test]
fn username_rejected_check_needs_new_explicit_check_and_never_guesses_availability() {
    for shape in [
        "checkChatUsernameResultUsernameOccupied",
        "checkChatUsernameResultUsernameInvalid",
        "checkChatUsernameResultUsernamePurchasable",
        "checkChatUsernameResultPublicChatsTooMany",
        "checkChatUsernameResultPublicGroupsUnavailable",
        "error",
        "ok",
        "futureResult",
    ] {
        let mut s = opened(true);
        let base = begin_username(&mut s, owner_with(ordinary_names("old_name")));
        let q = check_username(&mut s, &base, "new_name");
        wire_reply(&mut s, &q, json!({"@type":shape}));
        assert!(s.events.iter().any(|e| matches!(e,Event::Settings(SE::SelfProfile { event:E::UsernameChecked { candidate,result:Err(_), ..}, ..}) if candidate=="new_name")));
        confirm_username(&mut s, &base, "new_name");
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn username_preimage_change_revokes_checked_review_and_ambiguous_readback_latches_refresh() {
    for preflight in [true, false] {
        let user = owner_with(ordinary_names("old_name"));
        let mut s = opened(true);
        let base = begin_username(&mut s, user.clone());
        let q = check_username(&mut s, &base, "new_name");
        wire_reply(&mut s, &q, json!({"@type":"checkChatUsernameResultOk"}));
        confirm_username(&mut s, &base, "new_name");
        if preflight {
            reply(&mut s, "getMe", owner_with(ordinary_names("changed_name")));
            assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
        } else {
            reply(&mut s, "getMe", user.clone());
            let r = s.next_native_request().unwrap();
            assert_eq!(r["@type"], "setUsername");
            wire_reply(&mut s, &r, json!({"@type":"ok"}));
            reply(&mut s, "getMe", user);
            assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
            cmd(
                &mut s,
                C::Begin {
                    serial: 2,
                    field: Field::Name,
                },
            );
        }
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn username_change_in_queue_cancels_before_transport_and_old_check_cannot_be_replayed() {
    let mut s = opened(true);
    let user = owner_with(ordinary_names("old_name"));
    let base = begin_username(&mut s, user.clone());
    let q = check_username(&mut s, &base, "new_name");
    wire_reply(&mut s, &q, json!({"@type":"checkChatUsernameResultOk"}));
    confirm_username(&mut s, &base, "new_name");
    reply(&mut s, "getMe", user);
    let r = s
        .requests
        .iter()
        .find(|r| kind(r) == "setUsername")
        .unwrap()
        .clone();
    let mut complex = ordinary_names("old_name");
    complex["disabled_usernames"] = json!(["alias_two"]);
    s.consume(json!({"@type":"updateUser","user":owner_with(complex)}));
    assert!(!s.allow_native_profile_dispatch(&r, Instant::now()));
    assert!(s.next_native_request().is_none());
    wire_reply(&mut s, &q, json!({"@type":"checkChatUsernameResultOk"}));
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}

#[cfg(unix)]
#[path = "self_photo_tests.rs"]
mod self_photo_tests;

#[path = "self_birthdate_tests.rs"]
mod self_birthdate_tests;
