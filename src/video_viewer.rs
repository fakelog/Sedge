//! Explicit local video, received video note and silent animation dialog.
//! Typed sources own bounded decode, optional audio and the note-only
//! progressed-frame paint proof.
mod layout;
use crate::{attachments::MediaTarget, desktop::Desktop};
use async_channel::Sender;
use gpui_kit::{
    base::TestSupportExt as _,
    component::{ActiveTheme, button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use image::{Frame, RgbaImage};
use layout::{Preview, seek_target};
use std::sync::Arc;
use telegram_core::{
    Message,
    media::{AnimationPreview, LocalMedia, MediaKind, VideoNote},
    video::{self, Command as C, Event as E, Phase, Snapshot, VideoFrame},
    video_content::{Binding, FrameWitness},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaybackSource {
    Video,
    Note(VideoNote),
    Animation(AnimationPreview),
}
impl PlaybackSource {
    fn animation(self) -> bool {
        matches!(self, Self::Animation(_))
    }
    fn note(self) -> Option<VideoNote> {
        match self {
            Self::Note(note) => Some(note),
            _ => None,
        }
    }
    fn accepts(self, state: Snapshot) -> bool {
        match self {
            Self::Video => true,
            Self::Note(note) => note.matches_metadata(state.metadata),
            Self::Animation(preview) => preview.accepts_decoded(state.metadata),
        }
    }
    fn same_identity(self, other: Self) -> bool {
        match (self, other) {
            (Self::Note(a), Self::Note(b)) => a.same_source(b),
            (a, b) => a == b,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Note(_) => "video message",
            Self::Animation(_) => "animation",
        }
    }
}
struct View {
    token: u64,
    session: u64,
    target: MediaTarget,
    proof: LocalMedia,
    source: PlaybackSource,
    layout_hint: Option<(u32, u32)>,
    focus: FocusHandle,
    _focus_out: Subscription,
    content_binding: Option<Binding>,
    content_witness: Option<FrameWitness>,
    content_error: bool,
    dialog: Option<DialogId>,
    commands: Option<Sender<C>>,
    state: Option<Snapshot>,
    image: Option<Arc<RenderImage>>,
    error: Option<String>,
}
#[derive(Default)]
pub(crate) struct VideoViewer {
    sequence: u64,
    current: Option<View>,
    #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
    test_provider: Option<std::rc::Rc<dyn Fn(LocalMedia, i32) -> Result<video::Video, String>>>,
}
impl VideoViewer {
    fn can_open(&self) -> bool {
        #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
        if self.test_provider.is_some() {
            return true;
        }
        video::ready_to_open()
    }
    fn start(
        &self,
        source: PlaybackSource,
        proof: LocalMedia,
        file: i32,
    ) -> Result<video::Video, String> {
        #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
        if source == PlaybackSource::Video
            && let Some(provider) = &self.test_provider
        {
            return provider(proof, file);
        }
        match source {
            PlaybackSource::Video => video::start(proof, file),
            PlaybackSource::Note(note) => video::start_note(proof, note),
            PlaybackSource::Animation(preview) => video::start_animation(proof, preview),
        }
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
    pub(crate) fn set_test_provider(
        &mut self,
        provider: impl Fn(LocalMedia, i32) -> Result<video::Video, String> + 'static,
    ) {
        self.test_provider = Some(std::rc::Rc::new(provider));
    }
    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }
    pub(crate) fn revoke_content_proof(&mut self) {
        if let Some(v) = &mut self.current {
            revoke_note(v);
        }
    }
    pub(crate) fn content_attempt_failed(&mut self, binding: &Binding) {
        if let Some(v) = self
            .current
            .as_mut()
            .filter(|v| v.content_binding.as_ref() == Some(binding))
        {
            v.content_error = true;
            v.content_witness = None;
        }
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
    pub(crate) fn state(&self) -> Option<Snapshot> {
        self.current.as_ref()?.state
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
    pub(crate) fn error(&self) -> Option<&str> {
        self.current.as_ref()?.error.as_deref()
    }

    #[cfg(all(test, feature = "ui-tests", feature = "native-video"))]
    pub(crate) fn ready(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|v| v.image.is_some() && v.state.is_some() && v.error.is_none())
    }
}

fn eligible(m: &Message, t: MediaTarget) -> Option<PlaybackSource> {
    let a = m.media.as_ref()?;
    if m.id != t.message
        || m.chat_id != t.chat
        || m.local_media.is_none()
        || !a.can_save()
        || a.spoiler
        || a.file().id != t.file
        || !a.file().download_completed
        || a.file().download_active
    {
        return None;
    }
    match a.kind {
        MediaKind::Video => Some(PlaybackSource::Video),
        MediaKind::VideoNote
            if !m.outgoing && !m.channel_post && !m.is_text && m.album.is_none() =>
        {
            let note = a.video_note()?;
            note.matches_message(t.chat, t.message, t.file)
                .then_some(PlaybackSource::Note(note))
        }
        MediaKind::Animation
            if !m.outgoing && !m.channel_post && !m.is_text && m.album.is_none() =>
        {
            let preview = a.animation_preview()?;
            preview
                .matches_message(t.chat, t.message, t.file)
                .then_some(PlaybackSource::Animation(preview))
        }
        _ => None,
    }
}
fn valid_state(state: Snapshot) -> bool {
    state.metadata.frame_bytes().is_some() && state.position_us <= state.metadata.duration_us
}
fn frame_image(
    state: Snapshot,
    mut frame: VideoFrame,
    source: PlaybackSource,
) -> Result<Arc<RenderImage>, String> {
    let timing_valid = if state.metadata.audio_frames.is_some() {
        // Audible frame PTS is at or before the real submitted-minus-delay
        // audio clock; it is not itself the playback position.
        frame.position_us <= state.position_us && frame.position_us < state.metadata.duration_us
    } else {
        frame.position_us == state.position_us && state.phase != Phase::Ended
    };
    if !valid_state(state)
        || !source.accepts(state)
        || !timing_valid
        || state.metadata.frame_bytes() != Some(frame.pixels.len())
    {
        return Err("The native preview returned an invalid video frame.".into());
    }
    if source.note().is_some() {
        // Native notes are square MPEG4 intended for circular presentation.
        // Mask only the actual decoded, already-bounded BGRA pixels; a
        // translucent exterior cannot expose a square frame or fake a thumb.
        mask_round_pixels(&mut frame.pixels, state.metadata.width);
    }
    // GPUI RenderImage expects BGRA bytes. Do not reinterpret an encoded file
    // or swap the native decoder's already-converted channels.
    let pixels = RgbaImage::from_raw(state.metadata.width, state.metadata.height, frame.pixels)
        .ok_or("The native preview returned mismatched video pixels.")?;
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}
fn mask_round_pixels(pixels: &mut [u8], length: u32) {
    let side = length as usize;
    let radius = f64::from(length) / 2.;
    for (y, row) in pixels.chunks_exact_mut(side * 4).enumerate() {
        let dy = y as f64 + 0.5 - radius;
        let dx = (radius * radius - dy * dy).max(0.).sqrt();
        let left = (radius - dx - 0.5).ceil().clamp(0., side as f64) as usize;
        let right = (radius + dx - 0.5)
            .floor()
            .clamp(0., side.saturating_sub(1) as f64) as usize
            + 1;
        row[..left * 4].fill(0);
        row[right * 4..].fill(0);
    }
}
fn revoke_note(view: &mut View) {
    view.content_witness = None;
    if let Some(binding) = view.content_binding.take() {
        binding.revoke();
    }
}
fn stop_worker(view: &mut View) {
    revoke_note(view);
    if let Some(tx) = view.commands.take() {
        let _ = tx.try_send(C::Stop);
        tx.close();
    }
}
fn drop_frame(view: &mut View, w: &mut Window, cx: &mut App) {
    view.content_witness = None;
    if let Some(old) = view.image.take() {
        // RenderImage has a unique native atlas ID. Evict previous per-frame
        // textures rather than accumulating one GPU image for every timestamp.
        cx.drop_image(old, Some(w));
    }
}
impl Desktop {
    fn video_context_ready(&self, t: MediaTarget) -> bool {
        self.workspace_ready()
            && !self.poll_creation.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.attachments.sticker_picker_active()
            && !self.attachments.video_review_active()
            && !self.attachments.choosing_file()
            && !self.attachments.download_pending_file(t.file)
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.bot_keyboard.active()
            && !self.bot_keyboard.pending()
            && !self.edit_media_scope_busy(t.chat)
            && !self.read_date_lookup_active()
            && self.discovery.search.is_none()
            && !self.forwarding.active()
            && !self.reactions.active()
            && self.conversation.chat_id == Some(t.chat)
    }
    fn video_message(&self, t: MediaTarget, w: &Window) -> Option<&Message> {
        if !self.video_context_ready(t) || (Self::narrow(w) && self.show_inbox) {
            return None;
        }
        let (m, source) = self
            .conversation
            .messages
            .iter()
            .find_map(|m| eligible(m, t).map(|source| (m, source)))?;
        // Animation is always explicit and visible. Notes may be opened
        // paused for local preview; viewed proof separately requires
        // genuine active/focused native image paint.
        if source.animation() && (!w.is_window_active() || !w.visibility().is_visible()) {
            return None;
        }
        Some(m)
    }
    fn video_current_matches(&self, v: &View, w: &Window) -> bool {
        v.session == self.session_id()
            && self.video_message(v.target, w).is_some_and(|m| {
                m.local_media.as_ref() == Some(&v.proof)
                    && eligible(m, v.target).is_some_and(|source| v.source.same_identity(source))
            })
    }
    pub(crate) fn view_video(&mut self, t: MediaTarget, w: &mut Window, cx: &mut Context<Self>) {
        if self.video_viewer.active()
            || !self.video_viewer.can_open()
            || !self.photo_viewer.available()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some((proof, source, layout_hint)) = self.video_message(t, w).and_then(|m| {
            let media = m.media.as_ref()?;
            Some((
                m.local_media.clone()?,
                eligible(m, t)?,
                media.width.zip(media.height),
            ))
        }) else {
            return;
        };
        self.interrupt_read_receipts();
        self.interrupt_content_open();
        self.exports.invalidate();
        self.stop_outgoing_typing();
        self.dismiss_audio(cx);
        let Some(token) = self.video_viewer.sequence.checked_add(1) else {
            return;
        };
        self.video_viewer.sequence = token;
        let session = self.session_id();
        let opened = self.video_viewer.start(source, proof.clone(), t.file);
        let focus = cx.focus_handle();
        let focus_out = cx.on_focus_out(&focus, w, move |this, _, _, cx| {
            if this
                .video_viewer
                .current
                .as_ref()
                .is_some_and(|v| v.token == token)
            {
                this.video_viewer.revoke_content_proof();
                cx.notify();
            }
        });
        let mut view = View {
            token,
            session,
            target: t,
            proof,
            source,
            layout_hint,
            focus,
            _focus_out: focus_out,
            content_binding: None,
            content_witness: None,
            content_error: false,
            dialog: None,
            commands: None,
            state: None,
            image: None,
            error: None,
        };
        match opened {
            Err(e) => view.error = Some(e),
            Ok(video::Video { commands, events }) => {
                view.commands = Some(commands);
                // Native decode runs on its own bounded worker. Sample the
                // two-event queue on the UI scheduler instead of registering a
                // foreign-thread UI waker or flooding the compositor queue.
                let timer = cx.background_executor().clone();
                cx.spawn_in(w, async move |owner, acx| {
                    let mut active = true;
                    loop {
                        while let Ok(event) = events.try_recv() {
                            let closed = matches!(event, E::Closed);
                            match &event {
                                E::Frame { state, .. }
                                | E::NoteFrame { state, .. }
                                | E::State(state) => active = state.phase == Phase::Playing,
                                E::Failed(_) | E::Closed => active = false,
                            }
                            if owner
                                .update_in(acx, |this, w, cx| {
                                    this.receive_video(token, event, w, cx)
                                })
                                .is_err()
                                || closed
                            {
                                return;
                            }
                        }
                        if events.is_closed() {
                            let _ = owner.update_in(acx, |this, w, cx| {
                                this.receive_video(token, E::Closed, w, cx)
                            });
                            return;
                        }
                        timer
                            .timer(std::time::Duration::from_millis(if active {
                                16
                            } else {
                                50
                            }))
                            .await;
                    }
                })
                .detach();
            }
        }
        self.video_viewer.current = Some(view);
        let owner = cx.entity();
        let panel = cx.new(|cx| VideoPanel {
            owner: owner.downgrade(),
            token,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        self.suspend_sponsored(cx);
        let dialog = w.open_dialog(cx, move |dialog, w, _| {
            let width = preview_layout(w, layout_hint, source).dialog_width;
            let callback = weak.clone();
            dialog
                .title(match source {
                    PlaybackSource::Note(_) => "Video message",
                    PlaybackSource::Animation(_) => "Local silent animation",
                    PlaybackSource::Video => "Local video preview",
                })
                .width(px(width))
                .child(panel.clone())
                .on_close(move |_, w, cx| {
                    let _ = callback.update(cx, |this, cx| this.video_closed(token, w, cx));
                })
        });
        if let Some(v) = self.video_viewer.current.as_mut() {
            v.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn video_command(&mut self, token: u64, c: C, w: &mut Window, cx: &mut Context<Self>) {
        if !self
            .video_viewer
            .current
            .as_ref()
            .is_some_and(|v| v.token == token && self.video_current_matches(v, w))
        {
            if self
                .video_viewer
                .current
                .as_ref()
                .is_some_and(|v| v.token == token)
            {
                self.dismiss_video(w, cx);
            }
            return;
        }
        let binding = if matches!(&c, C::Play) {
            self.video_viewer.current.as_ref().and_then(|v| {
                if !v.source.note().is_some_and(|n| !n.viewed())
                    || v.dialog.is_none()
                    || v.error.is_some()
                    || v.state.is_none_or(|s| s.phase == Phase::Playing)
                {
                    return None;
                }
                // Native buttons may be clicked without moving focus. Bind
                // only the actual video panel, never the composer behind it.
                let focus = v.focus.clone();
                if !focus.contains_focused(w, cx) {
                    focus.focus(w, cx);
                }
                let message = self.video_message(v.target, w)?;
                self.video_note_binding(message, w, cx)
            })
        } else {
            None
        };
        let Some(v) = self.video_viewer.current.as_mut() else {
            return;
        };
        if v.dialog.is_none() || v.error.is_some() || v.state.is_none() {
            if let Some(binding) = binding {
                binding.revoke();
            }
            return;
        }
        revoke_note(v);
        let command = if let Some(binding) = binding {
            v.content_error = false;
            v.content_binding = Some(binding.clone());
            C::PlayNote(binding)
        } else {
            c
        };
        let Some(tx) = v.commands.as_ref() else {
            revoke_note(v);
            return;
        };
        if tx.try_send(command).is_err() {
            stop_worker(v);
            drop_frame(v, w, cx);
            v.state = None;
            v.error = Some("The local video worker could not accept that action.".into());
            cx.notify();
        }
    }
    fn seek_video(&mut self, token: u64, delta: i64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self
            .video_viewer
            .current
            .as_ref()
            .filter(|v| v.token == token)
            .and_then(|v| v.state)
        else {
            return;
        };
        if let Some(target) = seek_target(state.position_us, state.metadata.duration_us, delta) {
            self.video_command(token, C::Seek(target), w, cx);
        }
    }
    fn receive_video(&mut self, token: u64, event: E, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self
            .video_viewer
            .current
            .as_ref()
            .filter(|v| v.token == token)
        else {
            // A stale worker's terminal event may free the singleton gate.
            // It never installs image/state in a newer view.
            if matches!(event, E::Closed) {
                cx.notify();
            }
            return;
        };
        if !self.video_current_matches(v, w) {
            self.dismiss_video(w, cx);
            return;
        }
        let v = self.video_viewer.current.as_mut().unwrap();
        let (event, witness) = match event {
            E::NoteFrame {
                state,
                frame,
                witness,
            } => {
                if v.source.note().is_none() {
                    v.error = Some("Unexpected note frame for this local media source.".into());
                }
                let matching = v
                    .content_binding
                    .as_ref()
                    .is_some_and(|b| witness.matches(b, &v.proof, state, &frame));
                (E::Frame { state, frame }, matching.then_some(witness))
            }
            event => (event, None),
        };
        match event {
            E::Frame { state, frame } if v.error.is_none() => {
                if !v.source.accepts(state)
                    || v.state.is_some_and(|old| old.metadata != state.metadata)
                {
                    v.error = Some("The decoded video metadata changed unexpectedly.".into());
                } else {
                    match frame_image(state, frame, v.source) {
                        Ok(image) => {
                            drop_frame(v, w, cx);
                            v.image = Some(image);
                            v.state = Some(state);
                            v.content_witness = witness;
                        }
                        Err(e) => v.error = Some(e),
                    }
                }
            }
            E::State(state) if v.error.is_none() => {
                if !v.source.accepts(state)
                    || !valid_state(state)
                    || v.state.is_none_or(|old| old.metadata != state.metadata)
                {
                    v.error = Some("The video worker returned an invalid playback state.".into());
                } else {
                    if state.phase != Phase::Playing {
                        // Prepared, paused and ended frames are not viewed evidence.
                        v.content_witness = None;
                    }
                    v.state = Some(state);
                }
            }
            E::Failed(reason) => v.error = Some(reason),
            E::Closed => {
                v.commands = None;
                if v.error.is_none() {
                    v.error = Some(
                        "The local video worker closed before the preview was stopped.".into(),
                    );
                }
            }
            _ => {}
        }
        if v.error.is_some() {
            stop_worker(v);
            drop_frame(v, w, cx);
            v.state = None;
        }
        cx.notify();
    }
    // Called only by the actual successful, fully clipped native image paint.
    pub(crate) fn present_note_frame(
        &mut self,
        token: u64,
        witness: FrameWitness,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let valid = self.video_viewer.current.as_ref().is_some_and(|v| {
            v.token == token
                && v.dialog.is_some()
                && v.content_witness.as_ref() == Some(&witness)
                && v.image.is_some()
                && v.focus.contains_focused(w, cx)
                && v.state.is_some_and(|s| s.phase == Phase::Playing)
                && v.error.is_none()
                && w.has_active_dialog(cx)
                && !w.has_active_sheet(cx)
                && self.video_current_matches(v, w)
                && v.content_binding.as_ref().is_some_and(|b| {
                    self.video_message(v.target, w)
                        .is_some_and(|m| self.video_note_scope_valid(b, m, w, cx))
                })
        });
        if !valid {
            return;
        }
        let Some(proof) = witness.present() else {
            return;
        };
        if let Some(v) = &mut self.video_viewer.current {
            v.content_witness = None;
        }
        if !self.command(
            telegram_core::Command::ContentOpen(telegram_core::content_open::Command::Viewed(
                proof,
            )),
            cx,
        ) {
            self.video_viewer.revoke_content_proof();
        }
    }
    pub(crate) fn reconcile_video_content_open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let valid = self.video_viewer.current.as_ref().is_none_or(|v| {
            v.content_binding.as_ref().is_none_or(|b| {
                v.dialog.is_some()
                    && v.focus.contains_focused(w, cx)
                    && self.video_current_matches(v, w)
                    && self
                        .video_message(v.target, w)
                        .is_some_and(|m| self.video_note_scope_valid(b, m, w, cx))
            })
        });
        if !valid {
            self.video_viewer.revoke_content_proof();
        }
    }
    fn video_closed(&mut self, token: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .video_viewer
            .current
            .as_ref()
            .is_some_and(|v| v.token == token)
        {
            let mut v = self.video_viewer.current.take().unwrap();
            stop_worker(&mut v);
            drop_frame(&mut v, w, cx);
            cx.notify();
        }
    }
    pub(crate) fn dismiss_video(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut v) = self.video_viewer.current.take() {
            stop_worker(&mut v);
            drop_frame(&mut v, w, cx);
            if let Some(dialog) = v.dialog {
                w.close_dialog_by_id(dialog, cx);
            }
            cx.notify();
        }
    }
    pub(crate) fn dismiss_hidden_animation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .video_viewer
            .current
            .as_ref()
            .is_some_and(|v| v.source.animation())
        {
            self.dismiss_video(w, cx);
        }
    }
    pub(crate) fn reconcile_video(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .video_viewer
            .current
            .as_ref()
            .is_some_and(|v| !self.video_current_matches(v, w))
        {
            self.dismiss_video(w, cx);
            return;
        }
        if let Some(target) = self.video_viewer.current.as_ref().map(|v| v.target) {
            let source = self
                .video_message(target, w)
                .and_then(|m| eligible(m, target));
            if let (Some(v), Some(source)) = (&mut self.video_viewer.current, source) {
                v.source = source;
                if source.note().is_some_and(|note| note.viewed()) {
                    revoke_note(v);
                    v.content_error = false;
                }
            }
        }
    }
}

pub(crate) fn video_control(
    m: &Message,
    t: MediaTarget,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> AnyElement {
    let Some(source) = eligible(m, t) else {
        return div().into_any_element();
    };
    if !video::available() {
        return div()
            .id((
                match source {
                    PlaybackSource::Note(_) => "video-note-unavailable",
                    PlaybackSource::Animation(_) => "animation-unavailable",
                    PlaybackSource::Video => "video-unavailable",
                },
                m.id as u64,
            ))
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(match source {
                PlaybackSource::Note(_) => {
                    "Video message playback requires the native-video build."
                }
                PlaybackSource::Animation(_) => {
                    "Local animation playback requires the native-video build."
                }
                PlaybackSource::Video => "Local MP4 playback requires the native-video build.",
            })
            .test_support()
            .into_any_element();
    }
    let disabled = owner.upgrade().is_none_or(|v| {
        !v.read(cx).video_viewer.can_open()
            || !v.read(cx).video_context_ready(t)
            || v.read(cx).video_viewer.active()
            || !v.read(cx).photo_viewer.available()
    });
    let weak = owner.clone();
    Button::new((
        match source {
            PlaybackSource::Note(_) => "view-video-note",
            PlaybackSource::Animation(_) => "view-animation",
            PlaybackSource::Video => "view-video",
        },
        m.id as u64,
    ))
    .small()
    .ghost()
    .label(match source {
        PlaybackSource::Note(_) => "Open video message",
        PlaybackSource::Animation(_) => "Preview animation",
        PlaybackSource::Video => "Preview MP4",
    })
    .disabled(disabled)
    .on_click(move |_, w, cx| {
        let _ = weak.update(cx, |v, cx| v.view_video(t, w, cx));
    })
    .into_any_element()
}

fn preview_layout(w: &Window, hint: Option<(u32, u32)>, source: PlaybackSource) -> Preview {
    let viewport = w.viewport_size();
    Preview::for_window(
        (f32::from(viewport.width), f32::from(viewport.height)),
        f32::from(w.rem_size()),
        hint,
        source.note().is_some(),
    )
}
fn stamp(us: u64) -> String {
    let ms = us / 1000;
    format!("{}:{:02}.{}", ms / 60000, (ms / 1000) % 60, (ms / 100) % 10)
}
struct VideoPanel {
    owner: WeakEntity<Desktop>,
    token: u64,
    _updates: Subscription,
}
impl Render for VideoPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let Some(v) = owner
            .read(cx)
            .video_viewer
            .current
            .as_ref()
            .filter(|v| v.token == self.token)
        else {
            return div().into_any_element();
        };
        let token = self.token;
        let mut body = v_flex().gap_3().w_full().track_focus(&v.focus);
        if let Some(reason) = &v.error {
            body = body
                .child(div().font_semibold().child(match v.source {
                    PlaybackSource::Note(_) => "Unable to play this video message",
                    PlaybackSource::Animation(_) => "Unable to preview this animation",
                    PlaybackSource::Video => "Unable to preview this video",
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(reason.clone()),
                );
        } else if let (Some(s), Some(image)) = (v.state, v.image.clone()) {
            let (frame_w, frame_h) = preview_layout(w, v.layout_hint, v.source)
                .frame(s.metadata.width, s.metadata.height);
            let dimensions = size(px(frame_w), px(frame_h));
            let progress = (s.position_us as f32 / s.metadata.duration_us as f32).clamp(0., 1.);
            let toggle = self.owner.clone();
            let back = self.owner.clone();
            let forward = self.owner.clone();
            let action = if s.phase == Phase::Playing {
                C::Pause
            } else {
                C::Play
            };
            let audible = s.metadata.audio_frames.is_some();
            let label = match (s.phase, audible) {
                (Phase::Paused, true) => "Play with sound",
                (Phase::Ended, true) => "Replay with sound",
                (Phase::Paused, false) => "Play",
                (Phase::Playing, _) => "Pause",
                (Phase::Ended, false) => "Replay",
            };
            let position = format!(
                "{} / {}",
                stamp(s.position_us),
                stamp(s.metadata.duration_us)
            );
            body = body
                .child(
                    div()
                        .id("decoded-video")
                        .role(Role::Image)
                        .aria_label(format!(
                            "Decoded {}, {} by {} pixels",
                            v.source.label(),
                            s.metadata.width,
                            s.metadata.height
                        ))
                        .w(dimensions.width)
                        .mx_auto()
                        .flex()
                        .justify_center()
                        .when(v.source.note().is_none(), |this| this.bg(cx.theme().muted))
                        .child({
                            if let Some(witness) = v.content_witness.clone() {
                                crate::video_content_ui::painted_note_image(
                                    self.owner.clone(),
                                    token,
                                    witness,
                                    image,
                                    dimensions,
                                    v.focus.clone(),
                                )
                            } else {
                                img(image)
                                    .w(dimensions.width)
                                    .h(dimensions.height)
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            }
                        })
                        .test_support(),
                )
                .child(
                    div()
                        .id("video-position")
                        .text_sm()
                        .child(position.clone())
                        .test_support(),
                )
                .child(
                    div()
                        .id("video-progress")
                        .role(Role::ProgressIndicator)
                        .aria_label(position)
                        .w_full()
                        .h(px(4.))
                        .rounded_full()
                        .bg(cx.theme().muted)
                        .child(
                            div()
                                .h_full()
                                .w(relative(progress))
                                .rounded_full()
                                .bg(cx.theme().primary),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(Button::new("video-play").primary().label(label).on_click(
                            move |_, w, cx| {
                                let _ = toggle.update(cx, |v, cx| {
                                    v.video_command(token, action.clone(), w, cx)
                                });
                            },
                        ))
                        .child(
                            Button::new("video-back")
                                .ghost()
                                .label("−10s")
                                .accessibility_label("Seek back ten seconds")
                                .disabled(
                                    seek_target(s.position_us, s.metadata.duration_us, -10)
                                        .is_none(),
                                )
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        back.update(cx, |v, cx| v.seek_video(token, -10, w, cx));
                                }),
                        )
                        .child(
                            Button::new("video-forward")
                                .ghost()
                                .label("+10s")
                                .accessibility_label("Seek forward ten seconds")
                                .disabled(
                                    seek_target(s.position_us, s.metadata.duration_us, 10)
                                        .is_none(),
                                )
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        forward.update(cx, |v, cx| v.seek_video(token, 10, w, cx));
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} × {} · {}",
                            s.metadata.width,
                            s.metadata.height,
                            if audible {
                                "H.264 MP4 · AAC audio"
                            } else {
                                "Silent H.264 MP4 · No audio"
                            }
                        )),
                );
        } else {
            body = body.child(
                v_flex()
                    .min_h(px(112.))
                    .items_center()
                    .justify_center()
                    .child(div().text_sm().child(match v.source {
                        PlaybackSource::Note(_) => "Decoding downloaded video message…",
                        PlaybackSource::Animation(_) => "Decoding downloaded animation…",
                        PlaybackSource::Video => "Decoding downloaded MP4…",
                    })),
            );
        }
        if let Some(note) = v.source.note() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if note.viewed() {
                        "Viewed in Telegram"
                    } else if v.content_error {
                        "Telegram did not confirm the viewed status"
                    } else {
                        "Not yet marked viewed in Telegram"
                    }),
            );
        }
        let weak = self.owner.clone();
        body.child(
            h_flex().justify_end().child(
                Button::new("video-stop")
                    .label("Stop and close")
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            if v.video_viewer
                                .current
                                .as_ref()
                                .is_some_and(|r| r.token == token)
                            {
                                v.dismiss_video(w, cx);
                            }
                        });
                    }),
            ),
        )
        .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests", unix))]
pub(crate) mod fixtures {
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    use telegram_core::{
        Message,
        media::{LocalMedia, MediaAttachment},
    };
    pub(crate) const BARS: &[u8] =
        include_bytes!("../crates/telegram-core/tests/fixtures/synthetic-bars.mp4");
    pub(crate) struct Fixture {
        root: PathBuf,
        path: PathBuf,
        size: usize,
    }
    impl Fixture {
        pub(crate) fn new() -> Self {
            Self::from_bytes(BARS)
        }
        pub(crate) fn note() -> Self {
            Self::from_bytes(include_bytes!(
                "../crates/telegram-core/tests/fixtures/synthetic-video-note.mp4"
            ))
        }
        pub(crate) fn note_message(
            &self,
            id: i64,
            saving: bool,
            viewed: bool,
            downloaded: bool,
        ) -> Message {
            self.note_message_with_geometry(id, saving, viewed, downloaded, 160, 2)
        }
        pub(crate) fn note_message_with_geometry(
            &self,
            id: i64,
            saving: bool,
            viewed: bool,
            downloaded: bool,
            length: u32,
            duration: u32,
        ) -> Message {
            let raw = serde_json::json!({
                "@type":"message","id":id,"chat_id":11,"is_outgoing":false,"is_channel_post":false,
                "can_be_saved":saving,"topic_id":null,"sending_state":null,"scheduling_state":null,
                "restriction_info":null,"suggested_post_info":null,"paid_message_star_count":0,
                "is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"media_album_id":"0",
                "self_destruct_type":null,"self_destruct_in":0.0,"ephemeral_message_id":0,
                "content":{"@type":"messageVideoNote","is_viewed":viewed,"is_secret":false,
                    "video_note":{"@type":"videoNote","duration":duration,"length":length,"waveform":"",
                    "minithumbnail":null,"thumbnail":null,"speech_recognition_result":null,
                    "video":{"@type":"file","id":83,"size":self.size,
                    "local":{"@type":"localFile","can_be_downloaded":!downloaded,"is_downloading_active":false,"is_downloading_completed":downloaded},
                    "remote":{"@type":"remoteFile"}}}}
            });
            let media = MediaAttachment::from_message(&raw).unwrap();
            Message {
                id,
                chat_id: 11,
                timestamp: 1798688000,
                sender: "Reviewer".into(),
                outgoing: false,
                text: "Video message".into(),
                is_text: false,
                formatting: Default::default(),
                reply_to_id: None,
                contact_card: None,
                channel_post: false,
                comment_count: None,
                media: Some(media),
                album: None,
                static_location: None,
                local_media: if saving && downloaded {
                    LocalMedia::verified_test_download(&self.root, &self.path, 83)
                } else {
                    None
                },
                reactions: None,
                poll: None,
                bot_keyboard: None,
            }
        }
        #[cfg(feature = "native-video")]
        pub(crate) fn audible() -> Self {
            Self::from_bytes(include_bytes!(
                "../crates/telegram-core/tests/fixtures/synthetic-av-sync.mp4"
            ))
        }
        fn from_bytes(bytes: &[u8]) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "sedge-video-ui-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let path = root.join("synthetic-bars.mp4");
            fs::write(&path, bytes).unwrap();
            Self {
                root,
                path,
                size: bytes.len(),
            }
        }
        pub(crate) fn animation_message(
            &self,
            id: i64,
            saving: bool,
            complete: bool,
            mime: &str,
            spoiler: bool,
        ) -> Message {
            let raw = serde_json::json!({"@type":"message","id":id,"chat_id":11,"can_be_saved":saving,"is_outgoing":false,"is_channel_post":false,"media_album_id":"0","is_paid_star_suggested_post":false,"is_paid_gram_suggested_post":false,"paid_message_star_count":0,"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{"@type":"messageAnimation","is_secret":false,"has_spoiler":spoiler,"caption":{"@type":"formattedText","text":"","entities":[]},"animation":{"@type":"animation","duration":2,"width":160,"height":90,"mime_type":mime,"file_name":"Synthetic geometric motion","animation":{"@type":"file","id":81,"size":self.size,"local":{"@type":"localFile","can_be_downloaded":!complete,"is_downloading_completed":complete},"remote":{"@type":"remoteFile"}}}}});
            let mut message = self.message(id, saving);
            message.text = "Animation".into();
            message.media = MediaAttachment::from_message(&raw);
            if !complete || !saving {
                message.local_media = None;
            }
            message
        }
        pub(crate) fn message(&self, id: i64, saving: bool) -> Message {
            let raw = serde_fixture(self.size, saving);
            let media = MediaAttachment::from_message(&raw.parse().unwrap()).unwrap();
            Message {
                id,
                chat_id: 11,
                timestamp: 1_800_000_000,
                sender: "Reviewer".into(),
                outgoing: false,
                text: "Video".into(),
                is_text: false,
                formatting: Default::default(),
                reply_to_id: None,
                contact_card: None,
                channel_post: false,
                comment_count: None,
                media: Some(media),
                album: None,
                static_location: None,
                local_media: LocalMedia::verified_test_download(&self.root, &self.path, 81),
                reactions: None,
                poll: None,
                bot_keyboard: None,
            }
        }
    }
    fn serde_fixture(size: usize, saving: bool) -> String {
        format!(
            r#"{{"@type":"message","can_be_saved":{saving},"self_destruct_in":0.0,"ephemeral_message_id":0,"content":{{"@type":"messageVideo","is_secret":false,"caption":{{"@type":"formattedText","text":"","entities":[]}},"video":{{"@type":"video","duration":2,"width":160,"height":90,"mime_type":"video/mp4","file_name":"synthetic-bars.mp4","video":{{"@type":"file","id":81,"size":{size},"local":{{"@type":"localFile","is_downloading_completed":true}},"remote":{{"@type":"remoteFile"}}}}}}}}}}"#
        )
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
mod note_geometry_tests {
    use super::mask_round_pixels;
    #[test]
    fn round_note_alpha_only_discards_exterior_pixels() {
        let mut pixels = vec![255; 160 * 160 * 4];
        mask_round_pixels(&mut pixels, 160);
        assert_eq!(&pixels[..4], &[0, 0, 0, 0]);
        assert_eq!(&pixels[(80 * 160 + 80) * 4..][..4], &[255; 4]);
        assert_eq!(&pixels[(80 * 160) * 4..][..4], &[255; 4]);
        assert_eq!(&pixels[(160 * 160 - 1) * 4..], &[0; 4]);
        let count = pixels.chunks_exact(4).filter(|p| p[3] == 255).count();
        assert!((20_000..20_200).contains(&count));
    }
}
