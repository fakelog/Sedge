//! Session-scoped, privacy-first desktop notifications. The only host payload
//! is static generic copy; TDLib identifiers stay inside this process.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{button::*, *},
    prelude::FluentBuilder as _,
    *,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
const ACTION_LIFETIME: Duration = Duration::from_secs(30);
use telegram_core::{Command, notification::Update};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Banner {
    group: i32,
    chat: i64,
    // Settings owner for this added notification, not the navigation target.
    settings_chat: i64,
    notification: i32,
    message: i64,
    // Only a locally known current chat may acquire a portal action.
    openable: bool,
}
#[derive(Default)]
pub(crate) struct Notifications {
    enabled: bool,
    pending: Option<(u64, bool)>,
    generation: u64,
    // TDLib notification IDs are globally persistent and monotone within an
    // account's notification state. Conservative watermark avoids replay of
    // previously inventoried groups; delayed older IDs may be skipped.
    max_id: i32,
    since: i64,
    seen_messages: VecDeque<(i64, i64)>,
    pub(crate) desired: Option<Banner>,
    problem: Option<&'static str>,
    sink: Option<native::Sink>,
    deferred: Option<native::Accepted>,
    deferred_timeout: Option<Task<()>>,
}
impl Notifications {
    pub(crate) fn switch_busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn has_deferred_action(&self) -> bool {
        self.deferred.is_some()
    }

    fn clear_deferred(&mut self) {
        self.deferred = None;
        self.deferred_timeout = None;
    }
    fn fresh(action: &native::Accepted, now: Instant, session: u64) -> bool {
        action.session == session
            && now
                .checked_duration_since(action.received)
                .is_some_and(|age| age < ACTION_LIFETIME)
    }
    fn expire(&mut self, now: Instant, session: u64) {
        if self
            .deferred
            .as_ref()
            .is_some_and(|a| !Self::fresh(a, now, session))
        {
            self.clear_deferred();
        }
    }
    fn clear_matching_deferred(&mut self, matches: impl FnOnce(Banner) -> bool) {
        if self.deferred.as_ref().is_some_and(|a| matches(a.banner)) {
            self.clear_deferred();
        }
    }
    fn replace(&mut self, target: Option<Banner>) {
        if self.desired != target {
            self.clear_deferred();
            self.desired = target;
            if let Some(sink) = &mut self.sink {
                sink.replace(target);
            }
        }
    }
    pub(crate) fn reset(&mut self) {
        self.replace(None);
        self.sink = None;
        // Preserve monotonic config correlation across authorization changes.
        let generation = self.generation;
        *self = Self {
            generation,
            ..Self::default()
        };
    }
    fn disable(&mut self) {
        self.clear_deferred();
        self.enabled = false;
        self.replace(None);
    }
    fn settle(&mut self, generation: u64, enabled: bool, result: Result<(), String>) {
        if self.pending != Some((generation, enabled)) {
            return;
        }
        self.pending = None;
        if result.is_ok() {
            self.enabled = enabled;
            self.problem = None;
        } else {
            self.disable();
            self.problem = Some(
                "Telegram's notification configuration did not complete. Desktop alerts are off.",
            );
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn sent_fixture(&self) -> Option<Banner> {
        self.sink.as_ref().and_then(native::Sink::target)
    }
    fn suppress_current(&mut self, visible: Option<i64>) {
        self.clear_matching_deferred(|b| Some(b.chat) == visible);
        if self.desired.is_some_and(|b| Some(b.chat) == visible) {
            self.replace(None);
        }
    }
    fn observe(&mut self, update: Update, visible: Option<i64>, ready: bool, known: bool) {
        self.suppress_current(visible);
        match update {
            Update::Baseline { max_id } => {
                self.clear_deferred();
                self.max_id = self.max_id.max(max_id);
                self.replace(None);
            }
            Update::Changed { group_id, entry } => {
                self.max_id = self.max_id.max(entry.id);
                // An edit cannot create a new alert. Remove the exact old alert
                // if its source is no longer eligible or changed identity.
                let invalid = |b: Banner| {
                    b.group == group_id
                        && b.notification == entry.id
                        && Some(b.message) != entry.message_id
                };
                self.clear_matching_deferred(invalid);
                if self.desired.is_some_and(invalid) {
                    self.replace(None);
                }
            }
            Update::Mute { chat_id } => {
                // TDLib's settings chat governs this notification. Mention and
                // reply alerts may belong to a muted group but use a separate
                // peer's settings. Keep their exact conversation target for Open.
                let muted = |b: Banner| chat_id.is_none() || chat_id == Some(b.settings_chat);
                self.clear_matching_deferred(muted);
                if self.desired.is_some_and(muted) {
                    self.replace(None);
                }
            }
            Update::Group {
                group_id,
                chat_id,
                settings_chat_id,
                total_count,
                alert,
                added,
                removed,
            } => {
                let invalid = |b: Banner| {
                    b.group == group_id
                        && (b.chat != chat_id
                            || total_count == 0
                            || removed.contains(&b.notification))
                };
                self.clear_matching_deferred(invalid);
                if self.desired.is_some_and(invalid) {
                    self.replace(None);
                }
                let mut latest = None;
                for item in added {
                    let fresh_id = item.id > self.max_id;
                    self.max_id = self.max_id.max(item.id);
                    let Some(message) = item.message_id else {
                        continue;
                    };
                    let seen = self.seen_messages.contains(&(chat_id, message));
                    if !seen {
                        if self.seen_messages.len() == 1024 {
                            self.seen_messages.pop_front();
                        }
                        self.seen_messages.push_back((chat_id, message));
                    }
                    if ready
                        && self.enabled
                        && fresh_id
                        && !seen
                        && alert
                        && total_count > 0
                        && i64::from(item.date) >= self.since
                        && Some(chat_id) != visible
                        && !removed.contains(&item.id)
                    {
                        latest = Some(Banner {
                            group: group_id,
                            chat: chat_id,
                            settings_chat: settings_chat_id,
                            notification: item.id,
                            message,
                            openable: known,
                        });
                    }
                }
                // One generic desktop banner, not a separate toast for each
                // message in a burst. Superseded banners are withdrawn.
                if let Some(banner) = latest {
                    self.replace(Some(banner));
                }
            }
        }
    }
}
impl Desktop {
    pub(crate) fn reconcile_notifications(&mut self, w: &Window) {
        let session = self.session_id();
        self.notifications.expire(Instant::now(), session);
        if !self.workspace_ready() || self.profile_switch.pending() {
            self.notifications.disable();
            self.notifications.pending = None;
        } else {
            let visible = self.notification_visible_chat(w);
            self.notifications.suppress_current(visible);
        }
    }
    fn notification_visible_chat(&self, w: &Window) -> Option<i64> {
        if w.is_window_active()
            && w.visibility().is_visible()
            && !self.settings.visible()
            && (!Self::narrow(w) || !self.show_inbox)
        {
            self.thread_view
                .canonical_chat()
                .or(self.conversation.chat_id)
        } else {
            None
        }
    }
    fn notification_known_chat(&self, chat: i64, cx: &App) -> bool {
        chat != 0 && self.inbox.read(cx).delegate().title(chat).is_some()
    }
    pub(crate) fn receive_notification(&mut self, update: Update, w: &Window, cx: &App) {
        let visible = self.notification_visible_chat(w);
        let ready = self.workspace_ready() && !self.profile_switch.pending();
        let known = matches!(&update, Update::Group { chat_id, .. } if self.notification_known_chat(*chat_id, cx));
        self.notifications.observe(update, visible, ready, known);
    }
    // Notification clicks must never dismiss another review, disturb input
    // composition, or interrupt physically submitted work. This is a normal
    // local conversation open only, and only with natural foreground focus.
    fn notification_context_free(&self, chat: i64, w: &mut Window, cx: &mut Context<Self>) -> bool {
        w.is_window_active()
            && w.visibility().is_visible()
            && self.workspace_ready()
            && self.notification_known_chat(chat, cx)
            && !self.profile_switch_busy()
            && !self.cache_busy()
            && !self.contact_cards.active_work()
            && !self.locations.busy()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.contacts.export_scope_blocked()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !crate::navigation::composing(w, cx)
    }
    fn notification_open_safe(&self, chat: i64, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.notification_context_free(chat, w, cx)
            && self.navigation.workspace.contains_focused(w, cx)
    }
    pub(super) fn receive_notification_sink(
        &mut self,
        session: u64,
        prefix: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session_id() != session {
            return;
        }
        let Some(sink) = self
            .notifications
            .sink
            .as_mut()
            .filter(|s| s.belongs_to(session, prefix))
        else {
            return;
        };
        let updates = sink.updates();
        if updates.problem {
            self.notifications.problem = Some(
                "The desktop notification service could not complete a request. Alerts may be unavailable.",
            );
        }
        if updates.lost {
            // No pending callback or deferred navigation survives a lost
            // subscription. Reissue current alert as a plain generic one
            // with a fresh ID; serialized Remove precedes another Add.
            self.notifications.clear_deferred();
            let desired = self.notifications.desired;
            if updates.reissue {
                if let Some(s) = self.notifications.sink.as_mut() {
                    s.replace(desired);
                }
            }
        }
        if let Some(action) = updates.action {
            self.accept_notification_action(action, w, cx);
        }
        cx.notify();
    }
    fn accept_notification_action(
        &mut self,
        action: native::Accepted,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        if self.notifications.desired != Some(action.banner)
            || action.session != self.session_id()
            || !self.notifications.enabled
            || !action.banner.openable
        {
            return;
        }
        // Consume and withdraw once, even if the UI callback was delayed
        // until expiry or the current workspace can no longer open it.
        let chat = action.banner.chat;
        self.notifications.replace(None);
        if !self.workspace_ready()
            || self.profile_switch.pending()
            || self.notifications.pending.is_some()
            || !Notifications::fresh(&action, now, self.session_id())
            || !self.notification_known_chat(chat, cx)
        {
            return;
        }
        if self.notification_visible_chat(w) == Some(chat) {
            return;
        }
        if self.notification_open_safe(chat, w, cx) {
            self.open_chat(chat, w, cx);
            return;
        }
        // Do not force activation. Retain one exact user request only for a
        // short time; foreground activation itself must never open a chat.
        let wait = ACTION_LIFETIME.saturating_sub(now.duration_since(action.received));
        let id = action.id.clone();
        let session = action.session;
        self.notifications.deferred = Some(action);
        let timer = cx.background_executor().timer(wait);
        self.notifications.deferred_timeout = Some(cx.spawn_in(w, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, _, cx| {
                if this.session_id() == session
                    && this
                        .notifications
                        .deferred
                        .as_ref()
                        .is_some_and(|a| a.id == id)
                {
                    this.notifications.clear_deferred();
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
    fn notification_deferred_current(&self, id: &str, session: u64, now: Instant) -> Option<i64> {
        let a = self.notifications.deferred.as_ref()?;
        (self.workspace_ready()
            && self.notifications.enabled
            && self.notifications.pending.is_none()
            && self.session_id() == session
            && a.id == id
            && a.banner.openable
            && Notifications::fresh(a, now, session))
        .then_some(a.banner.chat)
    }
    fn open_deferred_notification(
        &mut self,
        id: &str,
        session: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.notification_deferred_current(id, session, Instant::now()) else {
            return;
        };
        if !self.notification_context_free(chat, w, cx) {
            return;
        }
        self.notifications.clear_deferred();
        self.open_chat(chat, w, cx);
        cx.notify();
    }
    fn dismiss_deferred_notification(
        &mut self,
        id: &str,
        session: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.notification_deferred_current(id, session, Instant::now()) {
            if self.notification_context_free(chat, w, cx) {
                self.notifications.clear_deferred();
                cx.notify();
            }
        }
    }
    pub(crate) fn deferred_notification_strip(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let a = self.notifications.deferred.as_ref()?;
        let chat = self.notification_deferred_current(&a.id, a.session, Instant::now())?;
        if !self.notification_context_free(chat, w, cx) {
            return None;
        }
        let id = a.id.clone();
        let dismiss = id.clone();
        let session = a.session;
        let narrow = Self::narrow(w);
        Some(
            v_flex()
                .id("deferred-notification-strip")
                .test_support()
                .flex_none()
                .w_full()
                .px_3()
                .py_2()
                .gap_2()
                .bg(cx.theme().muted)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .when(narrow, |v| v.flex_wrap())
                        .child(
                            div()
                                .min_w_0()
                                .when(!narrow, |v| v.flex_1())
                                .text_sm()
                                .id("deferred-notification-description")
                                .role(Role::Label)
                                .aria_value("Open the message alert?")
                                .child("Open the message alert?")
                                .test_support(),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_none()
                                .child(
                                    Button::new("deferred-notification-open")
                                        .small()
                                        .primary()
                                        .label("Open")
                                        .accessibility_label("Open chat from notification")
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.open_deferred_notification(&id, session, w, cx)
                                        })),
                                )
                                .child(
                                    Button::new("deferred-notification-dismiss")
                                        .small()
                                        .label("Dismiss")
                                        .accessibility_label("Dismiss notification request")
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.dismiss_deferred_notification(
                                                &dismiss, session, w, cx,
                                            )
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn notification_fixture_ack(&self) -> Option<String> {
        self.notifications.sink.as_ref()?.fixture_ack()
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn notification_fixture_id(&self) -> Option<String> {
        self.notifications.sink.as_ref()?.fixture_id()
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn notification_fixture_deferred(&self, id: &str, chat: i64) -> bool {
        self.notifications.deferred.as_ref().is_some_and(|a| {
            a.id == id
                && a.banner.chat == chat
                && a.session == self.session_id()
                && Notifications::fresh(a, Instant::now(), self.session_id())
        })
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn notification_fixture_click(
        &mut self,
        id: &str,
        action: &str,
        received: Instant,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sink) = self.notifications.sink.as_ref() else {
            return;
        };
        let (session, prefix) = sink.fixture_identity();
        sink.fixture_claim(id, action, received);
        self.receive_notification_sink(session, &prefix, w, cx);
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn notification_fixture_legacy(&mut self) {
        if let Some(s) = self.notifications.sink.as_ref() {
            s.fixture_legacy();
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn notification_fixture_lost(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sink) = self.notifications.sink.as_ref() else {
            return;
        };
        let (session, prefix) = sink.fixture_identity();
        sink.fixture_lost();
        self.receive_notification_sink(session, &prefix, w, cx);
    }

    pub(crate) fn receive_notification_config(
        &mut self,
        generation: u64,
        enabled: bool,
        result: Result<(), String>,
    ) {
        if self.workspace_ready() {
            self.notifications.settle(generation, enabled, result);
        }
    }
    fn toggle_notifications(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.notifications_visible()
            || !self.workspace_ready()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || matches!(self.notifications.pending, Some((_, false)))
        {
            return;
        }
        let enabled = !self.notifications.enabled && self.notifications.pending.is_none();
        if enabled && self.notifications.sink.is_none() {
            match native::Sink::new(self.session_id(), w, cx) {
                Ok(sink) => self.notifications.sink = Some(sink),
                Err(()) => {
                    self.notifications.problem =
                        Some("Desktop notification setup failed. Alerts remain off.");
                    cx.notify();
                    return;
                }
            }
        }
        // When switching off, prevent new alerts immediately, even if TDLib
        // rejects the local configuration request.
        if !enabled {
            self.notifications.disable();
        }
        let Some(generation) = self.notifications.generation.checked_add(1) else {
            self.notifications.disable();
            cx.notify();
            return;
        };
        self.notifications.generation = generation;
        self.notifications.pending = None;
        self.notifications.problem = None;
        self.notifications.since = jiff::Timestamp::now().as_second();
        if self.command(
            Command::DesktopNotifications {
                generation,
                enabled,
            },
            cx,
        ) {
            self.notifications.pending = Some((generation, enabled));
        } else {
            self.notifications.disable();
            self.notifications.problem =
                Some("Notification configuration could not be queued. Alerts are off.");
        }
        cx.notify();
    }

    pub(crate) fn notifications_settings_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = &self.notifications;
        let status = match n.pending {
            Some((_, true)) => "Enabling Telegram notification groups…",
            Some((_, false)) => "Turning off desktop alerts…",
            None if n.enabled => "On for this session",
            None => "Off",
        };
        let can_enable = !n.enabled && n.pending.is_none();
        let cancel = matches!(n.pending, Some((_, true)));
        v_flex().gap_4()
            .child(div().text_xl().font_semibold().child("Notifications"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Get a private desktop alert when an eligible new Telegram message arrives outside the chat you are viewing."))
            .child(v_flex().gap_2()
                .child(h_flex().items_center().gap_3()
                    .child(v_flex().flex_1().min_w_0().gap_1()
                        .child(div().font_semibold().child("Desktop message alerts"))
                        .child(div().id("notification-status").test_support().text_sm()
                            .text_color(cx.theme().muted_foreground).child(status)))
                    .child(Button::new("toggle-notifications")
                        .label(if cancel {"Cancel"} else if can_enable {"Turn on"} else {"Turn off"})
                        .accessibility_label(if cancel {"Cancel enabling desktop alerts"} else if can_enable {"Turn desktop alerts on"}else{"Turn desktop alerts off"})
                        .when(can_enable,|b|b.primary())
                        .disabled(!self.settings.notifications_visible() || matches!(n.pending,Some((_,false))))
                        .on_click(cx.listener(|this,_,w,cx|this.toggle_notifications(w,cx)))))
                .when_some(n.problem,|d,problem|d.child(div().id("notification-error").test_support().text_sm()
                    .text_color(cx.theme().danger).child(problem))))
            .child(v_flex().gap_2()
                .child(div().text_sm().font_semibold().child("Private by design"))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Alerts contain only “New Telegram message”. No sender, chat, message preview or reply action is shared with your desktop. Sedge skips silent notifications. Telegram may apply another chat’s settings to mentions or replies."))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("If the desktop supports notification actions, a click can open a known chat. An inactive-window click waits up to 30 seconds for you to return and choose Open. Older or unavailable action services show plain alerts only."))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Alerts start off each time you connect. Your desktop may suppress alerts or retain a generic alert in its history.")))
            .into_any_element()
    }
}

#[path = "notification_portal.rs"]
mod native;

#[cfg(test)]
mod tests {
    use super::Notifications;
    use telegram_core::notification::{Entry, Update};
    fn update(id: i32, chat: i64, message: i64, date: i32, alert: bool) -> Update {
        Update::Group {
            group_id: 1,
            chat_id: chat,
            settings_chat_id: chat,
            total_count: 1,
            alert,
            added: vec![Entry {
                id,
                date,
                message_id: Some(message),
            }],
            removed: vec![],
        }
    }
    fn enabled() -> Notifications {
        Notifications {
            enabled: true,
            since: 100,
            ..Default::default()
        }
    }
    #[test]
    fn alert_eligibility_uses_real_group_and_session_not_unread_history() {
        let mut n = Notifications::default();
        n.observe(update(1, 1, 10, 100, true), None, true, true);
        assert!(n.desired.is_none());
        n.enabled = true;
        n.since = 100;
        n.observe(Update::Baseline { max_id: 3 }, None, true, true);
        n.observe(update(2, 1, 20, 100, true), None, true, true);
        n.observe(update(4, 1, 40, 99, true), None, true, true);
        n.observe(update(5, 1, 50, 100, false), None, true, true);
        n.observe(update(6, 1, 60, 100, true), Some(1), true, true);
        n.observe(update(7, 2, 70, 100, true), None, false, true);
        assert!(n.desired.is_none());
        n.observe(update(8, 2, 80, 100, true), None, true, true);
        assert_eq!(n.desired.unwrap().notification, 8);
        n.observe(update(9, 2, 80, 100, true), None, true, true);
        assert_eq!(n.desired.unwrap().notification, 8);
        n.observe(update(9, 2, 900, 100, true), None, true, true);
        assert_eq!(n.desired.unwrap().notification, 8);
    }
    #[test]
    fn only_exact_removal_edit_and_visibility_withdraw_banner() {
        let mut n = enabled();
        n.observe(update(1, 2, 10, 100, true), None, true, true);
        n.observe(
            Update::Group {
                group_id: 7,
                chat_id: 2,
                settings_chat_id: 2,
                total_count: 0,
                alert: false,
                added: vec![],
                removed: vec![1],
            },
            None,
            true,
            true,
        );
        assert!(n.desired.is_some());
        n.observe(
            Update::Changed {
                group_id: 1,
                entry: Entry {
                    id: 1,
                    date: 100,
                    message_id: Some(10),
                },
            },
            None,
            true,
            true,
        );
        assert!(n.desired.is_some());
        n.observe(
            Update::Changed {
                group_id: 1,
                entry: Entry {
                    id: 1,
                    date: 100,
                    message_id: Some(99),
                },
            },
            None,
            true,
            true,
        );
        assert!(n.desired.is_none());
        n.observe(update(2, 1, 20, 100, true), None, true, true);
        n.observe(Update::Mute { chat_id: Some(77) }, None, true, true);
        assert!(n.desired.is_some());
        n.suppress_current(Some(1));
        assert!(n.desired.is_none());
        n.observe(update(3, 1, 30, 100, true), None, true, true);
        n.observe(
            Update::Group {
                group_id: 1,
                chat_id: 1,
                settings_chat_id: 1,
                total_count: 2,
                alert: false,
                added: vec![],
                removed: vec![3],
            },
            None,
            true,
            true,
        );
        assert!(n.desired.is_none());
        n.observe(update(4, 1, 40, 100, true), None, true, true);
        n.disable();
        n.observe(update(5, 1, 50, 100, true), None, true, true);
        assert!(n.desired.is_none());
    }
    fn distinct_settings_alert(id: i32) -> Update {
        let mut delta = update(id, -77, i64::from(id) << 20, 100, true);
        let Update::Group {
            settings_chat_id, ..
        } = &mut delta
        else {
            unreachable!()
        };
        *settings_chat_id = 22;
        delta
    }
    #[test]
    fn per_chat_mute_applies_to_recorded_settings_owner_not_message_location() {
        let mut n = enabled();
        // Viewing the governing peer chat is not viewing the group message.
        n.observe(distinct_settings_alert(1), Some(22), true, true);
        let b = n.desired.expect("native eligible mention");
        assert_eq!((b.chat, b.settings_chat), (-77, 22));
        n.observe(Update::Mute { chat_id: Some(-77) }, Some(22), true, true);
        assert_eq!(n.desired, Some(b));
        n.observe(Update::Mute { chat_id: Some(999) }, None, true, true);
        assert_eq!(n.desired, Some(b));
        // Settings owner is per added batch. Inventory-only updates don't
        // replace the exact old banner's settings owner with the group's ID.
        n.observe(
            Update::Group {
                group_id: 1,
                chat_id: -77,
                settings_chat_id: -77,
                total_count: 1,
                alert: false,
                added: vec![],
                removed: vec![],
            },
            None,
            true,
            true,
        );
        assert_eq!(n.desired, Some(b));
        n.observe(Update::Mute { chat_id: Some(22) }, None, true, true);
        assert!(n.desired.is_none());
        n.observe(distinct_settings_alert(2), None, true, true);
        n.suppress_current(Some(-77));
        assert!(
            n.desired.is_none(),
            "viewing the actual conversation suppresses the alert"
        );
        n.observe(update(3, -77, 30, 100, true), None, true, true);
        n.observe(Update::Mute { chat_id: Some(-77) }, None, true, true);
        assert!(
            n.desired.is_none(),
            "ordinary group settings still govern ordinary alerts"
        );
        n.observe(distinct_settings_alert(4), None, true, true);
        n.observe(Update::Mute { chat_id: None }, None, true, true);
        assert!(n.desired.is_none(), "scope mute remains conservative");
    }
    #[test]
    fn deferred_open_retains_both_native_ids_and_exact_revoke_authority() {
        let now = std::time::Instant::now();
        for (mute, should_clear) in [
            (Some(-77), false),
            (Some(999), false),
            (Some(22), true),
            (None, true),
        ] {
            let mut n = enabled();
            n.observe(distinct_settings_alert(1), None, true, true);
            let banner = n.desired.unwrap();
            n.replace(None);
            n.deferred = Some(super::native::Accepted {
                banner,
                id: "synthetic-mention".into(),
                received: now,
                session: 1,
            });
            n.observe(Update::Mute { chat_id: mute }, None, true, true);
            if should_clear {
                assert!(n.deferred.is_none());
            } else {
                let action = n.deferred.as_ref().expect("same deferred request");
                assert_eq!(action.banner, banner);
                assert_eq!((action.banner.chat, action.banner.settings_chat), (-77, 22));
                n.suppress_current(Some(22));
                assert!(n.deferred.is_some());
                n.suppress_current(Some(-77));
                assert!(n.deferred.is_none());
            }
        }
    }
    #[test]
    fn stale_confirmation_cannot_enable_a_new_session_or_disabled_request() {
        let mut n = Notifications::default();
        n.pending = Some((4, true));
        n.settle(3, true, Ok(()));
        assert!(!n.enabled);
        n.settle(4, true, Ok(()));
        assert!(n.enabled);
        n.reset();
        n.settle(4, true, Ok(()));
        assert!(!n.enabled);
    }
    fn deferred(n: &mut Notifications, session: u64, now: std::time::Instant) {
        n.observe(update(1, 2, 10, 100, true), None, true, true);
        let banner = n.desired.unwrap();
        n.replace(None);
        n.deferred = Some(super::native::Accepted {
            banner,
            id: "synthetic-current".into(),
            received: now,
            session,
        });
    }
    #[test]
    fn deferred_exact_identity_removal_mute_supersession_and_expiry() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut n = enabled();
        deferred(&mut n, 1, now);
        assert!(n.deferred.is_some());
        n.observe(Update::Mute { chat_id: Some(77) }, None, true, true);
        assert!(n.deferred.is_some(), "unrelated mute has no authority");
        n.observe(
            Update::Changed {
                group_id: 1,
                entry: Entry {
                    id: 1,
                    date: 100,
                    message_id: Some(10),
                },
            },
            None,
            true,
            true,
        );
        assert!(n.deferred.is_some());
        n.observe(
            Update::Changed {
                group_id: 1,
                entry: Entry {
                    id: 1,
                    date: 100,
                    message_id: None,
                },
            },
            None,
            true,
            true,
        );
        assert!(n.deferred.is_none());
        for which in 0..5 {
            let mut n = enabled();
            deferred(&mut n, 1, now);
            match which {
                0 => n.observe(
                    Update::Group {
                        group_id: 1,
                        chat_id: 2,
                        settings_chat_id: 2,
                        total_count: 0,
                        alert: false,
                        added: vec![],
                        removed: vec![1],
                    },
                    None,
                    true,
                    true,
                ),
                1 => n.observe(Update::Mute { chat_id: Some(2) }, None, true, true),
                2 => n.observe(Update::Baseline { max_id: 1 }, None, true, true),
                3 => n.observe(update(2, 3, 20, 100, true), None, true, true),
                _ => n.suppress_current(Some(2)),
            }
            assert!(n.deferred.is_none());
        }
        let mut n = enabled();
        deferred(&mut n, 1, now);
        n.expire(now + Duration::from_secs(29), 1);
        assert!(n.deferred.is_some());
        n.expire(now + Duration::from_secs(30), 1);
        assert!(n.deferred.is_none());
        let mut n = enabled();
        deferred(&mut n, 1, now);
        n.expire(now, 2);
        assert!(n.deferred.is_none());
        let mut n = enabled();
        deferred(&mut n, 1, now);
        n.disable();
        assert!(n.deferred.is_none());
    }
}
