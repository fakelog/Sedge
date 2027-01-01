use super::*;
use crate::sponsored::{
    self as ad, BindingPermit, ClickPermit, Command as C, Event as E, Feed, Permit, Target,
};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Scope {
    chat: i64,
    generation: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Binding {
    scope: Scope,
    ui_generation: u64,
}
impl Binding {
    fn new(chat: i64, generation: u64, ui_generation: u64) -> Self {
        Self {
            scope: Scope { chat, generation },
            ui_generation,
        }
    }
    fn target(t: Target) -> Self {
        Self::new(t.chat_id, t.view_generation, t.ui_generation)
    }
}
/// A prevalidated sponsored view at the current single-request selector.
/// Its permit stays revocable until the final native view guard claims it.
struct ViewClaim {
    tag: u64,
    target: Target,
    permit: Permit,
}
#[derive(Default)]
pub(super) struct Sponsored {
    opened: Option<Scope>,
    advertised: Option<Scope>,
    latest_history: Option<Scope>,
    binding: Option<Binding>,
    binding_permit: Option<BindingPermit>,
    latest_binding: u64,
    fetching: Option<Binding>,
    fetch_wire: HashMap<Binding, Instant>,
    feed: Option<Feed>,
    // TDLib owns the five-minute cache. A local ID cannot gain extra lifetime
    // when a channel reopens or a previously hidden native reply arrives.
    expires: HashMap<(i64, i64), Instant>,
    queued: HashMap<Target, Permit>,
    view_claim: Option<ViewClaim>,
    viewed: HashSet<(i64, i64)>,
    clicked: HashSet<(i64, i64)>,
    click_serial: u64,
    click_wire: HashSet<(Target, u64)>,
}
const MAX_IDS: usize = 8192;
impl State {
    fn sponsored_identity_scope(&self, scope: Scope) -> bool {
        self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && !self.profile_identity_blocked()
            && self.native_visibility_identity().is_some()
            && (self.view.chat, self.view.generation) == (scope.chat, scope.generation)
            && self.sponsored.opened == Some(scope)
            && self.access.sponsored_channel(scope.chat)
    }
    fn sponsored_surface(&self, scope: Scope) -> bool {
        self.sponsored_identity_scope(scope)
            && self.sponsored.latest_history == Some(scope)
            && !self.view.anchored
            && !self.scoped_history_active()
            && !self.person_info_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.settings.export_scope_blocked()
            && !self.contacts.export_scope_blocked()
            && !self.search.export_scope_blocked()
            && !self.album_upload.active()
            && !self.stickers.active()
            && !self.album_upload.busy(scope.chat)
            && !self.stickers.busy(scope.chat)
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
    }
    fn sponsored_current(&self, b: Binding) -> bool {
        self.sponsored.binding == Some(b)
            && self.sponsored_surface(b.scope)
            && self
                .sponsored
                .binding_permit
                .as_ref()
                .is_some_and(|p| p.current(b.scope.chat, b.scope.generation, b.ui_generation))
    }
    fn sponsored_event(&mut self, event: E) {
        self.events.push_back(Event::Sponsored(event))
    }
    fn sponsored_feed(&mut self, b: Binding, feed: Result<Feed, String>) {
        self.sponsored_event(E::Feed {
            chat_id: b.scope.chat,
            view_generation: b.scope.generation,
            ui_generation: b.ui_generation,
            feed,
        });
    }
    pub(super) fn sponsored_opened(&mut self, chat: i64, generation: u64) {
        if (self.view.chat, self.view.generation) != (chat, generation) {
            return;
        }
        self.sponsored.opened = Some(Scope { chat, generation });
        self.maybe_publish_sponsored_scope();
    }
    /// Only the genuine latest history page can establish the end-of-channel
    /// placement boundary. A failed or malformed initial page, a historical
    /// search anchor, or a live update while loading cannot authorize it.
    pub(super) fn sponsored_latest_history(
        &mut self,
        chat: i64,
        generation: u64,
        from: i64,
        anchor: bool,
        raw: &Value,
    ) {
        if anchor || from != 0 || (self.view.chat, self.view.generation) != (chat, generation) {
            return;
        }
        let scope = Scope { chat, generation };
        self.sponsored.latest_history = (kind(raw) == "messages"
            && raw["messages"].as_array().is_some_and(|rows| {
                rows.iter().all(|v| {
                    kind(v) == "message"
                        && number(&v["chat_id"]) == chat
                        && number(&v["id"]) > 0
                        && !ad::is_sponsored_id(number(&v["id"]))
                        && v["scheduling_state"].is_null()
                })
            }))
        .then_some(scope);
    }
    pub(super) fn maybe_publish_sponsored_scope(&mut self) {
        let Some(scope) = self.sponsored.opened else {
            return;
        };
        if !self.sponsored_identity_scope(scope) {
            if let Some(b) = self.sponsored.binding {
                self.drop_sponsored_binding();
                self.sponsored_feed(
                    b,
                    Err(
                        "This native channel no longer supports the sponsored-message scope."
                            .into(),
                    ),
                );
            }
            self.sponsored.advertised = None;
            return;
        }
        if self.view.anchored || self.sponsored.advertised == Some(scope) {
            return;
        }
        self.sponsored.advertised = Some(scope);
        // The actual frontend must first bind a visible ordinary channel.
        // Opening a chat in the background is not permission to fetch.
        self.sponsored_event(E::Scope {
            chat_id: scope.chat,
            view_generation: scope.generation,
        });
    }
    fn fetch_sponsored(&mut self, b: Binding) {
        if !self.sponsored_current(b) || self.sponsored.fetching.is_some() {
            return;
        }
        self.sponsored.fetching = Some(b);
        self.sponsored.feed = None;
        self.request(
            Request::SponsoredFetch(b),
            json!({"@type":"getChatSponsoredMessages","chat_id":b.scope.chat}),
        );
    }
    pub(super) fn sponsored_fetch_reply(&mut self, b: Binding, raw: &Value) {
        let issued = self.sponsored.fetch_wire.remove(&b);
        let active = self.sponsored.fetching == Some(b);
        if active {
            self.sponsored.fetching = None;
        }
        let Some(issued) = issued else {
            if active && self.sponsored_current(b) {
                self.sponsored_feed(
                    b,
                    Err("The sponsored-message request was not submitted.".into()),
                );
            }
            return;
        };
        let now = Instant::now();
        // Even when the user hid the channel before the real reply arrived,
        // retain only bounded ID expiry metadata, never hidden content.
        let mut expiry = self.sponsored.expires.clone();
        let projected = ad::project(
            b.scope.chat,
            b.scope.generation,
            b.ui_generation,
            raw,
            now,
            |id| {
                let identity = (b.scope.chat, id);
                if expiry.len() >= MAX_IDS && !expiry.contains_key(&identity) {
                    return None;
                }
                let expires = expiry.entry(identity).or_insert(issued + ad::CACHE_AGE);
                *expires = (*expires).min(issued + ad::CACHE_AGE);
                Some(*expires)
            },
        );
        if projected.is_ok() {
            self.sponsored.expires = expiry;
        }
        if !active || !self.sponsored_current(b) {
            return;
        }
        let result = match projected {
            Ok(feed) if feed.expires_at > now => {
                self.sponsored.feed = Some(feed.clone());
                Ok(feed)
            }
            Ok(_) => Err(
                "The native sponsored-message cache has expired. Refresh when viewing the channel."
                    .into(),
            ),
            Err(reason) => Err(if kind(raw) == "error" {
                "Telegram could not return sponsored messages.".into()
            } else {
                reason.into()
            }),
        };
        self.sponsored_feed(b, result);
    }
    fn sponsored_row(&self, t: Target, now: Instant) -> Option<&ad::TextAd> {
        if !self.sponsored_current(Binding::target(t)) || !ad::is_sponsored_id(t.message_id) {
            return None;
        }
        let feed = self.sponsored.feed.as_ref()?;
        if now >= feed.expires_at {
            return None;
        }
        let index = feed
            .rows
            .iter()
            .position(|r| r.target == t && now < r.expires_at)?;
        // A native ID with no available placement is not actionable in
        // another surface. An empty, settled channel has one newest slot.
        if self.view.fetching && self.view.rows.is_empty() {
            return None;
        }
        let placed = if self.view.rows.is_empty() {
            index == 0
        } else {
            ad::placements(self.view.rows.len(), feed)
                .iter()
                .any(|(_, i)| *i == index)
        };
        placed.then(|| feed.rows[index].text()).flatten()
    }
    fn view_disposition(&mut self, t: Target, p: &Permit, dispatched: bool) {
        self.sponsored_event(E::ViewDisposition {
            target: t,
            serial: p.serial(),
            dispatched,
        });
    }
    fn link_disposition(&mut self, t: Target, serial: u64, result: Result<String, String>) {
        self.sponsored_event(E::LinkDisposition {
            target: t,
            serial,
            result,
        });
    }
    pub(super) fn sponsored_command(&mut self, c: C) {
        let now = Instant::now();
        match c {
            C::Bind {
                chat_id,
                view_generation,
                ui_generation,
                permit,
            } => {
                let b = Binding::new(chat_id, view_generation, ui_generation);
                if ui_generation == 0
                    || ui_generation <= self.sponsored.latest_binding
                    || !self.sponsored_surface(b.scope)
                    || !permit.current(chat_id, view_generation, ui_generation)
                {
                    permit.revoke();
                    self.sponsored_feed(b, Err("The visible channel scope changed.".into()));
                    return;
                }
                self.drop_sponsored_binding();
                self.sponsored.latest_binding = ui_generation;
                self.sponsored.binding = Some(b);
                self.sponsored.binding_permit = Some(permit);
                self.fetch_sponsored(b);
            }
            C::Unbind {
                chat_id,
                view_generation,
                ui_generation,
            } => {
                let b = Binding::new(chat_id, view_generation, ui_generation);
                if self.sponsored.binding == Some(b) {
                    self.drop_sponsored_binding();
                }
            }
            C::Refresh {
                chat_id,
                view_generation,
                ui_generation,
            } => {
                let b = Binding::new(chat_id, view_generation, ui_generation);
                if self
                    .sponsored
                    .feed
                    .as_ref()
                    .is_none_or(|f| now >= f.expires_at)
                {
                    self.fetch_sponsored(b);
                }
            }
            C::View { target, permit } => {
                let id = (target.chat_id, target.message_id);
                if permit.target() != target
                    || !permit.is_live(now)
                    || self.sponsored_row(target, now).is_none()
                    || self.sponsored.viewed.contains(&id)
                    || self.sponsored.viewed.len() >= MAX_IDS
                    || self.sponsored.queued.contains_key(&target)
                {
                    permit.revoke();
                    self.view_disposition(target, &permit, false);
                    return;
                }
                self.sponsored.queued.insert(target, permit.clone());
                self.request(Request::SponsoredView(target,permit),json!({
                    "@type":"viewMessages","chat_id":target.chat_id,"message_ids":[target.message_id],
                    "source":{"@type":"messageSourceChatHistory"},"force_read":false
                }));
            }
            C::Click {
                target,
                serial,
                url,
                permit,
            } => {
                let id = (target.chat_id, target.message_id);
                if serial == 0
                    || serial <= self.sponsored.click_serial
                    || !permit.matches(target, serial, now)
                    || self
                        .sponsored_row(target, now)
                        .and_then(|r| r.url.as_deref())
                        != Some(url.as_str())
                    || self.sponsored.clicked.len() >= MAX_IDS
                    || self
                        .pending
                        .values()
                        .any(|r| matches!(r,Request::SponsoredClick(t,_,_,_)if *t==target))
                {
                    permit.revoke();
                    self.link_disposition(
                        target,
                        serial,
                        Err("The reviewed sponsored link is no longer current.".into()),
                    );
                    return;
                }
                self.sponsored.click_serial = serial;
                if self.sponsored.clicked.contains(&id) {
                    let result = if permit.claim(now) {
                        Ok(url)
                    } else {
                        Err("The reviewed link action expired.".into())
                    };
                    self.link_disposition(target, serial, result);
                    return;
                }
                self.request(Request::SponsoredClick(target,serial,url,permit),json!({
                    "@type":"clickChatSponsoredMessage","chat_id":target.chat_id,"message_id":target.message_id,
                    "is_media_click":false,"from_fullscreen":false
                }));
            }
        }
    }
    /// Exact separate ownership of ad viewMessages; ordinary watermark
    /// requests must never carry sponsored IDs, even in a mixed list.
    pub(super) fn allow_sponsored_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        // A staged view can survive only this single physical request
        // selection and must never authorize another detached request.
        self.discard_sponsored_view_claim();
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        enum Op {
            Fetch(Binding),
            View(Target, Permit),
            Click(Target, u64, String, ClickPermit),
            Other,
        }
        let op = match tag.and_then(|tag| self.pending.get(&tag)) {
            Some(Request::SponsoredFetch(b)) => Op::Fetch(*b),
            Some(Request::SponsoredView(t, p)) => Op::View(*t, p.clone()),
            Some(Request::SponsoredClick(t, serial, url, p)) => {
                Op::Click(*t, *serial, url.clone(), p.clone())
            }
            _ => Op::Other,
        };
        let exact = |mut body: Value| {
            body["@extra"] = raw["@extra"].clone();
            body == *raw
        };
        match op {
            Op::Fetch(b) => {
                let allow = self.sponsored.fetching == Some(b)
                    && self.sponsored_current(b)
                    && !self.sponsored.fetch_wire.contains_key(&b)
                    && exact(json!({"@type":"getChatSponsoredMessages","chat_id":b.scope.chat}));
                if allow {
                    self.sponsored.fetch_wire.insert(b, now);
                } else {
                    if self.sponsored.fetching == Some(b) {
                        self.sponsored.fetching = None;
                    }
                    if let Some(tag) = tag {
                        self.pending.remove(&tag);
                    }
                    if self.sponsored.binding == Some(b) {
                        self.sponsored_feed(
                            b,
                            Err(
                                "The channel was hidden before requesting sponsored messages."
                                    .into(),
                            ),
                        );
                    }
                }
                allow
            }
            Op::View(t, p) => {
                let queued = self
                    .sponsored
                    .queued
                    .remove(&t)
                    .is_some_and(|q| q.serial() == p.serial());
                let id = (t.chat_id, t.message_id);
                let allow = queued
                    && tag.is_some()
                    && self.sponsored_row(t, now).is_some()
                    && !self.sponsored.viewed.contains(&id)
                    && p.is_live(now)
                    && exact(
                        json!({"@type":"viewMessages","chat_id":t.chat_id,"message_ids":[t.message_id],
                        "source":{"@type":"messageSourceChatHistory"},"force_read":false}),
                    );
                if allow {
                    self.sponsored.view_claim = Some(ViewClaim {
                        tag: tag.unwrap(),
                        target: t,
                        permit: p,
                    });
                } else {
                    p.revoke();
                    if let Some(tag) = tag {
                        self.pending.remove(&tag);
                    }
                    self.view_disposition(t, &p, false);
                }
                allow
            }
            Op::Click(t, serial, url, p) => {
                let id = (t.chat_id, t.message_id);
                let allow = self.sponsored_row(t, now).and_then(|r| r.url.as_deref())
                    == Some(url.as_str())
                    && !self.sponsored.clicked.contains(&id)
                    && p.matches(t, serial, now)
                    && exact(
                        json!({"@type":"clickChatSponsoredMessage","chat_id":t.chat_id,"message_id":t.message_id,
                        "is_media_click":false,"from_fullscreen":false}),
                    )
                    && p.claim(now);
                if allow {
                    self.sponsored.clicked.insert(id);
                    self.sponsored.click_wire.insert((t, serial));
                    self.link_disposition(t, serial, Ok(url));
                } else {
                    p.revoke();
                    if let Some(tag) = tag {
                        self.pending.remove(&tag);
                    }
                    self.link_disposition(
                        t,
                        serial,
                        Err("The reviewed sponsored link changed before native dispatch.".into()),
                    );
                }
                allow
            }
            Op::Other => {
                if kind(raw) == "viewMessages"
                    && list(&raw["message_ids"])
                        .map(number)
                        .any(ad::is_sponsored_id)
                {
                    // No ordinary owner can mix sponsored IDs. Release a
                    // still-queued ordinary permit, not a real inflight owner.
                    self.reject_mixed_ordinary_receipt(raw);
                    return false;
                }
                !matches!(
                    kind(raw),
                    "getChatSponsoredMessages"
                        | "clickChatSponsoredMessage"
                        | "reportChatSponsoredMessage"
                )
            }
        }
    }
    fn discard_sponsored_view_claim(&mut self) {
        if let Some(claim) = self.sponsored.view_claim.take() {
            self.reject_sponsored_view_claim(claim);
        }
    }
    fn reject_sponsored_view_claim(&mut self, claim: ViewClaim) {
        claim.permit.revoke();
        if self.pending.get(&claim.tag).is_some_and(|r| {
            matches!(r,
            Request::SponsoredView(t,p) if *t==claim.target && p.serial()==claim.permit.serial())
        }) {
            self.pending.remove(&claim.tag);
        }
        self.view_disposition(claim.target, &claim.permit, false);
    }
    /// Called only by the final viewMessages guard for a typed SponsoredView
    /// owner. No ordinary receipt watermark/proof/marker is opened or consumed.
    /// Signed TDLib 1.8.66 MessagesManager::view_messages filters sponsored
    /// IDs into SponsoredMessageManager and returns early for an empty
    /// remaining ordinary ID list, before any normal read-through or marker
    /// update. Hence exactly one sponsored ID and no ordinary IDs is critical.
    pub(super) fn complete_sponsored_view_dispatch(&mut self, raw: &Value, now: Instant) -> bool {
        let Some(claim) = self.sponsored.view_claim.take() else {
            return false;
        };
        let t = claim.target;
        let id = (t.chat_id, t.message_id);
        let now = Instant::now().max(now);
        let exact = json!({"@type":"viewMessages","chat_id":t.chat_id,"message_ids":[t.message_id],
            "source":{"@type":"messageSourceChatHistory"},"force_read":false,
            "@extra":claim.tag.to_string()})
            == *raw;
        let pending = self.pending.get(&claim.tag).is_some_and(|r| {
            matches!(r,
            Request::SponsoredView(target,p) if *target==t && p.serial()==claim.permit.serial())
        });
        if exact
            && pending
            && claim.permit.target() == t
            && self.sponsored_row(t, now).is_some()
            && !self.sponsored.viewed.contains(&id)
            && claim.permit.claim(now)
        {
            self.sponsored.viewed.insert(id);
            self.view_disposition(t, &claim.permit, true);
            true
        } else {
            self.reject_sponsored_view_claim(claim);
            false
        }
    }
    pub(super) fn sponsored_view_reply(&mut self, t: Target, p: Permit) {
        if self
            .sponsored
            .view_claim
            .as_ref()
            .is_some_and(|c| c.target == t && c.permit.serial() == p.serial())
        {
            self.discard_sponsored_view_claim();
            return;
        }
        // Actual dispatch removes the queued owner; an earlier reply cannot
        // prove a native view or consume another permit.
        if self
            .sponsored
            .queued
            .get(&t)
            .is_some_and(|old| old.serial() == p.serial())
        {
            self.sponsored.queued.remove(&t);
            p.revoke();
            self.view_disposition(t, &p, false);
        }
    }
    pub(super) fn sponsored_click_reply(&mut self, t: Target, serial: u64) {
        // Native Ok is not a browser-load or server-count acknowledgment.
        if !self.sponsored.click_wire.remove(&(t, serial)) {
            self.link_disposition(
                t,
                serial,
                Err("The sponsored click was not submitted.".into()),
            );
        }
    }
    /// A separately presented native member directory (including its
    /// loading/error state) cannot retain an older foreground ad binding.
    pub(super) fn suspend_sponsored_scope(&mut self) {
        self.drop_sponsored_binding();
    }
    fn drop_sponsored_binding(&mut self) {
        self.discard_sponsored_view_claim();
        if let Some(p) = self.sponsored.binding_permit.take() {
            p.revoke();
        }
        for (t, p) in std::mem::take(&mut self.sponsored.queued) {
            p.revoke();
            self.view_disposition(t, &p, false);
        }
        let canceled = self.take_queued_requests(|r| {
            matches!(
                r,
                Request::SponsoredFetch(..)
                    | Request::SponsoredView(..)
                    | Request::SponsoredClick(..)
            )
        });
        for r in canceled {
            if let Request::SponsoredClick(t, serial, _, p) = r {
                p.revoke();
                self.link_disposition(t, serial, Err("The sponsored link review closed.".into()));
            }
        }
        self.sponsored.binding = None;
        self.sponsored.fetching = None;
        self.sponsored.feed = None;
    }
    pub(super) fn clear_sponsored_scope(&mut self) {
        self.drop_sponsored_binding();
        self.sponsored.opened = None;
        self.sponsored.advertised = None;
        self.sponsored.latest_history = None;
    }
    pub(super) fn finish_sponsored_session(&mut self) {
        self.clear_sponsored_scope();
        self.sponsored = Default::default();
    }
}
