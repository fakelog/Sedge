//! One worker owns all td_receive calls (the C API prohibits concurrent receivers).
use crate::{
    AuthStage, Backend, Command, Event, LocalProfileSelection, Options, SessionStorage,
    state::State,
    storage::{self, PreparedProfile},
};
use async_channel::{Receiver, Sender, TrySendError};
use libloading::Library;
use serde_json::{Value, json};
use std::{
    ffi::{CStr, c_char, c_double, c_int},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Create = unsafe extern "C" fn() -> c_int;
type SendFn = unsafe extern "C" fn(c_int, *const c_char);
type Receive = unsafe extern "C" fn(c_double) -> *const c_char;
type Execute = unsafe extern "C" fn(*const c_char) -> *const c_char;
struct Api {
    _library: Library,
    create: Create,
    send: SendFn,
    receive: Receive,
    execute: Execute,
}
static API: OnceLock<Api> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn supported_version(version: &str) -> bool {
    let mut fields = version.split('.');
    let major = fields.next().and_then(|s| s.parse::<u32>().ok());
    let minor = fields.next().and_then(|s| s.parse::<u32>().ok());
    let patch = fields.next().and_then(|s| s.parse::<u32>().ok());
    matches!((major,minor,patch),(Some(1),Some(m),Some(p)) if (m,p)>=(8,66))
}
impl Api {
    fn load() -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        let names = ["libtdjson.dylib", "libtdjson.1.dylib"];
        #[cfg(not(target_os = "macos"))]
        let names = ["libtdjson.so", "libtdjson.so.1.8", "libtdjson.so.1"];
        for name in names {
            // SAFETY: the system-installed TDLib is a trusted native dependency.
            // Function signatures match td/telegram/td_json_client.h. Keep the
            // library alive for the process lifetime, including TDLib's own workers.
            unsafe {
                let Ok(lib) = Library::new(name) else {
                    continue;
                };
                let (Ok(create), Ok(send), Ok(receive), Ok(execute)) = (
                    lib.get::<Create>(b"td_create_client_id\0"),
                    lib.get::<SendFn>(b"td_send\0"),
                    lib.get::<Receive>(b"td_receive\0"),
                    lib.get::<Execute>(b"td_execute\0"),
                ) else {
                    continue;
                };
                // getOption("version") is specifically documented as synchronous;
                // fail before creating a session if its JSON schema predates our baseline.
                let result = execute(c"{\"@type\":\"getOption\",\"name\":\"version\"}".as_ptr());
                let version = if result.is_null() {
                    None
                } else {
                    serde_json::from_slice::<Value>(CStr::from_ptr(result).to_bytes())
                        .ok()
                        .filter(|v| v["@type"] == "optionValueString")
                        .and_then(|v| v["value"].as_str().map(str::to_owned))
                };
                if !version.as_deref().is_some_and(supported_version) {
                    return Err(
                        "TDLib 1.8.66 or a compatible newer 1.x JSON library is required.".into(),
                    );
                }
                return Ok(Self {
                    create: *create,
                    send: *send,
                    receive: *receive,
                    execute: *execute,
                    _library: lib,
                });
            }
        }
        Err("A compatible system TDLib (libtdjson) is required; install TDLib with its JSON interface.".into())
    }
    fn send(&self, client: c_int, v: &Value) {
        let mut payload = Zeroizing::new(serde_json::to_vec(v).expect("TDLib JSON serialization"));
        payload.push(0);
        // SAFETY: client ID comes from TDLib; TDLib consumes this C string during the call.
        unsafe {
            (self.send)(client, payload.as_ptr().cast());
        }
    }
    fn next(&self, timeout: f64) -> Result<Option<Value>, String> {
        // SAFETY: only this worker calls td_receive or td_execute. Parse into
        // owned data while TDLib's pointer is valid (until the next call).
        unsafe {
            let p = (self.receive)(timeout);
            if p.is_null() {
                return Ok(None);
            }
            serde_json::from_slice(CStr::from_ptr(p).to_bytes())
                .map(Some)
                .map_err(|_| "TDLib returned malformed JSON.".into())
        }
    }
}

pub(super) fn start(
    options: Options,
    selection: Option<LocalProfileSelection>,
) -> Result<Backend, String> {
    if options.api_id <= 0
        || options.api_hash.len() != 32
        || !options.api_hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(
            "A valid Telegram API ID and 32-character hexadecimal API hash are required.".into(),
        );
    }
    if options.data_dir.to_str().is_none() {
        return Err("Session path must be valid UTF-8 for TDLib.".into());
    }
    if ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("A Telegram session is already running in this process.".into());
    }
    let result = (|| {
        if API.get().is_none() {
            let api = Api::load()?;
            let _ = API.set(api);
        }
        let prepared = match selection {
            Some(ref choice) => storage::prepare_selected(&options.data_dir, options.dc, choice)?,
            None => storage::prepare_for_dc(&options.data_dir, options.dc)?,
        };
        let (commands, rx) = async_channel::bounded(32);
        let (tx, events) = async_channel::bounded(96);
        let (completion, stopped) = async_channel::bounded(1);
        thread::Builder::new()
            .name("tdlib-receiver".into())
            .spawn(move || {
                finish_worker(&ACTIVE, completion, move || {
                    run(
                        API.get().expect("library initialized"),
                        options,
                        prepared,
                        rx,
                        tx,
                    )
                });
            })
            .map_err(|_| "Could not start TDLib worker.")?;
        Ok(Backend {
            commands,
            events,
            stopped,
        })
    })();
    if result.is_err() {
        ACTIVE.store(false, Ordering::Release)
    }
    result
}

// A panic or unverified exit must not enable a new native receiver. The
// closure owns the profile lock and returns only on an actual native Closed.
fn finish_worker(active: &AtomicBool, completion: Sender<()>, work: impl FnOnce()) {
    work();
    active.store(false, Ordering::Release);
    let _ = completion.try_send(());
}
fn native_client_matches(value: &Value, client: c_int) -> bool {
    value["@client_id"].as_i64() == Some(client as i64)
}
fn native_closed(value: &Value, client: c_int) -> bool {
    native_client_matches(value, client)
        && value["@type"] == "updateAuthorizationState"
        && value.get("@extra").is_none()
        && value["authorization_state"]["@type"] == "authorizationStateClosed"
}

// On graceful close, dispatch only cancellations for previously issued
// ephemeral leases. Never flush pending message sends or typing starts.
fn close_transport(api: &Api, client: c_int, state: &mut State) {
    state.interrupt_sign_out();
    state.stop_typing();
    let cancels: Vec<_> = state
        .requests
        .iter()
        .filter(|r| r["@type"] == "sendChatAction" && r.get("action").is_some_and(Value::is_null))
        .cloned()
        .collect();
    for request in cancels {
        if !state.profile_identity_blocked()
            && state.allow_native_typing_dispatch(&request, Instant::now())
        {
            api.send(client, &request);
        }
    }
    state.discard_queued_typing();
    api.send(client, &json!({"@type":"close"}));
}

fn run(
    api: &Api,
    options: Options,
    prepared: PreparedProfile,
    commands: Receiver<Command>,
    events: Sender<Event>,
) {
    // Keep the inter-process lock for the full worker lifetime, including close.
    let PreparedProfile {
        key,
        lock: _profile_lock,
        root_guard: _root_guard,
        root_identity,
    } = prepared;
    // SAFETY: this worker is the sole TDLib receiver/executor; never log session data.
    let client = unsafe {
        (api.execute)(
            c"{\"@type\":\"setLogStream\",\"log_stream\":{\"@type\":\"logStreamEmpty\"}}".as_ptr(),
        );
        (api.create)()
    };
    let mut state = State::new(options, key);
    state.bind_draft_profile(root_identity);
    api.send(client, &json!({"@type":"getOption","name":"version"}));
    state
        .events
        .push_back(Event::SessionStorage(SessionStorage::EncryptedLocalKey));
    state.events.push_back(Event::Auth(AuthStage::Connecting));
    let mut closing = false;
    let mut full_since = None;
    loop {
        if !closing && (commands.is_closed() || events.is_closed()) {
            closing = true;
            close_transport(&api, client, &mut state);
        }
        if !closing && full_since.is_none() && state.accepting_commands() {
            for _ in 0..16 {
                let Ok(cmd) = commands.try_recv() else { break };
                if matches!(cmd, Command::Shutdown) {
                    closing = true;
                    close_transport(&api, client, &mut state);
                    break;
                }
                if let Command::CloseForProfileSwitch { generation } = cmd {
                    if state.approve_profile_switch(generation) {
                        closing = true;
                        close_transport(api, client, &mut state);
                        break;
                    }
                    continue;
                }
                state.command(cmd);
            }
        }
        if !closing {
            state.tick_typing(Instant::now());
            while let Some(mut request) = state.next_native_request() {
                api.send(client, &request);
                redact_auth_request(&mut request);
            }
        } else {
            // Closing cannot accidentally drain queued message sends. The
            // dedicated close_transport path handles only scoped typing cancels.
            for mut request in state.requests.drain(..) {
                redact_auth_request(&mut request);
            }
        }
        if !closing {
            let now = Instant::now();
            state.tick_settings(now);
            state.tick_typing(now);
        }
        // Emit chat bursts (e.g. initial load) as a single sorted snapshot.
        if state.chats_dirty {
            state.publish_chats()
        }
        while let Some(event) = state.events.pop_front() {
            match events.try_send(event) {
                Ok(()) => full_since = None,
                Err(TrySendError::Closed(_)) => {
                    state.events.clear();
                    break;
                }
                Err(TrySendError::Full(event)) => {
                    state.events.push_front(event);
                    break;
                }
            }
        }
        if !state.events.is_empty() && !closing {
            // Don't continue unbounded production for a stalled UI. Eventually
            // close the session rather than dropping an authorization or send event.
            if full_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) {
                closing = true;
                close_transport(&api, client, &mut state);
            } else {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        }
        if closing {
            state.events.clear()
        }
        for n in 0..64 {
            match api.next(if n == 0 { 0.04 } else { 0.0 }) {
                Ok(Some(v)) if native_client_matches(&v, client) => {
                    if native_closed(&v, client) {
                        state.finished_close();
                        // Deliver the exact sign-out result before terminal Closed
                        // if the consumer remains available, without hanging exit.
                        let deadline = Instant::now() + Duration::from_secs(2);
                        while let Some(event) = state.events.pop_front() {
                            match events.try_send(event) {
                                Ok(()) => {}
                                Err(TrySendError::Closed(_)) => break,
                                Err(TrySendError::Full(event)) if Instant::now() < deadline => {
                                    state.events.push_front(event);
                                    thread::sleep(Duration::from_millis(5));
                                }
                                Err(TrySendError::Full(_)) => break,
                            }
                        }
                        return;
                    }
                    if !closing && v["authorization_state"]["@type"] != "authorizationStateClosed" {
                        state.consume(v)
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(reason) => {
                    let _ = events.try_send(Event::Error(reason));
                    if !closing {
                        closing = true;
                        close_transport(&api, client, &mut state);
                    }
                    break;
                }
            }
        }
    }
}

fn kind_of_callback_request(v: &Value) -> bool {
    v["@type"] == "getCallbackQueryAnswer" && v["payload"]["@type"] == "callbackQueryPayloadData"
}
pub(super) fn redact_auth_request(request: &mut Value) {
    use zeroize::Zeroize;
    // Best-effort scrubbing of our owned temporary strings; TDLib manages its own
    // allocations and UI input buffers. This is not locked-memory storage.
    if kind_of_callback_request(request) {
        if let Some(Value::String(data)) =
            request.get_mut("payload").and_then(|p| p.get_mut("data"))
        {
            data.zeroize();
        }
    }
    if let Some(object) = request.as_object_mut() {
        for field in [
            "api_hash",
            "database_encryption_key",
            "password",
            "phone_number",
            "email_address",
            "code",
        ] {
            if let Some(mut value) = object.remove(field) {
                fn scrub(v: &mut Value) {
                    match v {
                        Value::String(text) => text.zeroize(),
                        Value::Array(values) => values.iter_mut().for_each(scrub),
                        Value::Object(fields) => fields.values_mut().for_each(scrub),
                        _ => {}
                    }
                }
                scrub(&mut value);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::storage::private_dir;
    #[test]
    #[ignore = "requires real system libtdjson; synchronous schema roundtrip only, no client or network"]
    fn real_tdjson_accepts_formatted_unicode_ranges() {
        use crate::{
            TextKind, TextSpan,
            formatting::{json_entities, parse},
        };
        let api = Box::leak(Box::new(Api::load().unwrap()));
        let text = "🦀 é bold";
        let spans = vec![
            TextSpan {
                range: 5..7,
                kind: TextKind::Bold,
            },
            TextSpan {
                range: 8..12,
                kind: TextKind::Italic,
            },
        ];
        let entities = json_entities(text, &spans).unwrap();
        let execute = |v: Value| {
            let data = std::ffi::CString::new(v.to_string()).unwrap();
            // SAFETY: synchronous td_execute is documented for these pure methods;
            // the input is an owned C string and the result is copied immediately.
            let result = unsafe { (api.execute)(data.as_ptr()) };
            assert!(!result.is_null());
            serde_json::from_slice::<Value>(unsafe { CStr::from_ptr(result) }.to_bytes()).unwrap()
        };
        execute(json!({"@type":"setLogStream","log_stream":{"@type":"logStreamEmpty"}}));
        // Markdown is a test oracle only, never a production composition path.
        let markdown = execute(
            json!({"@type":"getMarkdownText","text":{"@type":"formattedText","text":text,"entities":entities}}),
        );
        assert_eq!(markdown["@type"], "formattedText");
        let restored = execute(json!({"@type":"parseMarkdown","text":markdown}));
        assert_eq!(restored["@type"], "formattedText");
        assert_eq!(restored["text"], text);
        assert_eq!(parse(&restored).spans(), spans);
    }

    #[test]
    #[ignore = "requires real system libtdjson; synchronous local serialization only, no client or network"]
    fn real_tdjson_native_nullable_custom_pointer_omission() {
        // td_api.tl: getPhoneNumberInfoSync is explicitly synchronous.
        // An empty synthetic prefix has no country; a country calling code
        // is not a real phone number or a request to Telegram.
        let api = Box::leak(Box::new(Api::load().unwrap()));
        let execute = |v: Value| {
            let data = std::ffi::CString::new(v.to_string()).unwrap();
            let result = unsafe { (api.execute)(data.as_ptr()) };
            assert!(!result.is_null());
            serde_json::from_slice::<Value>(unsafe { CStr::from_ptr(result) }.to_bytes()).unwrap()
        };
        execute(json!({"@type":"setLogStream","log_stream":{"@type":"logStreamEmpty"}}));
        let version = execute(json!({"@type":"getOption","name":"version"}));
        let missing = execute(
            json!({"@type":"getPhoneNumberInfoSync","language_code":"en","phone_number_prefix":""}),
        );
        assert_eq!(missing["@type"], "phoneNumberInfo");
        if version["value"] == "1.8.66" {
            assert!(
                missing.get("country").is_none(),
                "the signed baseline converter must physically omit its null custom country pointer"
            );
        } else {
            // If a future compatible converter emits explicit null, both
            // forms remain semantically null. Required primitives are still
            // checked, and this does not assert its exact wire shape.
            assert!(missing.get("country").is_none_or(Value::is_null));
        }
        assert_eq!(missing["country_calling_code"], "");
        assert_eq!(missing["formatted_phone_number"], "");
        assert_eq!(missing["is_anonymous"], false);
        let known = execute(
            json!({"@type":"getPhoneNumberInfoSync","language_code":"en","phone_number_prefix":"44"}),
        );
        assert_eq!(known["@type"], "phoneNumberInfo");
        assert_eq!(known["country"]["@type"], "countryInfo");
        assert_eq!(known["country"]["country_code"], "GB");
        assert_eq!(known["country_calling_code"], "44");
        assert!(known["formatted_phone_number"].is_string());
        assert!(known["is_anonymous"].is_boolean());
    }

    #[test]
    fn version_gate_rejects_unknown_or_incompatible_protocols() {
        for s in ["", "1.8", "1.8.65", "2.0.0", "garbage"] {
            assert!(!supported_version(s))
        }
        for s in ["1.8.66", "1.8.73"] {
            assert!(supported_version(s))
        }
    }
    #[cfg(unix)]
    #[test]
    fn session_storage_is_private_and_never_follows_a_leaf_symlink() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!(
            "sedge-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_dir(&root).unwrap();
        assert_eq!(std::fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
        let target = root.join("other");
        private_dir(&target).unwrap();
        symlink(&target, root.join("alias")).unwrap();
        assert!(private_dir(&root.join("alias")).is_err());
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&target).is_err());
        assert_eq!(std::fs::metadata(&target).unwrap().mode() & 0o777, 0o755);
        assert!(private_dir(std::path::Path::new("relative")).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[cfg(unix)]
    struct SwitchFixture(std::path::PathBuf);
    #[cfg(unix)]
    impl Drop for SwitchFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    #[cfg(unix)]
    fn switch_fixture() -> SwitchFixture {
        use std::os::unix::fs::DirBuilderExt;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let parent = std::env::temp_dir().join(format!(
            "sedge-closed-lock-{}",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&parent)
            .unwrap();
        SwitchFixture(parent)
    }
    #[cfg(unix)]
    #[test]
    fn completion_signal_follows_actual_profile_lock_release() {
        use crate::DcMode;
        let fixture = switch_fixture();
        let dir = fixture.0.join("sedge");
        let choice = storage::select(&dir, DcMode::Production, true).unwrap();
        let prepared = storage::prepare_selected(&dir, DcMode::Production, &choice).unwrap();
        let existing = storage::select(&dir, DcMode::Production, false).unwrap();
        let active = AtomicBool::new(true);
        let (tx, rx) = async_channel::bounded(1);
        finish_worker(&active, tx, || {
            let _held = prepared;
            assert!(storage::prepare_selected(&dir, DcMode::Production, &existing).is_err());
            assert!(active.load(Ordering::Acquire));
            assert!(rx.try_recv().is_err());
        });
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(!active.load(Ordering::Acquire));
        drop(storage::prepare_selected(&dir, DcMode::Production, &existing).unwrap());
    }
    #[test]
    fn completion_requires_actual_close_and_release_not_early_failure() {
        let value = json!({"@type":"updateAuthorizationState","@client_id":7,
            "authorization_state":{"@type":"authorizationStateClosed"}});
        assert!(native_closed(&value, 7));
        assert!(!native_closed(&value, 8));
        // A correlation tag reused in another worker is not its response:
        // the actual native client ID is checked before any State mutation.
        let late = json!({"@type":"callbackQueryAnswer","@client_id":7,"@extra":"5","text":"Old fixture answer","show_alert":true,"url":"https://example.invalid/never"});
        assert!(native_client_matches(&late, 7));
        assert!(!native_client_matches(&late, 8));
        let mut correlated = value.clone();
        correlated["@extra"] = json!("request");
        assert!(!native_closed(&correlated, 7));
        let mut wrong = value;
        wrong["@type"] = json!("unrelated");
        assert!(!native_closed(&wrong, 7));
        let active = AtomicBool::new(true);
        let (tx, rx) = async_channel::bounded(1);
        let finished = AtomicBool::new(false);
        finish_worker(&active, tx, || {
            struct DropProof<'a>(&'a AtomicBool);
            impl Drop for DropProof<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _proof = DropProof(&finished);
            assert!(active.load(Ordering::Acquire));
            assert!(rx.try_recv().is_err());
        });
        assert!(finished.load(Ordering::Acquire));
        assert!(!active.load(Ordering::Acquire));
        assert_eq!(rx.try_recv(), Ok(()));
        let active = AtomicBool::new(true);
        let (tx, rx) = async_channel::bounded(1);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| finish_worker(
                &active,
                tx,
                || panic!("fixture unverified exit")
            )))
            .is_err()
        );
        assert!(active.load(Ordering::Acquire));
        assert!(rx.is_closed());
        assert!(rx.try_recv().is_err());
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "requires real system libtdjson; sequential preauth only, synthetic empty slots, no parameters, credentials, account, connection or database"]
    fn real_tdjson_two_sequential_pre_auth_workers_confirm_closed() {
        use crate::DcMode;
        // Synthetic local profile locks are held by distinct receiver threads.
        // TDLib never gets their paths or parameters, so no native DB or login.
        let fixture = switch_fixture();
        let api: &'static Api = Box::leak(Box::new(Api::load().unwrap()));
        unsafe {
            (api.execute)(
                c"{\"@type\":\"setLogStream\",\"log_stream\":{\"@type\":\"logStreamEmpty\"}}"
                    .as_ptr(),
            );
        }
        let mut previous = None;
        for slot in 0..2 {
            assert!(
                ACTIVE
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            );
            let dir = fixture.0.join(DcMode::Production.profile_basename(slot));
            let choice = storage::select(&dir, DcMode::Production, true).unwrap();
            let prepared = storage::prepare_selected(&dir, DcMode::Production, &choice).unwrap();
            let existing = storage::select(&dir, DcMode::Production, false).unwrap();
            let (tx, rx) = async_channel::bounded(1);
            let native_id = std::sync::atomic::AtomicI32::new(0);
            thread::scope(|scope| {
                let (dir, existing, native_id) = (&dir, &existing, &native_id);
                let worker = scope.spawn(move || {
                    finish_worker(&ACTIVE, tx, move || {
                        let _profile_lock = prepared;
                        let id = unsafe { (api.create)() };
                        assert_ne!(Some(id), previous);
                        native_id.store(id, Ordering::Release);
                        api.send(
                            id,
                            &json!({"@type":"getOption","name":"version","@extra":"preauth"}),
                        );
                        let deadline = Instant::now() + Duration::from_secs(8);
                        let (mut params, mut version, mut closing, mut closed) =
                            (false, false, false, false);
                        while Instant::now() < deadline && !closed {
                            if let Some(v) = api.next(0.1).unwrap() {
                                if v["@client_id"].as_i64() != Some(id as i64) {
                                    continue;
                                }
                                if v["@extra"] == "preauth" && v["@type"] == "optionValueString" {
                                    assert_eq!(v["value"], "1.8.66");
                                    version = true;
                                }
                                if v["@type"] == "updateAuthorizationState"
                                    && v["authorization_state"]["@type"]
                                        == "authorizationStateWaitTdlibParameters"
                                {
                                    params = true;
                                }
                                if params && version && !closing {
                                    closing = true;
                                    api.send(id, &json!({"@type":"close"}));
                                }
                                closed = native_closed(&v, id);
                            }
                        }
                        assert!(params && version && closing && closed);
                        assert!(ACTIVE.load(Ordering::Acquire));
                        assert!(
                            storage::prepare_selected(dir, DcMode::Production, existing).is_err(),
                            "profile stays locked even at native Closed until worker returns"
                        );
                    });
                });
                rx.recv_blocking().expect("verified completion, not EOF");
                assert!(!ACTIVE.load(Ordering::Acquire));
                drop(storage::prepare_selected(dir, DcMode::Production, existing).unwrap());
                worker.join().expect("native worker returned");
            });
            let id = native_id.load(Ordering::Acquire);
            assert!(id > 0);
            previous = Some(id);
            for child in ["database", "files"] {
                assert!(std::fs::read_dir(dir.join(child)).unwrap().next().is_none());
            }
        }
        assert!(!ACTIVE.load(Ordering::Acquire));
        assert_ne!(
            std::fs::read(fixture.0.join("sedge/database.key")).unwrap(),
            std::fs::read(fixture.0.join("sedge-profile-1/database.key")).unwrap(),
        );
        println!(
            "TDLib 1.8.66: two distinct preauth receivers, native Closed -> actual flock release -> ACTIVE release"
        );
    }
    #[test]
    #[ignore = "requires real system libtdjson; no API credentials, Telegram account, connection or database"]
    fn real_tdjson_version_and_pre_authorization_shutdown() {
        // No setTdlibParameters, authentication, API credentials, network requests or sessions.
        // Leak the handle exactly as the production OnceLock does until process exit.
        let api = Box::leak(Box::new(Api::load().unwrap()));
        // SAFETY: all calls to td_receive and td_execute are confined to this test.
        let id = unsafe {
            (api.execute)(
                c"{\"@type\":\"setLogStream\",\"log_stream\":{\"@type\":\"logStreamEmpty\"}}"
                    .as_ptr(),
            );
            (api.create)()
        };
        api.send(
            id,
            &json!({"@type":"getOption","name":"version","@extra":"probe"}),
        );
        let until = Instant::now() + Duration::from_secs(8);
        let (mut version, mut params, mut closing, mut closed) = (None, false, false, false);
        while Instant::now() < until && !closed {
            if let Some(v) = api.next(0.1).unwrap() {
                if v["@client_id"] != id {
                    continue;
                }
                if v["@extra"] == "probe" && v["@type"] == "optionValueString" {
                    version = v["value"].as_str().map(str::to_owned)
                }
                if v["authorization_state"]["@type"] == "authorizationStateWaitTdlibParameters" {
                    params = true
                }
                if v["authorization_state"]["@type"] == "authorizationStateClosed" {
                    closed = true
                }
                if version.is_some() && params && !closing {
                    closing = true;
                    api.send(id, &json!({"@type":"close"}))
                }
            }
        }
        assert!(
            params && closing && closed,
            "TDLib pre-authorization lifecycle did not complete"
        );
        let ver = version.unwrap();
        assert!(ver.starts_with("1."));
        println!("TDLib {ver}: version -> wait parameters -> closed");
    }
}
