//! A contextual action in the existing message menu, not a persistent toolbar
//! or an aggregate disk-cleaner. Opening the menu never submits a removal.
use crate::{attachments::MediaTarget, desktop::Desktop, message_actions::Target};
use gpui_kit::{
    component::{button::*, notification::Notification, *},
    *,
};
use telegram_core::{
    Command,
    media::cache_removal::{Command as C, Event as E, Review, Status},
};

pub(crate) struct Ui {
    panel: u64,
    session: u64,
    attached: bool,
    review: Review,
    phase: Phase,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Checking,
    Ready,
    Submitted,
    Unavailable,
    Removed,
    Unknown,
}
impl Drop for Ui {
    fn drop(&mut self) {
        self.review.cancel();
    }
}
impl Ui {
    pub(crate) fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Ready | Phase::Submitted
        )
    }
}
impl Desktop {
    pub(crate) fn cache_busy(&self) -> bool {
        self.message_tools.cache.as_ref().is_some_and(Ui::busy)
    }
    fn cache_foreground(&self, panel: u64, w: &mut Window, cx: &mut App) -> bool {
        w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && (!Self::narrow(w) || !self.show_inbox)
            && self.message_tools.action_panel.as_ref().is_some_and(
                |(generation, session, focus, _)| {
                    *generation == panel
                        && *session == self.session_id()
                        && focus.contains_focused(w, cx)
                },
            )
    }
    pub(crate) fn invalidate_cache_ui(&mut self) {
        if let Some(ui) = self.message_tools.cache.as_mut() {
            // Cancel the lease even if a confirmation is queued. A physically
            // dispatched delete cannot be revoked; keep its exact UI owner
            // until the actor returns a terminal event, even after dialog close.
            ui.review.cancel();
            if ui.phase == Phase::Submitted {
                ui.attached = false;
                return;
            }
        }
        self.message_tools.cache = None;
    }
    pub(crate) fn cache_eligible(&self, target: Target) -> bool {
        self.workspace_ready()
            && !self.contact_cards.active_work()
            && !self.locations.busy()
            && self.granted(target).is_some()
            && !self.quote_ui.busy()
            && !self.exports.busy()
            && !self.attachments.active_transfers()
            && !self.attachments.switch_busy()
            && !self.private_drafts.switch_busy()
            && !self.chat_tools.switch_busy()
            && !self.edit_lane_busy()
            && !self.text_delivery.switch_busy()
            && !self.voice_recorder.active_work()
            && !self.bot_keyboard.switch_busy()
            && !self.read_date_lookup_active()
            && self.message_tools.edits_pending.is_empty()
            && self.message_tools.deletes_pending.is_empty()
            && self.target_message(target).is_some_and(|m| {
                Review::eligible(m)
                    && m.media.as_ref().is_some_and(|a| {
                        self.export_source(MediaTarget {
                            chat: target.chat,
                            message: target.message,
                            file: a.file().id,
                        })
                        .is_some()
                    })
            })
    }
    pub(crate) fn begin_cache_review(
        &mut self,
        t: Target,
        panel: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.message_tools.cache.is_some()
            || self.message_tools.panel_generation != panel
            || !self.cache_foreground(panel, w, cx)
            || !self.cache_eligible(t)
        {
            return;
        }
        let Some(r) = self.target_message(t).and_then(Review::from_message) else {
            return;
        };
        if let Some((_, _, focus, _)) = self.message_tools.action_panel.as_ref() {
            w.focus(focus, cx);
        }
        self.stop_outgoing_typing();
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        let phase = if self.command(Command::CacheRemoval(C::Review(r.clone())), cx) {
            Phase::Checking
        } else {
            r.cancel();
            Phase::Unavailable
        };
        self.message_tools.cache = Some(Ui {
            panel,
            session: self.session_id(),
            attached: true,
            review: r,
            phase,
        });
        cx.notify();
    }
    fn confirm_cache(&mut self, t: Target, panel: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.cache_foreground(panel, w, cx)
            || self.message_tools.panel_generation != panel
            || !self.cache_eligible(t)
        {
            return;
        }
        let Some(ui) = self.message_tools.cache.as_ref().filter(|ui| {
            ui.panel == panel
                && ui.session == self.session_id()
                && ui.attached
                && ui.phase == Phase::Ready
                && self.target_message(t).is_some_and(|m| ui.review.matches(m))
        }) else {
            return;
        };
        let r = ui.review.clone();
        if let Some((_, _, focus, _)) = self.message_tools.action_panel.as_ref() {
            w.focus(focus, cx);
        }
        self.message_tools.cache.as_mut().unwrap().phase = Phase::Submitted;
        if !self.command(Command::CacheRemoval(C::Confirm(r)), cx) {
            self.message_tools.cache.as_mut().unwrap().phase = Phase::Unavailable;
        }
        cx.notify();
    }
    pub(crate) fn dismiss_cache(&mut self, panel: u64) {
        if self
            .message_tools
            .cache
            .as_ref()
            .is_some_and(|ui| ui.panel == panel)
        {
            self.invalidate_cache_ui();
        }
    }
    pub(crate) fn cache_event(&mut self, e: E, w: &mut Window, cx: &mut Context<Self>) {
        let session = self.session_id();
        if let Some(ui) = self
            .message_tools
            .cache
            .as_mut()
            .filter(|ui| ui.session == session && ui.review.same(&e.review))
        {
            // Unknown is a terminal file quarantine, not a new operation.
            // An unrelated or contradictory late acknowledgment cannot turn
            // it into verified removal or reopen the native lane.
            if matches!(
                ui.phase,
                Phase::Unavailable | Phase::Removed | Phase::Unknown
            ) {
                return;
            }
            ui.phase = match e.status {
                Status::Ready if ui.phase == Phase::Checking && ui.attached => Phase::Ready,
                Status::Unavailable
                    if matches!(ui.phase, Phase::Checking | Phase::Ready | Phase::Submitted) =>
                {
                    Phase::Unavailable
                }
                Status::Removed if ui.phase == Phase::Submitted => Phase::Removed,
                Status::Unknown if matches!(ui.phase, Phase::Checking | Phase::Submitted) => {
                    Phase::Unknown
                }
                _ => return,
            };
            if !ui.attached {
                let text = match ui.phase {
                    Phase::Removed => "Downloaded copy removed.",
                    Phase::Unknown => "Removal could not be verified. No second removal was sent.",
                    _ => "The downloaded copy could not be removed.",
                };
                self.message_tools.cache = None;
                if self.workspace_ready() {
                    let note = Notification::info(text);
                    // Keep the deferred explicit desktop decision actionable.
                    // The toolkit's default top-right toast otherwise covers
                    // the strip's actual pointer targets on wide windows.
                    let note = if self.notifications.has_deferred_action() {
                        note.placement(Anchor::BottomLeft)
                    } else {
                        note
                    };
                    w.push_notification(note, cx);
                }
            }
            cx.notify();
        }
    }
    pub(crate) fn reconcile_cache_ui(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ui) = &self.message_tools.cache else {
            return;
        };
        if !ui.attached {
            return;
        }
        let t = Target {
            chat: ui.review.chat(),
            message: ui.review.message(),
        };
        if ui.session != self.session_id()
            || !self.cache_foreground(ui.panel, w, cx)
            || self.message_tools.panel_generation != ui.panel
            || !matches!(self.message_tools.selected.as_ref(),Some((s,_))if *s==t)
            || !self.workspace_ready()
        {
            self.invalidate_cache_ui();
        } else if matches!(ui.phase, Phase::Ready | Phase::Checking)
            && (!self.cache_eligible(t)
                || self.target_message(t).is_none_or(|m| !ui.review.matches(m)))
        {
            let ui = self.message_tools.cache.as_mut().unwrap();
            ui.review.cancel();
            ui.phase = Phase::Unavailable;
        }
    }
    pub(crate) fn cache_panel(
        &self,
        t: Target,
        panel: u64,
        owner: &WeakEntity<Self>,
        cx: &App,
    ) -> Option<AnyElement> {
        let ui = self.message_tools.cache.as_ref().filter(|ui| {
            ui.attached
                && ui.session == self.session_id()
                && ui.panel == panel
                && ui.review.chat() == t.chat
                && ui.review.message() == t.message
        })?;
        let label = match ui.phase {
            Phase::Checking => "Checking the downloaded copy…".to_owned(),
            Phase::Ready => format!(
                "Remove the {} cached copy? Your messages and saved files stay. Other messages using this file may need to download it again.",
                crate::attachments::bytes(ui.review.bytes())
            ),
            Phase::Submitted => {
                "Waiting for Telegram to confirm that the local copy is gone…".to_owned()
            }
            Phase::Unavailable => "This downloaded copy can’t be removed right now.".to_owned(),
            Phase::Removed => {
                "Downloaded copy removed. The Telegram message is unchanged.".to_owned()
            }
            Phase::Unknown => {
                "Removal could not be verified. No second removal was sent.".to_owned()
            }
        };
        let done = matches!(
            ui.phase,
            Phase::Unavailable | Phase::Removed | Phase::Unknown
        );
        let weak = owner.clone();
        let mut buttons = h_flex().flex_wrap().gap_2().child(
            Button::new("cache-review-back")
                .ghost()
                .label(if done {
                    "Back"
                } else if ui.phase == Phase::Submitted {
                    "Close"
                } else {
                    "Cancel"
                })
                .accessibility_label("Dismiss local file review")
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| {
                        if v.message_tools.panel_generation == panel && w.has_active_dialog(cx) {
                            if v.message_tools
                                .cache
                                .as_ref()
                                .is_some_and(|u| u.phase == Phase::Submitted)
                            {
                                // Close precisely the owned message-action dialog.
                                if let Some((generation, _, _, id)) = v
                                    .message_tools
                                    .action_panel
                                    .as_ref()
                                    .filter(|(g, ..)| *g == panel)
                                    .cloned()
                                {
                                    v.dismiss_cache(generation);
                                    w.close_dialog_by_id(id, cx);
                                }
                            } else {
                                v.dismiss_cache(panel);
                            }
                            cx.notify();
                        }
                    });
                }),
        );
        if ui.phase == Phase::Ready {
            let weak = owner.clone();
            buttons = buttons.child(
                Button::new("cache-review-confirm")
                    .label("Remove download")
                    .accessibility_label("Confirm removal of this downloaded copy only")
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| v.confirm_cache(t, panel, w, cx));
                    }),
            );
        }
        Some(
            v_flex()
                .min_w_0()
                .gap_3()
                .child(div().text_sm().child("Downloaded copy"))
                .child(
                    div()
                        .id("cache-review-status")
                        .role(gpui_kit::Role::Label)
                        .aria_value(label.clone())
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(label)
                        .test_support(),
                )
                .child(buttons)
                .into_any_element(),
        )
    }
}
