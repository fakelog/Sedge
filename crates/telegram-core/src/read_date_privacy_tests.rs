use super::*;
use crate::privacy::{Outcome, PrivacyCommand as C, PrivacyEvent as E, ReadDateSnapshot};
use crate::settings::{SettingsCommand as SC, SettingsEvent as SE};
use std::time::{Duration, Instant};

fn command(s: &mut State, action: C) {
    s.command(Command::Settings(SC::Privacy {
        generation: 1,
        action,
    }));
}
fn native(value: bool) -> Value {
    json!({"@type":"readDatePrivacySettings","show_read_date":value})
}
fn opened(owner: bool) -> State {
    let mut s = ready();
    if owner {
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
        s.consume(
            json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}),
        );
    }
    s.requests.clear();
    s.command(Command::Settings(SC::Browse { generation: 1 }));
    for method in ["getMe", "getActiveSessions", "getBusinessConnectedBot"] {
        reply(&mut s, method, json!({"@type":"error","code":404}));
    }
    s
}
fn take(s: &mut State, method: &str) -> Value {
    dispatch(s, method)
}
fn send(s: &mut State, method: &str) -> Value {
    let wire = take(s, method);
    assert!(
        s.allow_native_read_date_privacy_dispatch(&wire, Instant::now()),
        "{method}"
    );
    wire
}
fn answer(s: &mut State, wire: &Value, result: Value) {
    wire_reply(s, wire, result);
}
fn read(s: &mut State, result: Value) {
    command(s, C::Read);
    // Other privacy-rule reads are independent. Complete them, but do not
    // use those audience rules to infer the separate native bool.
    for _ in 0..3 {
        reply(
            s,
            "getUserPrivacySettingRules",
            json!({"@type":"userPrivacySettingRules","rules":[]}),
        );
    }
    let q = send(s, "getReadDatePrivacySettings");
    assert_eq!(q.as_object().unwrap().len(), 2);
    answer(s, &q, result);
}
fn snapshot(s: &State) -> Result<ReadDateSnapshot, String> {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::Privacy {
                generation: 1,
                event: E::ReadDateSnapshot { result },
            }) => Some(result.clone()),
            _ => None,
        })
        .expect("read date projection")
}
fn outcome(s: &State) -> Option<Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Settings(SE::Privacy {
            generation: 1,
            event: E::ReadDateChanged { outcome, .. },
        }) => Some(outcome.clone()),
        _ => None,
    })
}
fn has(s: &State, method: &str) -> bool {
    s.requests.iter().any(|v| kind(v) == method)
}
fn apply(s: &mut State, requested: bool) {
    let old = snapshot(s).unwrap();
    command(
        s,
        C::ApplyReadDate {
            revision: old.revision,
            previous: old.show_read_date,
            requested,
        },
    );
}
fn queued_write(s: &mut State) -> Value {
    read(s, native(true));
    apply(s, false);
    assert!(!has(s, "setReadDatePrivacySettings"));
    let preflight = send(s, "getReadDatePrivacySettings");
    answer(s, &preflight, native(true));
    take(s, "setReadDatePrivacySettings")
}

#[test]
fn read_date_native_account_read_is_explicit_and_requires_actual_boolean_owner() {
    let mut s = opened(true);
    assert!(!has(&s, "getReadDatePrivacySettings"));
    read(&mut s, native(false));
    let v = snapshot(&s).unwrap();
    assert!(!v.show_read_date && v.can_change);
    for malformed in [
        json!({"@type":"readDatePrivacySettings"}),
        json!({"@type":"readDatePrivacySettings","show_read_date":"false"}),
        json!({"@type":"readDatePrivacySettings","show_read_date":0}),
        json!({"@type":"readDatePrivacySettings","show_read_date":true,"invented_policy":false}),
        json!({"@type":"userPrivacySettingRules","rules":[]}),
    ] {
        read(&mut s, malformed);
        assert!(snapshot(&s).is_err());
        assert!(!has(&s, "setReadDatePrivacySettings"));
    }
    let mut s = opened(false);
    command(&mut s, C::Read);
    assert!(!has(&s, "getReadDatePrivacySettings"));
    assert!(snapshot(&s).is_err(), "No unverified account owner");
}
#[test]
fn read_date_native_exact_review_preflight_one_physical_write_and_authoritative_readback() {
    let mut s = opened(true);
    let wire = queued_write(&mut s);
    assert_eq!(snapshot(&s).unwrap().show_read_date, true);
    assert_eq!(wire["@type"], "setReadDatePrivacySettings");
    assert_eq!(wire["settings"], native(false));
    assert_eq!(wire.as_object().unwrap().len(), 3);
    assert!(s.allow_native_read_date_privacy_dispatch(&wire, Instant::now()));
    assert!(
        !s.allow_native_read_date_privacy_dispatch(&wire, Instant::now()),
        "No duplicated native set"
    );
    // No native read-date setter is an ordinary read/typing policy change.
    assert!(!has(&s, "viewMessages"));
    assert!(!has(&s, "sendChatAction"));
    // A competing ordinary privacy mutation cannot borrow the account owner.
    command(&mut s, C::Read);
    assert!(!has(&s, "getUserPrivacySettingRules"));
    answer(&mut s, &wire, json!({"@type":"ok"}));
    assert!(
        snapshot(&s).unwrap().show_read_date,
        "No optimistic local change on Ok"
    );
    assert_ne!(outcome(&s), Some(Outcome::Verified));
    let verify = send(&mut s, "getReadDatePrivacySettings");
    answer(&mut s, &verify, native(false));
    let now = snapshot(&s).unwrap();
    assert!(!now.show_read_date && now.can_change);
    assert_eq!(outcome(&s), Some(Outcome::Verified));
    assert!(!has(&s, "setReadDatePrivacySettings"));
}
#[test]
fn read_date_native_stale_or_malformed_preflight_never_requests_set() {
    for value in [
        native(false),
        json!({"@type":"readDatePrivacySettings"}),
        json!({"@type":"error","code":500}),
    ] {
        let mut s = opened(true);
        read(&mut s, native(true));
        let old = snapshot(&s).unwrap();
        command(
            &mut s,
            C::ApplyReadDate {
                revision: old.revision + 1,
                previous: true,
                requested: false,
            },
        );
        assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
        assert!(!has(&s, "getReadDatePrivacySettings"));
        apply(&mut s, false);
        assert!(!has(&s, "setReadDatePrivacySettings"));
        let q = send(&mut s, "getReadDatePrivacySettings");
        answer(&mut s, &q, value);
        assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
        assert!(!has(&s, "setReadDatePrivacySettings"));
        if let Ok(actual) = snapshot(&s) {
            assert!(!actual.can_change);
        }
    }
}
#[test]
fn read_date_native_physical_dispatch_rejects_stale_identity_connection_and_exact_payload_changes()
{
    for change in [
        "disconnect-reconnect",
        "identity",
        "authorization",
        "expired",
        "wrong bool",
        "missing bool",
        "null settings",
        "wrong method",
        "extra body",
    ] {
        let mut s = opened(true);
        let mut wire = queued_write(&mut s);
        match change {
            "disconnect-reconnect"=>{
                s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}}));
                s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
            }
            "identity"=>s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}})),
            "authorization"=>authorize(&mut s,"authorizationStateWaitPhoneNumber"),
            "expired"=>{},
            "wrong bool"=>wire["settings"]["show_read_date"]=json!(true),
            "missing bool"=>{wire["settings"].as_object_mut().unwrap().remove("show_read_date");},
            "null settings"=>wire["settings"]=Value::Null,
            "wrong method"=>wire["@type"]=json!("getChat"),
            "extra body"=>wire["other"]=json!(true),
            _=>unreachable!(),
        }
        let now = if change == "expired" {
            Instant::now() + Duration::from_secs(60)
        } else {
            Instant::now()
        };
        assert!(
            !s.allow_native_read_date_privacy_dispatch(&wire, now),
            "{change}"
        );
        assert!(!has(&s, "setReadDatePrivacySettings"), "{change}");
        assert_ne!(outcome(&s), Some(Outcome::Verified), "{change}");
    }
    let mut s = opened(true);
    assert!(!s.allow_native_read_date_privacy_dispatch(
        &json!({"@type":"setReadDatePrivacySettings","settings":native(false),"@extra":"inferred"}),
        Instant::now()
    ));
}
#[test]
fn read_date_native_mismatched_readback_and_wire_uncertainty_require_explicit_refresh() {
    for change in [
        "mismatch",
        "write timeout",
        "disconnect after wire",
        "native error",
        "malformed readback",
    ] {
        let mut s = opened(true);
        let wire = queued_write(&mut s);
        assert!(s.allow_native_read_date_privacy_dispatch(&wire, Instant::now()));
        match change {
            "write timeout"=>s.tick_settings(Instant::now()+Duration::from_secs(60)),
            "disconnect after wire"=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            "native error"=>answer(&mut s,&wire,json!({"@type":"error","code":500,"message":"synthetic failure"})),
            _=>{
                answer(&mut s,&wire,json!({"@type":"ok"}));
                let q=send(&mut s,"getReadDatePrivacySettings");
                answer(&mut s,&q,if change=="mismatch" {native(true)} else {json!({"@type":"readDatePrivacySettings"})});
            }
        }
        assert!(
            matches!(outcome(&s), Some(Outcome::Unverified(_))),
            "{change}"
        );
        if let Ok(v) = snapshot(&s) {
            assert!(!v.can_change, "{change}");
        }
        assert!(!has(&s, "setReadDatePrivacySettings"));
        assert!(
            !has(&s, "getReadDatePrivacySettings"),
            "No automatic retry/readback after unknown: {change}"
        );
        // Late exact replies cannot resurrect an unknown write owner.
        answer(&mut s, &wire, json!({"@type":"ok"}));
        assert!(
            matches!(outcome(&s), Some(Outcome::Unverified(_))),
            "{change}"
        );
        if change == "disconnect after wire" {
            s.consume(
                json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}),
            );
        }
        read(&mut s, native(false));
        assert!(snapshot(&s).unwrap().can_change);
        assert!(!has(&s, "setReadDatePrivacySettings"));
    }
}
#[test]
fn read_date_native_unsubmitted_replies_and_old_settings_generation_cannot_mutate() {
    let mut s = opened(true);
    read(&mut s, native(true));
    apply(&mut s, false);
    // An @extra reply is not evidence that a native request physically left
    // the actor. A forged preflight cannot generate a write.
    let preflight = take(&mut s, "getReadDatePrivacySettings");
    answer(&mut s, &preflight, native(true));
    assert!(!has(&s, "setReadDatePrivacySettings"));
    assert!(!s.allow_native_read_date_privacy_dispatch(&preflight, Instant::now()));
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    s.command(Command::Settings(SC::Browse { generation: 2 }));
    s.command(Command::Settings(SC::Privacy {
        generation: 1,
        action: C::ApplyReadDate {
            revision: 1,
            previous: true,
            requested: false,
        },
    }));
    assert!(!has(&s, "setReadDatePrivacySettings"));
}

#[test]
fn read_date_native_shared_account_owner_settles_competing_review_without_poisoning_duplicate() {
    let mut s = opened(true);
    read(&mut s, native(true));
    apply(&mut s, false);
    apply(&mut s, false);
    assert_eq!(
        s.requests
            .iter()
            .filter(|q| kind(q) == "getReadDatePrivacySettings")
            .count(),
        1
    );
    assert!(
        outcome(&s).is_none(),
        "Exact in-flight duplicate cannot falsely reject its original owner"
    );

    let mut s = opened(true);
    read(&mut s, native(true));
    // The existing rule was loaded as the exact simple Nobody policy.
    let revision = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::Privacy {
                event:
                    E::Snapshot {
                        setting: crate::privacy::Setting::PhoneNumber,
                        result: Ok(snapshot),
                    },
                ..
            }) => Some(snapshot.revision),
            _ => None,
        })
        .unwrap();
    command(
        &mut s,
        C::Apply {
            setting: crate::privacy::Setting::PhoneNumber,
            revision,
            previous: crate::privacy::Policy::Nobody,
            requested: crate::privacy::Policy::Everyone,
        },
    );
    assert!(has(&s, "getUserPrivacySettingRules"));
    apply(&mut s, false);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    assert!(!has(&s, "getReadDatePrivacySettings") && !has(&s, "setReadDatePrivacySettings"));
    assert!(
        has(&s, "getUserPrivacySettingRules"),
        "Competing review does not withdraw the original rule owner"
    );
}

#[test]
fn read_date_native_restriction_does_not_disable_normal_view_or_typing() {
    use crate::read_receipts::{
        Command as ViewCommand, Event as ViewEvent, Permit as ViewPermit, Stamp,
    };
    use crate::typing::{NORMAL_GENERATION, Permit as TypingPermit};
    let mut s = opened(true);
    let wire = queued_write(&mut s);
    assert!(s.allow_native_read_date_privacy_dispatch(&wire, Instant::now()));
    answer(&mut s, &wire, json!({"@type":"ok"}));
    let q = send(&mut s, "getReadDatePrivacySettings");
    answer(&mut s, &q, native(false));
    assert_eq!(outcome(&s), Some(Outcome::Verified));
    assert!(!snapshot(&s).unwrap().show_read_date);
    s.command(Command::Settings(SC::Dismiss { generation: 1 }));

    // Ordinary chat reopens under the same verified native account, with
    // an actual acknowledged open and history. Account read DATE privacy
    // is not an instruction to hide normal read marks or typing.
    s.consume(
        json!({"@type":"updateUser","user":{"id":11,"first_name":"Fixture","last_name":"Sender"}}),
    );
    s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Read fixture","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":1048576,"unread_count":1,"is_marked_as_unread":false}}));
    s.command(Command::OpenChat(11));
    reply(
        &mut s,
        "canSendMessageToUser",
        json!({"@type":"canSendMessageToUserResultOk"}),
    );
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let id = 5 << 20;
    history(&mut s, vec![raw(11, id, "Ordinary incoming text")]);
    let scope = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ReadReceipts(ViewEvent::Context { scope: Some(s) }) => Some(*s),
            _ => None,
        })
        .expect("normal read context remains active with restricted read timestamps");
    let stamp = Stamp::text_row(&s.view.rows[&id]).unwrap();
    s.command(Command::ReadReceipts(ViewCommand::View {
        scope,
        message_id: id,
        stamp,
        permit: ViewPermit::new(),
    }));
    let view = dispatch(&mut s, "viewMessages");
    assert_eq!(view["message_ids"], json!([id]));
    assert!(s.allow_native_receipt_dispatch(&view, Instant::now()));
    wire_reply(&mut s, &view, json!({"@type":"ok"}));
    s.consume(json!({"@type":"updateChatReadInbox","chat_id":11,"last_read_inbox_message_id":id,"unread_count":0}));

    let now = Instant::now();
    typing_pulse(&mut s, NORMAL_GENERATION, 11, 1, &TypingPermit::new(), now);
    let wires = dispatch_typing(&mut s, now);
    assert!(
        wires.iter().any(positive_typing),
        "Normal typing stays enabled"
    );
}

#[path = "archive_settings_tests.rs"]
mod archive_settings_tests;
