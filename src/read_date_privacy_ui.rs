//! Official account privacy for private-chat read timestamps, independent
//! of normal read check marks, viewport receipts, and typing status.
use super::*;
use telegram_core::privacy::ReadDateSnapshot;

#[derive(Default)]
pub(super) struct ReadDateUi {
    value: Option<Result<ReadDateSnapshot, String>>,
    latest_revision: u64,
    review: Option<ReadDateReview>,
    pending: Option<(u64, bool)>,
    result: Option<Outcome>,
    error: Option<String>,
}
struct ReadDateReview {
    revision: u64,
    previous: bool,
    requested: bool,
}
impl ReadDateUi {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn start_read(&mut self) {
        self.value = None;
        self.result = None;
        self.error = None;
    }
    fn editable(&self) -> Option<&ReadDateSnapshot> {
        self.value.as_ref()?.as_ref().ok().filter(|s| {
            s.can_change
                && !self
                    .result
                    .as_ref()
                    .is_some_and(|r| !matches!(r, Outcome::Verified))
        })
    }
    fn valid(&self, r: &ReadDateReview) -> bool {
        self.editable()
            .is_some_and(|s| s.revision == r.revision && s.show_read_date == r.previous)
    }
}
fn label(value: bool) -> &'static str {
    if value {
        "Show read timestamps"
    } else {
        "Restrict read timestamps"
    }
}
impl PrivacyUi {
    pub(super) fn receive_read_date_snapshot(
        &mut self,
        result: Result<ReadDateSnapshot, String>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Ok(s) = &result {
            if s.revision <= self.read_date.latest_revision {
                return;
            }
            self.read_date.latest_revision = s.revision;
        }
        let changed = self.read_date.value.as_ref() != Some(&result);
        self.read_date.value = Some(result);
        if changed
            && !self.read_date.busy()
            && matches!(self.read_date.result, Some(Outcome::Verified))
        {
            self.read_date.result = None;
        }
        // Unverified/Rejected remain a refresh-only review state even if
        // an unexpected late snapshot arrives. Explicit Read resets it.
        if self
            .read_date
            .review
            .as_ref()
            .is_some_and(|r| !self.read_date.valid(r))
        {
            self.read_date.review = None;
            self.read_date.error = Some(
                "Read timestamp privacy changed. Refresh and review the current setting.".into(),
            );
            if let Some(id) = self.dialog.take() {
                w.close_dialog_by_id(id, cx);
            }
        }
    }
    pub(super) fn receive_read_date_result(
        &mut self,
        revision: u64,
        requested: bool,
        outcome: Outcome,
    ) {
        if self.read_date.pending != Some((revision, requested)) {
            return;
        }
        self.read_date.pending = None;
        // An acknowledgment alone cannot change the displayed preference.
        // The actual matching native snapshot must already have arrived.
        let outcome = if outcome == Outcome::Verified
            && !self
                .read_date
                .value
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .is_some_and(|s| {
                    s.revision > revision && s.show_read_date == requested && s.can_change
                }) {
            Outcome::Unverified(
                "The matching readback was not available. Refresh to check the current setting."
                    .into(),
            )
        } else {
            outcome
        };
        self.read_date.result = Some(outcome);
    }
}
impl Desktop {
    pub(crate) fn open_read_date_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some(v) = self.settings.view.as_mut().filter(|v| {
            v.tab == Tab::Privacy && !v.busy() && !v.privacy.reviewing() && !v.privacy.loading()
        }) else {
            return;
        };
        let Some(current) = v.privacy.read_date.editable().cloned() else {
            return;
        };
        let generation = v.generation;
        let p = &mut v.privacy;
        let Some(serial) = p.serial.checked_add(1) else {
            return;
        };
        p.serial = serial;
        p.read_date.review = Some(ReadDateReview {
            revision: current.revision,
            previous: current.show_read_date,
            requested: current.show_read_date,
        });
        p.read_date.error = None;
        let owner = cx.entity();
        let panel = cx.new(|cx| DateReviewPanel {
            owner: owner.downgrade(),
            generation,
            serial,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let footer = cx.new(|cx| DateReviewFooter {
            owner: owner.downgrade(),
            generation,
            serial,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let closed = weak.clone();
            dialog
                .title("Read timestamp privacy")
                .width(px(450.))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ =
                        closed.update(cx, |app, cx| {
                            if let Some(v) = app.settings.view.as_mut().filter(|v| {
                                v.generation == generation && v.privacy.serial == serial
                            }) {
                                v.privacy.read_date.review = None;
                                v.privacy.dialog = None;
                                cx.notify();
                            }
                        });
                })
                .child(panel.clone())
                .footer(footer.clone())
        });
        self.settings.view.as_mut().unwrap().privacy.dialog = Some(id);
        cx.notify();
    }
    fn choose_read_date(
        &mut self,
        generation: u64,
        serial: u64,
        requested: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Privacy && !v.busy())
            .map(|v| &mut v.privacy)
            .filter(|p| p.serial == serial)
        else {
            return;
        };
        if let Some(r) = p.read_date.review.as_mut() {
            r.requested = requested;
            cx.notify();
        }
    }
    fn close_read_date_review(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation)
            .map(|v| &mut v.privacy)
            .filter(|p| p.serial == serial && p.read_date.review.is_some())
        {
            p.read_date.review = None;
            if let Some(id) = p.dialog.take() {
                w.close_dialog_by_id(id, cx);
            }
            cx.notify();
        }
    }
    fn confirm_read_date(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stage != Some(AuthStage::Ready)
            || self.account.signout_pending
            || self.disconnecting
            || self.is_closing()
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(p) = self
            .settings
            .view
            .as_ref()
            .filter(|v| v.generation == generation && v.tab == Tab::Privacy && !v.busy())
            .map(|v| &v.privacy)
            .filter(|p| p.serial == serial)
        else {
            return;
        };
        let Some(r) = p
            .read_date
            .review
            .as_ref()
            .filter(|r| r.previous != r.requested && p.read_date.valid(r))
        else {
            return;
        };
        let (revision, previous, requested) = (r.revision, r.previous, r.requested);
        if !self.command(
            Command::Settings(SettingsCommand::Privacy {
                generation,
                action: C::ApplyReadDate {
                    revision,
                    previous,
                    requested,
                },
            }),
            cx,
        ) {
            self.settings.view.as_mut().unwrap().privacy.read_date.error =
                Some("No change was requested. Refresh and review again.".into());
            cx.notify();
            return;
        }
        let p = &mut self.settings.view.as_mut().unwrap().privacy.read_date;
        p.pending = Some((revision, requested));
        p.result = None;
        p.error = None;
        self.close_read_date_review(generation, serial, w, cx);
    }
    pub(super) fn read_date_privacy_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let p = &v.privacy;
        let date = &p.read_date;
        let status = match &date.value {
            Some(Ok(s)) => label(s.show_read_date),
            Some(Err(_)) => "Unavailable",
            None if p.opened => "Loading…",
            None => "Not loaded",
        };
        v_flex().gap_2().min_w_0().p_3().border_1().border_color(cx.theme().border).rounded_md()
            .child(h_flex().items_start().gap_3()
                .child(v_flex().min_w_0().flex_1().gap_1()
                    .child(div().font_semibold().child("Read timestamps"))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground)
                        .child("Private-chat read times, not check marks or typing. People who can see your online status can still see read times."))
                    .child(div().id("read-date-privacy-value").test_support().role(Role::Label).aria_value(status).text_sm().child(status)))
                .when(date.value.as_ref().is_some_and(Result::is_ok),|el|el.child(Button::new("change-read-date-privacy").small()
                    .label("Change").accessibility_label("Change read timestamp privacy")
                    .disabled(v.busy()||p.loading()||p.reviewing()||date.editable().is_none())
                    .on_click(cx.listener(|this,_,w,cx|this.open_read_date_review(w,cx))))))
            .when_some(date.value.as_ref().and_then(|r|r.as_ref().err()).cloned(),|el,reason|
                el.child(div().text_xs().text_color(cx.theme().danger).child(reason)))
            .when(date.busy(),|el|el.child(div().id("read-date-privacy-pending").test_support().text_sm()
                .text_color(cx.theme().muted_foreground).child("Checking and verifying with Telegram…")))
            .when(!date.busy()&&date.result.is_none()&&date.value.as_ref().and_then(|r|r.as_ref().ok()).is_some_and(|s|!s.can_change),|el|el.child(div().id("read-date-account-readonly").test_support().text_xs().text_color(cx.theme().muted_foreground).child("Refresh after any pending account privacy change has settled.")))
            .when_some(date.result.as_ref(),|el,result|{
                let (message,problem)=match result {
                    Outcome::Verified=>("Read timestamp privacy verified.".into(),false),
                    Outcome::Rejected(reason)|Outcome::Unverified(reason)=>(reason.clone(),true),
                };
                el.child(div().id("read-date-privacy-result").test_support().role(Role::Label).aria_value(message.clone())
                    .text_sm().text_color(if problem{cx.theme().danger}else{cx.theme().foreground}).child(message))
            })
            .when_some(date.error.clone(),|el,reason|el.child(div().text_xs().text_color(cx.theme().danger).child(reason)))
            .into_any_element()
    }
}

struct DateReviewPanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    serial: u64,
    _update: Subscription,
}
impl Render for DateReviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let Some(p) = owner
            .read(cx)
            .settings
            .view
            .as_ref()
            .filter(|v| v.generation == self.generation)
            .map(|v| &v.privacy)
            .filter(|p| p.serial == self.serial)
        else {
            return div().into_any_element();
        };
        let Some(r) = p.read_date.review.as_ref() else {
            return div().into_any_element();
        };
        let weak = owner.downgrade();
        let (generation, serial) = (self.generation, self.serial);
        v_flex().min_w_0().gap_3()
            .child(div().text_sm().child("Control whether other people can see the time you read messages in private chats."))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("Current: {}",label(r.previous))))
            .child(RadioGroup::vertical("read-date-privacy-options").gap_3()
                .selected_index(Some(if r.requested {0} else {1}))
                .children([
                    Radio::new("read-date-show").label(label(true)),
                    Radio::new("read-date-restrict").label(label(false)),
                ])
                .on_click(move|ix,_,cx|{
                    if *ix<=1 {let _=weak.update(cx,|app,cx|app.choose_read_date(generation,serial,*ix==0,cx));}
                }))
            .child(v_flex().gap_2()
                .child(div().id("read-date-online-caveat").test_support().role(Role::Label)
                    .aria_value("People who can see your online status can still see read timestamps.")
                    .text_sm().child("People who can see your online status can still see read timestamps."))
                .child(div().id("read-date-premium-caveat").test_support().role(Role::Label)
                    .aria_value("Without Telegram Premium, restricting your read timestamps also prevents seeing others’ read timestamps.")
                    .text_sm().child("Without Telegram Premium, restricting your read timestamps also prevents seeing others’ read timestamps."))
                .child(div().id("read-date-no-ghost").test_support().role(Role::Label)
                    .aria_value("Normal read check marks and typing status are unchanged.")
                    .text_sm().text_color(cx.theme().muted_foreground).child("Normal read check marks and typing status are unchanged.")))
            .when_some(p.read_date.error.clone(),|el,reason|el.child(div().text_sm().text_color(cx.theme().danger).child(reason)))
            .into_any_element()
    }
}
struct DateReviewFooter {
    owner: WeakEntity<Desktop>,
    generation: u64,
    serial: u64,
    _update: Subscription,
}
impl Render for DateReviewFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().justify_end().gap_2().flex_wrap();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let Some(p) = owner
            .read(cx)
            .settings
            .view
            .as_ref()
            .filter(|v| v.generation == self.generation)
            .map(|v| &v.privacy)
            .filter(|p| p.serial == self.serial)
        else {
            return base;
        };
        let Some(r) = p.read_date.review.as_ref() else {
            return base;
        };
        let (generation, serial) = (self.generation, self.serial);
        let cancel = owner.downgrade();
        let confirm = owner.downgrade();
        base.child(
            Button::new("cancel-read-date-privacy")
                .label("Cancel")
                .on_click(move |_, w, cx| {
                    let _ = cancel.update(cx, |app, cx| {
                        app.close_read_date_review(generation, serial, w, cx)
                    });
                }),
        )
        .child(
            Button::new("confirm-read-date-privacy")
                .primary()
                .label("Save")
                .disabled(r.requested == r.previous || !p.read_date.valid(r) || p.busy())
                .on_click(move |_, w, cx| {
                    let _ = confirm.update(cx, |app, cx| {
                        app.confirm_read_date(generation, serial, w, cx)
                    });
                }),
        )
    }
}
