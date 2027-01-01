//! Explicit per-message native private-chat read date. This does not report
//! a read receipt, change privacy settings or infer a timestamp from a watermark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Lookup {
        chat_id: i64,
        message_id: i64,
        generation: u64,
    },
    Dismiss {
        chat_id: i64,
        message_id: i64,
        generation: u64,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Result {
    Read(i64),
    Unread,
    TooOld,
    PeerPrivacy,
    OwnPrivacy,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub chat_id: i64,
    pub message_id: i64,
    pub generation: u64,
    pub result: Result,
}
