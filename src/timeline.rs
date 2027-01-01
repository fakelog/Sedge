use std::{collections::HashMap, ops::Range};
use telegram_core::Message;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HistoryRequest {
    #[default]
    Initial,
    Older(i64),
}

/// Presentation of one exact retained photo within a native album run.
/// No total count, remote thumbnail or alternative action identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AlbumPosition {
    pub ordinal: usize,
    pub loaded: usize,
}
impl AlbumPosition {
    pub fn first(self) -> bool {
        self.ordinal == 1
    }
    pub fn last(self) -> bool {
        self.ordinal == self.loaded
    }
    pub fn label(self) -> String {
        format!("Photo album · {} loaded photos", self.loaded)
    }
}

/// The native media_album_id, not nearby timestamps, establishes membership.
/// A loaded mixed/restricted/different-sender/noncontiguous member disables
/// the entire observed album, and the list retains one row per message.
fn album_positions(rows: &[Message]) -> Vec<Option<AlbumPosition>> {
    use telegram_core::{
        media::{MAX_ALBUM_PHOTOS, MediaKind},
        received_album::AlbumSender,
    };
    struct Run {
        first: usize,
        last: usize,
        count: usize,
        sender: Option<AlbumSender>,
        date: Option<jiff::civil::Date>,
        valid: bool,
    }
    if !rows.iter().any(|m| m.album.is_some()) {
        return vec![None; rows.len()];
    }
    let mut groups: HashMap<(i64, i64), Run> = HashMap::new();
    let tz = jiff::tz::TimeZone::system();
    for (ix, m) in rows.iter().enumerate() {
        let Some(member) = &m.album else {
            continue;
        };
        let date = jiff::Timestamp::from_second(m.timestamp)
            .ok()
            .map(|ts| ts.to_zoned(tz.clone()).date());
        let eligible = member.can_group_photo()
            && member.sender().is_some()
            && date.is_some()
            && !m.outgoing
            && !m.channel_post
            && !m.is_text
            && m.poll.is_none()
            && m.media
                .as_ref()
                .is_some_and(|a| a.kind == MediaKind::Photo && a.can_save() && !a.spoiler);
        let key = (m.chat_id, member.id());
        if let Some(run) = groups.get_mut(&key) {
            // Actual adjacent loaded rows only; native album IDs must not
            // bridge a row in another album/day/sender. Numeric ID gaps are
            // not a total/count proof (unloaded server rows may exist).
            let previous = &rows[run.last];
            run.valid &= eligible
                && ix == run.last + 1
                && run.sender == member.sender()
                && run.date == date
                && previous.sender == m.sender
                && previous.id < m.id
                && m.timestamp.saturating_sub(previous.timestamp) <= 300;
            run.last = ix;
            run.count += 1;
        } else {
            groups.insert(
                key,
                Run {
                    first: ix,
                    last: ix,
                    count: 1,
                    sender: member.sender(),
                    date,
                    valid: eligible,
                },
            );
        }
    }
    let mut positions = vec![None; rows.len()];
    for run in groups
        .into_values()
        .filter(|r| r.valid && (2..=MAX_ALBUM_PHOTOS).contains(&r.count))
    {
        for offset in 0..run.count {
            positions[run.first + offset] = Some(AlbumPosition {
                ordinal: offset + 1,
                loaded: run.count,
            });
        }
    }
    positions
}

/// Expand only the splice needed by normal rows, plus any album neighbours
/// whose loaded count/surface changed. This preserves native scroll indices,
/// including anchor jumps, receipts, keyboard paging and exact row actions.
fn album_delta(
    old: &[Option<AlbumPosition>],
    new: &[Option<AlbumPosition>],
    base: Range<usize>,
    new_count: usize,
) -> (Range<usize>, usize) {
    let left = (0..base.start)
        .find(|&i| old.get(i) != new.get(i))
        .unwrap_or(base.start);
    let prior_new_end = base.start + new_count;
    let mut old_end = base.end;
    let mut new_end = prior_new_end;
    for offset in 0..old.len().saturating_sub(base.end) {
        if old.get(base.end + offset) != new.get(prior_new_end + offset) {
            old_end = base.end + offset + 1;
            new_end = prior_new_end + offset + 1;
        }
    }
    (left..old_end, new_end - left)
}

#[derive(Default)]
pub(crate) struct Conversation {
    pub chat_id: Option<i64>,
    pub messages: Vec<Message>,
    albums: Vec<Option<AlbumPosition>>,
    pub loading: bool,
    pub history_from: Option<i64>,
    pub last_request: HistoryRequest,
    pub has_more: bool,
    pub history_error: Option<String>,
    drafts: HashMap<i64, String>,
    sending: HashMap<i64, (u64, String)>,
    revisions: HashMap<i64, u64>,
    revision: u64,
    send_errors: HashMap<i64, String>,
}

impl Conversation {
    pub(crate) fn switch_busy(&self) -> bool {
        !self.sending.is_empty()
    }

    pub fn select(&mut self, id: i64) {
        self.chat_id = Some(id);
        self.messages.clear();
        self.albums.clear();
        self.loading = true;
        self.history_from = Some(0);
        self.last_request = HistoryRequest::Initial;
        self.has_more = false;
        self.history_error = None;
    }

    pub fn apply_page(
        &mut self,
        id: i64,
        page: Vec<Message>,
        replace: bool,
        has_more: bool,
    ) -> Option<(Range<usize>, usize)> {
        if self.chat_id != Some(id) {
            return None;
        }
        // Live message/edition/deletion snapshots can arrive while the real
        // history request is outstanding. Only HistorySettled completes it.
        self.has_more = has_more;
        let old = std::mem::take(&mut self.messages);
        // The backend's definitive snapshot already owns its strings. Only a
        // partial page needs retained rows. Replace duplicate IDs with the new
        // payload before ordering; edits may correct a message timestamp.
        let mut by_id: HashMap<_, _> = if replace {
            HashMap::with_capacity(page.len())
        } else {
            old.iter().cloned().map(|m| (m.id, m)).collect()
        };
        for msg in page.into_iter().filter(|m| m.chat_id == id) {
            by_id.insert(msg.id, msg);
        }
        let mut merged: Vec<_> = by_id.into_values().collect();
        merged.sort_unstable_by_key(|m| (m.timestamp, m.id));
        let next = album_positions(&merged);
        let (range, count) = changed_range(&old, &merged);
        let old_albums = if self.albums.len() == old.len() {
            std::mem::take(&mut self.albums)
        } else {
            album_positions(&old)
        };
        let change = album_delta(&old_albums, &next, range, count);
        self.albums = next;
        self.messages = merged;
        Some(change)
    }

    pub fn settle_history(&mut self, chat: i64, from: i64) {
        if self.chat_id == Some(chat) && self.loading && self.history_from == Some(from) {
            self.loading = false;
            self.history_from = None;
            self.history_error = None;
        }
    }
    pub fn upsert(&mut self, message: Message) -> Option<(Range<usize>, usize)> {
        if Some(message.chat_id) != self.chat_id {
            return None;
        }
        let existing = self.messages.iter().position(|m| m.id == message.id);
        if existing.is_some_and(|ix| same_message(&self.messages[ix], &message)) {
            return None;
        }
        let old_albums = if self.albums.len() == self.messages.len() {
            std::mem::take(&mut self.albums)
        } else {
            album_positions(&self.messages)
        };
        if let Some(ix) = existing {
            self.messages.remove(ix);
        }
        let ix = self
            .messages
            .partition_point(|m| (m.timestamp, m.id) < (message.timestamp, message.id));
        self.messages.insert(ix, message);
        let (range, count) = if let Some(previous) = existing {
            let range = ix.min(previous)..ix.max(previous) + 1;
            let count = range.len();
            (range, count)
        } else {
            (ix..ix, 1)
        };
        let next = album_positions(&self.messages);
        let change = album_delta(&old_albums, &next, range, count);
        self.albums = next;
        Some(change)
    }
    pub(crate) fn album_at(&self, index: usize) -> Option<AlbumPosition> {
        self.albums.get(index).copied().flatten()
    }

    pub(crate) fn revision(&self, id: i64) -> u64 {
        self.revisions.get(&id).copied().unwrap_or(0)
    }
    pub(crate) fn bump_revision(&mut self, id: i64) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("draft revision exhausted");
        self.revisions.insert(id, self.revision);
    }
    pub(crate) fn record_edit(&mut self, id: i64, text: String) {
        self.bump_revision(id);
        self.replace_draft(id, text);
    }
    pub fn set_draft(&mut self, id: i64, text: String) {
        if self.draft(id) != text {
            self.record_edit(id, text);
        }
    }
    fn replace_draft(&mut self, id: i64, text: String) {
        if text.is_empty() {
            self.drafts.remove(&id);
        } else {
            self.drafts.insert(id, text);
        }
    }
    /// An advanced delivery acknowledgment owns precisely the saved ordinary
    /// draft revision, not any newer edit or a separate forum/comment scope.
    pub fn clear_reviewed_draft(&mut self, id: i64, revision: u64, text: &str) -> bool {
        if revision == u64::MAX || self.revision(id) != revision || self.draft(id) != text {
            return false;
        }
        self.drafts.remove(&id);
        self.bump_revision(id);
        true
    }
    pub fn draft(&self, id: i64) -> &str {
        self.drafts.get(&id).map(String::as_str).unwrap_or("")
    }
    pub fn is_sending(&self, id: i64) -> bool {
        self.sending.contains_key(&id)
    }
    pub fn send_error(&self, id: i64) -> Option<&str> {
        self.send_errors.get(&id).map(String::as_str)
    }
    pub fn mark_sending(&mut self, id: i64, text: String) {
        self.send_errors.remove(&id);
        self.sending.insert(id, (self.revision(id), text));
    }
    /// A late acknowledgment must not discard another chat's draft or newer edits.
    pub fn sent(&mut self, id: i64) -> bool {
        let Some((revision, payload)) = self.sending.remove(&id) else {
            return false;
        };
        if self.revision(id) == revision && self.draft(id) == payload {
            self.drafts.remove(&id);
            return true;
        }
        false
    }
    pub fn send_failed(&mut self, id: i64, reason: String) {
        self.sending.remove(&id);
        self.send_errors.insert(id, reason);
    }
}
fn same_message(a: &Message, b: &Message) -> bool {
    a == b
}
fn changed_range(old: &[Message], new: &[Message]) -> (Range<usize>, usize) {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(a, b)| same_message(a, b))
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| same_message(a, b))
        .count();
    (prefix..old.len() - suffix, new.len() - prefix - suffix)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn msg(id: i64, chat_id: i64, text: &str) -> Message {
        Message {
            id,
            chat_id,
            timestamp: id,
            outgoing: false,
            sender: String::new(),
            text: text.into(),
            is_text: true,
            formatting: Default::default(),
            reply_to_id: None,
            contact_card: None,
            channel_post: false,
            comment_count: None,
            media: None,
            album: None,
            static_location: None,
            local_media: None,
            reactions: None,
            poll: None,
            bot_keyboard: None,
        }
    }
    #[test]
    fn live_snapshots_do_not_settle_history_requests() {
        let mut model = Conversation::default();
        model.select(7);
        model.apply_page(7, vec![msg(3, 7, "live")], true, false);
        assert!(model.loading);
        model.settle_history(8, 0);
        model.settle_history(7, 3);
        assert!(model.loading);
        model.settle_history(7, 0);
        assert!(!model.loading);
        assert!(model.history_from.is_none());
    }
    #[test]
    fn history_anchor_and_foreign_chat() {
        let mut c = Conversation::default();
        c.select(7);
        c.apply_page(7, vec![msg(3, 7, "c")], true, true);
        assert_eq!(
            c.apply_page(7, vec![msg(2, 7, "b"), msg(1, 7, "a")], false, false),
            Some((0..0, 2))
        );
        assert_eq!(c.upsert(msg(3, 8, "another chat")), None);
        assert_eq!(c.apply_page(9, vec![], true, false), None);
        assert_eq!(c.messages.len(), 3);
    }
    #[test]
    fn definitive_snapshot_updates_edits_and_removes_missing() {
        let mut c = Conversation::default();
        c.select(2);
        c.apply_page(2, vec![msg(1, 2, "a"), msg(2, 2, "b")], true, true);
        let change = c.apply_page(2, vec![msg(2, 2, "edited")], true, false);
        assert_eq!(change, Some((0..2, 1)));
        assert_eq!(c.messages[0].text, "edited");
    }
    #[test]
    fn corrected_timestamps_reorder_one_identity_and_preserve_neighbours() {
        let mut c = Conversation::default();
        c.select(7);
        c.apply_page(7, vec![msg(1, 7, "a"), msg(2, 7, "b")], true, true);
        let mut corrected = msg(2, 7, "edited");
        corrected.timestamp = 0;
        assert_eq!(c.upsert(corrected.clone()), Some((0..2, 2)));
        assert_eq!(c.upsert(corrected), None);
        assert_eq!(
            c.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![2, 1]
        );
        let mut page = msg(2, 7, "latest");
        page.timestamp = 5;
        c.apply_page(7, vec![page], false, true);
        assert_eq!(c.messages.len(), 2);
        assert_eq!(c.messages[1].text, "latest");
    }
    #[test]
    fn send_ack_is_chat_and_content_scoped() {
        let mut c = Conversation::default();
        c.set_draft(1, "first".into());
        c.mark_sending(1, "first".into());
        c.set_draft(1, "new text".into());
        c.set_draft(2, "second".into());
        assert!(!c.sent(1));
        assert_eq!(c.draft(1), "new text");
        assert_eq!(c.draft(2), "second");
        c.mark_sending(2, "second".into());
        c.send_failed(2, "Not sent".into());
        assert!(!c.is_sending(2));
        assert_eq!(c.draft(2), "second");
        c.mark_sending(2, "second".into());
        assert!(c.sent(2));
        assert_eq!(c.draft(2), "");
    }

    fn photo(n: i64, album: i64, sender: i64) -> Message {
        use serde_json::json;
        use telegram_core::{media::MediaAttachment, received_album::AlbumMembership};
        let id = n << 20;
        let photo = json!({"@type":"photo","sizes":[{"@type":"photoSize","width":96,"height":72,
            "photo":{"@type":"file","id":n as i32+20,"size":1024,
                "local":{"@type":"localFile","can_be_downloaded":true},"remote":{"@type":"remoteFile"}}}]});
        let content = json!({"@type":"messagePhoto","video":null,"is_secret":false,"has_spoiler":false,
            "caption":{"@type":"formattedText","text":"","entities":[]},"photo":photo});
        let raw = json!({"@type":"message","id":id,"chat_id":7,"media_album_id":album.to_string(),
            "sender_id":{"@type":"messageSenderUser","user_id":sender},"date":1798688000+n,
            "is_outgoing":false,"is_channel_post":false,"can_be_saved":true,
            "topic_id":null,"sending_state":null,"scheduling_state":null,"restriction_info":null,"suggested_post_info":null,
            "self_destruct_in":0.0,"ephemeral_message_id":0,"self_destruct_type":null,
            "paid_message_star_count":0,"is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"content":content});
        let mut m = msg(id, 7, "Photo");
        m.timestamp = 1798688000 + n;
        m.sender = "Same visible name".into();
        m.is_text = false;
        m.media = MediaAttachment::from_message(&raw);
        m.album = AlbumMembership::from_message(&raw, m.media.as_ref());
        m
    }
    #[test]
    fn received_album_partial_page_positions_and_exact_splice_keep_one_row_per_native_id() {
        let mut c = Conversation::default();
        c.select(7);
        let second = photo(7, 55, 77);
        let third = photo(9, 55, 77);
        c.apply_page(7, vec![third.clone(), second.clone()], true, true);
        assert_eq!(
            c.album_at(0),
            Some(AlbumPosition {
                ordinal: 1,
                loaded: 2
            })
        );
        assert_eq!(
            c.album_at(1),
            Some(AlbumPosition {
                ordinal: 2,
                loaded: 2
            })
        );
        assert_eq!(c.messages.len(), 2);
        let first = photo(3, 55, 77);
        assert_eq!(
            c.apply_page(7, vec![first.clone()], false, false),
            Some((0..2, 3))
        );
        assert_eq!(
            c.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![first.id, second.id, third.id]
        );
        for ix in 0..3 {
            assert_eq!(
                c.album_at(ix),
                Some(AlbumPosition {
                    ordinal: ix + 1,
                    loaded: 3
                })
            );
        }
        // Exact deletion/definitive snapshot moves the leader, never the
        // per-message action identity or a fabricated fourth row.
        assert_eq!(
            c.apply_page(7, vec![second, third], true, false),
            Some((0..3, 2))
        );
        assert_eq!(
            c.album_at(0),
            Some(AlbumPosition {
                ordinal: 1,
                loaded: 2
            })
        );
        assert_eq!(c.messages[0].id, 7 << 20);
    }
    #[test]
    fn received_album_requires_native_id_same_typed_sender_adjacent_loaded_eligible_members() {
        let a = photo(1, 55, 77);
        let b = photo(3, 55, 77);
        let actual = album_positions(&[a.clone(), b.clone()]);
        assert!(
            actual.iter().all(Option::is_some),
            "native same album proves membership, not ID adjacency"
        );
        let mut ordinary = msg(2 << 20, 7, "Other message");
        ordinary.timestamp = 1798688002;
        // An observed non-album row splits the run. No inference across it.
        assert!(
            album_positions(&[a.clone(), ordinary.clone(), b.clone()])
                .iter()
                .all(Option::is_none)
        );
        let diff_album = photo(3, 56, 77);
        assert!(
            album_positions(&[a.clone(), diff_album])
                .iter()
                .all(Option::is_none)
        );
        let same_name_other_sender = photo(3, 55, 78);
        assert_eq!(a.sender, same_name_other_sender.sender);
        assert!(
            album_positions(&[a.clone(), same_name_other_sender])
                .iter()
                .all(Option::is_none)
        );
        let mut mixed = photo(5, 55, 77);
        mixed.media = None;
        assert!(
            album_positions(&[a.clone(), b.clone(), mixed])
                .iter()
                .all(Option::is_none)
        );
        let mut outgoing = b.clone();
        outgoing.outgoing = true;
        assert!(
            album_positions(&[a.clone(), outgoing])
                .iter()
                .all(Option::is_none)
        );
        let mut later = b.clone();
        later.timestamp += 86400;
        assert!(
            album_positions(&[a.clone(), later])
                .iter()
                .all(Option::is_none)
        );
        assert!(
            album_positions(&[b, a]).iter().all(Option::is_none),
            "native order must increase"
        );
        let too_many: Vec<_> = (1..=11).map(|n| photo(n, 55, 77)).collect();
        assert!(album_positions(&too_many).iter().all(Option::is_none));
    }
    #[test]
    fn received_album_live_restriction_splices_only_real_rows_and_clears_group_for_every_observed_member()
     {
        let mut c = Conversation::default();
        c.select(7);
        let first = photo(1, 55, 77);
        let second = photo(2, 55, 77);
        let third = photo(3, 55, 77);
        let unrelated = photo(4, 56, 77);
        c.apply_page(
            7,
            vec![
                first.clone(),
                second.clone(),
                third.clone(),
                unrelated.clone(),
            ],
            true,
            false,
        );
        assert!(c.album_at(0).is_some() && c.album_at(2).is_some() && c.album_at(3).is_none());
        let mut now_unavailable = second.clone();
        now_unavailable.media = None;
        now_unavailable.text = "Expired media unavailable".into();
        assert_eq!(c.upsert(now_unavailable), Some((0..3, 3)));
        assert!(c.albums.iter().all(Option::is_none));
        assert_eq!(
            c.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![first.id, second.id, third.id, unrelated.id]
        );
        assert_eq!(c.upsert(unrelated), None);
    }
}
