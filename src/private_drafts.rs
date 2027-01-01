//! Opt-in device retention. Draft snapshots are never sent to Telegram.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{button::*, *},
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashMap;
use telegram_core::{
    AuthStage, Command,
    drafts::{DraftCommand as C, DraftEvent as E, DraftText},
    forum::{ConversationKey, ConversationScope},
};

pub(crate) fn chat_key(chat_id: i64) -> ConversationKey {
    ConversationKey {
        chat_id,
        scope: ConversationScope::Chat,
    }
}
#[derive(Default)]
pub(crate) struct PrivateDrafts {
    ready: bool,
    initialized: bool,
    enabled: bool,
    generation: u64,
    sequence: u64,
    pending: bool,
    restored: HashMap<ConversationKey, DraftText>,
    owned: HashMap<ConversationKey, Owner>,
    discarding: HashMap<ConversationKey, u64>,
    errors: HashMap<ConversationKey, String>,
    problem: Option<String>,
    queued: HashMap<ConversationKey, PendingCapture>,
    timer: Option<Task<()>>,
    timer_sequence: u64,
}
struct PendingCapture {
    model_revision: u64,
    draft: Option<DraftText>,
}
struct Owner {
    revision: u64,
    model_revision: u64,
    present: bool,
}
impl PrivateDrafts {
    pub(crate) fn switch_busy(&self) -> bool {
        self.pending || !self.discarding.is_empty()
    }
    /// A cloud copy must not supersede an older device-retained draft or an
    /// unsettled local write, even if the visible editor happens to be empty.
    pub(crate) fn permits_cloud_copy(&self, chat: i64) -> bool {
        let key = chat_key(chat);
        self.initialized
            && self.ready
            && !self.pending
            && !self.restored.contains_key(&key)
            && !self.discarding.contains_key(&key)
            && !self.queued.contains_key(&key)
            && !self.errors.contains_key(&key)
            && !self.owned.get(&key).is_some_and(|o| o.present)
    }

    fn drop_capture(&mut self) {
        self.queued.clear();
        self.timer = None;
    }
    fn available(&self) -> bool {
        self.ready && self.enabled && !self.pending
    }
    fn reserve(&mut self) -> Option<u64> {
        self.sequence = self.sequence.checked_add(1)?;
        Some(self.sequence)
    }
    fn take_restore(&mut self, key: ConversationKey) -> Option<DraftText> {
        if !self.available() {
            return None;
        }
        self.restored.remove(&key)
    }
    fn mark_restored(&mut self, key: ConversationKey, model_revision: u64) {
        self.owned.insert(
            key,
            Owner {
                revision: 0,
                model_revision,
                present: true,
            },
        );
        self.errors.remove(&key);
    }
}
impl Desktop {
    pub(crate) fn receive_private_drafts(&mut self, event: E, cx: &mut Context<Self>) {
        match event {
            E::Status { generation, result }
                if self.stage == Some(AuthStage::Ready)
                    && generation == self.private_drafts.generation
                    && (self.private_drafts.pending || !self.private_drafts.initialized) =>
            {
                let state = &mut self.private_drafts;
                state.drop_capture();
                state.pending = false;
                state.initialized = true;
                match result {
                    Ok(snapshot) => {
                        state.ready = true;
                        state.enabled = snapshot.enabled;
                        state.restored = snapshot.values.into_iter().collect();
                        state.owned.clear();
                        state.discarding.clear();
                        state.errors.clear();
                        state.problem = None;
                    }
                    Err(reason) => {
                        state.ready = false;
                        state.enabled = false;
                        state.restored.clear();
                        state.owned.clear();
                        state.discarding.clear();
                        state.problem = Some(reason);
                    }
                }
            }
            E::Written {
                generation,
                key,
                revision,
                result,
            } if generation == self.private_drafts.generation => {
                let state = &mut self.private_drafts;
                if state.discarding.get(&key) == Some(&revision) {
                    state.discarding.remove(&key);
                    match result {
                        Ok(()) => {
                            state.restored.remove(&key);
                            state.errors.remove(&key);
                        }
                        Err(reason) => {
                            state.errors.insert(key, reason);
                        }
                    }
                } else if state
                    .owned
                    .get(&key)
                    .is_some_and(|p| p.revision == revision)
                {
                    if let Err(reason) = result {
                        state.owned.remove(&key);
                        state.errors.insert(key, reason);
                    } else {
                        state.errors.remove(&key);
                    }
                }
            }
            E::LogoutCleanupFailed => {
                // Separate from successful native logout. Do not claim all
                // local copies were erased if authenticated deletion failed.
                self.account.signout_error = Some(
                    "Signed out, but private draft copies could not be removed from this profile."
                        .into(),
                );
            }
            _ => {}
        }
        cx.notify();
    }
    fn configure_private_drafts(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !self.workspace_ready()
            || !self.settings.drafts_visible()
            || !self.private_drafts.ready
            || self.private_drafts.pending
            || enabled == self.private_drafts.enabled
        {
            return;
        }
        let Some(generation) = self.private_drafts.generation.checked_add(1) else {
            return;
        };
        if self.command(
            Command::PrivateDrafts(C::Configure {
                generation,
                enabled,
            }),
            cx,
        ) {
            self.private_drafts.drop_capture();
            self.private_drafts.generation = generation;
            self.private_drafts.pending = true;
            self.private_drafts.problem = None;
            cx.notify();
        }
    }
    pub(crate) fn draft_settings_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.private_drafts;
        v_flex().gap_3()
            .child(div().font_semibold().child("Keep drafts on this device"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Off by default. Keep new ordinary-chat and topic text drafts in encrypted local storage for this account. Supported text formatting is preserved. Replies, edits and attachments are not saved."))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Sedge does not publish these drafts to Telegram. Telegram may still deliver drafts from your account. The local encryption key lives in the same private profile; it does not protect against someone with access to that profile."))
            .child(div().text_sm().child(if state.enabled{"Device retention is on."}else if state.ready{"Device retention is off."}else{"Device retention is not available."}))
            .when_some(state.problem.clone(),|el,e|el.child(div().text_sm().text_color(cx.theme().danger).child(e)))
            .child(h_flex().gap_2().flex_wrap().when(state.enabled,|el|el.child(Button::new("disable-private-drafts")
                .label("Stop keeping drafts…").disabled(state.pending || !state.ready).on_click(cx.listener(|view,_,w,cx|view.confirm_disable_drafts(w,cx)))))
                .when(!state.enabled,|el|el.child(Button::new("enable-private-drafts").primary().label("Keep drafts on this device")
                    .loading(state.pending).disabled(state.pending || !state.ready)
                    .on_click(cx.listener(|view,_,w,cx| {
                        if !w.has_active_dialog(cx) && !w.has_active_sheet(cx) {
                            view.configure_private_drafts(true,cx);
                        }
                    })))))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Enabling saves future committed edits, not drafts already open. Turning it off removes the saved copies but keeps your current in-memory text. A normal close keeps retained drafts; confirmed sign-out removes them."))
            .into_any_element()
    }
    fn confirm_disable_drafts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.drafts_visible()
            || !self.private_drafts.available()
            || !self.workspace_ready()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        self.stop_outgoing_typing();
        let session = self.session_id();
        let generation = self.private_drafts.generation;
        let owner = cx.weak_entity();
        self.suspend_sponsored(cx);
        w.open_dialog(cx,move|dialog,_,_|{
            let owner=owner.clone();
            dialog.title("Stop keeping drafts?").child(v_flex().gap_3()
                .child("Remove this account’s retained device copies. Open draft text stays in memory.")
                .child(h_flex().justify_end().gap_2()
                    .child(Button::new("cancel-disable-drafts").label("Cancel").on_click(|_,w,cx|w.close_dialog(cx)))
                    .child(Button::new("confirm-disable-drafts").danger().label("Remove saved copies").on_click(move|_,w,cx|{
                        let _=owner.update(cx,|view,cx| {
                            if view.session_id() == session && view.private_drafts.generation == generation
                                && w.has_active_dialog(cx) && !w.has_active_sheet(cx) {
                                view.configure_private_drafts(false,cx);
                            }
                        });
                        w.close_dialog(cx);
                    }))))
        });
    }
    pub(crate) fn restore_ordinary_if_pristine(&mut self, id: i64) {
        let key = chat_key(id);
        if self.conversation.revision(id) != 0
            || !self.conversation.draft(id).is_empty()
            || self.message_tools.intents.contains_key(&id)
        {
            return;
        }
        self.restore_ordinary(id, key);
    }
    fn restore_ordinary(&mut self, id: i64, key: ConversationKey) {
        if let Some(draft) = self.private_drafts.take_restore(key) {
            self.rich.restore(id, draft.text.clone(), draft.spans);
            self.conversation.record_edit(id, draft.text);
            self.private_drafts
                .mark_restored(key, self.conversation.revision(id));
        }
    }
    pub(crate) fn restore_topic_if_pristine(&mut self, key: ConversationKey) {
        if self.forum_view.draft_revision(key) != 0 || !self.forum_view.draft(key).is_empty() {
            return;
        }
        self.restore_topic(key);
    }
    fn restore_topic(&mut self, key: ConversationKey) {
        if let Some(draft) = self.private_drafts.take_restore(key) {
            self.forum_view.record_edit(key, draft.text, true);
            self.private_drafts
                .mark_restored(key, self.forum_view.draft_revision(key));
        }
    }
    pub(crate) fn draft_context_clear(&self) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && self.photo_viewer.available()
            && !self.exports.busy()
            && !self.video_viewer.active()
            && self.discovery.search.is_none()
    }
    pub(crate) fn ordinary_edit_surface(&self, id: i64, w: &mut Window, cx: &mut App) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.voice_recorder.modal_active()
            && self.conversation.chat_id == Some(id)
            && (!Self::narrow(w) || !self.show_inbox)
            && !self.attachments.reviewing(id)
            && self.discovery.search.is_none()
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && self.composer.read(cx).focus_handle(cx).is_focused(w)
    }
    fn ordinary_capture_allowed(&self, id: i64, cx: &App) -> bool {
        self.draft_context_clear()
            && !self.scoped_history_active()
            && self.conversation.chat_id == Some(id)
            && !self.attachments.blocks_typing(id)
            && !self.message_tools.intents.contains_key(&id)
            && self.inbox.read(cx).delegate().can_send(id) == Some(true)
            && !self.composer.read(cx).is_composing()
    }
    pub(crate) fn capture_ordinary_draft(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.private_drafts.available() || !self.ordinary_capture_allowed(id, cx) {
            return;
        }
        let key = chat_key(id);
        let text = self.conversation.draft(id).to_owned();
        if self.composer.read(cx).value().as_ref() != text {
            return;
        }
        let revision = self.conversation.revision(id);
        let spans = match self.rich.spans(id, &text) {
            Ok(spans) => spans,
            Err(_) => {
                self.private_drafts.queued.remove(&key);
                self.private_drafts.errors.insert(
                    key,
                    "Current formatting could not be retained. An older saved copy may remain."
                        .into(),
                );
                cx.notify();
                return;
            }
        };
        self.queue_draft(
            key,
            revision,
            (!text.is_empty()).then_some(DraftText { text, spans }),
            cx,
        );
    }
    pub(crate) fn capture_topic_draft(&mut self, key: ConversationKey, cx: &mut Context<Self>) {
        if !self.private_drafts.available()
            || !self.draft_context_clear()
            || self.thread_view.active()
            || !self.forum_view.topic.as_ref().is_some_and(|t| {
                t.key == key
                    && self.topic_writable(key, t.generation, cx)
                    && !t.editor.read(cx).is_composing()
                    && t.editor.read(cx).value().as_ref() == self.forum_view.draft(key)
            })
        {
            return;
        }
        let text = self.forum_view.draft(key).to_owned();
        let revision = self.forum_view.draft_revision(key);
        self.queue_draft(
            key,
            revision,
            (!text.is_empty()).then_some(DraftText {
                text,
                spans: vec![],
            }),
            cx,
        );
    }
    /// Coalesce rapid edits; at most one disk snapshot per active scope
    /// in each short interval. Explicit send and normal close flush first.
    fn queue_draft(
        &mut self,
        key: ConversationKey,
        model_revision: u64,
        draft: Option<DraftText>,
        cx: &mut Context<Self>,
    ) {
        if !self.private_drafts.available()
            || !self.workspace_ready()
            || self.private_drafts.restored.contains_key(&key)
        {
            return;
        }
        if draft.as_ref().is_some_and(|v| {
            v.text.chars().take(4097).count() > 4096 || v.text.contains('\0') || v.spans.len() > 512
        }) {
            self.private_drafts.queued.remove(&key);
            self.private_drafts.errors.insert(
                key,
                "Current text is too large or cannot be retained. An older saved copy may remain."
                    .into(),
            );
            cx.notify();
            return;
        }
        if self.private_drafts.queued.len() >= 128 && !self.private_drafts.queued.contains_key(&key)
        {
            self.flush_private_drafts(cx);
        }
        self.private_drafts.queued.insert(
            key,
            PendingCapture {
                model_revision,
                draft,
            },
        );
        if self.private_drafts.timer.is_some() {
            return;
        }
        let Some(sequence) = self.private_drafts.timer_sequence.checked_add(1) else {
            return;
        };
        self.private_drafts.timer_sequence = sequence;
        let generation = self.private_drafts.generation;
        let epoch = self.session_id();
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(250));
        self.private_drafts.timer = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |this, cx| {
                if this.session_id() == epoch
                    && this.private_drafts.generation == generation
                    && this.private_drafts.timer_sequence == sequence
                {
                    this.flush_private_drafts(cx);
                }
            });
        }));
    }
    pub(crate) fn flush_private_drafts(&mut self, cx: &mut Context<Self>) {
        self.private_drafts.timer = None;
        let queued = std::mem::take(&mut self.private_drafts.queued);
        for (key, pending) in queued {
            self.persist_draft(key, pending.model_revision, pending.draft, cx);
        }
    }
    pub(crate) fn invalidate_pending_drafts(&mut self) {
        self.private_drafts.drop_capture();
    }
    fn persist_draft(
        &mut self,
        key: ConversationKey,
        model_revision: u64,
        draft: Option<DraftText>,
        cx: &mut Context<Self>,
    ) {
        if !self.private_drafts.available()
            || !self.workspace_ready()
            || self.private_drafts.restored.contains_key(&key)
        {
            return;
        }
        let Some(revision) = self.private_drafts.reserve() else {
            return;
        };
        let present = draft.is_some();
        if self.command(
            Command::PrivateDrafts(C::Write {
                generation: self.private_drafts.generation,
                key,
                revision,
                draft,
            }),
            cx,
        ) {
            self.private_drafts.owned.insert(
                key,
                Owner {
                    revision,
                    model_revision,
                    present,
                },
            );
        } else {
            self.private_drafts.owned.remove(&key);
            self.private_drafts.errors.insert(
                key,
                "Current changes could not be retained. An older saved copy may remain.".into(),
            );
        }
        cx.notify();
    }
    pub(crate) fn private_draft_delivered(
        &mut self,
        key: ConversationKey,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        // Never delete a newer draft, a different scope, or one retained
        // before a temporary reply/edit.
        if self
            .private_drafts
            .owned
            .get(&key)
            .is_some_and(|owner| owner.present && owner.model_revision == revision)
        {
            self.persist_draft(key, revision, None, cx);
        }
    }
    fn draft_control_scope(&self, key: ConversationKey, cx: &App) -> bool {
        if !self.private_drafts.available()
            || !self.private_drafts.restored.contains_key(&key)
            || self.private_drafts.discarding.contains_key(&key)
            || !self.draft_context_clear()
        {
            return false;
        }
        match key.scope {
            ConversationScope::Chat => {
                self.ordinary_capture_allowed(key.chat_id, cx)
                    && !self.conversation.is_sending(key.chat_id)
                    && !self.scoped_chat_busy(key.chat_id)
                    && !self.text_delivery.submitted_in(key.chat_id)
            }
            ConversationScope::Forum(_) => {
                !self.thread_view.active()
                    && self.forum_view.topic.as_ref().is_some_and(|t| {
                        t.key == key
                            && self.topic_writable(key, t.generation, cx)
                            && !t.editor.read(cx).is_composing()
                            && !self.scoped_chat_busy(key.chat_id)
                            && !self.text_delivery.submitted_in(key.chat_id)
                    })
            }
            _ => false,
        }
    }
    fn restore_current_saved_draft(
        &mut self,
        key: ConversationKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.draft_control_scope(key, cx)
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        self.stop_outgoing_typing();
        match key.scope {
            ConversationScope::Chat
                if self.composer.read(cx).value().is_empty()
                    && self.conversation.draft(key.chat_id).is_empty() =>
            {
                self.restore_ordinary(key.chat_id, key);
                self.sync_composer(key.chat_id, w, cx);
                self.focus_conversation(key.chat_id, w, cx);
            }
            ConversationScope::Forum(_)
                if self.forum_view.draft(key).is_empty()
                    && self
                        .forum_view
                        .topic
                        .as_ref()
                        .is_some_and(|t| t.editor.read(cx).value().is_empty()) =>
            {
                self.restore_topic(key);
                if let Some(t) = self.forum_view.topic.as_ref() {
                    let text = self.forum_view.draft(key).to_owned();
                    t.editor.update(cx, |s, cx| {
                        s.set_value(text, w, cx);
                        s.focus(w, cx)
                    });
                }
            }
            _ => return,
        }
        cx.notify();
    }
    fn discard_saved_draft(
        &mut self,
        key: ConversationKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.draft_control_scope(key, cx)
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        self.stop_outgoing_typing();
        let session = self.session_id();
        let generation = self.private_drafts.generation;
        let owner = cx.weak_entity();
        self.suspend_sponsored(cx);
        w.open_dialog(cx,move|dialog,_,_|{
            let owner=owner.clone();
            dialog.title("Remove saved draft?").child(v_flex().gap_3()
                .child("Remove the older device copy for this conversation. Your current input stays unchanged.")
                .child(h_flex().justify_end().gap_2()
                    .child(Button::new("cancel-discard-draft").label("Cancel").on_click(|_,w,cx|w.close_dialog(cx)))
                    .child(Button::new("confirm-discard-draft").danger().label("Remove saved copy").on_click(move|_,w,cx|{
                        let _=owner.update(cx,|view,cx|{
                            if view.session_id() == session && view.private_drafts.generation == generation
                                && view.draft_control_scope(key,cx) && w.has_active_dialog(cx)
                                && !w.has_active_sheet(cx) && (!Self::narrow(w) || !view.show_inbox) {
                                if let Some(revision)=view.private_drafts.reserve(){
                                    if view.command(Command::PrivateDrafts(C::Write{generation:view.private_drafts.generation,key,revision,draft:None}),cx){
                                        view.private_drafts.discarding.insert(key,revision);
                                        cx.notify();
                                    }
                                }
                            }
                        });
                        w.close_dialog(cx);
                    }))))
        });
    }
    pub(crate) fn draft_notice_visible(&self, key: ConversationKey) -> bool {
        self.private_drafts.restored.contains_key(&key)
            || self.private_drafts.errors.contains_key(&key)
    }
    pub(crate) fn private_draft_notice(
        &self,
        key: ConversationKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let conflict = self.private_drafts.restored.contains_key(&key);
        let empty = match key.scope {
            ConversationScope::Chat => self.composer.read(cx).value().is_empty(),
            _ => self.forum_view.draft(key).is_empty(),
        };
        let allowed = self.draft_control_scope(key, cx);
        v_flex().gap_1()
            .when_some(self.private_drafts.errors.get(&key).cloned(),|v,reason|v.child(div().text_xs().text_color(cx.theme().danger).child(reason)))
            .when(conflict,|v|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child("An earlier device draft is retained. New changes will not replace it until you restore or remove it."))
                .child(h_flex().gap_2().flex_wrap()
                    .child(Button::new("restore-private-draft").small().ghost().label("Restore saved draft").disabled(!allowed || !empty)
                        .on_click(cx.listener(move|view,_,w,cx|view.restore_current_saved_draft(key,w,cx))))
                    .child(Button::new("discard-private-draft").small().ghost().label("Remove saved copy…").disabled(!allowed)
                        .on_click(cx.listener(move|view,_,w,cx|view.discard_saved_draft(key,w,cx))))))
            .into_any_element()
    }
}
