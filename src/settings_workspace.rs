//! Account and privacy settings retain the chat workspace state while open.
#[path = "blocked_ui.rs"]
mod blocked_ui;
#[path = "privacy_ui.rs"]
mod privacy_ui;
#[path = "self_profile_ui.rs"]
mod self_profile_ui;
#[path = "storage_ui.rs"]
mod storage_ui;
use crate::{desktop::Desktop, theme::InterfaceScale};
use gpui_kit::{
    base::TestSupportExt as _,
    component::{
        avatar::Avatar,
        button::*,
        dialog::DialogId,
        radio::{Radio, RadioGroup},
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    AuthStage, Command,
    settings::{
        ConnectedBot, DeviceList, DeviceSession, OwnProfile, SettingsCommand as C,
        SettingsEvent as E, Termination,
    },
};

const PAGE: usize = 20;

#[derive(Default)]
pub(crate) struct Settings {
    sequence: u64,
    view: Option<Workspace>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Account,
    Devices,
    Privacy,
    Blocked,
    Notifications,
    Storage,
    Drafts,
    Appearance,
}
struct Workspace {
    self_profile: self_profile_ui::ProfileUi,
    storage: storage_ui::StorageUi,
    blocked: blocked_ui::BlockedUi,
    privacy: privacy_ui::PrivacyUi,
    generation: u64,
    tab: Tab,
    profile: Option<Result<OwnProfile, String>>,
    devices: Option<Result<DeviceList, String>>,
    bot: Option<Result<Option<ConnectedBot>, String>>,
    page: usize,
    reviewing: Option<DeviceSession>,
    review_serial: u64,
    dialog: Option<DialogId>,
    pending: Option<i64>,
    result: Option<Termination>,
}
impl Settings {
    pub(crate) fn switch_busy(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|v| v.busy() || v.reviewing.is_some() || v.self_profile.requires_refresh)
    }

    pub(crate) fn drafts_visible(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|v| v.tab == Tab::Drafts && !v.busy() && v.reviewing.is_none())
    }
    pub(crate) fn notifications_visible(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|v| v.tab == Tab::Notifications && !v.busy() && v.reviewing.is_none())
    }
    pub(crate) fn visible(&self) -> bool {
        self.view.is_some()
    }
}
impl Workspace {
    fn loading(&self) -> bool {
        self.profile.is_none() || self.devices.is_none() || self.bot.is_none()
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
            || self.privacy.busy()
            || self.blocked.busy()
            || self.self_profile.active()
    }
    fn duplicate_identity(&self, device: &DeviceSession) -> bool {
        self.devices
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|list| {
                list.sessions.iter().any(|other| {
                    if other.id == device.id {
                        return false;
                    }
                    let mut comparable = other.clone();
                    comparable.id = device.id;
                    &comparable == device
                })
            })
    }
    fn row(&self, id: i64) -> Option<&DeviceSession> {
        self.devices
            .as_ref()?
            .as_ref()
            .ok()?
            .sessions
            .iter()
            .find(|s| s.id == id)
    }
}
fn date(t: i32) -> String {
    if t == 0 {
        return "Unknown".into();
    }
    jiff::Timestamp::from_second(i64::from(t))
        .ok()
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".into())
}
fn fallback(value: &str, label: &str) -> String {
    if value.is_empty() {
        label.to_owned()
    } else {
        value.to_owned()
    }
}
fn device_name(s: &DeviceSession) -> String {
    fallback(&s.device, "Unknown device")
}
fn app_label(s: &DeviceSession) -> String {
    let name = fallback(&s.application, "Unknown application");
    if s.application_version.is_empty() {
        name
    } else {
        format!("{name} {}", s.application_version)
    }
}
fn platform_label(s: &DeviceSession) -> String {
    let parts: Vec<_> = [s.platform.as_str(), s.system_version.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        "Unknown system".into()
    } else {
        parts.join(" ")
    }
}
fn status_label(s: &DeviceSession) -> String {
    let mut status = Vec::new();
    if s.current {
        status.push("This device")
    }
    if s.unconfirmed {
        status.push("Unconfirmed")
    }
    if s.password_pending {
        status.push("Password pending")
    }
    status.join(" · ")
}
fn detail(label: &'static str, value: String, cx: &App) -> impl IntoElement {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().text_sm().child(value))
}

fn device_dates(s: &DeviceSession, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_3()
        .items_start()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(detail("Last active", date(s.last_active_date), cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(detail("Signed in", date(s.login_date), cx)),
        )
}

impl Desktop {
    pub(crate) fn show_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Some(AuthStage::Ready)
            || self.is_closing()
            || self.disconnecting
            || self.account.signout_pending
            || self.settings.visible()
            || self.forwarding.active()
            || self.reactions.active()
            || (w.has_active_dialog(cx) && !self.voice_recorder.modal_active())
            || w.has_active_sheet(cx)
        {
            return;
        }
        self.dismiss_voice(w, cx);
        self.close_contact_view(w, cx, true);
        self.settings.sequence += 1;
        let generation = self.settings.sequence;
        if !self.command(Command::Settings(C::Browse { generation }), cx) {
            return;
        }
        self.remember_settings_origin(w, cx);
        self.suspend_global_messages(w, cx);
        self.leave_poll_creation_scope(w, cx);
        self.leave_private_contact_management_scope(w, cx);
        self.leave_context_block_scope(w, cx);
        self.close_profile_photos(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.leave_poll_stop_scope(w, cx);
        self.leave_text_delivery_scope(w, cx);
        self.clear_poll_drafts(cx);
        self.invalidate_attachment_scope(cx);
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.settings.view = Some(Workspace {
            generation,
            privacy: Default::default(),
            blocked: Default::default(),
            self_profile: Default::default(),
            storage: Default::default(),
            tab: Tab::Account,
            profile: None,
            devices: None,
            bot: None,
            page: 0,
            reviewing: None,
            review_serial: 0,
            dialog: None,
            pending: None,
            result: None,
        });
        self.navigation.settings.focus(w, cx);
        cx.notify();
    }
    pub(crate) fn close_settings_view(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        dismiss: bool,
    ) {
        if dismiss
            && let Some((generation, serial)) = self
                .settings
                .view
                .as_ref()
                .and_then(|v| v.self_profile.serial().map(|s| (v.generation, s)))
        {
            self.close_self_profile(generation, serial, w, cx);
            return;
        }
        if dismiss && self.settings.view.as_ref().is_some_and(|v| v.busy()) {
            return;
        }
        if let Some(mut v) = self.settings.view.take() {
            if dismiss {
                let _ = self.command(
                    Command::Settings(C::Dismiss {
                        generation: v.generation,
                    }),
                    cx,
                );
            }
            if let Some(id) = v.dialog {
                w.close_dialog_by_id(id, cx);
            }
            if let Some(id) = v.privacy.take_dialog() {
                w.close_dialog_by_id(id, cx);
            }
            if let Some(id) = v.blocked.take_dialog() {
                w.close_dialog_by_id(id, cx);
            }
            self.restore_settings_origin(w, cx, dismiss);
            cx.notify();
        }
    }
    pub(crate) fn change_settings_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| !v.busy() && !v.blocked.reviewing())
        {
            let previous = v.tab;
            let first = tab == Tab::Privacy && !v.privacy.opened();
            let first_blocked = tab == Tab::Blocked && !v.blocked.opened();
            v.tab = tab;
            if previous == Tab::Storage && tab != Tab::Storage {
                self.leave_storage_panel(cx);
            }
            if tab == Tab::Storage && previous != Tab::Storage {
                self.read_storage_panel(cx);
            }
            if first {
                self.read_privacy_panel(cx);
            }
            if first_blocked {
                self.read_blocked_panel(cx);
            }
            cx.notify();
        }
    }
    fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.drafts_visible()
            || self
                .settings
                .view
                .as_ref()
                .is_some_and(|v| v.tab == Tab::Appearance)
        {
            return;
        }
        if self
            .settings
            .view
            .as_ref()
            .is_some_and(|v| v.tab == Tab::Storage)
        {
            self.read_storage_panel(cx);
            return;
        }
        if self
            .settings
            .view
            .as_ref()
            .is_some_and(|v| v.tab == Tab::Blocked)
        {
            self.read_blocked_panel(cx);
            return;
        }
        if self
            .settings
            .view
            .as_ref()
            .is_some_and(|v| v.tab == Tab::Privacy)
        {
            self.read_privacy_panel(cx);
            return;
        }
        let Some(v) = self
            .settings
            .view
            .as_ref()
            .filter(|v| !v.busy() && v.reviewing.is_none())
        else {
            return;
        };
        let tab = v.tab;
        self.settings.sequence += 1;
        let generation = self.settings.sequence;
        if !self.command(Command::Settings(C::Browse { generation }), cx) {
            return;
        }
        self.settings.view = Some(Workspace {
            generation,
            privacy: Default::default(),
            blocked: Default::default(),
            self_profile: Default::default(),
            storage: Default::default(),
            tab,
            profile: None,
            devices: None,
            bot: None,
            page: 0,
            reviewing: None,
            review_serial: 0,
            dialog: None,
            pending: None,
            result: None,
        });
        cx.notify();
    }
    pub(crate) fn review_device(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.settings.view.as_mut().filter(|v| {
            v.tab == Tab::Devices && !v.busy() && !v.loading() && v.reviewing.is_none()
        }) else {
            return;
        };
        let Some(s) = v.row(id).filter(|s| !s.current).cloned() else {
            return;
        };
        let generation = v.generation;
        let duplicate = v.duplicate_identity(&s);
        v.review_serial += 1;
        let serial = v.review_serial;
        v.reviewing = Some(s.clone());
        let owner = cx.weak_entity();
        let dialog_id = w.open_dialog(cx, move |dialog, _, cx| {
            let confirm = owner.clone();
            let dismissed = owner.clone();
            let cancelled = owner.clone();
            dialog.title("Terminate this device?")
                .on_ok(|_,_,_| false)
                .on_close(move |_,_,cx| {
                    let _ = dismissed.update(cx, |view,cx| {
                        if let Some(v)=view.settings.view.as_mut().filter(|v|v.generation==generation && v.review_serial==serial) {
                            v.reviewing = None;
                            v.dialog = None;
                            cx.notify();
                        }
                    });
                })
                .child(
                    v_flex().gap_3()
                    .child(div().font_semibold().child(device_name(&s)))
                    .child(detail("Application",app_label(&s),cx))
                    .child(detail("System",platform_label(&s),cx))
                    .child(device_dates(&s,cx))
                    .when(duplicate,|d|d.child(detail("Session reference",s.id.to_string(),cx)))
                    .when(!status_label(&s).is_empty(),|d|d.child(detail("Status",status_label(&s),cx)))
                    .child(div().text_sm().child("This signs that device out of Telegram. Your current session stays signed in. Sedge will recheck the device list before requesting termination."))
                )
                .footer(h_flex().gap_2()
                    .child(Button::new("cancel-device-termination").label("Cancel").on_click(move |_,w,cx|{
                        let _=cancelled.update(cx,|view,cx|view.cancel_device_review(generation,serial,w,cx));
                    }))
                    .child(Button::new("confirm-device-termination").danger().label("Terminate device").on_click(move |_,w,cx|{
                        let _=confirm.update(cx,|view,cx|view.confirm_device_termination(generation,serial,id,w,cx));
                    }))
                )
        });
        self.settings.view.as_mut().unwrap().dialog = Some(dialog_id);
        cx.notify();
    }
    fn cancel_device_review(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.review_serial == serial)
        {
            v.reviewing = None;
            if let Some(dialog) = v.dialog.take() {
                w.close_dialog_by_id(dialog, cx);
            }
            cx.notify();
        }
    }
    fn confirm_device_termination(
        &mut self,
        generation: u64,
        serial: u64,
        id: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.generation == generation && v.review_serial == serial && !v.busy() && !v.loading()
        }) else {
            return;
        };
        let Some(s) = v
            .reviewing
            .as_ref()
            .filter(|s| s.id == id && !s.current && v.row(id) == Some(s))
            .cloned()
        else {
            return;
        };
        if self.stage != Some(AuthStage::Ready) || self.account.signout_pending || self.is_closing()
        {
            return;
        }
        if !self.command(
            Command::Settings(C::Terminate {
                generation,
                session: s,
            }),
            cx,
        ) {
            if let Some(v) = self.settings.view.as_mut() {
                v.result = Some(Termination::Rejected(
                    "The request could not be queued. No termination was requested.".into(),
                ));
            }
            return;
        }
        let v = self.settings.view.as_mut().unwrap();
        v.pending = Some(id);
        v.reviewing = None;
        v.result = None;
        if let Some(dialog) = v.dialog.take() {
            w.close_dialog_by_id(dialog, cx);
        }
        cx.notify();
    }
    pub(crate) fn receive_settings(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        if let E::Storage { generation, event } = event {
            self.receive_storage(generation, event, cx);
            return;
        }
        if let E::Blocked { generation, event } = event {
            self.receive_blocked(generation, event, w, cx);
            return;
        }
        if let E::Privacy { generation, event } = event {
            self.receive_privacy(generation, event, w, cx);
            return;
        }
        if self.stage != Some(AuthStage::Ready) || self.account.signout_pending || self.is_closing()
        {
            return;
        }
        if let E::SelfProfile { generation, event } = event {
            self.receive_self_profile(generation, event, w, cx);
            return;
        }
        let g = match &event {
            E::SelfProfile { generation, .. }
            | E::Storage { generation, .. }
            | E::Blocked { generation, .. }
            | E::Privacy { generation, .. }
            | E::Profile { generation, .. }
            | E::Devices { generation, .. }
            | E::BusinessBot { generation, .. }
            | E::Termination { generation, .. } => *generation,
        };
        let Some(v) = self.settings.view.as_mut().filter(|v| v.generation == g) else {
            return;
        };
        match event {
            E::Profile { result, .. } => v.profile = Some(result),
            E::Devices { result, .. } => {
                if v.reviewing
                    .as_ref()
                    .is_some_and(|s| !result.as_ref().ok().is_some_and(|l| l.sessions.contains(s)))
                {
                    v.reviewing = None;
                    if let Some(dialog) = v.dialog.take() {
                        w.close_dialog_by_id(dialog, cx);
                    }
                }
                v.page = 0;
                v.devices = Some(result);
            }
            E::BusinessBot { result, .. } => v.bot = Some(result),
            E::Termination {
                session_id, result, ..
            } if v.pending == Some(session_id) => {
                v.pending = None;
                v.result = Some(result);
            }
            E::Termination { .. }
            | E::Privacy { .. }
            | E::Blocked { .. }
            | E::SelfProfile { .. }
            | E::Storage { .. } => {}
        }
        cx.notify();
    }

    pub(crate) fn settings_workspace(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.settings.view.as_ref() else {
            return div().into_any_element();
        };
        let busy = v.busy();
        let profile_editor = v.self_profile.active();
        let account = v.tab == Tab::Account;
        let devices = v.tab == Tab::Devices;
        let privacy = v.tab == Tab::Privacy;
        let blocked = v.tab == Tab::Blocked;
        let notifications = v.tab == Tab::Notifications;
        let storage = v.tab == Tab::Storage;
        let drafts = v.tab == Tab::Drafts;
        let appearance = v.tab == Tab::Appearance;
        let header = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_3()
            .h(rems(3.75))
            .px_4()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("back-settings")
                    .small()
                    .ghost()
                    .label("Back")
                    .accessibility_label(if profile_editor {
                        "Back to account"
                    } else {
                        "Back to chats"
                    })
                    .disabled(if profile_editor {
                        v.self_profile.pending()
                    } else {
                        busy
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.close_settings_view(w, cx, true))),
            )
            .child(div().flex_1().text_base().font_semibold().child("Settings"))
            .when(
                !notifications && !drafts && !appearance && !profile_editor,
                |h| {
                    h.child(
                        Button::new("refresh-settings")
                            .small()
                            .label("Refresh")
                            .disabled(
                                busy || if privacy {
                                    v.privacy.loading()
                                } else if blocked {
                                    v.blocked.loading()
                                } else if storage {
                                    v.storage.loading()
                                } else {
                                    v.loading()
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_settings(cx))),
                    )
                },
            );
        let tabs = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new("settings-account-tab")
                    .disabled(busy)
                    .label("Account")
                    .when(account, |b| b.primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_settings_tab(Tab::Account, cx);
                    })),
            )
            .child(
                Button::new("settings-devices-tab")
                    .disabled(busy)
                    .label("Devices")
                    .when(devices, |b| b.primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_settings_tab(Tab::Devices, cx);
                    })),
            )
            .child(
                Button::new("settings-privacy-tab")
                    .disabled(busy)
                    .label("Privacy")
                    .when(privacy, |b| b.primary())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.change_settings_tab(Tab::Privacy, cx)),
                    ),
            )
            .child(
                Button::new("settings-blocked-tab")
                    .disabled(busy)
                    .label("Blocked")
                    .when(blocked, |b| b.primary())
                    .on_click(
                        cx.listener(|app, _, _, cx| app.change_settings_tab(Tab::Blocked, cx)),
                    ),
            )
            .child(
                Button::new("settings-notifications-tab")
                    .disabled(busy)
                    .label("Notifications")
                    .when(notifications, |b| b.primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_settings_tab(Tab::Notifications, cx)
                    })),
            )
            .child(
                Button::new("settings-storage-tab")
                    .disabled(busy)
                    .label("Storage")
                    .when(storage, |b| b.primary())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.change_settings_tab(Tab::Storage, cx)),
                    ),
            );
        let tabs = tabs.child(
            Button::new("settings-drafts-tab")
                .disabled(busy)
                .label("Drafts")
                .when(drafts, |b| b.primary())
                .on_click(cx.listener(|this, _, _, cx| this.change_settings_tab(Tab::Drafts, cx))),
        );
        let tabs = tabs.child(
            Button::new("settings-appearance-tab")
                .disabled(busy)
                .label("Appearance")
                .when(appearance, |b| b.primary())
                .on_click(
                    cx.listener(|this, _, _, cx| this.change_settings_tab(Tab::Appearance, cx)),
                ),
        );
        let body = match v.tab {
            Tab::Account if v.self_profile.active() => self.self_profile_panel(cx),
            Tab::Account => self.account_settings_panel(cx),
            Tab::Devices => self.devices_settings_panel(cx),
            Tab::Privacy => self.privacy_panel(cx),
            Tab::Blocked => self.blocked_panel(cx),
            Tab::Notifications => self.notifications_settings_panel(cx),
            Tab::Storage => self.storage_panel(cx),
            Tab::Drafts => self.draft_settings_panel(cx),
            Tab::Appearance => self.appearance_panel(cx),
        };
        v_flex()
            .id("settings-workspace")
            .size_full()
            .min_h_0()
            .track_focus(&self.navigation.settings)
            .role(Role::Region)
            .aria_label("Settings")
            .child(header)
            .child(
                // Kit's Scrollable owns the inner clip and scroll position.
                // Observe the exactly sized outer viewport, not the content
                // which can be taller than that clip at larger interface sizes.
                div()
                    .id("settings-scroll")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(
                        div()
                            .size_full()
                            .overflow_y_scrollbar()
                            .id("settings-content-scroll")
                            .child(
                                v_flex()
                                    .max_w(rems(42.))
                                    .w_full()
                                    .mx_auto()
                                    .px_5()
                                    .py_5()
                                    .gap_5()
                                    .when(!profile_editor, |v| v.child(tabs))
                                    .child(body),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The preference is local to this running app, not a Telegram setting.
    /// Changing it never sends a command or replaces the stored chat/draft.
    fn change_interface_scale(
        &mut self,
        generation: u64,
        scale: InterfaceScale,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || !self.settings.view.as_ref().is_some_and(|v| {
                v.generation == generation
                    && v.tab == Tab::Appearance
                    && !v.busy()
                    && v.reviewing.is_none()
                    && !v.blocked.reviewing()
            })
            || InterfaceScale::current(cx) == scale
        {
            return;
        }
        scale.apply(cx);
        cx.notify();
    }

    fn appearance_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().expect("Appearance workspace");
        let generation = v.generation;
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(div().text_xl().font_semibold().child("Appearance"))
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .child(div().font_semibold().child("Interface size"))
                    .child(
                        RadioGroup::vertical("interface-size-options")
                            .flex_none()
                            .gap_3()
                            .disabled(v.busy() || v.reviewing.is_some() || v.blocked.reviewing())
                            .selected_index(Some(InterfaceScale::current(cx).index()))
                            .children(InterfaceScale::CHOICES.map(|scale| {
                                Radio::new(("interface-size", scale.index() as u64))
                                    .label(scale.label())
                                    .accessibility_label(scale.accessibility_label())
                            }))
                            .on_change(cx.listener(move |view, index: &usize, w, cx| {
                                if let Some(scale) = InterfaceScale::CHOICES.get(*index).copied() {
                                    view.change_interface_scale(generation, scale, w, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Adjusts text and scalable controls immediately. Your system display scale stays unchanged."),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Applies until you close Sedge. This is not a Telegram account setting."),
                    ),
            )
            .into_any_element()
    }

    fn account_settings_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let generation = v.generation;
        let person_busy = self.contact_management.busy() || self.block_user.busy();
        let media_busy = self.profile_media_busy();
        let content = match &v.profile {
            None => div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Loading your account…")
                .into_any_element(),
            Some(Err(e)) => div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(e.clone())
                .into_any_element(),
            Some(Ok(profile)) => {
                let name = fallback(&profile.name, "Unnamed Telegram account");
                v_flex()
                    .gap_4()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .child(Avatar::new().name(name.clone()).with_size(px(48.)))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_lg()
                                    .font_semibold()
                                    .child(name),
                            )
                            .child(
                                Button::new("edit-own-name")
                                    .small()
                                    .ghost()
                                    .label("Edit name…")
                                    .disabled(
                                        v.busy() || person_busy || media_busy || v.self_profile.requires_refresh,
                                    )
                                    .on_click(cx.listener(move |app, _, w, cx| {
                                        app.begin_self_profile(
                                            generation,
                                            telegram_core::self_profile::Field::Name,
                                            w,
                                            cx,
                                        )
                                    })),
                            ),
                    )
                    .child(h_flex().gap_3().items_start()
                        .child(div().flex_1().min_w_0().child(detail("Profile photo", "Set a static main photo".into(), cx)))
                        .child(Button::new("edit-own-photo").small().ghost().label("Change…").accessibility_label("Change your main profile photo")
                            .disabled(v.busy() || person_busy || media_busy || v.self_profile.requires_refresh)
                            .on_click(cx.listener(move |app, _, w, cx| app.begin_self_profile(generation, telegram_core::self_profile::Field::Photo,w,cx)))))
                    .child(
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(
                                div().flex_1().min_w_0().child(detail(
                                    "Bio",
                                    v.self_profile
                                        .bio
                                        .clone()
                                        .map(|s| if s.is_empty() { "Not set".into() } else { s })
                                        .unwrap_or_else(|| "View your current bio".into()),
                                    cx,
                                )),
                            )
                            .child(
                                Button::new("edit-own-bio")
                                    .small()
                                    .ghost()
                                    .label("View or edit…")
                                    .accessibility_label("View or edit your bio")
                                    .disabled(
                                        v.busy() || person_busy || media_busy || v.self_profile.requires_refresh,
                                    )
                                    .on_click(cx.listener(move |app, _, w, cx| {
                                        app.begin_self_profile(
                                            generation,
                                            telegram_core::self_profile::Field::Bio,
                                            w,
                                            cx,
                                        )
                                    })),
                            ),
                    )
                    .when(person_busy, |p| {
                        p.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    "Finish the pending person change before editing your profile.",
                                ),
                        )
                    })
                    .when(media_busy, |p| {
                        p.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Finish the active recording, attachment transfer or scheduled time change before editing your profile."))
                    })
                    .when(v.self_profile.requires_refresh, |p| {
                        p.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    "Refresh account details before editing your profile again.",
                                ),
                        )
                    })
                    .child(h_flex().gap_3().items_start().child(div().flex_1().min_w_0().child(detail(
                        "Usernames",
                        if profile.active_usernames.is_empty() {
                            "None".into()
                        } else {
                            profile
                                .active_usernames
                                .iter()
                                .map(|u| format!("@{u}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        },
                        cx,
                    )))
                    .child(Button::new("edit-own-username").small().ghost().label("Edit…")
                        .accessibility_label("Edit your primary username")
                        .disabled(v.busy() || person_busy || media_busy || v.self_profile.requires_refresh)
                        .on_click(cx.listener(move |app, _, w, cx| {
                            app.begin_self_profile(generation, telegram_core::self_profile::Field::Username,w,cx)
                        }))))
                    .child(h_flex().gap_3().items_start()
                        .child(div().flex_1().min_w_0().child(detail("Birthday", "Review birthday and visibility".into(), cx)))
                        .child(Button::new("edit-own-birthday").small().ghost().label("View or edit…").accessibility_label("View or edit your birthday")
                            .disabled(v.busy() || person_busy || media_busy || v.self_profile.requires_refresh)
                            .on_click(cx.listener(move |app, _, w, cx| app.begin_self_profile(generation, telegram_core::self_profile::Field::Birthday,w,cx)))))
                    .child(detail(
                        "Phone number",
                        profile
                            .masked_phone
                            .clone()
                            .unwrap_or_else(|| "Not available".into()),
                        cx,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Only the last two digits of your phone number are shown."),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .gap_4()
            .child(
                div()
                    .text_xl()
                    .font_semibold()
                    .child("Your Telegram account"),
            )
            .child(content)
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(format!(
                        "Local: {}",
                        crate::profile::label(self.account.profile)
                    )))
                    .child(
                        Button::new("switch-local-profile")
                            .label("Switch local profile…")
                            .on_click(
                                cx.listener(|view, _, w, cx| view.review_profile_switch(w, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
    fn devices_settings_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let result = v.result.as_ref().map(|r| match r {
            Termination::Verified => (
                "Device terminated. Telegram no longer lists it.".to_owned(),
                false,
            ),
            Termination::Rejected(e) | Termination::Unverified(e) => (e.clone(), true),
        });
        let rows = match &v.devices {
            None => div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Loading devices…")
                .into_any_element(),
            Some(Err(e)) => div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(e.clone())
                .into_any_element(),
            Some(Ok(list)) => {
                let length = list.sessions.len();
                let start = (v.page * PAGE).min(length);
                let end = (start + PAGE).min(length);
                v_flex()
                    .gap_3()
                    .children(
                        list.sessions[start..end]
                            .iter()
                            .map(|s| self.device_row(s, cx))
                            .collect::<Vec<_>>(),
                    )
                    .when(length > PAGE, |d| {
                        d.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("previous-devices")
                                        .small()
                                        .label("Previous")
                                        .disabled(v.busy() || start == 0)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(v) = this.settings.view.as_mut() {
                                                v.page = v.page.saturating_sub(1);
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("{}–{} of {}", start + 1, end, length)),
                                )
                                .child(
                                    Button::new("next-devices")
                                        .small()
                                        .label("Next")
                                        .disabled(v.busy() || end == length)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(v) = this.settings.view.as_mut() {
                                                v.page += 1;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "Telegram terminates inactive sessions after {} days.",
                                list.inactive_ttl_days
                            )),
                    )
                    .into_any_element()
            }
        };
        let bot_status = match &v.bot {
            None => "Checking connection…".into(),
            Some(Ok(None)) => "No connected bot".into(),
            Some(Ok(Some(bot))) => format!("Connected · Telegram user ID {}", bot.user_id),
            Some(Err(_)) => "Connection status unavailable. Refresh to check.".into(),
        };
        v_flex().gap_4()
            .child(div().text_xl().font_semibold().child("Active devices"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Review where your account is signed in. Location and IP addresses are not displayed."))
            .child(div().border_1().border_color(cx.theme().border).rounded_md().p_3()
                .child(detail("Business bot",bot_status,cx)))
            .when(v.busy(),|d|d.child(div().id("device-termination-pending").test_support().text_sm().text_color(cx.theme().muted_foreground).child("Checking the reviewed device and confirming removal with Telegram…")))
            .when_some(result,|d,(message,problem)|d.child(div().id("device-termination-result").test_support().text_sm().text_color(if problem{cx.theme().danger}else{cx.theme().foreground}).child(message)))
            .child(rows)
            .into_any_element()
    }
    fn device_row(&self, s: &DeviceSession, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let id = s.id;
        let status = status_label(s);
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
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().font_semibold().child(device_name(s)))
                            .child(div().text_sm().child(app_label(s)))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(platform_label(s)),
                            )
                            .when(!status.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().primary)
                                        .child(status),
                                )
                            }),
                    )
                    .when(!s.current, |r| {
                        r.child(
                            Button::new(("terminate-device", id as u64))
                                .small()
                                .label("Terminate")
                                .disabled(v.busy() || v.loading() || v.reviewing.is_some())
                                .accessibility_label(format!("Terminate {}", device_name(s)))
                                .on_click(
                                    cx.listener(move |this, _, w, cx| {
                                        this.review_device(id, w, cx)
                                    }),
                                ),
                        )
                    }),
            )
            .child(device_dates(s, cx))
            .when(v.duplicate_identity(s), |d| {
                d.child(detail("Session reference", s.id.to_string(), cx))
            })
            .into_any_element()
    }
}
