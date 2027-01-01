use super::State;
use crate::{
    AuthStage, Event,
    draft_storage::Store,
    drafts::{DraftCommand as C, DraftEvent as E},
};
#[derive(Default)]
pub(super) struct DraftSession {
    own: i64,
    root: Option<crate::storage::DirectoryIdentity>,
    opened_for: Option<i64>,
    store: Option<Result<Store, String>>,
    generation: u64,
    last_revision: u64,
    pub(super) blocked: bool,
}
impl State {
    pub(crate) fn bind_draft_profile(&mut self, root: crate::storage::DirectoryIdentity) {
        self.drafts.root = Some(root);
    }
    pub(super) fn observe_draft_identity(&mut self, own: i64) {
        self.drafts.own = own;
        if self.drafts.opened_for.is_some_and(|id| id != own) {
            // TDLib may clear my_id during a correlated logOut. That is not
            // permission to delete another positive account's retained copy.
            if self.account.signing_out() && own == 0 {
                return;
            }
            self.drafts.blocked = true;
            // These replies may be queued for the old account but not yet
            // delivered to the UI. Discard old snapshots and grants before
            // publishing the quarantine transition or cancellation verdicts.
            self.events.retain(|event| {
                !matches!(
                    event,
                    Event::Voice(_)
                        | Event::Settings(crate::settings::SettingsEvent::Storage { .. })
                )
            });
            // Revoke the shared capture/playback permit before any UI callback
            // can run. The transport also refuses every queued native dispatch.
            self.cancel_voice_scope("Telegram account identity changed.");
            // The typing observer runs first, revoking old leases without
            // dispatching a cancellation under the changed identity. Use the
            // ordinary non-ready transition for every other scoped review.
            if self.account.signing_out() {
                self.interrupt_sign_out();
            }
            self.transition_authorization(AuthStage::Unsupported(
                "Telegram account identity changed. Close and reconnect.".into(),
            ));
            // An old action may still be queued in our actor, not in TDLib.
            // No request may cross the changed-account boundary now.
            self.take_queued_requests(|_| true);
            // Scoped shutdown can retire a pending tag before this purge.
            // Drop every orphaned unsent payload as well, not just those
            // still present in the correlation table.
            for mut request in self.requests.drain(..) {
                crate::transport::redact_auth_request(&mut request);
            }
            self.chats_dirty = false;
            self.events.push_back(Event::PrivateDrafts(E::Status {
                generation: self.drafts.generation,
                result: Err(
                    "The active Telegram identity changed. Private drafts are unavailable.".into(),
                ),
            }));
            return;
        }
        if self.auth == AuthStage::Ready && !self.account.signing_out() {
            self.open_local_drafts();
        }
    }
    pub(super) fn open_local_drafts(&mut self) {
        let own = self.drafts.own;
        if self.auth != AuthStage::Ready
            || self.account.signing_out()
            || own <= 0
            || self.drafts.blocked
        {
            return;
        }
        if self.drafts.store.is_some() {
            return;
        }
        self.drafts.opened_for = Some(own);
        self.drafts.store = Some(
            self.drafts
                .root
                .ok_or_else(|| "The private profile identity is not verified.".to_owned())
                .and_then(|root| {
                    Store::load_bound(
                        &self.options.data_dir,
                        self.options.dc,
                        own,
                        &self.database_key,
                        root,
                    )
                }),
        );
        self.emit_draft_status();
    }
    fn emit_draft_status(&mut self) {
        let result = match self.drafts.store.as_ref() {
            Some(Ok(store)) => Ok(store.snapshot()),
            Some(Err(e)) => Err(e.clone()),
            None => Err("Waiting for the authenticated Telegram identity.".into()),
        };
        self.events.push_back(Event::PrivateDrafts(E::Status {
            generation: self.drafts.generation,
            result,
        }));
    }
    pub(super) fn local_draft_command(&mut self, command: C) {
        let ready = self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && self.drafts.opened_for == Some(self.drafts.own)
            && !self.drafts.blocked;
        match command {
            C::Configure {
                generation,
                enabled,
            } => {
                let result = if ready && generation > self.drafts.generation {
                    self.drafts.generation = generation;
                    self.drafts.last_revision = 0;
                    match self.drafts.store.as_mut() {
                        Some(Ok(store)) => store.configure(enabled).map(|()| store.snapshot()),
                        Some(Err(reason)) => Err(reason.clone()),
                        None => Err("The profile draft key is not available.".into()),
                    }
                } else {
                    Err("The private draft preference is no longer current.".into())
                };
                self.events
                    .push_back(Event::PrivateDrafts(E::Status { generation, result }));
            }
            C::Write {
                generation,
                key,
                revision,
                draft,
            } => {
                let result = if ready
                    && generation == self.drafts.generation
                    && revision > self.drafts.last_revision
                {
                    self.drafts.last_revision = revision;
                    match self.drafts.store.as_mut() {
                        Some(Ok(store)) => store.write(key, draft),
                        _ => Err("Device draft storage is unavailable.".into()),
                    }
                } else {
                    Err("This device draft operation is no longer current.".into())
                };
                self.events.push_back(Event::PrivateDrafts(E::Written {
                    generation,
                    key,
                    revision,
                    result,
                }));
            }
        }
    }
    pub(super) fn remove_drafts_after_logout(&mut self) {
        // Only called after correlated logOut Ok + loggingOut + Closed. Never
        // wipe on normal close, an interrupted logout, or a failed logOut.
        if self.drafts.blocked {
            self.events
                .push_back(Event::PrivateDrafts(E::LogoutCleanupFailed));
            return;
        }
        if let Some(store) = self.drafts.store.as_mut() {
            let removed = match store {
                Ok(store) => store.configure(false),
                Err(_) => Err("Previously stored drafts could not be verified.".into()),
            };
            if removed.is_err() {
                self.events
                    .push_back(Event::PrivateDrafts(E::LogoutCleanupFailed));
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        DcMode, Options,
        drafts::DraftText,
        forum::{ConversationKey, ConversationScope},
        storage::DatabaseKey,
    };
    use serde_json::json;
    use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let mut id = [0u8; 16];
            getrandom::fill(&mut id).unwrap();
            let p =
                std::env::temp_dir().join(format!("sedge-draft-actor-{}", u128::from_be_bytes(id)));
            fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
            Self(p.canonicalize().unwrap())
        }
        fn state(&self) -> State {
            use std::os::unix::fs::MetadataExt;
            let info = fs::metadata(&self.0).unwrap();
            let mut state = State::new(
                Options {
                    dc: DcMode::Production,
                    api_id: 123,
                    api_hash: "f".repeat(32),
                    data_dir: self.0.clone(),
                },
                DatabaseKey::test_key(),
            );
            state.bind_draft_profile(crate::storage::DirectoryIdentity(info.dev(), info.ino()));
            state
        }
        fn path(&self) -> PathBuf {
            self.0.join("private-drafts-v1")
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }
    fn authorize(s: &mut State) {
        s.consume(json!({"@type":"updateAuthorizationState","authorization_state":{"@type":"authorizationStateReady"}}))
    }
    fn identity(s: &mut State, id: i64) {
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":id.to_string()}}))
    }
    fn configure(s: &mut State, generation: u64, enabled: bool) {
        s.command(crate::Command::PrivateDrafts(C::Configure {
            generation,
            enabled,
        }));
    }
    fn write(
        s: &mut State,
        generation: u64,
        revision: u64,
        key: ConversationKey,
        text: Option<&str>,
    ) {
        s.command(crate::Command::PrivateDrafts(C::Write {
            generation,
            key,
            revision,
            draft: text.map(|t| DraftText {
                text: t.into(),
                spans: vec![],
            }),
        }));
    }
    fn chat(id: i64) -> ConversationKey {
        ConversationKey {
            chat_id: id,
            scope: ConversationScope::Chat,
        }
    }
    #[test]
    fn only_actual_ready_identity_opens_and_scoped_stale_writes_never_replay() {
        let p = Temp::new();
        let mut s = p.state();
        configure(&mut s, 1, true);
        assert!(!p.path().exists());
        authorize(&mut s);
        configure(&mut s, 1, true);
        assert!(!p.path().exists());
        // malformed my_id does not authenticate the store.
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueString","value":"123"}}));
        configure(&mut s, 1, true);
        assert!(!p.path().exists());
        identity(&mut s, 123);
        assert!(s.events.iter().any(
            |e| matches!(e,Event::PrivateDrafts(E::Status{generation:0,result:Ok(v)}) if !v.enabled)
        ));
        configure(&mut s, 1, true);
        assert!(p.path().exists());
        write(&mut s, 1, 1, chat(5), Some("old"));
        write(&mut s, 1, 2, chat(5), Some("new"));
        let bytes = fs::read(p.path()).unwrap();
        write(&mut s, 1, 1, chat(5), None);
        write(&mut s, 0, 3, chat(5), None);
        assert_eq!(fs::read(p.path()).unwrap(), bytes);
        write(&mut s, 1, 3, ConversationKey::forum(5, 1), Some("topic"));
        let snapshot = Store::load(&p.0, DcMode::Production, 123, &DatabaseKey::test_key())
            .unwrap()
            .snapshot();
        assert_eq!(snapshot.values.len(), 2);
        assert!(
            snapshot
                .values
                .into_iter()
                .any(|(key, value)| key == chat(5) && value.text == "new")
        );
        assert!(
            s.requests
                .iter()
                .all(|r| r["@type"] != "setChatDraftMessage")
        );
        identity(&mut s, 456);
        assert_ne!(s.auth, AuthStage::Ready);
        let bytes = fs::read(p.path()).unwrap();
        write(&mut s, 1, 4, chat(5), None);
        authorize(&mut s);
        assert_ne!(s.auth, AuthStage::Ready);
        assert_eq!(fs::read(p.path()).unwrap(), bytes);
    }
    #[test]
    fn identity_loss_revokes_native_typing_and_queued_actions_preserving_ciphertext() {
        use crate::{Command, typing::Permit};
        use std::time::{Duration, Instant};
        for lost in [
            json!({"@type":"optionValueEmpty"}),
            json!({"@type":"optionValueString","value":"123"}),
            json!({"@type":"optionValueInteger","value":(1i64 << 53).to_string()}),
            json!({"@type":"optionValueInteger","value":"456"}),
        ] {
            let p = Temp::new();
            let mut s = p.state();
            identity(&mut s, 123);
            authorize(&mut s);
            configure(&mut s, 1, true);
            s.consume(
                json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}),
            );
            s.consume(json!({"@type":"updateNewChat","chat":{"id":11,"title":"Fixture","type":{"@type":"chatTypePrivate","user_id":11},"has_protected_content":false,"permissions":{"can_send_basic_messages":true}}}));
            s.command(Command::OpenChat(11));
            let ix = s
                .requests
                .iter()
                .position(|r| r["@type"] == "canSendMessageToUser")
                .unwrap();
            let r = s.requests.remove(ix);
            s.consume(json!({"@type":"canSendMessageToUserResultOk","@extra":r["@extra"]}));
            assert_eq!(s.access.can_send(11), Some(true));
            let permit = Permit::new();
            let now = Instant::now();
            let connection = s.typing_connection_epoch();
            s.typing_pulse(1, 11, 1, connection, permit.clone(), now);
            let ix = s
                .requests
                .iter()
                .position(|r| r["@type"] == "sendChatAction")
                .unwrap();
            let actual = s.requests.remove(ix);
            assert!(s.allow_native_typing_dispatch(&actual, now));
            let before = s.requests.len();
            write(&mut s, 1, 1, chat(11), Some("private local fixture"));
            assert!(
                permit.is_allowed(),
                "local encrypted writes do not cancel or generate native typing"
            );
            assert_eq!(s.requests.len(), before);
            let sealed = fs::read(p.path()).unwrap();
            s.typing_pulse(
                1,
                11,
                1,
                connection,
                permit.clone(),
                now + Duration::from_secs(4),
            );
            assert!(s.requests.iter().any(|r| r["@type"] == "sendChatAction"));
            s.consume(json!({"@type":"updateOption","name":"my_id","value":lost}));
            assert!(!permit.is_allowed());
            assert!(s.profile_identity_blocked());
            assert!(matches!(s.auth, AuthStage::Unsupported(_)));
            assert!(
                s.requests.is_empty(),
                "neither queued starts/cancels nor old native requests may escape"
            );
            assert!(!s.allow_native_typing_dispatch(&actual, now + Duration::from_secs(4)));
            identity(&mut s, 123);
            authorize(&mut s);
            assert!(matches!(s.auth, AuthStage::Unsupported(_)));
            write(&mut s, 1, 2, chat(11), None);
            assert!(s.requests.is_empty());
            assert_eq!(fs::read(p.path()).unwrap(), sealed);
        }
    }
    #[test]
    fn unexpected_positive_identity_during_logout_preserves_previous_account_copy() {
        let p = Temp::new();
        let mut s = p.state();
        identity(&mut s, 123);
        authorize(&mut s);
        configure(&mut s, 1, true);
        write(&mut s, 1, 1, chat(5), Some("fixture"));
        let sealed = fs::read(p.path()).unwrap();
        s.sign_out();
        s.observe_logout();
        s.logout_reply(&json!({"@type":"ok"}));
        identity(&mut s, 456);
        assert!(s.profile_identity_blocked());
        s.finished_close();
        assert!(
            s.events
                .iter()
                .any(|e| matches!(e, Event::SignOutResult(Err(_))))
        );
        assert_eq!(fs::read(p.path()).unwrap(), sealed);
    }
    fn scoped_voice_permit(s: &mut State) -> crate::voice::Permit {
        use crate::{
            Command,
            voice::{Intent, Update},
        };
        let chat = json!({"@type":"chat","id":123,"title":"Saved Messages","type":{"@type":"chatTypePrivate","user_id":123},"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_voice_notes":true}});
        s.consume(json!({"@type":"updateNewChat","chat":chat.clone()}));
        s.command(Command::OpenChat(123));
        s.command(Command::Voice(Intent::Check {
            chat_id: 123,
            generation: 1,
        }));
        let pos = s
            .requests
            .iter()
            .position(|v| v["@type"] == "getChat")
            .unwrap();
        let q = s.requests.remove(pos);
        let mut answer = chat;
        answer["@extra"] = q["@extra"].clone();
        s.consume(answer);
        s.events
            .iter()
            .find_map(|e| match e {
                Event::Voice(Update::Permission { result: Ok(p), .. }) => Some(p.clone()),
                _ => None,
            })
            .expect("verified Saved Messages voice permission")
    }
    #[test]
    fn identity_quarantine_revokes_capture_and_queued_voice_upload_without_consuming_retained_text()
    {
        use crate::{
            Command,
            voice::{Intent, Recording},
        };
        // Capture, queued-but-unsent upload, and native-dispatched unknown upload.
        for send_phase in 0..=2 {
            let p = Temp::new();
            let mut s = p.state();
            identity(&mut s, 123);
            authorize(&mut s);
            configure(&mut s, 1, true);
            write(&mut s, 1, 1, chat(123), Some("retained text"));
            let sealed = fs::read(p.path()).unwrap();
            let permit = scoped_voice_permit(&mut s);
            assert!(permit.valid());
            let mut staged = None;
            if send_phase != 0 {
                let recording = Recording::fixture(permit.clone());
                s.command(Command::Voice(Intent::Send {
                    permit: permit.clone(),
                    recording,
                }));
                let pos = s
                    .requests
                    .iter()
                    .position(|v| v["@type"] == "getChat")
                    .unwrap();
                let q = s.requests.remove(pos);
                s.consume(json!({"@extra":q["@extra"],"@type":"chat","id":123,"title":"Saved Messages","type":{"@type":"chatTypePrivate","user_id":123},"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_voice_notes":true}}));
                let body = s
                    .requests
                    .iter()
                    .find(|v| v["@type"] == "sendMessage")
                    .unwrap();
                let path = PathBuf::from(
                    body["input_message_content"]["voice_note"]["voice_note"]["path"]
                        .as_str()
                        .unwrap(),
                );
                assert!(path.exists());
                staged = Some(path);
                if send_phase == 2 {
                    // The owner is still pending but TDLib already owns the
                    // request; quarantine must not pretend a native terminal.
                    let pos = s
                        .requests
                        .iter()
                        .position(|v| v["@type"] == "sendMessage")
                        .unwrap();
                    s.requests.remove(pos);
                }
            }
            identity(&mut s, 456);
            assert!(s.profile_identity_blocked());
            assert!(!permit.valid());
            assert!(s.requests.is_empty());
            if let Some(path) = staged {
                if send_phase == 2 {
                    assert!(
                        path.exists(),
                        "unconfirmed native owner keeps the private stage until Closed"
                    );
                    assert!(!s.events.iter().any(|e| matches!(
                        e,
                        Event::Voice(crate::voice::Update::Result { result: Ok(()), .. })
                    )));
                    s.finished_close();
                    assert!(!path.exists());
                    assert!(s.events.iter().any(|e| matches!(
                        e,
                        Event::Voice(crate::voice::Update::Result { result: Err(_), .. })
                    )));
                } else {
                    assert!(!path.exists())
                }
            }
            s.command(Command::Voice(Intent::Send {
                permit: permit.clone(),
                recording: Recording::fixture(permit),
            }));
            assert!(s.requests.is_empty());
            assert_eq!(fs::read(p.path()).unwrap(), sealed);
        }
    }
    #[test]
    fn identity_quarantine_discards_queued_storage_reads_and_late_snapshots() {
        use crate::{
            Command,
            settings::{SettingsCommand, SettingsEvent},
            storage_statistics::{StorageCommand, StorageEvent},
        };
        let p = Temp::new();
        let mut s = p.state();
        identity(&mut s, 123);
        authorize(&mut s);
        s.command(Command::Settings(SettingsCommand::Browse { generation: 1 }));
        s.command(Command::Settings(SettingsCommand::Storage {
            generation: 1,
            action: StorageCommand::Refresh { request: 1 },
        }));
        let pos = s
            .requests
            .iter()
            .position(|v| v["@type"] == "getStorageStatisticsFast")
            .unwrap();
        let first = s.requests.remove(pos);
        s.consume(json!({"@extra":first["@extra"],"@type":"storageStatisticsFast","files_size":1,"file_count":1,"database_size":1,"language_pack_database_size":0,"log_size":0}));
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::Settings(SettingsEvent::Storage {
                event: StorageEvent::Fast { result: Ok(_), .. },
                ..
            })
        )));
        s.command(Command::Settings(SettingsCommand::Storage {
            generation: 1,
            action: StorageCommand::Refresh { request: 2 },
        }));
        let pos = s
            .requests
            .iter()
            .position(|v| v["@type"] == "getStorageStatisticsFast")
            .unwrap();
        let q = s.requests.remove(pos);
        assert!(
            s.requests
                .iter()
                .any(|v| v["@type"] == "getStorageStatistics")
        );
        // Simulate residual unsent JSON whose owners were already retired:
        // neither an activity start nor a cancellation may cross identity.
        for (tag, action) in [
            ("999998", json!({"@type":"chatActionTyping"})),
            ("999999", serde_json::Value::Null),
        ] {
            s.requests
                .push(json!({"@type":"sendChatAction","chat_id":123,"action":action,"@extra":tag}));
        }
        identity(&mut s, 456);
        assert!(s.profile_identity_blocked());
        assert!(s.requests.is_empty());
        assert!(!s.settings.export_scope_blocked());
        s.consume(json!({"@extra":q["@extra"],"@type":"storageStatisticsFast","files_size":1,"file_count":1,"database_size":1,"language_pack_database_size":0,"log_size":0}));
        assert!(!s.events.iter().any(|e| matches!(
            e,
            Event::Settings(SettingsEvent::Storage {
                event: StorageEvent::Fast { result: Ok(_), .. },
                ..
            })
        )));
    }
    #[test]
    fn normal_and_failed_logout_keep_drafts_only_confirmed_logout_removes() {
        let p = Temp::new();
        let mut s = p.state();
        identity(&mut s, 123);
        authorize(&mut s);
        configure(&mut s, 1, true);
        write(&mut s, 1, 1, chat(5), Some("fixture"));
        s.finished_close();
        let expected = fs::read(p.path()).unwrap();
        let mut s = p.state();
        identity(&mut s, 123);
        authorize(&mut s);
        s.sign_out();
        s.logout_reply(&json!({"@type":"error","code":400,"message":"OTHER"}));
        s.finished_close();
        assert_eq!(fs::read(p.path()).unwrap(), expected);
        let mut s = p.state();
        identity(&mut s, 123);
        authorize(&mut s);
        s.sign_out();
        s.observe_logout();
        s.logout_reply(&json!({"@type":"ok"}));
        identity(&mut s, 0);
        assert!(!s.profile_identity_blocked());
        assert!(p.path().exists());
        s.finished_close();
        assert!(!p.path().exists());
    }
    #[test]
    fn profile_identity_loss_never_retargets_contact_or_block_or_rewrites_local_draft() {
        use crate::{
            Command,
            blocked::{BlockUserCommand as BC, BlockUserEvent as BE, Outcome as BO},
            contact::{ManageCommand as MC, ManageEvent as ME, ManageOutcome as MO, ManageSource},
        };
        fn take(s: &mut State, method: &str) -> serde_json::Value {
            let ix = s
                .requests
                .iter()
                .position(|r| r["@type"] == method)
                .unwrap_or_else(|| panic!("missing native fixture request {method}"));
            s.requests.remove(ix)
        }
        fn answer(s: &mut State, method: &str, mut value: serde_json::Value) {
            let r = take(s, method);
            value["@extra"] = r["@extra"].clone();
            s.consume(value);
        }
        for block in [false, true] {
            for dispatched in [false, true] {
                let disk = Temp::new();
                let mut s = disk.state();
                identity(&mut s, 123);
                authorize(&mut s);
                configure(&mut s, 1, true);
                write(&mut s, 1, 1, chat(11), Some("private retained fixture"));
                write(
                    &mut s,
                    1,
                    2,
                    ConversationKey::forum(51, 1),
                    Some("topic fixture"),
                );
                let sealed = fs::read(disk.path()).unwrap();
                let user = json!({"@type":"user","id":11,"first_name":"Ada","last_name":"Fixture",
                    "is_support":false,"have_access":true,"is_contact":false,
                    "type":{"@type":"userTypeRegular"},"usernames":null});
                let private = json!({"@type":"chat","id":11,"title":"Ada Fixture",
                    "type":{"@type":"chatTypePrivate","user_id":11},"block_list":null,
                    "has_protected_content":false,"permissions":{"can_send_basic_messages":true}});
                s.consume(json!({"@type":"updateUser","user":user.clone()}));
                s.consume(json!({"@type":"updateNewChat","chat":private.clone()}));
                s.command(Command::OpenChat(11));
                assert_eq!(s.access.add_contact_candidate(11), Some(11));
                assert_eq!(s.access.block_user_candidate(11), Some(11));
                if block {
                    s.command(Command::BlockUser(BC::Review {
                        chat_id: 11,
                        generation: 1,
                    }));
                } else {
                    s.command(Command::ManageContact(MC::Review {
                        generation: 1,
                        source: ManageSource::PrivateChat { chat_id: 11 },
                    }));
                }
                answer(&mut s, "getChat", private.clone());
                answer(&mut s, "getUser", user.clone());
                if block {
                    let reviewed = s
                        .events
                        .iter()
                        .rev()
                        .find_map(|e| match e {
                            Event::BlockUser(BE::Review {
                                chat_id: 11,
                                generation: 1,
                                identity,
                            }) => Some(identity.clone()),
                            _ => None,
                        })
                        .expect("reviewed block identity");
                    s.command(Command::BlockUser(BC::Confirm {
                        chat_id: 11,
                        generation: 1,
                        reviewed,
                    }));
                    answer(&mut s, "getChat", private);
                    answer(
                        &mut s,
                        "getBlockedMessageSenders",
                        json!({"@type":"messageSenders","total_count":0,"senders":[]}),
                    );
                } else {
                    let reviewed = s
                        .events
                        .iter()
                        .rev()
                        .find_map(|e| match e {
                            Event::ContactManagement(ME::Review {
                                generation: 1,
                                person,
                                ..
                            }) => Some(person.clone()),
                            _ => None,
                        })
                        .expect("reviewed contact identity");
                    s.command(Command::ManageContact(MC::Confirm {
                        generation: 1,
                        reviewed,
                    }));
                    answer(&mut s, "getChat", private);
                    answer(
                        &mut s,
                        "getContacts",
                        json!({"@type":"users","total_count":0,"user_ids":[]}),
                    );
                }
                answer(&mut s, "getUser", user);
                let method = if block {
                    "setMessageSenderBlockList"
                } else {
                    "addContact"
                };
                let request = if dispatched {
                    take(&mut s, method)
                } else {
                    s.requests
                        .iter()
                        .find(|r| r["@type"] == method)
                        .expect("queued exact mutation")
                        .clone()
                };
                assert_eq!(fs::read(disk.path()).unwrap(), sealed);
                identity(&mut s, 456);
                assert!(s.profile_identity_blocked());
                assert!(matches!(s.auth, AuthStage::Unsupported(_)));
                assert!(s.requests.is_empty());
                s.consume(json!({"@type":"ok","@extra":request["@extra"]}));
                assert!(s.requests.is_empty());
                if block {
                    assert!(s.events.iter().any(|e|matches!(e,Event::BlockUser(BE::Result{chat_id:11,generation:1,outcome}) if
                        (dispatched && matches!(outcome,BO::Unverified(_))) || (!dispatched && matches!(outcome,BO::Rejected(_))))));
                } else {
                    assert!(s.events.iter().any(|e|matches!(e,Event::ContactManagement(ME::Result{generation:1,outcome,..}) if
                        (dispatched && matches!(outcome,MO::Unverified(_))) || (!dispatched && matches!(outcome,MO::Rejected(_))))));
                }
                write(&mut s, 1, 3, chat(11), None);
                identity(&mut s, 123);
                authorize(&mut s);
                assert!(s.profile_identity_blocked());
                assert!(s.requests.is_empty());
                assert_eq!(fs::read(disk.path()).unwrap(), sealed);
            }
        }
    }
}
