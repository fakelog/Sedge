//! Compact, explicitly labeled public-peer sponsorship. The ordinary result
//! list remains usable without ads; native ad IDs never become chat/message IDs.
use crate::{
    desktop::Desktop,
    discovery::{Results, SearchRow, SearchScope},
};
use gpui_kit::{
    component::{button::*, dialog::DialogId, list::ListState, scroll::ScrollableElement as _, *},
    prelude::FluentBuilder as _,
    *,
};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use telegram_core::{
    Command,
    sponsored_peers::{Command as C, Event as E, OpenKey, Peer, Permit, QueryLease, Target},
};

struct Lease(QueryLease);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
struct ActionLease(Permit);
impl Drop for ActionLease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
struct SearchBinding {
    generation: u64,
    query: String,
    lease: Lease,
    problem: Option<String>,
    resolved: bool,
}
enum Phase {
    Review,
    Submitted { _lease: ActionLease },
    Failed(String),
}
struct Review {
    key: OpenKey,
    peer: Peer,
    phase: Phase,
    dialog: Option<DialogId>,
    session: u64,
    timeout: Option<Task<()>>,
}
#[derive(Default)]
pub(crate) struct Ui {
    binding: Option<SearchBinding>,
    attempted: HashSet<Target>,
    paint_leases: HashMap<Target, ActionLease>,
    review: Option<Review>,
    serial: u64,
    expiry: Option<Task<()>>,
    close_dialog: Option<DialogId>,
}
impl Ui {
    pub(crate) fn active(&self) -> bool {
        self.binding.is_some() || self.review.is_some() || self.close_dialog.is_some()
    }
    pub(crate) fn begin(&mut self, generation: u64, query: String, lease: QueryLease) {
        self.binding = Some(SearchBinding {
            generation,
            query,
            lease: Lease(lease),
            problem: None,
            resolved: false,
        });
        self.attempted.clear();
    }
    fn current(&self, generation: u64, query: &str) -> bool {
        self.binding.as_ref().is_some_and(|b| {
            b.generation == generation && b.query == query && b.lease.0.current(generation)
        })
    }
    pub(crate) fn problem_for(&self, generation: u64) -> Option<String> {
        self.binding
            .as_ref()
            .filter(|b| b.generation == generation)
            .and_then(|b| b.problem.clone())
    }
}
// Kit List is uniform-height. Public-peer rows (including ordinary
// matches before the sponsored response) must share this actual body height.
pub(crate) const PEER_ROW_HEIGHT_REM: f32 = 6.0;

fn inside(body: Bounds<Pixels>, clip: Bounds<Pixels>) -> bool {
    [
        body.left(),
        body.right(),
        body.top(),
        body.bottom(),
        clip.left(),
        clip.right(),
        clip.top(),
        clip.bottom(),
    ]
    .iter()
    .all(|p| p.as_f32().is_finite())
        && body.size.width > px(0.)
        && body.size.height > px(0.)
        && clip.size.width > px(0.)
        && clip.size.height > px(0.)
        && body.left() >= clip.left()
        && body.right() <= clip.right()
        && body.top() >= clip.top()
        && body.bottom() <= clip.bottom()
}
/// Paint the full content, not a virtual-list measurement or a clipped row.
/// Reserve the scrollbar overlay and require both the actual scroll viewport
/// and GPUI's current content mask to contain the body.
pub(crate) fn card(
    peer: &Peer,
    owner: Option<&WeakEntity<Desktop>>,
    cx: &Context<ListState<Results>>,
) -> AnyElement {
    let target = peer.target;
    let canvas = owner.cloned().map(|owner| {
        let list = cx.entity().downgrade();
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, w, cx| {
                let Some(list) = list.upgrade() else {
                    return;
                };
                let handle = list.read(cx).scroll_handle().base_handle();
                let viewport = handle.bounds();
                let safe = Bounds::from_corners(
                    viewport.origin,
                    point(
                        (viewport.right() - w.rem_size() * 1.5).max(viewport.left()),
                        viewport.bottom(),
                    ),
                );
                if !inside(bounds, w.content_mask().bounds) || !inside(bounds, safe) {
                    return;
                }
                let offset = handle.offset();
                let owner = owner.clone();
                w.defer(cx, move |w, cx| {
                    let _ = owner.update(cx, |v, cx| v.accept_peer_ad_paint(target, offset, w, cx));
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    });
    v_flex()
        .w_full()
        .h(rems(PEER_ROW_HEIGHT_REM))
        .min_w_0()
        .pl_2()
        .pr_6()
        .py_1()
        .child(
            v_flex()
                .relative()
                .w_full()
                .flex_1()
                .min_w_0()
                .justify_center()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .font_semibold()
                        .truncate()
                        .child("Sponsored · Review chat"),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .min_w_0()
                        .truncate()
                        .child(peer.title.clone()),
                )
                .when(!peer.sponsor_info.is_empty(), |v| {
                    v.child(
                        div()
                            .text_xs()
                            .min_w_0()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(peer.sponsor_info.clone()),
                    )
                })
                .when(!peer.additional_info.is_empty(), |v| {
                    v.child(
                        div()
                            .text_xs()
                            .min_w_0()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(peer.additional_info.clone()),
                    )
                })
                .when_some(canvas, |v, c| v.child(c)),
        )
        .into_any_element()
}
impl Desktop {
    pub(crate) fn interrupt_peer_ad_paint(&mut self) {
        self.peer_ads.paint_leases.clear();
    }
    pub(crate) fn revoke_peer_ads(&mut self, cx: &mut Context<Self>) {
        if !self.peer_ads.active() {
            return;
        }
        self.interrupt_peer_ad_paint();
        self.peer_ads.binding.take();
        self.peer_ads.expiry.take();
        self.peer_ads.attempted.clear();
        if let Some(review) = self.peer_ads.review.take() {
            self.peer_ads.close_dialog = review.dialog;
        }
        self.search_results.update(cx, |s, cx| {
            s.delegate_mut().sponsored.clear();
            s.delegate_mut().sponsor_owner = None;
            cx.notify();
        });
    }
    pub(crate) fn reset_peer_ads(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.peer_ads.active() {
            return;
        }
        self.revoke_peer_ads(cx);
        if let Some(dialog) = self.peer_ads.close_dialog.take() {
            w.close_dialog_by_id(dialog, cx);
        }
        cx.notify();
    }
    fn peer_ad_surface(&self, w: &mut Window, cx: &mut App, reviewing: bool) -> bool {
        self.workspace_ready()
            && w.is_window_active()
            && w.visibility().is_visible()
            && self.discovery.searching(SearchScope::Chats)
            && self.peer_ads.binding.as_ref().is_some_and(|b| {
                self.peer_ads.current(b.generation, &b.query)
                    && self.discovery.peer_query_current(b.generation, &b.query)
            })
            && !self.settings.visible()
            && self.show_inbox
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.active()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.exports.busy()
            && !self.forwarding.active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.reactions.active()
            && !self.voice_recorder.modal_active()
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && !self.attachments.picker_in_progress()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !w.has_active_sheet(cx)
            && (!w.has_active_dialog(cx) || reviewing)
    }
    pub(crate) fn reconcile_peer_ads(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.peer_ads.close_dialog.take() {
            w.close_dialog_by_id(dialog, cx);
        }
        if self.peer_ads.binding.is_some()
            && !self.peer_ad_surface(
                w,
                cx,
                self.peer_ads
                    .review
                    .as_ref()
                    .is_some_and(|r| r.dialog.is_some()),
            )
        {
            self.reset_peer_ads(w, cx);
        }
    }
    fn current_peer(&self, target: Target, cx: &App) -> Option<Peer> {
        let b = self.peer_ads.binding.as_ref()?;
        if !self.peer_ads.current(target.generation, &b.query)
            || !self.discovery.peer_query_loaded(target.generation)
        {
            return None;
        }
        self.search_results
            .read(cx)
            .delegate()
            .sponsored_peer(target)
            .filter(|p| Instant::now() < p.expires_at)
            .cloned()
    }
    fn accept_peer_ad_paint(
        &mut self,
        target: Target,
        offset: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.peer_ad_surface(w, cx, false)
            || self.peer_ads.review.is_some()
            || self.current_peer(target, cx).is_none()
            || self.search_results.read(cx).scroll_handle().offset() != offset
            || self.peer_ads.attempted.contains(&target)
        {
            return;
        }
        let permit = Permit::painted(target);
        self.peer_ads.attempted.insert(target);
        if self.command(
            Command::SponsoredPeers(C::View {
                target,
                permit: permit.clone(),
            }),
            cx,
        ) {
            self.peer_ads
                .paint_leases
                .insert(target, ActionLease(permit));
        } else {
            permit.revoke();
        }
    }
    /// Capture actual scroll, mouse and gesture motion before the list handles
    /// it; a queued impression cannot survive a changed viewport.
    pub(crate) fn peer_ads_input_capture(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                let stop = move |w: &mut Window, cx: &mut App| {
                    let _ = owner.update(cx, |v, cx| {
                        v.interrupt_peer_ad_paint();
                        w.refresh();
                        cx.notify();
                    });
                };
                let listener = stop.clone();
                w.on_mouse_event(move |_: &ScrollEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx)
                    }
                });
                let listener = stop.clone();
                w.on_mouse_event(move |_: &MouseDownEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx)
                    }
                });
                let listener = stop.clone();
                w.on_mouse_event(move |_: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        listener(w, cx)
                    }
                });
                w.on_mouse_event(move |_: &PinchEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        stop(w, cx)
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
    pub(crate) fn receive_peer_ads(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            E::Results {
                generation,
                query,
                result,
            } if self.peer_ads.current(generation, &query)
                && self.discovery.peer_query_current(generation, &query)
                && self.peer_ad_surface(w, cx, false) =>
            {
                if self.peer_ads.binding.as_ref().unwrap().resolved {
                    return;
                }
                self.peer_ads.binding.as_mut().unwrap().resolved = true;
                self.interrupt_peer_ad_paint();
                match result {
                    Ok(peers)
                        if peers.iter().all(|p| {
                            p.target.generation == generation && p.expires_at > Instant::now()
                        }) =>
                    {
                        let deadline = peers.iter().map(|p| p.expires_at).min();
                        let owner = cx.weak_entity();
                        self.search_results.update(cx, |s, cx| {
                            s.delegate_mut().sponsored =
                                peers.into_iter().map(SearchRow::Sponsored).collect();
                            s.delegate_mut().sponsor_owner = Some(owner);
                            cx.notify();
                        });
                        if let Some(deadline) = deadline {
                            let session = self.session_id();
                            let timer = cx
                                .background_executor()
                                .timer(deadline.saturating_duration_since(Instant::now()));
                            self.peer_ads.expiry = Some(cx.spawn(async move |v, cx| {
                                timer.await;
                                let _ = v.update(cx, |v, cx| {
                                    if v.session_id() == session
                                        && v.peer_ads
                                            .binding
                                            .as_ref()
                                            .is_some_and(|b| b.generation == generation)
                                    {
                                        v.revoke_peer_ads(cx);
                                        cx.notify();
                                    }
                                });
                            }));
                        }
                    }
                    _ => {
                        self.search_results.update(cx, |s, cx| {
                            s.delegate_mut().sponsored.clear();
                            cx.notify();
                        });
                        self.peer_ads.binding.as_mut().unwrap().problem =
                            Some("Sponsored chats unavailable.".into());
                    }
                }
            }
            E::OpenReady { key } if self.review_current(key, w, cx, true) => {
                let dialog = self.peer_ads.review.take().and_then(|r| r.dialog);
                if let Some(dialog) = dialog {
                    w.close_dialog_by_id(dialog, cx);
                }
                self.open_chat(key.target.chat_id, w, cx);
            }
            E::OpenUnavailable { key, reason } if self.review_current(key, w, cx, true) => {
                self.peer_ads.review.as_mut().unwrap().phase = Phase::Failed(reason);
            }
            _ => return,
        }
        cx.notify();
    }
    fn review_current(&self, key: OpenKey, w: &mut Window, cx: &mut App, submitted: bool) -> bool {
        self.peer_ads.review.as_ref().is_some_and(|r| {
            r.key == key
                && r.session == self.session_id()
                && r.dialog.is_some()
                && (!submitted || matches!(r.phase, Phase::Submitted { .. }))
        }) && self.peer_ad_surface(w, cx, true)
            && w.has_active_dialog(cx)
            && self.current_peer(key.target, cx).is_some()
    }
    pub(crate) fn review_peer_ad(&mut self, peer: Peer, w: &mut Window, cx: &mut Context<Self>) {
        if !self.peer_ad_surface(w, cx, false)
            || self.peer_ads.review.is_some()
            || self.current_peer(peer.target, cx).as_ref() != Some(&peer)
        {
            return;
        }
        let Some(serial) = self.peer_ads.serial.checked_add(1) else {
            return;
        };
        self.peer_ads.serial = serial;
        let key = OpenKey {
            target: peer.target,
            serial,
        };
        self.interrupt_peer_ad_paint();
        self.peer_ads.review = Some(Review {
            key,
            peer,
            phase: Phase::Review,
            dialog: None,
            session: self.session_id(),
            timeout: None,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let sub = cx.observe(&owner, |_, _, cx| cx.notify());
            Panel {
                owner: owner.downgrade(),
                key,
                _sub: sub,
            }
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Open sponsored chat?")
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.dismiss_peer_ad_review(key, cx));
                })
                .child(panel.clone())
        });
        if let Some(r) = self.peer_ads.review.as_mut() {
            r.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn dismiss_peer_ad_review(&mut self, key: OpenKey, cx: &mut Context<Self>) {
        if self.peer_ads.review.as_ref().is_some_and(|r| r.key == key) {
            self.peer_ads.review.take();
            cx.notify();
        }
    }
    fn close_peer_ad_review(&mut self, key: OpenKey, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self
            .peer_ads
            .review
            .as_ref()
            .filter(|r| r.key == key)
            .and_then(|r| r.dialog)
        {
            self.dismiss_peer_ad_review(key, cx);
            w.close_dialog_by_id(dialog, cx);
        }
    }
    fn confirm_peer_ad(&mut self, key: OpenKey, w: &mut Window, cx: &mut Context<Self>) {
        if !self.review_current(key, w, cx, false)
            || !self
                .peer_ads
                .review
                .as_ref()
                .is_some_and(|r| matches!(r.phase, Phase::Review))
        {
            return;
        }
        let title = self.peer_ads.review.as_ref().unwrap().peer.title.clone();
        let permit = Permit::confirmed(key);
        if self.command(
            Command::SponsoredPeers(C::Open {
                key,
                title,
                permit: permit.clone(),
            }),
            cx,
        ) {
            let timer = cx.background_executor().timer(Duration::from_secs(15));
            let session = self.session_id();
            let timeout=cx.spawn(async move |v,cx|{
                timer.await;
                let _=v.update(cx,|v,cx|if v.session_id()==session&&v.peer_ads.review.as_ref().is_some_and(|r|r.key==key&&matches!(r.phase,Phase::Submitted { .. })){v.peer_ads.review.as_mut().unwrap().phase=Phase::Failed("Telegram did not complete the review in time. No chat opened; outcome unverified.".into());cx.notify();});
            });
            let review = self.peer_ads.review.as_mut().unwrap();
            review.phase = Phase::Submitted {
                _lease: ActionLease(permit),
            };
            review.timeout = Some(timeout);
        } else {
            permit.revoke();
            self.peer_ads.review.as_mut().unwrap().phase =
                Phase::Failed("The session could not accept this action.".into());
        }
        cx.notify();
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    key: OpenKey,
    _sub: Subscription,
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let Some(r) = owner
            .read(cx)
            .peer_ads
            .review
            .as_ref()
            .filter(|r| r.key == self.key)
        else {
            return div().into_any_element();
        };
        let title = r.peer.title.clone();
        let sponsor_info = r.peer.sponsor_info.clone();
        let additional_info = r.peer.additional_info.clone();
        let failure = if let Phase::Failed(reason) = &r.phase {
            Some(reason.clone())
        } else {
            None
        };
        let pending = matches!(r.phase, Phase::Submitted { .. });
        let enabled = matches!(r.phase, Phase::Review);
        let weak = self.owner.clone();
        let cancel = weak.clone();
        let key = self.key;
        v_flex().gap_3().min_w_0()
            .child(
                div().id("sponsored-peer-review-details").test_support().w_full().min_w_0()
                    .child(div().w_full().min_w_0().max_h(rems(12.)).overflow_y_scrollbar()
                        .child(v_flex().gap_2().min_w_0().pr_4()
                            .child(div().id("sponsored-peer-review-title").role(Role::Label).aria_value(title.clone()).font_semibold().child(title))
                            .when(!sponsor_info.is_empty(), |v| v.child(div().id("sponsored-peer-review-sponsor").role(Role::Label).aria_value(sponsor_info.clone()).text_sm().min_w_0().child(sponsor_info)))
                            .when(!additional_info.is_empty(), |v| v.child(div().id("sponsored-peer-review-additional").role(Role::Label).aria_value(additional_info.clone()).text_sm().min_w_0().child(additional_info)))))
            )
            .child(div().text_sm().child("Open only this chat, not a website. Telegram may count the sponsored opening even if you close the review."))
            .when_some(failure,|v,e|v.child(div().text_sm().text_color(cx.theme().danger).child(e)))
            .child(h_flex().justify_end().gap_2()
                .child(Button::new("cancel-sponsored-peer").label(if enabled{"Cancel"}else{"Close"}).ghost().on_click(move |_,w,cx|{let _=cancel.update(cx,|v,cx|v.close_peer_ad_review(key,w,cx));}))
                .child(Button::new("confirm-sponsored-peer").primary().label("Open chat").loading(pending).disabled(!enabled).on_click(move |_,w,cx|{let _=weak.update(cx,|v,cx|v.confirm_peer_ad(key,w,cx));})))
            .into_any_element()
    }
}
