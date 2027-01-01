//! Media actions are scoped to the current conversation and projected file ID.
//! TDLib is the only network transfer engine. Explicit selections are staged.
use super::{Request, State, error, kind};
use crate::{
    Event, Message,
    media::{
        FileTransfer, LocalMedia, MediaAttachment, MediaKind, SelectedAttachment,
        SendAttachmentKind,
    },
    staging::Stage,
};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Download {
    chat: i64,
    message: i64,
    file: i32,
    generation: u64,
}
struct DownloadJob {
    target: Download,
    update_seen: bool,
    seen_active: bool,
    cancel_accepted: bool,
    version: u64,
}
struct Upload {
    _stage: Stage,
    kind: MediaKind,
    file: Option<i32>,
}
#[derive(Default)]
pub(super) struct Jobs {
    downloads: HashMap<i32, DownloadJob>,
    latest_download_generation: u64,
    uploads: HashMap<i64, Upload>,
}
impl Jobs {
    #[cfg(test)]
    pub(super) fn next_generation_fixture(&self) -> u64 {
        self.latest_download_generation + 1
    }
    #[cfg(test)]
    pub(super) fn download_generation(&self, file: i32) -> Option<u64> {
        self.downloads.get(&file).map(|j| j.target.generation)
    }
    pub(super) fn active_transfers(&self) -> bool {
        !self.downloads.is_empty() || !self.uploads.is_empty()
    }
    pub(super) fn uploading(&self, chat: i64) -> bool {
        self.uploads.contains_key(&chat)
    }
    pub(super) fn upload_terminal(&mut self, chat: i64) {
        self.uploads.remove(&chat);
    }
}

#[derive(Clone)]
pub(super) struct MediaSnapshot {
    pub(super) media: Option<MediaAttachment>,
    pub(super) local: Option<LocalMedia>,
    pub(super) unavailable_reason: Option<&'static str>,
}
fn upload_event(kind: MediaKind, chat_id: i64, transfer: FileTransfer) -> Event {
    if kind == MediaKind::Photo {
        Event::PhotoTransfer { chat_id, transfer }
    } else {
        Event::DocumentTransfer { chat_id, transfer }
    }
}
impl State {
    pub(super) fn send_busy(&self, chat: i64) -> bool {
        self.text_edit.busy(chat) || self.send_busy_without_edit(chat)
    }
    pub(super) fn send_busy_without_edit(&self, chat: i64) -> bool {
        self.stickers.busy(chat) || self.send_busy_without_edit_or_sticker(chat)
    }
    pub(super) fn send_busy_without_sticker(&self, chat: i64) -> bool {
        self.text_edit.busy(chat) || self.send_busy_without_edit_or_sticker(chat)
    }
    fn send_busy_without_edit_or_sticker(&self, chat: i64) -> bool {
        self.advanced_text_busy(chat) || self.other_delivery_busy(chat)
    }
    /// The advanced text/quote owner excludes itself; cache and both
    /// basic reviewed deliveries retain their separate exact reservations.
    pub(super) fn other_delivery_busy(&self, chat: i64) -> bool {
        self.cache_removal.busy_in(chat)
            || self.contact_cards.busy(chat)
            || self.locations.busy(chat)
            || self.ordinary_other_delivery_busy(chat)
    }
    pub(super) fn send_busy_without_cache(&self, chat: i64) -> bool {
        self.text_edit.busy(chat)
            || self.stickers.busy(chat)
            || self.advanced_text_busy(chat)
            || self.contact_cards.busy(chat)
            || self.locations.busy(chat)
            || self.ordinary_other_delivery_busy(chat)
    }
    pub(super) fn send_busy_without_contact_card(&self, chat: i64) -> bool {
        self.text_edit.busy(chat)
            || self.stickers.busy(chat)
            || self.advanced_text_busy(chat)
            || self.cache_removal.busy_in(chat)
            || self.locations.busy(chat)
            || self.ordinary_other_delivery_busy(chat)
    }
    pub(super) fn send_busy_without_location(&self, chat: i64) -> bool {
        self.text_edit.busy(chat)
            || self.stickers.busy(chat)
            || self.advanced_text_busy(chat)
            || self.cache_removal.busy_in(chat)
            || self.contact_cards.busy(chat)
            || self.ordinary_other_delivery_busy(chat)
    }
    fn ordinary_other_delivery_busy(&self, chat: i64) -> bool {
        self.scoped_send_busy(chat)
            || self.video_upload.busy(chat)
            || self.album_upload.busy(chat)
            || self.voice_record.busy(chat)
            || self
                .pending
                .values()
                .any(|q| matches!(q,Request::Send(i)if *i==chat))
            || self.sends.keys().any(|(i, _)| *i == chat)
            || self.jobs.uploading(chat)
            || self.forward_busy(chat)
            || self.poll_creation_busy(chat)
    }
    pub(super) fn send_document(
        &mut self,
        chat: i64,
        selection: SelectedAttachment,
        caption: String,
    ) {
        self.send_local_attachment(chat, selection, caption, MediaKind::Document)
    }
    pub(super) fn send_photo(&mut self, chat: i64, selection: SelectedAttachment, caption: String) {
        self.send_local_attachment(chat, selection, caption, MediaKind::Photo)
    }
    fn send_local_attachment(
        &mut self,
        chat: i64,
        selection: SelectedAttachment,
        caption: String,
        media_kind: MediaKind,
    ) {
        let result = (|| {
            if !self.ready_for_actions() || self.view.chat != chat || chat == 0 {
                return Err("Open the chat before sending.");
            }
            if self.access.can_send_media(chat, media_kind) != Some(true) {
                return Err(if media_kind == MediaKind::Photo {
                    "Photo sending is unavailable or unverified here."
                } else {
                    "Document sending is unavailable or unverified here."
                });
            }
            if self.send_busy(chat) || self.jobs.uploads.len() >= 4 {
                return Err("Another upload or message awaits confirmation.");
            }
            if caption.chars().count() > 1024 || caption.contains('\0') {
                return Err("Invalid attachment caption (maximum 1024 characters).");
            }
            if selection.media_kind() != media_kind {
                return Err("The selected attachment does not match its review type.");
            }
            let stage = Stage::prepare(&self.options.data_dir, &selection)?;
            let selected = match media_kind {
                MediaKind::Document => {
                    SelectedAttachment::new(stage.path(), SendAttachmentKind::Document)?
                }
                MediaKind::Photo => {
                    SelectedAttachment::validated_staged_photo(stage.path(), &selection)?
                }
                _ => return Err("This attachment type is not supported."),
            };
            let request = selected.send_request(chat, &caption, false)?;
            Ok((stage, request))
        })();
        match result {
            Ok((stage, request)) => {
                self.jobs.uploads.insert(
                    chat,
                    Upload {
                        _stage: stage,
                        kind: media_kind,
                        file: None,
                    },
                );
                self.request(Request::Send(chat), request);
            }
            Err(reason) => self.outcome(chat, Err(reason.into())),
        }
    }
    pub(super) fn upload_response(&mut self, chat: i64, v: &Value) {
        let Some(upload) = self.jobs.uploads.get_mut(&chat) else {
            return;
        };
        if let Some(media) = MediaAttachment::from_message(v).filter(|a| a.kind == upload.kind) {
            upload.file = Some(media.file().id);
            self.events
                .push_back(upload_event(upload.kind, chat, media.file().clone()));
        }
    }

    pub(super) fn media_snapshot(&self, v: &Value) -> MediaSnapshot {
        let unavailable_reason = crate::media::unavailable_message_reason(v);
        let mut media = MediaAttachment::from_message(v);
        let chat = super::number(&v["chat_id"]);
        if !self.access.permits_media_download(chat) {
            if let Some(m) = &mut media {
                m.restrict_saving();
            }
        }
        let local = media.as_ref().filter(|a| a.can_save()).and_then(|a| {
            LocalMedia::verify(
                &self.options.data_dir.join("files"),
                a.file_value(&v["content"])?,
                a.file(),
            )
        });
        MediaSnapshot {
            media,
            local,
            unavailable_reason,
        }
    }
    pub(super) fn edited_media(&self, chat: i64, id: i64, c: &Value) -> MediaSnapshot {
        let context = self.view.contexts.get(&id);
        let restriction = context
            .and_then(|s| s.unavailable_reason)
            .or_else(|| crate::media::unavailable_content_reason(c))
            .or_else(|| {
                (crate::media::generic_media_content(c)
                    && !context.is_some_and(|s| s.ordinary_media_lifetime))
                .then_some("Media lifetime unverified; preview unavailable")
            });
        if restriction.is_some() {
            return MediaSnapshot {
                media: None,
                local: None,
                unavailable_reason: restriction,
            };
        }
        let save = context.is_some_and(|s| s.can_save);
        // The preceding guard established the original lifetime's actual
        // numeric zeros for any generic media replacement; an edit alone
        // supplies no new message-level lifetime permission.
        self.media_snapshot(
            &json!({"@type":"message","chat_id":chat,"can_be_saved":save,
            "self_destruct_in":0.0,"ephemeral_message_id":0,"content":c}),
        )
    }
    fn cancel_owned(&mut self, target: Download) {
        // Neither a revoked unsent request nor its cancel may reach TDLib.
        // The exact queued owner has not acquired any native transfer yet.
        if !self
            .take_queued_requests(
                |q| matches!(q,Request::MediaTransfer{target:d,cancel:false}if *d==target),
            )
            .is_empty()
        {
            self.take_queued_requests(
                |q| matches!(q,Request::MediaTransfer{target:d,cancel:true}if *d==target),
            );
            if self
                .jobs
                .downloads
                .get(&target.file)
                .is_some_and(|j| j.target == target)
            {
                self.jobs.downloads.remove(&target.file);
                self.media_failure(
                    target,
                    false,
                    "Download became unavailable before native dispatch.",
                );
            }
            return;
        }
        if self
            .jobs
            .downloads
            .get(&target.file)
            .is_some_and(|j| j.target == target && !j.cancel_accepted)
            && !self
                .pending
                .values()
                .any(|q| matches!(q,Request::MediaTransfer{target:d,cancel:true}if *d==target))
        {
            self.request(
                Request::MediaTransfer {
                    target,
                    cancel: true,
                },
                json!({"@type":"cancelDownloadFile","file_id":target.file,"only_if_pending":false}),
            );
        }
    }
    pub(super) fn revoke_message_download(&mut self, chat: i64, message: i64, keep: Option<i32>) {
        let targets: Vec<_> = self
            .jobs
            .downloads
            .values()
            .map(|j| j.target)
            .filter(|d| d.chat == chat && d.message == message && keep != Some(d.file))
            .collect();
        for d in targets {
            self.cancel_owned(d);
        }
    }
    pub(super) fn restrict_media(&mut self, chat: i64) {
        // A permission change also affects owned in-flight jobs from a closed view.
        let targets: Vec<_> = self
            .jobs
            .downloads
            .values()
            .map(|j| j.target)
            .filter(|d| d.chat == chat)
            .collect();
        for d in targets {
            self.cancel_owned(d);
        }
        if chat != self.view.chat {
            return;
        }
        for m in self.view.rows.values_mut() {
            m.contact_card = None;
            m.static_location = None;
            if let Some(member) = &mut m.album {
                member.restrict();
            }
            if let Some(a) = &mut m.media {
                a.restrict_saving();
                m.local_media = None;
            }
        }
        for a in self.view.contexts.values_mut() {
            a.can_save = false;
        }
        for (_, _, _, snapshot, _) in self.view.edits.values_mut() {
            if let Some(a) = &mut snapshot.media {
                a.restrict_saving();
            }
            snapshot.local = None;
        }
        self.events.push_back(self.view.event());
    }
    pub(super) fn apply_file(&mut self, raw: &Value) {
        self.sticker_file_changed(raw);
        let Some(transfer) = FileTransfer::from_file(raw) else {
            return;
        };
        self.video_upload_transfer(&transfer);
        for (&chat, upload) in &self.jobs.uploads {
            if upload.file == Some(transfer.id) {
                self.events
                    .push_back(upload_event(upload.kind, chat, transfer.clone()));
            }
        }
        // Transfer display can be conservative for partial snapshots, but
        // releasing an owned job requires explicit native booleans.
        let inactive = raw["local"]["is_downloading_active"].as_bool() == Some(false);
        let complete = inactive && raw["local"]["is_downloading_completed"].as_bool() == Some(true);
        let stopped = inactive
            && raw["local"]["is_downloading_completed"].as_bool() == Some(false)
            && self.jobs.downloads.get(&transfer.id).is_some_and(|j| {
                raw["local"]["can_be_downloaded"].as_bool() == Some(false)
                    || j.seen_active
                    || j.cancel_accepted
            });
        if complete || stopped {
            if let Some(job) = self.jobs.downloads.remove(&transfer.id) {
                let target = job.target;
                let cancelling = job.cancel_accepted
                    || self.pending.values().any(
                        |q| matches!(q,Request::MediaTransfer{target:d,cancel:true}if *d==target),
                    );
                if complete || cancelling {
                    self.media_settled(target);
                } else {
                    self.media_failure(target, false, "Download stopped before completion.");
                }
            }
        } else if let Some(job) = self.jobs.downloads.get_mut(&transfer.id) {
            job.update_seen = true;
            job.seen_active |= transfer.download_active;
            job.version = job.version.saturating_add(1);
        }
        let local = LocalMedia::verify(&self.options.data_dir.join("files"), raw, &transfer);
        if self.view.fetching
            && (self.view.files.len() < 128 || self.view.files.contains_key(&transfer.id))
        {
            self.view
                .files
                .insert(transfer.id, (transfer.clone(), local.clone()));
        }
        for m in self.view.rows.values_mut() {
            if let Some(media) = &mut m.media {
                if media.apply_transfer(&transfer) {
                    m.local_media = if media.can_save() {
                        local.clone()
                    } else {
                        None
                    };
                    self.events.push_back(Event::Message(m.clone()));
                }
            }
        }
    }
    pub(super) fn apply_recent_file(&self, m: &mut Message) {
        if let Some(a) = &mut m.media {
            if let Some((t, local)) = self.view.files.get(&a.file().id) {
                a.apply_transfer(t);
                m.local_media = if a.can_save() { local.clone() } else { None };
            }
        }
    }
    fn media_failure(&mut self, d: Download, cancel: bool, reason: impl Into<String>) {
        self.events.push_back(Event::MediaFailed {
            chat_id: d.chat,
            message_id: d.message,
            file_id: d.file,
            generation: d.generation,
            cancel,
            reason: reason.into(),
        })
    }
    fn media_settled(&mut self, d: Download) {
        self.events.push_back(Event::MediaDownloadSettled {
            chat_id: d.chat,
            message_id: d.message,
            file_id: d.file,
            generation: d.generation,
        });
    }
    pub(super) fn media_command(
        &mut self,
        chat: i64,
        message: i64,
        file: i32,
        generation: u64,
        cancel: bool,
    ) {
        if generation == 0 {
            return;
        }
        if !cancel {
            if generation <= self.jobs.latest_download_generation {
                return;
            }
            self.jobs.latest_download_generation = generation;
        }
        let existing = self.jobs.downloads.get(&file).map(|j| j.target);
        let target = Download {
            chat,
            message,
            file,
            generation,
        };
        if cancel
            && existing == Some(target)
            && (self
                .jobs
                .downloads
                .get(&file)
                .is_some_and(|j| j.cancel_accepted)
                || self
                    .pending
                    .values()
                    .any(|q| matches!(q,Request::MediaTransfer{target:d,cancel:true}if *d==target)))
        {
            return;
        }
        let request =
            (|| {
                if !self.ready_for_actions()
                    || self.view.chat != chat
                    || chat == 0
                    || !self.access.permits_media_download(chat)
                {
                    return Err("Open the original conversation to manage this attachment.");
                }
                let a = self
                    .view
                    .rows
                    .get(&message)
                    .and_then(|m| m.media.as_ref())
                    .filter(|a| a.file().id == file)
                    .ok_or("This attachment is no longer in the open conversation.")?;
                if cancel {
                    if existing != Some(target)
                        || self
                            .jobs
                            .downloads
                            .get(&file)
                            .is_some_and(|j| j.cancel_accepted)
                    {
                        return Err("No matching requested download.");
                    }
                    if self.pending.values().any(
                        |q| matches!(q,Request::MediaTransfer{target:d,cancel:true}if *d==target),
                    ) {
                        return Err("Cancellation already requested.");
                    }
                    a.cancel_download_request()
                } else {
                    if existing.is_some() || self.jobs.downloads.len() >= 16 {
                        return Err(
                            "This transfer is already requested or the download queue is full.",
                        );
                    }
                    a.download_request()
                }
            })();
        match request {
            Ok(v) => {
                if !cancel {
                    self.jobs.downloads.insert(
                        file,
                        DownloadJob {
                            target,
                            update_seen: false,
                            seen_active: false,
                            cancel_accepted: false,
                            version: 0,
                        },
                    );
                }
                self.request(Request::MediaTransfer { target, cancel }, v);
            }
            Err(reason) => self.media_failure(target, cancel, reason),
        }
    }

    pub(super) fn allow_native_media_dispatch(&mut self, raw: &Value) -> bool {
        let native_media = matches!(kind(raw), "downloadFile" | "cancelDownloadFile");
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return !native_media;
        };
        // Profile photos have a separate exact, bounded native read owner,
        // not a message attachment/export permission.
        if matches!(self.pending.get(&tag), Some(Request::ProfilePhoto(_))) {
            return self.profile_photo_envelope_valid(raw);
        }
        let Some(Request::MediaTransfer { target, cancel }) = self.pending.get(&tag) else {
            return !native_media;
        };
        let target = *target;
        let cancel = *cancel;
        let owned = self
            .jobs
            .downloads
            .get(&target.file)
            .is_some_and(|j| j.target == target);
        let source_ok = cancel
            || (self.ready_for_actions()
                && self.view.chat == target.chat
                && self.access.permits_media_download(target.chat)
                && self
                    .view
                    .contexts
                    .get(&target.message)
                    .is_some_and(|c| !c.ephemeral && c.can_save && c.ordinary_topic)
                && self
                    .view
                    .rows
                    .get(&target.message)
                    .and_then(|m| m.media.as_ref())
                    .is_some_and(|a| {
                        a.file().id == target.file && a.can_save() && a.download_request().is_ok()
                    }));
        let expected_type = if cancel {
            "cancelDownloadFile"
        } else {
            "downloadFile"
        };
        if !crate::sponsored::is_sponsored_id(target.message)
            && kind(raw) == expected_type
            && raw["file_id"].as_i64() == Some(i64::from(target.file))
            && owned
            && source_ok
        {
            return true;
        }
        self.pending.remove(&tag);
        if owned && !cancel {
            self.jobs.downloads.remove(&target.file);
            self.media_failure(
                target,
                false,
                "Download became unavailable before native dispatch.",
            );
        }
        false
    }

    pub(super) fn media_reply(&mut self, d: Download, cancel: bool, v: &Value) {
        let Some(job) = self
            .jobs
            .downloads
            .get_mut(&d.file)
            .filter(|j| j.target == d)
        else {
            return;
        };
        if cancel && kind(v) == "ok" {
            // Ack is not native transfer termination. Retain the exact owner
            // until an actual inactive/completed file observation or close.
            job.cancel_accepted = true;
            let version = job.version;
            self.events.push_back(Event::MediaCancelAccepted {
                chat_id: d.chat,
                message_id: d.message,
                file_id: d.file,
                generation: d.generation,
            });
            self.request(
                Request::MediaCancelStatus { target: d, version },
                json!({"@type":"getFile","file_id":d.file}),
            );
            return;
        }
        if cancel {
            self.media_failure(
                d,
                true,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected cancel response.".into()
                },
            );
        } else if FileTransfer::from_file(v).is_some_and(|f| f.id == d.file) {
            // Never roll back a newer updateFile or a later cancellation.
            if !job.update_seen && !job.cancel_accepted {
                self.apply_file(v);
            }
        } else {
            // An observed active or acknowledged cancellation owner is not
            // disproven by a late stale download RPC error. Keep that owner.
            if !job.seen_active && !job.cancel_accepted {
                self.jobs.downloads.remove(&d.file);
                self.media_failure(
                    d,
                    false,
                    if kind(v) == "error" {
                        error(v)
                    } else {
                        "Unexpected download response.".into()
                    },
                );
            }
        }
    }
    pub(super) fn media_cancel_status(&mut self, d: Download, version: u64, v: &Value) {
        // A fresh post-ack read may settle if no newer update arrived. Old
        // probes/other file owners cannot release the current generation.
        if self
            .jobs
            .downloads
            .get(&d.file)
            .is_some_and(|j| j.target == d && j.cancel_accepted && j.version == version)
            && FileTransfer::from_file(v).is_some_and(|f| f.id == d.file)
        {
            self.apply_file(v);
        }
    }
}
