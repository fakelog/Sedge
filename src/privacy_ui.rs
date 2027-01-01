//! A focused privacy page. Only known simple policies can be edited.
#[path = "archive_settings_ui.rs"]
mod archive;
#[path = "read_date_privacy_ui.rs"]
mod read_date;
use super::{Desktop, Tab};
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        radio::{Radio, RadioGroup},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    AuthStage, Command,
    privacy::{
        Audience, CurrentPolicy, Outcome, Policy, PrivacyCommand as C, PrivacyEvent as E, Rule,
        Setting, Snapshot,
    },
    settings::SettingsCommand,
};

const PAGE: usize = 20;
const POLICIES: [Policy; 3] = [Policy::Everyone, Policy::Contacts, Policy::Nobody];

#[derive(Default)]
pub(super) struct PrivacyUi {
    opened: bool,
    values: [Option<Result<Snapshot, String>>; 3],
    read_date: read_date::ReadDateUi,
    archive: archive::ArchiveUi,
    review: Option<Review>,
    serial: u64,
    dialog: Option<DialogId>,
    pending: Option<(Setting, u64, Policy)>,
    result: Option<(Setting, Outcome)>,
    expanded: Option<(Setting, usize)>,
    local_error: Option<String>,
}
struct Review {
    setting: Setting,
    revision: u64,
    previous: Policy,
    requested: Policy,
}
impl PrivacyUi {
    pub(super) fn opened(&self) -> bool {
        self.opened
    }
    pub(super) fn loading(&self) -> bool {
        self.opened && self.values.iter().any(Option::is_none)
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.read_date.busy() || self.archive.busy()
    }
    fn reviewing(&self) -> bool {
        self.review.is_some() || self.read_date.reviewing() || self.archive.reviewing()
    }
    pub(super) fn take_dialog(&mut self) -> Option<DialogId> {
        self.dialog.take()
    }
    fn snapshot(&self, s: Setting) -> Option<&Snapshot> {
        self.values[s.index()].as_ref()?.as_ref().ok()
    }
    fn valid_review(&self, r: &Review) -> bool {
        self.snapshot(r.setting).is_some_and(|s| {
            s.revision == r.revision && s.policy == CurrentPolicy::Simple(r.previous)
        })
    }
}
fn label(s: Setting) -> &'static str {
    match s {
        Setting::PhoneNumber => "Phone number",
        Setting::Status => "Last seen and online",
        Setting::ProfilePhoto => "Profile photo",
    }
}
fn description(s: Setting) -> &'static str {
    match s {
        Setting::PhoneNumber => "Who can see your phone number",
        Setting::Status => "Who can see when you were last active",
        Setting::ProfilePhoto => "Who can see your profile photo",
    }
}
fn policy_label(p: Policy) -> &'static str {
    match p {
        Policy::Everyone => "Everyone",
        Policy::Contacts => "My contacts",
        Policy::Nobody => "Nobody",
    }
}
fn audience_label(a: &Audience) -> String {
    match a {
        Audience::Everyone => "everyone".into(),
        Audience::Contacts => "contacts".into(),
        Audience::Bots => "bots".into(),
        Audience::PremiumUsers => "Premium users".into(),
        Audience::People(n) => format!(
            "{n} specified {}",
            if *n == 1 { "person" } else { "people" }
        ),
        Audience::GroupMembers(n) => format!(
            "members of {n} specified {}",
            if *n == 1 { "group" } else { "groups" }
        ),
    }
}
fn rule_label(r: &Rule) -> String {
    match r {
        Rule::Allow(a) => format!("Allow {}", audience_label(a)),
        Rule::Restrict(a) => format!("Restrict {}", audience_label(a)),
        Rule::Unknown => "Unsupported rule (preserved)".into(),
    }
}
fn radio_id(p: Policy) -> &'static str {
    match p {
        Policy::Everyone => "privacy-everyone",
        Policy::Contacts => "privacy-contacts",
        Policy::Nobody => "privacy-nobody",
    }
}
impl Desktop {
    pub(super) fn read_privacy_panel(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self
            .settings
            .view
            .as_ref()
            .filter(|v| !v.busy() && !v.privacy.reviewing())
        else {
            return;
        };
        let generation = v.generation;
        if !self.command(
            Command::Settings(SettingsCommand::Privacy {
                generation,
                action: C::Read,
            }),
            cx,
        ) {
            self.settings.view.as_mut().unwrap().privacy.local_error =
                Some("Privacy rules could not be requested. Try refresh.".into());
            cx.notify();
            return;
        }
        let p = &mut self.settings.view.as_mut().unwrap().privacy;
        p.opened = true;
        p.values = Default::default();
        p.read_date.start_read();
        p.archive.refresh_if_opened();
        p.local_error = None;
        p.result = None;
        p.expanded = None;
        cx.notify();
    }
    pub(crate) fn open_privacy_review(
        &mut self,
        setting: Setting,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let Some(v) = self.settings.view.as_mut().filter(|v| {
            v.tab == Tab::Privacy && !v.busy() && !v.privacy.loading() && !v.privacy.reviewing()
        }) else {
            return;
        };
        let Some(Snapshot {
            revision,
            policy: CurrentPolicy::Simple(previous),
        }) = v.privacy.snapshot(setting).cloned()
        else {
            return;
        };
        let generation = v.generation;
        let p = &mut v.privacy;
        p.serial += 1;
        let serial = p.serial;
        p.review = Some(Review {
            setting,
            revision,
            previous,
            requested: previous,
        });
        p.local_error = None;
        let owner = cx.entity();
        let panel = cx.new(|cx| ReviewPanel {
            owner: owner.downgrade(),
            generation,
            serial,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let footer = cx.new(|cx| ReviewFooter {
            owner: owner.downgrade(),
            generation,
            serial,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let closed = weak.clone();
            dialog
                .title(format!("{} privacy", label(setting)))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ =
                        closed.update(cx, |app, cx| {
                            if let Some(v) = app.settings.view.as_mut().filter(|v| {
                                v.generation == generation && v.privacy.serial == serial
                            }) {
                                v.privacy.review = None;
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
    pub(crate) fn select_privacy_policy(
        &mut self,
        generation: u64,
        serial: u64,
        policy: Policy,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation)
            .map(|v| &mut v.privacy)
            .filter(|p| p.serial == serial && !p.busy())
        else {
            return;
        };
        if let Some(r) = p.review.as_mut() {
            r.requested = policy;
            cx.notify();
        }
    }
    fn close_privacy_review(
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
            .filter(|p| p.serial == serial)
        {
            p.review = None;
            if let Some(id) = p.dialog.take() {
                w.close_dialog_by_id(id, cx)
            }
            cx.notify();
        }
    }
    fn confirm_privacy(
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
        {
            return;
        }
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.generation == generation
                && v.tab == Tab::Privacy
                && !v.busy()
                && v.privacy.serial == serial
        }) else {
            return;
        };
        let Some(r) = v
            .privacy
            .review
            .as_ref()
            .filter(|r| r.previous != r.requested && v.privacy.valid_review(r))
        else {
            return;
        };
        let (generation, setting, revision, previous, requested) =
            (v.generation, r.setting, r.revision, r.previous, r.requested);
        if !self.command(
            Command::Settings(SettingsCommand::Privacy {
                generation,
                action: C::Apply {
                    setting,
                    revision,
                    previous,
                    requested,
                },
            }),
            cx,
        ) {
            self.settings.view.as_mut().unwrap().privacy.local_error =
                Some("The request could not be queued. No change was requested.".into());
            cx.notify();
            return;
        }
        let p = &mut self.settings.view.as_mut().unwrap().privacy;
        p.pending = Some((setting, revision, requested));
        p.result = None;
        p.local_error = None;
        self.close_privacy_review(generation, serial, w, cx);
    }
    pub(super) fn receive_privacy(
        &mut self,
        generation: u64,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stage != Some(AuthStage::Ready)
            || self.account.signout_pending
            || self.disconnecting
            || self.is_closing()
        {
            return;
        }
        let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.privacy.opened)
        else {
            return;
        };
        let p = &mut v.privacy;
        match event {
            E::ArchiveSnapshot { result } => p.receive_archive_snapshot(result, w, cx),
            E::ArchiveChanged {
                revision,
                requested,
                outcome,
            } => p.receive_archive_result(revision, requested, outcome),
            E::ReadDateSnapshot { result } => p.receive_read_date_snapshot(result, w, cx),
            E::ReadDateChanged {
                revision,
                requested,
                outcome,
            } => p.receive_read_date_result(revision, requested, outcome),
            E::Snapshot { setting, result } => {
                let changed = p.values[setting.index()].as_ref() != Some(&result);
                p.values[setting.index()] = Some(result);
                if changed
                    && p.pending.is_none()
                    && p.result.as_ref().is_some_and(|(s, _)| *s == setting)
                {
                    p.result = None;
                }
                if changed && p.expanded.is_some_and(|(s, _)| s == setting) {
                    p.expanded = None;
                }
                if p.review
                    .as_ref()
                    .is_some_and(|r| r.setting == setting && !p.valid_review(r))
                {
                    p.review = None;
                    p.local_error = Some(
                        "Privacy rules changed. Review the current rules before making a change."
                            .into(),
                    );
                    if let Some(id) = p.dialog.take() {
                        w.close_dialog_by_id(id, cx);
                    }
                }
            }
            E::Changed {
                setting,
                revision,
                requested,
                outcome,
            } if p.pending == Some((setting, revision, requested)) => {
                p.pending = None;
                p.result = Some((setting, outcome));
            }
            E::Changed { .. } => {}
        }
        cx.notify();
    }
    pub(super) fn privacy_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let p = &v.privacy;
        let result = p.result.as_ref().map(|(s, outcome)| match outcome {
            Outcome::Verified => (format!("{}: privacy change verified.", label(*s)), false),
            Outcome::Rejected(e) | Outcome::Unverified(e) => (format!("{}: {e}", label(*s)), true),
        });
        v_flex().gap_4()
            .child(div().text_xl().font_semibold().child("Privacy"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Choose who can see your information. Custom rules and exceptions are preserved without changes."))
            .when_some(p.local_error.clone(),|d,e|d.child(div().text_sm().text_color(cx.theme().danger).child(e)))
            .when(p.pending.is_some(),|d|d.child(div().id("privacy-pending").test_support().text_sm().text_color(cx.theme().muted_foreground).child("Checking and verifying your requested change with Telegram…")))
            .when_some(result,|d,(message,problem)|d.child(div().id("privacy-result").test_support().text_sm().text_color(if problem{cx.theme().danger}else{cx.theme().foreground}).child(message)))
            .children(Setting::ALL.into_iter().map(|s|self.privacy_row(s,cx)).collect::<Vec<_>>())
            .child(self.read_date_privacy_row(cx))
            .child(self.typing_settings_row(cx))
            .child(self.receipt_settings_row(cx))
            .child(self.archive_settings_row(cx))
            .into_any_element()
    }
    fn privacy_row(&self, setting: Setting, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let p = &v.privacy;
        let value = &p.values[setting.index()];
        let status = match value {
            None if !p.opened => "Not loaded".to_owned(),
            None => "Loading…".to_owned(),
            Some(Err(_)) => "Unavailable".into(),
            Some(Ok(Snapshot {
                policy: CurrentPolicy::Simple(policy),
                ..
            })) => policy_label(*policy).into(),
            Some(Ok(Snapshot {
                policy: CurrentPolicy::Custom(rules),
                ..
            })) => format!(
                "Custom · {} {}",
                rules.len(),
                if rules.len() == 1 { "rule" } else { "rules" }
            ),
        };
        let editable = matches!(
            value,
            Some(Ok(Snapshot {
                policy: CurrentPolicy::Simple(_),
                ..
            }))
        );
        let expanded = p
            .expanded
            .filter(|(s, _)| *s == setting)
            .map(|(_, page)| page);
        let details = match value {
            Some(Err(e)) => div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(e.clone())
                .into_any_element(),
            Some(Ok(Snapshot {
                policy: CurrentPolicy::Custom(rules),
                ..
            })) => {
                let mut custom = v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Custom rules are read-only. No exceptions will be changed."),
                    )
                    .child(
                        Button::new(("view-privacy-rules", setting.index() as u64))
                            .small()
                            .label(if expanded.is_some() {
                                "Hide rules"
                            } else {
                                "View rules"
                            })
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(p) = app.settings.view.as_mut().map(|v| &mut v.privacy)
                                {
                                    p.expanded = if p.expanded.is_some_and(|(s, _)| s == setting) {
                                        None
                                    } else {
                                        Some((setting, 0))
                                    };
                                    cx.notify();
                                }
                            })),
                    );
                if let Some(page) = expanded {
                    let start = (page * PAGE).min(rules.len());
                    let end = (start + PAGE).min(rules.len());
                    custom=custom.child(v_flex().gap_1()
                        .children(rules[start..end].iter().enumerate().map(|(i,r)|div().text_sm().child(format!("{}. {}",start+i+1,rule_label(r)))))
                        .when(rules.len()>PAGE,|d|d.child(h_flex().items_center().gap_2()
                            .child(Button::new(("prev-privacy-rules",setting.index() as u64)).small().label("Previous").disabled(start==0)
                                .on_click(cx.listener(move|app,_,_,cx|{if let Some(v)=app.settings.view.as_mut(){v.privacy.expanded=Some((setting,page.saturating_sub(1)));cx.notify();}})))
                            .child(div().flex_1().text_xs().child(format!("{}–{} of {}",start+1,end,rules.len())))
                            .child(Button::new(("next-privacy-rules",setting.index() as u64)).small().label("Next").disabled(end==rules.len())
                                .on_click(cx.listener(move|app,_,_,cx|{if let Some(v)=app.settings.view.as_mut(){v.privacy.expanded=Some((setting,page+1));cx.notify();}})))))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child("First matching rule wins. If none matches, access is denied.")));
                }
                custom.into_any_element()
            }
            _ => div().into_any_element(),
        };
        v_flex()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(div().font_semibold().child(label(setting)))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(description(setting)),
                            )
                            .child(
                                div()
                                    .id(("privacy-policy", setting.index() as u64))
                                    .test_support()
                                    .text_sm()
                                    .child(status),
                            ),
                    )
                    .when(editable, |d| {
                        d.child(
                            Button::new(("change-privacy", setting.index() as u64))
                                .small()
                                .label("Change")
                                .accessibility_label(format!(
                                    "Change {}",
                                    label(setting).to_lowercase()
                                ))
                                .disabled(v.busy() || p.loading())
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.open_privacy_review(setting, w, cx)
                                })),
                        )
                    }),
            )
            .child(details)
            .into_any_element()
    }
}
struct ReviewPanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    serial: u64,
    _update: Subscription,
}
impl Render for ReviewPanel {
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
        let Some(r) = p.review.as_ref() else {
            return div().into_any_element();
        };
        let weak = owner.downgrade();
        let serial = self.serial;
        let generation = self.generation;
        v_flex()
            .gap_4()
            .child(div().text_sm().child(description(r.setting)))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Current: {}", policy_label(r.previous))),
            )
            .child(
                RadioGroup::vertical("privacy-policy-options")
                    .gap_3()
                    .selected_index(POLICIES.iter().position(|p| *p == r.requested))
                    .children(
                        POLICIES
                            .into_iter()
                            .map(|p| Radio::new(radio_id(p)).label(policy_label(p))),
                    )
                    .on_click(move |ix, _, cx| {
                        if let Some(policy) = POLICIES.get(*ix).copied() {
                            let _ = weak.update(cx, |app, cx| {
                                app.select_privacy_policy(generation, serial, policy, cx)
                            });
                        }
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Sedge checks the current rules again before requesting the change."),
            )
            .when_some(p.local_error.clone(), |d, e| {
                d.child(div().text_sm().text_color(cx.theme().danger).child(e))
            })
            .into_any_element()
    }
}
struct ReviewFooter {
    owner: WeakEntity<Desktop>,
    generation: u64,
    serial: u64,
    _update: Subscription,
}
impl Render for ReviewFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().justify_end().gap_2();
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
        let Some(r) = p.review.as_ref() else {
            return base;
        };
        let serial = self.serial;
        let generation = self.generation;
        let cancel = owner.downgrade();
        let confirm = owner.downgrade();
        base.child(
            Button::new("cancel-privacy")
                .label("Cancel")
                .on_click(move |_, w, cx| {
                    let _ = cancel.update(cx, |app, cx| {
                        app.close_privacy_review(generation, serial, w, cx)
                    });
                }),
        )
        .child(
            Button::new("confirm-privacy")
                .primary()
                .label(format!("Set to {}", policy_label(r.requested)))
                .disabled(r.requested == r.previous || !p.valid_review(r))
                .on_click(move |_, w, cx| {
                    let _ = confirm
                        .update(cx, |app, cx| app.confirm_privacy(generation, serial, w, cx));
                }),
        )
    }
}
