use super::*;
use crate::settings::{DeviceSession, SettingsCommand as C, SettingsEvent as E, Termination};
use std::time::{Duration, Instant};

const CURRENT: i64 = i64::MAX;
const OTHER: i64 = i64::MIN + 17;
fn device(id: i64, current: bool, name: &str) -> Value {
    json!({"@type":"session","id":id.to_string(),"is_current":current,"is_unconfirmed":false,"is_password_pending":false,
        "application_name":"Fixture","application_version":"3","device_model":name,"platform":"Linux","system_version":"1",
        "log_in_date":123,"last_active_date":456,"ip_address":"HIDDEN_IP","location":"HIDDEN_LOCATION"})
}
fn list(rows: Vec<Value>) -> Value {
    json!({"@type":"sessions","sessions":rows,"inactive_session_ttl_days":60})
}
fn roster() -> Value {
    // Intentionally put current second. Preserve server order.
    list(vec![
        device(OTHER, false, "Other"),
        device(CURRENT, true, "Current"),
        device(42, false, "Third"),
    ])
}
fn profile() -> Value {
    json!({"@type":"user","id":55,"first_name":"Fixture","last_name":"Owner",
        "phone_number":"12345678901","usernames":{"active_usernames":["sedge_example","second_name"],"disabled_usernames":["never_show"]}})
}
fn browse(s: &mut State, g: u64) {
    s.command(Command::Settings(C::Browse { generation: g }));
}
fn current_rows(s: &State) -> Vec<DeviceSession> {
    s.events
        .iter()
        .rev()
        .find_map(|e| {
            if let Event::Settings(E::Devices { result: Ok(l), .. }) = e {
                Some(l.sessions.clone())
            } else {
                None
            }
        })
        .unwrap()
}
fn selected(s: &State, id: i64) -> DeviceSession {
    current_rows(s).into_iter().find(|s| s.id == id).unwrap()
}
fn loaded() -> State {
    let mut s = ready();
    s.requests.clear();
    browse(&mut s, 1);
    reply(&mut s, "getMe", profile());
    reply(&mut s, "getActiveSessions", roster());
    reply(
        &mut s,
        "getBusinessConnectedBot",
        json!({"@type":"error","code":404}),
    );
    s
}
fn terminate(s: &mut State, session: DeviceSession, g: u64) {
    s.command(Command::Settings(C::Terminate {
        generation: g,
        session,
    }))
}
fn outcome(s: &State) -> Option<&Termination> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Settings(E::Termination { result, .. }) => Some(result),
        _ => None,
    })
}
fn submit(s: &mut State) {
    let selection = selected(s, OTHER);
    terminate(s, selection, 1);
    assert_eq!(s.requests.len(), 1);
    assert_eq!(s.requests[0]["@type"], "getActiveSessions");
    reply(s, "getActiveSessions", roster());
    assert_eq!(s.requests.len(), 1);
    assert_eq!(s.requests[0]["@type"], "terminateSession");
    assert_eq!(s.requests[0]["session_id"], OTHER.to_string());
}
#[test]
fn settings_browse_is_explicit_and_only_projects_needed_metadata() {
    let mut s = ready();
    s.requests.clear();
    assert!(s.requests.is_empty());
    browse(&mut s, 1);
    assert_eq!(
        s.requests.iter().map(|r| kind(r)).collect::<Vec<_>>(),
        ["getMe", "getActiveSessions", "getBusinessConnectedBot"]
    );
    reply(&mut s, "getMe", profile());
    assert!(
        matches!(s.events.back(),Some(Event::Settings(E::Profile{generation:1,result:Ok(p)})) if p.name=="Fixture Owner"&&p.active_usernames==["sedge_example","second_name"]&&p.masked_phone.as_deref()==Some("•••• 01")&&!format!("{p:?}").contains("12345678901"))
    );
    reply(&mut s, "getActiveSessions", roster());
    assert_eq!(
        current_rows(&s).iter().map(|s| s.id).collect::<Vec<_>>(),
        [OTHER, CURRENT, 42]
    );
    for row in current_rows(&s) {
        assert!(!format!("{row:?}").contains("HIDDEN_"));
    }
    reply(
        &mut s,
        "getBusinessConnectedBot",
        json!({"@type":"businessConnectedBotInfo","bot":{"@type":"businessConnectedBot","bot_user_id":999},"location":"PRIVATE","device_model":"PRIVATE"}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::Settings(E::BusinessBot{generation:1,result:Ok(Some(bot))}))if bot.user_id==999)
    );
    assert!(s.requests.is_empty());
}
#[test]
fn termination_requires_selected_noncurrent_review_and_fresh_identity() {
    let mut s = loaded();
    let current = selected(&s, CURRENT);
    terminate(&mut s, current, 1);
    assert!(s.requests.is_empty());
    let mut foreign = selected(&s, OTHER);
    foreign.id = 101;
    terminate(&mut s, foreign, 1);
    assert!(s.requests.is_empty());
    let selection = selected(&s, OTHER);
    terminate(&mut s, selection.clone(), 1);
    terminate(&mut s, selection, 1);
    assert_eq!(s.requests.len(), 1);
    let mut changed = roster();
    changed["sessions"][0]["device_model"] = json!("Different");
    reply(&mut s, "getActiveSessions", changed);
    assert!(s.requests.is_empty());
    assert!(matches!(outcome(&s), Some(Termination::Rejected(_))));
}
#[test]
fn legitimate_last_active_change_does_not_change_device_identity() {
    let mut s = loaded();
    let selection = selected(&s, OTHER);
    terminate(&mut s, selection, 1);
    let mut fresh = roster();
    fresh["sessions"][0]["last_active_date"] = json!(908);
    reply(&mut s, "getActiveSessions", fresh);
    assert_eq!(s.requests[0]["@type"], "terminateSession");
    assert_eq!(s.requests[0]["session_id"], OTHER.to_string());
}
#[test]
fn ok_alone_is_not_termination_and_exact_absence_is_required() {
    let mut s = loaded();
    submit(&mut s);
    reply(&mut s, "terminateSession", json!({"@type":"ok"}));
    assert!(outcome(&s).is_none());
    assert_eq!(s.requests.len(), 1);
    assert_eq!(s.requests[0]["@type"], "getActiveSessions");
    reply(
        &mut s,
        "getActiveSessions",
        list(vec![
            device(CURRENT, true, "Current"),
            device(42, false, "Third"),
        ]),
    );
    assert!(matches!(outcome(&s), Some(Termination::Verified)));
    assert!(s.requests.is_empty());
}
#[test]
fn acknowledged_but_still_present_or_unknown_never_reports_success_or_retries() {
    for fresh in [
        roster(),
        json!({"@type":"error","code":500}),
        list(vec![device(42, false, "Third")]),
        list(vec![
            device(123, true, "Different account"),
            device(42, false, "Third"),
        ]),
    ] {
        let mut s = loaded();
        submit(&mut s);
        reply(&mut s, "terminateSession", json!({"@type":"ok"}));
        reply(&mut s, "getActiveSessions", fresh);
        assert!(matches!(outcome(&s), Some(Termination::Unverified(_))));
        assert!(s.requests.is_empty());
    }
}
#[test]
fn malformed_or_rounded_ids_are_not_valid_evidence_of_absence() {
    for value in [
        json!(OTHER),
        json!("+123"),
        json!("0123"),
        json!("9223372036854775808"),
        json!("0"),
    ] {
        let mut s = loaded();
        submit(&mut s);
        reply(&mut s, "terminateSession", json!({"@type":"ok"}));
        let mut fresh = roster();
        fresh["sessions"][0]["id"] = value;
        reply(&mut s, "getActiveSessions", fresh);
        assert!(matches!(outcome(&s), Some(Termination::Unverified(_))));
    }
    let mut s = loaded();
    let selection = selected(&s, OTHER);
    terminate(&mut s, selection, 1);
    let mut fresh = roster();
    fresh["sessions"][0]["is_current"] = json!(true);
    reply(&mut s, "getActiveSessions", fresh);
    assert!(s.requests.is_empty());
}
#[test]
fn refresh_and_dismiss_discard_stale_correlated_replies() {
    let mut s = ready();
    s.requests.clear();
    browse(&mut s, 1);
    browse(&mut s, 2);
    reply(&mut s, "getMe", profile());
    reply(&mut s, "getActiveSessions", roster());
    reply(
        &mut s,
        "getBusinessConnectedBot",
        json!({"@type":"error","code":404}),
    );
    assert!(!s.events.iter().any(|e| matches!(e, Event::Settings(_))));
    s.command(Command::Settings(C::Dismiss { generation: 2 }));
    reply(&mut s, "getMe", profile());
    reply(&mut s, "getActiveSessions", roster());
    reply(
        &mut s,
        "getBusinessConnectedBot",
        json!({"@type":"error","code":404}),
    );
    assert!(!s.events.iter().any(|e| matches!(e, Event::Settings(_))));
}
#[test]
fn authorization_change_invalidates_preflight_before_any_mutation() {
    let mut s = loaded();
    let selection = selected(&s, OTHER);
    terminate(&mut s, selection, 1);
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    reply(&mut s, "getActiveSessions", roster());
    assert!(s.requests.is_empty());
}
#[test]
fn timeout_post_ack_is_unverified_and_late_reply_is_ignored() {
    let mut s = loaded();
    submit(&mut s);
    reply(&mut s, "terminateSession", json!({"@type":"ok"}));
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    assert!(matches!(outcome(&s), Some(Termination::Unverified(_))));
    reply(
        &mut s,
        "getActiveSessions",
        list(vec![device(CURRENT, true, "Current")]),
    );
    assert!(matches!(outcome(&s), Some(Termination::Unverified(_))));
    assert!(s.requests.is_empty());
}
#[test]
fn rejected_terminate_does_not_retry_or_claim_success() {
    let mut s = loaded();
    submit(&mut s);
    reply(
        &mut s,
        "terminateSession",
        json!({"@type":"error","code":403,"message":"Private data"}),
    );
    assert!(
        matches!(outcome(&s),Some(Termination::Rejected(reason))if !reason.contains("Private data"))
    );
    assert!(s.requests.is_empty());
}

#[test]
fn preflight_different_current_session_clears_the_roster_without_termination() {
    let mut s = loaded();
    let selection = selected(&s, OTHER);
    terminate(&mut s, selection.clone(), 1);
    reply(
        &mut s,
        "getActiveSessions",
        list(vec![
            device(123, true, "Different account"),
            device(OTHER, false, "Other"),
        ]),
    );
    assert!(matches!(outcome(&s), Some(Termination::Rejected(_))));
    assert!(
        s.events
            .iter()
            .rev()
            .any(|e| matches!(e, Event::Settings(E::Devices { result: Err(_), .. })))
    );
    terminate(&mut s, selection, 1);
    assert!(s.requests.is_empty());
}

#[test]
fn missing_preflight_and_termination_ack_have_distinct_outcomes() {
    let mut s = loaded();
    let selected = selected(&s, OTHER);
    terminate(&mut s, selected, 1);
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    assert!(matches!(outcome(&s), Some(Termination::Rejected(_))));
    reply(&mut s, "getActiveSessions", roster());
    assert!(s.requests.is_empty());
    let mut s = loaded();
    submit(&mut s);
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    assert!(matches!(outcome(&s), Some(Termination::Unverified(_))));
    reply(&mut s, "terminateSession", json!({"@type":"ok"}));
    assert!(
        s.requests.is_empty(),
        "late ACK does not automatically retry or verify a timed-out request"
    );
}

#[test]
fn account_close_drops_queued_device_termination_before_dispatch() {
    let mut s = loaded();
    submit(&mut s);
    // A successful preflight may have staged the write in the same receive burst.
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert!(!s.requests.iter().any(|q| kind(q) == "terminateSession"));
}
