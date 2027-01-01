//! Distinct native quote provenance; reuse the free-destination checks and
//! bounded pending-message ownership from the existing reviewed text lane.
use super::*;
use crate::quote::{Command as C, Event as E, Permit, Source, Target};
use std::ops::Range;

#[derive(Clone, Copy)]
pub(in crate::state) enum Read {
    Max(bool),
    Properties(bool),
    Message(bool),
}

pub(super) struct Quote {
    pub(super) permit: Permit,
    source: Source,
    own: i64,
    limit: Option<usize>,
    range: Option<Range<usize>>,
    selected: Option<Value>,
}
impl Key {
    pub(super) fn quote_id(self) -> Option<Target> {
        Some(Target {
            chat: self.chat,
            message: self.quote_target?.0,
            generation: self.generation,
        })
    }
}
impl Quote {
    pub(super) fn input_reply(&self, k: Key) -> Value {
        json!({"@type":"inputMessageReplyToMessage","message_id":k.quote_target.unwrap().0,
               "quote":self.selected.as_ref().expect("reviewed selection"),
               "checklist_task_id":0,"poll_option_id":""})
    }
    pub(super) fn matches_reply(&self, k: Key, raw: &Value) -> bool {
        let r = &raw["reply_to"];
        let q = &r["quote"];
        let Some(ex) = &self.selected else {
            return false;
        };
        kind(r) == "messageReplyToMessage"
            && r["chat_id"].as_i64() == Some(k.chat)
            && r["message_id"].as_i64() == k.quote_target.map(|(id, _)| id)
            && r["checklist_task_id"].as_i64() == Some(0)
            && r["poll_option_id"] == ""
            && r["origin"].is_null()
            && r["content"].is_null()
            && kind(q) == "textQuote"
            && q["is_manual"] == true
            && q["position"] == ex["position"]
            && q["text"] == ex["text"]
    }
}
impl State {
    fn quote_scope(&self, chat: i64, message: i64) -> bool {
        self.delivery_context_allowed() && crate::read_receipts::server_message_id(message)
            && self.native_current_open_view() && self.native_visibility_identity().is_some()
            && self.access.known_own_user().is_some() && self.view.chat==chat && !self.view.anchored
            && self.view.selection.as_ref().is_some_and(|(id,_)|*id==message)
            && self.access.delivery_target(chat).is_some() && self.access.permits_media_download(chat)
            && !self.search.export_scope_blocked() && !self.voice_record.active_work()
            && !self.jobs.active_transfers() && !self.album_upload.active_work() && !self.video_upload.active_work() && !self.stickers.active_work()
            && !self.other_delivery_busy(chat) && !self.text_edit.busy(chat) && !self.stickers.busy(chat)
            && !self.text_delivery.edit.active() && self.text_delivery.list.is_none()
            && !self.pending.values().any(|q|matches!(q, Request::Mutation{i,..} if *i==chat) ||matches!(q,Request::Properties{i,intent,..} if *i==chat && !matches!(intent,super::super::Intent::Read)))
    }
    pub(super) fn quote_current(&self, k: Key) -> bool {
        let Some((id, epoch)) = k.quote_target else {
            return true;
        };
        if !self.quote_scope(k.chat, id) || self.view.selection_epoch != epoch {
            return false;
        }
        let q = self
            .text_delivery
            .review
            .as_ref()
            .filter(|r| r.key == k)
            .and_then(|r| r.quote.as_ref())
            .or_else(|| {
                self.text_delivery
                    .sends
                    .get(&k.chat)
                    .filter(|s| s.key == k)
                    .and_then(|s| s.quote.as_ref())
            });
        q.is_some_and(|q| {
            k.quote_id()
                .is_some_and(|target| q.permit.unclaimed_for(target))
                && self.access.known_own_user() == Some(q.own)
                && self
                    .view
                    .contexts
                    .get(&id)
                    .and_then(|c| c.quote_source.as_ref())
                    == Some(&q.source)
        })
    }
    pub(in crate::state) fn recheck_quote_review(&mut self) {
        if let Some(k) = self
            .text_delivery
            .review
            .as_ref()
            .map(|r| r.key)
            .filter(|k| k.quote_target.is_some() && !self.delivery_current(*k))
        {
            self.reject_text_review(k, "The source, account, or open conversation changed.");
        }
    }
    fn quote_fail(&mut self, t: Target, reason: &str) {
        self.events.push_back(Event::Quote(E::Result {
            target: t,
            outcome: Outcome::Rejected(reason.into()),
        }));
    }
    pub(in crate::state) fn quote_command(&mut self, cmd: C) {
        match cmd {
            C::Open { target: t, permit } => {
                let duplicate = self
                    .text_delivery
                    .review
                    .as_ref()
                    .filter(|r| r.key.quote_id() == Some(t))
                    .and_then(|r| r.quote.as_ref())
                    .or_else(|| {
                        self.text_delivery
                            .sends
                            .get(&t.chat)
                            .filter(|s| s.key.quote_id() == Some(t))
                            .and_then(|s| s.quote.as_ref())
                    });
                if let Some(previous) = duplicate {
                    if !previous.permit.same(&permit) {
                        permit.revoke();
                    }
                    return;
                }
                if !permit.unclaimed_for(t)
                    || t.generation == 0
                    || t.generation <= self.text_delivery.latest_quote
                    || !self.quote_scope(t.chat, t.message)
                    || self.text_delivery.review.is_some()
                    || self.send_busy(t.chat)
                    || self.text_delivery.sends.len() >= MAX_SENDS
                {
                    permit.revoke();
                    return self
                        .quote_fail(t, "A quoted reply is unavailable in this conversation.");
                }
                let Some(source) = self
                    .view
                    .contexts
                    .get(&t.message)
                    .and_then(|c| c.quote_source.clone())
                else {
                    permit.revoke();
                    return self.quote_fail(t, "This text cannot be safely quoted.");
                };
                let Some(token) = self.next.checked_add(1).filter(|t| *t <= i32::MAX as u64) else {
                    permit.revoke();
                    return self.quote_fail(t, "Reconnect before another reviewed reply.");
                };
                self.next = token;
                self.text_delivery.latest_quote = t.generation;
                let k = Key {
                    chat: t.chat,
                    generation: t.generation,
                    token,
                    view_generation: self.view.generation,
                    target: self.access.delivery_target(t.chat).unwrap(),
                    quote_target: Some((t.message, self.view.selection_epoch)),
                };
                // Only the accepted exact review changes visibility.
                self.invalidate_receipt_context();
                self.invalidate_content_context();
                self.stop_typing();
                self.clear_incoming_typing();
                self.export_epoch = self.export_epoch.wrapping_add(1);
                self.text_delivery.review = Some(Review {
                    key: k,
                    stage: Stage::Limits,
                    quote: Some(Quote {
                        permit,
                        source,
                        own: self.access.known_own_user().unwrap(),
                        limit: None,
                        range: None,
                        selected: None,
                    }),
                });
                self.start_quote_read(k, false);
            }
            C::Cancel(t) => {
                if let Some(q) = self
                    .text_delivery
                    .sends
                    .get(&t.chat)
                    .filter(|s| s.key.quote_id() == Some(t))
                    .and_then(|s| s.quote.as_ref())
                {
                    q.permit.revoke();
                }
                if let Some(k) = self
                    .text_delivery
                    .review
                    .as_ref()
                    .map(|r| r.key)
                    .filter(|k| k.quote_id() == Some(t))
                {
                    self.reject_text_review(k, "Quote review closed before submission.");
                }
                self.cancel_queued_delivery(
                    |k| k.quote_id() == Some(t),
                    "Quote review closed before dispatch.",
                );
            }
            C::Confirm {
                target: t,
                token,
                range,
                reply,
            } => {
                let Some(k) = self
                    .text_delivery
                    .review
                    .as_ref()
                    .filter(|r| {
                        r.key.quote_id() == Some(t)
                            && r.key.token == token
                            && matches!(r.stage, Stage::QuoteReady)
                    })
                    .map(|r| r.key)
                else {
                    return;
                };
                if !self.delivery_current(k)
                    || validate_draft(&reply, &[]).is_err()
                    || reply.trim() != reply
                {
                    return self
                        .reject_text_review(k, "The review or reply changed. Nothing was sent.");
                }
                let r = self.text_delivery.review.as_mut().unwrap();
                let q = r.quote.as_mut().unwrap();
                let Some(selected) = q.limit.and_then(|l| q.source.selected(range.clone(), l))
                else {
                    return self.reject_text_review(
                        k,
                        "Select a valid part of the original message first.",
                    );
                };
                q.range = Some(range);
                q.selected = Some(selected);
                let Ok(content) = text_input(reply.clone(), &[]) else {
                    return self.reject_text_review(k, "Reply text unavailable.");
                };
                r.stage = Stage::Confirm {
                    expected: reply,
                    content,
                    mode: Mode::Regular,
                    proof: None,
                };
                self.request(
                    Request::AdvancedTextChat(k),
                    json!({"@type":"getChat","chat_id":t.chat}),
                );
            }
        }
    }
    pub(super) fn start_quote_read(&mut self, k: Key, confirm: bool) {
        self.request(
            Request::QuoteRead(k, Read::Max(confirm)),
            json!({"@type":"getOption","name":"message_reply_quote_length_max"}),
        );
    }
    pub(in crate::state) fn quote_read(&mut self, k: Key, step: Read, v: &Value) {
        let Some(t) = k.quote_id() else { return };
        if !self
            .text_delivery
            .review
            .as_ref()
            .is_some_and(|r| r.key == k)
        {
            return;
        }
        if !self.delivery_current(k) {
            return self.reject_text_review(k, "The selected source or account changed.");
        }
        let r = self.text_delivery.review.as_mut().unwrap();
        let q = r.quote.as_mut().unwrap();
        match step {
            Read::Max(confirm) => {
                let max = (kind(v) == "optionValueInteger")
                    .then(|| {
                        v["value"]
                            .as_i64()
                            .or_else(|| v["value"].as_str()?.parse().ok())
                    })
                    .flatten()
                    .filter(|m| *m > 0)
                    .and_then(|m| usize::try_from(m).ok());
                let Some(max) = max else {
                    return self
                        .reject_text_review(k, "Telegram did not verify its quote length limit.");
                };
                if confirm
                    && !q
                        .range
                        .clone()
                        .is_some_and(|range| q.source.selected(range, max) == q.selected)
                {
                    return self.reject_text_review(k, "The selected quote now exceeds the limit.");
                }
                q.limit = Some(max);
                self.request(
                    Request::QuoteRead(k, Read::Properties(confirm)),
                    json!({"@type":"getMessageProperties","chat_id":t.chat,"message_id":t.message}),
                );
            }
            Read::Properties(confirm) => {
                if kind(v) != "messageProperties"
                    || v["can_be_replied"] != true
                    || v["can_be_copied"] != true
                    || v["can_be_saved"] != true
                    || v["has_protected_content_by_current_user"] != false
                    || v["has_protected_content_by_other_user"] != false
                {
                    return self.reject_text_review(
                        k,
                        "Telegram has not permitted copying and replying to this message.",
                    );
                }
                self.request(
                    Request::QuoteRead(k, Read::Message(confirm)),
                    json!({"@type":"getMessage","chat_id":t.chat,"message_id":t.message}),
                );
            }
            Read::Message(confirm) => {
                if v["id"].as_i64() != Some(t.message)
                    || v["chat_id"].as_i64() != Some(t.chat)
                    || Source::read(v).as_ref() != Some(&q.source)
                {
                    return self
                        .reject_text_review(k, "The original message changed. Select it again.");
                }
                if confirm {
                    self.send_reviewed_text(k)
                } else {
                    r.stage = Stage::QuoteReady;
                    self.events.push_back(Event::Quote(E::Ready {
                        target: t,
                        token: k.token,
                        text: q.source.text().to_owned(),
                        max: q.limit.unwrap(),
                    }));
                }
            }
        }
    }
    pub(in crate::state) fn quote_native_delivery(
        &mut self,
        v: &Value,
        result: Result<(), String>,
    ) -> bool {
        let chat = number(&v["message"]["chat_id"]);
        self.text_delivery
            .sends
            .get(&chat)
            .is_some_and(|s| s.key.quote_target.is_some() && s.native_dispatched)
            && self.advanced_text_delivery(v, result)
    }
    pub(in crate::state) fn claim_quote_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|v| v.parse::<u64>().ok()) else {
            return true;
        };
        let Some(Request::AdvancedTextSend(k)) = self.pending.get(&tag) else {
            return true;
        };
        let k = *k;
        let Some(target) = k.quote_id() else {
            return true;
        };
        // A replayed queue entry is not permission to retire an already
        // drained native result owner.
        if self
            .text_delivery
            .sends
            .get(&k.chat)
            .is_some_and(|s| s.key == k && s.native_dispatched)
        {
            return false;
        }
        // Called last, after exact wire and every other actor's guards.
        if self.delivery_current(k)
            && self
                .text_delivery
                .sends
                .get(&k.chat)
                .filter(|s| s.key == k && !s.native_dispatched)
                .and_then(|s| s.quote.as_ref())
                .is_some_and(|q| q.permit.claim(target))
        {
            true
        } else {
            self.pending.remove(&tag);
            self.finish_send(
                k,
                Outcome::Rejected(
                    "The quote review ended before native dispatch. Nothing was sent.".into(),
                ),
            );
            false
        }
    }
    pub(in crate::state) fn allow_quote_dispatch(&mut self, raw: &Value) -> bool {
        let carries_quote = kind(raw) == "sendMessage" && !raw["reply_to"]["quote"].is_null();
        let Some(tag) = raw["@extra"].as_str().and_then(|v| v.parse::<u64>().ok()) else {
            return !carries_quote;
        };
        let read=self.pending.get(&tag).and_then(|r|{
            let (k,body)=match r {
                Request::QuoteRead(k,Read::Max(_))=>(*k,json!({"@type":"getOption","name":"message_reply_quote_length_max"})),
                Request::QuoteRead(k,Read::Properties(_))=>(*k,json!({"@type":"getMessageProperties","chat_id":k.chat,"message_id":k.quote_target?.0})),
                Request::QuoteRead(k,Read::Message(_))=>(*k,json!({"@type":"getMessage","chat_id":k.chat,"message_id":k.quote_target?.0})),
                Request::AdvancedTextChat(k) if k.quote_target.is_some()=>(*k,json!({"@type":"getChat","chat_id":k.chat})),
                Request::AdvancedTextTarget(k) if k.quote_target.is_some()=> (*k,match k.target {
                    DeliveryTarget::User(id)=>json!({"@type":"getUser","user_id":id}),
                    DeliveryTarget::Basic(id)=>json!({"@type":"getBasicGroup","basic_group_id":id}),
                    DeliveryTarget::Super(id)=>json!({"@type":"getSupergroup","supergroup_id":id}),_=>return None
                }),
                Request::AdvancedTextPrivate(k) if k.quote_target.is_some()=>{let DeliveryTarget::User(id)=k.target else{return None};(*k,json!({"@type":"canSendMessageToUser","user_id":id,"only_local":false}))},
                _=>return None,
            };
            Some((k,body))
        });
        if let Some((k, mut expected)) = read {
            expected["@extra"] = raw["@extra"].clone();
            if self.delivery_current(k)
                && self
                    .text_delivery
                    .review
                    .as_ref()
                    .is_some_and(|r| r.key == k)
                && raw == &expected
            {
                return true;
            }
            self.pending.remove(&tag);
            self.reject_text_review(k, "Quote review ended before the expected native read.");
            return false;
        }
        let Some(k) = self.pending.get(&tag).and_then(|r| match r {
            Request::AdvancedTextSend(k) if k.quote_target.is_some() => Some(*k),
            _ => None,
        }) else {
            return !carries_quote;
        };
        if self
            .text_delivery
            .sends
            .get(&k.chat)
            .is_some_and(|s| s.key == k && s.native_dispatched)
        {
            return false;
        }
        let allowed = self.delivery_current(k)
            && self.text_delivery.sends.get(&k.chat).is_some_and(|s| {
                if s.key != k || s.native_dispatched || !matches!(s.delivery, Delivery::Wire { .. })
                {
                    return false;
                }
                let Some(q) = s.quote.as_ref() else {
                    return false;
                };
                let Ok(content) = text_input(s.expected.clone(), &[]) else {
                    return false;
                };
                let mut expected = body(k, content, Mode::Regular);
                expected["reply_to"] = q.input_reply(k);
                expected["@extra"] = raw["@extra"].clone();
                raw == &expected
            });
        if !allowed {
            self.pending.remove(&tag);
            self.finish_send(
                k,
                Outcome::Rejected(
                    "The reviewed quote no longer matches the native request. Nothing was sent."
                        .into(),
                ),
            );
        }
        allowed
    }
}
