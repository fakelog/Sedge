use super::*;
use crate::contact::{Contact, ContactCommand as C, ContactEvent as E};
fn user(id: i64, name: &str) -> Value {
    json!({"@type":"user","id":id,"first_name":name,"last_name":"","is_contact":true,"type":{"@type":"userTypeRegular"},"phone_number":"NEVER_EXPOSE","usernames":{"active_usernames":["example"]}})
}
fn row(id: i64, name: &str) -> Contact {
    Contact {
        user_id: id,
        name: name.into(),
        username: Some("example".into()),
        can_remove: false,
    }
}
fn browse(s: &mut State, g: u64, q: &str) {
    s.command(Command::Contacts(C::Browse {
        generation: g,
        query: q.into(),
    }));
}
fn pick(s: &mut State, g: u64, c: Contact) {
    s.command(Command::Contacts(C::Open {
        generation: g,
        contact: c,
    }));
}
fn directory() -> State {
    let mut s = ready();
    s.requests.clear();
    browse(&mut s, 1, "");
    reply(
        &mut s,
        "getContacts",
        json!({"@type":"users","total_count":1,"user_ids":[17]}),
    );
    reply(&mut s, "getUser", user(17, "Ada"));
    s
}
#[test]
fn contact_open_revalidates_identity_and_never_sends() {
    let mut s = directory();
    pick(&mut s, 1, row(17, "Ada"));
    pick(&mut s, 1, row(17, "Ada"));
    assert_eq!(s.requests.len(), 1);
    reply(&mut s, "getUser", user(17, "Ada"));
    assert_eq!(s.requests.len(), 1);
    assert_eq!(s.requests[0]["user_id"], 17);
    assert_eq!(s.requests[0]["force"], false);
    reply(
        &mut s,
        "createPrivateChat",
        json!({"@type":"chat","id":17,"title":"Ada","type":{"@type":"chatTypePrivate","user_id":17}}),
    );
    assert!(
        matches!(s.events.back(),Some(Event::Contacts(E::Opened{generation:1,user_id:17,chat}))if chat.id==17)
    );
    assert!(s.requests.is_empty());
    assert_eq!(s.view.chat, 0);
}
#[test]
fn contacts_ignore_superseded_results_and_reject_foreign_user() {
    let mut s = ready();
    s.requests.clear();
    browse(&mut s, 1, "");
    browse(&mut s, 2, "Ada");
    assert_eq!(s.requests[1]["@type"], "searchContacts");
    assert_eq!(s.requests[1]["limit"], 100);
    reply(
        &mut s,
        "getContacts",
        json!({"@type":"users","user_ids":[1]}),
    );
    reply(
        &mut s,
        "searchContacts",
        json!({"@type":"users","total_count":5,"user_ids":[17,17,18]}),
    );
    reply(&mut s, "getUser", user(123, "Wrong"));
    reply(&mut s, "getUser", user(18, "Riley"));
    assert!(
        matches!(s.events.back(),Some(Event::Contacts(E::Page{generation:2,rows,unavailable:1,truncated:true,..}))if rows.len()==1 && rows[0]==row(18,"Riley"))
    );
    pick(&mut s, 2, row(17, "Ada"));
    assert!(s.requests.is_empty());
    pick(&mut s, 2, row(18, "Riley"));
    reply(&mut s, "getUser", user(18, "Riley"));
    reply(
        &mut s,
        "createPrivateChat",
        json!({"@type":"chat","id":23,"type":{"@type":"chatTypePrivate","user_id":23}}),
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Contacts(E::Opened { .. })))
    );
}
#[test]
fn removed_contact_cannot_reappear_from_late_reply_or_open() {
    let mut s = ready();
    s.requests.clear();
    browse(&mut s, 1, "");
    reply(
        &mut s,
        "getContacts",
        json!({"@type":"users","user_ids":[17]}),
    );
    let mut removed = user(17, "Ada");
    removed["is_contact"] = false.into();
    s.consume(json!({"@type":"updateUser","user":removed}));
    reply(&mut s, "getUser", user(17, "Ada"));
    assert!(matches!(s.events.back(),Some(Event::Contacts(E::Page{rows,..}))if rows.is_empty()));
    pick(&mut s, 1, row(17, "Ada"));
    assert!(s.requests.is_empty());
    let mut s = directory();
    pick(&mut s, 1, row(17, "Ada"));
    reply(&mut s, "getUser", user(17, "Ada"));
    s.consume(json!({"@type":"updateUser","user":removed}));
    reply(
        &mut s,
        "createPrivateChat",
        json!({"@type":"chat","id":17,"type":{"@type":"chatTypePrivate","user_id":17}}),
    );
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Contacts(E::Opened { .. })))
    );
}
#[test]
fn contact_opens_stop_after_dismiss_or_logout() {
    for dismiss in [false, true] {
        let mut s = directory();
        pick(&mut s, 1, row(17, "Ada"));
        if dismiss {
            s.command(Command::Contacts(C::Dismiss { generation: 1 }))
        } else {
            s.command(Command::SignOut)
        }
        reply(&mut s, "getUser", user(17, "Ada"));
        assert!(!s.requests.iter().any(|v| v["@type"] == "createPrivateChat"));
    }
}
#[test]
fn contact_directory_pages_hydration_in_tdlib_order() {
    let mut s = ready();
    s.requests.clear();
    browse(&mut s, 1, "");
    reply(
        &mut s,
        "getContacts",
        json!({"@type":"users","user_ids":(1..30).rev().collect::<Vec<_>>()}),
    );
    assert_eq!(s.requests.len(), 24);
    s.command(Command::Contacts(C::More { generation: 1 }));
    assert_eq!(s.requests.len(), 24);
    for id in (6..30).rev() {
        reply(&mut s, "getUser", user(id, "Duplicate name"));
    }
    assert!(
        matches!(s.events.back(),Some(Event::Contacts(E::Page{rows,more:true,..}))if rows.len()==24 && rows[0].user_id==29)
    );
    s.command(Command::Contacts(C::More { generation: 1 }));
    for id in (1..6).rev() {
        reply(&mut s, "getUser", user(id, "Other"));
    }
    assert!(
        matches!(s.events.back(),Some(Event::Contacts(E::Page{rows,more:false,..}))if rows.len()==29 && rows.last().unwrap().user_id==1)
    );
}
#[test]
fn a_late_create_does_not_consume_a_newer_selection() {
    let mut s = directory();
    pick(&mut s, 1, row(17, "Ada"));
    reply(&mut s, "getUser", user(17, "Ada"));
    s.consume(json!({"@type":"updateUser","user":user(17,"Ada Renamed")}));
    pick(&mut s, 1, row(17, "Ada Renamed"));
    reply(&mut s, "getUser", user(17, "Ada Renamed"));
    let result = json!({"@type":"chat","id":17,"title":"Ada Renamed","type":{"@type":"chatTypePrivate","user_id":17}});
    reply(&mut s, "createPrivateChat", result.clone());
    assert!(
        !s.events
            .iter()
            .any(|e| matches!(e, Event::Contacts(E::Opened { .. })))
    );
    reply(&mut s, "createPrivateChat", result);
    assert!(matches!(
        s.events.back(),
        Some(Event::Contacts(E::Opened {
            generation: 1,
            user_id: 17,
            ..
        }))
    ));
}
