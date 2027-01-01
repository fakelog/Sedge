//! One active native session. Switching is a reviewed close, then a local
//! profile choice; it never signs out, copies files, or starts authentication.
use crate::{desktop::Desktop, profile};
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        menu::{DropdownMenu, PopupMenuItem},
        notification::Notification,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{Command, DcMode, LocalProfileSelection};

pub(crate) struct Plan {
    pub id: u16,
    pub fresh: bool,
    pub selection: LocalProfileSelection,
}
struct Review {
    epoch: u64,
    serial: u64,
    source: u16,
    dc: DcMode,
    profiles: Vec<u16>,
    choice: Option<Plan>,
    error: Option<String>,
    dialog: Option<DialogId>,
}
#[derive(Default)]
pub(crate) struct ProfileSwitch {
    sequence: u64,
    review: Option<Review>,
    pending: Option<(u64, Plan)>,
}
impl ProfileSwitch {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(crate) fn take_pending(&mut self) -> Option<Plan> {
        self.review = None;
        self.pending.take().map(|(_, p)| p)
    }
}
impl Desktop {
    pub(crate) fn profile_switch_busy(&self) -> bool {
        !self.workspace_ready()
            || self.profile_switch.pending()
            || self.commands.is_none()
            || self.conversation.switch_busy()
            || self.forum_view.switch_busy()
            || self.thread_view.switch_busy()
            || self.attachments.switch_busy()
            || self.locations.busy()
            || self.exports.busy()
            || self
                .message_tools
                .cache
                .as_ref()
                .is_some_and(|ui| ui.busy())
            || !self.photo_viewer.available()
            || self.video_viewer.active()
            || self.audio_player.export_scope_blocked()
            || self.voice_recorder.active_work()
            || self.read_date_lookup_active()
            || self.bot_keyboard.switch_busy()
            || self.forwarding.active()
            || self.reactions.active()
            || self.polls.switch_busy()
            || self.poll_creation.switch_busy()
            || self.poll_stop.switch_busy()
            || self.quote_ui.busy()
            || self.poll_voters_ui.active()
            || self.folder_ui.busy()
            || self.group_creation_busy()
            || self.text_delivery.switch_busy()
            || self.chat_tools.switch_busy()
            || self.settings.switch_busy()
            || self.private_drafts.switch_busy()
            || self.notifications.switch_busy()
            || self.contact_management.busy()
            || self.contact_cards.active_work()
            || self.block_user.busy()
            || self.member_overview.active()
            || self.group_info.active()
            || self.edit_lane_busy()
            || !self.message_tools.edits_pending.is_empty()
            || !self.message_tools.deletes_pending.is_empty()
    }
    pub(crate) fn review_profile_switch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.profile_switch_busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || crate::navigation::composing(w, cx)
        {
            w.push_notification(
                Notification::warning("Finish pending work before switching local profiles."),
                cx,
            );
            return;
        }
        let base = match self.account.profile_base.clone() {
            Ok(base) => base,
            Err(reason) => {
                w.push_notification(Notification::error(reason), cx);
                return;
            }
        };
        let Some(serial) = self.profile_switch.sequence.checked_add(1) else {
            return;
        };
        self.profile_switch.sequence = serial;
        self.profile_switch.review = Some(Review {
            epoch: self.session_id(),
            serial,
            source: self.account.profile,
            dc: self.account.dc,
            profiles: profile::existing(&base, self.account.dc),
            choice: None,
            error: None,
            dialog: None,
        });
        self.stop_outgoing_typing();
        self.interrupt_read_receipts();
        self.interrupt_content_open();
        self.suspend_sponsored(cx);
        let owner = cx.weak_entity();
        let dialog=w.open_dialog(cx,move|dialog,_,cx|{
            let dismiss=owner.clone();
            let select=owner.clone();
            let confirm=owner.clone();
            let Some(app)=owner.upgrade() else {return dialog;};
            let view=app.read(cx);
            let Some(r)=view.profile_switch.review.as_ref().filter(|r|r.serial==serial) else {return dialog;};
            let active=r.source;
            let chosen=r.choice.as_ref().map(|p|p.id);
            let profiles=r.profiles.clone();
            let target=r.choice.as_ref().map(|p|{
                if p.fresh {format!("New {}",profile::label(p.id).to_lowercase())} else {profile::label(p.id)}
            }).unwrap_or_else(||"Choose local profile…".into());
            let busy=view.profile_switch_busy();
            dialog.title("Switch local profile")
                .on_ok(|_,_,_|false)
                .on_close(move|_,_,cx|{
                    let _=dismiss.update(cx,|app,cx|{
                        if app.profile_switch.review.as_ref().is_some_and(|r|r.serial==serial){app.profile_switch.review=None;cx.notify();}
                    });
                })
                .child(v_flex().gap_3()
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("Current: {} · {}",profile::label(active), if r.dc==DcMode::Test {"Test DC"} else {"Production"})))
                    .child(Button::new("switch-profile-choice").label(target).icon(IconName::ChevronDown)
                        .dropdown_menu(move|mut menu,_,_|{
                            for id in profiles.iter().copied().filter(|id|*id!=active){
                                let select=select.clone();
                                menu=menu.item(PopupMenuItem::new(profile::label(id)).checked(chosen==Some(id)).on_click(move|_,_,cx|{
                                    let _=select.update(cx,|app,cx|app.choose_switch_profile(serial,Some(id),cx));
                                }));
                            }
                            let select=select.clone();
                            menu.item(PopupMenuItem::new("Use a new separate profile").on_click(move|_,_,cx|{
                                let _=select.update(cx,|app,cx|app.choose_switch_profile(serial,None,cx));
                            }))
                        }))
                    .child(div().text_sm().child("Close this session, without signing out or deleting its files. Then open the selected profile yourself."))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Unsaved drafts may be lost. Previously saved private drafts stay in this profile."))
                    .when_some(r.error.clone(),|d,e|d.child(div().text_sm().text_color(cx.theme().danger).child(e))))
                .footer(h_flex().gap_2()
                    .child(Button::new("cancel-profile-switch").label("Cancel").on_click(|_,w,cx|w.close_dialog(cx)))
                    .child(Button::new("confirm-profile-switch").primary().label("Close and switch")
                        .disabled(chosen.is_none()||busy)
                        .on_click(move|_,w,cx|{let _=confirm.update(cx,|app,cx|app.confirm_profile_switch(serial,w,cx));})))
        });
        if let Some(r) = self.profile_switch.review.as_mut() {
            r.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn choose_switch_profile(&mut self, serial: u64, id: Option<u16>, cx: &mut Context<Self>) {
        let Some(r) = self.profile_switch.review.as_ref().filter(|r| {
            r.serial == serial
                && r.epoch == self.session_id()
                && r.source == self.account.profile
                && r.dc == self.account.dc
        }) else {
            return;
        };
        if self.profile_switch_busy() {
            return;
        }
        let source = r.source;
        let dc = r.dc;
        let result = self.account.profile_base.clone().and_then(|base| {
            let fresh = id.is_none();
            let id = match id {
                Some(id) if r.profiles.contains(&id) => id,
                Some(_) => return Err("Choose a listed local profile.".into()),
                None => profile::separate(&base, dc)?,
            };
            if id == source {
                return Err("Choose a different local profile.".into());
            }
            let selection =
                telegram_core::select_local_profile(&profile::path(&base, id, dc), dc, fresh)?;
            Ok(Plan {
                id,
                fresh,
                selection,
            })
        });
        let r = self.profile_switch.review.as_mut().unwrap();
        match result {
            Ok(plan) => {
                r.choice = Some(plan);
                r.error = None;
            }
            Err(reason) => {
                r.choice = None;
                r.error = Some(reason);
            }
        }
        cx.notify();
    }
    fn confirm_profile_switch(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.profile_switch_busy() || !w.has_active_dialog(cx) {
            return;
        }
        let Some(r) = self.profile_switch.review.as_ref().filter(|r| {
            r.serial == serial
                && r.epoch == self.session_id()
                && r.dc == self.account.dc
                && r.source == self.account.profile
                && r.dialog.is_some()
        }) else {
            return;
        };
        let Some(plan) = r.choice.as_ref() else {
            return;
        };
        let checked = self.account.profile_base.clone().and_then(|base| {
            telegram_core::validate_local_profile(
                &plan.selection,
                &profile::path(&base, plan.id, r.dc),
                r.dc,
            )
        });
        if let Err(reason) = checked {
            let r = self.profile_switch.review.as_mut().unwrap();
            r.choice = None;
            r.error = Some(reason);
            cx.notify();
            return;
        }
        // Queue the exact local close after the current draft capture. The
        // native worker independently refuses while native owners are active.
        if !self.command(Command::CloseForProfileSwitch { generation: serial }, cx) {
            self.profile_switch.review.as_mut().unwrap().error =
                Some("The current session did not accept the switch request.".into());
            cx.notify();
            return;
        }
        let mut review = self.profile_switch.review.take().unwrap();
        let plan = review.choice.take().unwrap();
        self.profile_switch.pending = Some((serial, plan));
        self.disconnecting = true;
        self.stop_outgoing_typing();
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.suspend_sponsored(cx);
        if let Some(dialog) = review.dialog {
            w.close_dialog_by_id(dialog, cx);
        }
        w.blur(cx);
        cx.notify();
    }
    pub(crate) fn profile_switch_rejected(
        &mut self,
        serial: u64,
        reason: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .profile_switch
            .pending
            .as_ref()
            .is_none_or(|(g, _)| *g != serial)
        {
            return;
        }
        self.profile_switch.take_pending();
        self.disconnecting = false;
        self.navigation.workspace.focus(w, cx);
        w.push_notification(Notification::warning(reason), cx);
        cx.notify();
    }
}

#[cfg(all(test, feature = "ui-tests", unix))]
mod tests {
    use super::Desktop;
    use gpui_kit::{
        AppContext as _, Entity, TestAppContext, VisualTestContext, component::Root,
        test::TestWindowExt as _,
    };
    use std::{os::unix::fs::DirBuilderExt, path::PathBuf};
    use telegram_core::{AuthStage, Command, DcMode, Event};
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let parent = std::env::temp_dir().join(format!(
                "sedge-switch-fixture-{}-{nonce}",
                std::process::id()
            ));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&parent)
                .unwrap();
            Self(parent)
        }
        fn base(&self, dc: DcMode) -> PathBuf {
            self.0.join(dc.base_name())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn ready(
        cx: &mut TestAppContext,
        fixture: &Fixture,
        dc: DcMode,
    ) -> (
        Entity<Desktop>,
        VisualTestContext,
        async_channel::Receiver<Command>,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::init);
        cx.update(crate::navigation::init);
        cx.update(crate::reactions::init);
        let mut app = None;
        let (tx, rx) = async_channel::bounded(32);
        let base = fixture.base(dc);
        let (_root, cx) = cx.add_window_view(|w, cx| {
            let desktop = cx.new(|cx| Desktop::new_with_dc(w, cx, dc));
            desktop.update(cx, |view, cx| {
                view.account.profile_base = Ok(base);
                view.commands = Some(tx);
                view.receive_fixture(Event::Auth(AuthStage::Ready), w, cx);
            });
            app = Some(desktop.clone());
            Root::new(desktop, w, cx)
        });
        cx.update(|w, cx| w.render_frame(cx));
        (app.unwrap(), cx.clone(), rx)
    }
    fn drain(rx: &async_channel::Receiver<Command>) -> Vec<Command> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }
    #[gpui_kit::test]
    fn switch_needs_review_native_completion_then_explicit_open_and_resets_old_profile(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new();
        let (app, mut v, rx) = ready(cx, &fixture, DcMode::Test);
        v.update(|w, cx| {
            app.update(cx, |ui, cx| {
                ui.account
                    .api_id
                    .update(cx, |s, cx| s.set_value("123", w, cx));
                ui.account
                    .api_hash
                    .update(cx, |s, cx| s.set_value("fixture", w, cx));
                ui.conversation.select(777);
                ui.conversation
                    .record_edit(777, "Private fixture draft".into());
                ui.composer
                    .update(cx, |s, cx| s.set_value("Private fixture draft", w, cx));
                ui.review_profile_switch(w, cx);
                assert!(ui.profile_switch.review.is_some());
            });
            w.render_frame(cx);
            assert!(w.find("confirm-profile-switch").visible());
            w.click("switch-profile-choice", cx);
            w.render_frame(cx);
            assert!(w.find("popup-menu").visible());
        });
        v.simulate_keystrokes("down enter");
        v.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(
                app.read(cx)
                    .profile_switch
                    .review
                    .as_ref()
                    .and_then(|r| r.choice.as_ref().map(|p| p.id)),
                Some(1),
                "actual keyboard selection must choose the unused local slot"
            );
            assert_eq!(
                app.read(cx).conversation.draft(777),
                "Private fixture draft"
            );
            w.click("confirm-profile-switch", cx);
            assert!(app.read(cx).profile_switch.pending());
            assert_eq!(app.read(cx).account.profile, 0);
            assert_eq!(app.read(cx).stage, Some(AuthStage::Ready));
            assert!(app.read(cx).disconnecting);
        });
        let commands = drain(&rx);
        assert_eq!(
            commands
                .iter()
                .filter(|c| matches!(c, Command::CloseForProfileSwitch { .. }))
                .count(),
            1
        );
        assert!(commands.iter().all(|c| !matches!(
            c,
            Command::SignOut | Command::Shutdown | Command::Phone(_) | Command::Code(_)
        )));
        v.update(|w, cx| {
            let epoch = app.read(cx).session_id();
            app.update(cx, |ui, cx| ui.worker_stopped(true, w, cx));
            w.render_frame(cx);
            let ui = app.read(cx);
            assert_eq!(ui.stage, None);
            assert_eq!(ui.account.profile, 1);
            assert_eq!(ui.account.dc, DcMode::Test);
            assert!(ui.account.fresh_profile);
            assert!(ui.account.profile_selection.is_some());
            assert!(ui.commands.is_none());
            assert!(ui.session_id() != epoch);
            assert!(ui.conversation.chat_id.is_none());
            assert!(ui.conversation.messages.is_empty());
            assert!(ui.conversation.draft(777).is_empty());
            assert!(ui.composer.read(cx).value().is_empty());
            assert!(ui.account.api_id.read(cx).value().is_empty());
            assert!(ui.account.api_hash.read(cx).value().is_empty());
            assert!(!ui.account.selected_path().unwrap().exists());
            assert!(w.find("account-submit").visible());
        });
        assert!(drain(&rx).is_empty());
        // An independent local process could occupy the selected empty slot
        // while the old worker closes. The retained ticket must not be recast
        // as an existing profile by the later explicit Open session.
        v.update(|_, cx| {
            let target = app.read(cx).account.selected_path().unwrap();
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&target)
                .unwrap();
            app.update(cx, |ui, cx| {
                assert!(ui.preflight_profile(cx).is_none());
                assert!(ui.account.storage_warning.is_some());
                assert!(ui.commands.is_none());
                assert!(ui.stage.is_none());
                assert!(!target.join("database.key").exists());
                assert!(!target.join(".session.lock").exists());
            });
        });
        assert!(drain(&rx).is_empty());
    }
    #[gpui_kit::test]
    fn switch_rejection_stays_old_and_unverified_exit_never_selects_target(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new();
        let (app, mut v, rx) = ready(cx, &fixture, DcMode::Production);
        v.update(|w, cx| {
            app.update(cx, |ui, cx| ui.review_profile_switch(w, cx));
            let serial = app.read(cx).profile_switch.sequence;
            app.update(cx, |ui, cx| {
                ui.choose_switch_profile(serial, None, cx);
                ui.confirm_profile_switch(serial, w, cx);
                assert!(ui.profile_switch.pending());
                ui.profile_switch_rejected(serial + 1, "Stale fixture".into(), w, cx);
                assert!(ui.profile_switch.pending());
                ui.profile_switch_rejected(serial, "Pending native work".into(), w, cx);
                assert!(!ui.profile_switch.pending());
                assert!(ui.workspace_ready());
                assert_eq!(ui.account.profile, 0);
                ui.review_profile_switch(w, cx);
                let serial = ui.profile_switch.sequence;
                ui.choose_switch_profile(serial, None, cx);
                ui.confirm_profile_switch(serial, w, cx);
                assert!(ui.profile_switch.pending());
                ui.worker_stopped(false, w, cx);
                assert!(ui.account.restart_required);
                assert_eq!(ui.account.profile, 0);
                assert!(!ui.workspace_ready());
                assert!(ui.commands.is_none());
                assert!(!ui.profile_switch.pending());
                assert!(!ui.account.selected_path().unwrap().exists());
            });
            w.render_frame(cx);
            assert!(w.try_find("reconnect").is_none());
        });
        assert!(drain(&rx).iter().all(|c| !matches!(c, Command::SignOut)));
    }
    #[test]
    #[ignore = "Requires actual offscreen Vulkan renderer and SEDGE_VISUAL_DIR; synthetic local profiles only"]
    fn render_local_profile_switch_offscreen() {
        use gpui_kit::{
            Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
            component::{Theme, ThemeMode},
            px, size,
        };
        use std::{
            future::Future as _,
            sync::Arc,
            task::{Context as TaskContext, Poll, Waker},
        };
        let fixture = Fixture::new();
        let out = PathBuf::from(std::env::var_os("SEDGE_VISUAL_DIR").expect("SEDGE_VISUAL_DIR"));
        assert!(out.is_absolute() && out.is_dir());
        for (name, width, height, dark) in [
            (
                "local-profile-switch-review-desktop-light-fixture",
                1000,
                720,
                false,
            ),
            (
                "local-profile-switch-review-compact-dark-fixture",
                460,
                620,
                true,
            ),
        ] {
            let mut app = HeadlessAppContext::with_platform(
                gpui_kit::platform::current_platform(true).text_system(),
                Arc::new(crate::attachments::SedgeAssets),
                gpui_kit::platform::current_headless_renderer,
            );
            app.update(gpui_kit::init);
            app.update(crate::theme::init);
            app.update(crate::navigation::init);
            app.update(crate::reactions::init);
            app.update(|cx| {
                cx.set_reduce_motion(true);
                Theme::change(
                    if dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    },
                    None,
                    cx,
                );
            });
            let open = app.update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds {
                            origin: Default::default(),
                            size: size(px(width as f32), px(height as f32)),
                        })),
                        show: false,
                        focus: false,
                        ..Default::default()
                    },
                    cx,
                    |w, cx| cx.new(|cx| Desktop::new(w, cx)),
                )
            });
            app.run_until_parked();
            let mut open = std::pin::pin!(open);
            let Poll::Ready(Ok((handle, view))) = open
                .as_mut()
                .poll(&mut TaskContext::from_waker(Waker::noop()))
            else {
                panic!("No actual native offscreen window")
            };
            app.simulate_window_scale_factor_change(handle, 1.);
            let (tx, rx) = async_channel::bounded(32);
            app.update_window(handle, |_, w, cx| {
                view.update(cx, |ui, cx| {
                    ui.account.profile_base = Ok(fixture.base(DcMode::Production));
                    ui.commands = Some(tx);
                    ui.receive_fixture(Event::Auth(AuthStage::Ready), w, cx);
                    ui.review_profile_switch(w, cx);
                    let serial = ui.profile_switch.sequence;
                    ui.choose_switch_profile(serial, None, cx);
                });
                w.render_frame(cx);
            })
            .unwrap();
            app.run_until_parked();
            app.update_window(handle, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.find("switch-profile-choice").visible());
                assert!(w.find("confirm-profile-switch").visible());
                assert!(!view.read(cx).profile_switch.pending());
            })
            .unwrap();
            assert!(
                drain(&rx).iter().all(|c| !matches!(
                    c,
                    Command::CloseForProfileSwitch { .. } | Command::SignOut
                ))
            );
            let frame = app
                .capture_screenshot(handle)
                .expect("Native switch review");
            assert_eq!(frame.dimensions(), (width, height));
            frame
                .save(out.join(format!("{name}.png")))
                .expect("Save actual fixture");
        }
    }
}
