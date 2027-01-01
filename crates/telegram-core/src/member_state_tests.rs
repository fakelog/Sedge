use super::*;
use crate::members::{MemberCommand as C, MemberEvent as E, MemberKind as K, MemberRole as R};
const CHAT: i64 = 42;
const GROUP: i64 = 76;
const OWN: i64 = 900;
fn status(r: R) -> Value {
    match r {
        R::Owner => {
            json!({"@type":"chatMemberStatusCreator","is_member":true,"is_anonymous":false})
        }
        R::Administrator => {
            json!({"@type":"chatMemberStatusAdministrator","can_be_edited":false,"rights":{"@type":"chatAdministratorRights","is_anonymous":false}})
        }
        R::Member => json!({"@type":"chatMemberStatusMember","member_until_date":0}),
        R::Restricted => {
            json!({"@type":"chatMemberStatusRestricted","is_member":true,"permissions":{"@type":"chatPermissions"},"restricted_until_date":0})
        }
    }
}
fn chat_of(kind: K) -> Value {
    let typ = match kind {
        K::BasicGroup => json!({"@type":"chatTypeBasicGroup","basic_group_id":GROUP}),
        _ => {
            json!({"@type":"chatTypeSupergroup","supergroup_id":GROUP,"is_channel":kind==K::Channel})
        }
    };
    json!({"@type":"chat","id":CHAT,"title":"Group fixture","type":typ,
        "has_protected_content":false,"permissions":{"can_send_basic_messages":true}})
}
fn group_of(kind: K, r: R, count: u32) -> Value {
    match kind {
        K::BasicGroup => json!({"@type":"basicGroup","id":GROUP,"status":status(r),
            "member_count":count,"is_active":true,"upgraded_to_supergroup_id":0}),
        _ => json!({"@type":"supergroup","id":GROUP,"status":status(r),"member_count":count,
            "is_channel":kind==K::Channel,"is_direct_messages_group":false,"is_forum":false,
            "is_broadcast_group":false,"paid_message_star_count":0}),
    }
}
fn member(user: i64, r: R) -> Value {
    json!({"@type":"chatMember","member_id":{"@type":"messageSenderUser","user_id":user},
        "status":status(r),"tag":"DO_NOT_DISPLAY_TAG","inviter_user_id":12345678,"joined_chat_date":42})
}
fn profile(id: i64, name: &str, bot: bool) -> Value {
    json!({"@type":"user","id":id,"first_name":name,"last_name":"Fixture","have_access":true,
        "type":{"@type":if bot{"userTypeBot"}else{"userTypeRegular"}},"phone_number":"DO_NOT_DISPLAY_PHONE",
        "usernames":{"active_usernames":["do_not_display_handle"]}})
}
fn super_full(count: u32, allowed: bool, hidden: bool) -> Value {
    json!({"@type":"supergroupFullInfo","member_count":count,"can_get_members":allowed,"has_hidden_members":hidden,
        "invite_link":{"invite_link":"DO_NOT_DISPLAY_INVITE"}})
}
fn basic_full(members: Vec<Value>) -> Value {
    json!({"@type":"basicGroupFullInfo","members":members,
        "invite_link":{"invite_link":"DO_NOT_DISPLAY_INVITE"}})
}
fn setup(kind: K, role: R, count: u32) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat_of(kind)}));
    match kind {
        K::BasicGroup => {
            s.consume(json!({"@type":"updateBasicGroup","basic_group":group_of(kind,role,count)}))
        }
        _ => s.consume(json!({"@type":"updateSupergroup","supergroup":group_of(kind,role,count)})),
    };
    s.command(Command::OpenChat(CHAT));
    s.requests.clear();
    s.events.clear();
    s
}
fn browse(s: &mut State, g: u64) {
    s.command(Command::Members(C::Browse {
        chat_id: CHAT,
        generation: g,
    }));
}
fn more(s: &mut State, g: u64) {
    s.command(Command::Members(C::More {
        chat_id: CHAT,
        generation: g,
    }));
}
fn preflight(s: &mut State, kind: K, role: R, count: u32, full: Value) {
    reply(s, "getChat", chat_of(kind));
    reply(
        s,
        if kind == K::BasicGroup {
            "getBasicGroup"
        } else {
            "getSupergroup"
        },
        group_of(kind, role, count),
    );
    reply(
        s,
        if kind == K::BasicGroup {
            "getBasicGroupFullInfo"
        } else {
            "getSupergroupFullInfo"
        },
        full,
    );
}
fn recent(s: &mut State, offset: usize, ids: &[(i64, R)]) {
    let req = dispatch(s, "getSupergroupMembers");
    assert_eq!(req["supergroup_id"], GROUP);
    assert_eq!(
        req["filter"],
        json!({"@type":"supergroupMembersFilterRecent"})
    );
    assert_eq!(req["offset"], offset);
    assert_eq!(req["limit"], 40);
    wire_reply(
        s,
        &req,
        json!({"@type":"chatMembers","total_count":320,
        "members":ids.iter().map(|(id,r)|member(*id,*r)).collect::<Vec<_>>() }),
    );
}
fn hydrate(s: &mut State, ids: &[(i64, bool)]) {
    for (id, bot) in ids {
        let req = dispatch(s, "getUser");
        assert_eq!(req["user_id"], *id);
        wire_reply(s, &req, profile(*id, &format!("Person {id}"), *bot));
    }
}
fn page(s: &State, g: u64) -> Option<&E> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Members(
            p @ E::Page {
                chat_id: CHAT,
                generation,
                ..
            },
        ) if *generation == g => Some(p),
        _ => None,
    })
}
fn unavailable(s: &State, g: u64) -> Option<&str> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Members(E::Unavailable {
            chat_id: CHAT,
            generation,
            reason,
        }) if *generation == g => Some(reason.as_str()),
        _ => None,
    })
}
fn request_count(s: &State, method: &str) -> usize {
    s.requests.iter().filter(|r| kind(r) == method).count()
}

#[test]
fn basic_group_full_roster_hydrates_only_explicit_page_and_preserves_actual_roles() {
    let mut s = setup(K::BasicGroup, R::Member, 51);
    let ids: Vec<_> = std::iter::once((OWN, R::Member))
        .chain((100..150).map(|id| {
            (
                id,
                if id == 100 {
                    R::Owner
                } else if id == 101 {
                    R::Administrator
                } else {
                    R::Member
                },
            )
        }))
        .collect();
    let native = basic_full(ids.iter().map(|(id, r)| member(*id, *r)).collect());
    browse(&mut s, 1);
    preflight(&mut s, K::BasicGroup, R::Member, 51, native.clone());
    assert_eq!(request_count(&s, "getUser"), 40);
    assert!(page(&s, 1).is_none());
    hydrate(
        &mut s,
        &ids[..40]
            .iter()
            .map(|(id, _)| (*id, false))
            .collect::<Vec<_>>(),
    );
    let Some(E::Page {
        rows,
        loaded,
        more: true,
        count: Some(51),
        limited: false,
        unavailable: 0,
        capped: false,
        ..
    }) = page(&s, 1)
    else {
        panic!("basic page")
    };
    assert_eq!(*loaded, 40);
    assert_eq!(rows.len(), 40);
    assert!(rows[0].is_self);
    assert_eq!(rows[1].role, R::Owner);
    assert_eq!(rows[2].role, R::Administrator);
    assert!(!rows.iter().any(|r| r.name.contains("DO_NOT_DISPLAY")));
    assert!(
        s.requests.is_empty(),
        "only explicit More reads the next identities"
    );
    more(&mut s, 1);
    preflight(&mut s, K::BasicGroup, R::Member, 51, native);
    assert_eq!(request_count(&s, "getUser"), 11);
    hydrate(
        &mut s,
        &ids[40..]
            .iter()
            .map(|(id, _)| (*id, false))
            .collect::<Vec<_>>(),
    );
    let Some(E::Page {
        rows,
        loaded: 51,
        more: false,
        count: Some(51),
        ..
    }) = page(&s, 1)
    else {
        panic!()
    };
    assert_eq!(rows.len(), 51);
    more(&mut s, 1);
    assert!(s.requests.is_empty());
}
#[test]
fn channels_require_actual_admin_and_native_can_get_members_before_any_subscriber_request() {
    let mut s = setup(K::Channel, R::Member, 320);
    browse(&mut s, 1);
    reply(&mut s, "getChat", chat_of(K::Channel));
    reply(
        &mut s,
        "getSupergroup",
        group_of(K::Channel, R::Member, 320),
    );
    assert!(unavailable(&s, 1).unwrap().contains("administrators"));
    assert_eq!(request_count(&s, "getSupergroupFullInfo"), 0);
    assert_eq!(request_count(&s, "getSupergroupMembers"), 0);
    let mut s = setup(K::Channel, R::Administrator, 320);
    browse(&mut s, 1);
    preflight(
        &mut s,
        K::Channel,
        R::Administrator,
        320,
        super_full(320, false, true),
    );
    assert!(unavailable(&s, 1).unwrap().contains("does not let"));
    assert_eq!(request_count(&s, "getSupergroupMembers"), 0);
    browse(&mut s, 2);
    preflight(
        &mut s,
        K::Channel,
        R::Administrator,
        320,
        super_full(320, true, true),
    );
    recent(&mut s, 0, &[(101, R::Member), (OWN, R::Administrator)]);
    hydrate(&mut s, &[(101, false), (OWN, false)]);
    let Some(E::Page {
        kind: K::Channel,
        rows,
        limited: false,
        count: Some(320),
        more: false,
        ..
    }) = page(&s, 2)
    else {
        panic!()
    };
    assert_eq!(rows[0].role, R::Member);
    assert_eq!(rows[1].role, R::Administrator);
    assert!(rows[1].is_self);
}
#[test]
fn hidden_regular_members_allow_only_authorized_admin_bot_subset_not_inferred_full_roster() {
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, true),
    );
    recent(&mut s, 0, &[(100, R::Owner), (101, R::Member)]);
    hydrate(&mut s, &[(100, false), (101, true)]);
    let Some(E::Page {
        rows,
        limited: true,
        count: Some(320),
        loaded: 2,
        more: false,
        ..
    }) = page(&s, 1)
    else {
        panic!()
    };
    assert_eq!(rows[0].role, R::Owner);
    assert!(rows[1].bot);
    browse(&mut s, 2);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, true),
    );
    recent(&mut s, 0, &[(100, R::Owner), (102, R::Member)]);
    hydrate(&mut s, &[(100, false), (102, false)]);
    assert!(page(&s, 2).is_none());
    assert!(unavailable(&s, 2).unwrap().contains("restricted"));
    assert!(s.requests.is_empty());
}
#[test]
fn exact_recent_pages_dedupe_drift_and_stop_at_overview_cap_without_hidden_scan() {
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    let full = super_full(320, true, false);
    preflight(&mut s, K::Supergroup, R::Member, 320, full.clone());
    let first: Vec<_> = (100..140).map(|id| (id, R::Member)).collect();
    recent(&mut s, 0, &first);
    hydrate(
        &mut s,
        &first.iter().map(|(id, _)| (*id, false)).collect::<Vec<_>>(),
    );
    assert!(matches!(
        page(&s, 1),
        Some(E::Page {
            loaded: 40,
            more: true,
            ..
        })
    ));
    assert!(s.requests.is_empty());
    more(&mut s, 1);
    preflight(&mut s, K::Supergroup, R::Member, 320, full.clone());
    recent(&mut s, 40, &[(139, R::Member), (141, R::Member)]);
    assert!(page(&s, 1).is_none());
    assert!(unavailable(&s, 1).unwrap().contains("changed while paging"));
    assert_eq!(request_count(&s, "getUser"), 0);

    browse(&mut s, 2);
    for offset in (0..200).step_by(40) {
        if offset > 0 {
            more(&mut s, 2);
        }
        preflight(&mut s, K::Supergroup, R::Member, 320, full.clone());
        let page_ids: Vec<_> = (1000 + offset as i64..1040 + offset as i64)
            .map(|id| (id, R::Member))
            .collect();
        recent(&mut s, offset, &page_ids);
        hydrate(
            &mut s,
            &page_ids
                .iter()
                .map(|(id, _)| (*id, false))
                .collect::<Vec<_>>(),
        );
        assert!(s.requests.is_empty());
    }
    assert!(matches!(
        page(&s, 2),
        Some(E::Page {
            loaded: 200,
            more: false,
            capped: true,
            ..
        })
    ));
    more(&mut s, 2);
    assert!(s.requests.is_empty());
}
#[test]
fn native_visibility_revocation_drops_queued_and_dispatched_identity_requests() {
    for sent in [false, true] {
        let mut s = setup(K::Supergroup, R::Member, 320);
        browse(&mut s, 1);
        preflight(
            &mut s,
            K::Supergroup,
            R::Member,
            320,
            super_full(320, true, false),
        );
        let req = if sent {
            dispatch(&mut s, "getSupergroupMembers")
        } else {
            s.requests
                .iter()
                .find(|r| kind(r) == "getSupergroupMembers")
                .unwrap()
                .clone()
        };
        s.consume(json!({"@type":"updateSupergroupFullInfo","supergroup_id":GROUP,"supergroup_full_info":super_full(320,false,true)}));
        assert!(unavailable(&s, 1).unwrap().contains("does not let"));
        wire_reply(
            &mut s,
            &req,
            json!({"@type":"chatMembers","total_count":320,"members":[member(100,R::Member)]}),
        );
        assert!(page(&s, 1).is_none());
        assert_eq!(request_count(&s, "getUser"), 0);
    }
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, false),
    );
    recent(&mut s, 0, &[(100, R::Member)]);
    let req = dispatch(&mut s, "getUser");
    let mut left = group_of(K::Supergroup, R::Member, 320);
    left["status"] = json!({"@type":"chatMemberStatusLeft"});
    s.consume(json!({"@type":"updateSupergroup","supergroup":left}));
    wire_reply(&mut s, &req, profile(100, "Old hidden", false));
    assert!(page(&s, 1).is_none());
    assert!(unavailable(&s, 1).is_some());
}
#[test]
fn member_live_identity_overrides_older_hydration_and_later_change_invalidates_rows() {
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, false),
    );
    recent(&mut s, 0, &[(100, R::Member)]);
    let req = dispatch(&mut s, "getUser");
    s.consume(json!({"@type":"updateUser","user":profile(100,"Current",false)}));
    wire_reply(&mut s, &req, profile(100, "Old", false));
    let Some(E::Page { rows, .. }) = page(&s, 1) else {
        panic!()
    };
    assert_eq!(rows[0].name, "Current Fixture");
    s.consume(json!({"@type":"updateUser","user":profile(100,"Newer",false)}));
    assert!(page(&s, 1).is_none());
    assert!(unavailable(&s, 1).unwrap().contains("details changed"));
    assert!(s.requests.is_empty());
}
#[test]
fn stale_generation_navigation_timeout_and_profile_identity_quarantine_never_publish_old_names() {
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    let stale = dispatch(&mut s, "getChat");
    s.command(Command::Members(C::Dismiss {
        chat_id: CHAT,
        generation: 1,
    }));
    browse(&mut s, 2);
    wire_reply(&mut s, &stale, chat_of(K::Supergroup));
    assert_eq!(request_count(&s, "getSupergroup"), 0);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, false),
    );
    let page_req = dispatch(&mut s, "getSupergroupMembers");
    s.command(Command::OpenChat(99));
    wire_reply(
        &mut s,
        &page_req,
        json!({"@type":"chatMembers","total_count":1,"members":[member(100,R::Member)]}),
    );
    assert!(page(&s, 2).is_none());
    assert_eq!(request_count(&s, "getUser"), 0);
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    s.tick_settings(std::time::Instant::now() + std::time::Duration::from_secs(60));
    assert!(unavailable(&s, 1).unwrap().contains("in time"));
    assert!(s.requests.is_empty());
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, false),
    );
    recent(&mut s, 0, &[(100, R::Member)]);
    let req = dispatch(&mut s, "getUser");
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":901}}));
    assert!(s.profile_identity_blocked());
    wire_reply(&mut s, &req, profile(100, "Old account", false));
    assert!(page(&s, 1).is_none());
    assert!(s.requests.is_empty());
}
#[test]
fn unsupported_sources_wrong_group_and_native_permission_errors_fail_without_roster_hydration() {
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    let mut wrong = chat_of(K::Supergroup);
    wrong["type"]["supergroup_id"] = json!(GROUP + 1);
    reply(&mut s, "getChat", wrong);
    assert!(unavailable(&s, 1).unwrap().contains("identity"));
    assert_eq!(request_count(&s, "getSupergroupMembers"), 0);
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    reply(&mut s, "getChat", chat_of(K::Supergroup));
    let mut direct = group_of(K::Supergroup, R::Member, 320);
    direct["is_direct_messages_group"] = json!(true);
    reply(&mut s, "getSupergroup", direct);
    assert!(unavailable(&s, 1).is_some());
    assert_eq!(request_count(&s, "getSupergroupFullInfo"), 0);
    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    preflight(
        &mut s,
        K::Supergroup,
        R::Member,
        320,
        super_full(320, true, false),
    );
    reply(
        &mut s,
        "getSupergroupMembers",
        json!({"@type":"error","code":400,"message":"Member list is inaccessible"}),
    );
    assert!(unavailable(&s, 1).unwrap().contains("does not let"));
    assert_eq!(request_count(&s, "getUser"), 0);
}

#[test]
fn newer_group_membership_full_info_and_hidden_permission_outrank_older_cached_reply() {
    let mut s = setup(K::BasicGroup, R::Member, 2);
    browse(&mut s, 1);
    reply(&mut s, "getChat", chat_of(K::BasicGroup));
    let old = dispatch(&mut s, "getBasicGroup");
    s.consume(json!({"@type":"updateBasicGroup",
        "basic_group":group_of(K::BasicGroup,R::Member,3)}));
    wire_reply(&mut s, &old, group_of(K::BasicGroup, R::Member, 2));
    assert!(unavailable(&s, 1).unwrap().contains("changed"));
    assert_eq!(request_count(&s, "getBasicGroupFullInfo"), 0);
    assert_eq!(request_count(&s, "getUser"), 0);

    let mut s = setup(K::BasicGroup, R::Member, 2);
    browse(&mut s, 1);
    reply(&mut s, "getChat", chat_of(K::BasicGroup));
    reply(
        &mut s,
        "getBasicGroup",
        group_of(K::BasicGroup, R::Member, 2),
    );
    let old = dispatch(&mut s, "getBasicGroupFullInfo");
    s.consume(
        json!({"@type":"updateBasicGroupFullInfo","basic_group_id":GROUP,
        "basic_group_full_info":basic_full(vec![member(OWN,R::Member),member(100,R::Owner)])}),
    );
    wire_reply(
        &mut s,
        &old,
        basic_full(vec![member(OWN, R::Member), member(101, R::Owner)]),
    );
    assert!(page(&s, 1).is_none());
    assert!(unavailable(&s, 1).unwrap().contains("changed"));
    assert_eq!(request_count(&s, "getUser"), 0);

    let mut s = setup(K::Supergroup, R::Member, 320);
    browse(&mut s, 1);
    reply(&mut s, "getChat", chat_of(K::Supergroup));
    reply(
        &mut s,
        "getSupergroup",
        group_of(K::Supergroup, R::Member, 320),
    );
    let old = dispatch(&mut s, "getSupergroupFullInfo");
    s.consume(
        json!({"@type":"updateSupergroupFullInfo","supergroup_id":GROUP,
        "supergroup_full_info":super_full(320,true,true)}),
    );
    wire_reply(&mut s, &old, super_full(320, true, false));
    assert!(unavailable(&s, 1).unwrap().contains("visibility"));
    assert_eq!(request_count(&s, "getSupergroupMembers"), 0);
}

#[test]
fn active_member_overview_excludes_old_topic_directory_action_until_explicit_close() {
    use crate::forum::ForumCommand as F;
    let mut s = setup(K::Supergroup, R::Member, 320);
    let mut forum_group = group_of(K::Supergroup, R::Member, 320);
    forum_group["is_forum"] = json!(true);
    s.consume(json!({"@type":"updateSupergroup","supergroup":forum_group}));
    browse(&mut s, 1);
    assert!(s.members_open());
    s.command(Command::Forum(F::Browse {
        chat_id: CHAT,
        generation: 1,
        query: String::new(),
    }));
    assert!(!s.forum.active());
    assert!(s.members_open());
    assert_eq!(request_count(&s, "getSupergroup"), 0);
    s.command(Command::Members(C::Dismiss {
        chat_id: CHAT,
        generation: 1,
    }));
    s.command(Command::Forum(F::Browse {
        chat_id: CHAT,
        generation: 2,
        query: String::new(),
    }));
    assert!(s.forum.active());
    assert!(!s.members_open());
    assert_eq!(request_count(&s, "getSupergroup"), 1);
}

#[test]
fn real_member_review_revokes_default_native_activity_and_rejects_stale_read_scope() {
    use crate::{
        read_receipts::{self as rr, Command as RC, Event as RE},
        typing::{self as ty, Command as TC},
    };
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":OWN}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    let mut c = chat_of(K::BasicGroup);
    c["block_list"] = Value::Null;
    c["last_read_inbox_message_id"] = json!(1 << 20);
    c["unread_count"] = json!(2);
    c["is_marked_as_unread"] = json!(false);
    s.consume(json!({"@type":"updateNewChat","chat":c}));
    s.consume(
        json!({"@type":"updateBasicGroup","basic_group":group_of(K::BasicGroup,R::Member,3)}),
    );
    s.command(Command::OpenChat(CHAT));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let mid = 5 << 20;
    let mut message = raw(CHAT, mid, "Actual group text");
    message["topic_id"] = Value::Null;
    history(&mut s, vec![message]);
    let typing = ty::Permit::new();
    s.command(Command::Typing(TC::Pulse {
        generation: ty::NORMAL_GENERATION,
        chat_id: CHAT,
        lease: 1,
        connection: s.typing_connection_epoch(),
        permit: typing.clone(),
    }));
    assert_eq!(typing_requests(&s).len(), 1);
    let current = |state: &State| {
        state
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::ReadReceipts(RE::Context { scope }) => Some(*scope),
                _ => None,
            })
            .flatten()
    };
    let scope = current(&s).expect("actual ordinary group scope before roster");
    let stamp = rr::Stamp::text_row(&s.view.rows[&mid]).unwrap();
    let receipt = rr::Permit::new();
    s.command(Command::ReadReceipts(RC::View {
        scope,
        message_id: mid,
        stamp,
        permit: receipt.clone(),
    }));
    assert_eq!(request_count(&s, "viewMessages"), 1);
    browse(&mut s, 1);
    assert!(s.members_open());
    assert!(!typing.is_allowed() && receipt.is_revoked());
    assert!(current(&s).is_none());
    assert!(typing_requests(&s).is_empty() && request_count(&s, "viewMessages") == 0);
    let stale = rr::Permit::new();
    s.command(Command::ReadReceipts(RC::View {
        scope,
        message_id: mid,
        stamp,
        permit: stale.clone(),
    }));
    assert!(stale.is_revoked());
    let hidden = ty::Permit::new();
    s.command(Command::Typing(TC::Pulse {
        generation: ty::NORMAL_GENERATION,
        chat_id: CHAT,
        lease: 2,
        connection: s.typing_connection_epoch(),
        permit: hidden.clone(),
    }));
    assert!(!hidden.is_allowed());
    assert!(typing_requests(&s).is_empty() && request_count(&s, "viewMessages") == 0);
    s.command(Command::Members(C::Dismiss {
        chat_id: CHAT,
        generation: 1,
    }));
    assert_ne!(
        current(&s).expect("fresh ordinary context on dismiss"),
        scope
    );
    assert!(
        typing_requests(&s).is_empty() && request_count(&s, "viewMessages") == 0,
        "dismissing member modal never replays activity"
    );
}
