//! Explicit Save as: native destination chooser, fresh native permission,
//! cancellable anonymous copy, then publication while the exact scope is valid.
use crate::{attachments::MediaTarget, desktop::Desktop};
use gpui_kit::{
    component::{button::*, *},
    prelude::FluentBuilder as _,
    *,
};
use std::path::{Component, PathBuf};
use telegram_core::{
    Command, Message,
    media::{
        LocalMedia,
        export::{Cancellation, PreparedExport},
    },
};

#[derive(Default)]
pub(crate) struct Exports {
    sequence: u64,
    pending: Option<Job>,
    picker: Option<(u64, u64)>,
    copying: Option<(u64, u64)>,
    outcome: Option<Outcome>,
}
struct Job {
    session: u64,
    ticket: u64,
    target: MediaTarget,
    proof: LocalMedia,
    cancel: Cancellation,
    phase: Phase,
}
enum Phase {
    Picking,
    Permission(PathBuf),
    Copying,
    Publication {
        ticket: u64,
        prepared: PreparedExport,
    },
}
struct Outcome {
    target: MediaTarget,
    proof: LocalMedia,
    result: Result<u64, String>,
}
impl Exports {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some() || self.picker.is_some() || self.copying.is_some()
    }
    pub(crate) fn invalidate(&mut self) {
        if let Some(job) = self.pending.take() {
            job.cancel.cancel();
        }
        self.outcome = None;
    }
}
impl Drop for Exports {
    fn drop(&mut self) {
        self.invalidate();
    }
}
fn eligible(m: &Message, target: MediaTarget) -> Option<&LocalMedia> {
    if m.outgoing || m.chat_id != target.chat || m.id != target.message {
        return None;
    }
    let a = m.media.as_ref()?;
    if a.spoiler || !a.can_save() || !a.file().download_completed || a.file().id != target.file {
        return None;
    }
    let proof = m.local_media.as_ref()?;
    proof.export_size(target.file).map(|_| proof)
}
impl Desktop {
    pub(crate) fn export_source(&self, target: MediaTarget) -> Option<&LocalMedia> {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.contacts.export_scope_blocked()
            || self.member_overview.active()
            || self.group_info.active()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.scoped_history_active()
            || self.edit_media_scope_busy(target.chat)
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
            || self.audio_player.export_scope_blocked()
            || self.video_viewer.active()
            || self.voice_recorder.modal_active()
            || self.forwarding.active()
            || self.reactions.active()
            || !self.photo_viewer.available()
            || self.attachments.reviewing(target.chat)
            || self.attachments.choosing_file()
            || self.discovery.search.is_some()
            || self.conversation.chat_id != Some(target.chat)
        {
            return None;
        }
        self.conversation
            .messages
            .iter()
            .find_map(|m| eligible(m, target))
    }
    fn export_visible(&self, w: &mut Window, cx: &mut App) -> bool {
        (!Self::narrow(w) || !self.show_inbox)
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
    }
    fn export_current(&self, w: &mut Window, cx: &mut App) -> bool {
        self.exports.pending.as_ref().is_some_and(|job| {
            job.session == self.session_id() && self.export_source(job.target) == Some(&job.proof)
        }) && self.export_visible(w, cx)
    }
    pub(crate) fn reconcile_export(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.exports.pending.is_some() && !self.export_current(w, cx) {
            self.exports.invalidate();
        }
        if self
            .exports
            .outcome
            .as_ref()
            .is_some_and(|outcome| self.export_source(outcome.target) != Some(&outcome.proof))
        {
            self.exports.outcome = None;
        }
    }
    fn finish_export(&mut self, result: Result<u64, String>, cx: &mut Context<Self>) {
        if let Some(job) = self.exports.pending.take() {
            // A successful publication is already complete. On all other
            // paths, dropping/cancelling ensures no anonymous copy survives.
            job.cancel.cancel();
            self.exports.outcome = Some(Outcome {
                target: job.target,
                proof: job.proof,
                result,
            });
            cx.notify();
        }
    }
    fn choose_export(&mut self, target: MediaTarget, w: &mut Window, cx: &mut Context<Self>) {
        if self.exports.busy() || !self.export_visible(w, cx) {
            return;
        }
        let Some(proof) = self.export_source(target).cloned() else {
            return;
        };
        self.stop_outgoing_typing();
        self.exports.sequence = self.exports.sequence.wrapping_add(1);
        let ticket = self.exports.sequence;
        let session = self.session_id();
        self.exports.outcome = None;
        self.exports.pending = Some(Job {
            session,
            ticket,
            target,
            proof,
            cancel: Cancellation::default(),
            phase: Phase::Picking,
        });
        self.exports.picker = Some((session, ticket));
        // Start in the native user's home, not a TDLib cache path or a
        // message-supplied filename. The dialog supplies the exact destination.
        let directory = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| {
                p.is_absolute() && !p.components().any(|c| matches!(c, Component::ParentDir))
            })
            .unwrap_or_else(|| PathBuf::from("/"));
        self.suspend_sponsored(cx);
        let chosen = cx.prompt_for_new_path(&directory, Some("attachment"));
        cx.spawn_in(w, async move |view, acx| {
            let result = chosen.await;
            let _ = view.update_in(acx, |this, w, cx| {
                if this.exports.picker == Some((session, ticket)) {
                    this.exports.picker = None;
                    cx.notify();
                }
                if !this.exports.pending.as_ref().is_some_and(|j| {
                    j.session == session
                        && j.ticket == ticket
                        && j.target == target
                        && matches!(j.phase, Phase::Picking)
                }) {
                    return;
                }
                if !this.export_current(w, cx) {
                    this.exports.invalidate();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(None)) => {
                        this.exports.invalidate();
                        cx.notify();
                    }
                    Ok(Ok(Some(destination))) => {
                        if !destination.is_absolute() {
                            this.finish_export(
                                Err("Choose an absolute destination path.".into()),
                                cx,
                            );
                            return;
                        }
                        if let Some(job) = this.exports.pending.as_mut() {
                            job.phase = Phase::Permission(destination);
                        }
                        if !this.command(
                            Command::PrepareMediaExport {
                                ticket,
                                chat_id: target.chat,
                                message_id: target.message,
                                file_id: target.file,
                            },
                            cx,
                        ) {
                            this.finish_export(
                                Err("Could not check save permission. No file was written.".into()),
                                cx,
                            );
                        }
                    }
                    _ => this.finish_export(Err("Could not open the save dialog.".into()), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn receive_export_permission(
        &mut self,
        ticket: u64,
        target: MediaTarget,
        result: Result<LocalMedia, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self.exports.pending.as_ref().filter(|j| {
            j.target == target
                && ((j.ticket == ticket && matches!(j.phase, Phase::Permission(_)))
                    || matches!(&j.phase,Phase::Publication{ticket:t,..} if *t==ticket))
        }) else {
            return;
        };
        let session = job.session;
        if !self.export_current(w, cx) {
            self.exports.invalidate();
            cx.notify();
            return;
        }
        let job = self.exports.pending.as_mut().unwrap();
        let proof = match result {
            Ok(proof) if proof == job.proof => proof,
            Ok(_) => {
                self.finish_export(
                    Err("The attachment changed. Choose Save as again.".into()),
                    cx,
                );
                return;
            }
            Err(error) => {
                self.finish_export(Err(error), cx);
                return;
            }
        };
        let destination = match std::mem::replace(&mut job.phase, Phase::Copying) {
            Phase::Publication { prepared, .. } => {
                // This second, distinct permission reply arrived after all
                // bytes were staged. Rechecked the visible scope above; no
                // asynchronous gap before exact no-clobber publication.
                self.finish_export(prepared.publish(), cx);
                return;
            }
            Phase::Permission(destination) => destination,
            _ => unreachable!(),
        };
        let cancel = job.cancel.clone();
        self.exports.copying = Some((session, ticket));
        let executor = cx.background_executor().clone();
        cx.spawn_in(w, async move |view, acx| {
            let staged = executor
                .spawn(async move { proof.prepare_export(target.file, &destination, cancel) })
                .await;
            let _ = view.update_in(acx, |this, w, cx| {
                if this.exports.copying == Some((session, ticket)) {
                    this.exports.copying = None;
                    cx.notify();
                }
                if !this.exports.pending.as_ref().is_some_and(|j| {
                    j.session == session
                        && j.ticket == ticket
                        && j.target == target
                        && matches!(j.phase, Phase::Copying)
                }) {
                    return;
                }
                if !this.export_current(w, cx) {
                    this.exports.invalidate();
                    cx.notify();
                    return;
                }
                match staged {
                    Err(error)=>this.finish_export(Err(error),cx),
                    Ok(prepared)=>{
                        // A large copy may have taken time. Get a distinct
                        // fresh native permission before exposing any file.
                        this.exports.sequence=this.exports.sequence.wrapping_add(1);
                        let confirmation=this.exports.sequence;
                        this.exports.pending.as_mut().unwrap().phase=Phase::Publication{ticket:confirmation,prepared};
                        if !this.command(Command::PrepareMediaExport{ticket:confirmation,
                            chat_id:target.chat,message_id:target.message,file_id:target.file},cx) {
                            this.finish_export(Err("Could not confirm current save permission. No file was published.".into()),cx);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn export_controls(
        &self,
        m: &Message,
        target: MediaTarget,
        owner: &WeakEntity<Desktop>,
        cx: &App,
    ) -> Option<AnyElement> {
        let proof = eligible(m, target)?;
        if self.export_source(target) != Some(proof) {
            return None;
        }
        let pending = self
            .exports
            .pending
            .as_ref()
            .filter(|j| j.target == target && &j.proof == proof);
        let outcome = self
            .exports
            .outcome
            .as_ref()
            .filter(|o| o.target == target && &o.proof == proof);
        let weak = owner.clone();
        let cancel_weak = owner.clone();
        let status = pending
            .map(|j| match j.phase {
                Phase::Picking => "Choose destination…".to_owned(),
                Phase::Permission(_) => "Checking save permission…".to_owned(),
                Phase::Copying => "Saving…".to_owned(),
                Phase::Publication { .. } => "Verifying save permission…".to_owned(),
            })
            .or_else(|| {
                outcome.map(|o| match &o.result {
                    Ok(bytes) => format!("Saved · {bytes} bytes"),
                    Err(error) => error.clone(),
                })
            });
        let error = outcome.is_some_and(|o| o.result.is_err());
        Some(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new(("save-attachment", m.id as u64))
                                .small()
                                .ghost()
                                .label("Save as…")
                                .accessibility_label("Save attachment as a new file")
                                .disabled(self.exports.busy())
                                .on_click(move |_, w, cx| {
                                    let _ = weak
                                        .update(cx, |this, cx| this.choose_export(target, w, cx));
                                }),
                        )
                        .when(
                            pending.is_some_and(|j| !matches!(j.phase, Phase::Picking)),
                            |d| {
                                d.child(
                                    Button::new(("cancel-save", m.id as u64))
                                        .small()
                                        .ghost()
                                        .label("Cancel")
                                        .accessibility_label("Cancel saving attachment")
                                        .on_click(move |_, _, cx| {
                                            let _ = cancel_weak.update(cx, |this, cx| {
                                                if this
                                                    .exports
                                                    .pending
                                                    .as_ref()
                                                    .is_some_and(|j| j.target == target)
                                                {
                                                    this.exports.invalidate();
                                                    cx.notify();
                                                }
                                            });
                                        }),
                                )
                            },
                        ),
                )
                .when_some(status, |d, text| {
                    d.child(
                        div()
                            .id(("save-status", m.id as u64))
                            .test_support()
                            .text_xs()
                            .text_color(if error {
                                cx.theme().danger
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(text),
                    )
                })
                .into_any_element(),
        )
    }
}
