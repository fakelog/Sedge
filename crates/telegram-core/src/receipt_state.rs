//! Native receipt owner. Every queued view is checked again at actual dispatch.
use super::{Request, State, kind};
use crate::{
    Event,
    read_receipts::{self as rr, Command as C, Event as E, Permit, Scope, Stamp},
};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Instant};

const MAX_CHATS: usize = 4096;
#[derive(Clone, Copy, PartialEq, Eq)]
struct Proof {
    chat_id: i64,
    view: u64,
    owner: i64,
    after: i64,
    clears_marker: bool,
}
#[derive(Clone, Copy)]
struct ManualUnreadHold {
    chat: i64,
    view: u64,
    observed_mark: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NativeReceipt {
    scope: Scope,
    stamp: Stamp,
    message_id: i64,
    permit: Permit,
}
#[derive(Default)]
pub(super) struct ReadReceipts {
    epoch: u64,
    identity: Option<i64>,
    known_owner: Option<i64>,
    identity_quarantined: bool,
    connected: bool,
    opened: Option<(i64, u64)>,
    manual_unread: Option<ManualUnreadHold>,
    marker_dispatched: Option<(i64, u64)>,
    proof: Option<Proof>,
    scope: Option<Scope>,
    inbox: HashMap<i64, i64>,
    dispatched: HashMap<i64, i64>,
    queued: Option<NativeReceipt>,
    inflight: Option<NativeReceipt>,
}
impl State {
    pub(super) fn receipt_command(&mut self, command: C) {
        match command {
            C::View {
                scope,
                message_id,
                stamp,
                permit,
            } => {
                self.reconcile_receipt_context();
                if self.read_receipts.scope != Some(scope)
                    || !permit.is_live()
                    || self.read_receipts.queued.is_some()
                    || !self.receipt_row_valid(scope, message_id, stamp)
                    || message_id <= scope.after_message_id
                {
                    permit.revoke();
                    return;
                }
                let n = NativeReceipt {
                    scope,
                    message_id,
                    stamp,
                    permit,
                };
                self.read_receipts.queued = Some(n.clone());
                // Signed TDLib 1.8.66: ChatHistory with force_read:false
                // is still cumulative read-through-max-ID and may update
                // mention/reaction/view state. Never infer or fake success.
                self.request(
                    Request::ViewportReceipt(n),
                    json!({
                        "@type":"viewMessages", "chat_id":scope.chat_id, "message_ids":[message_id],
                        "source":{"@type":"messageSourceChatHistory"}, "force_read":false
                    }),
                );
            }
        }
    }

    fn receipt_row_valid(&self, scope: Scope, message_id: i64, stamp: Stamp) -> bool {
        self.view.chat == scope.chat_id
            && self.view.rows.get(&message_id).is_some_and(|m| {
                m.chat_id == scope.chat_id
                    && Stamp::viewed_text_row(m, scope.clears_marker) == Some(stamp)
            })
            && self.view.contexts.get(&message_id).is_some_and(|c| {
                c.ordinary_topic && !c.ephemeral && !c.channel_post && c.forwardable_text
            })
    }

    /// A search preview or ordinary scoped-search jump never authorizes a
    /// view. A deliberate global result may become normal visible history
    /// only after its exact native ordinary anchor was returned, and the
    /// current native open ACK still matches this view (checked by proof).
    fn verified_global_anchor_for_receipt(&self) -> bool {
        self.view.global_anchor_verified
            && self.view.global_anchor.is_some_and(|id| {
                self.view.rows.contains_key(&id)
                    && self.view.contexts.get(&id).is_some_and(|c| {
                        c.ordinary_topic
                            && !c.ephemeral
                            && c.ordinary_media_lifetime
                            && !c.channel_post
                    })
            })
            && self
                .access
                .global_search_scope(self.view.chat)
                .is_some_and(|(anchor, _)| anchor)
    }

    /// Common authoritative session and connection identity for native
    /// visibility, not an ordinary receipt horizon or membership permission.
    pub(super) fn native_visibility_identity(&self) -> Option<i64> {
        let owner = self.access.known_own_user()?;
        (!self.profile_identity_blocked()
            && !self.read_receipts.identity_quarantined
            && self.read_receipts.identity == Some(owner)
            && self.read_receipts.connected
            && self.auth == crate::AuthStage::Ready
            && !self.account.signing_out())
        .then_some(owner)
    }

    pub(super) fn native_current_open_view(&self) -> bool {
        self.read_receipts.opened == Some((self.view.chat, self.view.generation))
    }

    /// Shared native account/open-view facts for content notification.
    /// Unlike ordinary transcript receipts this deliberately has no inbox
    /// watermark, manual unread marker, or text-only proof.
    pub(super) fn bot_native_view_open(&self, chat: i64) -> bool {
        self.read_receipts.opened == Some((chat, self.view.generation))
    }
    pub(super) fn content_native_context(&self) -> Option<(i64, u64, i64)> {
        self.native_ordinary_context(false)
    }
    pub(super) fn cloud_native_context(&self) -> Option<(i64, u64, i64)> {
        self.native_ordinary_context(true)
    }
    fn native_ordinary_context(&self, allow_saved: bool) -> Option<(i64, u64, i64)> {
        let r = &self.read_receipts;
        let owner = self.native_visibility_identity()?;
        let chat = self.view.chat;
        (self.ready_for_actions()
            && r.opened == Some((chat, self.view.generation))
            && !self.view.anchored
            && !self.view.fetching
            && (self.access.typing_scope(chat)
                || (allow_saved
                    && self
                        .access
                        .reviewed_basic_target(chat)
                        .is_some_and(|t| matches!(t, crate::access::DeliveryTarget::Saved(_)))))
            && self.access.permits_media_download(chat)
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.search.export_scope_blocked()
            && !self.poll_creation.blocks_typing(chat)
            && !self.polls.blocks_typing(chat)
            && !self.text_delivery.blocks_typing(chat)
            && !self.text_edit.busy(chat)
            && !self.locations.active_review()
            && !self.voice_record.active_work()
            && !self.jobs.active_transfers()
            && !self.contact_cards.active()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.forwarding.blocks_typing()
            && !self.reactions.export_scope_blocked())
        .then_some((chat, self.view.generation, owner))
    }

    fn receipt_proof(&self) -> Option<Proof> {
        let r = &self.read_receipts;
        let owner = self.access.known_own_user()?;
        let chat = self.view.chat;
        let info = self.chats.get(&chat)?;
        let water = *r.inbox.get(&chat)?;
        let current = (chat, self.view.generation);
        // Only the exact accepted local MarkUnread pins its original view.
        // Native 1.8.66 view_messages clears the marker even when the visible
        // text ID is already below last_read_inbox_message_id; ordinary viewing
        // after a new open must therefore not be blocked by a true marker.
        if r.manual_unread.is_some_and(|h| (h.chat, h.view) == current) {
            return None;
        }
        let marked = info.marked_unread?;
        if marked && r.marker_dispatched == Some(current) {
            // An already dispatched marker view waits for native state. A new
            // actual open may establish a new viewing context; no retry loop.
            return None;
        }
        if !marked && info.unread_count <= 0 {
            return None;
        }
        let after = if marked {
            0
        } else {
            water.max(r.dispatched.get(&chat).copied().unwrap_or(0))
        };
        (!r.identity_quarantined && r.identity == Some(owner) && r.connected && r.inflight.is_none()
            && !self.profile_identity_blocked() && self.ready_for_actions()
            && r.opened == Some((chat, self.view.generation))
            && (!self.view.anchored || self.verified_global_anchor_for_receipt())
            && !self.view.fetching
            && self.access.typing_scope(chat) // same conservative ordinary member/private target predicate
            && !self.cache_removal.busy_in(chat)
            && !self.receipt_organization_blocked(chat)
            && !self.settings.export_scope_blocked() && !self.contacts.export_scope_blocked()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.contact_management_busy() && !self.context_block_busy()
            && !self.search.export_scope_blocked()
            && !self.poll_creation.blocks_typing(chat) && !self.polls.blocks_typing(chat)
            && !self.text_delivery.blocks_typing(chat)
            && !self.text_edit.busy(chat)
            && !self.locations.active_review()
            && !self.voice_record.active_work() && !self.jobs.active_transfers()
            && !self.contact_cards.active() && !self.video_upload.active_work() && !self.album_upload.active_work() && !self.stickers.active_work()
            && !self.forwarding.blocks_typing() && !self.reactions.export_scope_blocked())
        .then_some(Proof {
            chat_id: chat,
            view: self.view.generation,
            owner,
            after,
            clears_marker: marked,
        })
    }

    fn cancel_queued_receipt(&mut self) {
        if let Some(n) = self.read_receipts.queued.take() {
            n.permit.revoke();
            self.take_queued_requests(
                |q| matches!(q, Request::ViewportReceipt(candidate) if candidate == &n),
            );
        }
    }
    pub(super) fn invalidate_receipt_context(&mut self) {
        self.cancel_queued_receipt();
        self.read_receipts.proof = None;
        if self.read_receipts.scope.take().is_some() {
            self.events
                .push_back(Event::ReadReceipts(E::Context { scope: None }));
        }
    }
    pub(super) fn reconcile_receipt_context(&mut self) {
        let proof = self.receipt_proof();
        if proof == self.read_receipts.proof {
            return;
        }
        self.cancel_queued_receipt();
        self.read_receipts.proof = proof;
        let scope = proof.and_then(|p| {
            self.read_receipts.epoch = self.read_receipts.epoch.checked_add(1)?;
            Some(Scope {
                epoch: self.read_receipts.epoch,
                chat_id: p.chat_id,
                after_message_id: p.after,
                clears_marker: p.clears_marker,
            })
        });
        self.read_receipts.scope = scope;
        self.events
            .push_back(Event::ReadReceipts(E::Context { scope }));
    }
    pub(super) fn receipt_opened(&mut self, chat: i64, g: u64, ok: bool) {
        if (chat, g) == (self.view.chat, self.view.generation) {
            self.read_receipts.opened = ok.then_some((chat, g));
            if ok {
                let current = (chat, g);
                if self
                    .read_receipts
                    .manual_unread
                    .is_some_and(|h| (h.chat, h.view) != current)
                {
                    self.read_receipts.manual_unread = None;
                }
                if self.read_receipts.marker_dispatched != Some(current) {
                    self.read_receipts.marker_dispatched = None;
                }
            }
        }
    }
    /// Only an accepted, exactly reviewed native organization action may
    /// preserve the deliberate user marker within this one actual view.
    pub(super) fn receipt_manual_mark(&mut self, chat: i64, view: u64, unread: bool) {
        if (chat, view) != (self.view.chat, self.view.generation) || !self.ready_for_actions() {
            return;
        }
        if unread {
            let observed_mark = self
                .chats
                .get(&chat)
                .is_some_and(|c| c.marked_unread == Some(true));
            self.read_receipts.manual_unread = Some(ManualUnreadHold {
                chat,
                view,
                observed_mark,
            });
        } else {
            // The user explicitly marked this same chat read.
            self.read_receipts.manual_unread = None;
        }
        self.invalidate_receipt_context();
    }
    pub(super) fn receipt_marker_update(&mut self, chat: i64, value: Option<&Value>) {
        let Some(marked) = value.and_then(Value::as_bool) else {
            return;
        };
        if let Some(h) = self
            .read_receipts
            .manual_unread
            .as_mut()
            .filter(|h| h.chat == chat)
        {
            if marked {
                h.observed_mark = true;
            } else if h.observed_mark {
                // Clear only after observing native true followed by false;
                // a stale false snapshot before the acknowledged marker lands
                // cannot release the user's same-view hold.
                self.read_receipts.manual_unread = None;
            }
        }
        if !marked
            && self
                .read_receipts
                .marker_dispatched
                .is_some_and(|(id, _)| id == chat)
        {
            self.read_receipts.marker_dispatched = None;
        }
    }
    pub(super) fn receipt_watermark(&mut self, chat: i64, value: Option<&Value>) {
        let Some(value) = value else {
            self.read_receipts.inbox.remove(&chat);
            return;
        };
        let id = value.as_i64().or_else(|| value.as_str()?.parse().ok());
        if let Some(id) = id.filter(|id| *id == 0 || rr::server_message_id(*id)) {
            if self.read_receipts.inbox.len() < MAX_CHATS
                || self.read_receipts.inbox.contains_key(&chat)
            {
                self.read_receipts.inbox.insert(chat, id);
            }
        } else {
            self.read_receipts.inbox.remove(&chat);
        }
    }
    pub(super) fn receipt_connection(&mut self, connected: bool) {
        if self.read_receipts.connected != connected {
            self.invalidate_receipt_context();
            self.read_receipts.connected = connected;
        }
    }
    pub(super) fn receipt_identity(&mut self, own: i64) {
        let current = (1..(1i64 << 53)).contains(&own).then_some(own);
        if self
            .read_receipts
            .identity
            .is_some_and(|id| Some(id) != current)
        {
            self.reset_read_receipts(true);
        }
        if let Some(owner) = current {
            if self
                .read_receipts
                .known_owner
                .is_some_and(|saved| saved != owner)
            {
                self.read_receipts.identity_quarantined = true;
                self.invalidate_receipt_context();
            } else {
                self.read_receipts.known_owner = Some(owner);
            }
        }
        self.read_receipts.identity = current;
    }
    pub(super) fn reset_read_receipts(&mut self, clear_identity: bool) {
        self.reset_content_context();
        let notify = self.read_receipts.scope.is_some() || self.read_receipts.inflight.is_some();
        self.invalidate_receipt_context();
        let epoch = self.read_receipts.epoch;
        let connected = self.read_receipts.connected;
        // A freshly observed my_id during preauthorization stays valid through
        // subsequent login stages. Leaving Ready or closing a session requires
        // a new authoritative identity observation, never inferred ownership.
        let identity = if clear_identity {
            None
        } else {
            self.read_receipts.identity
        };
        self.read_receipts = ReadReceipts {
            epoch,
            connected,
            identity,
            known_owner: self.read_receipts.known_owner,
            identity_quarantined: self.read_receipts.identity_quarantined,
            ..Default::default()
        };
        if notify {
            self.events.push_back(Event::ReadReceipts(E::Reset));
        }
    }

    pub(super) fn receipt_reply(&mut self, native: NativeReceipt, raw: &Value) {
        if self.read_receipts.inflight.as_ref() != Some(&native) {
            return;
        }
        self.read_receipts.inflight = None;
        if kind(raw) != "ok" {
            self.events.push_back(Event::ReadReceipts(E::AttemptFailed));
        }
        self.reconcile_receipt_context();
    }
    /// Only the transport calls this immediately before api.send. Existing
    /// explicitly reviewed MarkRead is a distinct Request owner and unchanged.
    pub(super) fn reject_mixed_ordinary_receipt(&mut self, raw: &Value) {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return;
        };
        let Some(Request::ViewportReceipt(n)) = self.pending.get(&tag) else {
            return;
        };
        if self.read_receipts.queued.as_ref() == Some(n) {
            n.permit.revoke();
            self.read_receipts.queued = None;
            self.pending.remove(&tag);
        }
    }
    pub(crate) fn allow_native_receipt_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        // A sponsored owner must have been prevalidated by its separate
        // physical guard. This bridge cannot authorize a raw ad ID or consume
        // the ordinary read watermark, and its claim is single-use.
        if tag
            .and_then(|tag| self.pending.get(&tag))
            .is_some_and(|q| matches!(q, Request::SponsoredView(..)))
        {
            return self.complete_sponsored_view_dispatch(raw, now);
        }
        if kind(raw) != "viewMessages" {
            if tag
                .and_then(|tag| self.pending.get(&tag))
                .is_some_and(|q| matches!(q, Request::ViewportReceipt(..)))
            {
                self.reject_mixed_ordinary_receipt(raw);
                return false;
            }
            return true;
        }
        if raw["message_ids"].as_array().is_some_and(|ids| {
            ids.iter()
                .filter_map(Value::as_i64)
                .any(crate::sponsored::is_sponsored_id)
        }) {
            self.reject_mixed_ordinary_receipt(raw);
            return false;
        }
        let Some(tag) = tag else {
            return false;
        };
        let native = match self.pending.get(&tag) {
            Some(Request::OrganizationChange {
                action: crate::ChatOrganizationAction::MarkRead,
                ..
            }) => return true,
            Some(Request::ViewportReceipt(n)) => n.clone(),
            _ => return false,
        };
        if self.read_receipts.inflight.as_ref() == Some(&native) {
            // A duplicated dispatch cannot consume the original reply owner.
            return false;
        }
        let usable = self.read_receipts.queued.as_ref() == Some(&native)
            && self.read_receipts.scope == Some(native.scope)
            && self.read_receipts.proof == self.receipt_proof()
            && self.receipt_row_valid(native.scope, native.message_id, native.stamp)
            && native.message_id > native.scope.after_message_id
            && raw["chat_id"].as_i64() == Some(native.scope.chat_id)
            && raw["message_ids"] == json!([native.message_id])
            && kind(&raw["source"]) == "messageSourceChatHistory"
            && raw["force_read"] == false
            && (self.read_receipts.dispatched.len() < MAX_CHATS
                || self
                    .read_receipts
                    .dispatched
                    .contains_key(&native.scope.chat_id));
        if self.read_receipts.queued.as_ref() == Some(&native) {
            self.read_receipts.queued = None;
        }
        if !usable || !native.permit.claim(Instant::now().max(now)) {
            native.permit.revoke();
            self.pending.remove(&tag);
            return false;
        }
        self.read_receipts
            .dispatched
            .entry(native.scope.chat_id)
            .and_modify(|floor| *floor = (*floor).max(native.message_id))
            .or_insert(native.message_id);
        if native.scope.clears_marker {
            self.read_receipts.marker_dispatched =
                Some((native.scope.chat_id, self.view.generation));
        }
        self.read_receipts.inflight = Some(native);
        // The dispatched floor is a deduplication guard only. TDLib's real
        // updateChatReadInbox remains the sole authority for unread counts.
        self.reconcile_receipt_context();
        true
    }
}
