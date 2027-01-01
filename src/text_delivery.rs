//! Explicit delivery options for ordinary text only. The native schedule
//! acknowledgement is not delivery, and a review never borrows the live
//! composer after approval. No scheduled messages are synthesized.
#[path = "scheduled_retime_ui.rs"]
mod retime;
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        date_picker::{DatePicker, DatePickerState, DateTime as PickerDateTime},
        dialog::DialogId,
        menu::PopupMenuItem,
        scroll::ScrollableElement as _,
        time_field::{HourCycle, TimePrecision},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use jiff::{Timestamp, civil::DateTime as CivilDateTime, tz::TimeZone};
use std::{collections::HashMap, time::Instant};
use telegram_core::{
    Command, ScheduledList, ScheduledStatus, ScheduledWhen, TextDeliveryLimits, TextDeliveryMode,
    TextDeliveryOutcome, TextFormatting, TextSpan, validate_draft,
};

#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    revision: u64,
    text: String,
    spans: Vec<TextSpan>,
}
impl Snapshot {
    fn preview(&self) -> String {
        TextFormatting::Styled(self.spans.clone()).preview(&self.text)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Silent,
    Schedule,
}
struct Grant {
    limits: TextDeliveryLimits,
    received: Instant,
}
impl Grant {
    fn earliest(&self) -> i64 {
        self.limits
            .earliest_send_at
            .saturating_add(i64::try_from(self.received.elapsed().as_secs()).unwrap_or(i64::MAX))
    }
}
struct SchedulePicker {
    input: Entity<DatePickerState>,
    zone: TimeZone,
    silent: bool,
    _subscription: Subscription,
}
#[derive(Clone, PartialEq, Eq)]
struct Selection {
    unix: i64,
    local: String,
    utc: String,
}
fn zone_name(zone: &TimeZone) -> &str {
    zone.iana_name().unwrap_or("System local time")
}
fn describe(unix: i64, zone: &TimeZone) -> Option<Selection> {
    let instant = Timestamp::from_second(unix).ok()?;
    let local = instant.to_zoned(zone.clone());
    let utc = instant.to_zoned(TimeZone::UTC);
    Some(Selection {
        unix,
        local: format!(
            "{} (UTC{})",
            local.strftime("%Y-%m-%d %H:%M"),
            local.offset()
        ),
        utc: utc.strftime("%Y-%m-%d %H:%M UTC").to_string(),
    })
}
fn resolve_local(
    civil: CivilDateTime,
    zone: &TimeZone,
    earliest: i64,
    latest: i64,
) -> Result<Selection, &'static str> {
    let local = zone
        .to_ambiguous_zoned(civil)
        .unambiguous()
        .map_err(|_| "This local time is ambiguous or does not exist. Choose a different time.")?;
    let unix = local.timestamp().as_second();
    if unix < earliest {
        return Err("Choose a time at least two minutes in the future according to Telegram.");
    }
    if unix > latest {
        return Err("Choose a date within Telegram’s scheduling limit.");
    }
    describe(unix, zone).ok_or("The selected time is unavailable.")
}
fn initial_selection(limits: &TextDeliveryLimits, zone: &TimeZone) -> Option<PickerDateTime> {
    // Choose a convenient future minute, then validate its local civil value.
    // During a daylight-saving fold, skip to an unambiguous minute rather
    // than silently choosing one of the two possible UTC offsets.
    let min_minute = limits
        .earliest_send_at
        .checked_add(59)?
        .div_euclid(60)
        .checked_mul(60)?;
    let max_minute = limits.latest_send_at.div_euclid(60).checked_mul(60)?;
    if min_minute > max_minute {
        return None;
    }
    let mut proposed = limits
        .native_unix_time
        .checked_add(300)?
        .checked_add(59)?
        .div_euclid(60)
        .checked_mul(60)?
        .clamp(min_minute, max_minute);
    for _ in 0..300 {
        let civil = Timestamp::from_second(proposed)
            .ok()?
            .to_zoned(zone.clone())
            .datetime();
        if resolve_local(civil, zone, limits.earliest_send_at, limits.latest_send_at).is_ok() {
            return Some(PickerDateTime::Single(Some(
                civil.to_string().parse().ok()?,
            )));
        }
        proposed = proposed.checked_add(60)?;
        if proposed > max_minute {
            break;
        }
    }
    None
}
impl SchedulePicker {
    fn new(limits: &TextDeliveryLimits, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let zone = TimeZone::system();
        let initial = initial_selection(limits, &zone);
        let input = cx.new(|cx| {
            let mut state = DatePickerState::new(w, cx)
                .date_format("%Y-%m-%d %H:%M")
                .time_precision(TimePrecision::Minute)
                .hour_cycle(HourCycle::H23);
            if let Some(value) = initial {
                state.set_date_time(value, w, cx);
            }
            state
        });
        let subscription = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            input,
            zone,
            silent: false,
            _subscription: subscription,
        }
    }
    fn selection(&self, grant: &Grant, cx: &App) -> Result<Selection, &'static str> {
        let value = self
            .input
            .read(cx)
            .date_time()
            .start()
            .ok_or("Choose a date and time.")?;
        let civil = value
            .to_string()
            .parse::<CivilDateTime>()
            .map_err(|_| "The selected local time is unavailable.")?;
        resolve_local(
            civil,
            &self.zone,
            grant.earliest(),
            grant.limits.latest_send_at,
        )
    }
}
enum Phase {
    Checking,
    Ready(Grant),
    Failed(String),
    Submitted,
}
struct Review {
    serial: u64,
    generation: u64,
    chat: i64,
    snapshot: Snapshot,
    kind: Kind,
    picker: Option<SchedulePicker>,
    dialog: Option<DialogId>,
    phase: Phase,
}
struct Submission {
    generation: u64,
    token: u64,
    snapshot: Snapshot,
    mode: TextDeliveryMode,
    zone: Option<TimeZone>,
    uncertain: Option<String>,
    cancel_requested: bool,
}
enum ListPhase {
    Loading,
    Ready(ScheduledList),
    Failed(String),
}
struct ListView {
    serial: u64,
    generation: u64,
    chat: i64,
    dialog: Option<DialogId>,
    phase: ListPhase,
}
#[derive(Default)]
pub(crate) struct TextDelivery {
    sequence: u64,
    review: Option<Review>,
    list: Option<ListView>,
    retime: retime::RetimeState,
    pending: HashMap<i64, Submission>,
    notices: HashMap<i64, (String, bool)>,
}
impl TextDelivery {
    pub(crate) fn switch_busy(&self) -> bool {
        self.modal_active() || !self.pending.is_empty() || self.retime.any_pending()
    }

    pub(crate) fn modal_active(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.dialog.is_some())
            || self.list.as_ref().is_some_and(|l| l.dialog.is_some())
    }
    pub(crate) fn submitted_in(&self, chat: i64) -> bool {
        self.pending.contains_key(&chat) || self.retime.busy(chat)
    }
    pub(crate) fn schedule_edit_native_write_pending(&self) -> bool {
        self.retime.any_pending()
    }
    pub(crate) fn blocks_typing(&self, chat: i64) -> bool {
        self.modal_active() || self.submitted_in(chat)
    }
    fn next(&mut self) -> Option<u64> {
        self.sequence = self.sequence.checked_add(1)?;
        Some(self.sequence)
    }
    fn visible_review(&self, serial: u64) -> Option<&Review> {
        self.review
            .as_ref()
            .filter(|r| r.serial == serial && r.dialog.is_some())
    }
    fn visible_list(&self, serial: u64) -> Option<&ListView> {
        self.list
            .as_ref()
            .filter(|l| l.serial == serial && l.dialog.is_some())
    }
}
impl Desktop {
    pub(crate) fn delivery_scope(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && !self.edit_request_in(chat)
            && self.conversation.chat_id == Some(chat)
            && self.discovery.global_scope().is_none()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.settings.visible()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && !self.voice_recorder.modal_active()
            && self.inbox.read(cx).delegate().can_send_with_options(chat) == Some(true)
            && self.inbox.read(cx).delegate().can_send(chat) == Some(true)
    }
    fn delivery_draft(&self, chat: i64, cx: &App) -> Option<Snapshot> {
        if !self.delivery_scope(chat, cx)
            || self.message_tools.intents.contains_key(&chat)
            || self
                .message_tools
                .edits_pending
                .iter()
                .any(|t| t.chat == chat)
            || self.attachments.reviewing(chat)
            || self.attachments.picker_in_progress()
            || self.exports.busy()
            || self.conversation.is_sending(chat)
            || self.scoped_chat_busy(chat)
            || self.poll_creation.submitted_in(chat)
            || self.text_delivery.submitted_in(chat)
        {
            return None;
        }
        let composer = self.composer.read(cx);
        if composer.is_composing() {
            return None;
        }
        let text = composer.value().to_string();
        let revision = self.conversation.revision(chat);
        if revision == u64::MAX || self.conversation.draft(chat) != text {
            return None;
        }
        let spans = self.rich.spans(chat, &text).ok()?;
        validate_draft(&text, &spans).ok()?;
        Some(Snapshot {
            revision,
            text,
            spans,
        })
    }
    pub(crate) fn send_options_button(
        &self,
        chat: i64,
        button: Button,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.delivery_scope(chat, cx) || self.message_tools.intents.contains_key(&chat) {
            return button.into_any_element();
        }
        let session = self.session_id();
        let owner = cx.weak_entity();
        div()
            .id("send-options")
            .test_support()
            .child(
                DropdownButton::new(("chat-send-options", chat as u64))
                    .button(button)
                    .menu_accessibility_label("Send options and scheduled messages")
                    .dropdown_menu(move |menu, _, cx| {
                        let eligible = owner.upgrade().is_some_and(|v| {
                            v.read(cx).session_id() == session
                                && v.read(cx).delivery_scope(chat, cx)
                        });
                        let writable = eligible
                            && owner.upgrade().is_some_and(|v| {
                                v.read(cx).delivery_draft(chat, cx).is_some()
                                    && !v.read(cx).text_delivery.modal_active()
                            });
                        let silent_owner = owner.clone();
                        let schedule_owner = owner.clone();
                        let list_owner = owner.clone();
                        menu.item(
                            PopupMenuItem::new("Send silently…")
                                .disabled(!writable)
                                .on_click(move |_, w, cx| {
                                    let _ = silent_owner.update(cx, |v, cx| {
                                        if v.session_id() == session {
                                            v.open_text_delivery(chat, Kind::Silent, w, cx);
                                        }
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new("Schedule…")
                                .disabled(!writable)
                                .on_click(move |_, w, cx| {
                                    let _ = schedule_owner.update(cx, |v, cx| {
                                        if v.session_id() == session {
                                            v.open_text_delivery(chat, Kind::Schedule, w, cx);
                                        }
                                    });
                                }),
                        )
                        .item(PopupMenuItem::separator())
                        .item(
                            PopupMenuItem::new("Scheduled messages…")
                                .disabled(!eligible)
                                .on_click(move |_, w, cx| {
                                    let _ = list_owner.update(cx, |v, cx| {
                                        if v.session_id() == session {
                                            v.open_scheduled_list(chat, w, cx);
                                        }
                                    });
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
    fn open_text_delivery(
        &mut self,
        chat: i64,
        kind: Kind,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text_delivery.modal_active()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(snapshot) = self.delivery_draft(chat, cx) else {
            return;
        };
        let Some(serial) = self.text_delivery.next() else {
            return;
        };
        if !self.command(
            Command::RequestTextDelivery {
                chat_id: chat,
                generation: serial,
            },
            cx,
        ) {
            return;
        }
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.text_delivery.notices.remove(&chat);
        self.text_delivery.review = Some(Review {
            serial,
            generation: serial,
            chat,
            snapshot,
            kind,
            picker: None,
            dialog: None,
            phase: Phase::Checking,
        });
        let owner = cx.entity();
        let body = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            DeliveryPanel {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        let footer = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            DeliveryFooter {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(if kind == Kind::Schedule {
                    "Schedule message"
                } else {
                    "Send silently?"
                })
                .width(px(460.))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.dismiss_text_delivery(serial, cx));
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        self.text_delivery.review.as_mut().unwrap().dialog = Some(id);
        cx.notify();
    }
    pub(crate) fn text_delivery_ready(
        &mut self,
        chat: i64,
        generation: u64,
        result: Result<TextDeliveryLimits, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self.text_delivery.review.as_ref().filter(|r| {
            r.chat == chat
                && r.generation == generation
                && r.dialog.is_some()
                && matches!(r.phase, Phase::Checking)
        }) else {
            return;
        };
        let serial = review.serial;
        if !self.delivery_scope(chat, cx) {
            self.close_text_delivery(serial, w, cx);
            return;
        }
        if self.delivery_draft(chat, cx).as_ref() != Some(&review.snapshot) {
            self.reject_delivery_review(
                serial,
                "The message draft changed. Close and review the current draft again.",
                cx,
            );
            return;
        }
        match result {
            Ok(limits)
                if limits.token != 0
                    && limits.native_unix_time > 0
                    && limits.earliest_send_at > limits.native_unix_time
                    && limits.latest_send_at >= limits.earliest_send_at
                    && limits.latest_send_at <= i64::from(i32::MAX) =>
            {
                let review = self.text_delivery.review.as_mut().unwrap();
                if review.kind == Kind::Schedule && review.picker.is_none() {
                    review.picker = Some(SchedulePicker::new(&limits, w, cx));
                }
                review.phase = Phase::Ready(Grant {
                    limits,
                    received: Instant::now(),
                });
            }
            Ok(_) => self.reject_delivery_review(
                serial,
                "Telegram returned invalid scheduling limits.",
                cx,
            ),
            Err(reason) => {
                self.text_delivery.review.as_mut().unwrap().phase = Phase::Failed(reason)
            }
        }
        cx.notify();
    }
    fn reject_delivery_review(&mut self, serial: u64, reason: &str, cx: &mut Context<Self>) {
        let Some(r) = self.text_delivery.visible_review(serial) else {
            return;
        };
        let (chat, generation) = (r.chat, r.generation);
        let _ = self.command(
            Command::CancelTextDelivery {
                chat_id: chat,
                generation,
            },
            cx,
        );
        self.text_delivery.review.as_mut().unwrap().phase = Phase::Failed(reason.into());
        cx.notify();
    }
    fn schedule_silent(
        &mut self,
        serial: u64,
        generation: u64,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = self.text_delivery.review.as_mut().filter(|r| {
            r.serial == serial
                && r.generation == generation
                && r.dialog.is_some()
                && matches!(r.phase, Phase::Ready(_))
        }) && let Some(p) = r.picker.as_mut()
        {
            p.silent = value;
            cx.notify();
        }
    }
    fn delivery_mode(&self, r: &Review, cx: &App) -> Result<TextDeliveryMode, &'static str> {
        let Phase::Ready(grant) = &r.phase else {
            return Err("Telegram has not verified the message options.");
        };
        match r.kind {
            Kind::Silent => Ok(TextDeliveryMode::Silent),
            Kind::Schedule => {
                let picker = r.picker.as_ref().ok_or("Choose a date and time.")?;
                let selection = picker.selection(grant, cx)?;
                Ok(TextDeliveryMode::Scheduled {
                    send_date: selection.unix,
                    silent: picker.silent,
                })
            }
        }
    }
    fn confirm_text_delivery(
        &mut self,
        serial: u64,
        generation: u64,
        token: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.text_delivery.visible_review(serial).filter(|r| {
            r.generation == generation && matches!(&r.phase,Phase::Ready(g)if g.limits.token==token)
        }) else {
            return;
        };
        if !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
            || self.delivery_draft(r.chat, cx).as_ref() != Some(&r.snapshot)
        {
            return;
        }
        let Ok(mode) = self.delivery_mode(r, cx) else {
            cx.notify();
            return;
        };
        let chat = r.chat;
        let snapshot = r.snapshot.clone();
        let zone = r.picker.as_ref().map(|p| p.zone.clone());
        if self.command(
            Command::SendTextWithOptions {
                chat_id: chat,
                generation,
                token,
                text: snapshot.text.clone(),
                spans: snapshot.spans.clone(),
                mode,
            },
            cx,
        ) {
            self.text_delivery.pending.insert(
                chat,
                Submission {
                    generation,
                    token,
                    snapshot,
                    mode,
                    zone,
                    uncertain: None,
                    cancel_requested: false,
                },
            );
            self.text_delivery.review.as_mut().unwrap().phase = Phase::Submitted;
        } else {
            let reason = self
                .error
                .take()
                .unwrap_or_else(|| "The session could not accept this message.".into());
            self.reject_delivery_review(serial, &reason, cx);
        }
        cx.notify();
    }

    fn retry_delivery_review(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self
            .text_delivery
            .visible_review(serial)
            .filter(|r| matches!(r.phase, Phase::Failed(_)))
        else {
            return;
        };
        let chat = r.chat;
        if !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.delivery_draft(chat, cx).as_ref() != Some(&r.snapshot)
        {
            return;
        }
        let Some(generation) = self.text_delivery.next() else {
            return;
        };
        if self.command(
            Command::RequestTextDelivery {
                chat_id: chat,
                generation,
            },
            cx,
        ) {
            let r = self.text_delivery.review.as_mut().unwrap();
            r.generation = generation;
            r.phase = Phase::Checking;
            cx.notify();
        }
    }

    fn clear_delivered_snapshot(
        &mut self,
        chat: i64,
        snapshot: &Snapshot,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.message_tools.intents.contains_key(&chat)
            || self.rich.spans(chat, &snapshot.text).ok().as_ref() != Some(&snapshot.spans)
            || (self.conversation.chat_id == Some(chat)
                && (self.composer.read(cx).is_composing()
                    || self.composer.read(cx).value().as_ref() != snapshot.text))
        {
            return;
        }
        if self
            .conversation
            .clear_reviewed_draft(chat, snapshot.revision, &snapshot.text)
        {
            self.private_draft_delivered(
                crate::private_drafts::chat_key(chat),
                snapshot.revision,
                cx,
            );
            self.rich.clear_draft(chat);
            if self.conversation.chat_id == Some(chat) {
                // Programmatic set_value does not emit an ordinary draft edit
                // and never focuses a hidden composer.
                self.composer.update(cx, |s, cx| s.set_value("", w, cx));
            }
        }
    }

    pub(crate) fn text_delivery_result(
        &mut self,
        chat: i64,
        generation: u64,
        token: u64,
        outcome: TextDeliveryOutcome,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self
            .text_delivery
            .pending
            .get(&chat)
            .filter(|p| p.generation == generation && p.token == token)
        else {
            return;
        };
        let review_serial = self
            .text_delivery
            .review
            .as_ref()
            .filter(|r| {
                r.chat == chat && r.generation == generation && matches!(r.phase, Phase::Submitted)
            })
            .map(|r| r.serial);
        let note = match (&outcome, pending.mode) {
            (TextDeliveryOutcome::Sent, TextDeliveryMode::Silent) => {
                Some("Message sent silently.".to_owned())
            }
            (TextDeliveryOutcome::Sent, TextDeliveryMode::Regular) => {
                Some("Message sent.".to_owned())
            }
            (
                TextDeliveryOutcome::Scheduled {
                    message_id,
                    send_date,
                },
                TextDeliveryMode::Scheduled {
                    send_date: expected,
                    ..
                },
            ) if *message_id > 0 && *send_date == expected => {
                let time = describe(
                    *send_date,
                    &pending.zone.clone().unwrap_or_else(TimeZone::system),
                )
                .map(|s| s.local)
                .unwrap_or_else(|| "the reviewed time".into());
                Some(format!("Scheduled for {time}. Not delivered yet."))
            }
            _ => None,
        };
        if let Some(note) = note {
            let pending = self.text_delivery.pending.remove(&chat).unwrap();
            self.clear_delivered_snapshot(chat, &pending.snapshot, w, cx);
            self.text_delivery.notices.insert(chat, (note, false));
            if let Some(serial) = review_serial {
                self.close_text_delivery(serial, w, cx);
            }
        } else {
            match outcome {
                TextDeliveryOutcome::Rejected(reason) => {
                    self.text_delivery.pending.remove(&chat);
                    if review_serial.is_some() {
                        self.text_delivery.review.as_mut().unwrap().phase = Phase::Failed(reason);
                    } else {
                        self.text_delivery.notices.insert(chat, (reason, true));
                    }
                }
                TextDeliveryOutcome::Unverified(reason) => {
                    self.text_delivery.pending.get_mut(&chat).unwrap().uncertain = Some(reason);
                }
                _ => {
                    self.text_delivery.pending.get_mut(&chat).unwrap().uncertain =
                        Some("Telegram’s result did not match the reviewed delivery option.".into())
                }
            }
        }
        cx.notify();
    }

    fn dismiss_text_delivery(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(r) = self.text_delivery.visible_review(serial) else {
            return;
        };
        let (chat, generation, cancel) = (
            r.chat,
            r.generation,
            matches!(r.phase, Phase::Checking | Phase::Ready(_)),
        );
        self.text_delivery.review = None;
        if cancel {
            let _ = self.command(
                Command::CancelTextDelivery {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
        }
        cx.notify();
    }
    fn close_text_delivery(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self
            .text_delivery
            .visible_review(serial)
            .and_then(|r| r.dialog);
        self.dismiss_text_delivery(serial, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }

    fn open_scheduled_list(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.delivery_scope(chat, cx)
            || self.text_delivery.modal_active()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.attachments.picker_in_progress()
            || self.exports.busy()
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(serial) = self.text_delivery.next() else {
            return;
        };
        if !self.command(
            Command::RequestScheduledMessages {
                chat_id: chat,
                generation: serial,
            },
            cx,
        ) {
            return;
        }
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.text_delivery.list = Some(ListView {
            serial,
            generation: serial,
            chat,
            dialog: None,
            phase: ListPhase::Loading,
        });
        let owner = cx.entity();
        let body = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            ScheduledPanel {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        let footer = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            ScheduledFooter {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Scheduled messages")
                .width(px(500.))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.dismiss_scheduled_list(serial, cx));
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        self.text_delivery.list.as_mut().unwrap().dialog = Some(id);
        cx.notify();
    }
    fn refresh_scheduled_list(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(l) = self.text_delivery.visible_list(serial).filter(|l| {
            !matches!(l.phase, ListPhase::Loading) && !self.text_delivery.retime.reviewing(serial)
        }) else {
            return;
        };
        let chat = l.chat;
        if !self.delivery_scope(chat, cx) {
            return;
        }
        let Some(generation) = self.text_delivery.next() else {
            return;
        };
        if self.command(
            Command::RequestScheduledMessages {
                chat_id: chat,
                generation,
            },
            cx,
        ) {
            let l = self.text_delivery.list.as_mut().unwrap();
            l.generation = generation;
            l.phase = ListPhase::Loading;
            cx.notify();
        }
    }
    pub(crate) fn scheduled_messages_result(
        &mut self,
        chat: i64,
        generation: u64,
        result: Result<ScheduledList, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.delivery_scope(chat, cx) {
            return;
        }
        let Some(l) = self.text_delivery.list.as_mut().filter(|l| {
            l.chat == chat
                && l.generation == generation
                && l.dialog.is_some()
                && matches!(l.phase, ListPhase::Loading)
        }) else {
            return;
        };
        l.phase = match result {
            Ok(list) => ListPhase::Ready(list),
            Err(reason) => ListPhase::Failed(reason),
        };
        cx.notify();
    }
    fn dismiss_scheduled_list(&mut self, serial: u64, cx: &mut Context<Self>) {
        if self.text_delivery.visible_list(serial).is_some() {
            self.dismiss_retime(serial, cx);
            self.text_delivery.list = None;
            cx.notify();
        }
    }
    fn close_scheduled_list(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self
            .text_delivery
            .visible_list(serial)
            .and_then(|l| l.dialog);
        self.dismiss_scheduled_list(serial, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }

    /// Actual scope changes may withdraw a queued native operation. Closing
    /// only the review does not cancel a submitted message.
    pub(crate) fn leave_text_delivery_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let chat = self
            .text_delivery
            .review
            .as_ref()
            .map(|r| r.chat)
            .or(self.text_delivery.list.as_ref().map(|l| l.chat))
            .or(self.conversation.chat_id);
        if let Some(serial) = self.text_delivery.review.as_ref().map(|r| r.serial) {
            self.close_text_delivery(serial, w, cx);
        }
        if let Some(serial) = self.text_delivery.list.as_ref().map(|l| l.serial) {
            self.close_scheduled_list(serial, w, cx);
        }
        if let Some(chat) = chat {
            self.leave_retime_scope(chat, cx);
        }
        if let Some(chat) = chat
            && let Some(generation) = self
                .text_delivery
                .pending
                .get(&chat)
                .filter(|p| !p.cancel_requested && p.uncertain.is_none())
                .map(|p| p.generation)
            && self.command(
                Command::CancelTextDelivery {
                    chat_id: chat,
                    generation,
                },
                cx,
            )
            && let Some(p) = self
                .text_delivery
                .pending
                .get_mut(&chat)
                .filter(|p| p.generation == generation)
        {
            p.cancel_requested = true;
        }
    }
    pub(crate) fn reset_text_delivery(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.text_delivery.review.take().and_then(|r| r.dialog);
        let list_dialog = self.text_delivery.list.take().and_then(|l| l.dialog);
        self.text_delivery.pending.clear();
        self.text_delivery.retime.clear();
        self.text_delivery.notices.clear();
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
        if let Some(id) = list_dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn reconcile_text_delivery(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self
            .text_delivery
            .review
            .as_ref()
            .filter(|r| r.dialog.is_some())
        {
            if !self.delivery_scope(r.chat, cx) || (Self::narrow(w) && self.show_inbox) {
                self.leave_text_delivery_scope(w, cx);
            } else if matches!(r.phase, Phase::Checking | Phase::Ready(_))
                && self.delivery_draft(r.chat, cx).as_ref() != Some(&r.snapshot)
            {
                let serial = r.serial;
                self.reject_delivery_review(
                    serial,
                    "The message draft changed. Close and review the current draft again.",
                    cx,
                );
            }
        } else if let Some(l) = self
            .text_delivery
            .list
            .as_ref()
            .filter(|l| l.dialog.is_some())
            && (!self.delivery_scope(l.chat, cx) || (Self::narrow(w) && self.show_inbox))
        {
            self.leave_text_delivery_scope(w, cx);
        }
    }
    pub(crate) fn text_delivery_status(&self, chat: i64) -> Option<(String, bool)> {
        if let Some(p) = self.text_delivery.pending.get(&chat) {
            return Some(match &p.uncertain {
                Some(reason) => (
                    format!(
                        "Delivery not confirmed. {reason} Do not resend until Telegram confirms."
                    ),
                    true,
                ),
                None => (
                    match p.mode {
                        TextDeliveryMode::Scheduled { .. } => {
                            "Waiting for Telegram to confirm scheduling…"
                        }
                        _ => "Waiting for Telegram to confirm the silent send…",
                    }
                    .into(),
                    false,
                ),
            });
        }
        self.text_delivery
            .retime
            .status(chat)
            .or_else(|| self.text_delivery.notices.get(&chat).cloned())
    }
}

struct DeliveryPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for DeliveryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let serial = self.serial;
        let Some(r) = app.text_delivery.visible_review(serial) else {
            return base;
        };
        let generation = r.generation;
        let current = app.delivery_draft(r.chat, cx).as_ref() == Some(&r.snapshot);
        let base = base
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "To {}",
                        app.inbox
                            .read(cx)
                            .delegate()
                            .title(r.chat)
                            .unwrap_or("this chat")
                    )),
            )
            .child(
                div()
                    .max_h(rems(6.))
                    .overflow_y_scrollbar()
                    .p_3()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .id("delivery-preview")
                            .test_support()
                            .role(Role::Label)
                            .aria_value(r.snapshot.preview())
                            .text_sm()
                            .child(r.snapshot.preview()),
                    ),
            );
        let base = if r.kind == Kind::Silent {
            base.child(
                div()
                    .text_sm()
                    .child("The message will be sent without a notification sound."),
            )
        } else if let Some(picker) = &r.picker {
            let ready = matches!(r.phase, Phase::Ready(_)) && current;
            let weak = owner.downgrade();
            let selected = if let Phase::Ready(grant) = &r.phase {
                Some(picker.selection(grant, cx))
            } else {
                None
            };
            base.child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child("Date and time"))
                    .child(
                        div().id("schedule-time-picker").test_support().child(
                            DatePicker::new(&picker.input)
                                .accessibility_label("Scheduled local date and time")
                                .disabled(!ready),
                        ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Time zone: {}", zone_name(&picker.zone))),
                    )
                    .when_some(selected, |v, selection| match selection {
                        Ok(s) => v.child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .id("schedule-local-review")
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_value(s.local.clone())
                                        .text_sm()
                                        .font_semibold()
                                        .child(s.local),
                                )
                                .child(
                                    div()
                                        .id("schedule-utc-review")
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_value(s.utc.clone())
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(s.utc),
                                ),
                        ),
                        Err(reason) => v.child(
                            div()
                                .id("schedule-time-error")
                                .test_support()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(reason),
                        ),
                    }),
            )
            .child(
                Checkbox::new("schedule-silent")
                    .checked(picker.silent)
                    .disabled(!ready)
                    .label("Send without sound")
                    .on_click(move |checked, _, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            v.schedule_silent(serial, generation, *checked, cx)
                        });
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Telegram queues the message; it is not delivered yet."),
            )
        } else {
            base
        };
        match &r.phase {
            Phase::Checking => base.child(
                div()
                    .id("delivery-checking")
                    .test_support()
                    .text_sm()
                    .child("Checking message options with Telegram…"),
            ),
            Phase::Ready(_) => base.when(!current, |v| {
                v.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child("The draft changed. Review it again before sending."),
                )
            }),
            Phase::Failed(reason) => base.child(
                div()
                    .id("delivery-error")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(reason.clone()),
            ),
            Phase::Submitted => base
                .child(
                    div()
                        .id("delivery-pending")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            app.text_delivery_status(r.chat)
                                .map(|(s, _)| s)
                                .unwrap_or_else(|| "Waiting for Telegram…".into()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Closing this form does not cancel a submitted message."),
                ),
        }
    }
}
struct DeliveryFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for DeliveryFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().gap_2().justify_end();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let serial = self.serial;
        let Some(r) = app.text_delivery.visible_review(serial) else {
            return base;
        };
        let weak = owner.downgrade();
        let base = base.child(
            Button::new("delivery-cancel")
                .ghost()
                .label(if matches!(r.phase, Phase::Submitted) {
                    "Close"
                } else {
                    "Cancel"
                })
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_text_delivery(serial, w, cx));
                }),
        );
        match &r.phase {
            Phase::Ready(grant) => {
                let generation = r.generation;
                let token = grant.limits.token;
                let valid = app.delivery_draft(r.chat, cx).as_ref() == Some(&r.snapshot)
                    && app.delivery_mode(r, cx).is_ok();
                let weak = owner.downgrade();
                base.child(
                    Button::new("delivery-confirm")
                        .primary()
                        .label(if r.kind == Kind::Schedule {
                            "Schedule message"
                        } else {
                            "Send silently"
                        })
                        .disabled(!valid)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| {
                                v.confirm_text_delivery(serial, generation, token, w, cx)
                            });
                        }),
                )
            }
            Phase::Failed(_) => {
                let weak = owner.downgrade();
                base.child(
                    Button::new("delivery-retry")
                        .label("Check again")
                        .disabled(app.delivery_draft(r.chat, cx).as_ref() != Some(&r.snapshot))
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| v.retry_delivery_review(serial, w, cx));
                        }),
                )
            }
            _ => base,
        }
    }
}
fn list_when(when: &ScheduledWhen, zone: &TimeZone) -> String {
    match when {
        ScheduledWhen::AtDate {
            send_date,
            repeat_period,
        } => {
            let time = describe(*send_date, zone)
                .map(|s| s.local)
                .unwrap_or_else(|| "Time unavailable".into());
            if *repeat_period > 0 {
                format!("{time} · Repeats every {repeat_period} seconds")
            } else {
                time
            }
        }
        ScheduledWhen::WhenOnline => "When the recipient is online".into(),
        ScheduledWhen::VideoProcessing { send_date } => {
            if *send_date > 0 {
                describe(*send_date, zone)
                    .map(|s| format!("After video processing · {}", s.local))
                    .unwrap_or_else(|| "After video processing".into())
            } else {
                "After video processing".into()
            }
        }
        ScheduledWhen::Unknown => "Delivery time unavailable".into(),
    }
}
struct ScheduledPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for ScheduledPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let Some(l) = app.text_delivery.visible_list(self.serial) else {
            return base;
        };
        if let Some(body) = retime::panel(&owner, self.serial, cx) {
            return base.child(body);
        }
        let base = base.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "In {}",
                    app.inbox
                        .read(cx)
                        .delegate()
                        .title(l.chat)
                        .unwrap_or("this chat")
                )),
        );
        let base = base.when_some(
            app.text_delivery.retime.list_notice(l.chat),
            |v, (label, error)| {
                v.child(
                    div()
                        .id("scheduled-list-notice")
                        .test_support()
                        .role(Role::Label)
                        .aria_value(label.clone())
                        .text_sm()
                        .text_color(if error {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(label),
                )
            },
        );
        match &l.phase {
            ListPhase::Loading => base.child(
                div()
                    .id("scheduled-list-loading")
                    .test_support()
                    .text_sm()
                    .child("Loading scheduled messages from Telegram…"),
            ),
            ListPhase::Failed(reason) => base.child(
                div()
                    .id("scheduled-list-error")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(reason.clone()),
            ),
            ListPhase::Ready(list) => {
                let zone = TimeZone::system();
                let base = base.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("Local time zone: {}", zone_name(&zone))),
                );
                if list.messages.is_empty() {
                    return base.child(
                        div()
                            .id("scheduled-list-empty")
                            .test_support()
                            .text_sm()
                            .child(if list.truncated {
                                "No scheduled messages were returned. The list is incomplete."
                            } else {
                                "No scheduled messages."
                            }),
                    );
                }
                let editable = !list.truncated
                    && !app.text_delivery.retime.any_pending()
                    && !app.text_delivery.submitted_in(l.chat)
                    && !app.retime_send_busy(l.chat);
                let serial = l.serial;
                let list_generation = l.generation;
                base.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Only eligible single text messages scheduled in this session can be changed or cancelled. Other messages are read-only."))
                .children(list.messages.iter().enumerate().map(|(index, m)| {
                    let message=m.message_id;
                    let edit_owner=owner.downgrade();
                    let remove_owner=owner.downgrade();
                    let can_retime=editable && retime::old_date(m).is_some();
                    let can_remove=editable && retime::removal_date(m).is_some();
                    let status = match m.status {
                        ScheduledStatus::Scheduled => "Scheduled",
                        ScheduledStatus::Pending => "Pending",
                        ScheduledStatus::Failed => "Failed",
                        ScheduledStatus::Unknown => "Status unavailable",
                    };
                    v_flex()
                        .id(("scheduled-row", m.message_id as u64))
                        .test_support()
                        .gap_1()
                        .min_w_0()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(list_when(&m.when, &zone)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if m.status == ScheduledStatus::Failed {
                                            cx.theme().danger
                                        } else {
                                            cx.theme().muted_foreground
                                        })
                                        .child(status),
                                ),
                        )
                        .child(div().text_sm().child(m.preview.clone()))
                        .when(can_retime || can_remove, |v| {
                            v.child(h_flex().justify_end().flex_wrap().gap_2()
                                .when(can_retime,|row|row.child(
                                    Button::new(("change-scheduled-time",message as u64))
                                        .small().ghost().label("Change time…")
                                        .accessibility_label(format!("Change scheduled time for message {}",index+1))
                                        .on_click(move|_,w,cx|{
                                            let _=edit_owner.update(cx,|v,cx|v.request_retime(serial,list_generation,message,w,cx));
                                        })
                                ))
                                .when(can_remove,|row|row.child(
                                    Button::new(("cancel-scheduled-message",message as u64))
                                        .small().ghost().label("Cancel scheduled message…")
                                        .accessibility_label(format!("Cancel scheduled message {}",index+1))
                                        .on_click(move|_,w,cx|{
                                            let _=remove_owner.update(cx,|v,cx|v.request_scheduled_removal(serial,list_generation,message,w,cx));
                                        })
                                ))
                            )
                        })
                }))
                .when(list.truncated, |v| {
                    v.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Only part of the scheduled list was returned."),
                    )
                })
            }
        }
    }
}
struct ScheduledFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for ScheduledFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().gap_2().justify_end();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let serial = self.serial;
        let Some(l) = app.text_delivery.visible_list(serial) else {
            return base;
        };
        if let Some(footer) = retime::footer(&owner, serial, cx) {
            return base.child(footer);
        }
        let weak = owner.downgrade();
        let base = base.child(
            Button::new("scheduled-list-refresh")
                .ghost()
                .label("Refresh")
                .disabled(matches!(l.phase, ListPhase::Loading) || !app.delivery_scope(l.chat, cx))
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.refresh_scheduled_list(serial, cx));
                }),
        );
        let weak = owner.downgrade();
        base.child(
            Button::new("scheduled-list-close")
                .label("Done")
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_scheduled_list(serial, w, cx));
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{TimeZone, resolve_local};
    #[test]
    fn local_schedule_rejects_dst_fold_gap_and_native_boundaries() {
        let zone = TimeZone::get("America/New_York").expect("shipped timezone data");
        for time in ["2026-03-08T02:30:00", "2026-11-01T01:30:00"] {
            assert!(resolve_local(time.parse().unwrap(), &zone, 0, i64::MAX).is_err());
        }
        let dt = "2026-12-31T12:30:00".parse().unwrap();
        let s = resolve_local(dt, &zone, 0, i64::MAX).unwrap();
        assert!(s.local.contains("UTC-05"));
        assert!(s.utc.contains("17:30 UTC"));
        assert!(resolve_local(dt, &zone, s.unix + 1, i64::MAX).is_err());
        assert!(resolve_local(dt, &zone, 0, s.unix - 1).is_err());
    }
}

#[cfg(all(test, feature = "ui-tests"))]
impl Desktop {
    pub(crate) fn delivery_date_fixture(&self) -> Option<Entity<DatePickerState>> {
        Some(
            self.text_delivery
                .review
                .as_ref()?
                .picker
                .as_ref()?
                .input
                .clone(),
        )
    }
    pub(crate) fn delivery_selection_fixture(&self, cx: &App) -> Option<i64> {
        let r = self.text_delivery.review.as_ref()?;
        let Phase::Ready(g) = &r.phase else {
            return None;
        };
        Some(r.picker.as_ref()?.selection(g, cx).ok()?.unix)
    }
    pub(crate) fn open_delivery_visual_fixture(
        &mut self,
        chat: i64,
        scheduled: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_text_delivery(
            chat,
            if scheduled {
                Kind::Schedule
            } else {
                Kind::Silent
            },
            w,
            cx,
        );
    }
    pub(crate) fn open_scheduled_list_fixture(
        &mut self,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_scheduled_list(chat, w, cx);
    }
}
