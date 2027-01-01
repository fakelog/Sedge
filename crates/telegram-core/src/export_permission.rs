//! Fresh save permission for exactly the current received local attachment.
//! No download, filesystem destination, or write is submitted to Telegram.
use super::{ActionContext, Event, Request, State, kind, number};
use crate::media::LocalMedia;
use serde_json::{Value, json};

#[derive(Clone)]
pub(super) struct Grant {
    ticket: u64,
    chat: i64,
    message: i64,
    file: i32,
    generation: u64,
    epoch: u64,
    proof: LocalMedia,
}
impl State {
    fn export_source(&self, chat: i64, message: i64, file: i32) -> Option<&LocalMedia> {
        if !self.ready_for_actions()
            || crate::sponsored::is_sponsored_id(message)
            || self.settings.export_scope_blocked()
            || self.contacts.export_scope_blocked()
            || self.person_info_open()
            || self.group_info_open()
            || self.contact_management_busy()
            || self.context_block_busy()
            || self.contact_cards.active()
            || self.locations.active_review()
            || self.search.export_scope_blocked()
            || self.poll_creation.export_scope_blocked()
            || self.video_upload.active()
            || self.album_upload.active()
            || self.stickers.active()
            || self.text_delivery.export_scope_blocked()
            || self.text_edit.active()
            || self.forwarding.export_scope_blocked()
            || self.reactions.export_scope_blocked()
            || self.view.chat != chat
            || !self.access.permits_media_download(chat)
        {
            return None;
        }
        let context = self.view.contexts.get(&message)?;
        if context.ephemeral || !context.can_save || !context.ordinary_topic {
            return None;
        }
        let m = self.view.rows.get(&message)?;
        if m.chat_id != chat || m.outgoing {
            return None;
        }
        let media = m.media.as_ref()?;
        if media.spoiler
            || !media.can_save()
            || !media.file().download_completed
            || media.file().download_active
            || media.file().id != file
        {
            return None;
        }
        let proof = m.local_media.as_ref()?;
        proof.export_size(file).map(|_| proof)
    }
    pub(super) fn prepare_media_export(&mut self, ticket: u64, chat: i64, message: i64, file: i32) {
        let Some(proof) = self
            .export_source(chat, message, file)
            .cloned()
            .filter(|_| ticket > 0)
        else {
            self.events.push_back(Event::MediaExportPermission {
                ticket,
                chat_id: chat,
                message_id: message,
                file_id: file,
                result: Err("This received attachment is no longer eligible to save.".into()),
            });
            return;
        };
        self.request(
            Request::MediaExport(Grant {
                ticket,
                chat,
                message,
                file,
                generation: self.view.generation,
                epoch: self.export_epoch,
                proof,
            }),
            json!({"@type":"getMessage","chat_id":chat,"message_id":message}),
        );
    }
    pub(super) fn allow_native_export_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return true;
        };
        let Some(Request::MediaExport(grant)) = self.pending.get(&tag) else {
            return true;
        };
        if kind(raw) == "getMessage"
            && number(&raw["chat_id"]) == grant.chat
            && number(&raw["message_id"]) == grant.message
            && self.view.generation == grant.generation
            && self.export_epoch == grant.epoch
            && self.export_source(grant.chat, grant.message, grant.file) == Some(&grant.proof)
        {
            return true;
        }
        let grant = grant.clone();
        self.pending.remove(&tag);
        self.events.push_back(Event::MediaExportPermission {
            ticket: grant.ticket,
            chat_id: grant.chat,
            message_id: grant.message,
            file_id: grant.file,
            result: Err(
                "This received attachment changed before save permission could be checked.".into(),
            ),
        });
        false
    }
    pub(super) fn media_export_reply(&mut self, g: Grant, v: &Value) {
        let valid = self.export_epoch == g.epoch
            && self.view.generation == g.generation
            && self.export_source(g.chat, g.message, g.file) == Some(&g.proof)
            && kind(v) == "message"
            && number(&v["chat_id"]) == g.chat
            && number(&v["id"]) == g.message
            && v["is_outgoing"] == false
            && v["can_be_saved"] == true
            && v.get("topic_id").is_some_and(Value::is_null);
        let result = if valid && !ActionContext::from_message(v).ephemeral {
            let snapshot = self.media_snapshot(v);
            if snapshot.media.as_ref().is_some_and(|a| {
                !a.spoiler
                    && a.can_save()
                    && a.file().id == g.file
                    && a.file().download_completed
                    && !a.file().download_active
            }) && snapshot.local.as_ref() == Some(&g.proof)
            {
                Ok(g.proof)
            } else {
                Err("Telegram's current attachment or save permission changed.".into())
            }
        } else {
            Err(
                "Telegram could not verify this received attachment's current save permission."
                    .into(),
            )
        };
        self.events.push_back(Event::MediaExportPermission {
            ticket: g.ticket,
            chat_id: g.chat,
            message_id: g.message,
            file_id: g.file,
            result,
        });
    }
}
