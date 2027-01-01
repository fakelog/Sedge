//! Native-shaped notification settings and clock fixtures; no account.
use super::*;
use crate::{
    ChatOrganizationAction as A, ChatOrganizationOutcome as O, MuteDuration as D,
    NotificationChoice as N,
};
fn choose(s: &mut State, g: u64, choice: N) {
    let a = A::Notifications(choice);
    assert!(org_inspect(s, 11, ChatList::Main, g, vec![]).contains(&a));
    org_change(s, 11, ChatList::Main, g, a);
}
fn submit(s: &mut State, settings: Value) -> Value {
    notification_reply(s, "getChat", notification_chat(settings));
    notification_wire(s, "setChatNotificationSettings")
}
fn timed(d: D, seconds: i32) -> Value {
    let mut v = org_settings();
    v["use_default_mute_for"] = json!(false);
    v["mute_for"] = json!(seconds);
    assert!(d.seconds() > 0);
    v
}
fn result(s: &State) -> Option<&O> {
    s.events.iter().rev().find_map(|e| match e {
        Event::ChatOrganizationResult { outcome, .. } => Some(outcome),
        _ => None,
    })
}
fn no_write(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert_ne!(kind(&q), "setChatNotificationSettings");
    }
}
#[test]
fn timed_presets_preserve_every_field_and_verify_native_countdown() {
    for d in D::ALL {
        let mut s = notification_fixture();
        choose(&mut s, 1, N::MuteFor(d));
        let q = submit(&mut s, org_settings());
        assert_eq!(q["chat_id"], 11);
        assert_eq!(q["notification_settings"], timed(d, d.seconds()));
        org_change(
            &mut s,
            11,
            ChatList::Main,
            1,
            A::Notifications(N::MuteFor(d)),
        );
        no_write(&mut s);
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        notification_reply(
            &mut s,
            "getChat",
            notification_chat(timed(d, d.seconds() - 1)),
        );
        assert_eq!(result(&s), Some(&O::Applied));
        let actions = org_inspect(&mut s, 11, ChatList::Main, 2, vec![]);
        assert!(actions.contains(&A::Notifications(N::Unmute)));
        assert!(actions.contains(&A::Notifications(N::Default)));
        assert!(
            D::ALL
                .iter()
                .all(|d| actions.contains(&A::Notifications(N::MuteFor(*d))))
        );
        org_change(&mut s, 11, ChatList::Main, 2, A::Notifications(N::Unmute));
        let q = submit(&mut s, timed(d, d.seconds() - 2));
        assert_eq!(q["notification_settings"], timed(d, 0));
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        notification_reply(&mut s, "getChat", notification_chat(timed(d, 0)));
        assert_eq!(result(&s), Some(&O::Applied));
        no_write(&mut s);
    }
}
#[test]
fn unrelated_native_change_or_changed_context_cancels_before_write() {
    let mut s = notification_fixture();
    choose(&mut s, 1, N::MuteFor(D::Hour));
    let mut changed = org_settings();
    changed["show_preview"] = true.into();
    notification_reply(&mut s, "getChat", notification_chat(changed.clone()));
    assert!(matches!(result(&s), Some(O::Failed(_))));
    no_write(&mut s);
    choose(&mut s, 2, N::MuteFor(D::Day));
    let q = submit(&mut s, changed.clone());
    changed["use_default_mute_for"] = false.into();
    changed["mute_for"] = D::Day.seconds().into();
    assert_eq!(q["notification_settings"], changed);
    let mut s = notification_fixture();
    choose(&mut s, 1, N::MuteFor(D::Day));
    notification_reply(&mut s, "getChat", notification_chat(org_settings()));
    // Actual live notification update changed revision before physical write.
    s.consume(json!({"@type":"updateChatNotificationSettings","chat_id":11,"notification_settings":timed(D::Hour,3599)}));
    assert!(matches!(result(&s), Some(O::Failed(_))));
    no_write(&mut s);
}
#[test]
fn mismatched_default_duration_or_unrelated_readback_never_reports_applied() {
    for mode in 0..4 {
        let mut s = notification_fixture();
        choose(&mut s, 1, N::MuteFor(D::Hour));
        let q = submit(&mut s, org_settings());
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        let mut read = timed(D::Hour, 3600);
        match mode {
            0 => read["use_default_mute_for"] = true.into(),
            1 => read["mute_for"] = json!(86400),
            2 => read["mute_for"] = json!(600),
            _ => read["sound_id"] = "different".into(),
        }
        // For the last case use a valid different TDLib ringtone ID.
        if mode == 3 {
            read["sound_id"] = "987".into();
        }
        notification_reply(&mut s, "getChat", notification_chat(read));
        assert_eq!(result(&s), Some(&O::AcceptedNeedsRefresh));
        no_write(&mut s);
        s.command(Command::InspectChatOrganization {
            chat_id: 11,
            list: ChatList::Main,
            generation: 2,
        });
        assert!(s.requests.iter().any(|q| kind(q) == "getChat"));
        no_write(&mut s);
    }
}
#[test]
fn indefinite_readback_requires_native_clock_sentinel_semantics() {
    let mut s = notification_fixture();
    choose(&mut s, 1, N::Mute);
    let q = submit(&mut s, org_settings());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let q = notification_wire(&mut s, "getOption");
    assert_eq!(q["name"], "unix_time");
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"optionValueInteger","value":"1800000000"}),
    );
    notification_reply(&mut s, "getChat", notification_chat(timed(D::Hour, 3600)));
    assert_eq!(result(&s), Some(&O::AcceptedNeedsRefresh));
    no_write(&mut s);
}
#[test]
fn exact_notification_envelope_and_single_pending_owner_remain_required() {
    let mut s = notification_fixture();
    choose(&mut s, 1, N::MuteFor(D::Hour));
    notification_reply(&mut s, "getChat", notification_chat(org_settings()));
    let request = s
        .requests
        .iter_mut()
        .find(|r| kind(r) == "setChatNotificationSettings")
        .unwrap();
    request["notification_settings"]["show_preview"] = true.into();
    no_write(&mut s);
    assert!(matches!(result(&s), Some(O::Failed(_))));
    let mut s = notification_fixture();
    choose(&mut s, 1, N::MuteFor(D::Hour));
    let q = submit(&mut s, org_settings());
    wire_reply(&mut s, &q, json!({"@type":"unexpected"}));
    assert!(matches!(result(&s), Some(O::Failed(_))));
    no_write(&mut s);
}
#[test]
fn verified_saved_messages_and_topic_context_are_not_chat_notification_targets() {
    let mut s = notification_fixture();
    let mut changed = notification_chat(org_settings());
    changed["view_as_topics"] = true.into();
    s.consume(json!({"@type":"updateNewChat","chat":changed}));
    assert!(
        !org_inspect(&mut s, 11, ChatList::Main, 1, vec![])
            .iter()
            .any(|a| matches!(a, A::Notifications(_)))
    );
    no_write(&mut s);
}

#[test]
fn native_unmute_expiry_does_not_schedule_an_application_write_and_stays_explicit() {
    let mut s = notification_fixture();
    choose(&mut s, 1, N::MuteFor(D::Hour));
    let q = submit(&mut s, org_settings());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    notification_reply(&mut s, "getChat", notification_chat(timed(D::Hour, 3599)));
    assert_eq!(result(&s), Some(&O::Applied));
    s.consume(json!({"@type":"updateChatNotificationSettings","chat_id":11,"notification_settings":timed(D::Hour,0)}));
    no_write(&mut s);
    let actions = org_inspect(&mut s, 11, ChatList::Main, 2, vec![]);
    assert!(!actions.contains(&A::Notifications(N::Unmute)));
    assert!(actions.contains(&A::Notifications(N::Default)));
}
#[test]
fn physically_submitted_notification_retains_exact_chat_when_user_navigates() {
    let mut s = notification_fixture();
    choose(&mut s, 1, N::MuteFor(D::Day));
    let q = submit(&mut s, org_settings());
    let mut other = org_chat(
        22,
        vec![org_position(ChatList::Main, "780", false)],
        0,
        false,
    );
    other["type"] = json!({"@type":"chatTypeBasicGroup","basic_group_id":22});
    s.consume(json!({"@type":"updateNewChat","chat":other}));
    s.command(Command::OpenChat(22));
    assert_eq!(s.view.chat, 22);
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let read = notification_wire(&mut s, "getChat");
    assert_eq!(read["chat_id"], 11);
    wire_reply(
        &mut s,
        &read,
        notification_chat(timed(D::Day, D::Day.seconds())),
    );
    assert_eq!(result(&s), Some(&O::Applied));
    assert_eq!(s.view.chat, 22);
    no_write(&mut s);
}
