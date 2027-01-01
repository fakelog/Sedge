use crate::{desktop::Desktop, profile};
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        form::{Field, Form},
        input::{Input, InputContentType, InputState},
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use qrcode::{Color, QrCode};
#[cfg(not(test))]
use std::env;
use std::{path::PathBuf, rc::Rc};
use telegram_core::{AuthStage, Command, DcMode, SessionStorage};

pub(crate) struct Account {
    pub dc: DcMode,
    pub(crate) profile_base: Result<PathBuf, String>,
    pub api_id: Entity<InputState>,
    pub api_hash: Entity<InputState>,
    pub phone: Entity<InputState>,
    pub code: Entity<InputState>,
    pub password: Entity<InputState>,
    pub email: Entity<InputState>,
    pub email_code: Entity<InputState>,
    pub first_name: Entity<InputState>,
    pub last_name: Entity<InputState>,
    pub profile: u16,
    pub profiles: Vec<u16>,
    pub fresh_profile: bool,
    pub profile_selection: Option<telegram_core::LocalProfileSelection>,
    pub restart_required: bool,
    pub storage_warning: Option<String>,
    pub storage: Option<SessionStorage>,
    pub registration_generation: Option<u64>,
    pub accept_terms: bool,
    pub confirm_min_age: bool,
    pub disable_notification: bool,
    pub signout_pending: bool,
    pub signed_out: bool,
    pub signout_error: Option<String>,
    qr: Option<Rc<QrCode>>,
}
#[cfg(not(test))]
pub(crate) fn account_path(mode: DcMode) -> Result<PathBuf, String> {
    let xdg = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let path = xdg
        .or_else(|| home.map(|p| p.join(".local/share")))
        .ok_or_else(|| "Set an absolute XDG_DATA_HOME to store this session.".to_owned())?
        .join(mode.base_name());
    // Validate both lanes before profile-picker directory discovery. Never
    // enumerate a symlink target or a profile nested inside another account.
    telegram_core::validate_local_profile_parent(&path, mode)?;
    Ok(path)
}
pub(crate) fn valid_app(id: i32, hash: &str) -> bool {
    id > 0 && hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn valid_email(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.chars().count() <= 320
        && value.contains('@')
        && !value.chars().any(char::is_control)
}
pub(crate) fn valid_email_code(value: &str, length: i32) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.chars().count() <= 128
        && !value.chars().any(char::is_control)
        && (length <= 0 || usize::try_from(length).ok() == Some(value.chars().count()))
}
fn valid_names(first: &str, last: &str) -> bool {
    let first = first.trim();
    let last = last.trim();
    !first.is_empty()
        && first.chars().count() <= 64
        && last.chars().count() <= 64
        && !first.chars().any(char::is_control)
        && !last.chars().any(char::is_control)
}

fn credential_defaults(
    mode: DcMode,
    mut lookup: impl FnMut(&str) -> Option<String>,
) -> (String, String) {
    let (id, hash) = match mode {
        DcMode::Production => ("TELEGRAM_API_ID", "TELEGRAM_API_HASH"),
        DcMode::Test => ("TELEGRAM_TEST_API_ID", "TELEGRAM_TEST_API_HASH"),
    };
    (
        lookup(id).unwrap_or_default(),
        lookup(hash).unwrap_or_default(),
    )
}
impl Account {
    pub fn new(w: &mut Window, cx: &mut Context<Desktop>, dc: DcMode) -> Self {
        #[cfg(not(test))]
        let (initial_id, initial_hash) = credential_defaults(dc, |name| env::var(name).ok());
        #[cfg(test)]
        let (initial_id, initial_hash) = credential_defaults(dc, |_| None);
        let api_id = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("API ID")
                .default_value(initial_id)
        });
        let api_hash = cx.new(|cx| {
            InputState::new(w, cx)
                .masked(true)
                .placeholder("API hash")
                .default_value(initial_hash)
        });
        let phone = cx.new(|cx| InputState::new(w, cx).placeholder("+ and country code"));
        let code = cx.new(|cx| {
            InputState::new(w, cx)
                .masked(true)
                .placeholder("Login code")
        });
        let password = cx.new(|cx| {
            InputState::new(w, cx)
                .masked(true)
                .placeholder("Two-step verification password")
        });
        let email = cx.new(|cx| InputState::new(w, cx).placeholder("name@example.com"));
        let email_code = cx.new(|cx| {
            InputState::new(w, cx)
                .masked(true)
                .placeholder("Email code")
        });
        let first_name = cx.new(|cx| InputState::new(w, cx).placeholder("First name"));
        let last_name = cx.new(|cx| InputState::new(w, cx).placeholder("Last name"));
        #[cfg(not(test))]
        let profile_base = account_path(dc);
        #[cfg(test)]
        let profile_base: Result<PathBuf, String> =
            Ok(PathBuf::from("/__sedge_fixture_profile_base_never_open__").join(dc.base_name()));
        #[cfg(not(test))]
        let profiles = profile_base
            .as_ref()
            .ok()
            .map(|p| profile::existing(p, dc))
            .unwrap_or_else(|| vec![0]);
        #[cfg(test)]
        let profiles = vec![0];
        Self {
            dc,
            profile_base,
            api_id,
            api_hash,
            phone,
            code,
            password,
            email,
            email_code,
            first_name,
            last_name,
            profile: 0,
            profiles,
            fresh_profile: false,
            profile_selection: None,
            restart_required: false,
            storage_warning: None,
            storage: None,
            registration_generation: None,
            accept_terms: false,
            confirm_min_age: false,
            disable_notification: false,
            signout_pending: false,
            signed_out: false,
            signout_error: None,
            qr: None,
        }
    }
    pub fn clear_login(&mut self, w: &mut Window, cx: &mut Context<Desktop>) {
        for field in [
            &self.phone,
            &self.code,
            &self.password,
            &self.email,
            &self.email_code,
            &self.first_name,
            &self.last_name,
        ] {
            field.update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.reset_registration(None);
    }

    pub fn reset_registration(&mut self, generation: Option<u64>) {
        self.registration_generation = generation;
        self.accept_terms = false;
        self.confirm_min_age = false;
        self.disable_notification = false;
    }

    pub fn selected_path(&self) -> Result<PathBuf, String> {
        self.profile_base
            .as_ref()
            .map(|base| profile::path(base, self.profile, self.dc))
            .map_err(Clone::clone)
    }

    pub(crate) fn set_qr(&mut self, stage: &AuthStage) {
        self.qr = if let AuthStage::OtherDevice { link } = stage {
            QrCode::new(link.as_bytes()).ok().map(Rc::new)
        } else {
            None
        }
    }
}
impl Desktop {
    pub(crate) fn account_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let (heading, description) = if self.account.restart_required {
            (
                "Restart required",
                "The previous native session did not confirm closure. Close Sedge and reopen it before accessing any local profile.",
            )
        } else if self.account.signout_pending {
            (
                "Signing out",
                "Waiting for Telegram to close this local session…",
            )
        } else {
            match &self.stage {
                None => (
                    "Welcome to Sedge",
                    "Sedge is an unofficial Telegram client. Use your application’s API ID and hash to connect. Session files are stored on this computer.",
                ),
                Some(AuthStage::Connecting) => ("Opening your session", "Waiting for Telegram…"),
                Some(AuthStage::PhoneNumber) => (
                    "Sign in to Telegram",
                    "Enter your phone number with its country code.",
                ),
                Some(AuthStage::EmailAddress) => (
                    "Set your login email",
                    "Telegram requires an email address for this sign-in.",
                ),
                Some(AuthStage::EmailCode { .. }) => (
                    "Check your email",
                    "Enter the code Telegram sent to your email.",
                ),
                Some(AuthStage::Registration { .. }) => (
                    "Create a Telegram account",
                    "Review Telegram’s terms of service and confirm the applicable minimum age before creating an account.",
                ),
                Some(AuthStage::SigningOut) => (
                    "Signing out",
                    "Waiting for Telegram to finish closing this session.",
                ),
                Some(AuthStage::Code) => (
                    "Enter your login code",
                    "Use the code Telegram sent you. Never share it with anyone.",
                ),
                Some(AuthStage::Password { .. }) => (
                    "Two-step verification",
                    "Enter your Telegram password to finish signing in.",
                ),
                Some(AuthStage::OtherDevice { .. }) => (
                    "Scan with Telegram",
                    "On your phone, open Settings → Devices → Link Desktop Device. Scan this code to approve this session.",
                ),
                Some(AuthStage::Unsupported(_)) => (
                    "Another sign-in step is required",
                    "This version cannot complete the requested step.",
                ),
                Some(AuthStage::Closed) if self.account.signed_out => (
                    "Signed out",
                    "Telegram confirmed sign-out from this local session. Your other devices were not evaluated.",
                ),
                Some(AuthStage::Closed) if self.account.signout_error.is_some() => (
                    "Session closed",
                    "Sign-out was not confirmed. Check the session in Telegram before relying on it.",
                ),
                Some(AuthStage::Closed) => (
                    "Session closed",
                    "You can reconnect to the account stored on this computer.",
                ),
                Some(AuthStage::Ready) => unreachable!(),
            }
        };
        let field = |name: &'static str, input: Input| {
            Field::new()
                .label(name)
                .child(input.aria_label(name).disabled(self.auth_pending))
        };
        let form = if self.account.restart_required {
            div().into_any_element()
        } else if self.account.signout_pending {
            v_flex().gap_3()
                .when(!self.account.signed_out,|v|v.child(div().text_sm().text_color(cx.theme().muted_foreground).child("If you close the session before confirmation, you will need to verify it separately in Telegram."))
                .child(self.close_session(cx)))
                .into_any_element()
        } else {
            match &self.stage {
                None => {
                    let id = self.account.api_id.read(cx).value();
                    let hash = self.account.api_hash.read(cx).value();
                    let valid = valid_app(id.trim().parse().unwrap_or(0), hash.trim());
                    Form::new().child(Field::new().child(self.profile_picker(cx)))
                    .when(self.account.storage_warning.is_some(),|form| form.child(Field::new().child(self.storage_warning(cx))))
                    .child(field("API ID", Input::new(&self.account.api_id)))
                    .child(field("API hash",Input::new(&self.account.api_hash).content_type(InputContentType::Password))
                        .description("Available at my.telegram.org under API development tools. The hash is 32 hexadecimal characters."))
                    .footer(self.account_submit("Open session",valid,cx)).into_any_element()
                }
                Some(AuthStage::PhoneNumber) => Form::new()
                    .child(field(
                        "Phone number",
                        Input::new(&self.account.phone)
                            .content_type(InputContentType::TelephoneNumber),
                    ))
                    .footer(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(self.account_submit(
                                "Continue",
                                !self.account.phone.read(cx).value().trim().is_empty(),
                                cx,
                            ))
                            .child(
                                Button::new("request-qr")
                                    .ghost()
                                    .label("Use QR code")
                                    .disabled(self.auth_pending)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.command(Command::RequestQr, cx) {
                                            this.auth_pending = true;
                                            this.error = None;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .into_any_element(),
                Some(AuthStage::EmailAddress) => Form::new()
                    .child(field(
                        "Email address",
                        Input::new(&self.account.email)
                            .content_type(InputContentType::EmailAddress),
                    ))
                    .footer(self.account_submit(
                        "Continue",
                        valid_email(self.account.email.read(cx).value().as_ref()),
                        cx,
                    ))
                    .into_any_element(),
                Some(AuthStage::EmailCode { pattern, length }) => Form::new()
                    .when(!pattern.is_empty(), |v| {
                        v.child(
                            Field::new().child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("Sent to {pattern}")),
                            ),
                        )
                    })
                    .child(
                        field(
                            "Email code",
                            Input::new(&self.account.email_code)
                                .content_type(InputContentType::OneTimeCode),
                        )
                        .when(*length > 0, |f| {
                            f.description(format!("Enter the {length}-character code."))
                        }),
                    )
                    .footer(self.account_submit(
                        "Verify email",
                        valid_email_code(
                            self.account.email_code.read(cx).value().as_ref(),
                            *length,
                        ),
                        cx,
                    ))
                    .into_any_element(),
                Some(AuthStage::Registration {
                    generation,
                    terms,
                    min_age,
                    show_popup,
                }) => self.registration_form(*generation, terms, *min_age, *show_popup, cx),
                Some(AuthStage::Code) => Form::new()
                    .child(field(
                        "Login code",
                        Input::new(&self.account.code).content_type(InputContentType::OneTimeCode),
                    ))
                    .footer(self.account_submit(
                        "Verify code",
                        !self.account.code.read(cx).value().trim().is_empty(),
                        cx,
                    ))
                    .into_any_element(),
                Some(AuthStage::Password { hint }) => Form::new()
                    .child(
                        field(
                            "Password",
                            Input::new(&self.account.password)
                                .content_type(InputContentType::Password),
                        )
                        .when(!hint.is_empty(), |f| f.description(format!("Hint: {hint}"))),
                    )
                    .footer(self.account_submit(
                        "Sign in",
                        !self.account.password.read(cx).value().is_empty(),
                        cx,
                    ))
                    .into_any_element(),
                Some(AuthStage::OtherDevice { .. }) => v_flex()
                    .gap_3()
                    .when_some(self.account.qr.clone(), |v, code| v.child(qr_image(code)))
                    .when(self.account.qr.is_none(), |v| {
                        v.child(
                        "This sign-in code cannot be displayed. Close this session and try again.",
                    )
                    })
                    .child(self.close_session(cx))
                    .into_any_element(),
                Some(AuthStage::Unsupported(reason)) => v_flex()
                    .gap_3()
                    .child(reason.clone())
                    .child(self.close_session(cx))
                    .into_any_element(),
                Some(AuthStage::Connecting) if self.commands.is_some() => {
                    self.close_session(cx).into_any_element()
                }
                Some(AuthStage::Closed) => Button::new("reconnect")
                    .label(if self.account.signed_out {
                        "Sign in again"
                    } else {
                        "Reconnect"
                    })
                    .primary()
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.stage = None;
                        this.error = None;
                        this.auth_pending = false;
                        this.account.signed_out = false;
                        this.account.signout_error = None;
                        this.account.api_hash.update(cx, |s, cx| s.focus(w, cx));
                        cx.notify();
                    }))
                    .into_any_element(),
                Some(AuthStage::SigningOut) => self.close_session(cx).into_any_element(),
                _ => div().into_any_element(),
            }
        };
        let content = v_flex()
            .w_full()
            .max_w(rems(28.))
            .gap_6()
            .child(crate::theme::mark(px(44.), cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_xl().font_semibold().child(heading))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(description),
                    ),
            )
            .when(self.account.dc == DcMode::Test, |v| {
                v.child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Only use authorized test credentials and test identities. This session has separate local storage and never opens your production profile."))
            })
            .child(form)
            .when_some(
                self.account
                    .signout_error
                    .clone()
                    .or_else(|| self.error.clone()),
                |v, error| v.child(div().text_sm().text_color(cx.theme().danger).child(error)),
            );
        // The form itself scrolls on small displays. No button is fixed offscreen.
        div()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .min_h_full()
                    .w_full()
                    .p_6()
                    .items_center()
                    .justify_center()
                    .child(content),
            )
            .into_any_element()
    }

    fn profile_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.account.profile;
        let mut profiles = self.account.profiles.clone();
        if !profiles.contains(&active) {
            profiles.push(active);
            profiles.sort_unstable();
        }
        let owner = cx.weak_entity();
        v_flex().gap_1()
            .child(div().text_sm().font_semibold().child("Local profile"))
            .child(Button::new("choose-profile").label(profile::label(active))
                .icon(IconName::ChevronDown).max_w_full()
                .accessibility_label(format!("Local profile: {}",profile::label(active)))
                .dropdown_menu(move |mut menu,_,_| {
                    for &profile in &profiles {
                        let owner=owner.clone();
                        menu=menu.item(PopupMenuItem::new(profile::label(profile))
                            .checked(profile==active).on_click(move |_,_,cx|{
                                let _=owner.update(cx,|view,cx|view.select_profile(profile,false,cx));
                            }));
                    }
                    let owner=owner.clone();
                    menu.item(PopupMenuItem::separator())
                        .item(PopupMenuItem::new("Use a new separate profile").on_click(move |_,_,cx|{
                            let _=owner.update(cx,|view,cx|view.choose_separate_profile(cx));
                        }))
                }))
            .when(self.account.fresh_profile,|v|v.child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("A separate profile will be created only when you open the session. Existing profiles are left untouched.")))
    }

    pub(crate) fn select_profile(&mut self, id: u16, fresh: bool, cx: &mut Context<Self>) {
        if self.stage.is_some()
            || self.commands.is_some()
            || self.auth_pending
            || self.account.restart_required
        {
            return;
        }
        let selected = self.account.profile_base.clone().and_then(|base| {
            telegram_core::select_local_profile(
                &profile::path(&base, id, self.account.dc),
                self.account.dc,
                fresh,
            )
        });
        let selected = match selected {
            Ok(choice) => choice,
            Err(e) => {
                self.account.storage_warning = Some(e);
                cx.notify();
                return;
            }
        };
        self.account.profile_selection = Some(selected);
        self.account.profile = id;
        self.account.fresh_profile = fresh;
        self.account.storage_warning = None;
        self.error = None;
        cx.notify();
    }
    pub(crate) fn choose_separate_profile(&mut self, cx: &mut Context<Self>) {
        if self.stage.is_some()
            || self.commands.is_some()
            || self.auth_pending
            || self.account.restart_required
        {
            return;
        }
        match self
            .account
            .profile_base
            .clone()
            .and_then(|p| profile::separate(&p, self.account.dc))
        {
            Ok(id) => self.select_profile(id, true, cx),
            Err(reason) => {
                self.error = Some(reason);
                cx.notify();
            }
        }
    }

    fn storage_warning(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_2()
            .child(div().font_semibold().text_sm().text_color(cx.theme().danger).child("Cannot open this profile"))
            .child(div().text_sm().child(self.account.storage_warning.clone().unwrap_or_default()))
            .when_some(self.account.selected_path().ok(),|v,path|{
                v.child(Label::new(path.display().to_string()).text_color(cx.theme().muted_foreground).selectable(true))
            })
            .child(div().text_sm().child("Choose the profile again after resolving its storage issue, or choose a fresh separate profile. Sedge will not migrate or erase the existing data."))
            .child(Button::new("separate-profile").label("Use a separate profile")
                .on_click(cx.listener(|view,_,_,cx|view.choose_separate_profile(cx))))
    }

    pub(crate) fn preflight_profile(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<telegram_core::LocalProfileSelection> {
        let path = match self.account.selected_path() {
            Ok(path) => path,
            Err(e) => {
                self.account.storage_warning = Some(e);
                cx.notify();
                return None;
            }
        };
        let checked = match self.account.profile_selection.as_ref() {
            Some(choice) => telegram_core::validate_local_profile(choice, &path, self.account.dc)
                .map(|()| choice.clone()),
            None => telegram_core::select_local_profile(
                &path,
                self.account.dc,
                self.account.fresh_profile,
            ),
        };
        match checked {
            Ok(choice) => {
                self.account.storage_warning = None;
                self.account.profile_selection = Some(choice.clone());
                Some(choice)
            }
            Err(e) => {
                self.account.storage_warning = Some(e);
                self.error = None;
                cx.notify();
                None
            }
        }
    }

    fn registration_form(
        &self,
        generation: u64,
        terms: &str,
        min_age: i32,
        show_popup: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let valid = self.account.registration_generation == Some(generation)
            && valid_names(
                self.account.first_name.read(cx).value().as_ref(),
                self.account.last_name.read(cx).value().as_ref(),
            )
            && self.account.accept_terms
            && (min_age == 0 || self.account.confirm_min_age);
        let pending = self.auth_pending;
        Form::new()
            .child(
                Field::new().label("First name").child(
                    Input::new(&self.account.first_name)
                        .aria_label("First name")
                        .disabled(pending),
                ),
            )
            .child(
                Field::new().label("Last name (optional)").child(
                    Input::new(&self.account.last_name)
                        .aria_label("Last name (optional)")
                        .disabled(pending),
                ),
            )
            .child(Field::new().child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_semibold()
                            .text_sm()
                            .child("Telegram terms of service"),
                    )
                    .when(show_popup, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Telegram requires an explicit agreement to these terms."),
                        )
                    })
                    .child(
                        div()
                            .id("registration-terms")
                            .role(Role::Region)
                            .aria_label("Telegram terms of service")
                            .w_full()
                            .max_h(rems(12.))
                            .overflow_y_scrollbar()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .child(
                                div()
                                    .p_3()
                                    .w_full()
                                    .child(Label::new(terms.to_owned()).selectable(true)),
                            ),
                    )
                    .child(
                        Checkbox::new("accept-terms")
                            .label("I agree to Telegram’s terms of service")
                            .checked(self.account.accept_terms)
                            .disabled(pending)
                            .on_click(cx.listener(move |view, checked, _, cx| {
                                if !view.auth_pending
                                    && view.account.registration_generation == Some(generation)
                                {
                                    view.account.accept_terms = *checked;
                                    cx.notify();
                                }
                            })),
                    )
                    .when(min_age > 0, |v| {
                        v.child(
                            Checkbox::new("confirm-min-age")
                                .label(format!("I am at least {min_age} years old"))
                                .checked(self.account.confirm_min_age)
                                .disabled(pending)
                                .on_click(cx.listener(move |view, checked, _, cx| {
                                    if !view.auth_pending
                                        && view.account.registration_generation == Some(generation)
                                    {
                                        view.account.confirm_min_age = *checked;
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .child(
                        Checkbox::new("disable-join-notification")
                            .label("Do not notify people who added me to contacts when I join Telegram")
                            .checked(self.account.disable_notification)
                            .disabled(pending)
                            .on_click(cx.listener(move |view, checked, _, cx| {
                                if !view.auth_pending
                                    && view.account.registration_generation == Some(generation)
                                {
                                    view.account.disable_notification = *checked;
                                    cx.notify();
                                }
                            })),
                    ),
            ))
            .footer(
                Button::new("register-account")
                    .primary()
                    .label("Create account")
                    .loading(pending)
                    .disabled(!valid || pending)
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.register_account(generation, cx)),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn register_account(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(AuthStage::Registration {
            generation: current,
            min_age,
            ..
        }) = &self.stage
        else {
            return;
        };
        if *current != generation
            || self.account.registration_generation != Some(generation)
            || self.auth_pending
            || self.disconnecting
            || self.account.signout_pending
        {
            return;
        }
        let first_name = self.account.first_name.read(cx).value().trim().to_owned();
        let last_name = self.account.last_name.read(cx).value().trim().to_owned();
        if !valid_names(&first_name, &last_name)
            || !self.account.accept_terms
            || (*min_age > 0 && !self.account.confirm_min_age)
        {
            return;
        }
        if self.command(
            Command::Register {
                generation,
                first_name,
                last_name,
                accept_terms: true,
                confirm_min_age: self.account.confirm_min_age,
                disable_notification: self.account.disable_notification,
            },
            cx,
        ) {
            self.auth_pending = true;
            self.error = None;
            cx.notify();
        }
    }

    pub(crate) fn account_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        let storage = matches!(
            self.account.storage,
            Some(SessionStorage::EncryptedLocalKey)
        );
        Button::new("account-menu")
            .small()
            .ghost()
            .label("Account")
            .accessibility_label("Account and session")
            .dropdown_menu(move |mut menu, _, _| {
                let contacts = owner.clone();
                let shortcuts = owner.clone();
                let settings = owner.clone();
                let switch = owner.clone();
                menu = menu
                    .item(PopupMenuItem::new("Contacts…").on_click(move |_, w, cx| {
                        let _ = contacts.update(cx, |this, cx| this.show_contacts(w, cx));
                    }))
                    .item(PopupMenuItem::new("Settings…").on_click(move |_, w, cx| {
                        let _ = settings.update(cx, |this, cx| this.show_settings(w, cx));
                    }))
                    .item(
                        PopupMenuItem::new("Keyboard shortcuts…").on_click(move |_, w, cx| {
                            let _ = shortcuts.update(cx, |this, cx| this.show_shortcut_help(w, cx));
                        }),
                    )
                    .item(PopupMenuItem::separator())
                    .item(PopupMenuItem::label("Local session"))
                    .item(
                        PopupMenuItem::new("Switch local profile…").on_click(move |_, w, cx| {
                            let _ = switch.update(cx, |view, cx| view.review_profile_switch(w, cx));
                        }),
                    );
                if storage {
                    menu = menu.item(PopupMenuItem::label("Database key configured locally"));
                }
                let owner = owner.clone();
                menu.item(PopupMenuItem::separator()).item(
                    PopupMenuItem::new("Sign out…")
                        .danger()
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |view, cx| view.confirm_sign_out(w, cx));
                        }),
                )
            })
    }

    pub(crate) fn confirm_sign_out(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Some(AuthStage::Ready))
            || self.disconnecting
            || self.account.signout_pending
        {
            return;
        }
        self.stop_outgoing_typing();
        let owner = cx.weak_entity();
        self.suspend_sponsored(cx);
        w.open_dialog(cx,move |dialog,_,_|{
            let owner=owner.clone();
            dialog.title("Sign out of Telegram?")
                .child(v_flex().gap_2()
                    .child("Telegram will remove this local session and its locally stored session data. Unsent drafts in this window will be discarded.")
                    .child("This does not confirm the status of your other devices."))
                .footer(h_flex().gap_2()
                    .child(Button::new("cancel-signout").label("Cancel").on_click(|_,w,cx|w.close_dialog(cx)))
                    .child(Button::new("confirm-signout").danger().label("Sign out").on_click(move |_,w,cx|{
                        let _=owner.update(cx,|view,cx|{
                            if !matches!(view.stage,Some(AuthStage::Ready)) || view.disconnecting || view.account.signout_pending{return;}
                            if view.command(Command::SignOut,cx){
                                view.account.signout_pending=true;
                                view.dismiss_workspace_on_auth_change(w,cx);
                                view.account.signed_out=false;
                                view.account.signout_error=None;
                                view.error=None;
                                cx.notify();
                            }
                        });
                    })))
        });
    }

    fn account_submit(&self, label: &'static str, valid: bool, cx: &mut Context<Self>) -> Button {
        Button::new("account-submit")
            .primary()
            .label(label)
            .loading(self.auth_pending)
            .disabled(!valid || self.auth_pending)
            .on_click(cx.listener(|this, _, w, cx| this.submit_account(w, cx)))
    }
    fn close_session(&self, cx: &mut Context<Self>) -> Button {
        Button::new("close-session")
            .label("Close session")
            .disabled(self.disconnecting)
            .on_click(cx.listener(|this, _, w, cx| {
                if !this.disconnecting && this.command(Command::Shutdown, cx) {
                    this.disconnecting = true;
                    this.dismiss_workspace_on_auth_change(w, cx);
                    cx.notify();
                }
            }))
    }
}
/// Machine-readable data. Black/white and four quiet modules are intentional and independent of the UI theme.
fn qr_image(code: Rc<QrCode>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b: Bounds<Pixels>, _, w, _| {
            w.paint_quad(fill(b, gpui_kit::white()));
            let width = code.width();
            let unit = (b.size.width.min(b.size.height).as_f32() / (width + 8) as f32).floor();
            let dx = (b.size.width.as_f32() - unit * width as f32) * 0.5;
            let dy = (b.size.height.as_f32() - unit * width as f32) * 0.5;
            for y in 0..width {
                for x in 0..width {
                    if code[(x, y)] == Color::Dark {
                        let origin = b.origin
                            + point(
                                px((dx + x as f32 * unit).floor()),
                                px((dy + y as f32 * unit).floor()),
                            );
                        w.paint_quad(fill(
                            Bounds::new(origin, size(px(unit), px(unit))),
                            gpui_kit::black(),
                        ));
                    }
                }
            }
        },
    )
    .size(rems(12.))
}
#[cfg(test)]
mod tests {
    use super::valid_app;
    #[test]
    fn app_keys_have_expected_shape() {
        assert!(valid_app(1, &"a".repeat(32)));
        assert!(!valid_app(0, &"a".repeat(32)));
        assert!(!valid_app(1, &"z".repeat(32)));
        assert!(!valid_app(1, "a"));
    }
}

#[cfg(test)]
mod test_dc_tests {
    use super::{DcMode, credential_defaults};
    #[test]
    fn test_dc_reads_only_separately_named_credentials_or_blank() {
        let mut looked_up = vec![];
        let defaults = credential_defaults(DcMode::Test, |name| {
            looked_up.push(name.to_owned());
            None
        });
        assert_eq!(
            looked_up,
            ["TELEGRAM_TEST_API_ID", "TELEGRAM_TEST_API_HASH"]
        );
        assert_eq!(defaults, (String::new(), String::new()));
        let mut production = vec![];
        let defaults = credential_defaults(DcMode::Production, |name| {
            production.push(name.to_owned());
            Some("fixture".into())
        });
        assert_eq!(production, ["TELEGRAM_API_ID", "TELEGRAM_API_HASH"]);
        assert_eq!(defaults, ("fixture".into(), "fixture".into()));
    }
}
