use super::*;
use crate::read_receipts::{Command as C, Event as E, Permit, Scope, Stamp};
use std::time::{Duration, Instant};
const MID: i64 = 5 << 20;
const NEWER: i64 = 6 << 20;
fn incoming(id: i64, text: &str) -> Value {
    let mut row = raw(11, id, text);
    row["topic_id"] = Value::Null;
    row
}
fn fixture() -> State {
    let mut s = typing_fixture();
    s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Read fixture","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true},"last_read_inbox_message_id":1048576,"unread_count":3,"is_marked_as_unread":false}}));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(
        &mut s,
        vec![incoming(MID, "Body"), incoming(NEWER, "Other body")],
    );
    assert!(!s.requests.iter().any(|v| v["@type"] == "viewMessages"));
    s
}
fn current_scope(s: &State) -> Scope {
    context(s).expect("normal native open, account identity and actual read horizon")
}
fn context(s: &State) -> Option<Scope> {
    s.events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::ReadReceipts(E::Context { scope, .. }) => Some(*scope),
            _ => None,
        })
        .flatten()
}
fn stamp(s: &State, id: i64) -> Stamp {
    Stamp::text_row(&s.view.rows[&id]).unwrap()
}
fn queue(s: &mut State, scope: Scope, id: i64, stamp: Stamp, permit: Permit) {
    s.command(Command::ReadReceipts(C::View {
        scope,
        message_id: id,
        stamp,
        permit,
    }));
}
fn has_receipt(s: &State) -> bool {
    s.requests.iter().any(|v| v["@type"] == "viewMessages")
}
#[test]
fn normal_receipt_requires_current_server_text_and_physical_dispatch_claim() {
    let mut s = fixture();
    let actual_stamp = stamp(&s, MID);
    let guessed = Scope {
        epoch: 1,
        chat_id: 11,
        after_message_id: 0,
        clears_marker: false,
    };
    let p = Permit::new();
    queue(&mut s, guessed, MID, actual_stamp, p.clone());
    assert!(!has_receipt(&s) && !p.is_live());
    let scope = current_scope(&s);
    assert_eq!(scope.after_message_id, 1 << 20);
    let p = Permit::new();
    queue(&mut s, scope, MID, actual_stamp, p.clone());
    let wire = dispatch(&mut s, "viewMessages");
    assert_eq!(wire["chat_id"], 11);
    assert_eq!(wire["message_ids"], json!([MID]));
    assert_eq!(wire["source"], json!({"@type":"messageSourceChatHistory"}));
    assert_eq!(wire["force_read"], false);
    assert!(s.allow_native_receipt_dispatch(&wire, Instant::now()));
    assert!(!p.is_live());
    assert!(
        !s.allow_native_receipt_dispatch(&wire, Instant::now()),
        "duplicate detached dispatch must not send or consume the original reply owner"
    );
    assert_eq!(
        s.chats[&11].unread_count, 3,
        "no optimistic unread decrement"
    );
    // An acknowledgment without the authoritative unread update is not read state.
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert_eq!(s.chats[&11].unread_count, 3);
    s.consume(json!({"@type":"updateChatReadInbox","chat_id":11,"last_read_inbox_message_id":MID,"unread_count":1}));
    assert_eq!(s.chats[&11].unread_count, 1);
    let new = context(&s).unwrap();
    assert_eq!(new.after_message_id, MID);
    queue(&mut s, new, MID, actual_stamp, Permit::new());
    assert!(!has_receipt(&s));
}
#[test]
fn queued_receipt_is_revoked_at_wire_by_stale_stamp_permit_scope_or_time() {
    for change in [
        "revoked",
        "expired",
        "edited",
        "settings",
        "switch",
        "connection",
        "identity",
        "signout",
        "authorization lost",
        "marked",
        "anchor",
    ] {
        let mut s = fixture();
        let scope = current_scope(&s);
        let original = stamp(&s, MID);
        let p = Permit::new();
        queue(&mut s, scope, MID, original, p.clone());
        let wire = dispatch(&mut s, "viewMessages"); // actual worker's detached queue, not dispatched yet
        match change {
            "revoked" => p.revoke(),
            "expired" => {},
            "edited" => s.consume(json!({"@type":"updateMessageContent","chat_id":11,"message_id":MID,"new_content":{"@type":"messageText","text":{"@type":"formattedText","text":"Edited"}}})),
            "settings" => s.command(Command::Settings(crate::settings::SettingsCommand::Browse{generation:1})),
            "switch" => s.command(Command::OpenChat(11)), // even the same chat has a new verified view
            "connection" => s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            "identity" => s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"901"}})),
            "signout" => s.command(Command::SignOut),
            "authorization lost" => s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitPhoneNumber"}})),
            "marked" => s.consume(json!({"@type":"updateChatIsMarkedAsUnread","chat_id":11,"is_marked_as_unread":true})),
            "anchor" => { s.view.anchored=true; s.reconcile_receipt_context(); },
            _=>unreachable!(),
        }
        let now = Instant::now()
            + if change == "expired" {
                Duration::from_secs(1)
            } else {
                Duration::ZERO
            };
        assert!(!s.allow_native_receipt_dispatch(&wire, now), "{change}");
        assert!(!p.is_live(), "{change}");
        assert!(!has_receipt(&s), "{change}");
    }
}
#[test]
fn ordinary_receipt_cannot_use_unopened_unknown_nontext_or_wrong_row() {
    let mut s = fixture();
    let scope = current_scope(&s);
    let original = stamp(&s, MID);
    for id in [1, NEWER, 9 << 20] {
        queue(&mut s, scope, id, original, Permit::new());
    }
    assert!(!has_receipt(&s));
    // A real server message with an explicitly different topic must not be
    // picked by a visually ordinary aggregate chat view.
    let mut wrong = incoming(7 << 20, "Thread row");
    wrong["topic_id"] = json!({"@type":"messageTopicThread","message_thread_id":MID});
    s.consume(json!({"@type":"updateNewMessage","message":wrong}));
    let wrong_stamp = stamp(&s, 7 << 20);
    queue(&mut s, scope, 7 << 20, wrong_stamp, Permit::new());
    assert!(!has_receipt(&s));
    s.command(Command::OpenChat(11));
    assert!(
        context(&s).is_none(),
        "new open request not an acknowledged scope"
    );
}

#[test]
fn explicit_mark_read_stays_separate_and_actual_forum_context_cannot_notify() {
    use crate::ChatOrganizationAction as A;
    let mut explicit = org_fixture();
    explicit.consume(json!({"@type":"updateChatReadInbox","chat_id":11,"last_read_inbox_message_id":0,"unread_count":3}));
    let actions = org_inspect(&mut explicit, 11, ChatList::Main, 1, vec![]);
    assert!(actions.contains(&A::MarkRead));
    org_change(&mut explicit, 11, ChatList::Main, 1, A::MarkRead);
    let wire = dispatch(&mut explicit, "viewMessages");
    assert_eq!(wire["force_read"], true);
    assert!(
        explicit.allow_native_receipt_dispatch(&wire, Instant::now()),
        "manual reviewed MarkRead retains its distinct native path without viewport proof"
    );

    let mut forum = loaded_forum();
    forum.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    forum
        .consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    forum.consume(json!({"@type":"updateChatReadInbox","chat_id":TEST_FORUM_CHAT,"last_read_inbox_message_id":0,"unread_count":2}));
    reply(&mut forum, "openChat", json!({"@type":"ok"}));
    assert!(forum.scoped_history_active());
    assert!(
        context(&forum).is_none(),
        "actual native forum directory excludes the ordinary view context"
    );
    assert!(!has_receipt(&forum));
}

#[test]
fn physical_dequeue_rechecks_receipt_permit_and_retains_scheduled_review_owner() {
    let mut valid = fixture();
    let scope = current_scope(&valid);
    let original = stamp(&valid, MID);
    let permit = Permit::new();
    queue(&mut valid, scope, MID, original, permit.clone());
    let wire = std::iter::from_fn(|| valid.next_native_request())
        .find(|wire| wire["@type"] == "viewMessages")
        .expect("actual per-dispatch selector claims the exact live permit");
    assert_eq!(wire["message_ids"], json!([MID]));
    assert!(!permit.is_live());
    assert_eq!(valid.chats[&11].unread_count, 3);

    let mut revoked = fixture();
    let scope = current_scope(&revoked);
    let original = stamp(&revoked, MID);
    let permit = Permit::new();
    queue(&mut revoked, scope, MID, original, permit.clone());
    permit.revoke();
    assert!(
        !std::iter::from_fn(|| revoked.next_native_request())
            .any(|wire| wire["@type"] == "viewMessages")
    );

    let mut scheduled = fixture();
    scheduled.consume(json!({"@type":"updateUser","user":{"id":11,"first_name":"Fixture","type":{"@type":"userTypeRegular"}}}));
    assert_eq!(scheduled.access.can_send_with_options(11), Some(true));
    let scope = current_scope(&scheduled);
    let original = stamp(&scheduled, MID);
    let permit = Permit::new();
    queue(&mut scheduled, scope, MID, original, permit.clone());
    scheduled.command(Command::RequestScheduledMessages {
        chat_id: 11,
        generation: 1,
    });
    assert!(
        scheduled.text_delivery.blocks_typing(11),
        "real scheduled-message review is retained"
    );
    assert!(context(&scheduled).is_none());
    assert!(permit.is_revoked());
    let requests: Vec<_> = std::iter::from_fn(|| scheduled.next_native_request()).collect();
    assert!(
        requests
            .iter()
            .any(|wire| wire["@type"] == "getChatScheduledMessages")
    );
    assert!(!requests.iter().any(|wire| wire["@type"] == "viewMessages"));
}

#[test]
fn native_voice_review_and_owned_attachment_transfer_revoke_queued_view_context() {
    let mut voice = fixture();
    let scope = current_scope(&voice);
    let original = stamp(&voice, MID);
    let permit = Permit::new();
    queue(&mut voice, scope, MID, original, permit.clone());
    voice.command(Command::Voice(crate::voice::Intent::Check {
        chat_id: 11,
        generation: 1,
    }));
    assert!(
        voice.voice_record.active_work(),
        "real native review owns capture preparation"
    );
    assert!(permit.is_revoked() && context(&voice).is_none());
    let requests: Vec<_> = std::iter::from_fn(|| voice.next_native_request()).collect();
    assert!(requests.iter().any(|wire| wire["@type"] == "getChat"));
    assert!(!requests.iter().any(|wire| wire["@type"] == "viewMessages"));

    let mut download = fixture();
    let message = 7 << 20;
    download.consume(json!({"@type":"updateNewMessage","message":{
        "@type":"message","id":message,"chat_id":11,"date":123,"can_be_saved":true,"topic_id":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
        "content":{"@type":"messageDocument","document":{"@type":"document","file_name":"test.pdf",
            "mime_type":"application/pdf","thumbnail":null,"minithumbnail":null,
            "document":{"@type":"file","id":13,"size":3,"expected_size":3,
                "local":{"@type":"localFile","path":"","can_be_downloaded":true,"can_be_deleted":true,
                    "is_downloading_active":false,"is_downloading_completed":false,"download_offset":0,
                    "downloaded_prefix_size":0,"downloaded_size":0},
                "remote":{"@type":"remoteFile","id":"opaque","unique_id":"opaque2",
                    "is_uploading_active":false,"is_uploading_completed":false,"uploaded_size":0}}},
            "caption":{"@type":"formattedText","text":"Attached","entities":[]}}}}));
    let scope = current_scope(&download);
    let original = stamp(&download, MID);
    let permit = Permit::new();
    queue(&mut download, scope, MID, original, permit.clone());
    download.command(Command::DownloadMedia {
        chat_id: 11,
        message_id: message,
        file_id: 13,
        generation: 1,
    });
    assert!(
        download.jobs.active_transfers(),
        "known owned native download remains active"
    );
    assert!(permit.is_revoked() && context(&download).is_none());
    let requests: Vec<_> = std::iter::from_fn(|| download.next_native_request()).collect();
    assert!(requests.iter().any(|wire| wire["@type"] == "downloadFile"));
    assert!(!requests.iter().any(|wire| wire["@type"] == "viewMessages"));
}

#[test]
fn verified_same_account_reauthorization_gets_new_normal_view_context_without_preference() {
    let mut s = fixture();
    let old = current_scope(&s);
    let permit = Permit::new();
    let original = stamp(&s, MID);
    queue(&mut s, old, MID, original, permit.clone());
    s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateWaitPhoneNumber"}}));
    assert!(permit.is_revoked() && context(&s).is_none());
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"900"}}));
    authorize(&mut s, "authorizationStateReady");
    s.command(Command::OpenChat(11));
    s.consume(json!({"@type":"updateChatReadInbox","chat_id":11,"last_read_inbox_message_id":1048576,"unread_count":3}));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    history(
        &mut s,
        vec![incoming(MID, "Body"), incoming(NEWER, "Other body")],
    );
    let new = current_scope(&s);
    assert_ne!(old, new, "the native context has a new scope epoch");
    assert!(
        !has_receipt(&s),
        "reauthorization/history never themselves report a view"
    );
    let stale = Permit::new();
    queue(&mut s, old, MID, original, stale.clone());
    assert!(stale.is_revoked() && !has_receipt(&s));
    let actual = Permit::new();
    let updated = stamp(&s, MID);
    queue(&mut s, new, MID, updated, actual.clone());
    assert!(
        std::iter::from_fn(|| s.next_native_request()).any(|wire| wire["@type"] == "viewMessages")
    );
    assert!(!actual.is_live());
}

#[test]
fn sponsored_id_mix_cannot_advance_or_stall_normal_receipt_owner() {
    let mut s = fixture();
    let scope = current_scope(&s);
    let stamp = stamp(&s, MID);
    let p = Permit::new();
    queue(&mut s, scope, MID, stamp, p.clone());
    const AD: i64 = ((i32::MAX as i64) << 20) + 2;
    assert!(crate::sponsored::is_sponsored_id(AD));
    let q = s
        .requests
        .iter_mut()
        .find(|q| q["@type"] == "viewMessages")
        .unwrap();
    q["message_ids"] = json!([MID, AD]);
    while let Some(wire) = s.next_native_request() {
        assert_ne!(
            wire["@type"], "viewMessages",
            "the mixed native request must not dispatch"
        );
    }
    assert!(p.is_revoked());
    assert_eq!(current_scope(&s), scope);
    assert_eq!(s.chats[&11].unread_count, 3);

    // A fresh genuine ordinary view must not be suppressed by the rejected
    // mixed owner. Its successful local dispatch still does not claim read
    // state without an authoritative native unread update.
    queue(&mut s, scope, MID, stamp, Permit::new());
    let wire = loop {
        let q = s.next_native_request().expect("fresh ordinary view");
        if q["@type"] == "viewMessages" {
            break q;
        }
    };
    assert_eq!(wire["message_ids"], json!([MID]));
    assert_eq!(wire["force_read"], false);
    wire_reply(&mut s, &wire, json!({"@type":"ok"}));
    assert_eq!(s.chats[&11].unread_count, 3);
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::Sponsored(crate::sponsored::Event::ViewDisposition {
            dispatched: true,
            ..
        })
    )));
}

fn marker_chat(marked: bool) -> Value {
    // A complete authoritative native chat snapshot permits the existing
    // explicitly reviewed MarkUnread action when the real inbox is read.
    let mut c = org_chat(
        11,
        vec![org_position(ChatList::Main, "789", false)],
        0,
        marked,
    );
    c["type"] = json!({"@type":"chatTypePrivate","user_id":11});
    c["block_list"] = Value::Null;
    c["permissions"]["can_send_basic_messages"] = true.into();
    c["last_read_inbox_message_id"] = json!(NEWER);
    c["last_message"] = incoming(NEWER, "Other body");
    c
}

#[test]
fn exact_manual_unread_pins_one_view_and_real_reopen_reports_marker_view_normally() {
    use crate::ChatOrganizationAction as A;
    for marker_update_before_ack in [false, true] {
        let mut s = fixture();
        let stale_scope = current_scope(&s);
        let stale_stamp = stamp(&s, MID);
        let old = Permit::new();
        queue(&mut s, stale_scope, MID, stale_stamp, old.clone());
        s.consume(json!({"@type":"updateNewChat","chat":marker_chat(false)}));
        assert!(old.is_revoked());
        assert!(context(&s).is_none());
        let actions = org_inspect(&mut s, 11, ChatList::Main, 1, vec![]);
        assert!(actions.contains(&A::MarkUnread));
        org_change(&mut s, 11, ChatList::Main, 1, A::MarkUnread);
        let wire = dispatch(&mut s, "toggleChatIsMarkedAsUnread");
        assert_eq!(wire["is_marked_as_unread"], true);
        if marker_update_before_ack {
            s.consume(json!({"@type":"updateChatIsMarkedAsUnread","chat_id":11,"is_marked_as_unread":true}));
            assert!(
                context(&s).is_none(),
                "pending explicit native marker owns the view"
            );
        }
        wire_reply(&mut s, &wire, json!({"@type":"ok"}));
        // A false snapshot before the marker lands cannot release the hold.
        reply(&mut s, "getChat", marker_chat(marker_update_before_ack));
        if !marker_update_before_ack {
            s.consume(json!({"@type":"updateChatIsMarkedAsUnread","chat_id":11,"is_marked_as_unread":true}));
        }
        assert_eq!(s.chats[&11].marked_unread, Some(true));
        assert_eq!(s.chats[&11].unread_count, 0);
        assert!(
            context(&s).is_none(),
            "explicit accepted MarkUnread is not immediately undone in the same native view"
        );
        let stale = Permit::new();
        queue(&mut s, stale_scope, MID, stale_stamp, stale.clone());
        assert!(stale.is_revoked() && !has_receipt(&s));

        s.command(Command::OpenChat(11));
        assert!(
            context(&s).is_none(),
            "until real native reopen acknowledges there is no viewing context"
        );
        reply(&mut s, "openChat", json!({"@type":"ok"}));
        let mut outgoing = incoming(NEWER, "Already read outgoing text");
        outgoing["is_outgoing"] = true.into();
        history(
            &mut s,
            vec![incoming(MID, "Already read incoming text"), outgoing],
        );
        let fresh = current_scope(&s);
        assert_ne!(fresh.epoch, stale_scope.epoch);
        assert!(fresh.clears_marker);
        assert_eq!(
            fresh.after_message_id, 0,
            "native marker view may include previously read text"
        );
        assert_eq!(s.chats[&11].marked_unread, Some(true));
        let row = &s.view.rows[&NEWER];
        assert!(row.outgoing && Stamp::text_row(row).is_none());
        let exact = Stamp::viewed_text_row(row, true).unwrap();
        let forged = Permit::new();
        queue(
            &mut s,
            Scope {
                clears_marker: false,
                ..fresh
            },
            NEWER,
            exact,
            forged.clone(),
        );
        assert!(
            forged.is_revoked(),
            "only the actual native marker proof authorizes an outgoing text view"
        );
        let stale = Permit::new();
        queue(&mut s, stale_scope, MID, stale_stamp, stale.clone());
        assert!(stale.is_revoked());
        let actual = Permit::new();
        queue(&mut s, fresh, NEWER, exact, actual.clone());
        let view = std::iter::from_fn(|| s.next_native_request())
            .find(|q| q["@type"] == "viewMessages")
            .expect("normal marker view after actual reopen");
        assert_eq!(view["message_ids"], json!([NEWER]));
        assert_eq!(view["source"], json!({"@type":"messageSourceChatHistory"}));
        assert_eq!(view["force_read"], false);
        assert!(!actual.is_live());
        assert_eq!(
            s.chats[&11].marked_unread,
            Some(true),
            "no optimistic flag mutation"
        );
        wire_reply(&mut s, &view, json!({"@type":"ok"}));
        assert!(
            context(&s).is_none(),
            "wait for actual local/native marker update; never auto-retry"
        );
        s.consume(
            json!({"@type":"updateChatIsMarkedAsUnread","chat_id":11,"is_marked_as_unread":false}),
        );
        assert_eq!(s.chats[&11].marked_unread, Some(false));
        assert!(context(&s).is_none() && !has_receipt(&s));
        // New actual unread status after clearing the marker uses the regular
        // inbox horizon, never a zero marker floor for ordinary receipts.
        let next = 7 << 20;
        s.consume(json!({"@type":"updateNewMessage","message":incoming(next,"New ordinary text")}));
        s.consume(json!({"@type":"updateChatReadInbox","chat_id":11,"last_read_inbox_message_id":NEWER,"unread_count":1}));
        let normal = current_scope(&s);
        assert!(!normal.clears_marker && normal.after_message_id >= NEWER);
    }
}

/// Signed TDLib omits nullable pointers in both foundMessages and history;
/// required numeric lifecycle fields are still present. No actual account.
fn global_anchor_row(id: i64) -> Value {
    let mut row = raw(11, id, "Actual global anchor text");
    row["self_destruct_in"] = 0.0.into();
    row["ephemeral_message_id"] = 0.into();
    row["can_be_saved"] = true.into();
    row
}
fn global_anchor_selection(s: &mut State, generation: u64, id: i64) {
    s.command(Command::SearchGlobalMessages {
        generation,
        query: "anchor".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(context(s).is_none());
    assert!(!s.requests.iter().any(|r| matches!(
        r["@type"].as_str(),
        Some("openChat" | "getChatHistory" | "viewMessages")
    )));
    reply(
        s,
        "searchMessages",
        json!({"@type":"foundMessages","messages":[global_anchor_row(id)],"next_offset":""}),
    );
    assert!(s.events.iter().any(|e|matches!(e,Event::GlobalMessageSearch{generation:g,hits,..}if *g==generation&&hits.iter().any(|h|h.chat_id==11&&h.message_id==id&&h.destination==crate::GlobalSearchDestination::Message))));
    assert!(context(s).is_none() && !has_receipt(s));
    // A stale member review while the global result modal owns search must
    // reject against that existing gate, not wipe the selected result.
    s.command(Command::Members(crate::members::MemberCommand::Browse {
        chat_id: 11,
        generation: 1,
    }));
    assert!(!s.members_open());
    assert!(context(s).is_none() && !has_receipt(s));
    s.command(Command::OpenGlobalSearchResult {
        generation,
        chat_id: 11,
        message_id: id,
        destination: crate::GlobalSearchDestination::Message,
    });
    assert_eq!(s.view.global_anchor, Some(id));
    assert!(!s.view.global_anchor_verified);
}
#[test]
fn global_search_receipt_only_after_explicit_exact_ordinary_history_and_open_ack() {
    for history_first in [false, true] {
        let mut s = fixture();
        let old_scope = current_scope(&s);
        let old = Permit::new();
        let old_stamp = stamp(&s, MID);
        queue(&mut s, old_scope, MID, old_stamp, old.clone());
        global_anchor_selection(&mut s, 30, MID);
        assert!(old.is_revoked());
        if history_first {
            history(&mut s, vec![global_anchor_row(MID)]);
            assert!(s.view.global_anchor_verified);
            assert!(
                context(&s).is_none(),
                "history alone cannot authorize receipt"
            );
            reply(&mut s, "openChat", json!({"@type":"ok"}));
        } else {
            reply(&mut s, "openChat", json!({"@type":"ok"}));
            assert!(context(&s).is_none(), "open alone cannot authorize receipt");
            history(&mut s, vec![global_anchor_row(MID)]);
        }
        assert!(s.view.global_anchor_verified);
        let scope = current_scope(&s);
        assert_ne!(scope, old_scope);
        assert!(
            !has_receipt(&s),
            "search and exact anchor loading never implicitly read"
        );
        let permit = Permit::new();
        let actual = stamp(&s, MID);
        queue(&mut s, scope, MID, actual, permit.clone());
        assert!(has_receipt(&s));
        // A stale preview selection after closing search must not withdraw
        // this fresh foreground owner, nor open another native view.
        let generation = s.view.generation;
        s.command(Command::OpenGlobalSearchResult {
            generation: 30,
            chat_id: 11,
            message_id: MID,
            destination: crate::GlobalSearchDestination::Message,
        });
        assert_eq!(s.view.generation, generation);
        assert!(permit.is_live());
        let wire = dispatch(&mut s, "viewMessages");
        assert!(s.allow_native_receipt_dispatch(&wire, Instant::now()));
        assert_eq!(wire["message_ids"], json!([MID]));
        assert_eq!(wire["source"]["@type"], "messageSourceChatHistory");
        assert_eq!(wire["force_read"], false);
    }
    let mut missing = fixture();
    global_anchor_selection(&mut missing, 1, MID);
    reply(&mut missing, "openChat", json!({"@type":"ok"}));
    history(&mut missing, vec![global_anchor_row(NEWER)]);
    assert!(!missing.view.global_anchor_verified);
    assert!(context(&missing).is_none() && !has_receipt(&missing));
    assert!(
        missing
            .events
            .iter()
            .any(|e| matches!(e, Event::HistoryFailed { chat_id: 11, .. }))
    );
    let mut changed = fixture();
    global_anchor_selection(&mut changed, 1, MID);
    reply(&mut changed, "openChat", json!({"@type":"ok"}));
    let mut expiring = global_anchor_row(MID);
    expiring["self_destruct_in"] = json!(20.);
    history(&mut changed, vec![expiring]);
    assert!(!changed.view.global_anchor_verified && !changed.view.rows.contains_key(&MID));
    assert!(context(&changed).is_none() && !has_receipt(&changed));
}

#[test]
fn stale_global_result_never_releases_an_accepted_same_view_manual_unread() {
    use crate::ChatOrganizationAction as A;
    let mut s = fixture();
    s.consume(json!({"@type":"updateNewChat","chat":marker_chat(false)}));
    assert!(org_inspect(&mut s, 11, ChatList::Main, 1, vec![]).contains(&A::MarkUnread));
    org_change(&mut s, 11, ChatList::Main, 1, A::MarkUnread);
    reply(&mut s, "toggleChatIsMarkedAsUnread", json!({"@type":"ok"}));
    reply(&mut s, "getChat", marker_chat(false));
    s.consume(
        json!({"@type":"updateChatIsMarkedAsUnread","chat_id":11,"is_marked_as_unread":true}),
    );
    assert!(context(&s).is_none());
    let view = s.view.generation;
    s.command(Command::OpenGlobalSearchResult {
        generation: 99,
        chat_id: 11,
        message_id: MID,
        destination: crate::GlobalSearchDestination::Message,
    });
    assert_eq!(s.view.generation, view);
    assert_eq!(s.chats[&11].marked_unread, Some(true));
    assert!(context(&s).is_none() && !has_receipt(&s));
    global_anchor_selection(&mut s, 100, MID);
    // The new view still needs its real native open ACK and returned anchor.
    assert!(context(&s).is_none());
    history(&mut s, vec![global_anchor_row(MID)]);
    assert!(context(&s).is_none());
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let scope = current_scope(&s);
    assert!(scope.clears_marker);
    assert!(!has_receipt(&s));
}

#[test]
fn native_nullable_ordinary_history_topic_omission_never_creates_an_implicit_receipt() {
    let mut s = fixture();
    s.command(Command::OpenChat(11));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let mut real = raw(11, MID, "Native omitted nullable topic");
    real["self_destruct_in"] = json!(0.);
    real["ephemeral_message_id"] = json!(0);
    let mut malformed = raw(11, NEWER, "Malformed topic");
    malformed["topic_id"] = json!(true);
    let mut absent_required = raw(11, 7 << 20, "Missing ID");
    absent_required.as_object_mut().unwrap().remove("id");
    history(&mut s, vec![real, malformed, absent_required]);
    assert!(s.view.contexts[&MID].ordinary_topic);
    assert!(!s.view.contexts[&NEWER].ordinary_topic);
    assert!(!s.view.rows.contains_key(&(7 << 20)));
    let scope = current_scope(&s);
    assert!(!has_receipt(&s));
    let wrong = Permit::new();
    let wrong_stamp = stamp(&s, NEWER);
    queue(&mut s, scope, NEWER, wrong_stamp, wrong.clone());
    assert!(wrong.is_revoked() && !has_receipt(&s));
    let valid = Permit::new();
    let proof = stamp(&s, MID);
    queue(&mut s, scope, MID, proof, valid.clone());
    let wire = dispatch(&mut s, "viewMessages");
    assert!(s.allow_native_receipt_dispatch(&wire, Instant::now()));
    assert_eq!(wire["message_ids"], json!([MID]));
    assert_eq!(wire["force_read"], false);
}

#[test]
fn reopened_manual_marker_rejects_mixed_sponsored_id_without_consuming_marker_permission() {
    let mut s = fixture();
    s.consume(json!({"@type":"updateNewChat","chat":marker_chat(true)}));
    s.command(Command::OpenChat(11));
    reply(&mut s, "openChat", json!({"@type":"ok"}));
    let mut outgoing = incoming(NEWER, "Already read outgoing text");
    outgoing["is_outgoing"] = true.into();
    history(&mut s, vec![outgoing]);
    let fresh = current_scope(&s);
    assert!(fresh.clears_marker);
    let exact = Stamp::viewed_text_row(&s.view.rows[&NEWER], true).unwrap();
    let p = Permit::new();
    queue(&mut s, fresh, NEWER, exact, p.clone());
    const AD: i64 = ((i32::MAX as i64) << 20) + 2;
    let q = s
        .requests
        .iter_mut()
        .find(|q| q["@type"] == "viewMessages")
        .unwrap();
    q["message_ids"] = json!([AD, NEWER]);
    while let Some(q) = s.next_native_request() {
        assert_ne!(q["@type"], "viewMessages");
    }
    assert!(p.is_revoked());
    assert_eq!(current_scope(&s), fresh);
    assert_eq!(s.chats[&11].marked_unread, Some(true));

    queue(&mut s, fresh, NEWER, exact, Permit::new());
    let q = std::iter::from_fn(|| s.next_native_request())
        .find(|q| q["@type"] == "viewMessages")
        .expect("genuine ordinary marker scope still available");
    assert_eq!(q["message_ids"], json!([NEWER]));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert_eq!(s.chats[&11].marked_unread, Some(true));
    s.consume(
        json!({"@type":"updateChatIsMarkedAsUnread","chat_id":11,"is_marked_as_unread":false}),
    );
    assert_eq!(s.chats[&11].marked_unread, Some(false));
}
