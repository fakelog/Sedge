//! Time-only review and shared ownership with scheduled-queue cancellation.
//! No ordinary message deletion, repeat, or send-now action.
use super::*;
#[path = "scheduled_removal_ui.rs"]
mod removal;
pub(super) use removal::removal_date;
use telegram_core::{ScheduledMessage, ScheduledTimeEditLimits, ScheduledTimeEditOutcome};

#[derive(Default)]
pub(super) struct RetimeState {
    review: Option<Edit>,
    removal_review: Option<removal::RemovalReview>,
    pending: HashMap<i64, Pending>,
    notices: HashMap<i64, (String, bool)>,
}
struct Edit {
    list_serial: u64,
    list_generation: u64,
    generation: u64,
    chat: i64,
    message: i64,
    old_date: i64,
    preview: String,
    phase: EditPhase,
}
enum EditPhase {
    Checking,
    Editing {
        picker: SchedulePicker,
        grant: Grant,
    },
    Reviewing {
        picker: SchedulePicker,
        grant: Grant,
        proposed: Selection,
    },
    Submitted,
    Failed(String),
    Unknown(String),
}
struct Pending {
    list_serial: u64,
    list_generation: u64,
    generation: u64,
    token: u64,
    message: i64,
    change: ScheduledChange,
    uncertain: Option<String>,
    cancel_requested: bool,
}
enum ScheduledChange {
    Retime { new_date: i64, zone: TimeZone },
    Removal,
}
impl RetimeState {
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.pending.contains_key(&chat)
    }
    pub(super) fn any_pending(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(super) fn reviewing(&self, list_serial: u64) -> bool {
        self.review
            .as_ref()
            .is_some_and(|r| r.list_serial == list_serial)
            || self
                .removal_review
                .as_ref()
                .is_some_and(|r| r.list_serial == list_serial)
    }
    pub(super) fn status(&self, chat: i64) -> Option<(String, bool)> {
        self.pending.get(&chat).map(|p| match (&p.change,&p.uncertain) {
            (ScheduledChange::Retime{..},Some(reason)) => (format!("Schedule change not verified. {reason} Do not retry; inspect scheduled messages."),true),
            (ScheduledChange::Retime{..},None) => ("Waiting for Telegram to confirm the scheduled time change…".into(),false),
            (ScheduledChange::Removal,Some(reason)) => (format!("Scheduled cancellation not verified. {reason} Do not retry; the message may already have been delivered."),true),
            (ScheduledChange::Removal,None) => ("Waiting for Telegram to acknowledge cancellation and check the scheduled list…".into(),false),
        })
    }
    pub(super) fn list_notice(&self, chat: i64) -> Option<(String, bool)> {
        self.status(chat)
            .or_else(|| self.notices.get(&chat).cloned())
    }
    pub(super) fn clear(&mut self) {
        self.review = None;
        self.removal_review = None;
        self.pending.clear();
        self.notices.clear();
    }
}
pub(super) fn old_date(row: &ScheduledMessage) -> Option<i64> {
    if !row.may_edit_time || row.status != ScheduledStatus::Scheduled || row.message_id <= 0 {
        return None;
    }
    match &row.when {
        ScheduledWhen::AtDate {
            send_date,
            repeat_period: 0,
        } if *send_date > 0 && Timestamp::from_second(*send_date).is_ok() => Some(*send_date),
        _ => None,
    }
}
fn begin_picker(
    limits: &ScheduledTimeEditLimits,
    w: &mut Window,
    cx: &mut Context<Desktop>,
) -> Option<(SchedulePicker, Grant)> {
    if limits.token == 0
        || limits.old_send_date <= 0
        || limits.native_unix_time <= 0
        || limits.earliest_send_at <= limits.native_unix_time
        || limits.latest_send_at < limits.earliest_send_at
    {
        return None;
    }
    let bounds = TextDeliveryLimits {
        token: limits.token,
        native_unix_time: limits.native_unix_time,
        earliest_send_at: limits.earliest_send_at,
        latest_send_at: limits.latest_send_at,
    };
    let picker = SchedulePicker::new(&bounds, w, cx);
    // Prefer the existing instant if it can be expressed as an unambiguous
    // minute and remains inside the current native window. Otherwise show a
    // new candidate minute, which still requires explicit review/confirmation.
    if limits.old_send_date % 60 == 0 {
        if let Ok(ts) = Timestamp::from_second(limits.old_send_date) {
            let civil = ts.to_zoned(picker.zone.clone()).datetime();
            if resolve_local(
                civil,
                &picker.zone,
                bounds.earliest_send_at,
                bounds.latest_send_at,
            )
            .is_ok()
            {
                if let Ok(value) = civil.to_string().parse() {
                    picker.input.update(cx, |s, cx| {
                        s.set_date_time(PickerDateTime::Single(Some(value)), w, cx)
                    });
                }
            }
        }
    }
    Some((
        picker,
        Grant {
            limits: bounds,
            received: Instant::now(),
        },
    ))
}
fn proposed(
    picker: &SchedulePicker,
    grant: &Grant,
    date: i64,
    cx: &App,
) -> Result<Selection, &'static str> {
    let selection = picker.selection(grant, cx)?;
    if selection.unix == date {
        return Err("Choose a different scheduled time.");
    }
    Ok(selection)
}
impl Desktop {
    pub(super) fn retime_send_busy(&self, chat: i64) -> bool {
        self.scoped_chat_busy(chat)
            || self.conversation.is_sending(chat)
            || self.attachments.sending(chat)
            || self.poll_creation.submitted_in(chat)
    }

    fn retime_visible(&self, serial: u64, generation: u64, cx: &App) -> Option<&Edit> {
        let list = self.text_delivery.visible_list(serial)?;
        self.text_delivery.retime.review.as_ref().filter(|r| {
            r.list_serial == serial
                && r.list_generation == list.generation
                && r.generation == generation
                && r.chat == list.chat
                && self.delivery_scope(r.chat, cx)
        })
    }
    pub(super) fn request_retime(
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
        let Some(row) = list.messages.iter().find(|m| m.message_id == message) else {
            return;
        };
        let Some(old_date) = old_date(row) else {
            return;
        };
        let chat = l.chat;
        let preview = row.preview.clone();
        let Some(generation) = self.text_delivery.next() else {
            return;
        };
        if !self.command(
            Command::RequestScheduledTimeEdit {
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
        self.text_delivery.retime.review = Some(Edit {
            list_serial: serial,
            list_generation,
            generation,
            chat,
            message,
            old_date,
            preview,
            phase: EditPhase::Checking,
        });
        cx.notify();
    }
    pub(crate) fn scheduled_time_edit_ready(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        result: Result<ScheduledTimeEditLimits, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.text_delivery.retime.review.as_ref().filter(|r| {
            r.chat == chat
                && r.message == message
                && r.generation == generation
                && matches!(r.phase, EditPhase::Checking)
        }) else {
            return;
        };
        let serial = r.list_serial;
        let old = r.old_date;
        if self.retime_visible(serial, generation, cx).is_none()
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            self.dismiss_retime(serial, cx);
            return;
        }
        let phase = match result {
            Ok(limits) if limits.old_send_date == old => match begin_picker(&limits, w, cx) {
                Some((picker, grant)) => EditPhase::Editing { picker, grant },
                None => EditPhase::Failed(
                    "Telegram’s scheduling window could not be verified. Refresh the list.".into(),
                ),
            },
            Ok(_) => EditPhase::Failed(
                "The scheduled time changed before review. Refresh the list.".into(),
            ),
            Err(reason) => EditPhase::Failed(reason),
        };
        if matches!(phase, EditPhase::Failed(_)) {
            let _ = self.command(
                Command::CancelScheduledTimeEdit {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
        }
        self.text_delivery.retime.review.as_mut().unwrap().phase = phase;
        cx.notify();
    }
    fn review_retime(
        &mut self,
        serial: u64,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.retime_visible(serial, generation, cx) else {
            return;
        };
        if !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let EditPhase::Editing { picker, grant } = &r.phase else {
            return;
        };
        let Ok(value) = proposed(picker, grant, r.old_date, cx) else {
            return;
        };
        let r = self.text_delivery.retime.review.as_mut().unwrap();
        if let EditPhase::Editing { picker, grant } =
            std::mem::replace(&mut r.phase, EditPhase::Checking)
        {
            r.phase = EditPhase::Reviewing {
                picker,
                grant,
                proposed: value,
            };
        }
        cx.notify();
    }
    fn revise_retime(
        &mut self,
        serial: u64,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .retime_visible(serial, generation, cx)
            .is_none_or(|r| !matches!(r.phase, EditPhase::Reviewing { .. }))
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let r = self.text_delivery.retime.review.as_mut().unwrap();
        if let EditPhase::Reviewing { picker, grant, .. } =
            std::mem::replace(&mut r.phase, EditPhase::Checking)
        {
            r.phase = EditPhase::Editing { picker, grant };
        }
        cx.notify();
    }
    fn confirm_retime(
        &mut self,
        serial: u64,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.retime_visible(serial, generation, cx) else {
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
        let EditPhase::Reviewing {
            picker,
            grant,
            proposed: chosen,
        } = &r.phase
        else {
            return;
        };
        if proposed(picker, grant, r.old_date, cx).ok().as_ref() != Some(chosen) {
            return;
        }
        let (chat, message, token, new_date, zone, list_generation) = (
            r.chat,
            r.message,
            grant.limits.token,
            chosen.unix,
            picker.zone.clone(),
            r.list_generation,
        );
        if self.command(
            Command::ConfirmScheduledTimeEdit {
                chat_id: chat,
                message_id: message,
                generation,
                token,
                new_send_date: new_date,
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
                    change: ScheduledChange::Retime { new_date, zone },
                    uncertain: None,
                    cancel_requested: false,
                },
            );
            self.text_delivery.retime.review.as_mut().unwrap().phase = EditPhase::Submitted;
        } else {
            self.text_delivery.retime.review.as_mut().unwrap().phase =
                EditPhase::Failed("The change could not be submitted. Refresh the list.".into());
            let _ = self.command(
                Command::CancelScheduledTimeEdit {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
        }
        cx.notify();
    }
    pub(super) fn dismiss_retime(&mut self, serial: u64, cx: &mut Context<Self>) {
        self.dismiss_scheduled_removal(serial, cx);
        if self
            .text_delivery
            .retime
            .review
            .as_ref()
            .is_none_or(|r| r.list_serial != serial)
        {
            return;
        }
        let r = self.text_delivery.retime.review.take().unwrap();
        if matches!(
            r.phase,
            EditPhase::Checking | EditPhase::Editing { .. } | EditPhase::Reviewing { .. }
        ) {
            let _ = self.command(
                Command::CancelScheduledTimeEdit {
                    chat_id: r.chat,
                    generation: r.generation,
                },
                cx,
            );
        }
    }
    fn back_from_retime(&mut self, serial: u64, generation: u64, cx: &mut Context<Self>) {
        let Some(r) = self.text_delivery.retime.review.as_ref().filter(|r| {
            r.list_serial == serial
                && r.generation == generation
                && !matches!(r.phase, EditPhase::Submitted)
        }) else {
            return;
        };
        let invalid = matches!(r.phase, EditPhase::Failed(_) | EditPhase::Unknown(_));
        self.dismiss_retime(serial, cx);
        if invalid
            && let Some(l) = self
                .text_delivery
                .list
                .as_mut()
                .filter(|l| l.serial == serial)
        {
            l.phase = ListPhase::Failed("Refresh scheduled messages before another review.".into());
        }
        cx.notify();
    }
    pub(super) fn leave_retime_scope(&mut self, chat: i64, cx: &mut Context<Self>) {
        let Some(owner) = self
            .text_delivery
            .retime
            .pending
            .get(&chat)
            .filter(|p| !p.cancel_requested && p.uncertain.is_none())
        else {
            return;
        };
        let generation = owner.generation;
        let command = match owner.change {
            ScheduledChange::Retime { .. } => Command::CancelScheduledTimeEdit {
                chat_id: chat,
                generation,
            },
            ScheduledChange::Removal => Command::DismissScheduledRemoval {
                chat_id: chat,
                generation,
            },
        };
        // Only an actual conversation scope change requests pre-wire
        // withdrawal. Closing the review is not a cancellation of an owner.
        if self.command(command, cx)
            && let Some(p) = self
                .text_delivery
                .retime
                .pending
                .get_mut(&chat)
                .filter(|p| p.generation == generation)
        {
            p.cancel_requested = true;
        }
    }
    pub(crate) fn scheduled_time_edit_result(
        &mut self,
        chat: i64,
        message: i64,
        generation: u64,
        token: u64,
        outcome: ScheduledTimeEditOutcome,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.text_delivery.retime.pending.get(&chat).filter(|p| {
            p.message == message && p.generation == generation && p.token == token
                // An unverified physical write is terminal for this worker.
                // Contradictory late events must not unlock or retry it.
                && p.uncertain.is_none()
        }) else {
            return;
        };
        let ScheduledChange::Retime { new_date, zone } = &p.change else {
            return;
        };
        let (serial, list_generation) = (p.list_serial, p.list_generation);
        let original = self.text_delivery.list.as_ref().is_some_and(|l| {
            l.serial == serial && l.generation == list_generation && l.chat == chat
        }) && self
            .text_delivery
            .retime
            .review
            .as_ref()
            .is_some_and(|r| r.generation == generation && r.list_serial == serial);
        let visible_same = self
            .text_delivery
            .list
            .as_ref()
            .filter(|l| l.chat == chat && l.dialog.is_some())
            .map(|l| l.serial);
        match outcome {
            ScheduledTimeEditOutcome::Rescheduled {
                message_id,
                send_date,
            } if message_id > 0 && send_date == *new_date => {
                let label = describe(send_date, zone)
                    .map(|v| v.local)
                    .unwrap_or_else(|| format!("{send_date} UTC seconds"));
                self.text_delivery.retime.pending.remove(&chat);
                let notice = (
                    format!("Scheduled time changed to {label}. Not delivered yet."),
                    false,
                );
                self.text_delivery
                    .retime
                    .notices
                    .insert(chat, notice.clone());
                self.text_delivery.notices.insert(chat, notice);
                if original {
                    self.text_delivery.retime.review = None;
                }
                if let Some(visible_serial) = visible_same {
                    // Even a list reopened while this write was outstanding may
                    // contain the old encoded ID. Invalidate and read back; do
                    // not promote any row based on the acknowledgement alone.
                    self.text_delivery.list.as_mut().unwrap().phase = ListPhase::Failed(
                        "Scheduled time changed. Refresh to see the current queue.".into(),
                    );
                    self.refresh_scheduled_list(visible_serial, cx);
                }
            }
            ScheduledTimeEditOutcome::Rejected(reason) => {
                self.text_delivery.retime.pending.remove(&chat);
                self.text_delivery
                    .retime
                    .notices
                    .insert(chat, (reason.clone(), true));
                self.text_delivery
                    .notices
                    .insert(chat, (reason.clone(), true));
                if original {
                    self.text_delivery.retime.review.as_mut().unwrap().phase =
                        EditPhase::Failed(reason);
                } else if visible_same.is_some() {
                    self.text_delivery.list.as_mut().unwrap().phase = ListPhase::Failed(
                        "Refresh scheduled messages before another review.".into(),
                    );
                }
            }
            other => {
                let reason = match other {
                    ScheduledTimeEditOutcome::Unverified(reason) => reason,
                    _ => "The returned scheduled identity or time could not be verified.".into(),
                };
                self.text_delivery
                    .retime
                    .pending
                    .get_mut(&chat)
                    .unwrap()
                    .uncertain = Some(reason.clone());
                if original {
                    self.text_delivery.retime.review.as_mut().unwrap().phase =
                        EditPhase::Unknown(reason);
                }
            }
        }
        cx.notify();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn scheduled_retime_date_fixture(&self) -> Option<Entity<DatePickerState>> {
        match &self.text_delivery.retime.review.as_ref()?.phase {
            EditPhase::Editing { picker, .. } => Some(picker.input.clone()),
            _ => None,
        }
    }
}

fn exact_time(unix: i64, zone: &TimeZone) -> Option<Selection> {
    if unix % 60 == 0 {
        return describe(unix, zone);
    }
    let instant = Timestamp::from_second(unix).ok()?;
    let local = instant.to_zoned(zone.clone());
    let utc = instant.to_zoned(TimeZone::UTC);
    Some(Selection {
        unix,
        local: format!(
            "{} (UTC{})",
            local.strftime("%Y-%m-%d %H:%M:%S"),
            local.offset()
        ),
        utc: utc.strftime("%Y-%m-%d %H:%M:%S UTC").to_string(),
    })
}
fn time_labels(
    s: &Selection,
    label: &'static str,
    id_local: &'static str,
    id_utc: &'static str,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(div().text_sm().font_semibold().child(label))
        .child(
            div()
                .id(id_local)
                .test_support()
                .role(Role::Label)
                .aria_value(s.local.clone())
                .text_sm()
                .child(s.local.clone()),
        )
        .child(
            div()
                .id(id_utc)
                .test_support()
                .role(Role::Label)
                .aria_value(s.utc.clone())
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(s.utc.clone()),
        )
}
pub(super) fn panel(owner: &Entity<Desktop>, serial: u64, cx: &App) -> Option<AnyElement> {
    if let Some(panel) = removal::panel(owner, serial, cx) {
        return Some(panel);
    }
    let app = owner.read(cx);
    let r = app
        .text_delivery
        .retime
        .review
        .as_ref()
        .filter(|r| r.list_serial == serial)?;
    let mut body=v_flex().min_w_0().gap_3().child(div().text_base().font_semibold().child("Change scheduled time"))
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Only the time changes. The message, its silent setting and formatting stay as scheduled."))
        .child(div().min_w_0().text_sm().child(r.preview.clone()));
    let zone = match &r.phase {
        EditPhase::Editing { picker, .. } | EditPhase::Reviewing { picker, .. } => {
            picker.zone.clone()
        }
        _ => TimeZone::system(),
    };
    if let Some(old) = exact_time(r.old_date, &zone) {
        body = body.child(time_labels(
            &old,
            "Currently scheduled",
            "retime-old-local",
            "retime-old-utc",
            cx,
        ));
    }
    match &r.phase {
        EditPhase::Checking=>body=body.child(div().id("retime-checking").test_support().text_sm().child("Checking the exact scheduled message and current date limits…")),
        EditPhase::Editing{picker,grant}=>{
            body=body.child(v_flex().gap_2().child(div().text_sm().font_semibold().child("New date and time"))
                .child(div().id("retime-date-picker").test_support().child(DatePicker::new(&picker.input).accessibility_label("New scheduled local date and time")))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("Time zone: {}",zone_name(&picker.zone)))));
            match proposed(picker,grant,r.old_date,cx){Ok(s)=>body=body.child(time_labels(&s,"Proposed time","retime-new-local","retime-new-utc",cx)),Err(reason)=>body=body.child(div().id("retime-time-error").test_support().text_sm().text_color(cx.theme().muted_foreground).child(reason))};
        }
        EditPhase::Reviewing{proposed,..}=>body=body.child(time_labels(proposed,"After saving","retime-new-local","retime-new-utc",cx)).child(div().text_sm().text_color(cx.theme().muted_foreground).child("Save changes only the native scheduled time. It does not deliver the message now.")),
        EditPhase::Submitted=>body=body.child(div().id("retime-pending").test_support().text_sm().child("Waiting for Telegram to verify the new scheduled time…")),
        EditPhase::Failed(reason)|EditPhase::Unknown(reason)=>body=body.child(div().id("retime-error").test_support().text_sm().text_color(cx.theme().danger).child(reason.clone())),
    }
    Some(body.into_any_element())
}
pub(super) fn footer(owner: &Entity<Desktop>, serial: u64, cx: &App) -> Option<AnyElement> {
    if let Some(footer) = removal::footer(owner, serial, cx) {
        return Some(footer);
    }
    let app = owner.read(cx);
    let r = app
        .text_delivery
        .retime
        .review
        .as_ref()
        .filter(|r| r.list_serial == serial)?;
    let generation = r.generation;
    let mut row = h_flex().flex_wrap().gap_2().justify_end();
    let weak = owner.downgrade();
    if matches!(r.phase, EditPhase::Submitted) {
        row = row.child(Button::new("scheduled-list-close").label("Done").on_click(
            move |_, w, cx| {
                let _ = weak.update(cx, |v, cx| v.close_scheduled_list(serial, w, cx));
            },
        ));
    } else {
        row = row.child(
            Button::new("cancel-retime")
                .ghost()
                .label(
                    if matches!(r.phase, EditPhase::Failed(_) | EditPhase::Unknown(_)) {
                        "Back to list"
                    } else {
                        "Cancel"
                    },
                )
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.back_from_retime(serial, generation, cx));
                }),
        );
    }
    match &r.phase {
        EditPhase::Editing { picker, grant } => {
            let weak = owner.downgrade();
            row = row.child(
                Button::new("review-retime")
                    .primary()
                    .label("Review new time")
                    .disabled(proposed(picker, grant, r.old_date, cx).is_err())
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| v.review_retime(serial, generation, w, cx));
                    }),
            );
        }
        EditPhase::Reviewing {
            picker,
            grant,
            proposed: chosen,
        } => {
            let weak = owner.downgrade();
            row = row.child(
                Button::new("revise-retime")
                    .ghost()
                    .label("Edit again")
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| v.revise_retime(serial, generation, w, cx));
                    }),
            );
            let weak = owner.downgrade();
            row = row.child(
                Button::new("confirm-retime")
                    .primary()
                    .label("Save scheduled time")
                    .disabled(proposed(picker, grant, r.old_date, cx).ok().as_ref() != Some(chosen))
                    .on_click(move |_, w, cx| {
                        let _ =
                            weak.update(cx, |v, cx| v.confirm_retime(serial, generation, w, cx));
                    }),
            );
        }
        _ => {}
    }
    Some(row.into_any_element())
}
