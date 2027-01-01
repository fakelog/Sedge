//! Exact native scheduled-queue removal review. This never uses the ordinary
//! message delete path, clears the composer, or assumes a message was not sent.
use super::*;
use telegram_core::{ScheduledRemovalGrant, ScheduledRemovalOutcome};

pub(super) struct RemovalReview {
    pub(super) list_serial: u64,
    list_generation: u64,
    generation: u64,
    chat: i64,
    message: i64,
    old_date: i64,
    preview: String,
    zone: TimeZone,
    phase: RemovalPhase,
}
enum RemovalPhase {
    Checking,
    Ready(RemovalGrant),
    Submitted,
    Failed(String),
    Unknown(String),
}
struct RemovalGrant {
    native: ScheduledRemovalGrant,
    received: Instant,
}
impl RemovalGrant {
    fn valid_now(&self) -> bool {
        let now = self
            .native
            .native_unix_time
            .saturating_add(i64::try_from(self.received.elapsed().as_secs()).unwrap_or(i64::MAX));
        self.native.old_send_date.saturating_sub(now) >= 120
    }
}

/// Native list provenance is only an eligibility hint. The backend performs
/// independent exact ownership, permission and clock checks before each write.
pub(in crate::text_delivery) fn removal_date(row: &ScheduledMessage) -> Option<i64> {
    if !row.may_remove || row.status != ScheduledStatus::Scheduled || row.message_id <= 0 {
        return None;
    }
    match &row.when {
        ScheduledWhen::AtDate {
            send_date,
            repeat_period: 0,
        } if (1..=i64::from(i32::MAX)).contains(send_date)
            && Timestamp::from_second(*send_date).is_ok() =>
        {
            Some(*send_date)
        }
        _ => None,
    }
}
impl Desktop {
    fn removal_visible(&self, serial: u64, generation: u64, cx: &App) -> Option<&RemovalReview> {
        let list = self.text_delivery.visible_list(serial)?;
        let r = self
            .text_delivery
            .retime
            .removal_review
            .as_ref()
            .filter(|r| {
                r.list_serial == serial
                    && r.list_generation == list.generation
                    && r.generation == generation
                    && r.chat == list.chat
                    && self.delivery_scope(r.chat, cx)
            })?;
        let ListPhase::Ready(rows) = &list.phase else {
            return None;
        };
        if rows.truncated {
            return None;
        }
        let row = rows.messages.iter().find(|m| m.message_id == r.message)?;
        (removal_date(row) == Some(r.old_date) && row.preview == r.preview).then_some(r)
    }
    pub(in crate::text_delivery) fn request_scheduled_removal(
        &mut self,
        serial: u64,
        list_generation: u64,
        message: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(l) = self
            .text_delivery
            .visible_list(serial)
            .filter(|l| l.generation == list_generation)
        else {
            return;
        };
        if !self.delivery_scope(l.chat, cx)
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
            || self.text_delivery.retime.review.is_some()
            || self.text_delivery.retime.removal_review.is_some()
            || self.text_delivery.retime.any_pending()
            || self.text_delivery.submitted_in(l.chat)
            || self.retime_send_busy(l.chat)
        {
            return;
        }
        let ListPhase::Ready(list) = &l.phase else {
            return;
        };
        if list.truncated {
            return;
        }
        let Some(row) = list.messages.iter().find(|r| r.message_id == message) else {
            return;
        };
        let Some(old_date) = removal_date(row) else {
            return;
        };
        let (chat, preview) = (l.chat, row.preview.clone());
        let Some(generation) = self.text_delivery.next() else {
            return;
        };
        if !self.command(
            Command::RequestScheduledRemoval {
                chat_id: chat,
                message_id: message,
                list_generation,
                generation,
            },
            cx,
        ) {
            return;
        }
        self.text_delivery.retime.notices.remove(&chat);
        self.text_delivery.retime.removal_review = Some(RemovalReview {
            list_serial: serial,
            list_generation,
            generation,
            chat,
            message,
            old_date,
            preview,
            zone: TimeZone::system(),
            phase: RemovalPhase::Checking,
        });
        cx.notify();
    }
    pub(crate) fn scheduled_removal_ready(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        result: Result<ScheduledRemovalGrant, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self
            .text_delivery
            .retime
            .removal_review
            .as_ref()
            .filter(|r| {
                r.chat == chat
                    && r.message == message
                    && r.generation == generation
                    && matches!(r.phase, RemovalPhase::Checking)
            })
        else {
            return;
        };
        let serial = r.list_serial;
        let old = r.old_date;
        if self.removal_visible(serial, generation, cx).is_none()
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            self.dismiss_scheduled_removal(serial, cx);
            return;
        }
        let phase=match result {
            Ok(native) if native.token!=0 && native.old_send_date==old
                && native.native_unix_time>0
                && native.old_send_date.saturating_sub(native.native_unix_time)>=120
                => RemovalPhase::Ready(RemovalGrant{native,received:Instant::now()}),
            Ok(_)=>RemovalPhase::Failed("Telegram could not verify the original scheduled time and its cancellation window. Refresh the list.".into()),
            Err(reason)=>RemovalPhase::Failed(reason),
        };
        if matches!(phase, RemovalPhase::Failed(_)) {
            let _ = self.command(
                Command::DismissScheduledRemoval {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
        }
        self.text_delivery
            .retime
            .removal_review
            .as_mut()
            .unwrap()
            .phase = phase;
        cx.notify();
    }
    fn confirm_scheduled_removal(
        &mut self,
        serial: u64,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.removal_visible(serial, generation, cx) else {
            return;
        };
        if !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
            || self.text_delivery.retime.any_pending()
            || self.text_delivery.submitted_in(r.chat)
            || self.retime_send_busy(r.chat)
        {
            return;
        }
        let RemovalPhase::Ready(grant) = &r.phase else {
            return;
        };
        let (chat, message, token, list_generation) =
            (r.chat, r.message, grant.native.token, r.list_generation);
        if !grant.valid_now() {
            self.text_delivery
                .retime
                .removal_review
                .as_mut()
                .unwrap()
                .phase = RemovalPhase::Failed(
                "The reviewed cancellation window changed. Refresh the scheduled list.".into(),
            );
            let _ = self.command(
                Command::DismissScheduledRemoval {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
            cx.notify();
            return;
        }
        if self.command(
            Command::ConfirmScheduledRemoval {
                chat_id: chat,
                message_id: message,
                generation,
                token,
            },
            cx,
        ) {
            self.text_delivery.retime.pending.insert(
                chat,
                Pending {
                    list_serial: serial,
                    list_generation,
                    generation,
                    token,
                    message,
                    change: ScheduledChange::Removal,
                    uncertain: None,
                    cancel_requested: false,
                },
            );
            self.text_delivery
                .retime
                .removal_review
                .as_mut()
                .unwrap()
                .phase = RemovalPhase::Submitted;
        } else {
            self.text_delivery
                .retime
                .removal_review
                .as_mut()
                .unwrap()
                .phase = RemovalPhase::Failed(
                "The cancellation request could not be submitted. Refresh the list.".into(),
            );
            let _ = self.command(
                Command::DismissScheduledRemoval {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
        }
        cx.notify();
    }
    pub(super) fn dismiss_scheduled_removal(&mut self, serial: u64, cx: &mut Context<Self>) {
        if self
            .text_delivery
            .retime
            .removal_review
            .as_ref()
            .is_none_or(|r| r.list_serial != serial)
        {
            return;
        }
        let r = self.text_delivery.retime.removal_review.take().unwrap();
        if matches!(r.phase, RemovalPhase::Checking | RemovalPhase::Ready(_)) {
            let _ = self.command(
                Command::DismissScheduledRemoval {
                    chat_id: r.chat,
                    generation: r.generation,
                },
                cx,
            );
        }
    }
    fn back_from_scheduled_removal(
        &mut self,
        serial: u64,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self
            .text_delivery
            .retime
            .removal_review
            .as_ref()
            .filter(|r| {
                r.list_serial == serial
                    && r.generation == generation
                    && !matches!(r.phase, RemovalPhase::Submitted)
            })
        else {
            return;
        };
        let invalid = matches!(r.phase, RemovalPhase::Failed(_) | RemovalPhase::Unknown(_));
        self.dismiss_scheduled_removal(serial, cx);
        if invalid
            && let Some(l) = self
                .text_delivery
                .list
                .as_mut()
                .filter(|l| l.serial == serial)
        {
            l.phase = ListPhase::Failed(
                "Refresh scheduled messages to inspect the current queue.".into(),
            );
        }
        cx.notify();
    }
    pub(crate) fn scheduled_removal_result(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
        outcome: ScheduledRemovalOutcome,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.text_delivery.retime.pending.get(&chat).filter(|p| {
            p.message == message
                && p.generation == generation
                && p.token == token
                && matches!(p.change, ScheduledChange::Removal)
                && p.uncertain.is_none()
        }) else {
            return;
        };
        let (serial, list_generation) = (p.list_serial, p.list_generation);
        let original = self.text_delivery.list.as_ref().is_some_and(|l| {
            l.chat == chat && l.serial == serial && l.generation == list_generation
        }) && self
            .text_delivery
            .retime
            .removal_review
            .as_ref()
            .is_some_and(|r| r.generation == generation && r.list_serial == serial);
        let visible_same = self
            .text_delivery
            .list
            .as_ref()
            .filter(|l| l.chat == chat && l.dialog.is_some())
            .map(|l| l.serial);
        match outcome {
            ScheduledRemovalOutcome::AcknowledgedRemoval => {
                self.text_delivery.retime.pending.remove(&chat);
                let notice=("Telegram acknowledged the cancellation request. No matching scheduled item was in the returned list. It may already have been delivered.".into(),false);
                self.text_delivery
                    .retime
                    .notices
                    .insert(chat, notice.clone());
                self.text_delivery.notices.insert(chat, notice);
                if original {
                    self.text_delivery.retime.removal_review = None;
                }
                if let Some(visible) = visible_same {
                    self.text_delivery.list.as_mut().unwrap().phase = ListPhase::Failed(
                        "Cancellation acknowledged. Refresh to see the current queue.".into(),
                    );
                    self.refresh_scheduled_list(visible, cx);
                }
            }
            ScheduledRemovalOutcome::Rejected(reason) => {
                self.text_delivery.retime.pending.remove(&chat);
                self.text_delivery
                    .retime
                    .notices
                    .insert(chat, (reason.clone(), true));
                self.text_delivery
                    .notices
                    .insert(chat, (reason.clone(), true));
                if original {
                    self.text_delivery
                        .retime
                        .removal_review
                        .as_mut()
                        .unwrap()
                        .phase = RemovalPhase::Failed(reason);
                } else if visible_same.is_some() {
                    self.text_delivery.list.as_mut().unwrap().phase = ListPhase::Failed(
                        "Refresh scheduled messages before another review.".into(),
                    );
                }
            }
            ScheduledRemovalOutcome::Unverified(reason) => {
                self.text_delivery
                    .retime
                    .pending
                    .get_mut(&chat)
                    .unwrap()
                    .uncertain = Some(reason.clone());
                if original {
                    self.text_delivery
                        .retime
                        .removal_review
                        .as_mut()
                        .unwrap()
                        .phase = RemovalPhase::Unknown(reason);
                }
            }
        }
        cx.notify();
    }
}

pub(super) fn panel(owner: &Entity<Desktop>, serial: u64, cx: &App) -> Option<AnyElement> {
    let app = owner.read(cx);
    let r = app
        .text_delivery
        .retime
        .removal_review
        .as_ref()
        .filter(|r| r.list_serial == serial)?;
    let mut body=v_flex().min_w_0().gap_3()
        .child(div().text_base().font_semibold().child("Cancel scheduled message?"))
        .child(div().text_sm().text_color(cx.theme().muted_foreground)
            .child("Request removal from the scheduled queue. This cannot guarantee that Telegram has not already delivered the message."))
        .child(v_flex().gap_1().min_w_0()
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Message"))
            .child(div().id("scheduled-removal-preview").test_support().role(Role::Label).aria_value(r.preview.clone())
                .min_w_0().rounded_md().bg(cx.theme().muted).p_3().text_sm().child(r.preview.clone())));
    if let Some(old) = exact_time(r.old_date, &r.zone) {
        body = body.child(time_labels(
            &old,
            "Originally scheduled",
            "scheduled-removal-old-local",
            "scheduled-removal-old-utc",
            cx,
        ));
    }
    match &r.phase {
        RemovalPhase::Checking=>body=body.child(div().id("scheduled-removal-checking").test_support().text_sm()
            .child("Checking the exact scheduled message and current permission…")),
        RemovalPhase::Ready(grant)=>{
            body=body.child(div().id("scheduled-removal-warning").test_support().role(Role::Label)
                .aria_value("Telegram re-checks this exact message before requesting cancellation. Already delivered messages are not recalled.")
                .text_sm().child("Telegram will re-check this exact message before requesting cancellation. Already delivered messages are not recalled."));
            if !grant.valid_now() {
                body=body.child(div().text_sm().text_color(cx.theme().danger).child("The cancellation window changed. Refresh the list."));
            }
        }
        RemovalPhase::Submitted=>body=body.child(div().id("scheduled-removal-pending").test_support().text_sm().child("Waiting for Telegram to acknowledge cancellation and check the scheduled list…")),
        RemovalPhase::Failed(reason)=>body=body.child(div().id("scheduled-removal-error").test_support().text_sm().text_color(cx.theme().danger).child(reason.clone())),
        RemovalPhase::Unknown(reason)=>body=body.child(div().id("scheduled-removal-unknown").test_support().text_sm().text_color(cx.theme().danger)
            .child(format!("{reason} Cancellation is not verified. Do not retry; the message may already have been delivered."))),
    }
    Some(body.into_any_element())
}

pub(super) fn footer(owner: &Entity<Desktop>, serial: u64, cx: &App) -> Option<AnyElement> {
    let app = owner.read(cx);
    let r = app
        .text_delivery
        .retime
        .removal_review
        .as_ref()
        .filter(|r| r.list_serial == serial)?;
    let generation = r.generation;
    let mut row = h_flex().flex_wrap().gap_2().justify_end();
    let weak = owner.downgrade();
    if matches!(r.phase, RemovalPhase::Submitted) {
        return Some(
            row.child(Button::new("scheduled-list-close").label("Done").on_click(
                move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_scheduled_list(serial, w, cx));
                },
            ))
            .into_any_element(),
        );
    }
    row = row.child(
        Button::new("scheduled-removal-back")
            .ghost()
            .label(
                if matches!(r.phase, RemovalPhase::Checking | RemovalPhase::Ready(_)) {
                    "Keep scheduled"
                } else {
                    "Back to list"
                },
            )
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |v, cx| {
                    v.back_from_scheduled_removal(serial, generation, cx)
                });
            }),
    );
    if let RemovalPhase::Ready(grant) = &r.phase {
        let weak = owner.downgrade();
        row = row.child(
            Button::new("confirm-scheduled-removal")
                .danger()
                .label("Cancel scheduled message")
                .disabled(
                    !grant.valid_now()
                        || app.text_delivery.retime.any_pending()
                        || app.text_delivery.submitted_in(r.chat)
                        || app.retime_send_busy(r.chat)
                        || app.removal_visible(serial, generation, cx).is_none(),
                )
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| {
                        v.confirm_scheduled_removal(serial, generation, w, cx)
                    });
                }),
        );
    }
    Some(row.into_any_element())
}
