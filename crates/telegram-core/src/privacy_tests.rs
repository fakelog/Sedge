use super::*;
use crate::{
    privacy::{
        Audience, CurrentPolicy as Current, Outcome, Policy, PrivacyCommand as C,
        PrivacyEvent as E, Rule, Setting, Snapshot,
    },
    settings::{SettingsCommand as SC, SettingsEvent as SE},
};
use std::time::{Duration, Instant};
fn name(s: Setting) -> &'static str {
    match s {
        Setting::PhoneNumber => "userPrivacySettingShowPhoneNumber",
        Setting::Status => "userPrivacySettingShowStatus",
        Setting::ProfilePhoto => "userPrivacySettingShowProfilePhoto",
    }
}
fn rule(t: &str) -> Value {
    json!({"@type":format!("userPrivacySettingRule{t}")})
}
fn rules(r: Vec<Value>) -> Value {
    json!({"@type":"userPrivacySettingRules","rules":r})
}
fn simple(p: Policy) -> Value {
    rules(match p {
        Policy::Everyone => vec![rule("AllowAll")],
        Policy::Contacts => vec![rule("AllowContacts")],
        Policy::Nobody => vec![rule("RestrictAll")],
    })
}
fn command(s: &mut State, c: C) {
    s.command(Command::Settings(SC::Privacy {
        generation: 1,
        action: c,
    }))
}
fn opened() -> State {
    let mut s = ready();
    s.requests.clear();
    s.command(Command::Settings(SC::Browse { generation: 1 }));
    // These independent account/device requests are irrelevant to this page.
    for method in ["getMe", "getActiveSessions", "getBusinessConnectedBot"] {
        reply(&mut s, method, json!({"@type":"error","code":404}));
    }
    s
}
fn take(s: &mut State, method: &str, setting: Setting) -> Value {
    let i = s
        .requests
        .iter()
        .position(|v| kind(v) == method && kind(&v["setting"]) == name(setting))
        .expect("matching privacy request");
    s.requests.remove(i)
}
fn respond(s: &mut State, request: Value, mut response: Value) {
    response["@extra"] = request["@extra"].clone();
    s.consume(response)
}
fn respond_setting(s: &mut State, method: &str, setting: Setting, response: Value) {
    let request = take(s, method, setting);
    respond(s, request, response)
}
fn snapshot(s: &State, setting: Setting) -> Snapshot {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::Privacy {
                generation: 1,
                event:
                    E::Snapshot {
                        setting: t,
                        result: Ok(v),
                    },
            }) if *t == setting => Some(v.clone()),
            _ => None,
        })
        .unwrap()
}
fn outcome(s: &State) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Settings(SE::Privacy {
            event: E::Changed { outcome, .. },
            ..
        }) => Some(outcome),
        _ => None,
    })
}
fn load(s: &mut State, phone: Value) {
    command(s, C::Read);
    respond_setting(s, "getUserPrivacySettingRules", Setting::PhoneNumber, phone);
    respond_setting(
        s,
        "getUserPrivacySettingRules",
        Setting::Status,
        simple(Policy::Everyone),
    );
    respond_setting(
        s,
        "getUserPrivacySettingRules",
        Setting::ProfilePhoto,
        rules(vec![]),
    );
}
fn apply(s: &mut State, setting: Setting, requested: Policy) {
    let current = snapshot(s, setting);
    let Current::Simple(previous) = current.policy else {
        panic!("not simple")
    };
    command(
        s,
        C::Apply {
            setting,
            revision: current.revision,
            previous,
            requested,
        },
    );
}
fn update(s: &mut State, setting: Setting, raw: Value) {
    s.consume(json!({"@type":"updateUserPrivacySettingRules","setting":{"@type":name(setting)},"rules":raw}))
}
#[test]
fn privacy_reads_only_on_opening_and_projects_exact_known_simple_policies() {
    let mut s = opened();
    assert!(s.requests.is_empty());
    command(&mut s, C::Read);
    assert_eq!(s.requests.len(), 3);
    assert!(
        s.requests
            .iter()
            .all(|q| kind(q) == "getUserPrivacySettingRules")
    );
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        rules(vec![rule("AllowContacts"), rule("RestrictAll")]),
    );
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::Status,
        simple(Policy::Everyone),
    );
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::ProfilePhoto,
        rules(vec![]),
    );
    assert_eq!(
        snapshot(&s, Setting::PhoneNumber).policy,
        Current::Simple(Policy::Contacts)
    );
    assert_eq!(
        snapshot(&s, Setting::Status).policy,
        Current::Simple(Policy::Everyone)
    );
    assert_eq!(
        snapshot(&s, Setting::ProfilePhoto).policy,
        Current::Simple(Policy::Nobody)
    );
}
#[test]
fn custom_rule_order_even_shadowed_exceptions_remains_read_only_and_ids_hidden() {
    let exceptions =
        json!({"@type":"userPrivacySettingRuleRestrictUsers","user_ids":[987654321,11223344]});
    let mut s = opened();
    load(&mut s, rules(vec![exceptions.clone(), rule("AllowAll")]));
    assert_eq!(
        snapshot(&s, Setting::PhoneNumber).policy,
        Current::Custom(vec![
            Rule::Restrict(Audience::People(2)),
            Rule::Allow(Audience::Everyone)
        ])
    );
    assert!(!format!("{:?}", snapshot(&s, Setting::PhoneNumber)).contains("987654321"));
    update(
        &mut s,
        Setting::PhoneNumber,
        rules(vec![rule("AllowAll"), exceptions]),
    );
    let latest = snapshot(&s, Setting::PhoneNumber);
    assert_eq!(
        latest.policy,
        Current::Custom(vec![
            Rule::Allow(Audience::Everyone),
            Rule::Restrict(Audience::People(2))
        ])
    );
    command(
        &mut s,
        C::Apply {
            setting: Setting::PhoneNumber,
            revision: latest.revision,
            previous: Policy::Everyone,
            requested: Policy::Nobody,
        },
    );
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    assert!(s.requests.is_empty());
    for r in [
        vec![rule("RestrictAll"), rule("AllowContacts")],
        vec![
            rule("AllowAll"),
            json!({"@type":"userPrivacySettingRuleAllowUsers","user_ids":[]}),
        ],
        vec![json!({"@type":"userPrivacySettingRuleFutureUnknown","private_ids":[125]})],
        vec![json!({"@type":"userPrivacySettingRuleAllowAll","unknown_field":true})],
    ] {
        update(&mut s, Setting::PhoneNumber, rules(r));
        assert!(matches!(
            snapshot(&s, Setting::PhoneNumber).policy,
            Current::Custom(_)
        ));
    }
}
#[test]
fn explicit_change_requires_preflight_then_exact_setting_and_policy_and_ack_plus_read() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    assert_eq!(s.requests.len(), 1);
    assert_eq!(kind(&s.requests[0]), "getUserPrivacySettingRules");
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    assert_eq!(s.requests.len(), 1);
    let write = take(&mut s, "setUserPrivacySettingRules", Setting::PhoneNumber);
    assert_eq!(write["rules"], simple(Policy::Nobody));
    update(&mut s, Setting::PhoneNumber, rules(vec![]));
    assert!(outcome(&s).is_none(), "an update is not an acknowledgement");
    respond(&mut s, write, json!({"@type":"ok"}));
    assert!(outcome(&s).is_none(), "Ok is not proof");
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        rules(vec![]),
    );
    assert!(matches!(outcome(&s), Some(Outcome::Verified)));
    assert!(s.requests.is_empty());
}
#[test]
fn known_contact_normalization_and_all_settings_have_exact_distinct_wire_targets() {
    for (setting, old, new) in [
        (Setting::Status, Policy::Everyone, Policy::Contacts),
        (Setting::ProfilePhoto, Policy::Nobody, Policy::Everyone),
    ] {
        let mut s = opened();
        load(&mut s, simple(Policy::Contacts));
        apply(&mut s, setting, new);
        let original = if old == Policy::Nobody {
            rules(vec![])
        } else {
            simple(old)
        };
        respond_setting(&mut s, "getUserPrivacySettingRules", setting, original);
        let write = take(&mut s, "setUserPrivacySettingRules", setting);
        assert_eq!(write["rules"], simple(new));
        respond(&mut s, write, json!({"@type":"ok"}));
        let result = if new == Policy::Contacts {
            rules(vec![rule("AllowContacts"), rule("RestrictAll")])
        } else {
            simple(new)
        };
        respond_setting(&mut s, "getUserPrivacySettingRules", setting, result);
        assert!(matches!(outcome(&s), Some(Outcome::Verified)));
    }
}
#[test]
fn stale_review_and_changed_raw_vector_are_denied_without_any_write() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    let old = snapshot(&s, Setting::PhoneNumber);
    update(
        &mut s,
        Setting::PhoneNumber,
        rules(vec![rule("AllowContacts"), rule("RestrictAll")]),
    );
    command(
        &mut s,
        C::Apply {
            setting: Setting::PhoneNumber,
            revision: old.revision,
            previous: Policy::Contacts,
            requested: Policy::Nobody,
        },
    );
    assert!(s.requests.is_empty());
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    assert!(s.requests.is_empty());
}
#[test]
fn update_during_dispatched_preflight_invalidates_late_reply() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    let req = take(&mut s, "getUserPrivacySettingRules", Setting::PhoneNumber);
    update(&mut s, Setting::PhoneNumber, simple(Policy::Everyone));
    respond(&mut s, req, simple(Policy::Contacts));
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    assert!(s.requests.is_empty());
    assert_eq!(
        snapshot(&s, Setting::PhoneNumber).policy,
        Current::Simple(Policy::Everyone)
    );
}
#[test]
fn update_after_preflight_but_before_dispatch_cancels_the_queued_write() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    assert_eq!(kind(&s.requests[0]), "setUserPrivacySettingRules");
    update(
        &mut s,
        Setting::PhoneNumber,
        rules(vec![rule("RestrictContacts"), rule("AllowAll")]),
    );
    assert!(s.requests.is_empty());
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    assert!(matches!(
        snapshot(&s, Setting::PhoneNumber).policy,
        Current::Custom(_)
    ));
}
#[test]
fn update_during_verify_is_not_overwritten_by_stale_read_and_result_is_unverified() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    respond_setting(
        &mut s,
        "setUserPrivacySettingRules",
        Setting::PhoneNumber,
        json!({"@type":"ok"}),
    );
    let verify = take(&mut s, "getUserPrivacySettingRules", Setting::PhoneNumber);
    update(
        &mut s,
        Setting::PhoneNumber,
        rules(vec![rule("RestrictContacts"), rule("AllowAll")]),
    );
    respond(&mut s, verify, simple(Policy::Nobody));
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert!(matches!(
        snapshot(&s, Setting::PhoneNumber).policy,
        Current::Custom(_)
    ));
    assert!(s.requests.is_empty());
}
#[test]
fn ok_followed_by_wrong_custom_or_unavailable_rules_is_never_success_and_no_retry() {
    for wrong in [
        simple(Policy::Everyone),
        rules(vec![rule("AllowUsers"), rule("RestrictAll")]),
        json!({"@type":"error","code":500}),
    ] {
        let mut s = opened();
        load(&mut s, simple(Policy::Contacts));
        apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
        respond_setting(
            &mut s,
            "getUserPrivacySettingRules",
            Setting::PhoneNumber,
            simple(Policy::Contacts),
        );
        respond_setting(
            &mut s,
            "setUserPrivacySettingRules",
            Setting::PhoneNumber,
            json!({"@type":"ok"}),
        );
        respond_setting(
            &mut s,
            "getUserPrivacySettingRules",
            Setting::PhoneNumber,
            wrong,
        );
        assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
        assert!(s.requests.is_empty());
    }
}
#[test]
fn unknown_setting_updates_do_not_retarget_a_pending_confirmation_and_rejected_write_not_retried() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    update(&mut s, Setting::Status, simple(Policy::Contacts));
    s.consume(json!({"@type":"updateUserPrivacySettingRules","setting":{"@type":"userPrivacySettingAllowFindingByPhoneNumber"},"rules":simple(Policy::Everyone)}));
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    let req = take(&mut s, "setUserPrivacySettingRules", Setting::PhoneNumber);
    respond(
        &mut s,
        req,
        json!({"@type":"error","code":403,"message":"private source detail"}),
    );
    assert!(
        matches!(outcome(&s),Some(Outcome::Rejected(e))if !e.contains("private source detail"))
    );
    assert!(s.requests.is_empty());
}
#[test]
fn account_close_removes_any_unsent_privacy_mutation() {
    for signout in [false, true] {
        let mut s = opened();
        load(&mut s, simple(Policy::Contacts));
        apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
        respond_setting(
            &mut s,
            "getUserPrivacySettingRules",
            Setting::PhoneNumber,
            simple(Policy::Contacts),
        );
        assert_eq!(kind(&s.requests[0]), "setUserPrivacySettingRules");
        if signout {
            s.command(Command::SignOut)
        } else {
            authorize(&mut s, "authorizationStateWaitPhoneNumber")
        }
        assert!(
            !s.requests
                .iter()
                .any(|q| kind(q) == "setUserPrivacySettingRules")
        );
    }
}
#[test]
fn timed_out_verification_is_unverified_even_if_late_read_returns_desired_policy() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    respond_setting(
        &mut s,
        "setUserPrivacySettingRules",
        Setting::PhoneNumber,
        json!({"@type":"ok"}),
    );
    let req = take(&mut s, "getUserPrivacySettingRules", Setting::PhoneNumber);
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    respond(&mut s, req, simple(Policy::Nobody));
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert!(s.requests.is_empty());
}
#[test]
fn native_update_supersedes_a_stale_initial_read_without_erasing_rules() {
    let mut s = opened();
    command(&mut s, C::Read);
    let old = take(&mut s, "getUserPrivacySettingRules", Setting::PhoneNumber);
    let custom = rules(vec![rule("RestrictContacts"), rule("AllowAll")]);
    update(&mut s, Setting::PhoneNumber, custom);
    respond(&mut s, old, simple(Policy::Everyone));
    assert!(matches!(
        snapshot(&s, Setting::PhoneNumber).policy,
        Current::Custom(_)
    ));
}

#[test]
fn conflicting_native_update_after_dispatch_is_not_erased_by_claiming_success() {
    let mut s = opened();
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    let write = take(&mut s, "setUserPrivacySettingRules", Setting::PhoneNumber);
    // Once sent we cannot cancel the server request. An unrelated privacy
    // change while it is pending must not be reported as cleanly verified.
    update(
        &mut s,
        Setting::PhoneNumber,
        rules(vec![rule("RestrictContacts"), rule("AllowAll")]),
    );
    respond(&mut s, write, json!({"@type":"ok"}));
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Nobody),
    );
    assert!(matches!(outcome(&s), Some(Outcome::Unverified(_))));
    assert!(s.requests.is_empty());
}

#[test]
fn account_privacy_is_independent_of_retained_read_only_forum_scope() {
    let mut s = super::loaded_forum();
    assert!(s.forum.active());
    s.requests.clear();
    s.command(Command::Settings(SC::Browse { generation: 1 }));
    for method in ["getMe", "getActiveSessions", "getBusinessConnectedBot"] {
        reply(&mut s, method, json!({"@type":"error","code":404}));
    }
    load(&mut s, simple(Policy::Contacts));
    apply(&mut s, Setting::PhoneNumber, Policy::Nobody);
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        simple(Policy::Contacts),
    );
    respond_setting(
        &mut s,
        "setUserPrivacySettingRules",
        Setting::PhoneNumber,
        json!({"@type":"ok"}),
    );
    respond_setting(
        &mut s,
        "getUserPrivacySettingRules",
        Setting::PhoneNumber,
        rules(vec![]),
    );
    assert!(matches!(outcome(&s), Some(Outcome::Verified)));
    s.command(Command::Settings(SC::Dismiss { generation: 1 }));
    assert!(
        s.forum.active(),
        "privacy must not navigate or invalidate the retained forum"
    );
    assert!(s.requests.is_empty());
}
