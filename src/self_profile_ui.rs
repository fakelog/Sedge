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
use std::{path::PathBuf, sync::Arc};
use telegram_core::{
    Command,
    media::SelectedProfilePhoto,
    privacy::Policy,
    self_profile::{
        Birthdate, BirthdaySnapshot, Command as C, Event as E, Field, Outcome, Snapshot, Value,
    },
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
        self.flow.as_ref().is_some_and(|f| {
            matches!(
                f.phase,
                Phase::Pending
                    | Phase::BirthdayRemovalPending
                    | Phase::PhotoPending { .. }
                    | Phase::Photo { picking: true, .. }
            )
        })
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
    Birthday {
        day: Entity<InputState>,
        month: Entity<InputState>,
        year: Entity<InputState>,
        visibility: Option<Policy>,
        _changed: Vec<Subscription>,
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
            Value::Photo(_) => unreachable!("photo has a separate reviewed-image editor"),
            Value::Birthday(b) => {
                let day = cx.new(|cx| {
                    InputState::new(w, cx)
                        .default_value(b.date.map(|d| d.day.to_string()).unwrap_or_default())
                });
                let month = cx.new(|cx| {
                    InputState::new(w, cx)
                        .default_value(b.date.map(|d| d.month.to_string()).unwrap_or_default())
                });
                let year = cx.new(|cx| {
                    InputState::new(w, cx).default_value(
                        b.date
                            .and_then(|d| d.year)
                            .map(|y| y.to_string())
                            .unwrap_or_default(),
                    )
                });
                let changed = vec![
                    cx.observe(&day, |_, _, cx| cx.notify()),
                    cx.observe(&month, |_, _, cx| cx.notify()),
                    cx.observe(&year, |_, _, cx| cx.notify()),
                ];
                Self::Birthday {
                    day,
                    month,
                    year,
                    visibility: b.visibility,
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
            Self::Birthday {
                day,
                visibility: Some(_),
                ..
            } => day.update(cx, |s, cx| s.focus(w, cx)),
            Self::Birthday { .. } => {}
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
            Self::Birthday {
                day,
                month,
                year,
                visibility,
                ..
            } => {
                let visibility = (*visibility)?;
                let (day, month, year) = (day.read(cx), month.read(cx), year.read(cx));
                if day.is_composing() || month.is_composing() || year.is_composing() {
                    return None;
                }
                fn ascii_number<T: std::str::FromStr>(
                    s: &str,
                    min: usize,
                    max: usize,
                ) -> Option<T> {
                    ((min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
                        .then(|| s.parse().ok())
                        .flatten()
                }
                let day = ascii_number(day.value().as_ref(), 1, 2)?;
                let month = ascii_number(month.value().as_ref(), 1, 2)?;
                let text = year.value();
                let year = if text.is_empty() {
                    None
                } else {
                    Some(ascii_number(text.as_ref(), 4, 4)?)
                };
                Some(Value::Birthday(BirthdaySnapshot {
                    date: Some(Birthdate::new(day, month, year)?),
                    visibility: Some(visibility),
                }))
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
struct PickedPhoto {
    proof: SelectedProfilePhoto,
    preview: Arc<RenderImage>,
}
fn pick_profile_photo(path: PathBuf) -> Result<PickedPhoto, &'static str> {
    let (proof, p) = SelectedProfilePhoto::select_jpeg(&path)?;
    let mut rgba = image::RgbaImage::from_raw(p.width, p.height, p.rgba)
        .ok_or("The photo preview is invalid.")?;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(PickedPhoto {
        proof,
        preview: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
    })
}
enum Phase {
    Loading,
    Photo {
        base: Snapshot,
        selected: Option<PickedPhoto>,
        picking: bool,
        error: Option<String>,
    },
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
    ReviewingBirthdayRemoval {
        base: Snapshot,
        fields: Fields,
    },
    BirthdayRemovalPending,
    Pending,
    PhotoPending {
        preview: Arc<RenderImage>,
        dimension: u32,
    },
    Finished(Outcome),
}
fn title(field: Field) -> &'static str {
    match field {
        Field::Name => "Your name",
        Field::Bio => "Your bio",
        Field::Username => "Your username",
        Field::Photo => "Your profile photo",
        Field::Birthday => "Your birthday",
    }
}
fn birthday_visibility(policy: Option<Policy>) -> &'static str {
    match policy {
        Some(Policy::Everyone) => "Everyone",
        Some(Policy::Contacts) => "Your Telegram contacts",
        Some(Policy::Nobody) => "Nobody else",
        None => "Unknown or custom rules",
    }
}
fn birthday_label(date: Option<Birthdate>) -> String {
    let Some(date) = date else {
        return "No birthday shown".into();
    };
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let Some(month) = date
        .month
        .checked_sub(1)
        .and_then(|m| months.get(usize::from(m)))
    else {
        return "Unavailable".into();
    };
    match date.year {
        Some(year) => format!("{} {month} {year}", date.day),
        None => format!("{} {month} (year omitted)", date.day),
    }
}
fn birthdate_input(
    state: &Entity<InputState>,
    id: &'static str,
    label: &'static str,
) -> impl IntoElement {
    let input = state.clone();
    v_flex()
        .min_w_0()
        .flex_1()
        .gap_1()
        .child(div().text_sm().font_semibold().child(label))
        .on_action(move |_: &gpui_kit::component::input::Enter, w, cx| {
            if input.read(cx).focus_handle(cx).is_focused(w) && input.read(cx).is_composing() {
                input.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(Input::new(state).id(id).aria_label(label))
}
fn birthday_visibility_detail(policy: Option<Policy>, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            div()
                .id("birthday-visibility")
                .test_support()
                .role(Role::Label)
                .aria_value(birthday_visibility(policy))
                .text_sm()
                .font_semibold()
                .child(format!(
                    "Current birthday visibility: {}",
                    birthday_visibility(policy)
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Includes your year if provided. Sedge does not change this rule."),
        )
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
        Value::Birthday(b) => v_flex().child(detail("Birthday", birthday_label(b.date), cx)),
        Value::Photo(photo) => v_flex().child(detail(
            "Current main photo",
            match photo.main {
                None => "Not set",
                Some(_) if photo.sticker => "Sticker-based photo",
                Some(p) if p.animated => "Animated photo",
                Some(_) => "Static photo",
            }
            .into(),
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
fn choose_photo_button(
    generation: u64,
    serial: u64,
    selected: bool,
    picking: bool,
    cx: &mut Context<Desktop>,
) -> impl IntoElement {
    Button::new("choose-own-photo")
        .outline()
        .when(selected, |b| b.small())
        .label(if selected {
            "Choose again…"
        } else {
            "Choose JPEG…"
        })
        .accessibility_label("Choose a square JPEG profile photo")
        .disabled(picking)
        .on_click(cx.listener(move |app, _, w, cx| app.choose_own_photo(generation, serial, w, cx)))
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
                                    && base.value.valid(Some(4096))
                                || field == Field::Photo
                                    && base.bio_limit.is_none()
                                    && matches!(&base.value,Value::Photo(p) if p.main.is_none_or(|m|m.id!=0) && p.public!=Some(0))
                                || field == Field::Birthday
                                    && base.bio_limit.is_none()
                                    && matches!(&base.value,Value::Birthday(p) if p.date.is_none_or(Birthdate::valid_calendar) && (p.visibility.is_some() || p.date.is_some()))) =>
                    {
                        if let Value::Bio(text) = &base.value {
                            p.bio = Some(text.clone());
                        }
                        if field == Field::Photo {
                            flow.phase = Phase::Photo {
                                base,
                                selected: None,
                                picking: false,
                                error: None,
                            };
                            self.navigation.settings.focus(w, cx);
                        } else {
                            let fields = Fields::new(&base, w, cx);
                            if matches!(&base.value,Value::Birthday(b) if b.visibility.is_none()) {
                                self.navigation.settings.focus(w, cx);
                            }
                            flow.phase = Phase::Editing { base, fields };
                        }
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
                    && !matches!(
                        flow.phase,
                        Phase::Pending | Phase::BirthdayRemovalPending | Phase::PhotoPending { .. }
                    )
                {
                    return;
                }
                if matches!(&outcome,Outcome::Verified(v) if v.field()!=flow.field || matches!(v,Value::Photo(p) if p.sticker || p.main.is_none_or(|m|m.id==0||m.animated)) || matches!(v,Value::Birthday(p) if if matches!(flow.phase,Phase::BirthdayRemovalPending) { p.date.is_some() || p.visibility.is_some() } else { p.date.is_none_or(|d|!d.valid_calendar()) || p.visibility.is_none() }))
                {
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
    fn choose_own_photo(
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
            .filter(|f| f.serial == serial && f.field == Field::Photo)
        else {
            return;
        };
        let Phase::Photo {
            selected,
            picking,
            error,
            ..
        } = &mut flow.phase
        else {
            return;
        };
        if *picking {
            return;
        }
        *selected = None;
        *picking = true;
        *error = None;
        let epoch = self.session_id();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose your square profile JPEG".into()),
        });
        let executor = cx.background_executor().clone();
        cx.spawn_in(w, async move |view, acx| {
            let result = match picker.await {
                Ok(Ok(None)) => Ok(None),
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    let path = paths.remove(0);
                    executor
                        .spawn(async move { pick_profile_photo(path).map(Some) })
                        .await
                }
                Ok(Ok(Some(_))) => Err("Choose exactly one JPEG."),
                _ => Err("Could not open the file picker."),
            };
            let _ = view.update_in(acx, |this, w, cx| {
                if this.session_id() != epoch || !this.workspace_ready() {
                    return;
                }
                let Some(flow) = this
                    .settings
                    .view
                    .as_mut()
                    .filter(|v| v.generation == generation && v.tab == Tab::Account)
                    .and_then(|v| v.self_profile.flow.as_mut())
                    .filter(|f| f.serial == serial && f.field == Field::Photo)
                else {
                    return;
                };
                let Phase::Photo {
                    selected,
                    picking,
                    error,
                    ..
                } = &mut flow.phase
                else {
                    return;
                };
                if !*picking {
                    return;
                }
                *picking = false;
                match result {
                    Ok(photo) => *selected = photo,
                    Err(reason) => *error = Some(reason.into()),
                }
                this.navigation.settings.focus(w, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn confirm_own_photo(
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
            .filter(|f| f.serial == serial && f.field == Field::Photo)
        else {
            return;
        };
        let Phase::Photo {
            base,
            selected: Some(photo),
            picking: false,
            ..
        } = &flow.phase
        else {
            return;
        };
        let (base, proof, preview, dimension) = (
            base.clone(),
            photo.proof.clone(),
            photo.preview.clone(),
            photo.proof.dimension(),
        );
        if self.command(
            Command::Settings(SettingsCommand::SelfProfile {
                generation,
                action: C::ConfirmPhoto {
                    serial,
                    base,
                    photo: proof,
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
                .phase = Phase::PhotoPending { preview, dimension };
            cx.notify();
        }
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
    fn review_birthday_removal(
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
            .filter(|f| {
                f.serial == serial
                    && f.field == Field::Birthday
                    && matches!(&f.phase,Phase::Editing{base,..} if base.can_remove_birthday())
            })
        else {
            return;
        };
        if let Phase::Editing { base, fields } = std::mem::replace(&mut flow.phase, Phase::Loading)
        {
            flow.phase = Phase::ReviewingBirthdayRemoval { base, fields };
            self.navigation.settings.focus(w, cx);
            cx.notify();
        }
    }
    fn keep_birthday(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(flow) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Account)
            .and_then(|v| v.self_profile.flow.as_mut())
            .filter(|f| {
                f.serial == serial && matches!(f.phase, Phase::ReviewingBirthdayRemoval { .. })
            })
        else {
            return;
        };
        if let Phase::ReviewingBirthdayRemoval { base, fields } =
            std::mem::replace(&mut flow.phase, Phase::Loading)
        {
            self.navigation.settings.focus(w, cx);
            fields.focus(w, cx);
            flow.phase = Phase::Editing { base, fields };
            cx.notify();
        }
    }
    fn confirm_birthday_removal(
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
        let Some(base) = self
            .settings
            .view
            .as_ref()
            .filter(|v| v.generation == generation && v.tab == Tab::Account)
            .and_then(|v| v.self_profile.flow.as_ref())
            .filter(|f| f.serial == serial && f.field == Field::Birthday)
            .and_then(|f| match &f.phase {
                Phase::ReviewingBirthdayRemoval { base, .. } if base.can_remove_birthday() => {
                    Some(base.clone())
                }
                _ => None,
            })
        else {
            return;
        };
        if self.command(
            Command::Settings(SettingsCommand::SelfProfile {
                generation,
                action: C::ConfirmBirthdayRemoval { serial, base },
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
                .phase = Phase::BirthdayRemovalPending;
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
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn self_birthday_fixture_inputs(
        &self,
    ) -> Option<(Entity<InputState>, Entity<InputState>, Entity<InputState>)> {
        let flow = self.settings.view.as_ref()?.self_profile.flow.as_ref()?;
        let Phase::Editing {
            fields: Fields::Birthday {
                day, month, year, ..
            },
            ..
        } = &flow.phase
        else {
            return None;
        };
        Some((day.clone(), month.clone(), year.clone()))
    }
    #[cfg(all(test, feature = "ui-tests", unix))]
    pub(crate) fn own_photo_visual_fixture(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let Some(flow) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.tab == Tab::Account)
            .and_then(|v| v.self_profile.flow.as_mut())
        else {
            return Err("Open verified profile photo editor first.");
        };
        let Phase::Photo {
            selected,
            picking: false,
            ..
        } = &mut flow.phase
        else {
            return Err("No current profile photo review.");
        };
        *selected = Some(pick_profile_photo(path)?);
        cx.notify();
        Ok(())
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
            Phase::Photo {
                base,
                selected,
                picking,
                error,
            } => {
                panel = panel.child(value_labels(&base.value, cx));
                if let Some(p) = selected {
                    panel = panel.child(h_flex().items_start().gap_3()
                        .child(div().id("own-photo-preview").test_support().role(Role::Image).aria_label("Prepared profile JPEG preview")
                            .child(img(p.preview.clone()).size(rems(9.)).object_fit(ObjectFit::Contain)))
                        .child(v_flex().min_w_0().flex_1().gap_1()
                            .child(div().text_sm().font_semibold().child("Selected photo"))
                            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("{} × {} pixels",p.proof.dimension(),p.proof.dimension())))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Image metadata removed"))
                            .child(h_flex().pt_1().child(choose_photo_button(generation,serial,true,*picking,cx)))))
                        .child(div().text_sm().child("Uploads this main photo to Telegram. Photo privacy settings stay unchanged. Telegram may process it."));
                } else {
                    panel = panel.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Choose a square JPEG, 160–1280 pixels. Sedge prepares a copy without image metadata."));
                }
                if *picking {
                    panel = panel.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Waiting for the file picker…"),
                    );
                }
                if let Some(error) = error {
                    panel = panel.child(
                        div()
                            .id("own-photo-error")
                            .test_support()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(error.clone()),
                    );
                }
            }
            Phase::Editing { base, fields } => {
                panel=panel.child(div().text_sm().text_color(cx.theme().muted_foreground).child(match base.value.field(){Field::Name=>"First name is required; first and last names can each contain up to 64 characters.",Field::Username=>"Choose a public username with 5–32 letters, numbers or underscores. Checking availability does not change your account.",Field::Bio=>"Your bio is profile text. Leave it empty to remove it. Line breaks are not supported.",Field::Photo=>unreachable!("photo editor"),Field::Birthday=>if matches!(&base.value,Value::Birthday(b) if b.visibility.is_none()){ "Editing requires verified visibility. You can still remove this birthday." }else{ "Enter day and month as numbers. Year is optional (1800 or later, not in the future)." } }));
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
                    Fields::Birthday {
                        day,
                        month,
                        year,
                        visibility,
                        ..
                    } => {
                        panel = panel.child(birthday_visibility_detail(*visibility, cx));
                        if visibility.is_some() {
                            panel = panel
                                .child(
                                    h_flex()
                                        .items_start()
                                        .gap_3()
                                        .child(birthdate_input(day, "birthday-day", "Day"))
                                        .child(birthdate_input(
                                            month,
                                            "birthday-month",
                                            "Month (1–12)",
                                        )),
                                )
                                .child(birthdate_input(year, "birthday-year", "Year (optional)"));
                        } else {
                            panel = panel.child(value_labels(&base.value, cx));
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
                if let (Value::Birthday(before), Value::Birthday(after)) = (&base.value, desired) {
                    panel = panel
                        .child(birthday_visibility_detail(after.visibility, cx))
                        .child(
                            h_flex()
                                .items_start()
                                .gap_3()
                                .child(div().flex_1().min_w_0().child(detail(
                                    "Current birthday",
                                    birthday_label(before.date),
                                    cx,
                                )))
                                .child(div().flex_1().min_w_0().child(detail(
                                    "After saving",
                                    birthday_label(after.date),
                                    cx,
                                ))),
                        )
                        .child(
                            div()
                                .text_sm()
                                .child("This updates the birthday on your Telegram account."),
                        );
                } else {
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
            }
            Phase::ReviewingBirthdayRemoval { base, .. } => {
                if let Value::Birthday(b) = &base.value {
                    panel = panel
                        .child(div().text_sm().font_semibold().child("Remove your birthday from Telegram?"))
                        .child(h_flex().items_start().gap_3()
                            .child(div().flex_1().min_w_0().child(detail("Current birthday",birthday_label(b.date),cx)))
                            .child(div().flex_1().min_w_0().child(detail("After removing",birthday_label(None),cx))))
                        .child(div().text_sm().child("Current birthday visibility: ".to_owned()+birthday_visibility(b.visibility)))
                        .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Removes day, month and any year from your Telegram profile. Sedge does not change or recheck your privacy rule."));
                }
            }
            Phase::BirthdayRemovalPending => {
                panel = panel.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Waiting for Telegram to confirm and report no birthday…"),
                );
            }
            Phase::PhotoPending { preview, dimension } => {
                panel = panel.child(div().id("own-photo-preview").test_support().role(Role::Image).aria_label("Submitted profile JPEG preview")
                    .child(img(preview.clone()).size(rems(9.)).object_fit(ObjectFit::Contain)))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{} × {} pixels",dimension,dimension)))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Rechecking your profile and waiting for Telegram to confirm the photo…"));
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
                    Outcome::Verified(Value::Photo(_)) => (
                        "Telegram confirmed the upload and reports a new static main profile photo. The processed image was not independently downloaded.".into(),
                        false,
                    ),
                    Outcome::Verified(Value::Birthday(b)) if b.date.is_none() => ("Telegram accepted the removal and reports no birthday. Sedge did not request a privacy change.".into(),false),
                    Outcome::Verified(Value::Birthday(_)) => ("Telegram accepted the change; the current native birthday and visibility match.".into(),false),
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
        if !matches!(
            flow.phase,
            Phase::Pending | Phase::BirthdayRemovalPending | Phase::PhotoPending { .. }
        ) {
            let done = matches!(flow.phase, Phase::Finished(_));
            let close = Button::new("close-profile-editor")
                .label(if done { "Done" } else { "Cancel" })
                .when(done, |b| b.primary())
                .when(!done, |b| b.ghost())
                .disabled(matches!(flow.phase, Phase::Photo { picking: true, .. }))
                .on_click(
                    cx.listener(move |v, _, w, cx| v.close_self_profile(generation, serial, w, cx)),
                );
            let mut footer = h_flex().flex_wrap().justify_end().gap_2();
            if let Phase::Photo {
                selected: None,
                picking,
                ..
            } = &flow.phase
            {
                footer = footer.child(choose_photo_button(generation, serial, false, *picking, cx));
            }
            // Keep birthday returns to the editor; a second Cancel on the
            // same confirmation would duplicate that safe choice.
            if !matches!(flow.phase, Phase::ReviewingBirthdayRemoval { .. }) {
                footer = footer.child(close);
            }
            match &flow.phase {
                Phase::Photo {
                    selected, picking, ..
                } => {
                    footer = footer.child(
                        Button::new("confirm-own-photo")
                            .primary()
                            .label("Set profile photo")
                            .disabled(selected.is_none() || *picking)
                            .on_click(cx.listener(move |app, _, w, cx| {
                                app.confirm_own_photo(generation, serial, w, cx)
                            })),
                    );
                }
                Phase::Editing { base, fields } => {
                    if base.can_remove_birthday() {
                        footer = footer.child(
                            Button::new("review-birthday-removal")
                                .when(matches!(&base.value,Value::Birthday(b) if b.visibility.is_none()),|b|b.outline())
                                .when(matches!(&base.value,Value::Birthday(b) if b.visibility.is_some()),|b|b.ghost())
                                .label("Remove…")
                                .accessibility_label("Review birthday removal")
                                .on_click(cx.listener(move |v, _, w, cx| {
                                    v.review_birthday_removal(generation, serial, w, cx)
                                })),
                        );
                    }
                    if !matches!(&base.value,Value::Birthday(b) if b.visibility.is_none()) {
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
                }
                Phase::ReviewingBirthdayRemoval { .. } => {
                    footer = footer
                        .child(
                            Button::new("keep-birthday")
                                .ghost()
                                .label("Keep birthday")
                                .on_click(cx.listener(move |v, _, w, cx| {
                                    v.keep_birthday(generation, serial, w, cx)
                                })),
                        )
                        .child(
                            Button::new("confirm-birthday-removal")
                                .danger()
                                .label("Remove birthday")
                                .on_click(cx.listener(move |v, _, w, cx| {
                                    v.confirm_birthday_removal(generation, serial, w, cx)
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
                                .label(if flow.field == Field::Birthday {
                                    "Save birthday"
                                } else {
                                    "Save to Telegram"
                                })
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
