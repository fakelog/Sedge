use super::*;
use crate::{
    settings::{SettingsCommand as C, SettingsEvent as E},
    storage_statistics::{Category, StorageCommand as S, StorageEvent as U, Usage},
};
use std::time::{Duration, Instant};
fn cmd(s: &mut State, g: u64, action: S) {
    s.command(Command::Settings(C::Storage {
        generation: g,
        action,
    }));
}
fn browse(s: &mut State, g: u64) {
    s.command(Command::Settings(C::Browse { generation: g }));
}
fn count(s: &State, typ: &str) -> usize {
    s.requests.iter().filter(|r| r["@type"] == typ).count()
}
fn fast() -> Value {
    json!({"@type":"storageStatisticsFast","files_size":500,"file_count":3,"database_size":900,"language_pack_database_size":100,"log_size":20})
}
fn full() -> Value {
    json!({"@type":"storageStatistics","size":400,"count":2,"by_chat":[{"@type":"storageStatisticsByChat","chat_id":42,"size":300,"count":1,"by_file_type":[{"@type":"storageStatisticsByFileType","file_type":{"@type":"fileTypePhoto"},"size":300,"count":1}]},{"@type":"storageStatisticsByChat","chat_id":0,"size":100,"count":1,"by_file_type":[{"@type":"storageStatisticsByFileType","file_type":{"@type":"fileTypeVoiceNote"},"size":100,"count":1}]}]})
}
fn storage_events(s: &State) -> Vec<(u64, &U)> {
    s.events
        .iter()
        .filter_map(|e| {
            if let Event::Settings(E::Storage { generation, event }) = e {
                Some((*generation, event))
            } else {
                None
            }
        })
        .collect()
}
#[test]
fn only_explicit_storage_refresh_emits_two_exact_read_requests_and_native_values() {
    let mut s = ready();
    s.consume(json!({"@type":"updateNewChat","chat":{"@type":"chat","id":42,"title":"Cached chat","type":{"@type":"chatTypeBasicGroup","basic_group_id":7}}}));
    browse(&mut s, 1);
    assert_eq!(count(&s, "getStorageStatisticsFast"), 0);
    assert_eq!(count(&s, "getStorageStatistics"), 0);
    cmd(&mut s, 1, S::Refresh { request: 1 });
    let f = dispatch(&mut s, "getStorageStatisticsFast");
    let d = dispatch(&mut s, "getStorageStatistics");
    assert_eq!(f.as_object().unwrap().len(), 2);
    assert_eq!(d.as_object().unwrap().len(), 3);
    assert_eq!(d["chat_limit"], 10);
    assert_eq!(count(&s, "getChat"), 0);
    assert_eq!(count(&s, "deleteFile"), 0);
    assert_eq!(count(&s, "optimizeStorage"), 0);
    wire_reply(&mut s, &d, full());
    wire_reply(&mut s, &f, fast());
    let e = storage_events(&s);
    assert_eq!(e.len(), 2);
    assert!(
        matches!(e[0],(1,U::Detailed{request:1,result:Ok(d)}) if d.total==Usage{bytes:400,files:2}&&d.chats[0].title.as_deref()==Some("Cached chat")&&d.chats[1].chat_id==0&&d.categories[0].category==Category::Photos)
    );
    assert!(
        matches!(e[1],(1,U::Fast{request:1,result:Ok(f)}) if f.files==Usage{bytes:500,files:3}&&f.database_bytes==900)
    );
    // Different native snapshots may legitimately differ; neither is derived
    // from the other or the host filesystem.
    cmd(&mut s, 1, S::Refresh { request: 1 });
    assert_eq!(count(&s, "getStorageStatistics"), 0);
}
#[test]
fn exact_refresh_cancellation_and_settings_scope_discard_delayed_replies() {
    let mut s = ready();
    browse(&mut s, 4);
    cmd(&mut s, 4, S::Refresh { request: 1 });
    let f = dispatch(&mut s, "getStorageStatisticsFast");
    cmd(&mut s, 4, S::Cancel { request: 1 });
    assert_eq!(count(&s, "getStorageStatistics"), 0);
    wire_reply(&mut s, &f, fast());
    assert!(storage_events(&s).is_empty());
    cmd(&mut s, 4, S::Refresh { request: 2 });
    let old = dispatch(&mut s, "getStorageStatistics");
    cmd(&mut s, 4, S::Refresh { request: 3 });
    assert_eq!(count(&s, "getStorageStatisticsFast"), 1);
    assert_eq!(count(&s, "getStorageStatistics"), 1);
    cmd(&mut s, 4, S::Cancel { request: 2 });
    assert_eq!(count(&s, "getStorageStatistics"), 1);
    wire_reply(&mut s, &old, full());
    assert!(storage_events(&s).is_empty());
    reply(&mut s, "getStorageStatisticsFast", fast());
    assert!(matches!(
        storage_events(&s).as_slice(),
        [(4, U::Fast { request: 3, .. })]
    ));
    let d = dispatch(&mut s, "getStorageStatistics");
    s.command(Command::Settings(C::Dismiss { generation: 4 }));
    wire_reply(&mut s, &d, full());
    assert_eq!(storage_events(&s).len(), 1);
    cmd(&mut s, 4, S::Refresh { request: 4 });
    assert_eq!(count(&s, "getStorageStatisticsFast"), 0);
    browse(&mut s, 5);
    cmd(&mut s, 5, S::Refresh { request: 1 });
    authorize(&mut s, "authorizationStateWaitPhoneNumber");
    assert_eq!(count(&s, "getStorageStatisticsFast"), 0);
    assert_eq!(count(&s, "getStorageStatistics"), 0);
}
#[test]
fn storage_timeout_and_malformed_reply_settle_only_matching_probe() {
    let mut s = ready();
    browse(&mut s, 1);
    cmd(&mut s, 1, S::Refresh { request: 1 });
    reply(&mut s, "getStorageStatisticsFast", fast());
    let late = dispatch(&mut s, "getStorageStatistics");
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    assert!(matches!(
        storage_events(&s).as_slice(),
        [
            (
                1,
                U::Fast {
                    request: 1,
                    result: Ok(_)
                }
            ),
            (
                1,
                U::Detailed {
                    request: 1,
                    result: Err(_)
                }
            )
        ]
    ));
    wire_reply(&mut s, &late, full());
    assert_eq!(storage_events(&s).len(), 2);
    cmd(&mut s, 1, S::Refresh { request: 2 });
    reply(
        &mut s,
        "getStorageStatisticsFast",
        json!({"@type":"storageStatisticsFast","files_size":-1}),
    );
    reply(&mut s, "getStorageStatistics", full());
    let e = storage_events(&s);
    assert!(matches!(
        e[2],
        (
            1,
            U::Fast {
                request: 2,
                result: Err(_)
            }
        )
    ));
    assert!(matches!(
        e[3],
        (
            1,
            U::Detailed {
                request: 2,
                result: Ok(_)
            }
        )
    ));
    // No automatic retry or storage mutation after failure.
    assert_eq!(count(&s, "getStorageStatisticsFast"), 0);
    assert_eq!(count(&s, "getStorageStatistics"), 0);
    assert_eq!(count(&s, "deleteFile"), 0);
    assert_eq!(count(&s, "optimizeStorage"), 0);
}
