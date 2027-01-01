//! Sponsored channel rows are separate from ordinary message identity and
//! history. Report only an exact, fully painted foreground text body.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{button::*, dialog::DialogId, scroll::ScrollableElement as _, *},
    prelude::FluentBuilder as _,
    *,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    time::Instant,
};
use telegram_core::{
    Command,
    sponsored::{
        self as ad, BindingPermit, ClickPermit, Command as C, Event as E, Feed, Permit, Row, Target,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scope {
    chat: i64,
    native: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    scope: Scope,
    ui: u64,
}
impl Binding {
    fn matches(self, t: Target) -> bool {
        t.chat_id == self.scope.chat
            && t.view_generation == self.scope.native
            && t.ui_generation == self.ui
    }
    fn bind(self, permit: BindingPermit) -> C {
        C::Bind {
            chat_id: self.scope.chat,
            view_generation: self.scope.native,
            ui_generation: self.ui,
            permit,
        }
    }
    fn unbind(self) -> C {
        C::Unbind {
            chat_id: self.scope.chat,
            view_generation: self.scope.native,
            ui_generation: self.ui,
        }
    }
    fn refresh(self) -> C {
        C::Refresh {
            chat_id: self.scope.chat,
            view_generation: self.scope.native,
            ui_generation: self.ui,
        }
    }
}
struct BindingLease(BindingPermit);
impl Drop for BindingLease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
struct ViewLease(Permit);
impl Drop for ViewLease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
struct ClickLease(ClickPermit);
impl Drop for ClickLease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Body {
    bounds: Bounds<Pixels>,
    mask: Bounds<Pixels>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Clip {
    viewport: Bounds<Pixels>,
    safe: Bounds<Pixels>,
    overlay: Bounds<Pixels>,
}
#[derive(Default)]
struct Painted {
    bodies: BTreeMap<Target, Body>,
    clip: Option<Clip>,
    duplicate: bool,
    complete: bool,
    actual_offset: Option<ListOffset>,
}
#[derive(Clone)]
pub(crate) struct Probe {
    serial: u64,
    session: u64,
    binding: Binding,
    revision: u64,
    count: usize,
    paint: Rc<RefCell<Painted>>,
}
impl Probe {
    fn body_canvas(&self, t: Target) -> AnyElement {
        let probe = self.clone();
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, w, _| {
                let mut p = probe.paint.borrow_mut();
                let body = Body {
                    bounds,
                    mask: w.content_mask().bounds,
                };
                if p.complete || p.bodies.insert(t, body).is_some() {
                    p.duplicate = true;
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
    pub(crate) fn viewport_canvas(self, owner: WeakEntity<Desktop>) -> AnyElement {
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, w, cx| {
                // The ancestor clip is independent of GPUI's 400px virtual-list
                // overdraw and any retained rendering tiles inside the list.
                let viewport = bounds.intersect(&w.content_mask().bounds);
                let rem = w.rem_size();
                let safe = Bounds::from_corners(
                    viewport.origin,
                    point(
                        (viewport.right() - rem * 1.5).max(viewport.left()),
                        viewport.bottom(),
                    ),
                );
                // Never count text below the centered jump-to-latest overlay,
                // including its outgoing animation. No jump control for empty history.
                let overlay = if self.count > 0 {
                    Bounds::from_corners(
                        point(
                            viewport.center().x - rem * 2.,
                            (viewport.bottom() - rem * 4.).max(viewport.top()),
                        ),
                        point(viewport.center().x + rem * 2., viewport.bottom()),
                    )
                } else {
                    Bounds::from_corners(viewport.origin, viewport.origin)
                };
                {
                    let mut p = self.paint.borrow_mut();
                    if p.complete {
                        p.duplicate = true;
                        return;
                    }
                    p.actual_offset = owner
                        .upgrade()
                        .map(|v| v.read(cx).history.read(cx).logical_scroll_top());
                    p.clip = Some(Clip {
                        viewport,
                        safe,
                        overlay,
                    });
                    p.complete = true;
                }
                w.defer(cx, move |w, cx| {
                    let _ = owner.update(cx, |v, cx| v.accept_sponsored_paint(self, w, cx));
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
fn nonempty(b: Bounds<Pixels>) -> bool {
    [b.left(), b.top(), b.right(), b.bottom()]
        .iter()
        .all(|p| p.as_f32().is_finite())
        && b.size.width > px(0.)
        && b.size.height > px(0.)
}
fn inside(b: Bounds<Pixels>, clip: Bounds<Pixels>) -> bool {
    nonempty(b)
        && nonempty(clip)
        && b.left() >= clip.left()
        && b.right() <= clip.right()
        && b.top() >= clip.top()
        && b.bottom() <= clip.bottom()
}
fn full_body(body: Body, clip: Clip) -> bool {
    inside(body.bounds, body.mask)
        && inside(body.bounds, clip.safe)
        && !nonempty(body.bounds.intersect(&clip.overlay))
}
enum LinkPhase {
    Reviewing,
    Submitted { _lease: ClickLease },
    Failed(String),
}
struct Review {
    target: Target,
    serial: u64,
    url: String,
    session: u64,
    dialog: Option<DialogId>,
    phase: LinkPhase,
}
#[derive(Default)]
pub(crate) struct SponsoredUi {
    scope: Option<Scope>,
    scope_floor: u64,
    binding: Option<Binding>,
    binding_lease: Option<BindingLease>,
    binding_denied: bool,
    binding_sequence: u64,
    serial: u64,
    feed: Option<Feed>,
    loading: bool,
    problem: Option<String>,
    expiry: Option<Task<()>>,
    layout: Vec<(usize, usize)>,
    layout_count: usize,
    revision: u64,
    probe: Option<Probe>,
    viewed: HashSet<(i64, i64)>,
    attempted: HashMap<Target, u8>,
    pending: HashMap<Target, ViewLease>,
    unbind_due: Vec<Binding>,
    review: Option<Review>,
    dismiss_dialog: Option<DialogId>,
    #[cfg(test)]
    pub(crate) opened_fixture: Option<(Target, u64, String)>,
    #[cfg(test)]
    pub(crate) last_measurement: Option<(Bounds<Pixels>, Vec<(Target, Bounds<Pixels>, bool)>)>,
}
impl SponsoredUi {
    pub(crate) fn active(&self) -> bool {
        self.scope.is_some()
            || self.binding.is_some()
            || self.review.is_some()
            || !self.pending.is_empty()
            || !self.unbind_due.is_empty()
            || self.dismiss_dialog.is_some()
    }
    fn revoke_paint(&mut self, motion: bool) {
        self.probe = None;
        for p in self.pending.values() {
            p.0.revoke();
        }
        if motion {
            self.attempted.clear();
        }
    }
    fn next_serial(&mut self) -> Option<u64> {
        self.serial = self.serial.checked_add(1)?;
        Some(self.serial)
    }
    fn discard_review(&mut self) {
        if let Some(review) = self.review.take() {
            self.dismiss_dialog = review.dialog;
            drop(review);
        }
    }
    fn clear_feed(&mut self) -> bool {
        let changed = self.feed.take().is_some() || !self.layout.is_empty();
        self.expiry = None;
        self.layout.clear();
        self.loading = false;
        self.problem = None;
        self.layout_count = 0;
        self.revision = self.revision.saturating_add(1);
        self.revoke_paint(true);
        self.discard_review();
        changed
    }
    fn placed(&self, row: &Row) -> bool {
        let Some(feed) = self.feed.as_ref() else {
            return false;
        };
        if self.layout_count == 0 {
            return feed.rows.first().is_some_and(|r| r.target == row.target);
        }
        self.layout
            .iter()
            .any(|(_, i)| feed.rows.get(*i).is_some_and(|r| r.target == row.target))
    }
    fn current_row(&self, t: Target) -> Option<&Row> {
        let now = Instant::now();
        if !self.binding.is_some_and(|b| b.matches(t)) {
            return None;
        }
        self.feed
            .as_ref()
            .filter(|f| f.expires_at > now)?
            .rows
            .iter()
            .find(|r| r.target == t && r.expires_at > now && self.placed(r))
    }
    pub(crate) fn row_at(&self, index: usize) -> Option<&Row> {
        let feed = self
            .feed
            .as_ref()
            .filter(|f| f.expires_at > Instant::now())?;
        let (_, i) = self.layout.iter().find(|(ix, _)| *ix == index)?;
        feed.rows.get(*i).filter(|r| r.expires_at > Instant::now())
    }
    pub(crate) fn empty_row(&self) -> Option<&Row> {
        if self.layout_count != 0 {
            return None;
        }
        self.feed
            .as_ref()
            .filter(|f| f.expires_at > Instant::now())?
            .rows
            .first()
            .filter(|r| r.expires_at > Instant::now())
    }
    fn unviewed(&self, row: &Row) -> bool {
        row.text().is_some()
            && !self
                .viewed
                .contains(&(row.target.chat_id, row.target.message_id))
            && self.attempted.get(&row.target).copied().unwrap_or_default() < 2
            && !self.pending.contains_key(&row.target)
    }
    pub(crate) fn viewport_probe(&self, id: &str) -> Option<Probe> {
        (id == "transcript").then(|| self.probe.clone()).flatten()
    }
    fn body_probe(&self, row: &Row) -> Option<AnyElement> {
        self.unviewed(row)
            .then(|| self.probe.as_ref().map(|p| p.body_canvas(row.target)))
            .flatten()
    }
    fn layout_update(&mut self, count: usize) -> bool {
        let next = self
            .feed
            .as_ref()
            .map(|f| ad::placements(count, f))
            .unwrap_or_default();
        if self.layout_count == count && self.layout == next {
            return false;
        }
        self.layout_count = count;
        self.layout = next;
        self.revision = self.revision.saturating_add(1);
        self.revoke_paint(true);
        true
    }
}
impl Desktop {
    fn sponsored_send(&self, c: C) -> bool {
        self.commands
            .as_ref()
            .is_some_and(|tx| tx.try_send(Command::Sponsored(c)).is_ok())
    }
    pub(crate) fn interrupt_sponsored_paint(&mut self) {
        if self.sponsored.active() {
            self.sponsored.revoke_paint(true);
        }
    }
    pub(crate) fn forget_sponsored_scope(&mut self, cx: &mut Context<Self>) {
        self.sponsored.scope = None;
        self.unbind_sponsored(cx);
    }
    pub(crate) fn suspend_sponsored(&mut self, cx: &mut Context<Self>) {
        if self.sponsored.binding.is_some() || self.sponsored.review.is_some() {
            self.unbind_sponsored(cx);
        }
    }
    pub(crate) fn revoke_sponsored_binding_now(&mut self) {
        self.sponsored.binding_lease = None;
        self.interrupt_sponsored_paint();
        self.sponsored.discard_review();
    }
    fn unbind_sponsored(&mut self, cx: &mut Context<Self>) {
        self.sponsored.binding_lease = None;
        self.sponsored.binding_denied = false;
        self.sponsored.revoke_paint(true);
        if let Some(b) = self.sponsored.binding.take() {
            if !self.sponsored_send(b.unbind()) {
                self.sponsored.unbind_due.push(b);
            }
        }
        if self.sponsored.clear_feed() {
            self.history.update(cx, |s, cx| s.remeasure(cx));
        }
    }
    fn close_sponsored_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.sponsored.dismiss_dialog.take() {
            w.close_dialog_by_id(dialog, cx);
        }
    }
    pub(crate) fn reset_sponsored_ui(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.forget_sponsored_scope(cx);
        self.close_sponsored_dialog(w, cx);
        // Even a transient authorization transition in an existing worker
        // must not reuse an already issued viewport or click serial.
        let binding_sequence = self.sponsored.binding_sequence;
        let serial = self.sponsored.serial;
        self.sponsored = SponsoredUi {
            binding_sequence,
            serial,
            ..Default::default()
        };
    }
    fn sponsored_surface(&self, w: &mut Window, cx: &mut App, own_review: bool) -> bool {
        self.workspace_ready()
            && w.is_window_active()
            && w.visibility().is_visible()
            && self
                .sponsored
                .scope
                .is_some_and(|s| self.conversation.chat_id == Some(s.chat))
            && (self.sponsored.binding.is_some()
                || (!self.conversation.loading && self.conversation.history_error.is_none()))
            && (!Self::narrow(w) || !self.show_inbox)
            && self.discovery.search.is_none()
            && self.discovery.global_open.is_none()
            && self.discovery.location.is_none()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.contacts.export_scope_blocked()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && self
                .sponsored
                .scope
                .is_some_and(|s| !self.attachments.reviewing(s.chat))
            && !self.attachments.picker_in_progress()
            && !self.exports.busy()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !w.has_active_sheet(cx)
            && (!w.has_active_dialog(cx) || own_review)
    }
    fn sponsored_paint_eligible(&self, w: &mut Window, cx: &mut App) -> bool {
        self.sponsored_surface(w, cx, false)
            && self.sponsored.review.is_none()
            && (self.reading_focus.contains_focused(w, cx)
                || (self.composer.read(cx).focus_handle(cx).is_focused(w)
                    && !self.composer.read(cx).is_composing()))
    }
    /// Binding never fetches in a hidden channel. All view probes are created
    /// for the current paint, not speculative list layout or a time delay.
    pub(crate) fn reconcile_sponsored(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sponsored.active() {
            return;
        }
        self.close_sponsored_dialog(w, cx);
        if self.sponsored.binding.is_some() && self.sponsored.binding_lease.is_none() {
            self.unbind_sponsored(cx);
        }
        if !self.sponsored.unbind_due.is_empty() {
            let pending = std::mem::take(&mut self.sponsored.unbind_due);
            for b in pending {
                if !self.sponsored_send(b.unbind()) {
                    self.sponsored.unbind_due.push(b);
                }
            }
            if !self.sponsored.unbind_due.is_empty() {
                return;
            }
        }
        let own_review = self
            .sponsored
            .review
            .as_ref()
            .is_some_and(|r| r.dialog.is_some());
        if !self.sponsored_surface(w, cx, own_review) {
            self.unbind_sponsored(cx);
            self.close_sponsored_dialog(w, cx);
            return;
        }
        if self.sponsored.binding.is_some()
            && self
                .sponsored
                .binding_lease
                .as_ref()
                .is_some_and(|p| !p.0.is_live())
        {
            self.unbind_sponsored(cx);
            self.sponsored.binding_denied = true;
            self.sponsored.problem =
                Some("Sponsored messages are unavailable in this channel.".into());
            self.close_sponsored_dialog(w, cx);
        }
        if self.sponsored.binding.is_none() {
            if !self.sponsored.binding_denied {
                self.bind_sponsored();
            }
            return;
        }
        if self
            .sponsored
            .feed
            .as_ref()
            .is_some_and(|f| Instant::now() >= f.expires_at)
        {
            self.sponsored_expired(cx);
            self.close_sponsored_dialog(w, cx);
        }
        if self
            .sponsored
            .layout_update(self.conversation.messages.len())
        {
            self.history.update(cx, |s, cx| s.remeasure(cx));
        }
        // A newer presentation revokes all still-queued old paint proofs.
        self.sponsored.revoke_paint(false);
        if !self.sponsored_paint_eligible(w, cx) {
            return;
        }
        let Some(binding) = self.sponsored.binding else {
            return;
        };
        let eligible = self.sponsored.feed.as_ref().is_some_and(|f| {
            f.rows
                .iter()
                .any(|r| self.sponsored.placed(r) && self.sponsored.unviewed(r))
        });
        if !eligible || self.sponsored.pending.len() >= 128 {
            return;
        }
        let Some(serial) = self.sponsored.next_serial() else {
            return;
        };
        self.sponsored.probe = Some(Probe {
            serial,
            session: self.session_id(),
            binding,
            revision: self.sponsored.revision,
            count: self.history.read(cx).item_count(),
            paint: Rc::default(),
        });
    }
    fn bind_sponsored(&mut self) {
        let Some(scope) = self.sponsored.scope else {
            return;
        };
        let Some(ui) = self.sponsored.binding_sequence.checked_add(1) else {
            return;
        };
        let binding = Binding { scope, ui };
        let permit = BindingPermit::new(scope.chat, scope.native, ui);
        if self.sponsored_send(binding.bind(permit.clone())) {
            self.sponsored.binding_sequence = ui;
            self.sponsored.binding = Some(binding);
            self.sponsored.binding_lease = Some(BindingLease(permit));
            self.sponsored.binding_denied = false;
            self.sponsored.loading = true;
        } else {
            permit.revoke();
            self.sponsored.binding_denied = true;
            self.sponsored.problem =
                Some("The session could not request sponsored messages.".into());
        }
    }
    fn sponsored_expired(&mut self, cx: &mut Context<Self>) {
        if self.sponsored.clear_feed() {
            self.history.update(cx, |s, cx| s.remeasure(cx));
        }
        self.sponsored.problem = Some("Sponsored messages have expired.".into());
        cx.notify();
    }
    fn accept_sponsored_paint(&mut self, probe: Probe, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .sponsored
            .probe
            .as_ref()
            .is_none_or(|p| p.serial != probe.serial)
        {
            return;
        }
        self.sponsored.probe = None;
        if self.session_id() != probe.session
            || self.sponsored.binding != Some(probe.binding)
            || self.sponsored.revision != probe.revision
            || self.history.read(cx).item_count() != probe.count
            || !self.sponsored_paint_eligible(w, cx)
        {
            return;
        }
        let paint = probe.paint.borrow();
        let Some(clip) = paint.clip.filter(|_| {
            paint.complete
                && !paint.duplicate
                && paint.actual_offset == Some(self.history.read(cx).logical_scroll_top())
        }) else {
            return;
        };
        #[cfg(test)]
        {
            self.sponsored.last_measurement = Some((
                clip.viewport,
                paint
                    .bodies
                    .iter()
                    .map(|(t, b)| (*t, b.bounds, full_body(*b, clip)))
                    .collect(),
            ));
        }
        let visible: Vec<_> = paint
            .bodies
            .iter()
            .filter_map(|(target, body)| {
                (full_body(*body, clip)
                    && self
                        .sponsored
                        .current_row(*target)
                        .is_some_and(|r| self.sponsored.unviewed(r)))
                .then_some(*target)
            })
            .collect();
        drop(paint);
        for target in visible {
            if self.sponsored.pending.len() >= 128 {
                break;
            }
            let Some(serial) = self.sponsored.next_serial() else {
                break;
            };
            let permit = Permit::new(target, serial);
            *self.sponsored.attempted.entry(target).or_default() += 1;
            if self.sponsored_send(C::View {
                target,
                permit: permit.clone(),
            }) {
                self.sponsored.pending.insert(target, ViewLease(permit));
            } else {
                permit.revoke();
            }
        }
    }
    // Native scroll/drag/input capture observes motion before any child
    // handler; it neither consumes input nor reports an impression itself.
    pub(crate) fn sponsored_input_capture(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                let stop = move |w: &mut Window, cx: &mut App| {
                    let _ = owner.update(cx, |v, cx| {
                        if v.sponsored.binding.is_some() {
                            v.interrupt_sponsored_paint();
                            cx.notify();
                            w.refresh();
                        }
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
    pub(crate) fn receive_sponsored(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            E::Scope {
                chat_id,
                view_generation,
            } => {
                if self.workspace_ready()
                    && self.conversation.chat_id == Some(chat_id)
                    && self.discovery.location.is_none()
                    && (view_generation > self.sponsored.scope_floor
                        || (view_generation == self.sponsored.scope_floor
                            && self.sponsored.scope
                                == Some(Scope {
                                    chat: chat_id,
                                    native: view_generation,
                                })
                            && self
                                .sponsored
                                .binding_lease
                                .as_ref()
                                .is_none_or(|p| !p.0.is_live())))
                {
                    self.unbind_sponsored(cx);
                    self.sponsored.scope_floor = view_generation;
                    self.sponsored.scope = Some(Scope {
                        chat: chat_id,
                        native: view_generation,
                    });
                }
            }
            E::Feed {
                chat_id,
                view_generation,
                ui_generation,
                feed,
            } => {
                let binding = Binding {
                    scope: Scope {
                        chat: chat_id,
                        native: view_generation,
                    },
                    ui: ui_generation,
                };
                if self.sponsored.binding != Some(binding) || !self.sponsored_surface(w, cx, false)
                {
                    return;
                }
                self.sponsored.clear_feed();
                if self
                    .sponsored
                    .binding_lease
                    .as_ref()
                    .is_none_or(|p| !p.0.is_live())
                {
                    self.sponsored.binding = None;
                    self.sponsored.binding_lease = None;
                    self.sponsored.binding_denied = true;
                    self.sponsored.problem = Some(
                        feed.err()
                            .unwrap_or_else(|| "The visible channel scope changed.".into()),
                    );
                    self.history.update(cx, |s, cx| s.remeasure(cx));
                    cx.notify();
                    return;
                }
                match feed {
                    Ok(feed)
                        if feed.expires_at > Instant::now()
                            && feed.rows.iter().all(|r| binding.matches(r.target)) =>
                    {
                        let expiry = feed.expires_at;
                        let session = self.session_id();
                        let timer = cx
                            .background_executor()
                            .timer(expiry.saturating_duration_since(Instant::now()));
                        self.sponsored.feed = Some(feed);
                        self.sponsored
                            .layout_update(self.conversation.messages.len());
                        self.sponsored.expiry = Some(cx.spawn(async move |view, cx| {
                            timer.await;
                            let _ = view.update(cx, |v, cx| {
                                if v.session_id() == session
                                    && v.sponsored.binding == Some(binding)
                                    && v.sponsored
                                        .feed
                                        .as_ref()
                                        .is_some_and(|f| f.expires_at == expiry)
                                    && Instant::now() >= expiry
                                {
                                    v.sponsored_expired(cx);
                                }
                            });
                        }));
                    }
                    Ok(_) => {
                        self.sponsored.problem = Some("Sponsored messages are unavailable.".into())
                    }
                    Err(reason) => self.sponsored.problem = Some(reason),
                }
                self.history.update(cx, |s, cx| s.remeasure(cx));
            }
            E::ViewDisposition {
                target,
                serial,
                dispatched,
            } => {
                if self
                    .sponsored
                    .pending
                    .get(&target)
                    .is_some_and(|p| p.0.serial() == serial)
                {
                    self.sponsored.pending.remove(&target);
                    if dispatched {
                        self.sponsored
                            .viewed
                            .insert((target.chat_id, target.message_id));
                    } else if self.sponsored.pending.is_empty()
                        && self
                            .sponsored
                            .current_row(target)
                            .is_some_and(|r| self.sponsored.unviewed(r))
                        && self.sponsored_paint_eligible(w, cx)
                    {
                        // A bounded second chance needs another real complete
                        // frame. It never reuses a rejected permit or queues
                        // an impression using elapsed time alone.
                        cx.notify();
                    }
                }
                // Success is bookkeeping, not a UI change. Do not invalidate
                // another still-live proof from the same actual paint.
                return;
            }
            E::LinkDisposition {
                target,
                serial,
                result,
            } => self.sponsored_link_disposition(target, serial, result, w, cx),
        }
        cx.notify();
    }
    fn refresh_sponsored(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sponsored_surface(w, cx, false)
            || self.sponsored.loading
            || self.sponsored.problem.is_none()
        {
            return;
        }
        if self.sponsored.binding_denied {
            self.bind_sponsored();
            cx.notify();
            return;
        }
        let Some(binding) = self.sponsored.binding else {
            return;
        };
        if self.sponsored_send(binding.refresh()) {
            self.sponsored.loading = true;
        } else {
            self.sponsored.problem =
                Some("The session could not refresh sponsored messages.".into());
        }
        cx.notify();
    }
    pub(crate) fn sponsored_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reason = self.sponsored.problem.as_ref()?;
        Some(
            h_flex()
                .px_4()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(reason.clone()),
                )
                .child(
                    Button::new("refresh-sponsored")
                        .small()
                        .ghost()
                        .label("Refresh")
                        .disabled(self.sponsored.loading)
                        .loading(self.sponsored.loading)
                        .on_click(cx.listener(|v, _, w, cx| v.refresh_sponsored(w, cx))),
                )
                .into_any_element(),
        )
    }
}

pub(crate) fn card(row: &Row, owner: &WeakEntity<Desktop>, cx: &App) -> AnyElement {
    let target = row.target;
    let label = if row.recommended {
        "Recommended"
    } else {
        "Sponsored"
    };
    let card = v_flex()
        .w_full()
        .min_w_0()
        .max_w(rems(36.))
        .gap_3()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .id(("sponsored-card", target.message_id as u64))
        .test_support()
        .role(Role::Region)
        .aria_label(if row.recommended {
            "Recommended advertisement"
        } else {
            "Sponsored advertisement"
        });
    let badge = || {
        div()
            .text_xs()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(label)
    };
    let Some(text) = row.text() else {
        return h_flex()
            .w_full()
            .justify_center()
            .py_2()
            .child(
                card.child(badge()).child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("This advertisement uses unsupported content."),
                ),
            )
            .into_any_element();
    };
    let probe = owner
        .upgrade()
        .and_then(|v| v.read(cx).sponsored.body_probe(row));
    // Whole natural-height title, message body, sponsor information and
    // additional text. No clamp, ellipsis, link handling or nested scrolling.
    let body = v_flex()
        .id(("sponsored-body", target.message_id as u64))
        .test_support()
        .relative()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(badge())
        .child(
            div().w_full().min_w_0().font_semibold().text_sm().child(
                gpui_kit::base::SelectableText::new(
                    ("sponsored-title", target.message_id as u64),
                    text.title.clone(),
                )
                .in_paint_order(),
            ),
        )
        .child(
            div().w_full().min_w_0().text_sm().child(
                gpui_kit::base::SelectableText::new(
                    ("sponsored-text", target.message_id as u64),
                    text.text.clone(),
                )
                .in_paint_order(),
            ),
        )
        .when(!text.sponsor_info.is_empty(), |v| {
            v.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        gpui_kit::base::SelectableText::new(
                            ("sponsored-info", target.message_id as u64),
                            text.sponsor_info.clone(),
                        )
                        .in_paint_order(),
                    ),
            )
        })
        .when(!text.additional_info.is_empty(), |v| {
            v.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        gpui_kit::base::SelectableText::new(
                            ("sponsored-additional", target.message_id as u64),
                            text.additional_info.clone(),
                        )
                        .in_paint_order(),
                    ),
            )
        })
        .when_some(probe, |v, p| v.child(p));
    let weak = owner.clone();
    let button = Button::new(("sponsored-action", target.message_id as u64))
        .w_full()
        .label(text.button_text.clone())
        .accessibility_label(format!("{}: {}", label, text.button_text))
        .tooltip(text.button_text.clone())
        .disabled(text.url.is_none())
        .on_click(move |_, w, cx| {
            let _ = weak.update(cx, |v, cx| v.review_sponsored_link(target, w, cx));
        });
    h_flex()
        .w_full()
        .justify_center()
        .py_2()
        .child(
            card.child(body)
                .child(button)
                .when(text.url.is_none(), |v| {
                    v.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("This sponsor link is unavailable."),
                    )
                }),
        )
        .into_any_element()
}

impl Desktop {
    fn review_sponsored_link(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sponsored_surface(w, cx, false) || self.sponsored.review.is_some() {
            return;
        }
        let Some(url) = self
            .sponsored
            .current_row(target)
            .and_then(Row::text)
            .and_then(|a| a.url.clone())
        else {
            return;
        };
        let Some(serial) = self.sponsored.next_serial() else {
            return;
        };
        self.interrupt_sponsored_paint();
        self.sponsored.review = Some(Review {
            target,
            serial,
            url,
            session: self.session_id(),
            dialog: None,
            phase: LinkPhase::Reviewing,
        });
        let owner = cx.entity();
        let body = cx.new(|cx| {
            let sub = cx.observe(&owner, |_, _, cx| cx.notify());
            LinkPanel {
                owner: owner.downgrade(),
                serial,
                _subscription: sub,
            }
        });
        let footer = cx.new(|cx| {
            let sub = cx.observe(&owner, |_, _, cx| cx.notify());
            LinkFooter {
                owner: owner.downgrade(),
                serial,
                _subscription: sub,
            }
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Open sponsored link?")
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.dismiss_sponsored_link(serial, cx));
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        if let Some(r) = self.sponsored.review.as_mut() {
            r.dialog = Some(id);
        }
        cx.notify();
    }
    fn dismiss_sponsored_link(&mut self, serial: u64, cx: &mut Context<Self>) {
        if self
            .sponsored
            .review
            .as_ref()
            .is_some_and(|r| r.serial == serial)
        {
            self.sponsored.review.take();
            self.interrupt_sponsored_paint();
            cx.notify();
        }
    }
    fn close_sponsored_link(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .sponsored
            .review
            .as_ref()
            .is_some_and(|r| r.serial == serial)
        {
            self.sponsored.discard_review();
            self.close_sponsored_dialog(w, cx);
            cx.notify();
        }
    }
    fn confirm_sponsored_link(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sponsored_surface(w, cx, true) || !w.has_active_dialog(cx) {
            return;
        }
        let Some(r) = self.sponsored.review.as_ref().filter(|r| {
            r.serial == serial
                && r.dialog.is_some()
                && r.session == self.session_id()
                && matches!(r.phase, LinkPhase::Reviewing)
        }) else {
            return;
        };
        let (target, url) = (r.target, r.url.clone());
        if self
            .sponsored
            .current_row(target)
            .and_then(Row::text)
            .and_then(|a| a.url.as_deref())
            != Some(url.as_str())
        {
            return;
        }
        let permit = ClickPermit::new(target, serial);
        if self.sponsored_send(C::Click {
            target,
            serial,
            url,
            permit: permit.clone(),
        }) {
            self.sponsored.review.as_mut().unwrap().phase = LinkPhase::Submitted {
                _lease: ClickLease(permit),
            };
        } else {
            permit.revoke();
            self.sponsored.review.as_mut().unwrap().phase =
                LinkPhase::Failed("The session could not accept the reviewed link.".into());
        }
        cx.notify();
    }
    fn sponsored_link_disposition(
        &mut self,
        target: Target,
        serial: u64,
        result: Result<String, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.sponsored.review.as_ref().filter(|r| {
            r.target == target
                && r.serial == serial
                && r.session == self.session_id()
                && matches!(r.phase, LinkPhase::Submitted { .. })
        }) else {
            return;
        };
        let url = r.url.clone();
        match result {
            Ok(released)
                if released == url
                    && self.sponsored_surface(w, cx, true)
                    && w.has_active_dialog(cx)
                    && self
                        .sponsored
                        .current_row(target)
                        .and_then(Row::text)
                        .and_then(|a| a.url.as_deref())
                        == Some(url.as_str()) =>
            {
                self.sponsored.discard_review();
                self.close_sponsored_dialog(w, cx);
                #[cfg(not(test))]
                cx.open_url(&url);
                #[cfg(test)]
                {
                    self.sponsored.opened_fixture = Some((target, serial, url));
                }
            }
            Ok(_) => {
                self.sponsored.review.as_mut().unwrap().phase =
                    LinkPhase::Failed("The reviewed link is no longer current.".into())
            }
            Err(reason) => {
                self.sponsored.review.as_mut().unwrap().phase = LinkPhase::Failed(reason)
            }
        }
        cx.notify();
    }
}
struct LinkPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for LinkPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let app = owner.read(cx);
        let Some(r) = app
            .sponsored
            .review
            .as_ref()
            .filter(|r| r.serial == self.serial)
        else {
            return div().into_any_element();
        };
        v_flex()
            .gap_3()
            .child(div().text_sm().child("This opens the sponsor’s exact link in your browser and reports your action to Telegram."))
            // Observe the outer wrapper, not an implementation-specific
            // inner Scrollable ID that Kit may replace.
            .child(
                div().id("sponsored-review-url").test_support().w_full().min_w_0()
                    .child(
                        div().w_full().min_w_0().max_h(rems(12.)).overflow_y_scrollbar().text_sm()
                            .child(gpui_kit::base::SelectableText::new("sponsored-review-address", r.url.clone()).in_paint_order())
                    )
            )
            .when(matches!(r.phase, LinkPhase::Submitted { .. }), |v| {
                v.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Preparing the reviewed website…"))
            })
            .when_some(match &r.phase { LinkPhase::Failed(reason) => Some(reason.clone()), _ => None }, |v, reason| {
                v.child(div().id("sponsored-link-error").test_support().text_sm().text_color(cx.theme().danger).child(reason))
            })
            .into_any_element()
    }
}
struct LinkFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for LinkFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let app = owner.read(cx);
        let Some(r) = app
            .sponsored
            .review
            .as_ref()
            .filter(|r| r.serial == self.serial)
        else {
            return div().into_any_element();
        };
        let serial = self.serial;
        let cancel = self.owner.clone();
        let confirm = self.owner.clone();
        let ready = matches!(r.phase, LinkPhase::Reviewing);
        h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("cancel-sponsored-link")
                    .ghost()
                    .label(if ready { "Cancel" } else { "Close" })
                    .on_click(move |_, w, cx| {
                        let _ = cancel.update(cx, |v, cx| v.close_sponsored_link(serial, w, cx));
                    }),
            )
            .child(
                Button::new("confirm-sponsored-link")
                    .primary()
                    .label("Open website")
                    .disabled(!ready)
                    .loading(matches!(r.phase, LinkPhase::Submitted { .. }))
                    .on_click(move |_, w, cx| {
                        let _ = confirm.update(cx, |v, cx| v.confirm_sponsored_link(serial, w, cx));
                    }),
            )
            .into_any_element()
    }
}
