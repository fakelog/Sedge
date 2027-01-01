//! Synthetic native replies, never an authenticated session.
use super::*;
use crate::{
    contact::{Contact, ContactCommand as DC},
    member_add::{Command as C, Event as E, Outcome, Permit},
};
const CHAT: i64 = -300;
const GROUP: i64 = 300;
const OWN: i64 = 900;
const PERSON: i64 = 71;
fn row() -> Contact {
    Contact {
        user_id: PERSON,
        name: "Ada Fixture".into(),
        username: Some("ada_fixture".into()),
        can_remove: true,
    }
}
fn person() -> Value {
    json!({"@type":"user","id":PERSON,"first_name":"Ada Fixture","last_name":"","is_contact":true,"type":{"@type":"userTypeRegular"},"is_support":false,"have_access":true,"usernames":{"active_usernames":["ada_fixture"]}})
}
fn chat(invite: bool) -> Value {
    json!({"@type":"chat","id":CHAT,"title":"Projects","type":{"@type":"chatTypeBasicGroup","basic_group_id":GROUP},"permissions":{"@type":"chatPermissions","can_invite_users":invite,"can_send_basic_messages":true}})
}
fn owner() -> Value {
    json!({"@type":"chatMemberStatusCreator","is_member":true,"is_anonymous":false})
}
fn admin(invite: bool) -> Value {
    json!({"@type":"chatMemberStatusAdministrator","can_be_edited":false,"rights":{"@type":"chatAdministratorRights","can_invite_users":invite,"is_anonymous":false}})
}
fn regular() -> Value {
    json!({"@type":"chatMemberStatusMember","member_until_date":0})
}
fn left() -> Value {
    json!({"@type":"chatMemberStatusLeft"})
}
fn group(status: Value) -> Value {
    json!({"@type":"basicGroup","id":GROUP,"status":status,"is_active":true,"upgraded_to_supergroup_id":0,"member_count":4})
}
fn member(id: i64, status: Value) -> Value {
    json!({"@type":"chatMember","member_id":{"@type":"messageSenderUser","user_id":id},"status":status})
}
fn setup(invite: bool, status: Value) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(invite)}));
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group(status)}));
    s.command(Command::OpenChat(CHAT));
    assert_eq!(s.view.chat, CHAT);
    s.requests.clear();
    s.pending.clear();
    s.command(Command::Contacts(DC::Browse {
        generation: 1,
        query: String::new(),
    }));
    reply(
        &mut s,
        "getContacts",
        json!({"@type":"users","total_count":1,"user_ids":[PERSON]}),
    );
    reply(&mut s, "getUser", person());
    s.events.clear();
    s
}
fn physical(s: &mut State, typ: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        if kind(&q) == typ {
            return q;
        }
        assert!(!matches!(
            kind(&q),
            "addChatMember"
                | "createNewBasicGroupChat"
                | "addChatMembers"
                | "createChatInviteLink"
                | "openChat"
                | "getContacts"
                | "searchContacts"
        ));
    }
    panic!("missing {typ}");
}
fn request(s: &mut State, g: u64) -> Permit {
    let permit = Permit::new(g);
    s.command(Command::MemberAdd(C::Review {
        generation: g,
        directory: 1,
        chat: CHAT,
        title: "Projects".into(),
        contact: row(),
        permit: permit.clone(),
    }));
    permit
}
fn answer(s: &mut State, typ: &str, response: Value) {
    let q = physical(s, typ);
    wire_reply(s, &q, response);
}
fn read(s: &mut State, invite: bool, status: Value, target: Value) {
    answer(s, "getChat", chat(invite));
    answer(s, "getBasicGroup", group(status.clone()));
    let q = physical(s, "getChatMember");
    assert_eq!(q["member_id"]["user_id"], OWN);
    wire_reply(s, &q, member(OWN, status));
    let q = physical(s, "getChatMember");
    assert_eq!(q["member_id"]["user_id"], PERSON);
    wire_reply(s, &q, member(PERSON, target));
    answer(s, "getUser", person());
}
fn confirm(s: &mut State, p: &Permit) {
    s.command(Command::MemberAdd(C::Confirm {
        generation: 1,
        permit: p.clone(),
    }))
}
fn outcome(s: &State) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::MemberAdd(E::Settled { outcome, .. }) => Some(outcome),
        _ => None,
    })
}
fn no_write(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert!(!matches!(
            kind(&q),
            "addChatMember"
                | "addChatMembers"
                | "createChatInviteLink"
                | "getContacts"
                | "searchContacts"
                | "openChat"
        ));
    }
}
fn complete_ack(failed: Vec<Value>) -> Value {
    json!({"@type":"failedToAddMembers","failed_to_add_members":failed})
}
#[test]
fn reviewed_single_member_ordinary_roles_and_zero_forwarding() {
    for (invite, status) in [(false, owner()), (false, admin(true)), (true, regular())] {
        let mut s = setup(invite, status.clone());
        let p = request(&mut s, 1);
        read(&mut s, invite, status.clone(), left());
        assert!(
            s.events
                .iter()
                .any(|e| matches!(e, Event::MemberAdd(E::Review { generation: 1 })))
        );
        no_write(&mut s);
        confirm(&mut s, &p);
        read(&mut s, invite, status.clone(), left());
        let q = physical(&mut s, "addChatMember");
        assert_eq!(q["chat_id"], CHAT);
        assert_eq!(q["user_id"], PERSON);
        assert_eq!(q["forward_limit"], 0);
        confirm(&mut s, &p);
        p.revoke();
        s.command(Command::Contacts(DC::Dismiss { generation: 1 }));
        wire_reply(&mut s, &q, complete_ack(vec![]));
        assert!(outcome(&s).is_none());
        answer(&mut s, "getChat", chat(invite));
        answer(&mut s, "getBasicGroup", group(status.clone()));
        answer(&mut s, "getChatMember", member(OWN, status));
        assert!(outcome(&s).is_none());
        answer(&mut s, "getChatMember", member(PERSON, regular()));
        assert_eq!(outcome(&s), Some(&Outcome::Added));
        no_write(&mut s);
        assert_eq!(s.view.chat, CHAT);
    }
}
#[test]
fn current_member_rights_and_new_member_are_required() {
    for (invite, status) in [(false, regular()), (true, admin(false)), (true, left())] {
        let mut s = setup(invite, owner());
        request(&mut s, 1);
        answer(&mut s, "getChat", chat(invite));
        answer(&mut s, "getBasicGroup", group(status));
        assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
        no_write(&mut s);
    }
    let mut s = setup(true, owner());
    request(&mut s, 1);
    answer(&mut s, "getChat", chat(true));
    answer(&mut s, "getBasicGroup", group(owner()));
    answer(&mut s, "getChatMember", member(OWN, owner()));
    answer(&mut s, "getChatMember", member(PERSON, regular()));
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    no_write(&mut s);
}
#[test]
fn recheck_rights_or_dirty_roster_before_add_cancels() {
    let mut s = setup(true, owner());
    let p = request(&mut s, 1);
    read(&mut s, true, owner(), left());
    confirm(&mut s, &p);
    answer(&mut s, "getChat", chat(true));
    answer(&mut s, "getBasicGroup", group(admin(true)));
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    no_write(&mut s);
    let mut s = setup(true, owner());
    let p = request(&mut s, 1);
    read(&mut s, true, owner(), left());
    s.consume(json!({"@type":"updateBasicGroup","basic_group":group(owner())}));
    confirm(&mut s, &p);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    no_write(&mut s);
}
#[test]
fn native_not_added_is_not_success_and_no_alternative_invitation() {
    let mut s = setup(true, owner());
    let p = request(&mut s, 1);
    read(&mut s, true, owner(), left());
    confirm(&mut s, &p);
    read(&mut s, true, owner(), left());
    answer(
        &mut s,
        "addChatMember",
        complete_ack(vec![
            json!({"@type":"failedToAddMember","user_id":PERSON,"premium_would_allow_invite":true,"premium_required_to_send_messages":false}),
        ]),
    );
    assert_eq!(outcome(&s), Some(&Outcome::NotAdded));
    no_write(&mut s);
}
#[test]
fn missing_native_member_or_changed_role_stays_unknown() {
    for changed in [false, true] {
        let mut s = setup(true, owner());
        let p = request(&mut s, 1);
        read(&mut s, true, owner(), left());
        confirm(&mut s, &p);
        read(&mut s, true, owner(), left());
        answer(&mut s, "addChatMember", complete_ack(vec![]));
        answer(&mut s, "getChat", chat(true));
        answer(&mut s, "getBasicGroup", group(owner()));
        answer(
            &mut s,
            "getChatMember",
            member(OWN, if changed { admin(true) } else { owner() }),
        );
        if !changed {
            answer(&mut s, "getChatMember", member(PERSON, left()));
        }
        assert!(matches!(outcome(&s), Some(Outcome::Unknown(_))));
        request(&mut s, 2);
        no_write(&mut s);
    }
}
#[test]
fn dismissed_review_cancels_before_native_add() {
    let mut s = setup(true, owner());
    let p = request(&mut s, 1);
    read(&mut s, true, owner(), left());
    confirm(&mut s, &p);
    read(&mut s, true, owner(), left());
    p.revoke();
    assert!(s.next_native_request().is_none());
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
