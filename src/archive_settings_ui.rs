//! Contextual native archive settings; local selection never moves chats.
use super::*;
use telegram_core::privacy::{ArchiveMode, ArchiveSnapshot};
const MODES: [ArchiveMode; 3] = [
    ArchiveMode::ReturnUnmuted,
    ArchiveMode::KeepFolderChats,
    ArchiveMode::KeepAll,
];
fn label(mode: ArchiveMode) -> &'static str {
    match mode {
        ArchiveMode::ReturnUnmuted => "Return to chat list",
        ArchiveMode::KeepFolderChats => "Keep folder chats archived",
        ArchiveMode::KeepAll => "Keep all chats archived",
    }
}
fn radio_id(mode: ArchiveMode) -> &'static str {
    match mode {
        ArchiveMode::ReturnUnmuted => "archive-return-unmuted",
        ArchiveMode::KeepFolderChats => "archive-keep-folders",
        ArchiveMode::KeepAll => "archive-keep-all",
    }
}
#[derive(Default)]
pub(super) struct ArchiveUi {
    opened: bool,
    loading: bool,
    latest_revision: u64,
    value: Option<Result<ArchiveSnapshot, String>>,
    review: Option<Review>,
    pending: Option<(u64, ArchiveMode)>,
    result: Option<Outcome>,
    error: Option<String>,
}
struct Review {
    base: ArchiveSnapshot,
    requested: ArchiveMode,
}
impl ArchiveUi {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
    }
    fn start_read(&mut self) {
        self.opened = true;
        self.loading = true;
        self.value = None;
        self.result = None;
        self.error = None;
    }
    pub(super) fn refresh_if_opened(&mut self) {
        if self.opened {
            self.start_read();
        }
    }
    fn editable(&self) -> Option<&ArchiveSnapshot> {
        self.value.as_ref()?.as_ref().ok().filter(|s| {
            s.can_change
                && !self.loading
                && !self
                    .result
                    .as_ref()
                    .is_some_and(|r| !matches!(r, Outcome::Verified))
        })
    }
    fn valid(&self, r: &Review) -> bool {
        self.editable() == Some(&r.base)
    }
}
impl PrivacyUi {
    pub(super) fn receive_archive_snapshot(
        &mut self,
        result: Result<ArchiveSnapshot, String>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Ok(s) = &result {
            if s.revision <= self.archive.latest_revision {
                return;
            }
            self.archive.latest_revision = s.revision;
        }
        self.archive.opened = true;
        self.archive.loading = false;
        let changed = self.archive.value.as_ref() != Some(&result);
        self.archive.value = Some(result);
        if changed && !self.archive.busy() && matches!(self.archive.result, Some(Outcome::Verified))
        {
            self.archive.result = None;
        }
        if self
            .archive
            .review
            .as_ref()
            .is_some_and(|r| !self.archive.valid(r))
        {
            self.archive.review = None;
            self.archive.error =
                Some("Archive settings changed. Review the current settings again.".into());
            if let Some(id) = self.dialog.take() {
                w.close_dialog_by_id(id, cx);
            }
        }
    }
    pub(super) fn receive_archive_result(
        &mut self,
        revision: u64,
        requested: ArchiveMode,
        outcome: Outcome,
    ) {
        if self.archive.pending == Some((revision, requested)) {
            self.archive.pending = None;
            self.archive.result = Some(outcome);
        }
    }
}
impl Desktop {
    fn archive_settings_action(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_active_dialog(cx) || w.has_active_sheet(cx) || !self.workspace_ready() {
            return;
        }
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.tab == Tab::Privacy
                && !v.busy()
                && !v.privacy.loading()
                && !v.privacy.reviewing()
                && !v.privacy.archive.loading
        }) else {
            return;
        };
        if v.privacy.archive.editable().is_some() {
            self.open_archive_review(w, cx);
            return;
        }
        let generation = v.generation;
        if self.command(
            Command::Settings(SettingsCommand::Privacy {
                generation,
                action: C::ReadArchive,
            }),
            cx,
        ) {
            self.settings
                .view
                .as_mut()
                .unwrap()
                .privacy
                .archive
                .start_read();
        } else {
            self.settings.view.as_mut().unwrap().privacy.archive.error =
                Some("Archive settings could not be requested. Refresh to try again.".into());
        }
        cx.notify();
    }
    fn open_archive_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.tab == Tab::Privacy && !v.busy() && !v.privacy.reviewing())
        else {
            return;
        };
        let Some(base) = v.privacy.archive.editable().copied() else {
            return;
        };
        let generation = v.generation;
        let p = &mut v.privacy;
        let Some(serial) = p.serial.checked_add(1) else {
            return;
        };
        p.serial = serial;
        p.archive.review = Some(Review {
            base,
            requested: base.settings.mode(),
        });
        p.archive.error = None;
        let owner = cx.entity();
        let body = cx.new(|cx| ArchiveReviewPanel {
            owner: owner.downgrade(),
            generation,
            serial,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let footer = cx.new(|cx| ArchiveReviewFooter {
            owner: owner.downgrade(),
            generation,
            serial,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |d, _, _| {
            let closed = weak.clone();
            d.title("Archive settings")
                .width(px(440.))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ =
                        closed.update(cx, |app, cx| {
                            if let Some(v) = app.settings.view.as_mut().filter(|v| {
                                v.generation == generation && v.privacy.serial == serial
                            }) {
                                v.privacy.archive.review = None;
                                v.privacy.dialog = None;
                                cx.notify();
                            }
                        });
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        self.settings.view.as_mut().unwrap().privacy.dialog = Some(id);
        cx.notify();
    }
    fn choose_archive_mode(
        &mut self,
        generation: u64,
        serial: u64,
        requested: ArchiveMode,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Privacy && !v.busy())
            .map(|v| &mut v.privacy)
            .filter(|p| p.serial == serial)
        {
            if let Some(r) = p.archive.review.as_mut() {
                r.requested = requested;
                cx.notify();
            }
        }
    }
    fn close_archive_review(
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
            .filter(|p| p.serial == serial && p.archive.review.is_some())
        {
            p.archive.review = None;
            if let Some(id) = p.dialog.take() {
                w.close_dialog_by_id(id, cx);
            }
            cx.notify();
        }
    }
    fn confirm_archive(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready() || !w.has_active_dialog(cx) || w.has_active_sheet(cx) {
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
            .archive
            .review
            .as_ref()
            .filter(|r| r.base.settings.mode() != r.requested && p.archive.valid(r))
        else {
            return;
        };
        let (revision, previous, requested) = (r.base.revision, r.base.settings, r.requested);
        if !self.command(
            Command::Settings(SettingsCommand::Privacy {
                generation,
                action: C::ApplyArchive {
                    revision,
                    previous,
                    requested,
                },
            }),
            cx,
        ) {
            self.settings.view.as_mut().unwrap().privacy.archive.error =
                Some("No change was requested. Refresh and review again.".into());
            cx.notify();
            return;
        }
        let a = &mut self.settings.view.as_mut().unwrap().privacy.archive;
        a.pending = Some((revision, requested));
        a.result = None;
        a.error = None;
        self.close_archive_review(generation, serial, w, cx);
    }
    pub(super) fn archive_settings_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let p = &v.privacy;
        let a = &p.archive;
        let status = match &a.value {
            Some(Ok(s)) => label(s.settings.mode()),
            Some(Err(_)) => "Unavailable",
            None if a.loading => "Loading…",
            None => "Not loaded",
        };
        let button = if !a.opened {
            "Load"
        } else if a.editable().is_some() {
            "Change"
        } else {
            "Refresh"
        };
        let result = a.result.as_ref().map(|r| match r {
            Outcome::Verified => ("Archive settings verified.".into(), false),
            Outcome::Rejected(e) | Outcome::Unverified(e) => (e.clone(), true),
        });
        v_flex().gap_2().min_w_0().p_3().border_1().border_color(cx.theme().border).rounded_md()
            .child(h_flex().items_start().gap_3()
                .child(v_flex().flex_1().min_w_0().gap_1()
                    .child(div().font_semibold().child("Archived chats"))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("What happens when unmuted archived chats receive new messages."))
                    .child(div().id("archive-settings-value").test_support().role(Role::Label).aria_value(status).text_sm().child(status)))
                .child(Button::new("archive-settings-action").small().label(button).accessibility_label(format!("{button} archive settings"))
                    .disabled(v.busy()||p.loading()||p.reviewing()||a.loading||!p.opened)
                    .on_click(cx.listener(|app,_,w,cx|app.archive_settings_action(w,cx)))))
            .when(a.busy(),|d|d.child(div().id("archive-settings-pending").test_support().text_xs().text_color(cx.theme().muted_foreground).child("Checking your requested archive settings with Telegram…")))
            .when(!a.busy()&&a.result.is_none()&&a.value.as_ref().and_then(|r|r.as_ref().ok()).is_some_and(|s|!s.can_change),|d|d.child(div().id("archive-settings-readonly").test_support().text_xs().text_color(cx.theme().muted_foreground).child("Refresh after any pending account privacy change has settled.")))
            .when_some(a.value.as_ref().and_then(|r|r.as_ref().err()).cloned(),|d,e|d.child(div().text_xs().text_color(cx.theme().danger).child(e)))
            .when_some(a.error.clone(),|d,e|d.child(div().text_xs().text_color(cx.theme().danger).child(e)))
            .when_some(result,|d,(text,problem)|d.child(div().id("archive-settings-result").test_support().role(Role::Label).aria_value(text.clone()).text_xs().text_color(if problem{cx.theme().danger}else{cx.theme().foreground}).child(text)))
            .into_any_element()
    }
}
struct ArchiveReviewPanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    serial: u64,
    _update: Subscription,
}
impl Render for ArchiveReviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = v_flex().gap_3();
        let Some(owner) = self.owner.upgrade() else {
            return panel.into_any_element();
        };
        let Some(r) = owner
            .read(cx)
            .settings
            .view
            .as_ref()
            .filter(|v| v.generation == self.generation && v.privacy.serial == self.serial)
            .and_then(|v| v.privacy.archive.review.as_ref())
        else {
            return panel.into_any_element();
        };
        let weak = owner.downgrade();
        let (generation, serial) = (self.generation, self.serial);
        panel.child(div().text_sm().child("When unmuted archived chats get a new message:"))
            .child(RadioGroup::vertical("archive-settings-modes").gap_2().selected_index(MODES.iter().position(|m|*m==r.requested))
                .children(MODES.map(|mode|Radio::new(radio_id(mode)).label(label(mode))))
                .on_click(move|ix,_,cx|{if let Some(mode)=MODES.get(*ix).copied(){let _=weak.update(cx,|app,cx|app.choose_archive_mode(generation,serial,mode,cx));}}))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Folder mode applies only to chats explicitly included or pinned in a folder."))
            .child(div().id("archive-preserve-unknown").test_support().text_sm().child(format!("Auto-archive and mute new chats from noncontacts: {} (unchanged).",if r.base.settings.archive_and_mute_unknown{"On"}else{"Off"})))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("This changes your Telegram account setting; Sedge does not move chats itself."))
            .into_any_element()
    }
}
struct ArchiveReviewFooter {
    owner: WeakEntity<Desktop>,
    generation: u64,
    serial: u64,
    _update: Subscription,
}
impl Render for ArchiveReviewFooter {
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
            .filter(|v| v.generation == self.generation && v.privacy.serial == self.serial)
            .map(|v| &v.privacy)
        else {
            return base;
        };
        let Some(r) = p.archive.review.as_ref() else {
            return base;
        };
        let (generation, serial) = (self.generation, self.serial);
        let cancel = owner.downgrade();
        let confirm = owner.downgrade();
        base.child(
            Button::new("cancel-archive-settings")
                .label("Cancel")
                .on_click(move |_, w, cx| {
                    let _ = cancel.update(cx, |app, cx| {
                        app.close_archive_review(generation, serial, w, cx)
                    });
                }),
        )
        .child(
            Button::new("confirm-archive-settings")
                .primary()
                .label("Save archive settings")
                .disabled(r.base.settings.mode() == r.requested || !p.archive.valid(r) || p.busy())
                .on_click(move |_, w, cx| {
                    let _ = confirm
                        .update(cx, |app, cx| app.confirm_archive(generation, serial, w, cx));
                }),
        )
    }
}
