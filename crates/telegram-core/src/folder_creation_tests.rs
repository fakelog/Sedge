//! Synthetic native-shaped results; no account, network or actual folder edits.
use super::*;
use crate::folder_creation::{Command as C, Event as E, Outcome, Permit, Review};
const A: i64 = 42;
const B: i64 = 43;
const SECRET: i64 = 44;
const HIDDEN: i64 = 45;
fn formatted(name: &str) -> Value {
    json!({"@type":"chatFolderName","text":{"@type":"formattedText","text":name,"entities":[]},"animate_custom_emoji":false})
}
fn info(id: i32, name: &str) -> Value {
    json!({"@type":"chatFolderInfo","id":id,"name":formatted(name),"icon":{"@type":"chatFolderIcon","name":"Custom"},"color_id":-1,"is_shareable":false,"has_my_invite_links":false})
}
fn native_folders(s: &mut State, items: Vec<Value>) {
    s.consume(json!({"@type":"updateChatFolders","chat_folders":items,"main_chat_list_position":1,"are_tags_enabled":false}));
}
fn position(list: crate::ChatList, order: i64) -> Value {
    json!({"@type":"chatPosition","list":list.wire(),"order":order.to_string(),"is_pinned":false})
}
fn add(s: &mut State, id: i64, title: &str, typ: Value, positions: Vec<Value>) {
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":id,"title":title,"type":typ,"has_protected_content":false,"positions":positions,"block_list":null}}));
}
fn setup() -> State {
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    native_folders(&mut s, vec![info(3, "Existing")]);
    add(
        &mut s,
        A,
        "First",
        json!({"@type":"chatTypePrivate","user_id":10}),
        vec![position(crate::ChatList::Main, 100)],
    );
    add(
        &mut s,
        B,
        "Second",
        json!({"@type":"chatTypeBasicGroup","basic_group_id":7}),
        vec![position(crate::ChatList::Main, 90)],
    );
    s.consume(json!({"@type":"updateBasicGroup","basic_group":{"@type":"basicGroup","id":7,"is_active":true,"status":{"@type":"chatMemberStatusMember"}}}));
    add(
        &mut s,
        SECRET,
        "Secret",
        json!({"@type":"chatTypeSecret","secret_chat_id":8,"user_id":11}),
        vec![position(crate::ChatList::Main, 80)],
    );
    add(
        &mut s,
        HIDDEN,
        "Archived",
        json!({"@type":"chatTypePrivate","user_id":12}),
        vec![position(crate::ChatList::Archive, 60)],
    );
    while let Some(q) = s.next_native_request() {
        assert_ne!(kind(&q), "createChatFolder");
    }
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
            "createChatFolder" | "addChatToList" | "reorderChatFolders"
        ));
    }
    panic!("missing native request {name}")
}
fn limit(s: &mut State, name: &str, value: i64) {
    let q = physical(s, "getOption");
    assert_eq!(q["name"], name);
    wire_reply(
        s,
        &q,
        json!({"@type":"optionValueInteger","value":value.to_string()}),
    );
}
fn open(s: &mut State, g: u64) -> Permit {
    let permit = Permit::new(g);
    s.command(Command::FolderCreation(C::Open {
        generation: g,
        list: crate::ChatList::Main,
        visible: vec![A, B, SECRET, HIDDEN],
        permit: permit.clone(),
    }));
    permit
}
fn grant(s: &mut State) -> (Permit, Review) {
    let lease = open(s, 1);
    limit(s, "chat_folder_count_max", 10);
    limit(s, "chat_folder_chosen_chat_count_max", 5);
    let review = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::FolderCreation(E::Ready { result: Ok(r), .. }) => Some(r.clone()),
            _ => None,
        })
        .expect("bounded review");
    assert_eq!(
        review.candidates.iter().map(|c| c.chat).collect::<Vec<_>>(),
        vec![A, B]
    );
    assert_eq!(review.chosen_limit, 2);
    (lease, review)
}
fn confirm(s: &mut State, lease: &Permit, name: &str, ids: Vec<i64>) {
    s.command(Command::FolderCreation(C::Confirm {
        generation: 1,
        permit: lease.clone(),
        name: name.into(),
        included: ids,
    }));
}
fn queue(s: &mut State, lease: &Permit) {
    confirm(s, lease, "Projects", vec![B, A]);
    limit(s, "chat_folder_count_max", 10);
    limit(s, "chat_folder_chosen_chat_count_max", 5);
}
fn result(s: &State) -> Option<&Outcome> {
    s.events.iter().rev().find_map(|e| match e {
        Event::FolderCreation(E::Result { outcome, .. }) => Some(outcome),
        _ => None,
    })
}
fn no_write(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert!(!matches!(
            kind(&q),
            "createChatFolder" | "addChatToList" | "reorderChatFolders"
        ));
    }
}
#[test]
fn simple_custom_folder_one_native_create_and_targeted_verify_without_moving_chats_or_optimistic_list()
 {
    let mut s = setup();
    let (permit, _) = grant(&mut s);
    queue(&mut s, &permit);
    confirm(&mut s, &permit, "Projects", vec![A]);
    let q = physical(&mut s, "createChatFolder");
    let body = q["folder"].clone();
    assert_eq!(body["name"], formatted("Projects"));
    assert_eq!(body["included_chat_ids"], json!([A, B]));
    assert_eq!(body["pinned_chat_ids"], json!([]));
    assert_eq!(body["excluded_chat_ids"], json!([]));
    assert_eq!(body["color_id"], -1);
    for k in [
        "is_shareable",
        "exclude_muted",
        "exclude_read",
        "exclude_archived",
        "include_contacts",
        "include_non_contacts",
        "include_bots",
        "include_groups",
        "include_channels",
    ] {
        assert_eq!(body[k], false);
    }
    // Closing a UI after the physical create must not discard the owner
    // or repeat the native mutation.
    permit.revoke();
    s.command(Command::FolderCreation(C::Cancel { generation: 1 }));
    wire_reply(&mut s, &q, info(8, "Projects"));
    let verify = physical(&mut s, "getChatFolder");
    assert_eq!(verify["chat_folder_id"], 8);
    assert!(!s.lists.known(crate::ChatList::Folder(8)));
    wire_reply(&mut s, &verify, body);
    assert_eq!(
        result(&s),
        Some(&Outcome::Created {
            folder_id: 8,
            name: "Projects".into()
        })
    );
    assert!(!s.lists.known(crate::ChatList::Folder(8)));
    assert_eq!(s.lists.order(A, crate::ChatList::Main), 100);
    assert_eq!(s.lists.order(HIDDEN, crate::ChatList::Archive), 60);
    native_folders(&mut s, vec![info(3, "Existing"), info(8, "Projects")]);
    assert!(s.lists.known(crate::ChatList::Folder(8)));
    assert!(s.events.iter().any(|e|matches!(e,Event::Folders{folders,main_position:1} if folders.iter().map(|f|f.id).collect::<Vec<_>>()==vec![3,8])));
    no_write(&mut s);
}
#[test]
fn malformed_names_duplicates_unoffered_and_native_limits_never_submit() {
    for (name, ids) in [
        ("", vec![A]),
        ("1234567890123", vec![A]),
        ("Bad\nTitle", vec![A]),
        ("Valid", vec![]),
        ("Valid", vec![A, A]),
        ("Valid", vec![SECRET]),
        ("Valid", vec![HIDDEN]),
    ] {
        let mut s = setup();
        let (permit, _) = grant(&mut s);
        confirm(&mut s, &permit, name, ids);
        no_write(&mut s);
        assert!(matches!(result(&s), Some(Outcome::Rejected(_))));
    }
    let mut s = setup();
    let permit = open(&mut s, 1);
    limit(&mut s, "chat_folder_count_max", 1);
    assert!(!permit.active());
    no_write(&mut s);
    let mut s = setup();
    let (permit, _) = grant(&mut s);
    confirm(&mut s, &permit, "Valid", vec![A, B]);
    limit(&mut s, "chat_folder_count_max", 10);
    limit(&mut s, "chat_folder_chosen_chat_count_max", 1);
    assert!(matches!(result(&s), Some(Outcome::Rejected(_))));
    no_write(&mut s);
}
#[test]
fn revoked_pre_wire_review_or_removed_candidate_cannot_create() {
    for revoke in [false, true] {
        let mut s = setup();
        let (permit, _) = grant(&mut s);
        queue(&mut s, &permit);
        if revoke {
            permit.revoke();
        } else {
            s.consume(json!({"@type":"updateChatPosition","chat_id":A,"position":position(crate::ChatList::Main,0)}));
        }
        no_write(&mut s);
        assert!(matches!(result(&s), Some(Outcome::Rejected(_))));
    }
}
#[test]
fn uncertain_or_mismatched_native_result_locks_new_create_until_session_end() {
    for detail_mismatch in [false, true] {
        let mut s = setup();
        let (permit, _) = grant(&mut s);
        queue(&mut s, &permit);
        let q = physical(&mut s, "createChatFolder");
        if detail_mismatch {
            wire_reply(&mut s, &q, info(8, "Projects"));
            let verify = physical(&mut s, "getChatFolder");
            let mut bad = q["folder"].clone();
            bad["included_chat_ids"] = json!([A, HIDDEN]);
            wire_reply(&mut s, &verify, bad);
        } else {
            wire_reply(&mut s, &q, info(3, "Projects"));
        }
        assert!(matches!(result(&s), Some(Outcome::Unknown(_))));
        assert!(s.folder_creation.busy());
        let new = open(&mut s, 2);
        assert!(!new.active());
        no_write(&mut s);
    }
}
#[test]
fn altered_queued_native_body_or_foreign_permit_never_owns_folder_write() {
    let mut s = setup();
    let (permit, _) = grant(&mut s);
    confirm(&mut s, &Permit::new(1), "Projects", vec![A]);
    assert!(s.requests.iter().all(|q| kind(q) != "getOption"));
    queue(&mut s, &permit);
    let q = s
        .requests
        .iter_mut()
        .find(|q| kind(q) == "createChatFolder")
        .unwrap();
    q["folder"]["include_contacts"] = json!(true);
    no_write(&mut s);
    assert!(matches!(result(&s), Some(Outcome::Rejected(_))));
}

#[test]
fn detached_date_jump_does_not_displace_current_folder_review() {
    let mut s = setup();
    s.command(Command::OpenChat(A));
    let q = physical(&mut s, "openChat");
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    history(&mut s, vec![raw(A, 5 << 20, "Synthetic")]);
    let (lease, _) = grant(&mut s);
    s.command(Command::JumpToDate {
        generation: 1,
        chat_id: A,
        cutoff: crate::DateJumpCutoff::from_seconds(1_709_251_199).unwrap(),
    });
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, Event::DateJumpResult { result: Err(_), .. }))
    );
    assert!(s.requests.iter().all(|q| kind(q) != "getChatMessageByDate"));
    assert!(lease.active());
    queue(&mut s, &lease);
    let q = physical(&mut s, "createChatFolder");
    assert_eq!(q["folder"]["name"], formatted("Projects"));
}
