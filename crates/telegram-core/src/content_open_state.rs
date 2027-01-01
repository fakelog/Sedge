//! Exact received-content notification. This is not a transcript receipt or
//! a send/delete permission. Only actual worker proof for the retained
//! incoming voice or video-note row can become the native operation.
use super::{Request, State, kind};
use crate::{
    Event,
    content_open::{Command as C, Event as E, Proof as VoiceProof, Scope, Target},
    video_content::{Proof as VideoProof, Source},
};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Instant};
const MAX_DISPATCHED: usize = 8192;

/// Shared exact content notification owner: neither proof type can authorize
/// the other row kind, and both share one native request and dedupe slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OwnedProof {
    Voice(VoiceProof),
    Video(VideoProof),
}
impl OwnedProof {
    fn scope(&self) -> Scope {
        match self {
            Self::Voice(p) => p.binding().scope(),
            Self::Video(p) => p.binding().scope(),
        }
    }
    fn target(&self) -> Target {
        match self {
            Self::Voice(p) => p.binding().target(),
            Self::Video(p) => p.binding().target(),
        }
    }
    fn matches_local(&self, local: &crate::media::LocalMedia) -> bool {
        match self {
            Self::Voice(p) => p.matches_local(local),
            Self::Video(p) => p.matches_local(local),
        }
    }
    fn matches_row(&self, m: &crate::Message) -> bool {
        (match self {
            Self::Voice(p) => Target::from_voice(m) == Some(p.binding().target()),
            Self::Video(p) => Source::from_message(m) == Some(p.binding().source()),
        }) && m
            .local_media
            .as_ref()
            .is_some_and(|local| self.matches_local(local))
    }
    fn revoke(&self) {
        match self {
            Self::Voice(p) => p.revoke(),
            Self::Video(p) => p.revoke(),
        }
    }
    fn live_at(&self, now: Instant) -> bool {
        match self {
            Self::Voice(p) => p.live_at(now),
            Self::Video(p) => p.live_at(now),
        }
    }
    fn claim(&self, now: Instant) -> bool {
        match self {
            Self::Voice(p) => p.claim(now),
            Self::Video(p) => p.claim(now),
        }
    }
    fn error(&self) -> E {
        match self {
            Self::Voice(p) => E::AttemptFailed {
                binding: p.binding().clone(),
            },
            Self::Video(p) => E::VideoAttemptFailed {
                binding: p.binding().clone(),
            },
        }
    }
}

#[derive(Default)]
pub(super) struct ContentOpens {
    epoch: u64,
    current: Option<(i64, u64, i64)>,
    scope: Option<Scope>,
    queued: Option<OwnedProof>,
    inflight: Option<OwnedProof>,
    dispatched: HashSet<(i64, i64)>,
}
impl State {
    fn content_target_valid(&self, proof: &OwnedProof) -> bool {
        let t = proof.target();
        !self.cache_removal.busy_in(t.chat_id)
            && self.view.chat == t.chat_id
            && !self.view.opened_content_overflow
            && !self.view.opened_content.contains(&t.message_id)
            && self
                .view
                .rows
                .get(&t.message_id)
                .is_some_and(|m| proof.matches_row(m))
            && self.view.contexts.get(&t.message_id).is_some_and(|c| {
                (match proof {
                    OwnedProof::Voice(_) => c.content_voice_candidate,
                    OwnedProof::Video(_) => c.content_video_candidate,
                }) && c.ordinary_media_lifetime
                    && c.unavailable_reason.is_none()
                    && !c.ephemeral
                    && !c.channel_post
                    && c.can_save
            })
    }
    pub(super) fn content_open_command(&mut self, command: C) {
        let proof = match command {
            C::Heard(proof) => OwnedProof::Voice(proof),
            C::Viewed(proof) => OwnedProof::Video(proof),
        };
        self.reconcile_content_context();
        let t = proof.target();
        let s = &self.content_opens;
        if s.scope != Some(proof.scope())
            || s.queued.is_some()
            || s.inflight.is_some()
            || s.dispatched.len() >= MAX_DISPATCHED
            || s.dispatched.contains(&(t.chat_id, t.message_id))
            || !proof.live_at(Instant::now())
            || !self.content_target_valid(&proof)
        {
            proof.revoke();
            return;
        }
        self.content_opens.queued = Some(proof.clone());
        // Signed 1.8.66: openMessageContent has no MessageSource argument.
        // It updates this exact content/mention, not the cumulative inbox.
        self.request(
            Request::ContentOpened(proof),
            json!({
                "@type":"openMessageContent", "chat_id":t.chat_id, "message_id":t.message_id
            }),
        );
    }
    fn cancel_queued_content(&mut self) {
        if let Some(proof) = self.content_opens.queued.take() {
            proof.revoke();
            self.take_queued_requests(|q| matches!(q, Request::ContentOpened(p) if p == &proof));
        }
    }
    pub(super) fn invalidate_content_context(&mut self) {
        self.cancel_queued_content();
        self.content_opens.current = None;
        if self.content_opens.scope.take().is_some() {
            self.events
                .push_back(Event::ContentOpen(E::Context { scope: None }));
        }
    }
    pub(super) fn reconcile_content_context(&mut self) {
        let current = self.content_native_context();
        if self.content_opens.current == current {
            return;
        }
        self.invalidate_content_context();
        self.content_opens.current = current;
        self.content_opens.scope = current.and_then(|(chat, _, _)| {
            self.content_opens.epoch = self.content_opens.epoch.checked_add(1)?;
            Some(Scope {
                epoch: self.content_opens.epoch,
                chat_id: chat,
            })
        });
        self.events.push_back(Event::ContentOpen(E::Context {
            scope: self.content_opens.scope,
        }));
    }
    pub(super) fn reset_content_context(&mut self) {
        let notify = self.content_opens.scope.is_some() || self.content_opens.inflight.is_some();
        self.invalidate_content_context();
        let epoch = self.content_opens.epoch;
        self.content_opens = ContentOpens {
            epoch,
            ..Default::default()
        };
        if notify {
            self.events.push_back(Event::ContentOpen(E::Reset));
        }
    }
    pub(super) fn content_open_reply(&mut self, proof: OwnedProof, raw: &Value) {
        if self.content_opens.inflight.as_ref() != Some(&proof) {
            return;
        }
        self.content_opens.inflight = None;
        // No local listened flag, unread decrement or retry on Ok/error.
        // TDLib's actual content-open update is the only authority.
        if kind(raw) != "ok" {
            self.events.push_back(Event::ContentOpen(proof.error()));
        }
    }
    pub(super) fn observe_content_opened(&mut self, chat: i64, id: i64) {
        if chat != self.view.chat
            || !crate::read_receipts::server_message_id(id)
            || self.view.contexts.get(&id).is_some_and(|c| {
                c.ephemeral || !c.ordinary_media_lifetime || c.unavailable_reason.is_some()
            })
        {
            return;
        }
        // Preserve the exact native update over a later page/live snapshot.
        if self.view.opened_content.len() < MAX_DISPATCHED || self.view.opened_content.contains(&id)
        {
            self.view.opened_content.insert(id);
        } else {
            self.view.opened_content_overflow = true;
        }
        if let Some(row) = self.view.rows.get_mut(&id)
            && let Some(media) = row.media.as_mut()
            && matches!(
                media.kind,
                crate::media::MediaKind::VoiceNote | crate::media::MediaKind::VideoNote
            )
        {
            media.mark_content_opened();
            self.events.push_back(Event::Message(row.clone()));
        }
    }
    /// Last native guard for this method. Other request owners cannot smuggle
    /// a content-open through raw IDs or a detached/duplicated request.
    pub(crate) fn allow_native_content_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        if kind(raw) != "openMessageContent" {
            // A typed content owner cannot be retagged as an unrelated
            // request. Do not consume an already claimed reply owner.
            if let Some(tag) = tag
                && let Some(Request::ContentOpened(proof)) = self.pending.get(&tag)
            {
                let proof = proof.clone();
                if self.content_opens.queued.as_ref() == Some(&proof) {
                    self.content_opens.queued = None;
                    proof.revoke();
                    self.pending.remove(&tag);
                }
                return false;
            }
            return true;
        }
        let Some(tag) = tag else {
            return false;
        };
        let Some(Request::ContentOpened(proof)) = self.pending.get(&tag) else {
            return false;
        };
        let proof = proof.clone();
        if self.content_opens.inflight.as_ref() == Some(&proof) {
            return false;
        }
        let t = proof.target();
        let usable = self.content_opens.queued.as_ref() == Some(&proof)
            && self.content_opens.scope == Some(proof.scope())
            && self.content_opens.current == self.content_native_context()
            && self.content_opens.inflight.is_none()
            && self.content_target_valid(&proof)
            && self.content_opens.dispatched.len() < MAX_DISPATCHED
            && !self
                .content_opens
                .dispatched
                .contains(&(t.chat_id, t.message_id))
            && raw["chat_id"].as_i64() == Some(t.chat_id)
            && raw["message_id"].as_i64() == Some(t.message_id)
            && raw.as_object().is_some_and(|v| v.len() == 4);
        if self.content_opens.queued.as_ref() == Some(&proof) {
            self.content_opens.queued = None;
        }
        if !usable || !proof.claim(Instant::now().max(now)) {
            proof.revoke();
            self.pending.remove(&tag);
            return false;
        }
        self.content_opens
            .dispatched
            .insert((t.chat_id, t.message_id));
        self.content_opens.inflight = Some(proof);
        true
    }
}
