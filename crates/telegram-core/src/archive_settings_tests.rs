//! Synthetic signed-schema account settings, no account or server mutation.
use super::*;
use crate::privacy::{ArchiveMode as M, ArchiveSettings as A, ArchiveSnapshot};
fn flags(unknown: bool, all: bool, folders: bool) -> A {
    A {
        archive_and_mute_unknown: unknown,
        keep_unmuted: all,
        keep_folder_chats: folders,
    }
}
fn raw(a: A) -> Value {
    json!({"@type":"archiveChatListSettings","archive_and_mute_new_chats_from_unknown_users":a.archive_and_mute_unknown,"keep_unmuted_chats_archived":a.keep_unmuted,"keep_chats_from_folders_archived":a.keep_folder_chats})
}
fn archive_snapshot(s: &State) -> Result<ArchiveSnapshot, String> {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Settings(SE::Privacy {
                generation: 1,
                event: E::ArchiveSnapshot { result },
            }) => Some(result.clone()),
            _ => None,
        })
        .expect("archive snapshot")
}
fn archive_outcome(s: &State) -> Option<Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Settings(SE::Privacy {
            generation: 1,
            event: E::ArchiveChanged { outcome, .. },
        }) => Some(outcome.clone()),
        _ => None,
    })
}
fn physical(s: &mut State, method: &str) -> Value {
    let q = s.next_native_request().expect("exact physical request");
    assert_eq!(kind(&q), method);
    q
}
fn open() -> State {
    let mut s = opened(true);
    read(&mut s, native(true));
    s
}
fn load_archive(s: &mut State, value: Value) {
    command(s, C::ReadArchive);
    let q = physical(s, "getArchiveChatListSettings");
    assert_eq!(q.as_object().unwrap().len(), 2);
    answer(s, &q, value);
}
fn review_archive(s: &mut State, requested: M) {
    let base = archive_snapshot(s).unwrap();
    command(
        s,
        C::ApplyArchive {
            revision: base.revision,
            previous: base.settings,
            requested,
        },
    );
}
fn preflight_archive(s: &mut State, previous: A, requested: M) {
    review_archive(s, requested);
    assert!(!has(s, "setArchiveChatListSettings"));
    let q = physical(s, "getArchiveChatListSettings");
    answer(s, &q, raw(previous));
}
fn settled_archive(s: &mut State, previous: A, requested: M) -> A {
    let expected = previous.with_mode(requested);
    preflight_archive(s, previous, requested);
    let q = physical(s, "setArchiveChatListSettings");
    assert_eq!(q["settings"], raw(expected));
    assert_eq!(q.as_object().unwrap().len(), 3);
    assert!(s.global_privacy_write_pending());
    answer(s, &q, json!({"@type":"ok"}));
    assert!(!s.global_privacy_write_pending());
    let q = physical(s, "getArchiveChatListSettings");
    answer(s, &q, raw(expected));
    assert_eq!(archive_outcome(s), Some(Outcome::Verified));
    assert_eq!(archive_snapshot(s).unwrap().settings, expected);
    assert!(s.next_native_request().is_none());
    expected
}
fn refresh_both(s: &mut State, archive: A, date: bool) {
    command(s, C::Read);
    for _ in 0..3 {
        reply(
            s,
            "getUserPrivacySettingRules",
            json!({"@type":"userPrivacySettingRules","rules":[]}),
        );
    }
    let q = physical(s, "getReadDatePrivacySettings");
    answer(s, &q, native(date));
    let q = physical(s, "getArchiveChatListSettings");
    answer(s, &q, raw(archive));
}
#[test]
fn archive_load_is_explicit_and_requires_verified_owner_and_each_native_boolean() {
    let mut s = open();
    assert!(!has(&s, "getArchiveChatListSettings"));
    let previous = flags(true, false, true);
    load_archive(&mut s, raw(previous));
    assert_eq!(archive_snapshot(&s).unwrap().settings, previous);
    for malformed in [
        json!({"@type":"archiveChatListSettings","archive_and_mute_new_chats_from_unknown_users":false,"keep_unmuted_chats_archived":false}),
        json!({"@type":"archiveChatListSettings","archive_and_mute_new_chats_from_unknown_users":"false","keep_unmuted_chats_archived":false,"keep_chats_from_folders_archived":true}),
        json!({"@type":"archiveChatListSettings","archive_and_mute_new_chats_from_unknown_users":false,"keep_unmuted_chats_archived":false,"keep_chats_from_folders_archived":true,"new_field":true}),
        native(true),
    ] {
        load_archive(&mut s, malformed);
        assert!(archive_snapshot(&s).is_err());
        assert!(!has(&s, "setArchiveChatListSettings"));
    }
    let mut s = opened(false);
    command(&mut s, C::Read);
    command(&mut s, C::ReadArchive);
    assert!(archive_snapshot(&s).is_err());
    assert!(!has(&s, "getArchiveChatListSettings"));
    let mut s = opened(true);
    command(&mut s, C::ReadArchive);
    assert!(archive_snapshot(&s).is_err());
    assert!(!has(&s, "getArchiveChatListSettings"));
}
#[test]
fn all_archive_modes_preserve_gated_flag_and_dormant_folder_bit_through_exact_native_readback() {
    for unknown in [false, true] {
        for folders in [false, true] {
            let mut s = open();
            let previous = flags(unknown, false, folders);
            load_archive(&mut s, raw(previous));
            let all = settled_archive(&mut s, previous, M::KeepAll);
            assert_eq!(all, flags(unknown, true, folders));
            review_archive(&mut s, M::KeepAll);
            assert!(matches!(archive_outcome(&s), Some(Outcome::Rejected(_))));
            assert!(s.next_native_request().is_none());
            // Leaving the dominating mode explicitly chooses the folder behavior.
            let folder = settled_archive(&mut s, all, M::KeepFolderChats);
            assert_eq!(folder, flags(unknown, false, true));
            let ordinary = settled_archive(&mut s, folder, M::ReturnUnmuted);
            assert_eq!(ordinary, flags(unknown, false, false));
            for method in [
                "addChatToList",
                "setChatNotificationSettings",
                "viewMessages",
                "sendChatAction",
            ] {
                assert!(!has(&s, method));
            }
        }
    }
}
#[test]
fn exact_preflight_checks_even_dormant_and_gated_flags_and_rejects_stale_review() {
    for changed in [
        flags(false, true, true),
        flags(true, false, true),
        flags(true, true, false),
    ] {
        let mut s = open();
        let old = flags(true, true, true);
        load_archive(&mut s, raw(old));
        review_archive(&mut s, M::ReturnUnmuted);
        let q = physical(&mut s, "getArchiveChatListSettings");
        answer(&mut s, &q, raw(changed));
        assert!(matches!(archive_outcome(&s), Some(Outcome::Rejected(_))));
        assert!(!archive_snapshot(&s).unwrap().can_change);
        assert!(s.next_native_request().is_none());
    }
    let mut s = open();
    let old = flags(false, false, false);
    load_archive(&mut s, raw(old));
    let base = archive_snapshot(&s).unwrap();
    load_archive(&mut s, raw(old));
    command(
        &mut s,
        C::ApplyArchive {
            revision: base.revision,
            previous: base.settings,
            requested: M::KeepAll,
        },
    );
    assert!(matches!(archive_outcome(&s), Some(Outcome::Rejected(_))));
    assert!(s.next_native_request().is_none());
}
#[test]
fn physical_archive_write_envelope_and_native_account_context_fail_closed() {
    for variant in 0..8 {
        let mut s = open();
        let old = flags(true, false, true);
        load_archive(&mut s, raw(old));
        preflight_archive(&mut s, old, M::KeepAll);
        match variant {
            0=>s.requests.iter_mut().find(|q|kind(q)=="setArchiveChatListSettings").unwrap()["settings"]["archive_and_mute_new_chats_from_unknown_users"]=json!(false),
            1=>s.requests.iter_mut().find(|q|kind(q)=="setArchiveChatListSettings").unwrap()["settings"]["keep_chats_from_folders_archived"]=json!(false),
            2=>s.requests.iter_mut().find(|q|kind(q)=="setArchiveChatListSettings").unwrap()["settings"]=Value::Null,
            3=>s.requests.iter_mut().find(|q|kind(q)=="setArchiveChatListSettings").unwrap()["user_id"]=json!(901),
            4=>s.requests.iter_mut().find(|q|kind(q)=="setArchiveChatListSettings").unwrap()["@type"]=json!("setReadDatePrivacySettings"),
            5=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            6=>s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}})),
            _=>s.tick_settings(Instant::now()+Duration::from_secs(60)),
        }
        assert!(s.next_native_request().is_none(), "{variant}");
        assert!(!s.global_privacy_write_pending());
        s.tick_settings(Instant::now() + Duration::from_secs(60));
        assert!(
            matches!(archive_outcome(&s), Some(Outcome::Rejected(_))),
            "{variant}"
        );
    }
    let mut s = open();
    assert!(!s.allow_native_archive_dispatch(
        &json!({"@type":"setArchiveChatListSettings","settings":raw(flags(false,true,false))}),
        Instant::now()
    ));
}
#[test]
fn tagged_ok_requires_exact_current_readback_not_just_effective_mode() {
    let old = flags(true, false, true);
    for actual in [
        raw(flags(false, true, true)),
        raw(flags(true, true, false)),
        raw(flags(true, false, true)),
        json!({"@type":"archiveChatListSettings"}),
    ] {
        let mut s = open();
        load_archive(&mut s, raw(old));
        preflight_archive(&mut s, old, M::KeepAll);
        let q = physical(&mut s, "setArchiveChatListSettings");
        assert!(s.global_privacy_write_pending());
        answer(&mut s, &q, json!({"@type":"ok"}));
        assert!(!s.global_privacy_write_pending());
        let q = physical(&mut s, "getArchiveChatListSettings");
        answer(&mut s, &q, actual);
        assert!(matches!(archive_outcome(&s), Some(Outcome::Unverified(_))));
        if let Ok(v) = archive_snapshot(&s) {
            assert!(!v.can_change);
        }
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn archive_and_read_date_share_one_account_mutation_owner_in_both_directions() {
    let mut s = open();
    let old = flags(true, false, true);
    load_archive(&mut s, raw(old));
    review_archive(&mut s, M::KeepAll);
    review_archive(&mut s, M::KeepAll);
    assert!(
        archive_outcome(&s).is_none(),
        "identical review cannot poison original owner"
    );
    apply(&mut s, false);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    assert!(!has(&s, "setReadDatePrivacySettings"));
    let q = physical(&mut s, "getArchiveChatListSettings");
    answer(&mut s, &q, raw(old));
    let q = physical(&mut s, "setArchiveChatListSettings");
    assert!(s.global_privacy_write_pending());
    apply(&mut s, false);
    assert!(!has(&s, "getReadDatePrivacySettings"));
    answer(&mut s, &q, json!({"@type":"ok"}));
    apply(&mut s, false);
    assert!(
        !has(&s, "getReadDatePrivacySettings"),
        "verify stage owns account gate even after terminal"
    );
    let q = physical(&mut s, "getArchiveChatListSettings");
    let all = old.with_mode(M::KeepAll);
    answer(&mut s, &q, raw(all));
    assert_eq!(archive_outcome(&s), Some(Outcome::Verified));
    apply(&mut s, false);
    review_archive(&mut s, M::ReturnUnmuted);
    assert!(matches!(archive_outcome(&s), Some(Outcome::Rejected(_))));
    assert!(!has(&s, "getArchiveChatListSettings"));
    let q = physical(&mut s, "getReadDatePrivacySettings");
    answer(&mut s, &q, native(true));
    let q = physical(&mut s, "setReadDatePrivacySettings");
    review_archive(&mut s, M::ReturnUnmuted);
    assert!(!has(&s, "setArchiveChatListSettings"));
    answer(&mut s, &q, json!({"@type":"ok"}));
    review_archive(&mut s, M::ReturnUnmuted);
    assert!(!has(&s, "getArchiveChatListSettings"));
    let q = physical(&mut s, "getReadDatePrivacySettings");
    answer(&mut s, &q, native(false));
    assert_eq!(outcome(&s), Some(Outcome::Verified));
    assert!(!s.global_privacy_write_pending());
    assert!(s.next_native_request().is_none());
    assert_eq!(
        settled_archive(&mut s, all, M::ReturnUnmuted),
        flags(true, false, false)
    );
}
#[test]
fn timed_out_native_global_write_latches_both_setters_until_exact_terminal_or_closed() {
    let mut s = open();
    let old = flags(true, false, true);
    load_archive(&mut s, raw(old));
    preflight_archive(&mut s, old, M::KeepAll);
    let archive_wire = physical(&mut s, "setArchiveChatListSettings");
    let all = old.with_mode(M::KeepAll);
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    assert!(s.global_privacy_write_pending());
    assert!(matches!(archive_outcome(&s), Some(Outcome::Unverified(_))));
    refresh_both(&mut s, all, true);
    assert!(!archive_snapshot(&s).unwrap().can_change && !snapshot(&s).unwrap().can_change);
    review_archive(&mut s, M::ReturnUnmuted);
    apply(&mut s, false);
    assert!(s.next_native_request().is_none());
    s.consume(json!({"@type":"ok","@extra":"999999"}));
    assert!(s.global_privacy_write_pending());
    answer(&mut s, &archive_wire, json!({"@type":"ok"}));
    assert!(!s.global_privacy_write_pending());
    assert!(!archive_snapshot(&s).unwrap().can_change);
    refresh_both(&mut s, all, true);
    assert!(archive_snapshot(&s).unwrap().can_change && snapshot(&s).unwrap().can_change);
    apply(&mut s, false);
    let q = physical(&mut s, "getReadDatePrivacySettings");
    answer(&mut s, &q, native(true));
    let date_wire = physical(&mut s, "setReadDatePrivacySettings");
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    assert!(s.global_privacy_write_pending());
    refresh_both(&mut s, all, false);
    review_archive(&mut s, M::ReturnUnmuted);
    apply(&mut s, true);
    assert!(s.next_native_request().is_none());
    // A stale/foreign ack must not settle the second global write.
    answer(&mut s, &archive_wire, json!({"@type":"ok"}));
    assert!(s.global_privacy_write_pending());
    answer(
        &mut s,
        &date_wire,
        json!({"@type":"error","code":500,"message":"synthetic"}),
    );
    assert!(!s.global_privacy_write_pending());
    refresh_both(&mut s, all, false);
    preflight_archive(&mut s, all, M::ReturnUnmuted);
    let q = physical(&mut s, "setArchiveChatListSettings");
    assert!(s.global_privacy_write_pending());
    authorize(&mut s, "authorizationStateClosing");
    assert!(s.global_privacy_write_pending());
    authorize(&mut s, "authorizationStateClosed");
    assert!(!s.global_privacy_write_pending());
    answer(&mut s, &q, json!({"@type":"ok"}));
    assert!(s.next_native_request().is_none());
}
#[test]
fn unsubmitted_reply_and_duplicate_physical_write_cannot_claim_global_gate() {
    let mut s = open();
    let old = flags(false, false, false);
    load_archive(&mut s, raw(old));
    review_archive(&mut s, M::KeepAll);
    let preflight = take(&mut s, "getArchiveChatListSettings");
    answer(&mut s, &preflight, raw(old));
    assert!(!has(&s, "setArchiveChatListSettings"));
    assert!(!s.allow_native_archive_dispatch(&preflight, Instant::now()));
    s.tick_settings(Instant::now() + Duration::from_secs(60));
    assert!(matches!(archive_outcome(&s), Some(Outcome::Rejected(_))));
    assert!(!s.global_privacy_write_pending());
    load_archive(&mut s, raw(old));
    preflight_archive(&mut s, old, M::KeepAll);
    let q = physical(&mut s, "setArchiveChatListSettings");
    assert!(!s.allow_native_archive_dispatch(&q, Instant::now()));
    assert!(s.global_privacy_write_pending());
    answer(
        &mut s,
        &q,
        json!({"@type":"error","code":403,"message":"synthetic"}),
    );
    assert!(!s.global_privacy_write_pending());
    assert!(matches!(archive_outcome(&s), Some(Outcome::Unverified(_))));
    assert!(s.next_native_request().is_none());
}
