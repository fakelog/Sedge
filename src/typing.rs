//! Typing status shares no draft content. Only committed input edits can start
//! a bounded lease; the timer only cancels, never sends a heartbeat.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{input::InputEditsEvent, *},
    *,
};
use std::time::{Duration, Instant};
use telegram_core::{
    Command,
    typing::{Activity, Command as C, Event, NORMAL_GENERATION, Permit, Sender},
};

const MIN_INTERVAL: Duration = Duration::from_secs(4);
const IDLE: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
struct Burst {
    chat: i64,
    lease: u64,
    generation: u64,
    last_pulse: Instant,
    revision: u64,
}
// The UI owns revocation, even when a bounded command channel cannot accept Stop.
struct UiLease(Permit);
impl Drop for UiLease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
struct Incoming {
    chat: i64,
    sender: Sender,
    name: Option<String>,
    activity: Activity,
}
#[derive(Default)]
pub(crate) struct Typing {
    connection_epoch: u64,
    connected: bool,
    next_lease: u64,
    burst: Option<Burst>,
    permit: Option<UiLease>,
    idle: Option<Task<()>>,
    saw_preedit: bool,
    incoming: Vec<Incoming>,
}
impl Typing {
    pub(crate) fn clear_incoming(&mut self) {
        self.incoming.clear();
    }
    fn observe(&mut self, event: Event, chat: Option<i64>) {
        match event {
            Event::Connection { .. } | Event::Reset => {}
            Event::Clear => self.clear_incoming(),
            Event::Activity {
                chat_id,
                sender,
                name,
                activity,
            } if chat == Some(chat_id) => {
                self.incoming
                    .retain(|a| a.chat != chat_id || a.sender != sender);
                if let Some(activity) = activity {
                    if self.incoming.len() == 16 {
                        self.incoming.remove(0);
                    }
                    self.incoming.push(Incoming {
                        chat: chat_id,
                        sender,
                        name,
                        activity,
                    });
                }
            }
            _ => {}
        }
    }
    pub(crate) fn label(&self, chat: i64) -> Option<String> {
        let a = self.incoming.iter().rev().find(|a| a.chat == chat)?;
        let activity = match a.activity {
            Activity::Typing => "typing",
            Activity::RecordingVoice => "recording a voice message",
            Activity::RecordingVideo => "recording video",
            Activity::RecordingVideoNote => "recording a video message",
            Activity::UploadingPhoto => "uploading a photo",
            Activity::UploadingVideo => "uploading video",
            Activity::UploadingVoice => "uploading a voice message",
            Activity::UploadingVideoNote => "uploading a video message",
            Activity::UploadingDocument => "uploading a file",
            Activity::ChoosingSticker => "choosing a sticker",
        };
        let count = self
            .incoming
            .iter()
            .filter(|b| b.chat == chat && b.activity == a.activity)
            .count();
        let name = a
            .name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("A participant");
        Some(if count == 1 {
            format!("{name} is {activity}…")
        } else {
            if count == 2 {
                format!("{name} and one other are {activity}…")
            } else {
                format!("{name} and {} others are {activity}…", count - 1)
            }
        })
    }
}

impl Desktop {
    fn typing_visible_chat(&self, w: &mut Window, cx: &mut App) -> Option<i64> {
        let chat = self.conversation.chat_id?;
        (self.workspace_ready()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && (!Self::narrow(w) || !self.show_inbox)
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !self.contacts.export_scope_blocked()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.active()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.poll_creation.modal_active()
            && !self.poll_creation.submitted_in(chat)
            && !self.poll_stop.blocks_typing(chat)
            && !self.quote_ui.busy_in(chat)
            && !self.poll_voters_ui.active()
            && !self.folder_ui.modal_active()
            && !self.text_delivery.blocks_typing(chat)
            && !self.voice_recorder.modal_active()
            && !self.voice_recorder.sending(chat)
            && !self.exports.busy()
            && !self.audio_player.export_scope_blocked()
            && !self.video_viewer.active()
            && !self.forwarding.active()
            && !self.reactions.active()
            && self.photo_viewer.available()
            && !self.attachments.blocks_typing(chat)
            && !self.polls.blocks_typing(chat)
            && self.discovery.search.is_none())
        .then_some(chat)
    }
    fn typing_eligible(&self, w: &mut Window, cx: &mut App) -> Option<i64> {
        let chat = self.typing_visible_chat(w, cx)?;
        let input = self.composer.read(cx);
        (self.typing.connected
            && self.typing.connection_epoch > 0
            && self.connection.as_deref() == Some("Connected")
            && w.is_window_active()
            && w.visibility().is_visible()
            && input.focus_handle(cx).is_focused(w)
            && !input.is_composing()
            && !input.value().trim().is_empty()
            && !self.message_tools.intents.contains_key(&chat)
            && !self.conversation.is_sending(chat)
            && self.inbox.read(cx).delegate().can_send(chat) == Some(true)
            && self.inbox.read(cx).delegate().forum_available(chat) == Some(false))
        .then_some(chat)
    }
    pub(crate) fn stop_outgoing_typing(&mut self) {
        self.typing.idle = None;
        self.typing.permit.take();
        if let Some(b) = self.typing.burst.take() {
            if let Some(tx) = self.commands.as_ref() {
                // Ephemeral best-effort cancellation does not create an
                // unrelated chat error or retry a stale target.
                let _ = tx.try_send(Command::Typing(C::Stop {
                    generation: b.generation,
                    chat_id: b.chat,
                    lease: b.lease,
                }));
            }
        }
    }
    pub(crate) fn reset_typing(&mut self) {
        self.stop_outgoing_typing();
        let next_lease = self.typing.next_lease;
        self.typing = Typing {
            next_lease,
            ..Default::default()
        };
    }
    pub(crate) fn reconcile_typing(&mut self, w: &mut Window, cx: &mut App) {
        if self.typing_visible_chat(w, cx).is_none() {
            self.typing.clear_incoming();
        }
        if self.typing.burst.is_some_and(|b| {
            self.typing_eligible(w, cx) != Some(b.chat)
                || self
                    .typing
                    .permit
                    .as_ref()
                    .is_none_or(|p| !p.0.is_allowed())
        }) {
            self.stop_outgoing_typing();
        }
    }
    pub(crate) fn typing_preedit(&mut self) {
        self.typing.saw_preedit = true;
        self.stop_outgoing_typing();
    }
    pub(crate) fn receive_typing(&mut self, event: Event, w: &mut Window, cx: &mut App) {
        if matches!(&event, Event::Reset) {
            self.reset_typing();
            return;
        }
        // Worker generation marks an actual connection/auth boundary, not an
        // inference from the localized connection label.
        if let Event::Connection {
            generation,
            connected,
        } = event
        {
            if self.workspace_ready() && generation > self.typing.connection_epoch {
                self.stop_outgoing_typing();
                self.typing.connection_epoch = generation;
                self.typing.connected = connected;
                self.typing.clear_incoming();
            }
            return;
        }
        if self.workspace_ready() {
            let chat = self.typing_visible_chat(w, cx).filter(|id| {
                self.typing.connected
                    && self.inbox.read(cx).delegate().forum_available(*id) == Some(false)
            });
            self.typing.observe(event, chat);
        } else {
            self.typing.clear_incoming();
        }
        if !w.is_window_active() {
            self.stop_outgoing_typing();
        }
    }
    pub(crate) fn composer_typing_edit(
        &mut self,
        event: &InputEditsEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composing = self.composer.read(cx).is_composing();
        if composing || self.typing.saw_preedit {
            self.typing.saw_preedit = composing;
            self.stop_outgoing_typing();
            return;
        }
        let Some((_, after)) = event.edits().last() else {
            return;
        };
        if after.to_string() != self.composer.read(cx).value().as_ref() {
            return;
        }
        let Some(chat) = self.typing_eligible(w, cx) else {
            self.stop_outgoing_typing();
            return;
        };
        let now = Instant::now();
        if self.typing.burst.is_some_and(|b| {
            b.chat != chat
                || b.generation != NORMAL_GENERATION
                || self
                    .typing
                    .permit
                    .as_ref()
                    .is_none_or(|p| !p.0.is_allowed())
        }) {
            self.stop_outgoing_typing();
        }
        let first = self.typing.burst.is_none();
        let pulse = first
            || self
                .typing
                .burst
                .is_some_and(|b| now.saturating_duration_since(b.last_pulse) >= MIN_INTERVAL);
        if first {
            let Some(lease) = self.typing.next_lease.checked_add(1) else {
                return;
            };
            self.typing.next_lease = lease;
            self.typing.permit = Some(UiLease(Permit::new()));
            self.typing.burst = Some(Burst {
                chat,
                lease: self.typing.next_lease,
                generation: NORMAL_GENERATION,
                last_pulse: now,
                revision: 0,
            });
        }
        let b = self.typing.burst.as_mut().unwrap();
        b.revision = b.revision.wrapping_add(1);
        if pulse {
            b.last_pulse = now;
        }
        let b = *b;
        if pulse
            && self.commands.as_ref().is_none_or(|tx| {
                tx.try_send(Command::Typing(C::Pulse {
                    generation: b.generation,
                    chat_id: chat,
                    lease: b.lease,
                    connection: self.typing.connection_epoch,
                    permit: self.typing.permit.as_ref().unwrap().0.clone(),
                }))
                .is_err()
            })
        {
            self.stop_outgoing_typing();
            return;
        }
        // Replace the previous idle task. No queue of per-keystroke timers;
        // even an already scheduled stale callback must match the exact lease.
        let timer = cx.background_executor().timer(IDLE);
        let epoch = self.session_id();
        self.typing.idle = Some(cx.spawn_in(w, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, _, cx| {
                if this.session_id() == epoch
                    && this.typing.burst.is_some_and(|current| {
                        current.lease == b.lease
                            && current.generation == b.generation
                            && current.revision == b.revision
                            && current.chat == b.chat
                    })
                {
                    this.stop_outgoing_typing();
                    cx.notify();
                }
            });
        }));
    }
    pub(crate) fn typing_settings_row(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex().gap_1()
            .child(div().id("typing-status-info").test_support().font_semibold().child("Typing status"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Telegram shows typing activity during deliberate edits in a conversation. Draft text is never included, and restoring a saved draft does not announce typing."))
            .into_any_element()
    }
}
