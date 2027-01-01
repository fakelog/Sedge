//! Choose a manually entered static point from Attach. Native input, review
//! and final confirmation are independent of the text-composer draft.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        input::{Enter, Input, InputState},
        notification::Notification,
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    location::{Command as C, Event as E, Point, Review, Status},
};
#[derive(Default)]
pub(crate) struct Locations {
    sequence: u64,
    form: Option<Form>,
    closing_dialog: Option<DialogId>,
}
struct Form {
    serial: u64,
    chat: i64,
    session: u64,
    dialog: Option<DialogId>,
    focus: FocusHandle,
    lat: Entity<InputState>,
    lon: Entity<InputState>,
    _changes: Vec<Subscription>,
    phase: Phase,
    review: Option<Review>,
    open: bool,
}
enum Phase {
    Edit,
    Check,
    Ready(String),
    Submitted,
    Rejected,
    Sent,
    Unknown,
}
impl Drop for Form {
    fn drop(&mut self) {
        if let Some(r) = &self.review {
            r.revoke();
        }
    }
}
impl Locations {
    pub(crate) fn busy(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|f| f.open || matches!(f.phase, Phase::Submitted | Phase::Unknown))
    }
    pub(crate) fn active_review(&self) -> bool {
        self.form.as_ref().is_some_and(|f| {
            f.open && !matches!(f.phase, Phase::Submitted | Phase::Unknown | Phase::Sent)
        })
    }
    pub(crate) fn busy_in(&self, chat: i64) -> bool {
        self.form.as_ref().is_some_and(|f| {
            f.chat == chat && (f.open || matches!(f.phase, Phase::Submitted | Phase::Unknown))
        })
    }
    pub(crate) fn busy_label(&self, chat: i64) -> Option<&'static str> {
        self.form
            .as_ref()
            .filter(|f| f.chat == chat)
            .and_then(|f| match f.phase {
                Phase::Submitted => Some("Waiting for Telegram to confirm the static location…"),
                Phase::Unknown => {
                    Some("Location delivery unverified. Do not resend in this session.")
                }
                _ => None,
            })
    }
    pub(crate) fn invalidate(&mut self) {
        if let Some(f) = self.form.as_mut() {
            if let Some(dialog) = f.dialog.take() {
                self.closing_dialog = Some(dialog);
            }
            if let Some(r) = &f.review {
                r.revoke();
            }
            if matches!(f.phase, Phase::Submitted | Phase::Unknown) {
                f.open = false;
                return;
            }
        }
        self.form = None;
    }
}
impl Form {
    fn point(&self, cx: &App) -> Option<Point> {
        let lat = self.lat.read(cx);
        let lon = self.lon.read(cx);
        if lat.is_composing() || lon.is_composing() {
            return None;
        }
        Point::parse(&lat.value().to_string(), &lon.value().to_string())
    }
}
impl Desktop {
    fn location_allowed(&self, chat: i64, cx: &App) -> bool {
        self.reviewed_basic_ui_context(chat, cx) && !self.contact_cards.active_work()
    }
    pub(crate) fn may_share_location(&self, chat: i64, cx: &App) -> bool {
        !self.locations.busy() && self.location_allowed(chat, cx)
    }
    pub(crate) fn start_location(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.may_share_location(chat, cx)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || Self::narrow(w) && self.show_inbox
        {
            return;
        }
        let Some(serial) = self.locations.sequence.checked_add(1) else {
            return;
        };
        self.locations.sequence = serial;
        let lat = cx.new(|cx| InputState::new(w, cx).placeholder("e.g. 45.123456"));
        let lon = cx.new(|cx| InputState::new(w, cx).placeholder("e.g. -10.5"));
        let focus = cx.focus_handle();
        let changes = vec![
            cx.observe(&lat, |_, _, cx| cx.notify()),
            cx.observe(&lon, |_, _, cx| cx.notify()),
            cx.on_focus_out(&focus, w, move |ui, _, _, cx| {
                if let Some(f) = ui.locations.form.as_ref().filter(|f| f.serial == serial) {
                    if let Some(r) = &f.review {
                        r.revoke();
                    }
                    cx.notify();
                }
            }),
        ];
        let first = lat.clone();
        self.locations.form = Some(Form {
            serial,
            chat,
            session: self.session_id(),
            dialog: None,
            focus,
            lat,
            lon,
            _changes: changes,
            phase: Phase::Edit,
            review: None,
            open: true,
        });
        self.stop_outgoing_typing();
        self.interrupt_read_receipts();
        self.interrupt_content_open();
        self.suspend_sponsored(cx);
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let sub = cx.observe(&owner, |_, _, cx| cx.notify());
            Panel {
                serial,
                owner: owner.downgrade(),
                _updates: sub,
            }
        });
        let owner = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = owner.clone();
            dialog
                .title("Share static location")
                .width(px(380.))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        if app
                            .locations
                            .form
                            .as_ref()
                            .is_some_and(|f| f.serial == serial)
                        {
                            app.locations.invalidate();
                            cx.notify();
                        }
                    });
                })
        });
        self.locations.form.as_mut().unwrap().dialog = Some(dialog);
        first.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    fn location_pane_current(&self, f: &Form, w: &mut Window, cx: &mut Context<Self>) -> bool {
        f.open
            && f.dialog.is_some()
            && f.session == self.session_id()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && w.is_window_active()
            && w.visibility().is_visible()
            && (!Self::narrow(w) || !self.show_inbox)
            && f.focus.contains_focused(w, cx)
            && self.location_allowed(f.chat, cx)
    }
    fn request_location_review(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.locations.form.as_ref().filter(|f| {
            f.serial == serial
                && f.session == self.session_id()
                && f.open
                && matches!(f.phase, Phase::Edit | Phase::Rejected)
        }) else {
            return;
        };
        if !self.location_pane_current(f, w, cx) {
            return;
        }
        let Some(point) = f.point(cx) else {
            return;
        };
        let chat = f.chat;
        let focus = f.focus.clone();
        focus.focus(w, cx);
        let Some(generation) = self.locations.sequence.checked_add(1) else {
            return;
        };
        self.locations.sequence = generation;
        let Some(r) = Review::new(chat, generation, point) else {
            return;
        };
        let f = self.locations.form.as_mut().unwrap();
        f.review = Some(r.clone());
        f.phase = Phase::Check;
        if !self.command(Command::StaticLocation(C::Review(r.clone())), cx) {
            r.revoke();
            self.locations.form.as_mut().unwrap().phase = Phase::Rejected;
        }
        cx.notify();
    }
    fn submit_location(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.locations.form.as_ref().filter(|f| {
            f.serial == serial
                && f.open
                && f.session == self.session_id()
                && matches!(f.phase, Phase::Ready(_))
        }) else {
            return;
        };
        if !self.location_pane_current(f, w, cx) {
            return;
        }
        let Some(r) = f
            .review
            .clone()
            .filter(|r| r.live() && f.point(cx) == Some(r.point()))
        else {
            return;
        };
        let focus = f.focus.clone();
        focus.focus(w, cx);
        self.locations.form.as_mut().unwrap().phase = Phase::Submitted;
        if !self.command(Command::StaticLocation(C::Confirm(r.clone())), cx) {
            r.revoke();
            self.locations.form.as_mut().unwrap().phase = Phase::Rejected;
        }
        cx.notify();
    }
    pub(crate) fn receive_location(&mut self, e: E, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.locations.form.as_ref().filter(|f| {
            f.session == self.session_id() && f.review.as_ref().is_some_and(|r| r.same(&e.review))
        }) else {
            return;
        };
        // An unresolved physically submitted request is sticky. A contradictory
        // later callback cannot accidentally open the other basic delivery lane.
        if matches!(f.phase, Phase::Unknown | Phase::Sent) {
            return;
        }
        let phase = match e.status {
            Status::Ready { recipient }
                if matches!(f.phase, Phase::Check)
                    && e.review.live()
                    && self.location_pane_current(f, w, cx) =>
            {
                Phase::Ready(recipient)
            }
            Status::Ready { .. } => return,
            Status::Sent if matches!(f.phase, Phase::Submitted) => Phase::Sent,
            Status::Unknown if matches!(f.phase, Phase::Submitted) => Phase::Unknown,
            Status::Rejected
                if matches!(f.phase, Phase::Check | Phase::Ready(_) | Phase::Submitted) =>
            {
                Phase::Rejected
            }
            _ => return,
        };
        let f = self.locations.form.as_mut().unwrap();
        f.phase = phase;
        if !f.open {
            let (text, done) = match f.phase {
                Phase::Sent => ("Static location sent.", true),
                Phase::Unknown => ("Location delivery unverified. Do not resend.", false),
                _ => ("Location not sent.", true),
            };
            w.push_notification(Notification::info(text), cx);
            if done {
                self.locations.form = None;
            }
        }
        cx.notify();
    }
    pub(crate) fn reconcile_location(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.locations.form.as_ref().is_some_and(|f| {
            let lease_ok = !matches!(f.phase, Phase::Check | Phase::Ready(_))
                || f.review.as_ref().is_some_and(Review::live);
            f.open
                && (!w.has_active_dialog(cx)
                    || w.has_active_sheet(cx)
                    || !w.is_window_active()
                    || !w.visibility().is_visible()
                    || f.session != self.session_id()
                    || !self.location_allowed(f.chat, cx)
                    || Self::narrow(w) && self.show_inbox
                    || !lease_ok)
        }) {
            self.locations.invalidate();
        }
        if let Some(d) = self.locations.closing_dialog.take() {
            w.close_dialog_by_id(d, cx);
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn set_location_fixture(
        &mut self,
        lat: &str,
        lon: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let f = self.locations.form.as_ref().expect("native location form");
        f.lat.update(cx, |s, cx| s.set_value(lat.to_owned(), w, cx));
        f.lon.update(cx, |s, cx| s.set_value(lon.to_owned(), w, cx));
    }
    fn location_form(
        &self,
        serial: u64,
        owner: &WeakEntity<Self>,
        w: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let f = self
            .locations
            .form
            .as_ref()
            .filter(|f| f.serial == serial && f.open)?;
        let back = owner.clone();
        let next = owner.clone();
        let send = owner.clone();
        let editable = matches!(f.phase, Phase::Edit | Phase::Rejected);
        let mut col = v_flex().gap_3().min_w_0();
        if editable {
            col=col.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Enter coordinates manually. Use a decimal point, up to six decimal places. Your device’s location is not used."))
                .child(field(&f.lat,"location-latitude","Latitude (−90 to 90)"))
                .child(field(&f.lon,"location-longitude","Longitude (−180 to 180)"))
                .when(matches!(f.phase,Phase::Rejected),|c|c.child(div().text_sm().child("The point was not sent. Check the recipient before reviewing again.")))
                .child(h_flex().justify_end().gap_2().child(Button::new("location-cancel").ghost().label("Cancel").on_click(|_,w,cx|w.close_dialog(cx)))
                    .child(Button::new("location-review").label("Review…").disabled(f.point(cx).is_none()).on_click(move|_,w,cx|{let _=next.update(cx,|app,cx|app.request_location_review(serial,w,cx));})));
        } else {
            let status = match &f.phase {
                Phase::Check => "Checking recipient and permissions…".to_owned(),
                Phase::Ready(recipient) => format!("Send one fixed point to {recipient}?"),
                Phase::Submitted => "Sending this point…".to_owned(),
                Phase::Sent => "Static location sent.".to_owned(),
                Phase::Unknown => {
                    "Delivery could not be verified. Do not resend this point.".to_owned()
                }
                _ => unreachable!(),
            };
            col = col.child(
                div()
                    .id("location-review-status")
                    .role(Role::Label)
                    .aria_value(status.clone())
                    .test_support()
                    .text_sm()
                    .child(status),
            );
            if matches!(f.phase, Phase::Ready(_)) {
                let p = f.review.as_ref().unwrap().point();
                col=col.child(point_card(p.latitude(),p.longitude(),cx))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child("This shares coordinates once. It does not start live location sharing."))
                    .child(h_flex().flex_wrap().justify_end().gap_2()
                        .child(Button::new("location-back").ghost().label("Back").on_click(move|_,_,cx|{let _=back.update(cx,|app,cx|{
                            if let Some(f)=app.locations.form.as_mut().filter(|f|f.serial==serial&&matches!(f.phase,Phase::Ready(_))){
                                if let Some(r)=f.review.take(){r.revoke();}f.phase=Phase::Edit;cx.notify();}});}))
                        .child(Button::new("location-send").label("Send location").accessibility_label("Send these reviewed static coordinates").on_click(move|_,w,cx|{let _=send.update(cx,|app,cx|app.submit_location(serial,w,cx));})));
            } else {
                col = col.child(
                    h_flex().justify_end().child(
                        Button::new("location-close")
                            .ghost()
                            .label("Close")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    ),
                );
            }
        }
        Some(
            v_flex()
                .min_w_0()
                .track_focus(&f.focus)
                .child(
                    div()
                        .w_full()
                        .max_h(px(
                            (f32::from(w.bounds().size.height) - 180.).clamp(180., 440.)
                        ))
                        .overflow_y_scrollbar()
                        .child(col),
                )
                .into_any_element(),
        )
    }
}
fn field(state: &Entity<InputState>, id: &'static str, label: &'static str) -> impl IntoElement {
    let input = state.clone();
    v_flex()
        .gap_1()
        .min_w_0()
        .child(div().text_sm().font_semibold().child(label))
        .on_action(move |_: &Enter, w, cx| {
            if input.read(cx).focus_handle(cx).is_focused(w) && input.read(cx).is_composing() {
                input.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(Input::new(state).id(id).aria_label(label))
}
pub(crate) fn point_card(lat: String, lon: String, cx: &App) -> AnyElement {
    v_flex()
        .gap_1()
        .min_w_0()
        .child(div().text_sm().font_semibold().child("Static location"))
        .child(
            div()
                .id("static-location-latitude-label")
                .text_sm()
                .role(Role::Label)
                .aria_value(format!("Latitude {lat}"))
                .child(format!("Latitude {lat}")),
        )
        .child(
            div()
                .id("static-location-longitude-label")
                .text_sm()
                .role(Role::Label)
                .aria_value(format!("Longitude {lon}"))
                .child(format!("Longitude {lon}")),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Fixed coordinates"),
        )
        .into_any_element()
}

struct Panel {
    serial: u64,
    owner: WeakEntity<Desktop>,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.owner
            .upgrade()
            .and_then(|e| e.read(cx).location_form(self.serial, &self.owner, w, cx))
            .unwrap_or_else(|| {
                div()
                    .child("This review is no longer available.")
                    .into_any_element()
            })
    }
}
