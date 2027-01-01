//! Scoped inline local audio. Production uses only the real audio worker;
//! UI tests may inject a bounded simulated provider without opening speakers.
use crate::{attachments::MediaTarget, desktop::Desktop};
use async_channel::Sender;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{ActiveTheme, button::*, *},
    *,
};
use telegram_core::{
    AuthStage, Command, Message,
    audio::{
        self, Playback, PlaybackCommand as C, PlaybackEvent as E, PlaybackPhase as Phase,
        PlaybackSnapshot,
    },
    content_open::{
        Binding, Command as ContentCommand, Event as ContentEvent, Scope as ContentScope,
        Target as ContentTarget,
    },
    media::{LocalMedia, M4aPreview, MediaKind},
    video_content::{Binding as VideoBinding, Source as VideoSource},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioFormat {
    Opus,
    M4a(M4aPreview),
}
impl AudioFormat {
    fn play_label(self) -> &'static str {
        match self {
            Self::Opus => "Play Ogg Opus",
            Self::M4a(_) => "Play M4A",
        }
    }
}
fn audio_format(m: &Message, t: MediaTarget) -> Option<AudioFormat> {
    let a = m.media.as_ref()?;
    match a.kind {
        MediaKind::VoiceNote => Some(AudioFormat::Opus),
        MediaKind::Audio
            if matches!(
                a.mime_type.as_str(),
                "audio/ogg" | "audio/opus" | "application/ogg"
            ) =>
        {
            Some(AudioFormat::Opus)
        }
        MediaKind::Audio if !m.outgoing && !m.channel_post && audio::m4a_available() => a
            .m4a_preview()
            .filter(|p| p.matches_message(t.chat, t.message, t.file))
            .map(AudioFormat::M4a),
        _ => None,
    }
}
struct LocalAudio {
    serial: u64,
    session: u64,
    target: MediaTarget,
    proof: LocalMedia,
    kind: MediaKind,
    format: AudioFormat,
    commands: Option<Sender<C>>,
    state: Option<PlaybackSnapshot>,
    error: Option<String>,
    stopping: bool,
    listening: Option<Binding>,
    listen_error: bool,
}
#[derive(Default)]
pub(crate) struct AudioPlayer {
    sequence: u64,
    current: Option<LocalAudio>,
    content_scope: Option<ContentScope>,
    #[cfg(all(test, feature = "ui-tests", target_os = "linux"))]
    test_null_audio: bool,
    #[cfg(all(test, feature = "ui-tests"))]
    test_provider: Option<std::rc::Rc<dyn Fn(LocalMedia, i32) -> Result<Playback, String>>>,
}
impl AudioPlayer {
    pub(crate) fn export_scope_blocked(&self) -> bool {
        self.current.as_ref().is_some_and(|v| v.commands.is_some())
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn set_test_provider(
        &mut self,
        f: impl Fn(LocalMedia, i32) -> Result<Playback, String> + 'static,
    ) {
        self.test_provider = Some(std::rc::Rc::new(f));
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn has_session(&self) -> bool {
        self.current.is_some()
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn phase(&self) -> Option<Phase> {
        self.current.as_ref()?.state.map(|s| s.phase)
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn error(&self) -> Option<&str> {
        self.current.as_ref()?.error.as_deref()
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn position(&self) -> Option<u64> {
        self.current.as_ref()?.state.map(|s| s.position_frames)
    }
    #[cfg(all(test, feature = "ui-tests", target_os = "linux"))]
    pub(crate) fn use_test_null_audio(&mut self) {
        self.test_null_audio = true;
    }
    fn backend(
        &self,
        proof: LocalMedia,
        file: i32,
        format: AudioFormat,
        binding: Option<Binding>,
    ) -> Result<Playback, String> {
        #[cfg(all(test, feature = "ui-tests"))]
        if let Some(provider) = &self.test_provider {
            return provider(proof, file);
        }
        if let AudioFormat::M4a(preview) = format {
            if let Some(binding) = binding {
                binding.revoke();
                return Err("Ordinary M4A cannot mark a voice message listened.".into());
            }
            return audio::start_m4a(proof, preview);
        }
        if let Some(binding) = binding {
            #[cfg(all(test, feature = "ui-tests", target_os = "linux"))]
            if self.test_null_audio {
                return audio::start_received_voice_null(proof, binding);
            }
            return audio::start_received_voice(proof, binding);
        }
        audio::start(proof, file)
    }
    fn occupied(&self, target: MediaTarget) -> bool {
        self.current
            .as_ref()
            .is_some_and(|v| v.target != target && v.commands.is_some())
    }
}
fn audio_available(m: &Message, t: MediaTarget) -> bool {
    m.chat_id == t.chat
        && m.id == t.message
        && m.local_media.is_some()
        && audio_format(m, t).is_some()
        && m.media.as_ref().is_some_and(|a| {
            matches!(a.kind, MediaKind::Audio | MediaKind::VoiceNote)
                && a.can_save()
                && !a.spoiler
                && a.file().id == t.file
                && a.file().download_completed
        })
}
fn revoke_listening(v: &mut LocalAudio) {
    if let Some(binding) = v.listening.take() {
        binding.revoke();
    }
}
fn close_worker(v: &mut LocalAudio) {
    revoke_listening(v);
    if let Some(commands) = v.commands.take() {
        let _ = commands.try_send(C::Stop);
        commands.close();
    }
}
impl Desktop {
    fn audio_message(&self, t: MediaTarget) -> Option<&Message> {
        if self.stage != Some(AuthStage::Ready)
            || self.is_closing()
            || self.disconnecting
            || self.account.signout_pending
            || self.settings.visible()
            || self.poll_creation.modal_active()
            || self.voice_recorder.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
            || self.scoped_history_active()
            || self.discovery.search.is_some()
            || self.forwarding.active()
            || self.reactions.active()
            || self.edit_media_scope_busy(t.chat)
            || self.conversation.chat_id != Some(t.chat)
        {
            return None;
        }
        self.conversation
            .messages
            .iter()
            .find(|m| audio_available(m, t))
    }
    fn audio_window_available(&self, w: &mut Window, cx: &mut App) -> bool {
        !(Self::narrow(w) && self.show_inbox) && !w.has_active_dialog(cx) && !w.has_active_sheet(cx)
    }
    fn current_audio_matches(&self, v: &LocalAudio) -> bool {
        v.session == self.session_id()
            && self.audio_message(v.target).is_some_and(|m| {
                m.local_media.as_ref() == Some(&v.proof)
                    && m.media.as_ref().is_some_and(|a| a.kind == v.kind)
                    && audio_format(m, v.target) == Some(v.format)
            })
    }
    pub(crate) fn interrupt_content_open(&mut self) {
        if let Some(v) = self.audio_player.current.as_mut() {
            revoke_listening(v);
        }
        self.video_viewer.revoke_content_proof();
    }
    pub(crate) fn reset_content_open_ui(&mut self) {
        self.interrupt_content_open();
        self.audio_player.content_scope = None;
    }
    pub(crate) fn receive_content_open(&mut self, event: ContentEvent) {
        match event {
            ContentEvent::Context { scope } => {
                if self.audio_player.content_scope != scope {
                    self.interrupt_content_open();
                    self.audio_player.content_scope = scope;
                }
            }
            ContentEvent::Reset => self.reset_content_open_ui(),
            ContentEvent::AttemptFailed { binding } => {
                if let Some(v) = self
                    .audio_player
                    .current
                    .as_mut()
                    .filter(|v| v.listening.as_ref() == Some(&binding))
                {
                    v.listen_error = true;
                }
            }
            ContentEvent::VideoAttemptFailed { binding } => {
                self.video_viewer.content_attempt_failed(&binding);
            }
        }
    }
    fn content_listening_scope(
        &self,
        t: MediaTarget,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<(ContentScope, ContentTarget)> {
        let scope = self.audio_player.content_scope?;
        let target = ContentTarget::from_voice(self.audio_message(t)?)?;
        (scope.chat_id == t.chat
            && self.workspace_ready()
            && w.is_window_active()
            && w.visibility().is_visible()
            && self.audio_window_available(w, cx)
            && self.connection.as_deref() == Some("Connected")
            && self.discovery.location.is_none()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.conversation.loading
            && self.conversation.history_error.is_none()
            && !self.composer.read(cx).is_composing()
            && !self.voice_recorder.active_work()
            && !self.poll_creation.submitted_in(t.chat)
            && !self.poll_stop.blocks_typing(t.chat)
            && !self.polls.blocks_typing(t.chat)
            && !self.text_delivery.blocks_typing(t.chat)
            && !self.attachments.active_transfers()
            && !self.attachments.video_review_active()
            && !self.attachments.picker_in_progress()
            && !self.attachments.blocks_typing(t.chat)
            && !self.exports.busy()
            && !self.video_viewer.active()
            && self.photo_viewer.available()
            && self.inbox.read(cx).delegate().forum_available(t.chat) == Some(false))
        .then_some((scope, target))
    }
    // The actor's existing ordinary content context is shared by voice and
    // video notes. Unlike inline audio the note is inside its own modal:
    // the viewer additionally requires its actual focused panel and image.
    fn video_note_scope(&self, chat: i64, w: &mut Window, cx: &mut App) -> Option<ContentScope> {
        let scope = self.audio_player.content_scope?;
        (scope.chat_id == chat
            && self.conversation.chat_id == Some(chat)
            && self.workspace_ready()
            && w.is_window_active()
            && w.visibility().is_visible()
            && !(Self::narrow(w) && self.show_inbox)
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && self.connection.as_deref() == Some("Connected")
            && self.video_viewer.active()
            && !self.audio_player.export_scope_blocked()
            && self.discovery.location.is_none()
            && self.discovery.search.is_none()
            && !self.scoped_history_active()
            && !self.settings.visible()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.active()
            && !self.bot_keyboard.pending()
            && !self.edit_media_scope_busy(chat)
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.conversation.loading
            && self.conversation.history_error.is_none()
            && !self.composer.read(cx).is_composing()
            && !self.voice_recorder.active_work()
            && !self.poll_creation.modal_active()
            && !self.poll_creation.submitted_in(chat)
            && !self.poll_stop.modal_active()
            && !self.poll_stop.blocks_typing(chat)
            && !self.polls.blocks_typing(chat)
            && !self.text_delivery.modal_active()
            && !self.text_delivery.blocks_typing(chat)
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.attachments.active_transfers()
            && !self.attachments.video_review_active()
            && !self.attachments.picker_in_progress()
            && !self.attachments.sticker_picker_active()
            && !self.attachments.blocks_typing(chat)
            && !self.exports.busy()
            && self.photo_viewer.available()
            && self.inbox.read(cx).delegate().forum_available(chat) == Some(false))
        .then_some(scope)
    }
    pub(crate) fn video_note_binding(
        &self,
        message: &Message,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<VideoBinding> {
        let source = VideoSource::from_message(message)?;
        let scope = self.video_note_scope(source.target().chat_id, w, cx)?;
        VideoBinding::new(scope, source)
    }
    pub(crate) fn video_note_scope_valid(
        &self,
        binding: &VideoBinding,
        message: &Message,
        w: &mut Window,
        cx: &mut App,
    ) -> bool {
        binding.pending()
            && VideoSource::from_message(message) == Some(binding.source())
            && self.video_note_scope(binding.target().chat_id, w, cx) == Some(binding.scope())
    }
    pub(crate) fn reconcile_content_open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let valid = self.audio_player.current.as_ref().is_none_or(|v| {
            v.listening.as_ref().is_none_or(|b| {
                v.session == self.session_id()
                    && self.current_audio_matches(v)
                    && self.content_listening_scope(v.target, w, cx)
                        == Some((b.scope(), b.target()))
            })
        });
        if !valid {
            self.interrupt_content_open();
        }
        self.reconcile_video_content_open(w, cx);
    }
    pub(crate) fn start_local_audio(
        &mut self,
        t: MediaTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.audio_player.occupied(t)
            || !self.audio_window_available(w, cx)
            || self.audio_message(t).is_none()
        {
            return;
        }
        if let Some(current) = self
            .audio_player
            .current
            .as_ref()
            .filter(|v| v.target == t && v.commands.is_some())
        {
            let action = match current.state.map(|s| s.phase) {
                Some(Phase::Playing) => Some(C::Pause),
                Some(Phase::Paused | Phase::Ended) => Some(C::Resume),
                _ => None,
            };
            if let Some(action) = action {
                self.control_local_audio(t, action, w, cx)
            }
            return;
        }
        let Some(message) = self.audio_message(t) else {
            return;
        };
        let Some(proof) = message.local_media.clone() else {
            return;
        };
        let Some(kind) = message.media.as_ref().map(|a| a.kind) else {
            return;
        };
        let Some(format) = audio_format(message, t) else {
            return;
        };
        self.exports.invalidate();
        // A deliberate media activation invalidates any earlier painted
        // receipt claim before the worker starts. A later complete actual
        // paint may establish its own ordinary/sponsored authorization.
        self.interrupt_read_receipts();
        self.interrupt_sponsored_paint();
        self.stop_outgoing_typing();
        let serial = self.audio_player.sequence.wrapping_add(1);
        self.audio_player.sequence = serial;
        let session = self.session_id();
        let binding = (format == AudioFormat::Opus)
            .then(|| {
                self.content_listening_scope(t, w, cx)
                    .and_then(|(scope, target)| Binding::new(scope, target))
            })
            .flatten();
        let playback = self
            .audio_player
            .backend(proof.clone(), t.file, format, binding.clone());
        let mut current = LocalAudio {
            serial,
            session,
            target: t,
            proof,
            kind,
            format,
            commands: None,
            state: None,
            error: None,
            stopping: false,
            listening: binding,
            listen_error: false,
        };
        match playback {
            Err(reason) => {
                revoke_listening(&mut current);
                current.error = Some(reason);
            }
            Ok(Playback { commands, events }) => {
                current.commands = Some(commands);
                // Real workers use OS threads. A bounded timer drain keeps
                // native callbacks on the GPUI scheduler, as in video, and
                // forwards a fresh consumed-PCM proof without a foreign waker.
                // Deterministic fake providers send on the test scheduler itself.
                #[cfg(all(test, feature = "ui-tests"))]
                let native_events = self.audio_player.test_provider.is_none();
                #[cfg(not(all(test, feature = "ui-tests")))]
                let native_events = true;
                let clock = cx.background_executor().clone();
                cx.spawn_in(w, async move |view, acx| {
                    let mut active = true;
                    loop {
                        let event = if native_events {
                            match events.try_recv() {
                                Ok(event) => Some(event),
                                Err(async_channel::TryRecvError::Closed) => None,
                                Err(async_channel::TryRecvError::Empty) => {
                                    clock
                                        .timer(std::time::Duration::from_millis(if active {
                                            16
                                        } else {
                                            50
                                        }))
                                        .await;
                                    continue;
                                }
                            }
                        } else {
                            events.recv().await.ok()
                        };
                        let Some(event) = event else {
                            break;
                        };
                        let terminal = matches!(event, E::Closed);
                        match &event {
                            E::State(state) => {
                                active = matches!(state.phase, Phase::Buffering | Phase::Playing)
                            }
                            E::Failed(_) | E::Closed => active = false,
                            E::Heard(_) => {}
                        }
                        if view
                            .update_in(acx, |this, w, cx| {
                                this.receive_local_audio(serial, event, w, cx)
                            })
                            .is_err()
                            || terminal
                        {
                            return;
                        }
                    }
                    let _ =
                        view.update_in(acx, |this, w, cx| this.audio_channel_closed(serial, w, cx));
                })
                .detach();
            }
        }
        self.audio_player.current = Some(current);
        cx.notify();
    }
    pub(crate) fn control_local_audio(
        &mut self,
        t: MediaTarget,
        command: C,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let valid = self.audio_window_available(w, cx)
            && self
                .audio_player
                .current
                .as_ref()
                .is_some_and(|v| v.target == t && self.current_audio_matches(v));
        if !valid {
            self.dismiss_audio(cx);
            return;
        }
        let Some(v) = self.audio_player.current.as_mut() else {
            return;
        };
        if v.stopping {
            return;
        }
        let Some(tx) = v.commands.as_ref() else {
            return;
        };
        if command == C::Stop {
            // Retain the stopping state until the worker sends Closed or drops
            // its channel. The bounded native loop discards queued PCM on exit.
            v.stopping = true;
            if let Some(binding) = v.listening.take() {
                binding.revoke();
            }
            if tx.try_send(C::Stop).is_err() {
                v.error = Some(
                    "The audio stop request could not be confirmed; closing the worker.".into(),
                );
                tx.close();
            }
            cx.notify();
            return;
        }
        if tx.try_send(command).is_err() {
            v.error = Some("The local audio worker could not accept that action.".into());
            close_worker(v);
        }
        cx.notify();
    }
    pub(crate) fn seek_local_audio(
        &mut self,
        t: MediaTarget,
        delta_seconds: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .audio_player
            .current
            .as_ref()
            .filter(|v| v.target == t)
            .and_then(|v| v.state)
        else {
            return;
        };
        let delta = delta_seconds
            .unsigned_abs()
            .saturating_mul(audio::SAMPLE_RATE);
        let frame = if delta_seconds < 0 {
            state.position_frames.saturating_sub(delta)
        } else {
            state
                .position_frames
                .saturating_add(delta)
                .min(state.total_frames)
        };
        if frame != state.position_frames {
            self.control_local_audio(t, C::Seek(frame), w, cx);
        }
    }
    fn receive_local_audio(
        &mut self,
        serial: u64,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matching = self
            .audio_player
            .current
            .as_ref()
            .is_some_and(|v| v.serial == serial);
        if !matching {
            return;
        }
        if !self.audio_window_available(w, cx)
            || !self
                .audio_player
                .current
                .as_ref()
                .is_some_and(|v| self.current_audio_matches(v))
        {
            self.dismiss_audio(cx);
            return;
        }
        if let E::Heard(proof) = event {
            let valid = self.audio_player.current.as_ref().is_some_and(|v| {
                !v.stopping
                    && v.error.is_none()
                    && v.commands.is_some()
                    && v.listening.as_ref() == Some(proof.binding())
                    && proof.matches_local(&v.proof)
                    && self.content_listening_scope(v.target, w, cx)
                        == Some((proof.binding().scope(), proof.binding().target()))
            });
            if !valid
                || !self.command(
                    Command::ContentOpen(ContentCommand::Heard(proof.clone())),
                    cx,
                )
            {
                proof.revoke();
            }
            return;
        }
        let v = self.audio_player.current.as_mut().unwrap();
        match event {
            E::State(state) => {
                if !v.stopping && v.error.is_none() {
                    if state.total_frames == 0 || state.position_frames > state.total_frames {
                        v.error =
                            Some("The audio worker returned an invalid playback position.".into());
                        close_worker(v)
                    } else {
                        v.state = Some(state)
                    }
                }
            }
            E::Heard(_) => unreachable!("handled above"),
            E::Failed(reason) => {
                revoke_listening(v);
                v.error = Some(reason);
                v.state = None;
            }
            E::Closed => {
                revoke_listening(v);
                if v.stopping && v.error.is_none() {
                    self.audio_player.current = None
                } else {
                    v.commands = None;
                    v.state = None;
                    v.stopping = false;
                    if v.error.is_none() {
                        v.error = Some(
                            "The local audio output closed before playback was stopped.".into(),
                        )
                    }
                }
            }
        }
        cx.notify();
    }
    fn audio_channel_closed(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self
            .audio_player
            .current
            .as_mut()
            .filter(|v| v.serial == serial && v.stopping && v.error.is_none())
        {
            v.error = Some("The local audio worker closed without confirming stop.".into());
        }
        self.receive_local_audio(serial, E::Closed, w, cx);
    }
    pub(crate) fn dismiss_audio(&mut self, cx: &mut Context<Self>) {
        if let Some(mut v) = self.audio_player.current.take() {
            close_worker(&mut v);
            cx.notify();
        }
    }
    pub(crate) fn reconcile_audio(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .audio_player
            .current
            .as_ref()
            .is_some_and(|v| !self.current_audio_matches(v) || !self.audio_window_available(w, cx))
        {
            self.dismiss_audio(cx)
        }
    }
}
fn time(frame: u64) -> String {
    let secs = frame / audio::SAMPLE_RATE;
    if secs == 0 && frame > 0 {
        format!("0:{:04.1}", frame as f64 / audio::SAMPLE_RATE as f64)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}
pub(crate) fn audio_controls(
    m: &Message,
    t: MediaTarget,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> AnyElement {
    let Some(format) = audio_format(m, t).filter(|_| audio_available(m, t)) else {
        return div().into_any_element();
    };
    let app = owner.upgrade();
    if app
        .as_ref()
        .is_none_or(|a| a.read(cx).audio_message(t).is_none())
    {
        return div().into_any_element();
    }
    let player = app.as_ref().map(|a| &a.read(cx).audio_player);
    let current = player
        .and_then(|p| p.current.as_ref())
        .filter(|v| v.target == t);
    let state = current.and_then(|v| v.state);
    let stopping = current.is_some_and(|v| v.stopping);
    let running = current.is_some_and(|v| v.commands.is_some());
    let error = current.and_then(|v| v.error.clone());
    let occupied = player.is_some_and(|p| p.occupied(t));
    let label = if stopping {
        "Stopping…"
    } else if running {
        match state.map(|s| s.phase) {
            Some(Phase::Playing) => "Pause",
            Some(Phase::Paused) => "Play",
            Some(Phase::Ended) => "Replay",
            _ => "Opening…",
        }
    } else if error.is_some() {
        "Retry"
    } else {
        format.play_label()
    };
    let may_toggle =
        !occupied && !stopping && (!running || state.is_some_and(|s| s.phase != Phase::Buffering));
    let weak = owner.clone();
    let stop = owner.clone();
    let back = owner.clone();
    let forward = owner.clone();
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .flex_wrap()
                .child(
                    Button::new(("audio-play", m.id as u64))
                        .small()
                        .ghost()
                        .label(label)
                        .disabled(!may_toggle)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |this, cx| this.start_local_audio(t, w, cx));
                        }),
                )
                .when_some(
                    m.media
                        .as_ref()
                        .filter(|a| !m.outgoing && a.kind == MediaKind::VoiceNote)
                        .and_then(|a| a.voice_listened()),
                    |el, listened| {
                        let label = if listened { "Listened" } else { "Not listened" };
                        el.child(
                            div()
                                .id(("voice-listened", m.id as u64))
                                .role(Role::Label)
                                .aria_label(label)
                                .test_support()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(label),
                        )
                    },
                )
                .when(running, |el| {
                    el.child(
                        Button::new(("audio-stop", m.id as u64))
                            .small()
                            .ghost()
                            .label("Stop")
                            .disabled(stopping)
                            .on_click(move |_, w, cx| {
                                let _ = stop.update(cx, |this, cx| {
                                    this.control_local_audio(t, C::Stop, w, cx)
                                });
                            }),
                    )
                })
                .when(running && state.is_some(), |el| {
                    el.child(
                        Button::new(("audio-back", m.id as u64))
                            .small()
                            .ghost()
                            .label("−10s")
                            .accessibility_label("Seek back ten seconds")
                            .disabled(stopping || state.is_none_or(|s| s.position_frames == 0))
                            .on_click(move |_, w, cx| {
                                let _ = back
                                    .update(cx, |this, cx| this.seek_local_audio(t, -10, w, cx));
                            }),
                    )
                    .child(
                        Button::new(("audio-forward", m.id as u64))
                            .small()
                            .ghost()
                            .label("+10s")
                            .accessibility_label("Seek forward ten seconds")
                            .disabled(
                                stopping
                                    || state.is_none_or(|s| s.position_frames >= s.total_frames),
                            )
                            .on_click(move |_, w, cx| {
                                let _ = forward
                                    .update(cx, |this, cx| this.seek_local_audio(t, 10, w, cx));
                            }),
                    )
                }),
        )
        .when_some(state, |el, s| {
            let progress = (s.position_frames as f32 / s.total_frames.max(1) as f32).clamp(0., 1.);
            let label = format!("{} / {}", time(s.position_frames), time(s.total_frames));
            el.child(
                gpui_kit::base::Progress::new(("audio-progress", m.id as u64))
                    .value(progress * 100.)
                    .accessibility_label(label.clone())
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .border_1()
                    .border_color(cx.theme().muted_foreground)
                    // Received bubbles themselves use muted. The outline
                    // and semantic background keep an empty rail visible.
                    .bg(cx.theme().background)
                    .overflow_hidden()
                    .child(
                        gpui_kit::base::ProgressIndicator::new()
                            .w(relative(progress))
                            .h_full()
                            .rounded_full()
                            .bg(cx.theme().primary),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
        })
        .when(current.is_some_and(|v| v.listen_error), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child("Telegram did not confirm the listening notification."),
            )
        })
        .when_some(error, |el, reason| {
            el.child(div().text_xs().text_color(cx.theme().danger).child(reason))
        })
        .into_any_element()
}

#[cfg(all(test, feature = "ui-tests", unix))]
pub(crate) mod fixtures {
    use super::*;
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    const TONE: &[u8] =
        include_bytes!("../crates/telegram-core/tests/fixtures/synthetic-tone.opus");
    pub(crate) struct AudioFixture {
        root: PathBuf,
        path: PathBuf,
    }
    impl AudioFixture {
        pub(crate) fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "sedge-audio-ui-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let path = root.join("synthetic.opus");
            fs::write(&path, TONE).unwrap();
            Self { root, path }
        }
        pub(crate) fn message(&self, id: i64, saving: bool) -> Message {
            self.message_with_status(id, saving, false)
        }
        pub(crate) fn message_with_status(&self, id: i64, saving: bool, listened: bool) -> Message {
            let raw = format!(
                r#"{{"@type":"message","can_be_saved":{saving},"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{{"@type":"messageVoiceNote","is_listened":{listened},"caption":{{"@type":"formattedText","text":"","entities":[]}},"voice_note":{{"@type":"voiceNote","duration":99,"mime_type":"audio/ogg","voice":{{"@type":"file","id":77,"size":{},"local":{{"@type":"localFile","is_downloading_completed":true}},"remote":{{"@type":"remoteFile"}}}}}}}}}}"#,
                TONE.len()
            );
            let media =
                telegram_core::media::MediaAttachment::from_message(&raw.parse().unwrap()).unwrap();
            Message {
                id,
                chat_id: 11,
                timestamp: 1_800_000_000,
                sender: "Reviewer".into(),
                outgoing: false,
                text: "Voice message".into(),
                is_text: false,
                formatting: Default::default(),
                reply_to_id: None,
                contact_card: None,
                channel_post: false,
                comment_count: None,
                media: Some(media),
                album: None,
                static_location: None,
                local_media: LocalMedia::verified_test_download(&self.root, &self.path, 77),
                reactions: None,
                poll: None,
                bot_keyboard: None,
            }
        }
    }
    #[cfg(feature = "native-video")]
    pub(crate) struct M4aFixture {
        root: PathBuf,
        path: PathBuf,
    }
    #[cfg(feature = "native-video")]
    impl M4aFixture {
        pub(crate) const BYTES: &'static [u8] =
            include_bytes!("../crates/telegram-core/tests/fixtures/synthetic-m4a-tone.m4a");
        pub(crate) fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "sedge-m4a-ui-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let path = root.join("synthetic.m4a");
            fs::write(&path, Self::BYTES).unwrap();
            Self { root, path }
        }
        pub(crate) fn message(&self, id: i64, mime: &str, saving: bool, complete: bool) -> Message {
            let raw = serde_json::json!({"@type":"message","chat_id":11,"id":id,
                "is_outgoing":false,"is_channel_post":false,"is_paid_star_suggested_post":false,
                "is_paid_gram_suggested_post":false,"paid_message_star_count":0,"media_album_id":"0",
                "can_be_saved":saving,"self_destruct_type":null,"self_destruct_in":0.0,"auto_delete_in":0.0,
                "ephemeral_message_id":0,"content":{"@type":"messageAudio","caption":{"@type":"formattedText","text":"","entities":[]},
                    "audio":{"@type":"audio","duration":1,"mime_type":mime,"file_name":"Synthetic tone.m4a",
                        "audio":{"@type":"file","id":78,"size":Self::BYTES.len(),"expected_size":Self::BYTES.len(),
                            "local":{"@type":"localFile","is_downloading_active":false,"is_downloading_completed":complete},
                            "remote":{"@type":"remoteFile"}}}}});
            Message {
                id,
                chat_id: 11,
                timestamp: 1_800_000_000,
                sender: "Reviewer".into(),
                outgoing: false,
                text: "Audio".into(),
                is_text: false,
                formatting: Default::default(),
                reply_to_id: None,
                contact_card: None,
                channel_post: false,
                comment_count: None,
                media: telegram_core::media::MediaAttachment::from_message(&raw),
                album: None,
                static_location: None,
                local_media: complete
                    .then(|| LocalMedia::verified_test_download(&self.root, &self.path, 78))
                    .flatten(),
                reactions: None,
                poll: None,
                bot_keyboard: None,
            }
        }
    }
    #[cfg(feature = "native-video")]
    impl Drop for M4aFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    impl Drop for AudioFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
