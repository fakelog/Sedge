//! One verified native edit lane. Until the exact grant arrives the ordinary
//! composer is untouched. The edit text and formatting never enter a chat draft.
use crate::{
    desktop::Desktop,
    message_actions::{ComposeIntent, Target},
    rich_text::EditFormatting,
};
use gpui_kit::{component::*, *};
use telegram_core::{
    Command, Message, TextEditGrant, TextEditOutcome, TextFormatting, TextSpan, validate_draft,
};

pub(crate) struct EditRequest {
    target: Target,
    generation: u64,
    epoch: u64,
}
pub(crate) enum EditPhase {
    Editing,
    Submitting { cancel_requested: bool },
    Interrupted(String),
    Unknown(String),
}
fn normalized(spans: &[TextSpan]) -> Vec<TextSpan> {
    let mut spans = spans.to_vec();
    spans.sort_by_key(|s| (s.range.start, s.range.end, s.kind as u8));
    spans
}
pub(crate) fn supported_source(m: &Message) -> bool {
    m.is_text
        && !matches!(m.formatting, TextFormatting::Invalid)
        && validate_draft(&m.text, m.formatting.spans()).is_ok()
}
fn same_source(m: &Message, text: &str, spans: &[TextSpan]) -> bool {
    supported_source(m) && m.text == text && normalized(m.formatting.spans()) == normalized(spans)
}
impl Desktop {
    pub(crate) fn edit_lane_busy(&self) -> bool {
        self.message_tools.edit_request.is_some()
            || self.message_tools.intents.values().any(|i| {
                matches!(
                    i,
                    ComposeIntent::Edit {
                        phase: EditPhase::Editing
                            | EditPhase::Submitting { .. }
                            | EditPhase::Unknown(_),
                        ..
                    }
                )
            })
    }
    pub(crate) fn edit_request_in(&self, id: i64) -> bool {
        self.message_tools
            .edit_request
            .as_ref()
            .is_some_and(|r| r.target.chat == id)
    }
    /// One current chat's exact text-edit owner. Even an interrupted editor
    /// retains its review surface until the user deliberately leaves it.
    /// Hidden media actions cannot replace or abandon that draft.
    pub(crate) fn edit_media_scope_busy(&self, chat: i64) -> bool {
        self.edit_request_in(chat)
            || matches!(
                self.message_tools.intents.get(&chat),
                Some(ComposeIntent::Edit { .. })
            )
    }
    fn edit_context(&self, id: i64) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(id)
            && !self.scoped_history_active()
            && !self.settings.visible()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.bot_keyboard.active()
            && !self.bot_keyboard.pending()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.voice_recorder.active_work()
            && !self.attachments.reviewing(id)
            && !self.attachments.picker_in_progress()
            && !self.attachments.sticker_work_active()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.exports.busy()
    }
    fn edit_surface(&self, id: i64, w: &mut Window, cx: &mut App) -> bool {
        self.edit_context(id) && (!Self::narrow(w) || !self.show_inbox) && !w.has_active_sheet(cx)
    }
    pub(crate) fn edit_formatting_allowed(&self, id: i64, cx: &App) -> bool {
        self.edit_context(id)
            && !self.composer.read(cx).is_composing()
            && matches!(self.message_tools.intents.get(&id),
                Some(ComposeIntent::Edit{target,original,original_spans,phase:EditPhase::Editing,..})
                    if self.target_message(*target).is_some_and(|m|same_source(m,original,original_spans)))
    }
    pub(crate) fn edit_valid(&self, id: i64, text: &str) -> bool {
        matches!(self.message_tools.intents.get(&id),
            Some(ComposeIntent::Edit{target,original,original_spans,text:stored,formatting,phase:EditPhase::Editing,..})
                if self.target_message(*target).is_some_and(|m|same_source(m,original,original_spans))
                  && stored==text
                  && formatting.spans(text).is_ok_and(|spans|
                    validate_draft(text,&spans).is_ok() && (original!=text||normalized(original_spans)!=normalized(&spans))))
    }
    pub(crate) fn request_text_edit(&mut self, t: Target, w: &mut Window, cx: &mut Context<Self>) {
        if self.edit_lane_busy()
            || !self.edit_surface(t.chat, w, cx)
            || !self.granted(t).is_some_and(|g| g.edit)
            || !self.target_message(t).is_some_and(supported_source)
            || self.message_tools.intents.contains_key(&t.chat)
            || self.conversation.is_sending(t.chat)
            || self.scoped_chat_busy(t.chat)
            || self.text_delivery.submitted_in(t.chat)
        {
            return;
        }
        let Some(generation) = self.message_tools.edit_sequence.checked_add(1) else {
            return;
        };
        self.message_tools.edit_sequence = generation;
        if self.command(
            Command::RequestTextEdit {
                chat_id: t.chat,
                message_id: t.message,
                generation,
            },
            cx,
        ) {
            self.message_tools.edit_request = Some(EditRequest {
                target: t,
                generation,
                epoch: self.session_id(),
            });
            self.message_tools.errors.remove(&t.chat);
            w.close_dialog(cx);
            cx.notify();
        }
    }
    pub(crate) fn text_edit_ready(
        &mut self,
        t: Target,
        generation: u64,
        result: Result<TextEditGrant, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.message_tools.edit_request.as_ref().is_some_and(|r| {
            r.target == t && r.generation == generation && r.epoch == self.session_id()
        }) {
            return;
        }
        self.message_tools.edit_request = None;
        if !self.edit_surface(t.chat, w, cx)
            || w.has_active_dialog(cx)
            || self.message_tools.intents.contains_key(&t.chat)
        {
            let _ = self.command(
                Command::CancelTextEdit {
                    chat_id: t.chat,
                    generation,
                },
                cx,
            );
            cx.notify();
            return;
        }
        match result {
            Ok(grant)
                if grant.token != 0
                    && self
                        .target_message(t)
                        .is_some_and(|m| same_source(m, &grant.text, &grant.spans)) =>
            {
                let token = grant.token;
                self.message_tools.intents.insert(
                    t.chat,
                    ComposeIntent::Edit {
                        target: t,
                        original: grant.text.clone(),
                        original_spans: grant.spans.clone(),
                        text: grant.text.clone(),
                        formatting: EditFormatting::new(grant.text, grant.spans),
                        generation,
                        token,
                        revision: 0,
                        phase: EditPhase::Editing,
                    },
                );
                self.message_tools.errors.remove(&t.chat);
                self.sync_composer(t.chat, w, cx);
                self.composer.update(cx, |s, cx| s.focus(w, cx));
            }
            Ok(_) => {
                let _ = self.command(
                    Command::CancelTextEdit {
                        chat_id: t.chat,
                        generation,
                    },
                    cx,
                );
                self.message_tools.errors.insert(
                    t.chat,
                    "The message changed before edit review. Open it again.".into(),
                );
            }
            Err(reason) => {
                self.message_tools.errors.insert(t.chat, reason);
            }
        }
        cx.notify();
    }
    pub(crate) fn edit_input(
        &mut self,
        id: i64,
        event: &gpui_kit::component::input::InputEditsEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, after)) = event.edits().last() else {
            return;
        };
        let value = after.to_string();
        if self.composer.read(cx).is_composing() || self.composer.read(cx).value().as_ref() != value
        {
            return;
        }
        if !self.edit_formatting_allowed(id, cx) || !self.ordinary_edit_surface(id, w, cx) {
            if let Some(ComposeIntent::Edit { text, .. }) = self.message_tools.intents.get(&id) {
                if text != &value {
                    self.sync_composer(id, w, cx);
                }
            }
            return;
        }
        if let Some(ComposeIntent::Edit {
            text,
            formatting,
            revision,
            ..
        }) = self.message_tools.intents.get_mut(&id)
        {
            for (edit, after) in event.edits() {
                formatting.apply(
                    edit.start_byte..edit.old_end_byte,
                    edit.new_end_byte,
                    &after.to_string(),
                );
            }
            *text = value;
            *revision = revision.saturating_add(1);
            cx.notify();
        }
    }
    pub(crate) fn submit_composer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.conversation.chat_id else {
            return;
        };
        if matches!(
            self.message_tools.intents.get(&id),
            Some(ComposeIntent::Edit { .. })
        ) {
            self.save_reviewed_edit(id, w, cx);
        } else if !self.edit_request_in(id) {
            self.send_text(cx);
        }
    }
    fn save_reviewed_edit(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.edit_surface(id, w, cx)
            || w.has_active_dialog(cx)
            || self.composer.read(cx).is_composing()
            || self.conversation.is_sending(id)
            || self.scoped_chat_busy(id)
            || self.text_delivery.submitted_in(id)
        {
            return;
        }
        let value = self.composer.read(cx).value().to_string();
        if !self.edit_valid(id, &value) {
            return;
        }
        let Some(ComposeIntent::Edit {
            target,
            generation,
            token,
            formatting,
            ..
        }) = self.message_tools.intents.get(&id)
        else {
            return;
        };
        let (t, generation, token) = (*target, *generation, *token);
        let Ok(spans) = formatting.spans(&value) else {
            return;
        };
        if self.command(
            Command::SaveTextEdit {
                chat_id: id,
                message_id: t.message,
                generation,
                token,
                text: value,
                spans,
            },
            cx,
        ) {
            if let Some(ComposeIntent::Edit { phase, .. }) = self.message_tools.intents.get_mut(&id)
            {
                *phase = EditPhase::Submitting {
                    cancel_requested: false,
                };
            }
            self.message_tools.edits_pending.insert(t);
            self.message_tools.errors.remove(&id);
            cx.notify();
        }
    }
    pub(crate) fn text_edit_result(
        &mut self,
        t: Target,
        generation: u64,
        token: u64,
        outcome: TextEditOutcome,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Native preflight can revoke a grant while the user is editing
        // (e.g. rights/connection/source changed). Preserve the attempted
        // text and isolate it from ordinary drafts instead of leaving a
        // stale editable surface pretending its grant is still current.
        if let TextEditOutcome::Rejected(reason) = &outcome {
            if let Some(ComposeIntent::Edit {
                target,
                generation: g,
                token: k,
                phase,
                ..
            }) = self.message_tools.intents.get_mut(&t.chat)
            {
                if *target == t
                    && *g == generation
                    && *k == token
                    && matches!(phase, EditPhase::Editing)
                {
                    *phase = EditPhase::Interrupted(reason.clone());
                    cx.notify();
                    return;
                }
            }
        }
        if !matches!(self.message_tools.intents.get(&t.chat),Some(ComposeIntent::Edit{target,generation:g,token:k,phase:EditPhase::Submitting{..},..}) if *target==t&&*g==generation&&*k==token)
            || !self.message_tools.edits_pending.contains(&t)
        {
            return;
        }
        match outcome {
            TextEditOutcome::Saved => {
                self.message_tools.edits_pending.remove(&t);
                self.message_tools.intents.remove(&t.chat);
                self.message_tools.errors.remove(&t.chat);
                if self.conversation.chat_id == Some(t.chat) {
                    self.sync_composer(t.chat, w, cx);
                }
            }
            TextEditOutcome::Rejected(reason) => {
                self.message_tools.edits_pending.remove(&t);
                if let Some(ComposeIntent::Edit { phase, .. }) =
                    self.message_tools.intents.get_mut(&t.chat)
                {
                    *phase = EditPhase::Interrupted(reason);
                }
            }
            TextEditOutcome::Unverified(reason) => {
                if let Some(ComposeIntent::Edit { phase, .. }) =
                    self.message_tools.intents.get_mut(&t.chat)
                {
                    *phase = EditPhase::Unknown(reason);
                }
                // The native owner remains reserved. No retry or alternate edit.
            }
        }
        cx.notify();
    }
    pub(crate) fn edit_status(&self, id: i64) -> Option<(&str, bool)> {
        if self.edit_request_in(id) {
            return Some(("Checking editable message…", false));
        }
        match self.message_tools.intents.get(&id) {
            Some(ComposeIntent::Edit {
                phase: EditPhase::Interrupted(reason) | EditPhase::Unknown(reason),
                ..
            }) => Some((reason, true)),
            Some(ComposeIntent::Edit {
                phase: EditPhase::Submitting { .. },
                ..
            }) => Some(("Waiting for Telegram to verify the saved edit…", false)),
            _ => None,
        }
    }
    pub(crate) fn edit_readonly(&self, id: i64) -> bool {
        self.edit_request_in(id)
            || matches!(
                self.message_tools.intents.get(&id),
                Some(ComposeIntent::Edit {
                    phase: EditPhase::Interrupted(_)
                        | EditPhase::Submitting { .. }
                        | EditPhase::Unknown(_),
                    ..
                })
            )
    }
    pub(crate) fn cancel_text_edit_for(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.edit_request_in(id) {
            let r = self.message_tools.edit_request.take().unwrap();
            let _ = self.command(
                Command::CancelTextEdit {
                    chat_id: id,
                    generation: r.generation,
                },
                cx,
            );
        }
        if let Some(ComposeIntent::Edit {
            generation,
            phase: EditPhase::Editing,
            ..
        }) = self.message_tools.intents.get(&id)
        {
            let generation = *generation;
            let _ = self.command(
                Command::CancelTextEdit {
                    chat_id: id,
                    generation,
                },
                cx,
            );
        }
    }
    fn interrupt_text_edit(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.edit_request_in(id) {
            let r = self.message_tools.edit_request.take().unwrap();
            let _ = self.command(
                Command::CancelTextEdit {
                    chat_id: id,
                    generation: r.generation,
                },
                cx,
            );
        }
        let Some(ComposeIntent::Edit {
            generation, phase, ..
        }) = self.message_tools.intents.get_mut(&id)
        else {
            return;
        };
        let generation = *generation;
        match phase {
            EditPhase::Editing => *phase = EditPhase::Interrupted(
                "Review ended. Copy your changes if needed, then cancel and reopen the message."
                    .into(),
            ),
            EditPhase::Submitting { cancel_requested } if !*cancel_requested => {
                *cancel_requested = true
            }
            _ => return,
        }
        let _ = self.command(
            Command::CancelTextEdit {
                chat_id: id,
                generation,
            },
            cx,
        );
        cx.notify();
    }
    pub(crate) fn interrupt_text_edit_scope(&mut self, cx: &mut Context<Self>) {
        let mut ids = self
            .message_tools
            .intents
            .keys()
            .copied()
            .collect::<Vec<_>>();
        if let Some(r) = self.message_tools.edit_request.as_ref() {
            ids.push(r.target.chat);
        }
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            self.interrupt_text_edit(id, cx);
        }
    }
    pub(crate) fn interrupt_text_edit_for_actions(
        &mut self,
        _target: Target,
        cx: &mut Context<Self>,
    ) {
        self.interrupt_text_edit_scope(cx);
    }
    pub(crate) fn reconcile_text_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut ids = Vec::new();
        if let Some(r) = self
            .message_tools
            .edit_request
            .as_ref()
            .filter(|r| !self.edit_surface(r.target.chat, w, cx) || w.has_active_dialog(cx))
        {
            ids.push(r.target.chat);
        }
        for (&id, intent) in &self.message_tools.intents {
            if let ComposeIntent::Edit {
                target,
                original,
                original_spans,
                phase,
                ..
            } = intent
            {
                if !self.edit_surface(id, w, cx)
                    || matches!(phase, EditPhase::Editing)
                        && !self
                            .target_message(*target)
                            .is_some_and(|m| same_source(m, original, original_spans))
                {
                    ids.push(id);
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            self.interrupt_text_edit(id, cx);
        }
    }
}
