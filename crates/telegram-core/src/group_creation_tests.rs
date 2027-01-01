//! Synthetic native-shaped results only; never create a group or access an account.
use super::*;
use crate::{
    contact::{Contact, ContactCommand as DC, ContactEvent as DE},
    group_creation::{Command as C, Event as E, Outcome, Permit},
};
const OWN: i64 = 900;
const A: i64 = 71;
const B: i64 = 72;
const GROUP: i64 = 300;
fn user(id: i64, saved: bool) -> Value {
    json!({"@type":"user","id":id,"first_name":format!("Person {id}"),"last_name":"","is_contact":saved,
        "type":{"@type":"userTypeRegular"},"is_support":false,"have_access":true,
        "usernames":{"active_usernames":[format!("person_{id}")]}})
}
fn row(id: i64) -> Contact {
    Contact {
        user_id: id,
        name: format!("Person {id}"),
        username: Some(format!("person_{id}")),
        can_remove: true,
    }
}
fn ready_directory(query: &str) -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.requests.clear();
    s.pending.clear();
    s.command(Command::Contacts(DC::Browse {
        generation: 1,
        query: query.into(),
    }));
    reply(
        &mut s,
        if query.is_empty() {
            "getContacts"
        } else {
            "searchContacts"
        },
        json!({"@type":"users","total_count":2,"user_ids":[A,B]}),
    );
    reply(&mut s, "getUser", user(A, true));
    reply(&mut s, "getUser", user(B, true));
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e,Event::Contacts(DE::Page{rows,..})if rows==&vec![row(A),row(B)]))
    );
    s.events.clear();
    s
}
fn physical(s: &mut State, name: &str) -> Value {
    while let Some(q) = s.next_native_request() {
        if kind(&q) == name {
            return q;
        }
        assert!(!matches!(
            kind(&q),
            "createNewBasicGroupChat"
                | "addChatMember"
                | "getContacts"
                | "searchContacts"
                | "createChatInviteLink"
                | "openChat"
        ));
    }
    panic!("missing physical request {name}")
}
fn open(s: &mut State, g: u64, rows: Vec<Contact>) -> Permit {
    let p = Permit::new(g);
    s.command(Command::GroupCreation(C::Open {
        generation: g,
        directory: 1,
        visible: rows,
        permit: p.clone(),
    }));
    p
}
fn open_valid(s: &mut State) -> Permit {
    let p = open(s, 1, vec![row(A), row(B)]);
    assert!(s.events.iter().any(|e|matches!(e,Event::GroupCreation(E::Ready{result:Ok(r),..})if r.candidates==vec![row(A),row(B)])));
    assert!(
        s.requests.is_empty(),
        "opening the picker makes no native request"
    );
    p
}
fn confirm(s: &mut State, p: &Permit, title: &str, selected: Vec<Contact>) {
    s.command(Command::GroupCreation(C::Confirm {
        generation: 1,
        permit: p.clone(),
        title: title.into(),
        selected,
    }));
}
fn queue(s: &mut State, p: &Permit) {
    confirm(s, p, "Projects", vec![row(B), row(A)]);
    let q = physical(s, "getUser");
    assert_eq!(q["user_id"], A);
    wire_reply(s, &q, user(A, true));
    let q = physical(s, "getUser");
    assert_eq!(q["user_id"], B);
    wire_reply(s, &q, user(B, true));
}
fn create_reply(failed: Vec<Value>) -> Value {
    json!({"@type":"createdBasicGroupChat","chat_id":-GROUP,"failed_to_add_members":{"@type":"failedToAddMembers","failed_to_add_members":failed}})
}
fn failed(id: i64) -> Value {
    json!({"@type":"failedToAddMember","user_id":id,"premium_would_allow_invite":false,"premium_required_to_send_messages":false})
}
fn created_chat() -> Value {
    json!({"@type":"chat","id":-GROUP,"title":"Projects","message_auto_delete_time":0,"type":{"@type":"chatTypeBasicGroup","basic_group_id":GROUP}})
}
fn member(id: i64) -> Value {
    json!({"@type":"chatMember","member_id":{"@type":"messageSenderUser","user_id":id},"status":if id==OWN {json!({"@type":"chatMemberStatusCreator","is_member":true,"is_anonymous":false})} else {json!({"@type":"chatMemberStatusMember","member_until_date":0})}})
}
fn roster(ids: &[i64]) -> Value {
    json!({"@type":"basicGroupFullInfo","creator_user_id":OWN,"members":ids.iter().copied().map(member).collect::<Vec<_>>()})
}
fn outcome(s: &State) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::GroupCreation(E::Result { outcome, .. }) => Some(outcome),
        _ => None,
    })
}
fn no_write(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert!(!matches!(
            kind(&q),
            "createNewBasicGroupChat"
                | "addChatMember"
                | "searchContacts"
                | "importContacts"
                | "createChatInviteLink"
                | "openChat"
        ));
    }
}
#[test]
fn reviewed_group_one_create_exact_native_partial_and_no_optimistic_chat() {
    let mut s = ready_directory("");
    let permit = open_valid(&mut s);
    queue(&mut s, &permit);
    let q = physical(&mut s, "createNewBasicGroupChat");
    assert_eq!(q["user_ids"], json!([A, B]));
    assert_eq!(q["title"], "Projects");
    assert_eq!(q["message_auto_delete_time"], 0);
    confirm(&mut s, &permit, "Projects", vec![row(A), row(B)]);
    permit.revoke();
    s.command(Command::Contacts(DC::Dismiss { generation: 1 }));
    wire_reply(&mut s, &q, create_reply(vec![failed(B)]));
    assert!(outcome(&s).is_none());
    let chat = physical(&mut s, "getChat");
    assert_eq!(chat["chat_id"], -GROUP);
    wire_reply(&mut s, &chat, created_chat());
    assert!(outcome(&s).is_none());
    let full = physical(&mut s, "getBasicGroupFullInfo");
    assert_eq!(full["basic_group_id"], GROUP);
    wire_reply(&mut s, &full, roster(&[OWN, A]));
    assert_eq!(
        outcome(&s),
        Some(&Outcome::Created {
            title: "Projects".into(),
            added: 1,
            not_added: vec![crate::group_creation::label(&row(B))]
        })
    );
    assert!(!s.chats.contains_key(&-GROUP));
    assert_eq!(s.view.chat, 0);
    no_write(&mut s);
}
#[test]
fn loaded_saved_directory_authority_rejects_fabricated_search_and_duplicates() {
    let mut s = ready_directory("person");
    let p = open(&mut s, 1, vec![row(A)]);
    assert!(!p.active());
    no_write(&mut s);
    let mut s = ready_directory("");
    let p = open(&mut s, 1, vec![row(999)]);
    assert!(!p.active());
    no_write(&mut s);
    let p = open(&mut s, 2, vec![row(A), row(A)]);
    assert!(!p.active());
    no_write(&mut s);
    let p = open(&mut s, 3, vec![row(A), row(999)]);
    assert!(p.active());
    assert!(s.events.iter().any(
        |e| matches!(e,Event::GroupCreation(E::Ready{result:Ok(r),..})if r.candidates==vec![row(A)])
    ));
}
#[test]
fn invalid_title_wrong_person_or_revoked_lease_never_create() {
    for (title, people) in [
        ("", vec![row(A)]),
        ("Double  space", vec![row(A)]),
        ("Valid", vec![row(999)]),
        ("Valid", vec![row(A), row(A)]),
    ] {
        let mut s = ready_directory("");
        let p = open_valid(&mut s);
        confirm(&mut s, &p, title, people);
        no_write(&mut s);
        assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    }
    let mut s = ready_directory("");
    let p = open_valid(&mut s);
    queue(&mut s, &p);
    p.revoke();
    no_write(&mut s);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn current_contact_update_and_invalid_fresh_user_withdraw_physical_review() {
    let mut s = ready_directory("");
    let p = open_valid(&mut s);
    confirm(&mut s, &p, "Projects", vec![row(A)]);
    let q = physical(&mut s, "getUser");
    s.consume(json!({"@type":"updateUser","user":user(A,false)}));
    wire_reply(&mut s, &q, user(A, true));
    no_write(&mut s);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    let mut s = ready_directory("");
    let p = open_valid(&mut s);
    confirm(&mut s, &p, "Projects", vec![row(A)]);
    let q = physical(&mut s, "getUser");
    wire_reply(&mut s, &q, user(B, true));
    no_write(&mut s);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
}
#[test]
fn unknown_or_inconsistent_partial_result_locks_repeat_without_another_create() {
    for mode in 0..3 {
        let mut s = ready_directory("");
        let p = open_valid(&mut s);
        queue(&mut s, &p);
        let q = physical(&mut s, "createNewBasicGroupChat");
        if mode == 0 {
            wire_reply(&mut s, &q, create_reply(vec![failed(999)]));
        } else {
            wire_reply(&mut s, &q, create_reply(vec![failed(B)]));
            let chat = physical(&mut s, "getChat");
            let mut model = created_chat();
            if mode == 1 {
                model["title"] = "Another group".into();
            }
            wire_reply(&mut s, &chat, model);
            if mode == 2 {
                let full = physical(&mut s, "getBasicGroupFullInfo");
                wire_reply(&mut s, &full, roster(&[OWN, A, B]));
            }
        }
        assert!(matches!(outcome(&s), Some(Outcome::Unknown(_))));
        let denied = open(&mut s, 2, vec![row(A)]);
        assert!(!denied.active());
        no_write(&mut s);
    }
}
#[test]
fn exact_physical_envelope_and_no_unowned_new_basic_group() {
    let mut s = ready_directory("");
    let p = open_valid(&mut s);
    queue(&mut s, &p);
    let q = s
        .requests
        .iter_mut()
        .find(|q| kind(q) == "createNewBasicGroupChat")
        .unwrap();
    q["user_ids"] = json!([999]);
    no_write(&mut s);
    assert!(matches!(outcome(&s), Some(Outcome::Rejected(_))));
    s.requests.push(json!({"@type":"createNewBasicGroupChat","title":"unowned","user_ids":[A],"message_auto_delete_time":0}));
    no_write(&mut s);
}
#[test]
fn native_group_update_is_the_only_list_authority_and_preexisting_id_is_not_new() {
    let mut s = ready_directory("");
    let p = open_valid(&mut s);
    queue(&mut s, &p);
    let wire = physical(&mut s, "createNewBasicGroupChat");
    let mut native = created_chat();
    native["positions"] = json!([{"@type":"chatPosition","list":{"@type":"chatListMain"},"order":"555","is_pinned":false}]);
    s.consume(json!({"@type":"updateNewChat","chat":native}));
    assert_eq!(
        s.chats.get(&-GROUP).map(|c| c.title.as_str()),
        Some("Projects")
    );
    assert!(outcome(&s).is_none());
    assert_eq!(s.view.chat, 0);
    wire_reply(&mut s, &wire, create_reply(vec![]));
    let chat = physical(&mut s, "getChat");
    wire_reply(&mut s, &chat, created_chat());
    let full = physical(&mut s, "getBasicGroupFullInfo");
    wire_reply(&mut s, &full, roster(&[A, OWN, B]));
    assert_eq!(
        outcome(&s),
        Some(&Outcome::Created {
            title: "Projects".into(),
            added: 2,
            not_added: vec![]
        })
    );
    assert_eq!(
        s.chats.get(&-GROUP).map(|c| c.title.as_str()),
        Some("Projects")
    );
    assert_eq!(s.view.chat, 0);
    no_write(&mut s);

    let mut s = ready_directory("");
    s.consume(json!({"@type":"updateNewChat","chat":created_chat()}));
    let p = open_valid(&mut s);
    queue(&mut s, &p);
    let wire = physical(&mut s, "createNewBasicGroupChat");
    wire_reply(&mut s, &wire, create_reply(vec![]));
    assert!(matches!(outcome(&s), Some(Outcome::Unknown(_))));
    assert!(!s.requests.iter().any(|q| kind(q) == "getChat"));
}
