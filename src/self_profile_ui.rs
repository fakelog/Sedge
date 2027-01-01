//! An account-local editor with a deliberate before/after review.
use super::{Desktop, Tab, detail};
use gpui_kit::{
    component::{
        button::*,
        input::{Input, InputState, Textarea, TextareaState},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    self_profile::{Command as C, Event as E, Field, Outcome, Snapshot, Value},
    settings::SettingsCommand,
};

#[derive(Default)]
pub(super) struct ProfileUi {
    sequence: u64,
    flow: Option<Flow>,
    pub(super) bio: Option<String>,
    pub(super) requires_refresh: bool,
}
impl ProfileUi {
    pub(super) fn serial(&self) -> Option<u64> {
        self.flow.as_ref().map(|f| f.serial)
    }
    pub(super) fn active(&self) -> bool {
        self.flow.is_some()
    }
    pub(super) fn pending(&self) -> bool {
        self.flow
            .as_ref()
            .is_some_and(|f| matches!(f.phase, Phase::Pending))
    }
}
struct Flow {
    serial: u64,
    field: Field,
    phase: Phase,
    check_error: Option<String>,
}
enum Fields {
    Username {
        input: Entity<InputState>,
        _changed: Subscription,
    },
    Name {
        first: Entity<InputState>,
        last: Entity<InputState>,
        _changed: Vec<Subscription>,
    },
    Bio {
        input: Entity<TextareaState>,
        _changed: Subscription,
    },
}
impl Fields {
    fn new(base: &Snapshot, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let fields = match &base.value {
            Value::Name { first, last } => {
                let first = cx.new(|cx| InputState::new(w, cx).default_value(first.clone()));
                let last = cx.new(|cx| InputState::new(w, cx).default_value(last.clone()));
                let changed = vec![
                    cx.observe(&first, |_, _, cx| cx.notify()),
                    cx.observe(&last, |_, _, cx| cx.notify()),
                ];
                Self::Name {
                    first,
                    last,
                    _changed: changed,
                }
            }
            Value::Username(text) => {
                let input = cx.new(|cx| InputState::new(w, cx).default_value(text.clone()));
                let changed = cx.observe(&input, |_, _, cx| cx.notify());
                Self::Username {
                    input,
                    _changed: changed,
                }
            }
            Value::Bio(text) => {
                let input = cx.new(|cx| {
                    TextareaState::new(w, cx)
                        .auto_grow(2, 4)
                        .submit_on_enter(true)
                });
                input.update(cx, |s, cx| s.set_value(text.clone(), w, cx));
                let changed = cx.observe(&input, |_, _, cx| cx.notify());
                Self::Bio {
                    input,
                    _changed: changed,
                }
            }
        };
        fields.focus(w, cx);
        fields
    }
    fn focus(&self, w: &mut Window, cx: &mut Context<Desktop>) {
        match self {
            Self::Name { first, .. } => first.update(cx, |s, cx| s.focus(w, cx)),
            Self::Username { input, .. } => input.update(cx, |s, cx| s.focus(w, cx)),
            Self::Bio { input, .. } => input.update(cx, |s, cx| s.focus(w, cx)),
        }
    }
    fn value(&self, cx: &App) -> Option<Value> {
        match self {
            Self::Name { first, last, .. } => {
                let first = first.read(cx);
                let last = last.read(cx);
                if first.is_composing() || last.is_composing() {
                    return None;
                }
                Some(Value::Name {
                    first: first.value().to_string(),
                    last: last.value().to_string(),
                })
            }
            Self::Username { input, .. } => {
                let s = input.read(cx);
                (!s.is_composing()).then(|| Value::Username(s.value().to_string()))
            }
            Self::Bio { input, .. } => {
                let s = input.read(cx);
                (!s.is_composing()).then(|| Value::Bio(s.value().to_string()))
            }
        }
    }
}
enum Phase {
    Loading,
    Editing {
        base: Snapshot,
        fields: Fields,
    },
    CheckingUsername {
        base: Snapshot,
        fields: Fields,
        desired: Value,
    },
    Reviewing {
        base: Snapshot,
        fields: Fields,
        desired: Value,
    },
    Pending,
    Finished(Outcome),
}
fn title(field: Field) -> &'static str {
    match field {
        Field::Name => "Your name",
        Field::Bio => "Your bio",
        Field::Username => "Your username",
    }
}
fn value_labels(value: &Value, cx: &App) -> impl IntoElement {
    let content = match value {
        Value::Name { first, last } => h_flex()
            .items_start()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(detail("First name", first.clone(), cx)),
            )
            .child(div().flex_1().min_w_0().child(detail(
                "Last name",
                if last.is_empty() {
                    "Not set".into()
                } else {
                    last.clone()
                },
                cx,
            ))),
        Value::Username(s) => v_flex().child(detail(
            "Username",
            if s.is_empty() {
                "Not set".into()
            } else {
                format!("@{s}")
            },
            cx,
        )),
        Value::Bio(text) => v_flex().child(detail(
            "Bio",
            if text.is_empty() {
                "Not set".into()
            } else {
                text.clone()
            },
            cx,
        )),
    };
    content
}
fn edit_field(
    state: &Entity<InputState>,
    id: &'static str,
    label: &'static str,
    cx: &App,
) -> impl IntoElement {
    let input = state.clone();
    v_flex()
        .w_full()
        .gap_1()
        .child(div().text_sm().font_semibold().child(label))
        .on_action(move |_: &gpui_kit::component::input::Enter, w, cx| {
            // A marked IME composition may commit; Enter never reviews or saves.
            if input.read(cx).focus_handle(cx).is_focused(w) && input.read(cx).is_composing() {
                input.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(Input::new(state).id(id).aria_label(label))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{} characters",
                    state.read(cx).value().chars().count()
                )),
        )
}
impl Desktop {
    pub(super) fn profile_media_busy(&self) -> bool {
        self.voice_recorder.active_work()
            || self.text_delivery.schedule_edit_native_write_pending()
            || self.attachments.active_transfers()
            || self.exports.busy()
    }
    pub(super) fn begin_self_profile(
        &mut self,
        generation: u64,
        field: Field,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.profile_media_busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.generation == generation
                && v.tab == Tab::Account
                && !v.busy()
                && !v.self_profile.requires_refresh
                && v.reviewing.is_none()
                && v.profile.as_ref().is_some_and(Result::is_ok)
        }) else {
            return;
        };
        let Some(serial) = v.self_profile.sequence.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::Settings(SettingsCommand::SelfProfile {
                generation,
                action: C::Begin { serial, field },
            }),
            cx,
        ) {
            return;
        }
        let p = &mut self.settings.view.as_mut().unwrap().self_profile;
        p.sequence = serial;
        p.flow = Some(Flow {
            serial,
            field,
            phase: Phase::Loading,
            check_error: None,
        });
        self.navigation.settings.focus(w, cx);
        cx.notify();
    }
    pub(super) fn receive_self_profile(
        &mut self,
        generation: u64,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready() {
            return;
        }
        let Some(p) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Account)
            .map(|v| &mut v.self_profile)
        else {
            return;
        };
        let Some(flow) = p.flow.as_mut() else {
            return;
        };
        match event {
            E::Ready {
                serial,
                field,
                result,
            } if serial == flow.serial
                && field == flow.field
                && matches!(flow.phase, Phase::Loading) =>
            {
                match result {
                    Ok(base)
                        if (1..(1i64 << 53)).contains(&base.owner)
                            && base.value.field() == field
                            && (field == Field::Name
                                && base.bio_limit.is_none()
                                && base.value.valid(None)
                                || field == Field::Username
                                    && base.bio_limit.is_none()
                                    && matches!(&base.value, Value::Username(s) if s.is_empty() || base.value.valid(None))
                                || field == Field::Bio
                                    && base.bio_limit.is_some_and(|n| (1..=4096).contains(&n))
                                    && base.value.valid(Some(4096))) =>
                    {
                        if let Value::Bio(text) = &base.value {
                            p.bio = Some(text.clone());
                        }
                        let fields = Fields::new(&base, w, cx);
                        flow.phase = Phase::Editing { base, fields };
                    }
                    Err(reason) => flow.phase = Phase::Finished(Outcome::Rejected(reason)),
                    _ => {
                        flow.phase = Phase::Finished(Outcome::Rejected(
                            "The current profile could not be verified.".into(),
                        ))
                    }
                }
            }
            E::UsernameChecked {
                serial,
                candidate,
                result,
            } if serial == flow.serial && flow.field == Field::Username => {
                if !matches!(&flow.phase, Phase::CheckingUsername {desired: Value::Username(s), ..} if *s == candidate)
                {
                    return;
                }
                let Phase::CheckingUsername {
                    base,
                    fields,
                    desired,
                } = std::mem::replace(&mut flow.phase, Phase::Loading)
                else {
                    unreachable!()
                };
                if result.is_ok() && fields.value(cx).as_ref() == Some(&desired) {
                    flow.phase = Phase::Reviewing {
                        base,
                        fields,
                        desired,
                    };
                    self.navigation.settings.focus(w, cx);
                } else {
                    flow.check_error = result.err();
                    fields.focus(w, cx);
                    flow.phase = Phase::Editing { base, fields };
                }
            }
            E::Settled {
                serial,
                mut outcome,
            } if serial == flow.serial => {
                if matches!(&outcome, Outcome::Verified(_) | Outcome::Unverified(_))
                    && !matches!(flow.phase, Phase::Pending)
                {
                    return;
                }
                if matches!(&outcome,Outcome::Verified(v) if v.field()!=flow.field) {
                    outcome = Outcome::Unverified(
                        "The updated profile field could not be verified. Refresh account details."
                            .into(),
                    );
                }
                if matches!(&outcome, Outcome::Unverified(_)) {
                    p.requires_refresh = true;
                }
                if let Outcome::Verified(Value::Bio(text)) = &outcome {
                    p.bio = Some(text.clone());
                }
                if flow.field == Field::Bio && matches!(outcome, Outcome::Unverified(_)) {
                    p.bio = None;
                }
                flow.phase = Phase::Finished(outcome);
                self.navigation.settings.focus(w, cx);
            }
            _ => return,
        }
        cx.notify();
    }
    fn review_self_profile(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.profile_media_busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(flow) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Account)
            .and_then(|v| v.self_profile.flow.as_mut())
            .filter(|f| f.serial == serial)
        else {
            return;
        };
        let Phase::Editing { base, fields } = &flow.phase else {
            return;
        };
        let Some(desired) = fields.value(cx).filter(|v| base.accepts(v)) else {
            return;
        };
        if let Value::Username(candidate) = &desired {
            let action = C::CheckUsername {
                serial,
                base: base.clone(),
                candidate: candidate.clone(),
            };
            if !self.command(
                Command::Settings(SettingsCommand::SelfProfile { generation, action }),
                cx,
            ) {
                return;
            }
            let flow = self
                .settings
                .view
                .as_mut()
                .unwrap()
                .self_profile
                .flow
                .as_mut()
                .unwrap();
            if let Phase::Editing { base, fields } =
                std::mem::replace(&mut flow.phase, Phase::Loading)
            {
                flow.check_error = None;
                flow.phase = Phase::CheckingUsername {
                    base,
                    fields,
                    desired,
                };
                self.navigation.settings.focus(w, cx);
                cx.notify();
            }
            return;
        }
        if let Phase::Editing { base, fields } = std::mem::replace(&mut flow.phase, Phase::Loading)
        {
            flow.phase = Phase::Reviewing {
                base,
                fields,
                desired,
            };
        }
        self.navigation.settings.focus(w, cx);
        cx.notify();
    }
    fn revise_self_profile(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.profile_media_busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(flow) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Account)
            .and_then(|v| v.self_profile.flow.as_mut())
            .filter(|f| f.serial == serial && matches!(f.phase, Phase::Reviewing { .. }))
        else {
            return;
        };
        if let Phase::Reviewing { base, fields, .. } =
            std::mem::replace(&mut flow.phase, Phase::Loading)
        {
            fields.focus(w, cx);
            flow.phase = Phase::Editing { base, fields };
            cx.notify();
        }
    }
    fn confirm_self_profile(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.contact_management.busy()
            || self.block_user.busy()
            || self.profile_media_busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(flow) = self
            .settings
            .view
            .as_ref()
            .filter(|v| v.generation == generation && v.tab == Tab::Account)
            .and_then(|v| v.self_profile.flow.as_ref())
            .filter(|f| f.serial == serial)
        else {
            return;
        };
        let Phase::Reviewing {
            base,
            fields,
            desired,
        } = &flow.phase
        else {
            return;
        };
        if fields.value(cx).as_ref() != Some(desired) || !base.accepts(desired) {
            return;
        }
        let (base, desired) = (base.clone(), desired.clone());
        if self.command(
            Command::Settings(SettingsCommand::SelfProfile {
                generation,
                action: C::Confirm {
                    serial,
                    base,
                    desired,
                },
            }),
            cx,
        ) {
            self.settings
                .view
                .as_mut()
                .unwrap()
                .self_profile
                .flow
                .as_mut()
                .unwrap()
                .phase = Phase::Pending;
            cx.notify();
        }
    }
    pub(super) fn close_self_profile(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.generation == generation
                && v.tab == Tab::Account
                && !v.self_profile.pending()
                && v.self_profile.serial() == Some(serial)
        }) else {
            return;
        };
        let Some(flow) = v.self_profile.flow.as_ref() else {
            return;
        };
        if !matches!(flow.phase, Phase::Finished(_))
            && !self.command(
                Command::Settings(SettingsCommand::SelfProfile {
                    generation,
                    action: C::Cancel { serial },
                }),
                cx,
            )
        {
            return;
        }
        self.settings.view.as_mut().unwrap().self_profile.flow = None;
        self.navigation.settings.focus(w, cx);
        cx.notify();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn self_profile_name_fixture_input(&self) -> Option<Entity<InputState>> {
        let flow = self.settings.view.as_ref()?.self_profile.flow.as_ref()?;
        match &flow.phase {
            Phase::Editing {
                fields: Fields::Name { first, .. },
                ..
            } => Some(first.clone()),
            _ => None,
        }
    }
    pub(super) fn self_profile_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let flow = v.self_profile.flow.as_ref().unwrap();
        let generation = v.generation;
        let serial = flow.serial;
        let mut panel = v_flex()
            .gap_4()
            .child(div().text_xl().font_semibold().child(title(flow.field)));
        match &flow.phase {
            Phase::Loading => {
                panel = panel.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Checking your current Telegram profile…"),
                );
            }
            Phase::Editing { base, fields } => {
                panel=panel.child(div().text_sm().text_color(cx.theme().muted_foreground).child(match base.value.field(){Field::Name=>"First name is required; first and last names can each contain up to 64 characters.",Field::Username=>"Choose a public username with 5–32 letters, numbers or underscores. Checking availability does not change your account.",Field::Bio=>"Your bio is profile text. Leave it empty to remove it. Line breaks are not supported."}));
                match fields {
                    Fields::Name { first, last, .. } => {
                        panel = panel
                            .child(edit_field(first, "profile-first-name", "First name", cx))
                            .child(edit_field(
                                last,
                                "profile-last-name",
                                "Last name (optional)",
                                cx,
                            ));
                    }
                    Fields::Username { input, .. } => {
                        panel = panel.child(edit_field(input, "profile-username", "Username", cx));
                        if let Some(reason) = &flow.check_error {
                            panel = panel.child(div().text_sm().child(reason.clone()));
                        }
                    }
                    Fields::Bio { input, .. } => {
                        let editor = input.clone();
                        panel = panel.child(
                            v_flex()
                                .gap_1()
                                .child(div().text_sm().font_semibold().child("Bio"))
                                .child(
                                    div()
                                        .id("profile-bio")
                                        .test_support()
                                        .w_full()
                                        .min_w_0()
                                        .on_action(
                                            move |_: &gpui_kit::component::input::Enter, w, cx| {
                                                if editor.read(cx).focus_handle(cx).is_focused(w)
                                                    && editor.read(cx).is_composing()
                                                {
                                                    editor.update(cx, |s, cx| s.unmark_text(w, cx));
                                                }
                                            },
                                        )
                                        .child(
                                            Textarea::new(input).aria_label("Bio. No line breaks."),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{} / {} characters",
                                            input.read(cx).value().chars().count(),
                                            base.bio_limit.unwrap_or(0)
                                        )),
                                ),
                        );
                    }
                }
            }
            Phase::CheckingUsername { desired, .. } => {
                panel = panel
                    .child(
                        div()
                            .text_sm()
                            .child("Checking availability with Telegram…"),
                    )
                    .child(value_labels(desired, cx));
            }
            Phase::Reviewing { base, desired, .. } => {
                panel = panel
                    .child(div().text_sm().child(
                        "This changes your Telegram account, not just Sedge on this device.",
                    ))
                    .child(div().text_sm().font_semibold().child("Currently"))
                    .child(value_labels(&base.value, cx))
                    .child(
                        div()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .pt_3()
                            .text_sm()
                            .font_semibold()
                            .child("After saving"),
                    )
                    .child(value_labels(desired, cx));
            }
            Phase::Pending => {
                panel = panel.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Rechecking your profile and waiting for Telegram’s confirmation…"),
                );
            }
            Phase::Finished(result) => {
                let (text, error) = match result {
                    Outcome::Verified(_) => (
                        "Telegram accepted the change and its current profile matches.".into(),
                        false,
                    ),
                    Outcome::Rejected(reason) | Outcome::Unverified(reason) => {
                        (reason.clone(), true)
                    }
                };
                panel = panel.child(
                    div()
                        .id("profile-change-result")
                        .test_support()
                        .text_sm()
                        .text_color(if error {
                            cx.theme().danger
                        } else {
                            cx.theme().foreground
                        })
                        .child(text),
                );
            }
        }
        if !matches!(flow.phase, Phase::Pending) {
            let done = matches!(flow.phase, Phase::Finished(_));
            let close = Button::new("close-profile-editor")
                .label(if done { "Done" } else { "Cancel" })
                .when(done, |b| b.primary())
                .when(!done, |b| b.ghost())
                .on_click(
                    cx.listener(move |v, _, w, cx| v.close_self_profile(generation, serial, w, cx)),
                );
            let mut footer = h_flex().flex_wrap().justify_end().gap_2().child(close);
            match &flow.phase {
                Phase::Editing { base, fields } => {
                    let can_review = fields.value(cx).is_some_and(|value| base.accepts(&value));
                    footer = footer.child(
                        Button::new("review-profile-change")
                            .primary()
                            .label(if flow.field == Field::Username {
                                "Check availability"
                            } else {
                                "Review change"
                            })
                            .disabled(!can_review)
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.review_self_profile(generation, serial, w, cx)
                            })),
                    );
                }
                Phase::Reviewing { .. } => {
                    footer = footer
                        .child(
                            Button::new("revise-profile-change")
                                .ghost()
                                .label("Edit again")
                                .on_click(cx.listener(move |v, _, w, cx| {
                                    v.revise_self_profile(generation, serial, w, cx)
                                })),
                        )
                        .child(
                            Button::new("confirm-profile-change")
                                .primary()
                                .label("Save to Telegram")
                                .on_click(cx.listener(move |v, _, w, cx| {
                                    v.confirm_self_profile(generation, serial, w, cx)
                                })),
                        );
                }
                _ => {}
            }
            panel = panel.child(footer);
        }
        panel.into_any_element()
    }
}
