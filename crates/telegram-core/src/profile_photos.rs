//! Explicit, bounded static profile-photo history of the current ordinary peer.
pub use crate::group_creation::Permit;
use crate::media::LocalMedia;
pub const PAGE_SIZE: u32 = 10;
pub const MAX_ROWS: u32 = 50;
pub const MAX_BYTES: u64 = 12 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub ordinal: u32,
    pub width: u32,
    pub height: u32,
    pub added_date: i32,
}
#[derive(Clone)]
pub struct ReadyPhoto {
    pub row: Row,
    pub file_id: i32,
    pub proof: LocalMedia,
}
pub enum Command {
    Browse {
        chat: i64,
        generation: u64,
        permit: Permit,
    },
    More {
        generation: u64,
    },
    View {
        generation: u64,
        ordinal: u32,
    },
    Back {
        generation: u64,
    },
    Dismiss {
        generation: u64,
    },
}
#[derive(Clone)]
pub enum Event {
    Page {
        generation: u64,
        rows: Vec<Row>,
        total: u32,
        more: bool,
        capped: bool,
        unavailable: u32,
    },
    Photo {
        generation: u64,
        ordinal: u32,
        result: Result<ReadyPhoto, String>,
    },
    Closed {
        generation: u64,
        reason: String,
    },
}
