//! Read-only, explicitly opened Telegram membership overview. Internal native
//! identities never enter the UI projection or a persistent export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberKind {
    BasicGroup,
    Supergroup,
    Channel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberRole {
    Owner,
    Administrator,
    Member,
    Restricted,
}
#[derive(Clone, PartialEq, Eq)]
pub struct MemberRow {
    pub name: String,
    pub role: MemberRole,
    pub bot: bool,
    pub is_self: bool,
}
pub enum MemberCommand {
    Browse { chat_id: i64, generation: u64 },
    More { chat_id: i64, generation: u64 },
    Dismiss { chat_id: i64, generation: u64 },
}
#[derive(Clone)]
pub enum MemberEvent {
    Page {
        chat_id: i64,
        generation: u64,
        kind: MemberKind,
        count: Option<u32>,
        rows: Vec<MemberRow>,
        loaded: usize,
        unavailable: usize,
        limited: bool,
        more: bool,
        capped: bool,
    },
    Unavailable {
        chat_id: i64,
        generation: u64,
        reason: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MemberTarget {
    pub kind: MemberKind,
    pub group: i64,
}
