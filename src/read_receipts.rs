//! Normal foreground read receipts. Measure the actual painted text body against
//! an independent transcript viewport; never treat the virtual list's overdraw
//! or estimated visible indices as visibility.
use crate::desktop::Desktop;
use gpui_kit::{component::*, prelude::FluentBuilder as _, *};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};
use telegram_core::{
    Command, Message,
    read_receipts::{Command as C, Event as E, Permit, Scope, Stamp},
};

const DWELL: Duration = Duration::from_millis(850);
const MAX_FRAME_GAP: Duration = Duration::from_millis(100);
const MAX_WATCH: Duration = Duration::from_secs(3);
const MAX_FRAMES: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Body {
    id: i64,
    stamp: Stamp,
    bounds: Bounds<Pixels>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Clip {
    viewport: Bounds<Pixels>,
    safe: Bounds<Pixels>,
    overlay: Bounds<Pixels>,
}
#[derive(Default)]
struct Painted {
    bodies: BTreeMap<i64, Body>,
    clip: Option<Clip>,
    duplicate: bool,
    complete: bool,
}
#[derive(Clone)]
pub(crate) struct Probe {
    serial: u64,
    session: u64,
    scope: Scope,
    offset: ListOffset,
    count: usize,
    paint: Rc<RefCell<Painted>>,
}
#[derive(Clone)]
pub(crate) struct BodyProbe {
    probe: Probe,
    id: i64,
    stamp: Stamp,
}
impl BodyProbe {
    pub(crate) fn canvas(self) -> AnyElement {
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, _, _| {
                let mut paint = self.probe.paint.borrow_mut();
                if paint.complete
                    || paint
                        .bodies
                        .insert(
                            self.id,
                            Body {
                                id: self.id,
                                stamp: self.stamp,
                                bounds,
                            },
                        )
                        .is_some()
                {
                    paint.duplicate = true;
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
}

// A lease lives only in the originating UI context. Dropping it revokes even
// if the bounded backend mailbox cannot accept another command.
struct Lease(Permit);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
#[derive(Clone, Copy)]
struct Dwell {
    body: Body,
    clip: Clip,
    start: Instant,
    last: Instant,
}
#[derive(Default)]
pub(crate) struct ReadReceipts {
    error: bool,
    scope: Option<Scope>,
    serial: u64,
    scheduled: bool,
    idle: bool,
    probe: Option<Probe>,
    stable: Option<Dwell>,
    watch_start: Option<Instant>,
    frames: usize,
    lease: Option<Lease>,
    #[cfg(test)]
    pub(crate) last_measurement: Option<(Bounds<Pixels>, Vec<(i64, Bounds<Pixels>, f32)>)>,
}
impl ReadReceipts {
    pub(crate) fn active(&self) -> bool {
        self.scope.is_some() || self.lease.is_some()
    }
    fn cancel(&mut self, idle: bool) {
        self.lease = None;
        self.probe = None;
        self.stable = None;
        self.watch_start = None;
        self.frames = 0;
        self.idle = idle;
        self.scheduled = false;
        self.serial = self.serial.saturating_add(1);
    }
    pub(crate) fn body_probe(&self, m: &Message) -> Option<BodyProbe> {
        let probe = self.probe.as_ref()?;
        (m.chat_id == probe.scope.chat_id && m.id > probe.scope.after_message_id)
            .then(|| {
                Some(BodyProbe {
                    id: m.id,
                    stamp: Stamp::viewed_text_row(m, probe.scope.clears_marker)?,
                    probe: probe.clone(),
                })
            })
            .flatten()
    }
    pub(crate) fn viewport_probe(&self, id: &str) -> Option<Probe> {
        (id == "transcript").then(|| self.probe.clone()).flatten()
    }
}
fn area(b: Bounds<Pixels>) -> f32 {
    b.size.width.as_f32().max(0.) * b.size.height.as_f32().max(0.)
}
fn visible_fraction(body: Bounds<Pixels>, clip: Clip) -> f32 {
    let total = area(body);
    if !total.is_finite() || total <= 0. {
        return 0.;
    }
    let visible = body.intersect(&clip.safe);
    ((area(visible) - area(visible.intersect(&clip.overlay))).max(0.) / total).clamp(0., 1.)
}
impl Probe {
    pub(crate) fn viewport_canvas(self, owner: WeakEntity<Desktop>) -> AnyElement {
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, w, cx| {
                // This probe is outside the Kit List: GPUI Fast can enlarge the
                // list's paint mask for retained tiles, but not this ancestor clip.
                let viewport = bounds.intersect(&w.content_mask().bounds);
                let rem = w.rem_size();
                // Conservative exclusion of the pinned Kit overlay scrollbar and
                // animated centered jump-to-latest button (even when fading out).
                let safe = Bounds::from_corners(
                    viewport.origin,
                    point(
                        (viewport.right() - rem * 1.5).max(viewport.left()),
                        viewport.bottom(),
                    ),
                );
                let overlay = Bounds::from_corners(
                    point(viewport.center().x - rem * 2., viewport.bottom() - rem * 4.),
                    point(viewport.center().x + rem * 2., viewport.bottom()),
                );
                {
                    let mut paint = self.paint.borrow_mut();
                    if paint.complete {
                        paint.duplicate = true;
                        return;
                    }
                    paint.clip = Some(Clip {
                        viewport,
                        safe,
                        overlay,
                    });
                    paint.complete = true;
                }
                w.defer(cx, move |w, cx| {
                    let _ = owner.update(cx, |view, cx| view.accept_receipt_paint(self, w, cx));
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
}
impl Desktop {
    pub(crate) fn interrupt_read_receipts(&mut self) {
        if self.read_receipts.active() {
            self.read_receipts.cancel(false);
        }
    }
    pub(crate) fn reset_read_receipts_ui(&mut self) {
        self.read_receipts.cancel(true);
        self.read_receipts = ReadReceipts::default();
    }
    fn receipt_eligible(&self, w: &mut Window, cx: &mut App) -> Option<Scope> {
        let r = &self.read_receipts;
        let scope = r.scope?;
        let (composer_focused, composing) = {
            let composer = self.composer.read(cx);
            (
                composer.focus_handle(cx).is_focused(w),
                composer.is_composing(),
            )
        };
        let ordinary_focus =
            composer_focused || (self.reading_focus.is_focused(w) && w.focused_input(cx).is_none());
        (self.workspace_ready()
            && w.is_window_active()
            && w.visibility().is_visible()
            && ordinary_focus
            && !composing
            && self.conversation.chat_id == Some(scope.chat_id)
            && !self.conversation.loading
            && self.conversation.history_error.is_none()
            && self
                .inbox
                .read(cx)
                .delegate()
                .forum_available(scope.chat_id)
                == Some(false)
            && self.connection.as_deref() == Some("Connected")
            && !self.settings.visible()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.active()
            && !self.scoped_history_active()
            && (!Self::narrow(w) || !self.show_inbox)
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.poll_creation.modal_active()
            && !self.poll_creation.submitted_in(scope.chat_id)
            && !self.poll_stop.blocks_typing(scope.chat_id)
            && !self.polls.blocks_typing(scope.chat_id)
            && !self.text_delivery.blocks_typing(scope.chat_id)
            && !self.voice_recorder.active_work()
            && !self.attachments.active_transfers()
            && !self.exports.busy()
            && !self.audio_player.export_scope_blocked()
            && !self.video_viewer.active()
            && self.photo_viewer.available()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.attachments.blocks_typing(scope.chat_id)
            && self.discovery.search.is_none()
            && self.discovery.global_open.is_none()
            && self.discovery.location.is_none_or(|location| {
                location.global
                    && location.reached
                    && location.chat == scope.chat_id
                    && self
                        .conversation
                        .messages
                        .iter()
                        .any(|m| m.id == location.message && m.chat_id == location.chat)
            }))
        .then_some(scope)
    }
    pub(crate) fn reconcile_receipt_render(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.read_receipts.active() {
            return;
        }
        if self.receipt_eligible(w, cx).is_none() {
            self.read_receipts.cancel(false);
            return;
        }
        // Any later layout/paint invalidates an outstanding permission even
        // before a model or input event has been observed. Only the exact
        // completed qualifying frame authorizes physical dispatch.
        if self.read_receipts.lease.is_some() {
            self.read_receipts.cancel(true);
        }
        self.schedule_receipt_probe(w, cx);
    }
    fn schedule_receipt_probe(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.read_receipts.idle
            || self.read_receipts.scheduled
            || self.read_receipts.probe.is_some()
        {
            return;
        }
        let serial = self.read_receipts.serial;
        self.read_receipts.scheduled = true;
        let owner = cx.weak_entity();
        // Force a full frame from outside painting; never reuse retained
        // geometry from a different presentation.
        w.on_next_frame(move |w, cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.read_receipts.serial == serial && view.read_receipts.scheduled {
                    view.read_receipts.scheduled = false;
                    view.begin_receipt_probe(w, cx);
                }
            });
        });
    }
    fn begin_receipt_probe(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.receipt_eligible(w, cx) else {
            self.read_receipts.cancel(false);
            return;
        };
        let now = cx.background_executor().now();
        let session = self.session_id();
        let offset = self.history.read(cx).logical_scroll_top();
        let count = self.history.read(cx).item_count();
        let r = &mut self.read_receipts;
        let started = *r.watch_start.get_or_insert(now);
        r.frames += 1;
        if r.frames > MAX_FRAMES || now.saturating_duration_since(started) > MAX_WATCH {
            r.cancel(true);
            return;
        }
        r.serial = r.serial.saturating_add(1);
        r.probe = Some(Probe {
            serial: r.serial,
            session,
            scope,
            offset,
            count,
            paint: Rc::default(),
        });
        cx.notify();
        w.refresh();
    }
    fn accept_receipt_paint(&mut self, probe: Probe, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .read_receipts
            .probe
            .as_ref()
            .is_none_or(|p| p.serial != probe.serial)
        {
            return;
        }
        self.read_receipts.probe = None;
        let valid = self.session_id() == probe.session
            && self.receipt_eligible(w, cx) == Some(probe.scope)
            && self.history.read(cx).logical_scroll_top() == probe.offset
            && self.history.read(cx).item_count() == probe.count;
        if !valid {
            self.read_receipts.cancel(false);
            return;
        }
        let paint = probe.paint.borrow();
        let Some(clip) = paint.clip.filter(|_| paint.complete && !paint.duplicate) else {
            self.read_receipts.cancel(true);
            return;
        };
        #[cfg(test)]
        {
            self.read_receipts.last_measurement = Some((
                clip.viewport,
                paint
                    .bodies
                    .values()
                    .map(|b| (b.id, b.bounds, visible_fraction(b.bounds, clip)))
                    .collect(),
            ));
        }
        let selected = paint
            .bodies
            .values()
            .rev()
            .find(|body| {
                visible_fraction(body.bounds, clip) >= 0.5
                    && self.conversation.messages.iter().any(|m| {
                        m.id == body.id
                            && m.chat_id == probe.scope.chat_id
                            && Stamp::viewed_text_row(m, probe.scope.clears_marker)
                                == Some(body.stamp)
                    })
            })
            .copied();
        drop(paint);
        let Some(body) = selected else {
            self.read_receipts.cancel(true);
            return;
        };
        let now = cx.background_executor().now();
        let r = &mut self.read_receipts;
        let stable = r.stable.as_mut().filter(|d| {
            d.body == body
                && d.clip == clip
                && now.saturating_duration_since(d.last) <= MAX_FRAME_GAP
        });
        let reached = if let Some(d) = stable {
            d.last = now;
            now.saturating_duration_since(d.start) >= DWELL
        } else {
            r.stable = Some(Dwell {
                body,
                clip,
                start: now,
                last: now,
            });
            false
        };
        if reached {
            let permit = Permit::new();
            if let Some(tx) = self.commands.as_ref() {
                let result = tx.try_send(Command::ReadReceipts(C::View {
                    scope: probe.scope,
                    message_id: body.id,
                    stamp: body.stamp,
                    permit: permit.clone(),
                }));
                r.cancel(true);
                if result.is_ok() {
                    r.lease = Some(Lease(permit));
                } else {
                    permit.revoke();
                }
            } else {
                permit.revoke();
                r.cancel(true);
            }
            return;
        }
        // Every measured frame asks for a new fresh frame, only for this
        // bounded short dwell. A hidden/blocked or stalled frame cannot earn
        // elapsed dwell through a timer alone.
        self.schedule_receipt_probe(w, cx);
    }
    /// Early window capture sees scroll before child handlers, including
    /// scrollbar drags/momentum. It never consumes the events.
    pub(crate) fn receipt_input_capture(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                let stop = move |w: &mut Window, cx: &mut App| {
                    let _ = owner.update(cx, |view, cx| {
                        view.interrupt_read_receipts();
                        w.refresh();
                        cx.notify();
                    });
                };
                let listener = stop.clone();
                w.on_mouse_event(move |_: &ScrollEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx);
                    }
                });
                let listener = stop.clone();
                w.on_mouse_event(move |_: &MouseDownEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx);
                    }
                });
                let listener = stop.clone();
                w.on_mouse_event(move |_: &MouseUpEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx);
                    }
                });
                let listener = stop.clone();
                w.on_mouse_event(move |_: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx);
                    }
                });
                w.on_mouse_event(move |_: &PinchEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        stop(w, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
    pub(crate) fn receive_read_receipts(&mut self, event: E, cx: &mut Context<Self>) {
        let r = &mut self.read_receipts;
        match event {
            E::Reset => self.reset_read_receipts_ui(),
            E::Context { scope } => {
                if r.scope != scope {
                    r.cancel(false);
                    r.scope = scope;
                }
            }
            E::AttemptFailed => r.error = true,
        }
        cx.notify();
    }
    pub(crate) fn receipt_settings_row(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex().gap_1()
            .child(div().id("read-receipts-info").test_support().font_semibold().child("Read receipts"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Telegram marks messages read as you view the conversation, including earlier unseen messages, and updates mentions, reactions and view state. A manual unread marker lasts for the current view; reopening and reading clears it. Prefetched offscreen messages do not report a view. This client currently covers ordinary text."))
            .when(self.read_receipts.error, |v| v.child(div().text_sm().text_color(cx.theme().danger).child("A read notification could not be confirmed. You can still mark a chat read explicitly.")))
            .into_any_element()
    }
}
