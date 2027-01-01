//! No Telegram session and no user files. Only explicitly created synthetic
//! fixtures model what the native cache worker might actually do to an inode.
use super::*;
use crate::media::cache_removal::{Command as C, Review, Status};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, symlink},
    path::PathBuf,
    time::{Duration, Instant},
};
const MID: i64 = 5 << 20;
struct Fixture {
    root: PathBuf,
    path: PathBuf,
    row: Value,
    file: Value,
    s: State,
    r: Review,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let mut rand = [0; 16];
        getrandom::fill(&mut rand).unwrap();
        let root = std::env::temp_dir().join(format!(
            "sedge-reviewed-cache-{:x}",
            u128::from_le_bytes(rand)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let files = root.join("files");
        fs::DirBuilder::new().mode(0o700).create(&files).unwrap();
        let sub = files.join("documents");
        fs::DirBuilder::new().mode(0o700).create(&sub).unwrap();
        let path = sub.join("fixture");
        fs::write(&path, b"example").unwrap();
        let file = json!({"@type":"file","id":8,"size":7,"expected_size":7,
            "local":{"@type":"localFile","path":path,"is_downloading_completed":true,"is_downloading_active":false,
            "can_be_deleted":true,"can_be_downloaded":true,"downloaded_prefix_size":7,"downloaded_size":7,"download_offset":0},
            "remote":{"@type":"remoteFile","id":"original-fixture","unique_id":"unique_fixture","is_uploading_active":false,"is_uploading_completed":true,"uploaded_size":7}});
        let mut row = raw(11, MID, "receipt");
        for(k,v)in json!({"can_be_saved":true,"is_channel_post":false,"paid_message_star_count":0,"is_paid_star_suggested_post":false,
            "is_paid_gram_suggested_post":false,"media_album_id":"0","ephemeral_message_id":0,"self_destruct_in":0.0}).as_object().unwrap(){row[k]=v.clone();}
        row["content"] = json!({"@type":"messageDocument","document":{"@type":"document","file_name":"design.txt","document":file}});
        let mut s = typing_fixture();
        s.options.data_dir = root.clone();
        reply(&mut s, "openChat", json!({"@type":"ok"}));
        history(&mut s, vec![row.clone()]);
        s.command(Command::SelectMessage {
            chat_id: 11,
            message_id: MID,
        });
        reply(
            &mut s,
            "getMessageProperties",
            json!({"@type":"messageProperties","can_be_replied":true}),
        );
        let r = Review::from_message(&s.view.rows[&MID]).unwrap();
        Self {
            root,
            path,
            row,
            file,
            s,
            r,
        }
    }
    fn review(&mut self) {
        self.s
            .command(Command::CacheRemoval(C::Review(self.r.clone())));
    }
    fn ack_step(&mut self, method: &str, v: Value) {
        let w = dispatch(&mut self.s, method);
        assert!(self.s.allow_cache_dispatch(&w));
        wire_reply(&mut self.s, &w, v);
    }
    fn checked(&mut self) {
        self.review();
        self.ack_step("getMessage", self.row.clone());
        self.ack_step("getFile", self.file.clone());
        assert_eq!(self.last(), Some(Status::Ready));
        assert!(!self.queued("deleteFile"));
    }
    fn queue_remove(&mut self) {
        self.checked();
        self.s
            .command(Command::CacheRemoval(C::Confirm(self.r.clone())));
        self.ack_step("getMessage", self.row.clone());
        self.ack_step("getFile", self.file.clone());
        assert!(self.queued("deleteFile"));
    }
    fn sent(&mut self) {
        self.queue_remove();
        let w = dispatch(&mut self.s, "deleteFile");
        assert!(self.s.allow_cache_dispatch(&w));
        assert!(!self.s.allow_cache_dispatch(&w));
        wire_reply(&mut self.s, &w, json!({"@type":"ok"}));
    }
    fn absent(&self) -> Value {
        let mut f = self.file.clone();
        f["local"] = json!({"@type":"localFile","path":"","can_be_deleted":false,"can_be_downloaded":true,
        "is_downloading_active":false,"is_downloading_completed":false,"download_offset":0,"downloaded_size":0,"downloaded_prefix_size":0});
        f
    }
    fn last(&self) -> Option<Status> {
        self.s.events.iter().rev().find_map(|e| {
            if let Event::CacheRemoval(e) = e {
                Some(e.status)
            } else {
                None
            }
        })
    }
    fn queued(&self, k: &str) -> bool {
        self.s.requests.iter().any(|v| v["@type"] == k)
    }
}
#[test]
fn cache_confirm_requires_two_native_checks_ack_and_exact_old_path_absence() {
    let mut f = Fixture::new();
    let saved = f.root.join("separate-save-as");
    fs::copy(&f.path, &saved).unwrap();
    f.sent();
    assert!(f.path.exists() && !f.s.profile_switch_ready());
    f.s.command(Command::PrepareMediaExport {
        ticket: 3,
        chat_id: 11,
        message_id: MID,
        file_id: 8,
    });
    assert!(matches!(
        f.s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 3,
            result: Err(_),
            ..
        })
    ));
    f.s.command(Command::DownloadMedia {
        generation: 7,
        chat_id: 11,
        message_id: MID,
        file_id: 8,
    });
    assert!(matches!(
        f.s.events.back(),
        Some(Event::MediaFailed {
            generation: 7,
            cancel: false,
            ..
        })
    ));
    fs::remove_file(&f.path).unwrap(); // model native unlink
    f.ack_step("getFile", f.absent());
    assert_eq!(f.last(), Some(Status::Removed));
    assert_eq!(fs::read(saved).unwrap(), b"example");
    assert!(f.s.view.rows[&MID].local_media.is_none());
    assert!(!f.queued("deleteMessages"));
    assert!(!f.queued("optimizeStorage"));
}
#[test]
fn cache_native_ack_is_not_removal_if_path_remains_replaced_or_renamed() {
    for case in [
        "ignored-unlink",
        "dangling",
        "parent",
        "moved",
        "native-present",
        "unknown-file",
    ] {
        let mut f = Fixture::new();
        f.sent();
        let mut absent = f.absent();
        match case {
            "ignored-unlink" => {}
            "dangling" => {
                fs::remove_file(&f.path).unwrap();
                symlink("no-such-fixture", &f.path).unwrap();
            }
            "parent" => {
                let parent = f.path.parent().unwrap();
                fs::rename(parent, f.root.join("old")).unwrap();
                fs::create_dir(parent).unwrap();
            }
            "moved" => {
                fs::rename(&f.path, f.root.join("moved")).unwrap();
            }
            "native-present" => {
                fs::remove_file(&f.path).unwrap();
                absent = f.file.clone();
            }
            _ => {
                fs::remove_file(&f.path).unwrap();
                absent["remote"]["unique_id"] = json!("unrelated_fixture");
            }
        }
        f.ack_step("getFile", absent);
        assert_eq!(f.last(), Some(Status::Unknown), "{case}");
        let next = Review::from_message(&f.s.view.rows[&MID]).unwrap();
        f.s.command(Command::CacheRemoval(C::Review(next)));
        assert!(!f.queued("getMessage"));
        assert!(!f.queued("deleteFile"));
    }
}
#[test]
fn cache_cancellation_stale_authority_wrong_native_owner_and_expiry_do_not_mutate() {
    for case in [
        "cancel",
        "wrong wire",
        "untagged",
        "expired",
        "swapped inode",
        "other namespace",
        "hardlink",
        "signed out",
    ] {
        let mut f = Fixture::new();
        f.queue_remove();
        let mut w = dispatch(&mut f.s, "deleteFile");
        match case {
            "cancel" => f.r.cancel(),
            "wrong wire" => w["file_id"] = json!(9),
            "untagged" => {
                w.as_object_mut().unwrap().remove("@extra");
            }
            "expired" => f.s.tick_cache(Instant::now() + Duration::from_secs(62)),
            "swapped inode" => {
                fs::rename(&f.path, f.root.join("original")).unwrap();
                fs::write(&f.path, b"example").unwrap();
            }
            "other namespace" => f.s.command(Command::OpenChat(22)),
            "hardlink" => fs::hard_link(&f.path, f.root.join("alias")).unwrap(),
            _ => f.s.command(Command::SignOut),
        }
        assert!(!f.s.allow_cache_dispatch(&w), "{case}");
        assert!(f.path.exists());
        assert!(!f.queued("deleteFile"));
    }
}
#[test]
fn cache_unknown_timeout_revoke_and_alias_fail_closed() {
    let mut f = Fixture::new();
    f.queue_remove();
    let w = dispatch(&mut f.s, "deleteFile");
    assert!(f.s.allow_cache_dispatch(&w));
    f.s.tick_cache(Instant::now() + Duration::from_secs(42));
    assert_eq!(f.last(), Some(Status::Unknown));
    wire_reply(&mut f.s, &w, json!({"@type":"ok"}));
    assert!(!f.queued("getFile"));
    for case in [
        "alias row",
        "not deletable",
        "missing active flag",
        "remote URL",
        "not reusable",
        "protected",
        "topic",
    ] {
        let mut f = Fixture::new();
        if case == "alias row" {
            let mut row = f.row.clone();
            row["id"] = json!(6 << 20);
            row["content"]["document"]["document"]["id"] = json!(9);
            f.s.consume(json!({"@type":"updateNewMessage","message":row}));
            f.review();
        } else {
            let mut row = f.row.clone();
            let file = &mut row["content"]["document"]["document"];
            match case {
                "not deletable" => file["local"]["can_be_deleted"] = json!(false),
                "missing active flag" => {
                    file["remote"]
                        .as_object_mut()
                        .unwrap()
                        .remove("is_uploading_active");
                }
                "remote URL" => file["remote"]["id"] = json!("https://example.invalid"),
                "not reusable" => file["local"]["can_be_downloaded"] = json!(false),
                "protected" => row["can_be_saved"] = json!(false),
                _ => row["topic_id"] = json!({"@type":"messageTopicForum","forum_topic_id":2}),
            };
            f.review();
            f.ack_step("getMessage", row);
        }
        assert_eq!(f.last(), Some(Status::Unavailable), "{case}");
        assert!(!f.queued("deleteFile"));
    }
}

#[test]
fn cache_real_worker_outbox_dispatches_one_reviewed_native_remove() {
    let mut f = Fixture::new();
    // Drain ordinary synthetic startup reads before exercising the same
    // next_native_request boundary used immediately before td_send.
    while let Some(w) = f.s.next_native_request() {
        assert_ne!(w["@type"], "deleteFile");
    }
    f.review();
    for method in ["getMessage", "getFile"] {
        let w = f.s.next_native_request().unwrap();
        assert_eq!(w["@type"], method);
        let response = if method == "getMessage" {
            f.row.clone()
        } else {
            f.file.clone()
        };
        wire_reply(&mut f.s, &w, response);
    }
    assert!(f.s.next_native_request().is_none());
    f.s.command(Command::CacheRemoval(C::Confirm(f.r.clone())));
    for method in ["getMessage", "getFile", "deleteFile"] {
        let w = f.s.next_native_request().unwrap();
        assert_eq!(w["@type"], method);
        let response = match method {
            "getMessage" => f.row.clone(),
            "getFile" => f.file.clone(),
            _ => {
                assert_eq!(w.as_object().unwrap().len(), 3);
                assert_eq!(w["file_id"], 8);
                json!({"@type":"ok"})
            }
        };
        wire_reply(&mut f.s, &w, response);
    }
    let w = f.s.next_native_request().unwrap();
    assert_eq!(w["@type"], "getFile");
    // Driver acknowledged while leaving this original fixture in place.
    let absent = f.absent();
    wire_reply(&mut f.s, &w, absent);
    assert_eq!(f.last(), Some(Status::Unknown));
    f.s.command(Command::CacheRemoval(C::Confirm(f.r.clone())));
    assert!(f.s.next_native_request().is_none());
}

#[test]
fn cache_submitted_owner_excludes_competing_delivery_and_quote_until_native_readback() {
    let mut f = Fixture::new();
    f.s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":11,"first_name":"Fixture","type":{"@type":"userTypeRegular"},"have_access":true}}));
    f.s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":11,"title":"Fixture chat","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true}}}));
    assert_eq!(
        f.s.access.can_send_with_options(11),
        Some(true),
        "competition must otherwise be eligible"
    );
    f.sent();
    assert!(f.s.send_busy(11));
    assert!(!f.s.profile_switch_ready());
    // A detached callback must not claim an independent text/reply owner
    // while the exact received file is still awaiting native absence.
    f.s.request_text_delivery(11, 42);
    assert!(f.s.events.iter().any(|e| matches!(
        e,
        Event::TextDeliveryReady {
            generation: 42,
            result: Err(_),
            ..
        }
    )));
    let quote = crate::quote::Target {
        chat: 11,
        message: MID,
        generation: 1,
    };
    let permit = crate::quote::Permit::new(quote);
    f.s.command(Command::Quote(crate::quote::Command::Open {
        target: quote,
        permit,
    }));
    assert!(f.s.events.iter().any(
        |e| matches!(e,Event::Quote(crate::quote::Event::Result{target,..})if *target==quote)
    ));
    assert!(!f.queued("sendMessage"));
    assert!(!f.queued("viewMessages"));
    assert!(!f.queued("openMessageContent"));
    assert!(!f.queued("deleteFile"));
    fs::remove_file(&f.path).unwrap();
    f.ack_step("getFile", f.absent());
    assert_eq!(f.last(), Some(Status::Removed));
    assert!(!f.s.send_busy(11));
}

fn enable_basic_delivery(f: &mut Fixture) {
    f.s.consume(json!({"@type":"updateUser","user":{"@type":"user","id":11,"first_name":"Fixture","type":{"@type":"userTypeRegular"},"have_access":true}}));
    f.s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":11,"title":"Fixture chat","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true}}}));
    assert!(f.s.access.reviewed_basic_target(11).is_some());
}
fn manual_card() -> crate::contact_card::Card {
    crate::contact_card::Card::manual("Synthetic", "Gardener", "+12025550123").unwrap()
}
fn manual_point(generation: u64) -> crate::location::Review {
    crate::location::Review::new(
        11,
        generation,
        crate::location::Point::parse("12.123456", "-34.5").unwrap(),
    )
    .unwrap()
}
fn card_review(f: &mut Fixture, generation: u64) -> crate::contact_card::Permit {
    let p = crate::contact_card::Permit::new(11, generation);
    f.s.command(Command::ContactCard(crate::contact_card::Command::Review {
        chat_id: 11,
        generation,
        permit: p.clone(),
        card: manual_card(),
    }));
    p
}
fn basic_preflights(f: &mut Fixture) {
    for (method, response) in [
        (
            "getChat",
            json!({"@type":"chat","id":11,"title":"Fixture chat","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"block_list":null,"permissions":{"can_send_basic_messages":true}}),
        ),
        (
            "getUser",
            json!({"@type":"user","id":11,"type":{"@type":"userTypeRegular"}}),
        ),
        (
            "canSendMessageToUser",
            json!({"@type":"canSendMessageToUserResultOk"}),
        ),
    ] {
        let w = dispatch(&mut f.s, method);
        assert!(f.s.claim_reviewed_operation_dispatch(&w));
        wire_reply(&mut f.s, &w, response);
    }
}
#[test]
fn cache_review_and_readback_hold_both_reviewed_basic_lanes_until_exact_terminal() {
    let mut f = Fixture::new();
    enable_basic_delivery(&mut f);
    f.checked();
    let p = card_review(&mut f, 1);
    let loc = manual_point(1);
    f.s.command(Command::StaticLocation(crate::location::Command::Review(
        loc.clone(),
    )));
    assert!(!p.active() && !loc.live());
    assert!(f.s.cache_removal.active_review());
    assert!(!f.s.contact_cards.active_work() && !f.s.locations.active());
    assert!(!f.queued("sendMessage"));
    // The current cache review owns the exact source selection. A competing
    // read/export receives an explicit failure without consuming the owner.
    f.s.command(Command::PrepareMediaExport {
        ticket: 77,
        chat_id: 11,
        message_id: MID,
        file_id: 8,
    });
    assert!(matches!(
        f.s.events.back(),
        Some(Event::MediaExportPermission {
            ticket: 77,
            result: Err(_),
            ..
        })
    ));
    assert!(f.s.cache_removal.active_review());
    f.s.command(Command::CacheRemoval(C::Confirm(f.r.clone())));
    f.ack_step("getMessage", f.row.clone());
    f.ack_step("getFile", f.file.clone());
    let w = dispatch(&mut f.s, "deleteFile");
    assert!(f.s.claim_reviewed_operation_dispatch(&w));
    assert!(!f.s.claim_reviewed_operation_dispatch(&w));
    wire_reply(&mut f.s, &w, json!({"@type":"ok"}));
    let p = card_review(&mut f, 2);
    let loc = manual_point(2);
    f.s.command(Command::StaticLocation(crate::location::Command::Review(
        loc.clone(),
    )));
    assert!(!p.active() && !loc.live());
    assert!(f.s.cache_removal.busy() && f.s.send_busy(11));
    assert!(!f.queued("deleteFile") && !f.queued("sendMessage"));
    fs::remove_file(&f.path).unwrap();
    f.ack_step("getFile", f.absent());
    assert_eq!(f.last(), Some(Status::Removed));
    let p = card_review(&mut f, 3);
    assert!(p.active());
    basic_preflights(&mut f);
    assert!(f.s.contact_cards.active());
}
#[test]
fn both_basic_reviews_and_their_unresolved_native_sends_exclude_cache_without_consuming_reviewed_payload()
 {
    use crate::contact_card::{Command as CC, Event as CE, Outcome};
    use crate::location::{Command as LC, Status as LS};
    for location in [false, true] {
        let mut f = Fixture::new();
        enable_basic_delivery(&mut f);
        let p = card_review(&mut f, 1);
        let loc = manual_point(1);
        if location {
            p.revoke(); // Explicitly retire this prewire form, then select the other actual payload.
            f.s.command(Command::StaticLocation(LC::Review(loc.clone())));
            assert!(loc.live() && f.s.locations.active_review());
        } else {
            assert!(p.active());
        }
        basic_preflights(&mut f);
        f.review();
        assert_eq!(f.last(), Some(Status::Unavailable));
        assert!(!f.s.cache_removal.busy() && !f.queued("deleteFile"));
        if location {
            f.s.command(Command::StaticLocation(LC::Confirm(loc.clone())));
        } else {
            let token =
                f.s.events
                    .iter()
                    .rev()
                    .find_map(|e| match e {
                        Event::ContactCard(CE::Ready {
                            generation: 1,
                            result: Ok(r),
                            ..
                        }) => Some(r.token),
                        _ => None,
                    })
                    .expect("exact card review");
            f.s.command(Command::ContactCard(CC::Confirm {
                chat_id: 11,
                generation: 1,
                token,
                permit: p.clone(),
            }));
        }
        basic_preflights(&mut f);
        let w = dispatch(&mut f.s, "sendMessage");
        let expected = if location {
            "inputMessageLocation"
        } else {
            "inputMessageContact"
        };
        assert_eq!(w["input_message_content"]["@type"], expected);
        assert!(f.s.claim_reviewed_operation_dispatch(&w));
        assert!(!f.s.claim_reviewed_operation_dispatch(&w));
        wire_reply(&mut f.s, &w, json!({"@type":"ok"})); // Native response is ambiguous.
        assert!(f.s.send_busy(11));
        if location {
            assert!(f.s.events.iter().any(|e|matches!(e,Event::StaticLocation(e)if e.review.same(&loc)&&matches!(e.status,LS::Unknown))));
        } else {
            assert!(f.s.events.iter().any(|e| matches!(
                e,
                Event::ContactCard(CE::Result {
                    outcome: Outcome::Unverified(_),
                    ..
                })
            )));
        }
        let retry = Review::from_message(&f.s.view.rows[&MID]).unwrap();
        f.s.command(Command::CacheRemoval(C::Review(retry)));
        assert_eq!(f.last(), Some(Status::Unavailable));
        assert!(!f.s.cache_removal.busy() && !f.queued("sendMessage") && !f.queued("deleteFile"));
        assert!(f.path.exists(), "nothing removes the synthetic file");
    }
}
#[test]
fn ambiguous_cache_readback_keeps_exact_file_quarantine_without_inventing_a_chat_or_contact_lock() {
    let mut f = Fixture::new();
    enable_basic_delivery(&mut f);
    f.sent();
    // Native reports absence but the pinned old inode still exists.
    f.ack_step("getFile", f.absent());
    assert_eq!(f.last(), Some(Status::Unknown));
    assert!(!f.s.cache_removal.busy());
    assert!(f.path.exists());
    f.s.command(Command::DownloadMedia {
        generation: 88,
        chat_id: 11,
        message_id: MID,
        file_id: 8,
    });
    assert!(matches!(
        f.s.events.back(),
        Some(Event::MediaFailed { generation: 88, .. })
    ));
    assert!(!f.queued("downloadFile"));
    let p = card_review(&mut f, 3);
    assert!(
        p.active(),
        "unrelated manual basic payload does not read the unresolved inode"
    );
    basic_preflights(&mut f);
    assert!(f.s.contact_cards.active());
    let retry = Review::from_message(&f.s.view.rows[&MID]).unwrap();
    f.s.command(Command::CacheRemoval(C::Review(retry)));
    assert_eq!(f.last(), Some(Status::Unknown));
    assert!(!f.queued("deleteFile"));
}

#[test]
fn final_typed_physical_guard_refuses_forged_cache_as_card_and_card_as_cache() {
    use crate::contact_card::{Command as CC, Event as CE};
    let mut f = Fixture::new();
    enable_basic_delivery(&mut f);
    f.queue_remove();
    let w = dispatch(&mut f.s, "deleteFile");
    let forged = json!({"@type":"sendMessage","@extra":w["@extra"],"chat_id":11,"input_message_content":manual_card().input()});
    assert!(!f.s.claim_reviewed_operation_dispatch(&forged));
    assert_eq!(f.last(), Some(Status::Unavailable));
    assert!(!f.s.cache_removal.busy() && !f.queued("sendMessage") && !f.queued("deleteFile"));
    let p = card_review(&mut f, 1);
    basic_preflights(&mut f);
    let token =
        f.s.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::ContactCard(CE::Ready {
                    generation: 1,
                    result: Ok(r),
                    ..
                }) => Some(r.token),
                _ => None,
            })
            .expect("exact card review");
    f.s.command(Command::ContactCard(CC::Confirm {
        chat_id: 11,
        generation: 1,
        token,
        permit: p,
    }));
    basic_preflights(&mut f);
    let w = dispatch(&mut f.s, "sendMessage");
    let forged = json!({"@type":"deleteFile","@extra":w["@extra"],"file_id":8});
    assert!(!f.s.claim_reviewed_operation_dispatch(&forged));
    assert!(!f.s.contact_cards.active_work() && !f.s.cache_removal.busy());
    assert!(f.path.exists());
}
