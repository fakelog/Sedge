//! Read-only TDLib 1.8.66 storage statistics. This module never enumerates
//! the host filesystem, opens a media path, deletes a file or optimizes storage.
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const CHAT_LIMIT: usize = 10;
const MAX_FILE_TYPES: usize = 64;
const MAX_INT53: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub bytes: u64,
    pub files: u32,
}
impl Usage {
    fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            bytes: self
                .bytes
                .checked_add(other.bytes)
                .filter(|n| *n <= MAX_INT53)?,
            files: self
                .files
                .checked_add(other.files)
                .filter(|n| *n <= i32::MAX as u32)?,
        })
    }
}

/// TDLib labels this quick snapshot approximate. It is not whole-disk usage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FastStatistics {
    pub files: Usage,
    pub database_bytes: u64,
    pub language_pack_bytes: u64,
    pub log_bytes: u64,
}

/// Present known file types in user-readable families. Unclassified, secure,
/// secret and future file types are aggregated instead of guessing their type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Photos,
    Videos,
    Audio,
    VoiceNotes,
    VideoNotes,
    Documents,
    Animations,
    Stickers,
    Thumbnails,
    ProfilePhotos,
    Wallpapers,
    NotificationSounds,
    Other,
}
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Photos => "Photos",
            Self::Videos => "Videos",
            Self::Audio => "Audio",
            Self::VoiceNotes => "Voice notes",
            Self::VideoNotes => "Video notes",
            Self::Documents => "Documents",
            Self::Animations => "Animations",
            Self::Stickers => "Stickers",
            Self::Thumbnails => "Thumbnails",
            Self::ProfilePhotos => "Profile photos",
            Self::Wallpapers => "Wallpapers",
            Self::NotificationSounds => "Notification sounds",
            Self::Other => "Other / unclassified",
        }
    }
    fn project(name: &str) -> Self {
        match name {
            "fileTypePhoto" | "fileTypePhotoStory" | "fileTypeSelfDestructingPhoto" => Self::Photos,
            "fileTypeVideo"
            | "fileTypeVideoStory"
            | "fileTypeLivePhotoVideo"
            | "fileTypeSelfDestructingLivePhotoVideo"
            | "fileTypeSelfDestructingVideo" => Self::Videos,
            "fileTypeAudio" => Self::Audio,
            "fileTypeVoiceNote" | "fileTypeSelfDestructingVoiceNote" => Self::VoiceNotes,
            "fileTypeVideoNote" | "fileTypeSelfDestructingVideoNote" => Self::VideoNotes,
            "fileTypeDocument" => Self::Documents,
            "fileTypeAnimation" => Self::Animations,
            "fileTypeSticker" => Self::Stickers,
            "fileTypeThumbnail" | "fileTypeSecretThumbnail" => Self::Thumbnails,
            "fileTypeProfilePhoto" => Self::ProfilePhotos,
            "fileTypeWallpaper" => Self::Wallpapers,
            "fileTypeNotificationSound" => Self::NotificationSounds,
            _ => Self::Other,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryUsage {
    pub category: Category,
    pub usage: Usage,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatUsage {
    /// 0 is TDLib's combined remainder/unassigned files, not a real chat.
    pub chat_id: i64,
    /// Existing cached title only. A statistics read does not fetch chat metadata.
    pub title: Option<String>,
    pub usage: Usage,
    pub categories: Vec<CategoryUsage>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breakdown {
    pub total: Usage,
    pub categories: Vec<CategoryUsage>,
    /// At most ten named conversations and one native remainder entry.
    pub chats: Vec<ChatUsage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageCommand {
    Refresh {
        request: u64,
    },
    /// Leave the storage tab; discard this read's pending replies.
    Cancel {
        request: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageEvent {
    Fast {
        request: u64,
        result: Result<FastStatistics, String>,
    },
    Detailed {
        request: u64,
        result: Result<Breakdown, String>,
    },
}

fn bytes(v: &Value) -> Option<u64> {
    // Exact TDLib JSON int53 is a number (not an int64 string or float).
    v.as_u64().filter(|n| *n <= MAX_INT53)
}
fn count(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?)
        .ok()
        .filter(|n| *n <= i32::MAX as u32)
}
fn usage(v: &Value) -> Option<Usage> {
    Some(Usage {
        bytes: bytes(&v["size"])?,
        files: count(&v["count"])?,
    })
}
fn kind(v: &Value) -> Option<&str> {
    v["@type"].as_str()
}

pub(crate) fn fast(v: &Value) -> Option<FastStatistics> {
    if kind(v)? != "storageStatisticsFast" {
        return None;
    }
    Some(FastStatistics {
        files: Usage {
            bytes: bytes(&v["files_size"])?,
            files: count(&v["file_count"])?,
        },
        database_bytes: bytes(&v["database_size"])?,
        language_pack_bytes: bytes(&v["language_pack_database_size"])?,
        log_bytes: bytes(&v["log_size"])?,
    })
}
fn categorized(rows: &Value) -> Option<(Usage, BTreeMap<Category, Usage>)> {
    let rows = rows.as_array()?;
    if rows.len() > MAX_FILE_TYPES {
        return None;
    }
    let mut types = HashSet::new();
    let mut categories = BTreeMap::<Category, Usage>::new();
    let mut total = Usage::default();
    for row in rows {
        if kind(row)? != "storageStatisticsByFileType" {
            return None;
        }
        let name = kind(&row["file_type"])?;
        if !name.starts_with("fileType")
            || name.len() == "fileType".len()
            || name.len() > 64
            || !name.bytes().all(|b| b.is_ascii_alphanumeric())
            || !types.insert(name)
        {
            return None;
        }
        let u = usage(row)?;
        // Exact signed FileStats.cpp omits zero-size type entries and derives
        // each chat's totals by summing the rows it returns.
        if u.bytes == 0 || u.files == 0 {
            return None;
        }
        total = total.add(u)?;
        let v = categories.entry(Category::project(name)).or_default();
        *v = v.add(u)?;
    }
    Some((total, categories))
}
fn ordered(categories: BTreeMap<Category, Usage>) -> Vec<CategoryUsage> {
    let mut rows = categories
        .into_iter()
        .map(|(category, usage)| CategoryUsage { category, usage })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        b.usage
            .bytes
            .cmp(&a.usage.bytes)
            .then(a.category.cmp(&b.category))
    });
    rows
}
fn safe_title(s: String) -> Option<String> {
    let title: String = s
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(96)
        .collect();
    let title = title.trim().to_owned();
    (!title.is_empty()).then_some(title)
}

pub(crate) fn detailed(v: &Value, title: impl Fn(i64) -> Option<String>) -> Option<Breakdown> {
    if kind(v)? != "storageStatistics" {
        return None;
    }
    let total = usage(v)?;
    let rows = v["by_chat"].as_array()?;
    if rows.len() > CHAT_LIMIT + 1 {
        return None;
    }
    let mut seen = HashSet::new();
    let mut chats = Vec::with_capacity(rows.len());
    let mut all = Usage::default();
    let mut all_categories = BTreeMap::<Category, Usage>::new();
    let mut named = 0;
    for row in rows {
        if kind(row)? != "storageStatisticsByChat" {
            return None;
        }
        let id = row["chat_id"].as_i64()?;
        if id.unsigned_abs() > MAX_INT53 || !seen.insert(id) {
            return None;
        }
        if id != 0 {
            named += 1;
            if named > CHAT_LIMIT {
                return None;
            }
        }
        let declared = usage(row)?;
        let (sum, categories) = categorized(&row["by_file_type"])?;
        if declared != sum {
            return None;
        }
        all = all.add(sum)?;
        for (category, u) in &categories {
            let v = all_categories.entry(*category).or_default();
            *v = v.add(*u)?;
        }
        chats.push(ChatUsage {
            chat_id: id,
            title: if id == 0 {
                None
            } else {
                title(id).and_then(safe_title)
            },
            usage: sum,
            categories: ordered(categories),
        });
    }
    if all != total {
        return None;
    }
    chats.sort_by(|a, b| {
        (a.chat_id == 0)
            .cmp(&(b.chat_id == 0))
            .then(b.usage.bytes.cmp(&a.usage.bytes))
            .then(a.chat_id.cmp(&b.chat_id))
    });
    Some(Breakdown {
        total,
        categories: ordered(all_categories),
        chats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn part(typ: &str, size: u64, count: u32) -> Value {
        json!({"@type":"storageStatisticsByFileType","file_type":{"@type":typ},"size":size,"count":count})
    }
    fn row(id: i64, size: u64, count: u32, parts: Vec<Value>) -> Value {
        json!({"@type":"storageStatisticsByChat","chat_id":id,"size":size,"count":count,"by_file_type":parts})
    }
    fn raw() -> Value {
        json!({"@type":"storageStatistics","size":100,"count":5,"by_chat":[row(11,70,3,vec![part("fileTypePhoto",40,2),part("fileTypeFuture",30,1)]),row(0,30,2,vec![part("fileTypeVoiceNote",10,1),part("fileTypePhotoStory",20,1)])]})
    }
    #[test]
    fn exact_fast_fields_approximate_values_do_not_infer_total() {
        let v = json!({"@type":"storageStatisticsFast","files_size":123,"file_count":4,"database_size":555,"language_pack_database_size":0,"log_size":12});
        assert_eq!(
            fast(&v),
            Some(FastStatistics {
                files: Usage {
                    bytes: 123,
                    files: 4
                },
                database_bytes: 555,
                language_pack_bytes: 0,
                log_bytes: 12
            })
        );
        for field in [
            "files_size",
            "file_count",
            "database_size",
            "language_pack_database_size",
            "log_size",
        ] {
            for bad in [
                json!(-1),
                json!("123"),
                json!(1.2),
                Value::Null,
                json!(MAX_INT53 + 1),
            ] {
                let mut v = v.clone();
                v[field] = bad;
                assert!(fast(&v).is_none());
            }
        }
        let mut v = v;
        v["file_count"] = json!(i32::MAX as u64 + 1);
        assert!(fast(&v).is_none());
    }
    #[test]
    fn exact_breakdown_aggregates_remainder_unknown_types_and_cached_names() {
        let d = detailed(&raw(), |id| {
            assert_eq!(id, 11);
            Some("Chat\n\u{202e} name".into())
        })
        .unwrap();
        assert_eq!(
            d.total,
            Usage {
                bytes: 100,
                files: 5
            }
        );
        assert_eq!(d.chats[0].title.as_deref(), Some("Chat name"));
        assert_eq!(d.chats[1].chat_id, 0);
        assert!(d.chats[1].title.is_none());
        assert_eq!(
            d.categories,
            vec![
                CategoryUsage {
                    category: Category::Photos,
                    usage: Usage {
                        bytes: 60,
                        files: 3
                    }
                },
                CategoryUsage {
                    category: Category::Other,
                    usage: Usage {
                        bytes: 30,
                        files: 1
                    }
                },
                CategoryUsage {
                    category: Category::VoiceNotes,
                    usage: Usage {
                        bytes: 10,
                        files: 1
                    }
                }
            ]
        );
        let empty = detailed(
            &json!({"@type":"storageStatistics","size":0,"count":0,"by_chat":[]}),
            |_| unreachable!(),
        )
        .unwrap();
        assert!(empty.chats.is_empty());
        assert!(empty.categories.is_empty());
    }
    #[test]
    fn malformed_inconsistent_duplicate_and_excessive_rows_fail_closed() {
        for (path, bad) in [
            ("size", json!(999)),
            ("count", json!(4)),
            ("size", json!(-1)),
            ("size", json!(MAX_INT53 + 1)),
        ] {
            let mut v = raw();
            v[path] = bad;
            assert!(detailed(&v, |_| None).is_none());
        }
        let mut v = raw();
        v["by_chat"][0]["chat_id"] = json!(MAX_INT53 + 1);
        assert!(detailed(&v, |_| None).is_none());
        let mut v = raw();
        v["by_chat"][0]["by_file_type"][0]["size"] = json!(41);
        assert!(detailed(&v, |_| None).is_none());
        let mut v = raw();
        v["by_chat"][0]["by_file_type"][1]["file_type"] = json!({"@type":"fileTypePhoto"});
        assert!(detailed(&v, |_| None).is_none());
        let mut v = raw();
        v["by_chat"][0]["by_file_type"][0]["file_type"] = json!({"@type":"foreign"});
        assert!(detailed(&v, |_| None).is_none());
        let mut v = raw();
        v["by_chat"][1]["chat_id"] = json!(11);
        assert!(detailed(&v, |_| None).is_none());
        let v = json!({"@type":"storageStatistics","size":0,"count":0,"by_chat":(1..=11).map(|i|row(i,0,0,vec![])).collect::<Vec<_>>()});
        assert!(detailed(&v, |_| None).is_none());
        let v = json!({"@type":"storageStatistics","size":65,"count":65,"by_chat":[row(1,65,65,(0..65).map(|i|part(&format!("fileTypeFuture{i}"),1,1)).collect())]});
        assert!(detailed(&v, |_| None).is_none());
    }
}
