//! Native typing leases are ephemeral. No automatic renewals or message text.
use super::{AuthStage, Event, Request, State, kind, number};
use crate::typing::{Activity, Command, Event as T, NORMAL_GENERATION, Permit, Sender};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MIN_INTERVAL: Duration = Duration::from_secs(4);
// TDLib's DialogActionManager expires inactivity at 5.5 seconds. A local
// lease backup may only cancel (never renew) if the UI disappears.
const LEASE_TIMEOUT: Duration = Duration::from_millis(5500);

#[derive(Default)]
pub(super) struct TypingState {
    own: i64,
    known_owner: Option<i64>,
    identity_quarantined: bool,
    connected: bool,
    connection_epoch: u64,
    high_lease: u64,
    next_request: u64,
    active: Option<Lease>,
    incoming_chat: Option<i64>,
    last_budget: Option<Instant>,
    last_dispatched: Option<Instant>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    chat: i64,
    id: u64,
    generation: u64,
    connection: u64,
}
struct Lease {
    owner: Owner,
    permit: Permit,
    last: Instant,
    request: u64,
    /// True only after a checked positive reaches the transport boundary.
    sent: bool,
}
#[derive(Clone, Copy)]
pub(super) struct NativeTyping {
    owner: Owner,
    serial: u64,
    positive: bool,
}
impl State {
    pub(super) fn typing_command(&mut self, command: Command) {
        match command {
            Command::Pulse {
                generation,
                chat_id,
                lease,
                connection,
                permit,
            } => self.typing_pulse(
                generation,
                chat_id,
                lease,
                connection,
                permit,
                Instant::now(),
            ),
            Command::Stop {
                generation,
                chat_id,
                lease,
            } => {
                if self.typing.active.as_ref().is_some_and(|a| {
                    a.owner.generation == generation
                        && a.owner.chat == chat_id
                        && a.owner.id == lease
                }) {
                    self.stop_typing();
                }
            }
        }
    }
    fn incoming_typing_allowed(&self, chat: i64) -> bool {
        self.ready_for_actions()
            && !self.profile_identity_blocked()
            && !self.typing.identity_quarantined
            && self.typing.own > 0
            && self.access.known_own_user() == Some(self.typing.own)
            && self.access.is_own_user(self.typing.own)
            && self.typing.connected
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
            && !self.contact_cards.blocks_typing(chat)
            && !self.locations.active_review()
            && !self.locations.busy(chat)
            && !self.video_upload.blocks_typing(chat)
            && !self.album_upload.blocks_typing(chat)
            && !self.stickers.active()
            && !self.stickers.busy(chat)
            && !self.text_delivery.blocks_typing(chat)
            && !self.text_edit.busy(chat)
            && !self.voice_record.blocks_typing(chat)
            && !self.forwarding.blocks_typing()
            && !self.reactions.export_scope_blocked()
            && !self.polls.blocks_typing(chat)
            && self.view.chat == chat
            && self.access.typing_scope(chat)
    }
    fn typing_allowed(&self, chat: i64) -> bool {
        !self.locations.busy(chat)
            && !self.cache_removal.busy_in(chat)
            && self.incoming_typing_allowed(chat)
            && self.access.can_send(chat) == Some(true)
    }
    pub(super) fn typing_pulse(
        &mut self,
        generation: u64,
        chat: i64,
        id: u64,
        connection: u64,
        permit: Permit,
        now: Instant,
    ) {
        if generation != NORMAL_GENERATION || connection != self.typing.connection_epoch || id == 0
        {
            permit.revoke();
            return;
        }
        let owner = Owner {
            chat,
            id,
            generation,
            connection,
        };
        let continuing = self
            .typing
            .active
            .as_ref()
            .is_some_and(|a| a.owner == owner && a.permit == permit);
        if !permit.is_allowed() || !self.typing_allowed(chat) {
            if continuing {
                self.stop_typing();
            }
            self.typing.high_lease = self.typing.high_lease.max(id);
            permit.revoke();
            return;
        }
        if continuing {
            if self
                .typing
                .active
                .as_ref()
                .is_some_and(|a| now.saturating_duration_since(a.last) < MIN_INTERVAL)
            {
                return;
            }
        } else {
            if id <= self.typing.high_lease {
                permit.revoke();
                return;
            }
            self.stop_typing();
            self.typing.high_lease = id;
            self.typing.active = Some(Lease {
                owner,
                permit,
                last: now,
                request: 0,
                sent: false,
            });
        }
        // The budget survives lease switches and queue cancellations.
        if self
            .typing
            .last_budget
            .is_some_and(|last| now.saturating_duration_since(last) < MIN_INTERVAL)
        {
            return;
        }
        self.typing.last_budget = Some(now);
        self.typing.next_request = self.typing.next_request.wrapping_add(1);
        let serial = self.typing.next_request;
        // If a refresh is still queued, keep only this latest committed edit.
        self.take_queued_requests(
            |r| matches!(r,Request::TypingAction(n) if n.owner==owner && n.positive),
        );
        if let Some(a) = self.typing.active.as_mut() {
            a.last = now;
            a.request = serial;
        }
        self.request(Request::TypingAction(NativeTyping{owner,serial,positive:true}),
            json!({"@type":"sendChatAction","chat_id":chat,"topic_id":null,"business_connection_id":"","action":{"@type":"chatActionTyping"}}));
    }
    /// Only the transport invokes this, immediately before the native send.
    /// A queued request is not a dispatched lease. Validate again after any
    /// commands and rights/auth updates read since the edit.
    pub(crate) fn allow_native_typing_dispatch(&mut self, v: &Value, now: Instant) -> bool {
        if kind(v) != "sendChatAction" {
            return true;
        }
        let Some(tag) = v["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::TypingAction(n)) = self.pending.get(&tag) else {
            return false;
        };
        let n = *n;
        let exact = number(&v["chat_id"]) == n.owner.chat
            && v.get("topic_id").is_some_and(Value::is_null)
            && v["business_connection_id"] == ""
            && if n.positive {
                kind(&v["action"]) == "chatActionTyping"
            } else {
                v.get("action").is_some_and(Value::is_null)
            };
        if !n.positive {
            let allowed = exact
                && self.auth == AuthStage::Ready
                && self.typing.connected
                && n.owner.connection == self.typing.connection_epoch;
            if !allowed {
                self.pending.remove(&tag);
            }
            return allowed;
        }
        let latest = self
            .typing
            .active
            .as_ref()
            .is_some_and(|a| a.owner == n.owner && a.request == n.serial);
        let usable = latest
            && exact
            && self.typing.active.as_ref().is_some_and(|a| {
                a.permit.is_allowed() && now.saturating_duration_since(a.last) < LEASE_TIMEOUT
            })
            && self.typing_allowed(n.owner.chat)
            && self.typing.connection_epoch == n.owner.connection;
        if !usable {
            self.pending.remove(&tag);
            if latest {
                self.stop_typing();
            }
            return false;
        }
        if self
            .typing
            .last_dispatched
            .is_some_and(|last| now.saturating_duration_since(last) < MIN_INTERVAL)
        {
            self.pending.remove(&tag);
            return false;
        }
        self.typing.last_dispatched = Some(now);
        self.typing.last_budget = Some(now);
        self.typing.active.as_mut().unwrap().sent = true;
        true
    }
    pub(super) fn typing_result(&mut self, n: NativeTyping, v: &Value) {
        // A native Ok may mean TDLib skipped the action.
        if n.positive
            && kind(v) != "ok"
            && self
                .typing
                .active
                .as_ref()
                .is_some_and(|a| a.owner == n.owner && a.request == n.serial)
        {
            self.stop_typing();
        }
    }
    pub(crate) fn stop_typing(&mut self) {
        if let Some(a) = self.typing.active.take() {
            a.permit.revoke();
            self.take_queued_requests(
                |r| matches!(r,Request::TypingAction(n) if n.positive && n.owner==a.owner),
            );
            if a.sent
                && self.typing.connected
                && self.auth == AuthStage::Ready
                && a.owner.connection == self.typing.connection_epoch
            {
                self.typing.next_request = self.typing.next_request.wrapping_add(1);
                self.request(Request::TypingAction(NativeTyping{owner:a.owner,serial:self.typing.next_request,positive:false}),
                    json!({"@type":"sendChatAction","chat_id":a.owner.chat,"topic_id":null,"business_connection_id":"","action":null}));
            }
        }
    }
    pub(crate) fn discard_queued_typing(&mut self) {
        self.take_queued_requests(|r| matches!(r, Request::TypingAction(_)));
    }
    pub(super) fn clear_incoming_typing(&mut self) {
        if self.typing.incoming_chat.take().is_some() {
            self.events.push_back(Event::Typing(T::Clear));
        }
    }
    pub(super) fn reset_typing(&mut self) {
        self.stop_typing();
        self.clear_incoming_typing();
    }
    pub(crate) fn tick_typing(&mut self, now: Instant) {
        self.tick_text_edit(now);
        self.tick_contact_cards(now);
        self.tick_location(now);
        self.tick_cache(now);
        if self
            .typing
            .incoming_chat
            .is_some_and(|chat| !self.incoming_typing_allowed(chat))
        {
            self.clear_incoming_typing();
        }
        if self.typing.active.as_ref().is_some_and(|a| {
            !a.permit.is_allowed()
                || !self.typing_allowed(a.owner.chat)
                || now.saturating_duration_since(a.last) >= LEASE_TIMEOUT
        }) {
            self.stop_typing();
        }
    }
    fn advance_typing_connection(&mut self) {
        // Never let a command from a previous connection become a start
        // after reconnect—even if it was still waiting in the UI mailbox.
        if let Some(a) = self.typing.active.take() {
            a.permit.revoke();
        }
        self.discard_queued_typing();
        self.typing.connection_epoch = self.typing.connection_epoch.wrapping_add(1);
        self.clear_incoming_typing();
        self.events.push_back(Event::Typing(T::Connection {
            generation: self.typing.connection_epoch,
            connected: self.typing.connected,
        }));
    }
    pub(super) fn observe_typing_identity(&mut self, own: i64) {
        let own = if (1..(1i64 << 53)).contains(&own) {
            own
        } else {
            0
        };
        let previous = self.typing.own;
        self.typing.own = own;
        if own > 0 {
            if self.typing.known_owner.is_some_and(|saved| saved != own) {
                // Different positive account identity in this worker: no
                // old cancellation or new lease under a different account.
                self.typing.identity_quarantined = true;
            } else {
                self.typing.known_owner = Some(own);
            }
        }
        if previous > 0 && previous != own || self.typing.identity_quarantined {
            self.events.push_back(Event::Typing(T::Reset));
            self.advance_typing_connection();
        }
    }
    pub(super) fn typing_connection(&mut self, connected: bool) {
        if self.typing.connected != connected {
            self.typing.connected = connected;
            self.advance_typing_connection();
        }
    }
    pub(super) fn typing_ready(&mut self) {
        // A connection may exist before account authorization. Emit a fresh
        // scope marker after Ready. Only a deliberate committed edit can
        // create a normal typing lease, never the connection itself.
        self.advance_typing_connection();
    }
    #[cfg(test)]
    pub(super) fn typing_connection_epoch(&self) -> u64 {
        self.typing.connection_epoch
    }
    pub(super) fn typing_update(&mut self, v: &Value) {
        let chat = number(&v["chat_id"]);
        if !self.incoming_typing_allowed(chat) {
            return;
        }
        let s = &v["sender_id"];
        let (sender, name) = match kind(s) {
            "messageSenderUser" => {
                let id = number(&s["user_id"]);
                if id <= 0 || self.access.is_own_user(id) {
                    return;
                }
                (Sender::User(id), self.names.get(&id).cloned())
            }
            "messageSenderChat" => {
                let id = number(&s["chat_id"]);
                if id == 0 {
                    return;
                }
                (
                    Sender::Chat(id),
                    self.chats.get(&id).map(|c| c.title.clone()),
                )
            }
            _ => return,
        };
        if self
            .access
            .private_user(chat)
            .is_some_and(|peer| sender != Sender::User(peer))
        {
            return;
        }
        self.typing.incoming_chat = Some(chat);
        // TDLib duplicates a thread action into its parent chat. A subsequent
        // explicit topic update removes the sender's ordinary projection.
        let activity = if !v.get("topic_id").is_some_and(Value::is_null) {
            None
        } else {
            match kind(&v["action"]) {
                "chatActionTyping" => Some(Activity::Typing),
                "chatActionRecordingVoiceNote" => Some(Activity::RecordingVoice),
                "chatActionRecordingVideo" => Some(Activity::RecordingVideo),
                "chatActionRecordingVideoNote" => Some(Activity::RecordingVideoNote),
                "chatActionUploadingPhoto" => Some(Activity::UploadingPhoto),
                "chatActionUploadingVideo" => Some(Activity::UploadingVideo),
                "chatActionUploadingVoiceNote" => Some(Activity::UploadingVoice),
                "chatActionUploadingVideoNote" => Some(Activity::UploadingVideoNote),
                "chatActionUploadingDocument" => Some(Activity::UploadingDocument),
                "chatActionChoosingSticker" => Some(Activity::ChoosingSticker),
                _ => None,
            }
        };
        // Native updateChatAction contains no expiration time. TDLib itself
        // emits the cancel when the sender stops; identical repeated actions
        // extend its timer without emitting another update.
        let name = name
            .filter(|n| !n.trim().is_empty())
            .map(|n| {
                n.chars()
                    .filter(|c| !c.is_control() && !matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
                    .take(80)
                    .collect::<String>()
            })
            .filter(|n| !n.trim().is_empty());
        self.events.push_back(Event::Typing(T::Activity {
            chat_id: chat,
            sender,
            name,
            activity,
        }));
    }
}
