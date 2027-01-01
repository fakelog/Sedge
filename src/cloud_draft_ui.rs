//! Explicit native draft review and local-only copy into an empty composer.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        input::{Textarea, TextareaState},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    cloud_draft::{Command as C, Event as E, Permit, TextDraft},
};
#[derive(Default)]
pub(crate) struct CloudDraftUi {
    sequence: u64,
    current: Option<Review>,
}
impl CloudDraftUi {
    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }
}
struct Review {
    g: u64,
    chat: i64,
    session: u64,
    title: String,
    revision: u64,
    permit: Permit,
    dialog: Option<DialogId>,
    preview: Option<Entity<TextareaState>>,
    phase: Phase,
}
enum Phase {
    Loading,
    Ready(Option<TextDraft>),
    Checking(TextDraft),
    Failed(String),
}
impl Desktop {
    fn cloud_draft_context(&self, chat: i64, cx: &App) -> bool {
        self.draft_context_clear()
            && !self.scoped_history_active()
            && self.conversation.chat_id == Some(chat)
            && self.discovery.location.is_none()
            && self.inbox.read(cx).delegate().can_send_reviewed_basic(chat)
            && !self.settings.visible()
            && !self.person_info_active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.switch_busy()
            && !self.chat_tools.switch_busy()
            && !self.quote_ui.busy()
            && !self.poll_voters_ui.active()
            && !self.text_delivery.switch_busy()
            && !self.poll_creation.switch_busy()
            && !self.poll_stop.switch_busy()
            && !self.voice_recorder.active_work()
            && !self.audio_player.export_scope_blocked()
            && !self.attachments.picker_in_progress()
            && !self.attachments.active_transfers()
            && !self.attachments.reviewing(chat)
            && !self.cache_busy()
            && !self.contact_cards.active_work()
            && !self.locations.busy()
            && !self.edit_lane_busy()
    }
    pub(crate) fn cloud_draft_available(&self, chat: i64, cx: &App) -> bool {
        !self.cloud_draft.active() && self.cloud_draft_context(chat, cx)
    }
    fn cloud_base(&self, r: &Review, w: &Window, cx: &App) -> bool {
        r.session == self.session_id()
            && self.cloud_draft_context(r.chat, cx)
            && self.inbox.read(cx).delegate().title(r.chat) == Some(r.title.as_str())
            && (!Self::narrow(w) || !self.show_inbox)
            && w.is_window_active()
            && w.visibility().is_visible()
    }
    fn cloud_empty(&self, r: &Review, cx: &App) -> bool {
        let id = r.chat;
        r.revision != u64::MAX
            && self.conversation.revision(id) == r.revision
            && self.conversation.draft(id).is_empty()
            && self.composer.read(cx).value().is_empty()
            && !self.composer.read(cx).is_composing()
            && !self.conversation.is_sending(id)
            && !self.message_tools.intents.contains_key(&id)
            && self.private_drafts.permits_cloud_copy(id)
            && self.rich.spans(id, "").is_ok_and(|s| s.is_empty())
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn cloud_draft_preview_fixture(&self) -> Option<Entity<TextareaState>> {
        self.cloud_draft.current.as_ref()?.preview.clone()
    }
    pub(crate) fn open_cloud_draft(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.cloud_draft_available(chat, cx)
            || !w.has_active_dialog(cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(title) = self
            .inbox
            .read(cx)
            .delegate()
            .title(chat)
            .map(str::to_owned)
        else {
            return;
        };
        let Some(g) = self.cloud_draft.sequence.checked_add(1) else {
            return;
        };
        let permit = Permit::new(g);
        if !self.command(
            Command::CloudDraft(C::Review {
                chat,
                generation: g,
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        self.cloud_draft.sequence = g;
        self.chat_tools.invalidate();
        self.transcript_paging.cancel();
        self.interrupt_read_receipts();
        self.stop_outgoing_typing();
        self.exports.invalidate();
        self.suspend_sponsored(cx);
        w.close_dialog(cx);
        self.cloud_draft.current = Some(Review {
            g,
            chat,
            session: self.session_id(),
            title,
            revision: self.conversation.revision(chat),
            permit,
            dialog: None,
            preview: None,
            phase: Phase::Loading,
        });
        let owner = cx.entity();
        let weak = owner.downgrade();
        let panel = cx.new(|cx| Panel {
            owner: weak.clone(),
            g,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let dialog = w.open_dialog(cx, move |dialog, w, _| {
            let close = weak.clone();
            dialog
                .title("Cloud draft")
                .width(px(
                    (f32::from(w.viewport_size().width) - 40.).clamp(220., 560.)
                ))
                .child(panel.clone())
                .on_close(move |_, w, cx| {
                    let _ = close.update(cx, |ui, cx| ui.dismiss_cloud_draft(g, w, cx, false));
                })
        });
        if let Some(r) = self.cloud_draft.current.as_mut() {
            r.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn dismiss_cloud_draft(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>, close: bool) {
        if self.cloud_draft.current.as_ref().is_none_or(|r| r.g != g) {
            return;
        }
        let r = self.cloud_draft.current.take().unwrap();
        r.permit.revoke();
        let _ = self.command(Command::CloudDraft(C::Dismiss { generation: g }), cx);
        if close && let Some(dialog) = r.dialog {
            w.close_dialog_by_id(dialog, cx);
        }
        cx.notify();
    }
    pub(crate) fn close_cloud_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.cloud_draft.current.as_ref().map(|r| r.g) {
            self.dismiss_cloud_draft(g, w, cx, true);
        }
    }
    pub(crate) fn reconcile_cloud_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.cloud_draft.active()
            && (!w.has_active_dialog(cx)
                || w.has_active_sheet(cx)
                || self
                    .cloud_draft
                    .current
                    .as_ref()
                    .is_some_and(|r| !self.cloud_base(r, w, cx)))
        {
            self.close_cloud_draft(w, cx);
        }
    }
    fn copy_cloud_draft(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some(r) = self.cloud_draft.current.as_ref().filter(|r| {
            r.g == g && r.permit.active() && self.cloud_base(r, w, cx) && self.cloud_empty(r, cx)
        }) else {
            return;
        };
        let Phase::Ready(Some(draft)) = &r.phase else {
            return;
        };
        let (chat, draft, permit) = (r.chat, draft.clone(), r.permit.clone());
        if self.command(
            Command::CloudDraft(C::Copy {
                chat,
                generation: g,
                permit,
            }),
            cx,
        ) {
            self.cloud_draft.current.as_mut().unwrap().phase = Phase::Checking(draft);
            cx.notify();
        }
    }
    pub(crate) fn receive_cloud_draft(&mut self, e: E, w: &mut Window, cx: &mut Context<Self>) {
        let (chat, g) = e.scope();
        if !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some(r) = self
            .cloud_draft
            .current
            .as_ref()
            .filter(|r| r.chat == chat && r.g == g && self.cloud_base(r, w, cx))
        else {
            return;
        };
        match e {
            E::Ready { draft, .. } if matches!(r.phase, Phase::Loading) && r.permit.active() => {
                if draft.as_ref().is_none_or(TextDraft::valid) {
                    let preview = draft.as_ref().map(|d| {
                        let state = cx.new(|cx| TextareaState::new(w, cx).auto_grow(2, 6));
                        state.update(cx, |s, cx| s.set_value(d.text.clone(), w, cx));
                        state
                    });
                    if preview
                        .as_ref()
                        .zip(draft.as_ref())
                        .is_some_and(|(input, d)| {
                            input.read(cx).value().as_ref() != d.text.as_str()
                        })
                    {
                        r.permit.revoke();
                        let _ = self.command(Command::CloudDraft(C::Dismiss { generation: g }), cx);
                        self.cloud_draft.current.as_mut().unwrap().phase =
                            Phase::Failed("Could not display the exact native draft.".into());
                    } else {
                        let r = self.cloud_draft.current.as_mut().unwrap();
                        r.preview = preview;
                        r.phase = Phase::Ready(draft);
                    }
                } else {
                    self.cloud_draft.current.as_mut().unwrap().phase =
                        Phase::Failed("The native draft could not be verified.".into());
                }
            }
            E::Copy { draft, .. } if matches!(&r.phase, Phase::Checking(_)) => {
                if !matches!(&r.phase,Phase::Checking(expected) if expected==&draft)
                    || !r.permit.active()
                    || !draft.valid()
                    || !self.cloud_empty(r, cx)
                {
                    r.permit.revoke();
                    let _ = self.command(Command::CloudDraft(C::Dismiss { generation: g }), cx);
                    self.cloud_draft.current.as_mut().unwrap().phase = Phase::Failed(
                        "Nothing was copied. The draft, local input or account changed.".into(),
                    );
                    cx.notify();
                    return;
                }
                // Programmatic sync while the dialog still owns focus is not
                // a deliberate typed edit. No automatic typing/send/private
                // retention; future actual edits follow the normal workflow.
                self.conversation.record_edit(chat, draft.text.clone());
                self.rich.clear_draft(chat);
                self.sync_composer(chat, w, cx);
                if self.composer.read(cx).value().as_ref() != draft.text.as_str() {
                    // Never silently normalize the reviewed text. The old
                    // composer was proven empty and remains empty on failure.
                    self.conversation.record_edit(chat, String::new());
                    self.sync_composer(chat, w, cx);
                    self.cloud_draft.current.as_ref().unwrap().permit.revoke();
                    let _ = self.command(Command::CloudDraft(C::Dismiss { generation: g }), cx);
                    self.cloud_draft.current.as_mut().unwrap().phase=Phase::Failed("The local editor could not preserve this draft exactly. Nothing was copied.".into());
                    cx.notify();
                    return;
                }
                self.dismiss_cloud_draft(g, w, cx, true);
                self.focus_conversation(chat, w, cx);
            }
            E::Failed { reason, .. } => {
                self.cloud_draft.current.as_mut().unwrap().phase = Phase::Failed(reason);
            }
            _ => return,
        }
        cx.notify();
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    g: u64,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let ui = owner.read(cx);
        let g = self.g;
        let Some(r) = ui.cloud_draft.current.as_ref().filter(|r| r.g == g) else {
            return div().into_any_element();
        };
        let mut body = v_flex()
            .gap_3()
            .min_w_0()
            .child(div().font_semibold().child(r.title.clone()));
        let can_copy = r.permit.active() && ui.cloud_base(r, w, cx) && ui.cloud_empty(r, cx);
        match &r.phase {
            Phase::Loading => {
                body = body.child(
                    div()
                        .text_sm()
                        .child("Checking Telegram's current native draft…"),
                )
            }
            Phase::Ready(None) => {
                body = body.child(
                    div()
                        .text_sm()
                        .child("No draft is available in Telegram's current native chat state."),
                )
            }
            Phase::Failed(reason) => body = body.child(div().text_sm().child(reason.clone())),
            Phase::Ready(Some(d)) | Phase::Checking(d) => {
                let date = jiff::Timestamp::from_second(i64::from(d.date))
                    .ok()
                    .map(|t| t.to_zoned(jiff::tz::TimeZone::UTC).date().to_string())
                    .unwrap_or_default();
                body=body.child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("Native draft · {date} (UTC)")))
                    .when_some(r.preview.as_ref(),|v,preview|v.child(div().id("cloud-draft-text").test_support().w_full().min_w_0()
                        .child(Textarea::new(preview).readonly(true).aria_label("Native cloud draft, read-only"))))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Copies text to this device's composer only. Your cloud draft stays unchanged; Sedge sends with link previews disabled."));
                if !can_copy {
                    body=body.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Copy requires an unchanged, empty composer and no retained device draft."));
                }
                if matches!(r.phase, Phase::Checking(_)) {
                    body = body.child(div().text_sm().child("Rechecking the native draft…"));
                }
            }
        }
        let close = owner.downgrade();
        let copy = owner.downgrade();
        let footer = h_flex()
            .gap_2()
            .justify_end()
            .flex_wrap()
            .child(
                Button::new("close-cloud-draft")
                    .ghost()
                    .label("Close")
                    .on_click(move |_, w, cx| {
                        let _ = close.update(cx, |ui, cx| ui.dismiss_cloud_draft(g, w, cx, true));
                    }),
            )
            .when(matches!(r.phase, Phase::Ready(Some(_))), |v| {
                v.child(
                    Button::new("copy-cloud-draft")
                        .primary()
                        .label("Copy to composer")
                        .disabled(!can_copy)
                        .on_click(move |_, w, cx| {
                            let _ = copy.update(cx, |ui, cx| ui.copy_cloud_draft(g, w, cx));
                        }),
                )
            });
        body.child(footer).into_any_element()
    }
}
