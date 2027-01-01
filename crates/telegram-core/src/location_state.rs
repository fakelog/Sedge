//! A separate owner because a location's terminal event must never settle the
//! text composer, an upload, or a quoted reply. One native wire only.
use super::{Request, State, kind};
use crate::{
    Event,
    access::{BasicDeliveryAuthority, DeliveryChatProof, DeliveryTarget},
    location::{Command as C, Event as E, Received, Review, Status},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Chat,
    Target,
    Private,
    Ready,
    Send,
    Pending,
    Unknown,
}
struct Job {
    review: Review,
    token: u64,
    owner: i64,
    view: u64,
    epoch: u64,
    target: DeliveryTarget,
    authority: BasicDeliveryAuthority,
    recipient: Option<String>,
    proof: Option<DeliveryChatProof>,
    step: Step,
    sent: bool,
    confirming: bool,
    deadline: Instant,
    early: HashMap<i64, Option<Value>>,
    overflow: bool,
    old: Option<i64>,
}
#[derive(Default)]
pub(super) struct Locations {
    job: Option<Job>,
    latest: u64,
}
impl Locations {
    pub(super) fn busy(&self, chat: i64) -> bool {
        self.job.as_ref().is_some_and(|j| j.review.chat() == chat)
    }
    pub(super) fn active(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn active_review(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !Self::submitted(j))
    }
    fn submitted(j: &Job) -> bool {
        matches!(j.step, Step::Pending | Step::Unknown) || j.step == Step::Send && j.sent
    }
}
fn title(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    if s.is_empty()||s.trim()!=s||s.chars().count()>256||s.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){return None;}
    Some(s.to_owned())
}
fn body(j: &Job) -> Value {
    json!({"@type":"sendMessage","chat_id":j.review.chat(),"topic_id":null,"reply_to":null,"reply_markup":null,
        "options":{"@type":"messageSendOptions","suggested_post_info":null,"disable_notification":false,
            "from_background":false,"protect_content":false,"allow_paid_broadcast":false,"paid_message_star_count":0,
            "update_order_of_installed_sticker_sets":false,"scheduling_state":null,"effect_id":"0","sending_id":j.token as i32,"only_preview":false},
        "input_message_content":j.review.point().content()})
}
fn expected(j: &Job, s: Step) -> Option<Value> {
    Some(match s {
        Step::Chat => json!({"@type":"getChat","chat_id":j.review.chat()}),
        Step::Target => match j.target {
            DeliveryTarget::User(i) => json!({"@type":"getUser","user_id":i}),
            DeliveryTarget::Basic(i) => json!({"@type":"getBasicGroup","basic_group_id":i}),
            DeliveryTarget::Super(i) => json!({"@type":"getSupergroup","supergroup_id":i}),
            _ => return None,
        },
        Step::Private => {
            if let DeliveryTarget::User(i) = j.target {
                json!({"@type":"canSendMessageToUser","user_id":i,"only_local":false})
            } else {
                return None;
            }
        }
        Step::Send => body(j),
        _ => return None,
    })
}
fn matches(j: &Job, m: &Value) -> bool {
    kind(m) == "message"
        && m["chat_id"].as_i64() == Some(j.review.chat())
        && m["id"].as_i64().is_some_and(|id| {
            id > 0 && (id as u64) < (1u64 << 53) && !crate::sponsored::is_sponsored_id(id)
        })
        && m["is_outgoing"] == true
        && m["topic_id"].is_null()
        && m["reply_to"].is_null()
        && m["scheduling_state"].is_null()
        && m["is_channel_post"] == false
        && m["paid_message_star_count"].as_i64() == Some(0)
        && m["is_paid_star_suggested_post"] == false
        && m["is_paid_gram_suggested_post"] == false
        && crate::media::ordinary_media_lifetime(m)
        && m["content"]["location"]["horizontal_accuracy"].as_f64() == Some(0.0)
        && Received::outgoing_content(m).is_some_and(|r| j.review.point().matches(r))
}
fn pending_id(i: i64) -> bool {
    i > 0 && i < (i64::from(i32::MAX) << 20) && i & 7 == 1
}
impl State {
    pub(super) fn location_blocks_person(&self, user: i64) -> bool {
        self.locations.active_review() || self.locations.job.as_ref().is_some_and(
            |j| matches!(j.target,DeliveryTarget::User(id)|DeliveryTarget::Saved(id) if id==user),
        )
    }
    fn location_context(&self, chat: i64) -> bool {
        self.reviewed_basic_context(chat)
            && !self.contact_cards.active_work()
            && !self.send_busy_without_location(chat)
    }
    fn location_target(&self, chat: i64) -> Option<DeliveryTarget> {
        self.access.reviewed_basic_target(chat)
    }
    fn location_current(&self, j: &Job) -> bool {
        j.review.live()
            && self.location_context(j.review.chat())
            && self.native_visibility_identity() == Some(j.owner)
            && self.view.generation == j.view
            && self.export_epoch == j.epoch
            && self.location_target(j.review.chat()) == Some(j.target)
            && self
                .access
                .reviewed_basic_authority(j.review.chat())
                .as_ref()
                == Some(&j.authority)
            && j.recipient.as_ref().is_none_or(|title| {
                self.chats
                    .get(&j.review.chat())
                    .is_some_and(|c| &c.title == title)
            })
    }
    fn location_event(&mut self, r: Review, status: Status) {
        self.events
            .push_back(Event::StaticLocation(E { review: r, status }));
    }
    fn location_finish(&mut self, status: Status) {
        let Some(mut j) = self.locations.job.take() else {
            return;
        };
        j.review.revoke();
        self.take_queued_requests(|q| matches!(q,Request::StaticLocation(t,_) if *t==j.token));
        self.pending
            .retain(|_, q| !matches!(q,Request::StaticLocation(t,_) if *t==j.token));
        let r = j.review.clone();
        if matches!(status, Status::Unknown) {
            j.step = Step::Unknown;
            self.locations.job = Some(j);
        }
        self.location_event(r, status);
    }
    pub(super) fn cancel_location_scope(&mut self) {
        if self
            .locations
            .job
            .as_ref()
            .is_some_and(|j| !Locations::submitted(j))
        {
            self.location_finish(Status::Rejected);
        }
    }
    pub(super) fn tick_location(&mut self, now: Instant) {
        if let Some(j) = self.locations.job.as_ref() {
            if j.step == Step::Unknown {
                return;
            }
            if Locations::submitted(j) {
                if now >= j.deadline || self.native_visibility_identity() != Some(j.owner) {
                    self.location_finish(Status::Unknown);
                }
            } else if now >= j.deadline || !self.location_current(j) {
                self.location_finish(Status::Rejected);
            }
        }
    }
    pub(super) fn finish_location_session(&mut self) {
        if self
            .locations
            .job
            .as_ref()
            .is_some_and(|j| Locations::submitted(j))
        {
            if self
                .locations
                .job
                .as_ref()
                .is_some_and(|j| j.step != Step::Unknown)
            {
                self.location_finish(Status::Unknown);
            }
        } else {
            self.cancel_location_scope();
        }
        self.locations.job = None;
    }
    pub(super) fn location_command(&mut self, c: C) {
        self.tick_location(Instant::now());
        match c {
            C::Review(r) => {
                if self
                    .locations
                    .job
                    .as_ref()
                    .is_some_and(|j| j.review.same(&r))
                {
                    return;
                }
                if self.locations.active()
                    || !r.live()
                    || r.generation() <= self.locations.latest
                    || !self.location_context(r.chat())
                    || self.send_busy(r.chat())
                {
                    r.revoke();
                    self.location_event(r, Status::Rejected);
                    return;
                }
                let Some(target) = self.location_target(r.chat()) else {
                    r.revoke();
                    self.location_event(r, Status::Rejected);
                    return;
                };
                let Some(authority) = self.access.reviewed_basic_authority(r.chat()) else {
                    r.revoke();
                    self.location_event(r, Status::Rejected);
                    return;
                };
                let Some(owner) = self.native_visibility_identity() else {
                    r.revoke();
                    self.location_event(r, Status::Rejected);
                    return;
                };
                let Some(token) = self.next.checked_add(1).filter(|t| *t <= i32::MAX as u64) else {
                    r.revoke();
                    self.location_event(r, Status::Rejected);
                    return;
                };
                self.export_epoch = self.export_epoch.wrapping_add(1);
                self.invalidate_receipt_context();
                self.invalidate_content_context();
                self.stop_typing();
                self.clear_incoming_typing();
                self.suspend_sponsored_scope();
                self.next = token;
                self.locations.latest = r.generation();
                self.locations.job = Some(Job {
                    review: r,
                    token,
                    owner,
                    view: self.view.generation,
                    epoch: self.export_epoch,
                    target,
                    authority,
                    recipient: None,
                    proof: None,
                    step: Step::Chat,
                    sent: false,
                    confirming: false,
                    deadline: Instant::now() + Duration::from_secs(60),
                    early: HashMap::new(),
                    overflow: false,
                    old: None,
                });
                self.location_queue(Step::Chat);
            }
            C::Confirm(r) => {
                if self.locations.job.as_ref().is_some_and(|j| {
                    j.review.same(&r) && j.step == Step::Ready && self.location_current(j)
                }) {
                    let j = self.locations.job.as_mut().unwrap();
                    j.confirming = true;
                    j.proof = None;
                    j.deadline = Instant::now() + Duration::from_secs(60);
                    self.location_queue(Step::Chat);
                }
            }
        }
    }
    fn location_queue(&mut self, s: Step) {
        let Some(j) = self.locations.job.as_mut() else {
            return;
        };
        j.step = s;
        j.sent = false;
        let token = j.token;
        let wire = expected(j, s);
        if let Some(w) = wire {
            self.request(Request::StaticLocation(token, s), w);
        }
    }
    fn location_checked(&mut self) {
        let Some(j) = self.locations.job.as_ref() else {
            return;
        };
        if j.confirming {
            self.location_queue(Step::Send);
        } else {
            let r = j.review.clone();
            let recipient = j.recipient.clone().expect("validated native title");
            self.locations.job.as_mut().unwrap().deadline =
                Instant::now() + Duration::from_secs(180);
            self.location_queue(Step::Ready);
            self.location_event(r, Status::Ready { recipient });
        }
    }
    pub(super) fn allow_location_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok());
        let is_location = kind(&raw["input_message_content"]) == "inputMessageLocation";
        let Some((token, step)) = tag
            .and_then(|n| self.pending.get(&n))
            .and_then(|q| match q {
                Request::StaticLocation(t, s) => Some((*t, *s)),
                _ => None,
            })
        else {
            return !is_location;
        };
        let Some(j) = self
            .locations
            .job
            .as_ref()
            .filter(|j| j.token == token && j.step == step && !j.sent)
        else {
            return false;
        };
        let mut wire = expected(j, step).expect("exact request step");
        wire["@extra"] = json!(tag.unwrap().to_string());
        if wire != *raw
            || !self.location_current(j)
            || Instant::now() >= j.deadline
            || (step == Step::Send && !j.review.claim())
        {
            self.location_finish(Status::Rejected);
            return false;
        }
        let j = self.locations.job.as_mut().unwrap();
        j.sent = true;
        if step == Step::Send {
            j.deadline = Instant::now() + Duration::from_secs(60);
        }
        true
    }
    pub(super) fn location_reply(&mut self, token: u64, s: Step, v: &Value) {
        let Some(j) = self
            .locations
            .job
            .as_ref()
            .filter(|j| j.token == token && j.step == s && j.sent)
        else {
            return;
        };
        if s == Step::Send {
            if self.native_visibility_identity() != Some(j.owner) || Instant::now() >= j.deadline {
                self.location_finish(Status::Unknown);
                return;
            }
            if kind(v) == "error" {
                self.location_finish(if j.early.is_empty() && !j.overflow {
                    Status::Rejected
                } else {
                    Status::Unknown
                });
                return;
            }
            if !matches(j, v) {
                self.location_finish(Status::Unknown);
                return;
            }
            let id = v["id"].as_i64().unwrap_or(0);
            let pending = &v["sending_state"];
            if pending.is_null()
                && crate::read_receipts::server_message_id(id)
                && j.early.is_empty()
                && !j.overflow
            {
                self.location_finish(Status::Sent);
                return;
            }
            if !pending_id(id)
                || kind(pending) != "messageSendingStatePending"
                || pending["sending_id"].as_u64() != Some(token)
                || j.overflow
            {
                self.location_finish(Status::Unknown);
                return;
            }
            let j = self.locations.job.as_mut().unwrap();
            j.old = Some(id);
            j.step = Step::Pending;
            let early = j.early.remove(&id).flatten();
            j.early.clear();
            if let Some(e) = early {
                self.location_delivery(&e);
            } // only exact correlated old id
            return;
        }
        if !self.location_current(j) || kind(v) == "error" || Instant::now() >= j.deadline {
            self.location_finish(Status::Rejected);
            return;
        }
        match s {
            Step::Chat => {
                let chat = j.review.chat();
                let Some(proof) = self.access.delivery_fresh_chat(chat, j.target, v) else {
                    self.location_finish(Status::Rejected);
                    return;
                };
                if v["permissions"]["can_send_basic_messages"] != true {
                    self.location_finish(Status::Rejected);
                    return;
                }
                let Some(t) = title(&v["title"]).filter(|t| {
                    self.chats.get(&chat).is_some_and(|c| &c.title == t)
                        && j.recipient.as_ref().is_none_or(|old| old == t)
                }) else {
                    self.location_finish(Status::Rejected);
                    return;
                };
                let j = self.locations.job.as_mut().unwrap();
                j.recipient = Some(t);
                j.proof = Some(proof);
                if matches!(j.target, DeliveryTarget::Saved(_)) {
                    self.location_checked();
                } else {
                    self.location_queue(Step::Target);
                }
            }
            Step::Target => match j.target {
                DeliveryTarget::User(i)
                    if self.access.delivery_fresh_user(i, v)
                        && kind(&v["type"]) == "userTypeRegular" =>
                {
                    self.location_queue(Step::Private)
                }
                DeliveryTarget::Basic(_) | DeliveryTarget::Super(_)
                    if j.proof.as_ref().is_some_and(|p| {
                        self.access
                            .delivery_fresh_group(j.review.chat(), j.target, v, p)
                    }) =>
                {
                    // Basic groups are ordinary; supergroup metadata must
                    // independently rule out every channel/forum/direct/paid target.
                    if matches!(j.target, DeliveryTarget::Super(_))
                        && (v["is_channel"] != false
                            || v["is_forum"] != false
                            || v["is_direct_messages_group"] != false
                            || v["is_broadcast_group"] != false
                            || v["paid_message_star_count"].as_i64() != Some(0))
                    {
                        self.location_finish(Status::Rejected);
                    } else if matches!(j.target, DeliveryTarget::Basic(_))
                        && (v["is_active"] != true
                            || v["upgraded_to_supergroup_id"].as_i64() != Some(0))
                    {
                        self.location_finish(Status::Rejected);
                    } else {
                        self.location_checked();
                    }
                }
                _ => self.location_finish(Status::Rejected),
            },
            Step::Private => {
                if kind(v) == "canSendMessageToUserResultOk" {
                    self.location_checked();
                } else {
                    self.location_finish(Status::Rejected);
                }
            }
            _ => self.location_finish(Status::Rejected),
        }
    }
    pub(super) fn location_delivery(&mut self, v: &Value) -> bool {
        let owner = self.native_visibility_identity();
        let Some(j) = self.locations.job.as_mut() else {
            return false;
        };
        let m = &v["message"];
        let old = v["old_message_id"].as_i64().unwrap_or(0);
        if !Locations::submitted(j)
            || m["chat_id"].as_i64() != Some(j.review.chat())
            || !pending_id(old)
        {
            return false;
        }
        if owner != Some(j.owner) || Instant::now() >= j.deadline {
            let owned = j.old == Some(old) || j.step == Step::Send && matches(j, m);
            if owned && j.step != Step::Unknown {
                self.location_finish(Status::Unknown);
            }
            return owned;
        }
        if j.step == Step::Send {
            // Until the direct response owns an old ID, buffer only matching
            // bounded location events. They cannot settle another content kind.
            if !matches(j, m) {
                return false;
            }
            if j.early.len() >= 32 && !j.early.contains_key(&old) {
                j.overflow = true;
            } else if j.early.insert(old, Some(v.clone())).is_some() {
                j.overflow = true;
            }
            return true;
        }
        if j.old != Some(old) {
            return false;
        }
        if j.step == Step::Unknown {
            return true;
        }
        let status = if !matches(j, m) {
            Status::Unknown
        } else if kind(v) == "updateMessageSendSucceeded"
            && m["sending_state"].is_null()
            && m["id"]
                .as_i64()
                .is_some_and(crate::read_receipts::server_message_id)
        {
            Status::Sent
        } else if kind(v) == "updateMessageSendFailed"
            && kind(&v["error"]) == "error"
            && kind(&m["sending_state"]) == "messageSendingStateFailed"
        {
            Status::Rejected
        } else {
            Status::Unknown
        };
        self.location_finish(status);
        true
    }
}
