use super::*;
use crate::{
    group_info::{Command as C, Event as E, Field, Outcome, Review},
    members::MemberKind as K,
};
const CHAT: i64 = 42;
const GROUP: i64 = 76;
const OWN: i64 = 900;
const NAME: &str = "Garden";
const ABOUT: &str = "A group for gardening";
fn native_chat(k: K, title: &str) -> Value {
    json!({"@type":"chat","id":CHAT,"title":title,"type":if k==K::BasicGroup{json!({"@type":"chatTypeBasicGroup","basic_group_id":GROUP})}else{json!({"@type":"chatTypeSupergroup","supergroup_id":GROUP,"is_channel":k==K::Channel})},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true,"can_change_info":true}})
}
fn status(admin: bool, change: bool) -> Value {
    if admin {
        json!({"@type":"chatMemberStatusAdministrator","rights":{"@type":"chatAdministratorRights","can_change_info":change,"is_anonymous":false}})
    } else {
        json!({"@type":"chatMemberStatusMember","member_until_date":0})
    }
}
fn native_group(k: K, role: Value) -> Value {
    if k == K::BasicGroup {
        json!({"@type":"basicGroup","id":GROUP,"is_active":true,"upgraded_to_supergroup_id":0,"member_count":5,"status":role})
    } else {
        json!({"@type":"supergroup","id":GROUP,"status":role,"member_count":5,"is_channel":k==K::Channel,"is_forum":false,"is_broadcast_group":false,"is_direct_messages_group":false,"paid_message_star_count":0})
    }
}
fn full(k: K, desc: &str) -> Value {
    json!({"@type":if k==K::BasicGroup{"basicGroupFullInfo"}else{"supergroupFullInfo"},"description":desc,"invite_link":{"invite_link":"DO_NOT_DISPLAY_INVITE"}})
}
fn setup(k: K, role: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateNewChat","chat":native_chat(k,NAME)}));
    update_role(&mut s, k, role);
    s.command(Command::OpenChat(CHAT));
    s.requests.clear();
    s.events.clear();
    s
}
fn update_role(s: &mut State, k: K, role: Value) {
    if k == K::BasicGroup {
        s.consume(json!({"@type":"updateBasicGroup","basic_group":native_group(k,role)}));
    } else {
        s.consume(json!({"@type":"updateSupergroup","supergroup":native_group(k,role)}));
    }
}
fn update_desc(s: &mut State, k: K, value: &str) {
    if k == K::BasicGroup {
        s.consume(json!({"@type":"updateBasicGroupFullInfo","basic_group_id":GROUP,"basic_group_full_info":full(k,value)}));
    } else {
        s.consume(json!({"@type":"updateSupergroupFullInfo","supergroup_id":GROUP,"supergroup_full_info":full(k,value)}));
    }
}
fn update_title(s: &mut State, value: &str) {
    s.consume(json!({"@type":"updateChatTitle","chat_id":CHAT,"title":value}));
}
fn browse(s: &mut State, g: u64) {
    s.command(Command::GroupInfo(C::Browse {
        chat_id: CHAT,
        generation: g,
    }));
}
fn preflight(s: &mut State, k: K, role: Value, title: &str, desc: &str) {
    reply(s, "getChat", native_chat(k, title));
    reply(
        s,
        if k == K::BasicGroup {
            "getBasicGroup"
        } else {
            "getSupergroup"
        },
        native_group(k, role),
    );
    reply(
        s,
        if k == K::BasicGroup {
            "getBasicGroupFullInfo"
        } else {
            "getSupergroupFullInfo"
        },
        full(k, desc),
    );
}
fn visible(s: &State, g: u64) -> Option<&crate::group_info::Info> {
    s.events.iter().rev().find_map(|e| match e {
        Event::GroupInfo(E::Ready {
            generation,
            result: Ok(info),
            ..
        }) if *generation == g => Some(info),
        _ => None,
    })
}
fn review(s: &mut State, g: u64, k: K, role: Value, field: Field, desired: &str) -> Review {
    s.command(Command::GroupInfo(C::Review {
        chat_id: CHAT,
        generation: g,
        field,
        desired: desired.into(),
    }));
    preflight(s, k, role, NAME, ABOUT);
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::GroupInfo(E::Review {
                generation, review, ..
            }) if *generation == g => Some(review.clone()),
            _ => None,
        })
        .expect("exact review")
}
fn confirm(s: &mut State, g: u64, token: u64) {
    s.command(Command::GroupInfo(C::Confirm {
        chat_id: CHAT,
        generation: g,
        token,
    }));
}
fn outcome(s: &State, g: u64) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::GroupInfo(E::Settled {
            generation,
            outcome,
            ..
        }) if *generation == g => Some(outcome),
        _ => None,
    })
}
fn writes(s: &State) -> usize {
    s.requests
        .iter()
        .filter(|q| matches!(kind(q), "setChatTitle" | "setChatDescription"))
        .count()
}
fn physical(s: &mut State) -> Value {
    while let Some(q) = s.next_native_request() {
        if matches!(kind(&q), "setChatTitle" | "setChatDescription") {
            return q;
        }
    }
    panic!("actual native dispatch")
}
#[test]
fn title_and_description_require_individual_review_confirm_native_ack_and_exact_readback() {
    for (k, field, desired) in [
        (K::BasicGroup, Field::Title, "Garden club"),
        (K::Supergroup, Field::Description, ""),
    ] {
        let role = status(true, true);
        let mut s = setup(k, role.clone());
        browse(&mut s, 1);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        let info = visible(&s, 1).expect("native info");
        assert!(info.editable);
        assert_eq!(info.title, NAME);
        assert_eq!(info.description, ABOUT);
        assert_eq!(writes(&s), 0);
        let r = review(&mut s, 1, k, role.clone(), field, desired);
        assert_eq!(r.before, if field == Field::Title { NAME } else { ABOUT });
        assert_eq!(r.after, desired);
        confirm(&mut s, 1, r.token + 1);
        assert_eq!(writes(&s), 0);
        confirm(&mut s, 1, r.token);
        assert_eq!(writes(&s), 0);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        assert_eq!(writes(&s), 1);
        // A read-time action is a distinct private-message capability, never
        // an alternate path through a group profile review or its native owner.
        s.command(Command::MessageReadDate(
            crate::message_read_date::Command::Lookup {
                chat_id: CHAT,
                message_id: 5 << 20,
                generation: 1,
            },
        ));
        assert!(s.group_info_open() && !s.read_date_active());
        assert_eq!(writes(&s), 1);
        assert!(
            !s.requests
                .iter()
                .any(|r| r["@type"] == "getMessageReadDate")
        );
        let wire = physical(&mut s);
        assert_eq!(wire["chat_id"], CHAT);
        if field == Field::Title {
            assert_eq!(wire["@type"], "setChatTitle");
            assert_eq!(wire["title"], desired);
            update_title(&mut s, desired);
        } else {
            assert_eq!(wire["@type"], "setChatDescription");
            assert_eq!(wire["description"], desired);
            update_desc(&mut s, k, desired);
        }
        assert!(
            outcome(&s, 1).is_none(),
            "a matching optimistic update is not native acknowledgment"
        );
        wire_reply(&mut s, &wire, json!({"@type":"ok"}));
        assert!(outcome(&s, 1).is_none());
        let (title, desc) = if field == Field::Title {
            (desired, ABOUT)
        } else {
            (NAME, desired)
        };
        preflight(&mut s, k, role.clone(), title, desc);
        assert!(
            matches!(outcome(&s,1),Some(Outcome::Saved(i))if i.title==title&&i.description==desc)
        );
        assert!(!s.group_info_open());
        assert_eq!(writes(&s), 0);
    }
}
#[test]
fn member_rights_and_channels_never_authorize_group_profile_mutation() {
    for (k, role) in [
        (K::BasicGroup, status(false, false)),
        (K::Supergroup, status(true, false)),
        (K::Channel, status(true, true)),
    ] {
        let mut s = setup(k, role.clone());
        browse(&mut s, 1);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        assert!(!visible(&s, 1).unwrap().editable);
        s.command(Command::GroupInfo(C::Review {
            chat_id: CHAT,
            generation: 1,
            field: Field::Title,
            desired: "Other".into(),
        }));
        confirm(&mut s, 1, 1);
        assert_eq!(writes(&s), 0);
        assert!(s.requests.is_empty());
    }
    let mut s = setup(K::Supergroup, status(true, true));
    browse(&mut s, 1);
    reply(&mut s, "getChat", native_chat(K::Supergroup, NAME));
    let mut group = native_group(K::Supergroup, status(true, true));
    group["is_forum"] = json!(true);
    reply(&mut s, "getSupergroup", group);
    reply(&mut s, "getSupergroupFullInfo", full(K::Supergroup, ABOUT));
    assert!(!visible(&s, 1).unwrap().editable);
}
#[test]
fn live_title_description_or_role_changes_invalidate_old_reviews_and_queued_write_without_dispatch()
{
    for changed in 0..3 {
        let k = K::Supergroup;
        let role = status(true, true);
        let mut s = setup(k, role.clone());
        browse(&mut s, 1);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        let r = review(&mut s, 1, k, role.clone(), Field::Title, "New title");
        confirm(&mut s, 1, r.token);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        assert_eq!(writes(&s), 1);
        match changed {
            0 => update_title(&mut s, "Other title"),
            1 => update_desc(&mut s, k, "Other description"),
            _ => update_role(&mut s, k, status(true, false)),
        };
        assert_eq!(writes(&s), 0);
        assert!(matches!(outcome(&s, 1), Some(Outcome::Rejected(_))));
        assert!(!s.group_info_open());
        while let Some(q) = s.next_native_request() {
            assert!(!matches!(kind(&q), "setChatTitle" | "setChatDescription"));
        }
    }
}
#[test]
fn newer_live_metadata_outranks_cached_read_and_confirmation_rechecks_exact_preimage() {
    let k = K::BasicGroup;
    let role = status(true, true);
    let mut s = setup(k, role.clone());
    browse(&mut s, 1);
    let old = dispatch(&mut s, "getChat");
    update_title(&mut s, "Newer");
    wire_reply(&mut s, &old, native_chat(k, NAME));
    assert!(visible(&s, 1).is_none());
    assert!(!s.group_info_open());
    browse(&mut s, 2);
    preflight(&mut s, k, role.clone(), NAME, ABOUT);
    let r = review(
        &mut s,
        2,
        k,
        role.clone(),
        Field::Description,
        "New description",
    );
    confirm(&mut s, 2, r.token);
    preflight(&mut s, k, role.clone(), "Renamed elsewhere", ABOUT);
    assert_eq!(writes(&s), 0);
    assert!(matches!(outcome(&s, 2), Some(Outcome::Rejected(_))));
}
#[test]
fn native_ok_mismatch_error_deadline_and_account_quarantine_never_claim_success() {
    for mode in 0..4 {
        let k = K::BasicGroup;
        let role = status(true, true);
        let mut s = setup(k, role.clone());
        browse(&mut s, 1);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        let r = review(&mut s, 1, k, role.clone(), Field::Title, "New name");
        confirm(&mut s, 1, r.token);
        preflight(&mut s, k, role.clone(), NAME, ABOUT);
        let wire = physical(&mut s);
        match mode {
            0 => {
                wire_reply(&mut s, &wire, json!({"@type":"ok"}));
                preflight(&mut s, k, role.clone(), NAME, ABOUT);
            }
            1 => wire_reply(
                &mut s,
                &wire,
                json!({"@type":"error","code":500,"message":"DO_NOT_DISPLAY_RAW"}),
            ),
            2 => s.tick_settings(std::time::Instant::now() + std::time::Duration::from_secs(60)),
            _ => {
                s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":901}}));
                wire_reply(&mut s, &wire, json!({"@type":"ok"}));
                assert!(s.profile_identity_blocked());
                assert!(s.next_native_request().is_none());
            }
        }
        assert!(!matches!(outcome(&s, 1), Some(Outcome::Saved(_))));
        assert_eq!(writes(&s), 0);
        assert!(!s.group_info_open());
        if mode != 3 {
            assert!(matches!(outcome(&s, 1), Some(Outcome::Unverified(_))));
        }
    }
}
#[test]
fn dismissed_dispatched_write_keeps_exact_owner_until_its_own_reply_without_background_refresh() {
    let k = K::BasicGroup;
    let role = status(true, true);
    let mut s = setup(k, role.clone());
    browse(&mut s, 1);
    preflight(&mut s, k, role.clone(), NAME, ABOUT);
    let r = review(&mut s, 1, k, role.clone(), Field::Title, "Changed");
    confirm(&mut s, 1, r.token);
    preflight(&mut s, k, role.clone(), NAME, ABOUT);
    let q = physical(&mut s);
    s.command(Command::GroupInfo(C::Dismiss {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(s.group_info_open());
    browse(&mut s, 2);
    assert!(visible(&s, 2).is_none());
    assert!(s.group_info_open());
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert!(!s.group_info_open());
    assert!(s.requests.is_empty());
    assert!(outcome(&s, 1).is_none());
    browse(&mut s, 3);
    preflight(&mut s, k, role.clone(), "Changed", ABOUT);
    assert_eq!(visible(&s, 3).unwrap().title, "Changed");
}
#[test]
fn invalid_native_scope_and_new_value_fail_closed() {
    assert!(!Field::Title.valid(""));
    assert!(!Field::Title.valid(" spaced "));
    assert!(!Field::Title.valid("line\nbreak"));
    assert!(!Field::Description.valid("bad\u{202e}"));
    assert!(Field::Description.valid(""));
    assert!(Field::Description.valid("A\nB"));
    assert!(!Field::Description.valid(&"x".repeat(256)));
    let k = K::Supergroup;
    let mut s = setup(k, status(true, true));
    browse(&mut s, 1);
    reply(&mut s, "getChat", native_chat(k, NAME));
    let mut direct = native_group(k, status(true, true));
    direct["is_direct_messages_group"] = json!(true);
    reply(&mut s, "getSupergroup", direct);
    assert!(visible(&s, 1).is_none());
    assert_eq!(writes(&s), 0);
    assert!(!s.group_info_open());
}

#[test]
fn group_info_revokes_native_ordinary_activity_but_new_scope_returns_after_dismiss() {
    use crate::{
        read_receipts::{Command as Read, Event as Receipt, Permit as ReadPermit, Stamp},
        typing::{NORMAL_GENERATION, Permit as TypingPermit},
    };
    use std::time::{Duration, Instant};
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let mut chat = native_chat(K::BasicGroup, NAME);
    chat["last_read_inbox_message_id"] = json!(1 << 20);
    chat["unread_count"] = json!(3);
    chat["is_marked_as_unread"] = json!(false);
    s.consume(json!({"@type":"updateNewChat","chat":chat}));
    update_role(&mut s, K::BasicGroup, status(false, false));
    s.command(Command::OpenChat(CHAT));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let mid = 5 << 20;
    let mut row = raw(CHAT, mid, "Group message");
    row["topic_id"] = Value::Null;
    history(&mut s, vec![row]);
    let context = |s: &State| {
        s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::ReadReceipts(Receipt::Context { scope, .. }) => Some(*scope),
                _ => None,
            })
            .flatten()
    };
    let before = context(&s).expect("ordinary acknowledged group scope");
    let stamp = Stamp::text_row(&s.view.rows[&mid]).unwrap();
    let reading = ReadPermit::new();
    s.command(Command::ReadReceipts(Read::View {
        scope: before,
        message_id: mid,
        stamp,
        permit: reading.clone(),
    }));
    let detached_read = dispatch(&mut s, "viewMessages");
    let typing = TypingPermit::new();
    let now = Instant::now();
    typing_pulse(&mut s, NORMAL_GENERATION, CHAT, 1, &typing, now);
    let detached_typing = dispatch(&mut s, "sendChatAction");
    browse(&mut s, 1);
    assert!(s.group_info_open() && context(&s).is_none());
    assert!(reading.is_revoked() && !typing.is_allowed());
    assert!(!s.allow_native_receipt_dispatch(&detached_read, Instant::now()));
    assert!(!s.allow_native_typing_dispatch(&detached_typing, Instant::now()));
    let hidden = ReadPermit::new();
    s.command(Command::ReadReceipts(Read::View {
        scope: before,
        message_id: mid,
        stamp,
        permit: hidden.clone(),
    }));
    let hidden_typing = TypingPermit::new();
    typing_pulse(
        &mut s,
        NORMAL_GENERATION,
        CHAT,
        2,
        &hidden_typing,
        Instant::now(),
    );
    assert!(hidden.is_revoked() && !hidden_typing.is_allowed());
    s.command(Command::GroupInfo(C::Dismiss {
        chat_id: CHAT,
        generation: 1,
    }));
    assert!(!s.group_info_open());
    let after = context(&s).expect("close restores native ordinary viewing eligibility");
    assert_ne!(after, before);
    assert!(
        !s.requests
            .iter()
            .any(|r| r["@type"] == "viewMessages" || positive_typing(r))
    );
    // New explicit ordinary input is eligible with no privacy preference to
    // change. Closing a modal does not itself emit an activity report.
    let fresh = ReadPermit::new();
    s.command(Command::ReadReceipts(Read::View {
        scope: after,
        message_id: mid,
        stamp,
        permit: fresh.clone(),
    }));
    let wire = std::iter::from_fn(|| s.next_native_request())
        .find(|r| r["@type"] == "viewMessages")
        .expect("fresh native viewport permit");
    assert_eq!(wire["message_ids"], json!([mid]));
    assert!(!fresh.is_live());
    let new_typing = TypingPermit::new();
    let later = now + Duration::from_secs(4);
    typing_pulse(&mut s, NORMAL_GENERATION, CHAT, 3, &new_typing, later);
    assert!(dispatch_typing(&mut s, later).iter().any(positive_typing));
}
