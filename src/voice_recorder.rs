//! Voice capture is a separate, explicitly opened modal and send owner. It
//! never consumes or clears the normal text/attachment draft.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use std::{collections::HashMap, time::Duration};
use telegram_core::{
    Command,
    audio::{
        Playback, PlaybackCommand as PC, PlaybackEvent as PE, PlaybackPhase, PlaybackSnapshot,
    },
    voice::{
        self, Capture, CaptureCommand as C, CaptureEvent as E, Intent as I, Permit, Recording,
        Update as U,
    },
};
enum Phase {
    Checking,
    Ready,
    Starting,
    Capturing { frames: usize, peak: u8 },
    Stopping,
    Review(Recording),
    Sending { uploaded: Option<u64> },
    Failed(String),
}
struct Preview {
    token: u64,
    commands: async_channel::Sender<PC>,
    state: Option<PlaybackSnapshot>,
}
impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.commands.try_send(PC::Stop);
        self.commands.close();
    }
}
struct Flow {
    chat: i64,
    generation: u64,
    session: u64,
    dialog: Option<DialogId>,
    permit: Option<Permit>,
    commands: Option<async_channel::Sender<C>>,
    phase: Phase,
    preview: Option<Preview>,
    preview_serial: u64,
    preview_error: Option<String>,
}
impl Drop for Flow {
    fn drop(&mut self) {
        if let Some(p) = self.permit.take() {
            p.cancel()
        }
        if let Some(tx) = self.commands.take() {
            let _ = tx.try_send(C::Cancel);
            tx.close();
        }
    }
}
#[derive(Default)]
pub(crate) struct VoiceRecorder {
    sequence: u64,
    flow: Option<Flow>,
    pending: HashMap<i64, u64>,
    notices: HashMap<i64, (String, bool)>,
    #[cfg(all(test, feature = "ui-tests", feature = "native-voice"))]
    provider: Option<Box<dyn Fn(Permit) -> Result<Capture, String>>>,
    #[cfg(all(test, feature = "ui-tests", feature = "native-voice"))]
    preview_provider: Option<Box<dyn Fn(Permit, Recording) -> Result<Playback, String>>>,
}
impl VoiceRecorder {
    pub(crate) fn active_work(&self) -> bool {
        self.flow.is_some() || !self.pending.is_empty()
    }
    pub(crate) fn modal_active(&self) -> bool {
        self.flow.is_some()
    }
    pub(crate) fn sending(&self, chat: i64) -> bool {
        self.pending.contains_key(&chat)
    }
    pub(crate) fn notice(&self, chat: i64) -> Option<(String, bool)> {
        self.notices.get(&chat).cloned().or_else(|| {
            self.sending(chat).then(|| {
                (
                    "Voice message awaiting Telegram confirmation…".into(),
                    false,
                )
            })
        })
    }
    fn available(&self) -> bool {
        voice::available()
    }
    fn record(&self, p: Permit) -> Result<Capture, String> {
        #[cfg(all(test, feature = "ui-tests", feature = "native-voice"))]
        if let Some(f) = &self.provider {
            return f(p);
        }
        voice::record(p)
    }
    fn preview(&self, p: Permit, r: Recording) -> Result<Playback, String> {
        #[cfg(all(test, feature = "ui-tests", feature = "native-voice"))]
        if let Some(f) = &self.preview_provider {
            return f(p, r);
        }
        voice::preview(p, r)
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-voice"))]
    pub(crate) fn set_preview_provider(
        &mut self,
        f: impl Fn(Permit, Recording) -> Result<Playback, String> + 'static,
    ) {
        self.preview_provider = Some(Box::new(f))
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-voice"))]
    pub(crate) fn set_test_provider(
        &mut self,
        f: impl Fn(Permit) -> Result<Capture, String> + 'static,
    ) {
        self.provider = Some(Box::new(f))
    }
}
impl Desktop {
    fn voice_scope(&self, chat: i64, w: &Window, cx: &App) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && !self.contacts.export_scope_blocked()
            && self.discovery.search.is_none()
            && (!Self::narrow(w) || !self.show_inbox)
            && self.inbox.read(cx).delegate().can_send(chat) == Some(true)
            && !self.conversation.is_sending(chat)
            && !self.attachments.reviewing(chat)
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && !self.attachments.picker_in_progress()
            && !self.message_tools.intents.contains_key(&chat)
            && !self.edit_request_in(chat)
            && !self.forum_view.chat_busy(chat)
            && !self.thread_view.chat_busy(chat)
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.poll_creation.submitted_in(chat)
    }
    pub(crate) fn voice_button(&self, chat: i64, cx: &mut Context<Self>) -> Button {
        Button::new("voice-note")
            .ghost()
            .small()
            .label("Voice…")
            .accessibility_label("Record voice note")
            .tooltip(if self.voice_recorder.available() {
                "Record a voice note"
            } else {
                "Voice recording requires the optional native-voice build"
            })
            .disabled(
                !self.voice_recorder.available()
                    || self.scoped_chat_busy(chat)
                    || self.conversation.is_sending(chat)
                    || self.attachments.reviewing(chat)
                    || self.attachments.picker_in_progress()
                    || self.poll_creation.submitted_in(chat)
                    || self.text_delivery.submitted_in(chat)
                    || self.text_delivery.modal_active()
                    || self.contact_management.busy()
                    || self.block_user.busy()
                    || self.voice_recorder.modal_active(),
            )
            .on_click(cx.listener(move |v, _, w, cx| v.open_voice(chat, w, cx)))
    }
    pub(crate) fn open_voice(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_recorder.available()
            || !self.voice_scope(chat, w, cx)
            || self.voice_recorder.modal_active()
            || self.voice_recorder.sending(chat)
            || self.video_viewer.active()
            || !self.photo_viewer.available()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(generation) = self.voice_recorder.sequence.checked_add(1) else {
            return;
        };
        self.voice_recorder.sequence = generation;
        if !self.command(
            Command::Voice(I::Check {
                chat_id: chat,
                generation,
            }),
            cx,
        ) {
            return;
        }
        self.exports.invalidate();
        self.dismiss_audio(cx);
        self.voice_recorder.notices.remove(&chat);
        self.voice_recorder.flow = Some(Flow {
            chat,
            generation,
            session: self.session_id(),
            dialog: None,
            permit: None,
            commands: None,
            phase: Phase::Checking,
            preview: None,
            preview_serial: 0,
            preview_error: None,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| VoicePanel {
            owner: owner.downgrade(),
            generation,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, w, _| {
            let callback = weak.clone();
            dialog
                .title("Voice message")
                .width(px(
                    (f32::from(w.viewport_size().width) - 40.).clamp(220., 480.)
                ))
                .child(panel.clone())
                .on_close(move |_, w, cx| {
                    let _ = callback.update(cx, |v, cx| v.close_voice(generation, w, cx, false));
                })
        });
        if let Some(f) = self.voice_recorder.flow.as_mut() {
            f.dialog = Some(dialog)
        }
        cx.notify();
    }
    fn close_voice(
        &mut self,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
        close_dialog: bool,
    ) {
        if !self
            .voice_recorder
            .flow
            .as_ref()
            .is_some_and(|f| f.generation == generation)
        {
            return;
        }
        let f = self.voice_recorder.flow.take().unwrap();
        let chat = f.chat;
        let dialog = f.dialog;
        drop(f);
        let _ = self.command(
            Command::Voice(I::Cancel {
                chat_id: chat,
                generation,
            }),
            cx,
        );
        if close_dialog {
            if let Some(d) = dialog {
                w.close_dialog_by_id(d, cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn dismiss_voice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.voice_recorder.flow.as_ref().map(|f| f.generation) {
            self.close_voice(g, w, cx, true)
        }
    }
    pub(crate) fn reset_voice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_voice(w, cx);
        self.voice_recorder.pending.clear();
        self.voice_recorder.notices.clear();
    }
    fn voice_live(&self, g: u64, w: &Window, cx: &App) -> bool {
        self.voice_recorder.flow.as_ref().is_some_and(|f| {
            f.generation == g && f.session == self.session_id() && self.voice_scope(f.chat, w, cx)
        })
    }
    pub(crate) fn cancel_inactive_capture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_window_active() {
            if let Some(f) = self.voice_recorder.flow.as_mut() {
                if f.preview.take().is_some() {
                    cx.notify()
                }
            }
        }

        if !w.is_window_active()
            && self.voice_recorder.flow.as_ref().is_some_and(|f| {
                matches!(
                    f.phase,
                    Phase::Starting | Phase::Capturing { .. } | Phase::Stopping
                )
            })
        {
            self.dismiss_voice(w, cx)
        }
    }
    pub(crate) fn reconcile_voice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.voice_recorder.flow.as_ref() {
            let g = f.generation;
            if !self.voice_live(g, w, cx)
                || f.permit.as_ref().is_some_and(|p| !p.valid())
                    && !matches!(f.phase, Phase::Sending { .. } | Phase::Failed(_))
            {
                self.dismiss_voice(w, cx)
            }
        }
    }
    fn start_capture(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_live(g, w, cx) || !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some(p) = self
            .voice_recorder
            .flow
            .as_ref()
            .filter(|f| matches!(f.phase, Phase::Ready))
            .and_then(|f| f.permit.clone())
            .filter(Permit::valid)
        else {
            return;
        };
        let result = self.voice_recorder.record(p);
        let f = self.voice_recorder.flow.as_mut().unwrap();
        let Capture { commands, events } = match result {
            Ok(c) => c,
            Err(e) => {
                f.phase = Phase::Failed(e);
                cx.notify();
                return;
            }
        };
        f.commands = Some(commands);
        f.phase = Phase::Starting;
        let timer = cx.background_executor().clone();
        cx.spawn_in(w, async move |owner, acx| {
            loop {
                while let Ok(e) = events.try_recv() {
                    let terminal = !matches!(e, E::Recording { .. });
                    if owner
                        .update_in(acx, |v, w, cx| v.capture_event(g, e, w, cx))
                        .is_err()
                        || terminal
                    {
                        return;
                    }
                }
                if events.is_closed() {
                    let _ = owner.update_in(acx, |v, w, cx| v.capture_event(g, E::Closed, w, cx));
                    return;
                }
                timer.timer(Duration::from_millis(50)).await;
            }
        })
        .detach();
        cx.notify();
    }
    fn stop_capture(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_live(g, w, cx) {
            return;
        }
        let f = self.voice_recorder.flow.as_mut().unwrap();
        if !matches!(f.phase, Phase::Capturing { .. }) {
            return;
        }
        if f.commands
            .as_ref()
            .is_some_and(|tx| tx.try_send(C::Stop).is_ok())
        {
            f.phase = Phase::Stopping;
        } else {
            f.phase = Phase::Failed("The microphone worker did not accept Stop.".into());
            if let Some(p) = &f.permit {
                p.cancel()
            }
            if let Some(tx) = f.commands.take() {
                tx.close();
            }
        }
        cx.notify();
    }
    fn capture_event(&mut self, g: u64, e: E, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_live(g, w, cx) {
            return;
        }
        let f = self.voice_recorder.flow.as_mut().unwrap();
        if f.permit.as_ref().is_none_or(|p| !p.valid()) {
            self.dismiss_voice(w, cx);
            return;
        }
        match e {
            E::Recording { frames, peak }
                if matches!(f.phase, Phase::Starting | Phase::Capturing { .. })
                    && frames <= voice::MAX_FRAMES
                    && peak <= 31 =>
            {
                f.phase = Phase::Capturing { frames, peak }
            }
            E::Reviewed(r)
                if matches!(f.phase, Phase::Stopping | Phase::Capturing { .. })
                    && r.frames() > 0
                    && r.frames() <= voice::MAX_FRAMES =>
            {
                f.commands = None;
                f.phase = Phase::Review(r)
            }
            E::Failed(e) => {
                f.commands = None;
                f.phase = Phase::Failed(e)
            }
            E::Closed => {
                f.commands = None;
                f.phase =
                    Phase::Failed("The microphone closed before a recording was reviewed.".into())
            }
            _ => {}
        }
        cx.notify();
    }
    fn start_preview(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_live(g, w, cx) || !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some((p, r, token)) = self
            .voice_recorder
            .flow
            .as_ref()
            .and_then(|f| {
                if let Phase::Review(r) = &f.phase {
                    if f.preview.is_some() {
                        None
                    } else {
                        Some((
                            f.permit.clone()?,
                            r.clone(),
                            f.preview_serial.checked_add(1)?,
                        ))
                    }
                } else {
                    None
                }
            })
            .filter(|(p, _, _)| p.valid())
        else {
            return;
        };
        let result = self.voice_recorder.preview(p, r);
        let f = self.voice_recorder.flow.as_mut().unwrap();
        f.preview_error = None;
        let Playback { commands, events } = match result {
            Ok(p) => p,
            Err(e) => {
                f.preview_error = Some(e);
                cx.notify();
                return;
            }
        };
        f.preview_serial = token;
        f.preview = Some(Preview {
            token,
            commands,
            state: None,
        });
        let timer = cx.background_executor().clone();
        cx.spawn_in(w, async move |owner, acx| {
            loop {
                while let Ok(event) = events.try_recv() {
                    let done = matches!(event, PE::Closed | PE::Failed(_))
                        || matches!(event,PE::State(s) if s.phase==PlaybackPhase::Ended);
                    if owner
                        .update_in(acx, |v, w, cx| v.preview_event(g, token, event, w, cx))
                        .is_err()
                        || done
                    {
                        return;
                    }
                }
                if events.is_closed() {
                    let _ = owner
                        .update_in(acx, |v, w, cx| v.preview_event(g, token, PE::Closed, w, cx));
                    return;
                }
                timer.timer(Duration::from_millis(50)).await;
            }
        })
        .detach();
        cx.notify();
    }
    fn stop_preview(&mut self, g: u64, cx: &mut Context<Self>) {
        if let Some(f) = self
            .voice_recorder
            .flow
            .as_mut()
            .filter(|f| f.generation == g)
        {
            f.preview = None;
            cx.notify()
        }
    }
    fn preview_event(
        &mut self,
        g: u64,
        token: u64,
        event: PE,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.voice_live(g, w, cx) {
            return;
        }
        let f = self.voice_recorder.flow.as_mut().unwrap();
        if !f.preview.as_ref().is_some_and(|p| p.token == token) {
            return;
        }
        let Phase::Review(r) = &f.phase else { return };
        match event {
            PE::State(s)
                if s.total_frames == r.frames() as u64 && s.position_frames <= s.total_frames =>
            {
                if s.phase == PlaybackPhase::Ended {
                    f.preview = None
                } else {
                    f.preview.as_mut().unwrap().state = Some(s)
                }
            }
            PE::Failed(e) => {
                f.preview = None;
                f.preview_error = Some(e)
            }
            PE::Closed => {
                f.preview = None;
                f.preview_error = Some("Local preview closed before completion.".into())
            }
            _ => {
                f.preview = None;
                f.preview_error = Some("Local preview returned an invalid position.".into())
            }
        }
        cx.notify();
    }
    fn send_voice(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_live(g, w, cx) || !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some((chat, p, r)) = self
            .voice_recorder
            .flow
            .as_ref()
            .and_then(|f| {
                if let Phase::Review(r) = &f.phase {
                    if f.preview.is_some() {
                        return None;
                    }
                    Some((f.chat, f.permit.clone()?, r.clone()))
                } else {
                    None
                }
            })
            .filter(|(_, p, _)| p.valid())
        else {
            return;
        };
        if self.voice_recorder.sending(chat) {
            return;
        }
        if self.command(
            Command::Voice(I::Send {
                permit: p,
                recording: r,
            }),
            cx,
        ) {
            self.voice_recorder.pending.insert(chat, g);
            self.voice_recorder.flow.as_mut().unwrap().phase = Phase::Sending { uploaded: None };
            cx.notify()
        }
    }
    pub(crate) fn receive_voice(&mut self, event: U, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            U::Permission {
                chat_id,
                generation,
                result,
            } => {
                if !self.voice_live(generation, w, cx)
                    || !self
                        .voice_recorder
                        .flow
                        .as_ref()
                        .is_some_and(|f| f.chat == chat_id && matches!(f.phase, Phase::Checking))
                {
                    if let Ok(p) = result {
                        p.cancel()
                    }
                    return;
                }
                let f = self.voice_recorder.flow.as_mut().unwrap();
                match result {
                    Ok(p)
                        if p.chat_id() == chat_id && p.generation() == generation && p.valid() =>
                    {
                        f.permit = Some(p);
                        f.phase = Phase::Ready
                    }
                    Ok(p) => {
                        p.cancel();
                        f.phase = Phase::Failed("Invalid voice permission.".into())
                    }
                    Err(e) => f.phase = Phase::Failed(e),
                }
            }
            U::Revoked {
                chat_id,
                generation,
            } => {
                if self
                    .voice_recorder
                    .flow
                    .as_ref()
                    .is_some_and(|f| f.chat == chat_id && f.generation == generation)
                {
                    self.dismiss_voice(w, cx);
                    self.voice_recorder.notices.insert(
                        chat_id,
                        (
                            "Voice permission changed; the recording was discarded.".into(),
                            true,
                        ),
                    );
                }
            }
            U::Transfer {
                chat_id,
                generation,
                transfer,
            } => {
                if self.voice_recorder.pending.get(&chat_id) == Some(&generation) {
                    if let Some(f) = self
                        .voice_recorder
                        .flow
                        .as_mut()
                        .filter(|f| f.generation == generation && f.chat == chat_id)
                    {
                        if matches!(f.phase, Phase::Sending { .. }) {
                            f.phase = Phase::Sending {
                                uploaded: transfer.uploaded_size,
                            }
                        }
                    }
                }
            }
            U::Result {
                chat_id,
                generation,
                result,
            } => {
                if self.voice_recorder.pending.get(&chat_id) == Some(&generation) {
                    self.voice_recorder.pending.remove(&chat_id);
                    let notice = match result {
                        Ok(()) => ("Voice message sent".into(), false),
                        Err(e) => (e, true),
                    };
                    self.voice_recorder.notices.insert(chat_id, notice);
                    if self
                        .voice_recorder
                        .flow
                        .as_ref()
                        .is_some_and(|f| f.chat == chat_id && f.generation == generation)
                    {
                        self.dismiss_voice(w, cx)
                    }
                }
            }
        }
        cx.notify()
    }
}
struct VoicePanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    _updates: Subscription,
}
impl Render for VoicePanel {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let Some(f) = owner
            .read(cx)
            .voice_recorder
            .flow
            .as_ref()
            .filter(|f| f.generation == self.generation)
        else {
            return div().into_any_element();
        };
        let g = self.generation;
        let weak = self.owner.clone();
        let mut body = v_flex().w_full().gap_3();
        match &f.phase {
            Phase::Checking => {
                body = body.child(
                    div()
                        .text_sm()
                        .child("Checking current voice message permission…"),
                )
            }
            Phase::Ready => {
                let action = weak.clone();
                body=body.child(div().text_sm().child("The microphone opens only when you press Record. One minute maximum; nothing is sent until you review and confirm.")).child(Button::new("voice-start").primary().label("Record").on_click(move|_,w,cx|{let _=action.update(cx,|v,cx|v.start_capture(g,w,cx));}));
            }
            Phase::Starting => body = body.child(div().text_sm().child("Opening microphone…")),
            Phase::Capturing { frames, peak } => {
                let action = weak.clone();
                let secs = *frames as f32 / voice::RATE as f32;
                body = body
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().size(px(10.)).rounded_full().bg(cx.theme().danger))
                            .child(
                                div()
                                    .id("voice-recording")
                                    .test_support()
                                    .text_color(cx.theme().danger)
                                    .font_semibold()
                                    .child(format!("Recording · {secs:.1}s / 60s")),
                            ),
                    )
                    .child(
                        div().h(px(5.)).rounded_full().bg(cx.theme().muted).child(
                            div()
                                .h_full()
                                .w(relative(*peak as f32 / 31.))
                                .bg(cx.theme().danger)
                                .rounded_full(),
                        ),
                    )
                    .child(
                        Button::new("voice-stop")
                            .primary()
                            .label("Stop and review")
                            .on_click(move |_, w, cx| {
                                let _ = action.update(cx, |v, cx| v.stop_capture(g, w, cx));
                            }),
                    );
            }
            Phase::Stopping => {
                body = body.child(div().text_sm().child("Stopping microphone and encoding…"))
            }
            Phase::Review(r) => {
                let action = weak.clone();
                let preview = weak.clone();
                let stop = weak.clone();
                let elapsed = r.duration_ms() as f32 / 1000.;
                let mut bars = h_flex()
                    .justify_between()
                    .items_center()
                    .h(px(48.))
                    .w_full();
                for pair in r.levels().chunks(2) {
                    let level = pair.iter().copied().max().unwrap_or(0);
                    bars = bars.child(
                        div()
                            .w(px(3.))
                            .h(px(3. + f32::from(level)))
                            .rounded_full()
                            .bg(cx.theme().primary),
                    );
                }
                let mut controls = h_flex().gap_2().items_center().flex_wrap();
                if let Some(p) = &f.preview {
                    let label = p
                        .state
                        .map(|s| {
                            format!(
                                "Playing · {:.1}s / {:.1}s",
                                s.position_frames as f64 / voice::RATE as f64,
                                s.total_frames as f64 / voice::RATE as f64
                            )
                        })
                        .unwrap_or_else(|| "Opening audio output…".into());
                    controls = controls
                        .child(
                            Button::new("voice-preview-stop")
                                .label("Stop playback")
                                .on_click(move |_, _, cx| {
                                    let _ = stop.update(cx, |v, cx| v.stop_preview(g, cx));
                                }),
                        )
                        .child(
                            div()
                                .id("voice-preview-status")
                                .test_support()
                                .text_xs()
                                .child(label),
                        );
                } else {
                    controls = controls.child(
                        Button::new("voice-preview-play")
                            .label("Play recording")
                            .on_click(move |_, w, cx| {
                                let _ = preview.update(cx, |v, cx| v.start_preview(g, w, cx));
                            }),
                    );
                }
                body=body.child(div().id("voice-review").test_support().font_semibold().child(format!("Review · {elapsed:.2} seconds"))).child(bars).child(div().text_xs().text_color(cx.theme().muted_foreground).child("Microphone stopped. Listen before sending; the recording stays local until you confirm.")).child(controls)
                .when_some(f.preview_error.clone(),|v,e|v.child(div().text_xs().text_color(cx.theme().danger).child(e)))
                .child(Button::new("voice-send").primary().label("Send voice message").disabled(f.preview.is_some()).on_click(move|_,w,cx|{let _=action.update(cx,|v,cx|v.send_voice(g,w,cx));}));
            }
            Phase::Sending { uploaded } => {
                body = body.child(div().text_sm().child(if let Some(n) = uploaded {
                    format!("Uploaded {n} bytes; waiting for Telegram confirmation…")
                } else {
                    "Sending reviewed recording; waiting for Telegram confirmation…".into()
                }))
            }
            Phase::Failed(reason) => {
                body = body.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(reason.clone()),
                )
            }
        }
        let close = weak.clone();
        body.child(
            h_flex().justify_end().child(
                Button::new("voice-cancel")
                    .label(if matches!(f.phase, Phase::Sending { .. }) {
                        "Close"
                    } else {
                        "Cancel"
                    })
                    .on_click(move |_, w, cx| {
                        let _ = close.update(cx, |v, cx| v.close_voice(g, w, cx, true));
                    }),
            ),
        )
        .into_any_element()
    }
}
