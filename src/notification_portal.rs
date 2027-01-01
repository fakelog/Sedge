//! Minimal XDG Notification portal v2 action adapter. No application-exported
//! action, activation token, chat ID, message ID, target or preview is sent.
use super::{Banner, Desktop};
use gpui_kit::*;
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

const OPEN_ACTION: &str = "sedge-open-notification";

#[derive(Clone, PartialEq, Eq)]
struct Delivery {
    id: String,
    actionable: bool,
}
#[derive(PartialEq, Eq)]
struct Claim {
    id: String,
    received: Instant,
}
#[derive(Default)]
struct Mailbox {
    wanted: Option<Delivery>,
    action_stream: bool,
    // Only a successful Add for the current delivery can arm its one-use
    // callback. This state is independent of whether the desktop showed it.
    armed: Option<String>,
    armed_once: Option<String>,
    offered_action: Option<String>,
    lost_delivery: Option<String>,
    claimed: Option<Claim>,
    problem: bool,
    lost: bool,
}
impl Mailbox {
    fn replace(&mut self, delivery: Option<Delivery>) {
        self.wanted = delivery;
        self.armed = None;
        self.armed_once = None;
        self.offered_action = None;
        self.claimed = None;
    }
    fn arm_after_add(&mut self, delivered: &Delivery, action_sent: bool) {
        if action_sent
            && self.action_stream
            && delivered.actionable
            && self.wanted.as_ref() == Some(delivered)
            && self.armed_once.as_ref() != Some(&delivered.id)
        {
            self.armed_once = Some(delivered.id.clone());
            self.armed = Some(delivered.id.clone());
        }
    }
    fn claim(&mut self, id: &str, action: &str, now: Instant) -> bool {
        if !self.action_stream
            || action != OPEN_ACTION
            || self.armed.as_deref() != Some(id)
            || !self
                .wanted
                .as_ref()
                .is_some_and(|d| d.actionable && d.id == id)
        {
            return false;
        }
        self.armed = None;
        self.claimed = Some(Claim {
            id: id.to_owned(),
            received: now,
        });
        true
    }
    fn lose_action_stream(&mut self) {
        self.action_stream = false;
        self.lost_delivery = self.offered_action.take();
        self.armed = None;
        self.claimed = None;
        self.lost = true;
    }
}
#[derive(Clone)]
pub(super) struct Accepted {
    pub(super) banner: Banner,
    pub(super) id: String,
    pub(super) received: Instant,
    pub(super) session: u64,
}
pub(super) struct NativeUpdates {
    pub(super) problem: bool,
    pub(super) lost: bool,
    pub(super) reissue: bool,
    pub(super) action: Option<Accepted>,
}

/// Owns only the latest alert. A random per-sink prefix and checked counter
/// make every portal ID unique, independently of native Telegram identity.
pub(super) struct Sink {
    prefix: String,
    session: u64,
    sequence: u64,
    target: Option<Banner>,
    delivery: Option<Delivery>,
    mailbox: Arc<Mutex<Mailbox>>,
    signal: Option<async_channel::Sender<()>>,
}
impl Sink {
    pub(super) fn new(session: u64, w: &mut Window, cx: &mut Context<Desktop>) -> Result<Self, ()> {
        #[cfg(test)]
        let prefix = {
            use std::sync::atomic::{AtomicU64, Ordering};
            static ID: AtomicU64 = AtomicU64::new(0);
            format!("synthetic-{}", ID.fetch_add(1, Ordering::Relaxed))
        };
        #[cfg(not(test))]
        let prefix = {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ())?;
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let mailbox = Arc::new(Mutex::new(Mailbox::default()));
        #[cfg(test)]
        let signal = {
            let _ = (w, cx);
            // Explicit synthetic Add acknowledgement is still needed before
            // a test callback can be claimed; no test connects to a portal.
            mailbox.lock().expect("notification mailbox").action_stream = true;
            None
        };
        #[cfg(not(test))]
        let signal = {
            let (signal, rx) = async_channel::bounded(1);
            let (wake, events) = async_channel::bounded(1);
            let desired = mailbox.clone();
            cx.background_executor()
                .spawn(async move { portal_worker(desired, rx, wake).await })
                .detach();
            let epoch_prefix = prefix.clone();
            cx.spawn_in(w, async move |view, cx| {
                while events.recv().await.is_ok() {
                    let _ = view.update_in(cx, |this, w, cx| {
                        this.receive_notification_sink(session, &epoch_prefix, w, cx);
                    });
                }
            })
            .detach();
            Some(signal)
        };
        Ok(Self {
            prefix,
            session,
            sequence: 0,
            target: None,
            delivery: None,
            mailbox,
            signal,
        })
    }
    pub(super) fn belongs_to(&self, session: u64, prefix: &str) -> bool {
        self.session == session && self.prefix == prefix
    }
    pub(super) fn replace(&mut self, target: Option<Banner>) {
        self.target = None;
        self.delivery = None;
        if let Some(banner) = target {
            if let Some(next) = self.sequence.checked_add(1) {
                self.sequence = next;
                self.target = Some(banner);
                self.delivery = Some(Delivery {
                    id: format!("sedge-{}-{next}", self.prefix),
                    actionable: banner.openable,
                });
            }
        }
        self.mailbox
            .lock()
            .expect("notification mailbox")
            .replace(self.delivery.clone());
        if let Some(signal) = &self.signal {
            let _ = signal.try_send(());
        }
    }
    pub(super) fn updates(&mut self) -> NativeUpdates {
        let mut m = self.mailbox.lock().expect("notification mailbox");
        let claimed = m.claimed.take();
        let action = claimed.and_then(|claim| {
            let delivery = self.delivery.as_ref()?;
            let banner = self.target?;
            (m.action_stream
                && banner.openable
                && m.wanted.as_ref() == Some(delivery)
                && delivery.id == claim.id
                && delivery.actionable)
                .then_some(Accepted {
                    banner,
                    id: claim.id,
                    received: claim.received,
                    session: self.session,
                })
        });
        let reissue = m.lost_delivery.take().is_some_and(|id| {
            m.wanted.as_ref().is_some_and(|d| d.id == id)
                && self.delivery.as_ref().is_some_and(|d| d.id == id)
        });
        NativeUpdates {
            reissue,
            problem: std::mem::take(&mut m.problem),
            lost: std::mem::take(&mut m.lost),
            action,
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn target(&self) -> Option<Banner> {
        self.target
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_ack(&self) -> Option<String> {
        let delivery = self.delivery.as_ref()?;
        let mut m = self.mailbox.lock().unwrap();
        let action_sent = m.action_stream && delivery.actionable;
        if action_sent {
            m.offered_action = Some(delivery.id.clone());
        }
        m.arm_after_add(delivery, action_sent);
        Some(delivery.id.clone())
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_id(&self) -> Option<String> {
        self.delivery.as_ref().map(|d| d.id.clone())
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_claim(&self, id: &str, action: &str, received: Instant) {
        self.mailbox.lock().unwrap().claim(id, action, received);
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_legacy(&self) {
        let mut m = self.mailbox.lock().unwrap();
        m.action_stream = false;
        m.armed = None;
        m.claimed = None;
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_lost(&self) {
        self.mailbox.lock().unwrap().lose_action_stream();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_identity(&self) -> (u64, String) {
        (self.session, self.prefix.clone())
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        self.mailbox
            .lock()
            .expect("notification mailbox")
            .replace(None);
        if let Some(signal) = &self.signal {
            signal.close();
        }
    }
}

fn report_problem(mailbox: &Mutex<Mailbox>, wake: &async_channel::Sender<()>) {
    mailbox.lock().expect("notification mailbox").problem = true;
    let _ = wake.try_send(());
}

/// A bounded serialized Add/Remove adapter. Never stack another alert after
/// uncertainty removing the old one, and never arm on ambiguous Add.
async fn run<F, Fut>(
    mailbox: Arc<Mutex<Mailbox>>,
    signal: async_channel::Receiver<()>,
    wake: async_channel::Sender<()>,
    mut request: F,
) where
    F: FnMut(String, bool, bool) -> Fut,
    Fut: std::future::Future<Output = Result<(), ()>>,
{
    let mut current: Option<Delivery> = None;
    loop {
        let open = signal.recv().await.is_ok();
        let target = mailbox.lock().expect("notification mailbox").wanted.clone();
        if current != target {
            if let Some(old) = current.take() {
                if request(old.id.clone(), false, false).await.is_err() {
                    current = Some(old);
                    report_problem(&mailbox, &wake);
                    if !open {
                        break;
                    }
                    continue;
                }
            }
            if let Some(next) = target.filter(|_| open) {
                let (still_current, action_sent) = {
                    let mut m = mailbox.lock().expect("notification mailbox");
                    let current = m.wanted.as_ref() == Some(&next);
                    let action = current && m.action_stream && next.actionable;
                    if action {
                        m.offered_action = Some(next.id.clone());
                    }
                    (current, action)
                };
                if still_current {
                    // Failure may mean the desktop retained a banner, but
                    // cannot establish a native action authority.
                    current = Some(next.clone());
                    if request(next.id.clone(), true, action_sent).await.is_ok() {
                        mailbox
                            .lock()
                            .expect("notification mailbox")
                            .arm_after_add(&next, action_sent);
                    } else {
                        report_problem(&mailbox, &wake);
                    }
                }
            }
        }
        if !open {
            break;
        }
    }
}

#[cfg(all(not(test), target_os = "linux"))]
async fn portal_timeout<T, F>(request: F) -> Result<T, ()>
where
    F: std::future::Future<Output = ashpd::Result<T>>,
{
    futures_lite::future::race(async { request.await.map_err(|_| ()) }, async {
        async_io::Timer::after(std::time::Duration::from_secs(5)).await;
        Err(())
    })
    .await
}

#[cfg(all(not(test), target_os = "linux"))]
async fn portal_request(
    proxy: &ashpd::desktop::notification::NotificationProxy,
    id: &str,
    add: bool,
    actionable: bool,
) -> Result<(), ()> {
    use ashpd::desktop::notification::Notification;
    if add {
        let note = Notification::new("Sedge").body("New Telegram message");
        // Non-app.* means ActionInvoked on the existing portal connection.
        // Do not export an application action or attach any target or token.
        let note = if actionable {
            note.default_action(OPEN_ACTION)
        } else {
            note
        };
        portal_timeout(proxy.add_notification(id, note)).await
    } else {
        portal_timeout(proxy.remove_notification(id)).await
    }
}

#[cfg(all(not(test), target_os = "linux"))]
async fn portal_worker(
    mailbox: Arc<Mutex<Mailbox>>,
    signal: async_channel::Receiver<()>,
    wake: async_channel::Sender<()>,
) {
    use ashpd::desktop::notification::NotificationProxy;
    use futures_lite::StreamExt as _;
    let proxy = match portal_timeout(NotificationProxy::new()).await {
        Ok(proxy) => proxy,
        Err(()) => {
            report_problem(&mailbox, &wake);
            // The connection was unavailable. Keep the original bounded
            // generic retry-on-explicit-state-change behavior. Never offer
            // an actionable notification without the existing v2 stream.
            run(mailbox, signal, wake, |id, add, _| async move {
                let proxy = portal_timeout(NotificationProxy::new()).await?;
                portal_request(&proxy, &id, add, false).await
            })
            .await;
            return;
        }
    };
    let proxy_ref = &proxy;
    if proxy.version() < 2 {
        run(mailbox, signal, wake, move |id, add, _| async move {
            portal_request(proxy_ref, &id, add, false).await
        })
        .await;
        return;
    }
    let stream = match portal_timeout(proxy.receive_action_invoked()).await {
        Ok(stream) => stream,
        Err(()) => {
            // Ordinary v1-style generic alerts still work.
            run(mailbox, signal, wake, move |id, add, _| async move {
                portal_request(proxy_ref, &id, add, false).await
            })
            .await;
            return;
        }
    };
    mailbox.lock().expect("notification mailbox").action_stream = true;
    let listening = mailbox.clone();
    let action_wake = wake.clone();
    let pump = async move {
        let mut stream = std::pin::pin!(stream);
        while let Some(action) = stream.next().await {
            // The exact current opaque ID and non-exported action name
            // are the only accepted fields. The v2 platform-data (including
            // activation token), any parameters and responses are ignored.
            if listening.lock().expect("notification mailbox").claim(
                action.id(),
                action.name(),
                Instant::now(),
            ) {
                let _ = action_wake.try_send(());
            }
        }
        // A dead stream can never provide an action again in this sink.
        // Withdraw/reissue any still-current alert without an action via
        // the UI mailbox. Do not cancel the serialized Remove worker.
        listening
            .lock()
            .expect("notification mailbox")
            .lose_action_stream();
        let _ = action_wake.try_send(());
        std::future::pending::<()>().await;
    };
    futures_lite::future::race(
        run(
            mailbox,
            signal,
            wake,
            move |id, add, actionable| async move {
                portal_request(proxy_ref, &id, add, actionable).await
            },
        ),
        pump,
    )
    .await;
}

#[cfg(all(not(test), not(target_os = "linux")))]
async fn portal_worker(
    mailbox: Arc<Mutex<Mailbox>>,
    signal: async_channel::Receiver<()>,
    wake: async_channel::Sender<()>,
) {
    run(mailbox, signal, wake, |_, _, _| async { Err(()) }).await;
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Delivery, Mailbox, OPEN_ACTION, run};
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };

    fn candidate(id: &str) -> Delivery {
        Delivery {
            id: id.into(),
            actionable: true,
        }
    }

    #[test]
    fn action_requires_exact_current_ack_v2_native_name_and_is_one_use() {
        let mut m = Mailbox::default();
        let d = candidate("opaque-fixture-1");
        m.replace(Some(d.clone()));
        let now = Instant::now();
        // V1/plain alerts and a not-yet-acknowledged v2 Add cannot act.
        m.arm_after_add(&d, true);
        assert!(!m.claim(&d.id, OPEN_ACTION, now));
        m.action_stream = true;
        assert!(!m.claim(&d.id, OPEN_ACTION, now));
        m.arm_after_add(&d, true);
        assert!(!m.claim("other-opaque-id", OPEN_ACTION, now));
        assert!(!m.claim(&d.id, "app.open", now));
        assert!(!m.claim(&d.id, "reply", now));
        assert!(m.claim(&d.id, OPEN_ACTION, now));
        assert!(!m.claim(&d.id, OPEN_ACTION, now));
        m.arm_after_add(&d, true);
        assert!(
            !m.claim(&d.id, OPEN_ACTION, now),
            "duplicate Add result cannot rearm a consumed callback"
        );
        assert_eq!(m.claimed.as_ref().unwrap().id, d.id);
        m.replace(Some(candidate("opaque-fixture-2")));
        assert!(m.claimed.is_none());
        assert!(!m.claim(&d.id, OPEN_ACTION, now));
    }

    #[test]
    fn action_stream_loss_and_late_serialized_add_never_rearm() {
        let mut m = Mailbox {
            action_stream: true,
            ..Mailbox::default()
        };
        let old = candidate("opaque-fixture-1");
        let new = candidate("opaque-fixture-2");
        m.replace(Some(old.clone()));
        m.replace(Some(new.clone()));
        m.arm_after_add(&old, true);
        assert!(!m.claim(&old.id, OPEN_ACTION, Instant::now()));
        m.arm_after_add(&new, true);
        assert!(m.claim(&new.id, OPEN_ACTION, Instant::now()));
        m.lose_action_stream();
        assert!(m.claimed.is_none());
        m.arm_after_add(&new, true);
        assert!(!m.claim(&new.id, OPEN_ACTION, Instant::now()));
        assert!(m.lost && !m.action_stream);
    }

    #[test]
    fn serialized_adapter_withdraws_stale_add_after_opt_out_during_call() {
        let initial = candidate("opaque-fixture-1");
        let mailbox = Arc::new(Mutex::new(Mailbox {
            wanted: Some(initial),
            action_stream: true,
            ..Default::default()
        }));
        let (signal, receiver) = async_channel::bounded(1);
        let (wake, _result) = async_channel::bounded(1);
        signal.try_send(()).unwrap();
        let mut calls = Vec::new();
        let state = mailbox.clone();
        futures_lite::future::block_on(run(mailbox, receiver, wake, |id, add, action| {
            calls.push((id.clone(), add, action));
            if add {
                let mut m = state.lock().unwrap();
                assert!(!m.claim(&id, OPEN_ACTION, Instant::now()));
                m.replace(None);
                signal.try_send(()).unwrap();
                signal.close();
            }
            std::future::ready(Ok(()))
        }));
        assert_eq!(
            calls,
            [
                ("opaque-fixture-1".into(), true, true),
                ("opaque-fixture-1".into(), false, false)
            ]
        );
        assert!(state.lock().unwrap().armed.is_none());
    }

    #[test]
    fn ambiguous_add_and_unknown_remove_do_not_arm_or_stack() {
        let mailbox = Arc::new(Mutex::new(Mailbox {
            wanted: Some(candidate("opaque-fixture-1")),
            action_stream: true,
            ..Default::default()
        }));
        let (signal, receiver) = async_channel::bounded(1);
        let (wake, result) = async_channel::bounded(1);
        signal.try_send(()).unwrap();
        let mut calls = Vec::new();
        let state = mailbox.clone();
        futures_lite::future::block_on(run(mailbox, receiver, wake, |id, add, action| {
            calls.push((id.clone(), add, action));
            let mut m = state.lock().unwrap();
            if add {
                assert!(!m.claim(&id, OPEN_ACTION, Instant::now()));
                m.replace(Some(candidate("opaque-fixture-2")));
                signal.try_send(()).unwrap();
            } else {
                m.replace(None);
                signal.close();
            }
            std::future::ready(Err(()))
        }));
        assert_eq!(
            calls,
            [
                ("opaque-fixture-1".into(), true, true),
                ("opaque-fixture-1".into(), false, false),
                ("opaque-fixture-1".into(), false, false)
            ]
        );
        assert!(result.try_recv().is_ok());
        assert!(state.lock().unwrap().armed.is_none());
    }

    #[test]
    fn generic_fallback_never_offers_action_for_v1_or_unknown_chat() {
        for (action_stream, actionable) in [(false, true), (true, false)] {
            let delivery = Delivery {
                id: "generic".into(),
                actionable,
            };
            let mailbox = Arc::new(Mutex::new(Mailbox {
                wanted: Some(delivery),
                action_stream,
                ..Default::default()
            }));
            let (signal, receiver) = async_channel::bounded(1);
            let (wake, _status) = async_channel::bounded(1);
            signal.try_send(()).unwrap();
            let state = mailbox.clone();
            futures_lite::future::block_on(run(mailbox, receiver, wake, |id, add, action| {
                assert!(!action);
                if add {
                    state.lock().unwrap().replace(None);
                    signal.close();
                }
                assert!(
                    !state
                        .lock()
                        .unwrap()
                        .claim(&id, OPEN_ACTION, Instant::now())
                );
                std::future::ready(Ok(()))
            }));
            assert!(state.lock().unwrap().armed.is_none());
        }
    }
}
