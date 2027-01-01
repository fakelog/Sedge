//! Synthetic calendar and account privacy fixtures; no real personal data or native account mutation.
use super::*;
use crate::{
    privacy::Policy as V,
    self_profile::{Birthdate as B, BirthdaySnapshot},
};
fn date(day: u8, month: u8, year: Option<u16>) -> B {
    B::new(day, month, year).unwrap()
}
fn contacts() -> Value {
    json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowContacts"},{"@type":"userPrivacySettingRuleRestrictAll"}]})
}
fn everyone() -> Value {
    json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowAll"}]})
}
fn nobody() -> Value {
    json!({"@type":"userPrivacySettingRules","rules":[]})
}
fn full_date(d: Option<B>) -> Value {
    let mut v = json!({"@type":"userFullInfo"});
    if let Some(d) = d {
        v["birthdate"] =
            json!({"@type":"birthdate","day":d.day,"month":d.month,"year":d.year.unwrap_or(0)});
    }
    v
}
fn candidate(d: Option<B>, visibility: V) -> P {
    P::Birthday(BirthdaySnapshot {
        date: d,
        visibility: Some(visibility),
    })
}
fn connected() -> State {
    let mut s = opened(true);
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.events.clear();
    s
}
fn physical(s: &mut State, method: &str) -> Value {
    let q = s.next_native_request().expect("exact physical request");
    assert_eq!(kind(&q), method);
    q
}
fn read_requests(s: &mut State) -> (Value, Value, Value) {
    let m = physical(s, "getMe");
    let f = physical(s, "getUserFullInfo");
    let p = physical(s, "getUserPrivacySettingRules");
    assert_eq!(f["user_id"], 55);
    assert_eq!(
        p["setting"],
        json!({"@type":"userPrivacySettingShowBirthdate"})
    );
    (m, f, p)
}
fn read_birthday(s: &mut State, d: Option<B>, rules: Value) {
    let (m, f, p) = read_requests(s);
    wire_reply(s, &p, rules);
    wire_reply(s, &m, own(55, "Synthetic", "Account"));
    wire_reply(s, &f, full_date(d));
}
fn ready_result(s: &State) -> Result<Snapshot, String> {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::SelfProfile {
                event:
                    E::Ready {
                        field: Field::Birthday,
                        result,
                        ..
                    },
                ..
            }) => Some(result.clone()),
            _ => None,
        })
        .expect("birthday ready")
}
fn begin(s: &mut State, d: Option<B>, rules: Value) -> Snapshot {
    cmd(
        s,
        C::Begin {
            serial: 1,
            field: Field::Birthday,
        },
    );
    read_birthday(s, d, rules);
    ready_result(s).unwrap()
}
fn confirm(s: &mut State, base: Snapshot, desired: P) {
    cmd(
        s,
        C::Confirm {
            serial: 1,
            base,
            desired,
        },
    );
}
fn queued(s: &mut State) -> Snapshot {
    let old = date(12, 8, Some(2000));
    let base = begin(s, Some(old), contacts());
    let desired = date(29, 2, None);
    confirm(s, base.clone(), candidate(Some(desired), V::Contacts));
    read_birthday(s, Some(old), contacts());
    base
}
fn privacy_update(s: &mut State, rules: Value) {
    s.consume(json!({"@type":"updateUserPrivacySettingRules","setting":{"@type":"userPrivacySettingShowBirthdate"},"rules":rules}));
}
fn own_update(s: &mut State, who: i64, d: Option<B>) {
    s.consume(json!({"@type":"updateUserFullInfo","user_id":who,"user_full_info":full_date(d)}));
}
#[test]
fn birthday_signed_calendar_leap_optional_year_and_future_validation() {
    assert!(B::new(29, 2, None).unwrap().valid_candidate());
    assert!(B::new(29, 2, Some(2000)).unwrap().valid_candidate());
    for (d, m, y) in [
        (29, 2, Some(1900)),
        (29, 2, Some(2001)),
        (31, 4, None),
        (0, 1, None),
        (1, 0, None),
        (1, 13, None),
        (1, 1, Some(1799)),
        (1, 1, Some(3001)),
        (1, 1, Some(0)),
    ] {
        assert!(B::new(d, m, y).is_none());
    }
    assert!(!B::new(1, 1, Some(3000)).unwrap().valid_candidate());
    assert!(!candidate(None, V::Nobody).valid(None));
}
#[test]
fn own_birthday_has_no_default_and_requires_explicit_confirm_exact_visibility_and_readback() {
    let mut s = connected();
    assert!(s.next_native_request().is_none());
    let base = begin(&mut s, None, contacts());
    assert_eq!(base.value, candidate(None, V::Contacts));
    assert_eq!(base.owner, 55);
    assert!(s.next_native_request().is_none());
    let desired = date(29, 2, None);
    confirm(&mut s, base, candidate(Some(desired), V::Contacts));
    assert!(!s.requests.iter().any(|r| kind(r) == "setBirthdate"));
    read_birthday(&mut s, None, contacts());
    let q = physical(&mut s, "setBirthdate");
    assert_eq!(
        q["birthdate"],
        json!({"@type":"birthdate","day":29,"month":2,"year":0})
    );
    assert_eq!(q.as_object().unwrap().len(), 3);
    assert!(s.next_native_request().is_none());
    privacy_update(&mut s, contacts());
    own_update(&mut s, 56, Some(date(1, 1, Some(2001))));
    own_update(&mut s, 55, Some(desired));
    s.consume(json!({"@type":"ok","@extra":"999999"}));
    assert!(outcome(&s).is_none());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert!(outcome(&s).is_none());
    read_birthday(&mut s, Some(desired), contacts());
    assert_eq!(
        outcome(&s),
        Some(&Outcome::Verified(candidate(Some(desired), V::Contacts)))
    );
    assert!(s.next_native_request().is_none());
    for method in [
        "setUserPrivacySettingRules",
        "setUserBirthdate",
        "suggestUserBirthdate",
        "viewMessages",
        "sendChatAction",
    ] {
        assert!(!s.requests.iter().any(|r| kind(r) == method));
    }
}
#[test]
fn birthday_visibility_is_exact_simple_policy_or_no_edit_and_requires_own_regular_account() {
    for (rules, expected) in [
        (everyone(), V::Everyone),
        (contacts(), V::Contacts),
        (nobody(), V::Nobody),
        (
            json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleRestrictAll"}]}),
            V::Nobody,
        ),
    ] {
        let mut s = connected();
        let old = date(3, 4, Some(1999));
        let base = begin(&mut s, Some(old), rules);
        assert_eq!(base.value, candidate(Some(old), expected));
    }
    for rules in [
        json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowUsers","user_ids":[770001]},{"@type":"userPrivacySettingRuleRestrictAll"}]}),
        json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowAll","extra":true}]}),
        json!({"@type":"userPrivacySettingRules","rules":[],"unknown":true}),
        json!({"@type":"error","code":403,"message":"synthetic"}),
    ] {
        let mut s = connected();
        cmd(
            &mut s,
            C::Begin {
                serial: 1,
                field: Field::Birthday,
            },
        );
        read_birthday(&mut s, None, rules);
        let err = ready_result(&s).unwrap_err();
        assert!(!err.contains("770001"));
        assert!(s.next_native_request().is_none());
    }
    for variant in 0..3 {
        let mut s = connected();
        cmd(
            &mut s,
            C::Begin {
                serial: 1,
                field: Field::Birthday,
            },
        );
        let (m, f, p) = read_requests(&mut s);
        let mut wrong = own(if variant == 0 { 56 } else { 55 }, "Synthetic", "Account");
        if variant == 1 {
            wrong["type"] = json!({"@type":"userTypeBot"});
        }
        wire_reply(&mut s, &m, wrong);
        wire_reply(&mut s, &p, contacts());
        if variant == 2 {
            let mut invalid = full_date(None);
            invalid["birthdate"] = json!({"@type":"birthdate","day":31,"month":4,"year":0});
            wire_reply(&mut s, &f, invalid);
        } else {
            wire_reply(&mut s, &f, full_date(None));
        }
        assert!(ready_result(&s).is_err());
        assert!(s.next_native_request().is_none());
    }
    let mut s = opened(true);
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Birthday,
        },
    );
    assert!(ready_result(&s).is_err());
    assert!(s.next_native_request().is_none());
}
#[test]
fn preflight_rejects_changed_birthday_exact_rules_even_equivalent_and_candidate_privacy_or_removal()
{
    let old = date(1, 4, Some(2000));
    let new = date(2, 4, Some(2000));
    for variant in 0..4 {
        let mut s = connected();
        let b = begin(&mut s, Some(old), contacts());
        confirm(&mut s, b, candidate(Some(new), V::Contacts));
        let (d, r) = match variant {
            0 => (Some(new), contacts()),
            1 => (Some(old), everyone()),
            2 => (
                Some(old),
                json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowContacts"}]}),
            ),
            _ => (
                Some(old),
                json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowUsers","user_ids":[999]}]}),
            ),
        };
        read_birthday(&mut s, d, r);
        assert!(
            matches!(outcome(&s), Some(Outcome::Rejected(_))),
            "variant {variant}"
        );
        assert!(s.next_native_request().is_none());
    }
    for desired in [
        candidate(Some(new), V::Everyone),
        candidate(None, V::Contacts),
        candidate(Some(old), V::Contacts),
        candidate(B::new(1, 1, Some(3000)), V::Contacts),
    ] {
        let mut s = connected();
        let b = begin(&mut s, Some(old), contacts());
        confirm(&mut s, b, desired);
        assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn exact_birthday_write_and_visibility_revocation_are_checked_at_physical_boundary() {
    for variant in 0..9 {
        let mut s = connected();
        queued(&mut s);
        let idx = s
            .requests
            .iter()
            .position(|q| kind(q) == "setBirthdate")
            .unwrap();
        match variant {
            0=>s.requests[idx]["birthdate"]["year"]=json!(2000),1=>s.requests[idx]["birthdate"]=Value::Null,2=>s.requests[idx]["user_id"]=json!(56),
            3=>{s.requests[idx]["@type"]=json!("setUserPrivacySettingRules");s.requests[idx]["setting"]=json!({"@type":"userPrivacySettingShowBirthdate"});},
            4=>privacy_update(&mut s,everyone()),5=>own_update(&mut s,55,None),
            6=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            7=>{s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}}));s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));},
            _=>identity(&mut s,56),
        }
        assert!(s.next_native_request().is_none(), "variant {variant}");
        s.tick_settings(Instant::now() + Duration::from_secs(60));
        assert!(
            matches!(outcome(&s), Some(Outcome::Rejected(_))),
            "variant {variant}"
        );
    }
    let mut s = connected();
    assert!(!s.allow_native_profile_dispatch(&json!({"@type":"setBirthdate","birthdate":{"@type":"birthdate","day":1,"month":1,"year":0}}),Instant::now()));
    assert!(!s.allow_native_profile_dispatch(&json!({"@type":"setUserPrivacySettingRules","setting":{"@type":"userPrivacySettingShowBirthdate"},"rules":{"@type":"userPrivacySettingRules","rules":[]}}),Instant::now()));
}
#[test]
fn birthday_read_parts_require_physical_dispatch_and_exact_visibility_key() {
    let mut s = connected();
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Birthday,
        },
    );
    let m = dispatch(&mut s, "getMe");
    wire_reply(&mut s, &m, own(55, "Synthetic", "Account"));
    let f = physical(&mut s, "getUserFullInfo");
    wire_reply(&mut s, &f, full_date(None));
    let p = physical(&mut s, "getUserPrivacySettingRules");
    wire_reply(&mut s, &p, contacts());
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    assert!(ready_result(&s).is_err());
    assert!(s.next_native_request().is_none());
    let mut s = connected();
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Birthday,
        },
    );
    let m = physical(&mut s, "getMe");
    let f = physical(&mut s, "getUserFullInfo");
    let p = s
        .requests
        .iter_mut()
        .find(|q| kind(q) == "getUserPrivacySettingRules")
        .unwrap();
    p["setting"] = json!({"@type":"userPrivacySettingShowPhoneNumber"});
    assert!(s.next_native_request().is_none());
    wire_reply(&mut s, &m, own(55, "Synthetic", "Account"));
    wire_reply(&mut s, &f, full_date(None));
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    assert!(ready_result(&s).is_err());
}
#[test]
fn tagged_birthday_ok_is_not_verified_if_current_date_raw_visibility_or_owner_disagree() {
    for variant in 0..7 {
        let mut s = connected();
        queued(&mut s);
        let q = physical(&mut s, "setBirthdate");
        let desired = date(29, 2, None);
        if variant == 3 {
            privacy_update(&mut s, everyone());
            privacy_update(&mut s, contacts());
        }
        if variant == 4 {
            own_update(&mut s, 55, Some(date(3, 5, None)));
        }
        if variant == 6 {
            s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}}));
            assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
            wire_reply(&mut s, &q, json!({"@type":"ok"}));
            assert!(s.next_native_request().is_none());
            continue;
        }
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        let (m, f, p) = read_requests(&mut s);
        wire_reply(
            &mut s,
            &m,
            own(if variant == 5 { 56 } else { 55 }, "Synthetic", "Account"),
        );
        wire_reply(
            &mut s,
            &f,
            full_date(if variant == 0 {
                Some(date(28, 2, None))
            } else {
                Some(desired)
            }),
        );
        let rules = if variant == 1 {
            everyone()
        } else if variant == 2 {
            json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowContacts"}]})
        } else {
            contacts()
        };
        wire_reply(&mut s, &p, rules);
        assert!(
            matches!(outcome(&s), Some(Outcome::Unverified(_))),
            "variant {variant}"
        );
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn birthday_with_explicit_year_retains_exact_year_and_does_not_change_visibility() {
    let mut s = connected();
    let old = date(2, 3, None);
    let next = date(29, 2, Some(2000));
    let b = begin(&mut s, Some(old), everyone());
    confirm(&mut s, b, candidate(Some(next), V::Everyone));
    read_birthday(&mut s, Some(old), everyone());
    let q = physical(&mut s, "setBirthdate");
    assert_eq!(q["birthdate"]["year"], 2000);
    assert!(s.next_native_request().is_none());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    read_birthday(&mut s, Some(next), everyone());
    assert_eq!(
        outcome(&s),
        Some(&Outcome::Verified(candidate(Some(next), V::Everyone)))
    );
}

fn removal_value(d: Option<B>) -> P {
    P::Birthday(BirthdaySnapshot {
        date: d,
        visibility: None,
    })
}
fn custom_visibility() -> Value {
    json!({"@type":"userPrivacySettingRules","rules":[{"@type":"userPrivacySettingRuleAllowUsers","user_ids":[770001]},{"@type":"userPrivacySettingRuleRestrictAll"}]})
}
fn remove_confirm(s: &mut State, base: Snapshot) {
    cmd(s, C::ConfirmBirthdayRemoval { serial: 1, base });
}
fn removal_reads(s: &mut State) -> (Value, Value) {
    let m = physical(s, "getMe");
    let f = physical(s, "getUserFullInfo");
    assert_eq!(f["user_id"], 55);
    assert!(
        s.next_native_request().is_none(),
        "removal checks no privacy getter or setter"
    );
    (m, f)
}
fn removal_read(s: &mut State, d: Option<B>) {
    let (m, f) = removal_reads(s);
    wire_reply(s, &f, full_date(d));
    wire_reply(s, &m, own(55, "Synthetic", "Account"));
}
fn removal_queued(s: &mut State) -> B {
    let old = date(12, 8, Some(2000));
    let base = begin(s, Some(old), contacts());
    remove_confirm(s, base);
    removal_read(s, Some(old));
    old
}
#[test]
fn birthday_removal_is_separate_null_request_with_exact_own_absence() {
    for (rules, expected_policy) in [
        (contacts(), Some(V::Contacts)),
        (custom_visibility(), None),
        (
            json!({"@type":"error","code":403,"message":"synthetic"}),
            None,
        ),
    ] {
        let mut s = connected();
        let old = date(29, 2, None);
        let base = begin(&mut s, Some(old), rules);
        assert_eq!(
            base.value,
            P::Birthday(BirthdaySnapshot {
                date: Some(old),
                visibility: expected_policy
            })
        );
        assert!(base.can_remove_birthday());
        assert!(s.next_native_request().is_none());
        remove_confirm(&mut s, base);
        assert!(!s.requests.iter().any(|q| kind(q) == "setBirthdate"));
        removal_read(&mut s, Some(old));
        let q = physical(&mut s, "setBirthdate");
        assert!(q.get("birthdate").is_some_and(Value::is_null));
        assert_eq!(q.as_object().unwrap().len(), 3);
        assert!(s.next_native_request().is_none());
        // A privacy-only update is irrelevant to the user's deliberate removal.
        privacy_update(&mut s, everyone());
        own_update(&mut s, 56, None);
        own_update(&mut s, 55, None);
        s.consume(json!({"@type":"ok","@extra":"999999"}));
        assert!(outcome(&s).is_none());
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        assert!(outcome(&s).is_none());
        let (m, f) = removal_reads(&mut s);
        wire_reply(&mut s, &m, own(55, "Synthetic", "Account"));
        // TDLib output omits documented null object fields, or emits null.
        let full = if expected_policy.is_some() {
            full_date(None)
        } else {
            json!({"@type":"userFullInfo","birthdate":null})
        };
        wire_reply(&mut s, &f, full);
        assert_eq!(outcome(&s), Some(&Outcome::Verified(removal_value(None))));
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn unknown_birthday_audience_allows_only_removal_not_set_or_guessed_visibility() {
    for rules in [
        custom_visibility(),
        json!({"@type":"error","code":403,"message":"synthetic"}),
        json!({"@type":"userPrivacySettingRules","rules":[],"unknown":true}),
    ] {
        for desired in [
            removal_value(None),
            removal_value(Some(date(2, 3, None))),
            candidate(Some(date(2, 3, None)), V::Nobody),
        ] {
            let mut s = connected();
            let base = begin(&mut s, Some(date(1, 3, Some(2000))), rules.clone());
            assert!(base.can_remove_birthday());
            assert!(!base.accepts(&desired));
            confirm(&mut s, base, desired);
            assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
            assert!(s.next_native_request().is_none());
        }
    }
}
#[test]
fn late_unavailable_visibility_offers_removal_only_after_exact_dispatched_own_date() {
    let mut s = connected();
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Birthday,
        },
    );
    let (m, f, p) = read_requests(&mut s);
    let old = date(2, 3, Some(2000));
    wire_reply(&mut s, &m, own(55, "Synthetic", "Account"));
    wire_reply(&mut s, &f, full_date(Some(old)));
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    let base = ready_result(&s).unwrap();
    assert_eq!(base.value, removal_value(Some(old)));
    assert!(base.can_remove_birthday());
    wire_reply(&mut s, &p, contacts());
    assert_eq!(ready_result(&s).unwrap(), base);
    remove_confirm(&mut s, base);
    removal_read(&mut s, Some(old));
    assert!(physical(&mut s, "setBirthdate")["birthdate"].is_null());
}
#[test]
fn birthday_removal_rejects_empty_or_changed_date_wrong_owner_and_unsubmitted_reads() {
    for variant in 0..6 {
        let mut s = connected();
        let old = date(12, 8, Some(2000));
        let mut base = begin(
            &mut s,
            if variant == 0 { None } else { Some(old) },
            contacts(),
        );
        if variant == 1 {
            base.owner = 56;
        }
        remove_confirm(&mut s, base);
        if variant >= 2 {
            if variant == 5 {
                let m = dispatch(&mut s, "getMe");
                wire_reply(&mut s, &m, own(55, "Synthetic", "Account"));
                let f = physical(&mut s, "getUserFullInfo");
                wire_reply(&mut s, &f, full_date(Some(old)));
                s.tick_settings(Instant::now() + Duration::from_secs(60));
            } else {
                let (m, f) = removal_reads(&mut s);
                wire_reply(
                    &mut s,
                    &m,
                    own(if variant == 2 { 56 } else { 55 }, "Synthetic", "Account"),
                );
                let full = match variant {
                    3 => full_date(Some(date(13, 8, Some(2000)))),
                    4 => {
                        json!({"@type":"userFullInfo","birthdate":{"@type":"birthdate","day":31,"month":4,"year":0}})
                    }
                    _ => full_date(Some(old)),
                };
                wire_reply(&mut s, &f, full);
            }
        }
        assert!(
            matches!(outcome(&s), Some(Outcome::Rejected(_))),
            "variant {variant}"
        );
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn birthday_removal_native_null_envelope_is_exact_and_revocable_before_wire() {
    for variant in 0..8 {
        let mut s = connected();
        removal_queued(&mut s);
        let idx = s
            .requests
            .iter()
            .position(|q| kind(q) == "setBirthdate")
            .unwrap();
        match variant {
            0=>s.requests[idx]["birthdate"]=json!({"@type":"birthdate","day":0,"month":0,"year":0}),
            1=>{s.requests[idx].as_object_mut().unwrap().remove("birthdate");},
            2=>s.requests[idx]["user_id"]=json!(56),
            3=>s.requests[idx]["birthdate"]=json!({"@type":"birthdate","day":1,"month":2,"year":0}),
            4=>own_update(&mut s,55,None),
            5=>identity(&mut s,56),
            6=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            _=>cmd(&mut s,C::Cancel{serial:1}),
        }
        assert!(s.next_native_request().is_none(), "variant {variant}");
        s.tick_settings(Instant::now() + Duration::from_secs(60));
        assert!(
            matches!(outcome(&s), Some(Outcome::Rejected(_))),
            "variant {variant}"
        );
    }
    let mut s = connected();
    assert!(!s.allow_native_profile_dispatch(
        &json!({"@type":"setBirthdate","birthdate":null}),
        Instant::now()
    ));
}
#[test]
fn birthday_removal_ack_is_not_absence_proof_and_never_retries_ambiguous_result() {
    for variant in 0..7 {
        let mut s = connected();
        let old = removal_queued(&mut s);
        let q = physical(&mut s, "setBirthdate");
        if variant == 3 {
            own_update(&mut s, 55, Some(date(5, 6, Some(2000))));
        }
        if variant == 4 {
            s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}}));
        } else if variant == 5 {
            s.tick_settings(Instant::now() + Duration::from_secs(60));
        } else if variant == 6 {
            wire_reply(
                &mut s,
                &q,
                json!({"@type":"error","code":500,"message":"synthetic"}),
            );
        } else {
            wire_reply(&mut s, &q, json!({"@type":"ok"}));
            let (m, f) = removal_reads(&mut s);
            wire_reply(
                &mut s,
                &m,
                own(if variant == 2 { 56 } else { 55 }, "Synthetic", "Account"),
            );
            let full = match variant {
                0 => full_date(Some(old)),
                1 => json!({"@type":"userFullInfo","birthdate":false}),
                _ => full_date(None),
            };
            wire_reply(&mut s, &f, full);
        }
        assert!(
            matches!(outcome(&s), Some(Outcome::Unverified(_))),
            "variant {variant}"
        );
        assert!(s.next_native_request().is_none());
    }
}
