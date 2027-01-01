//! Organization commands operate on one explicitly opened chat. No selection
//! may silently outlive the active list, chat generation, or observed state.
use super::{Request, State, error, kind, list, number};
use crate::{
    ChatList, ChatOrganizationAction as Action, ChatOrganizationOutcome as Outcome, Event,
    NotificationChoice,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    chat: i64,
    list: ChatList,
    generation: u64,
    view_generation: u64,
    revision: u64,
}
#[derive(Default)]
struct Details {
    revision: u64,
    last_message: Option<i64>,
    unread_count: Option<i32>,
    view_as_topics: Option<bool>,
    notification: Option<Value>,
}
struct Grant {
    target: Target,
    actions: Vec<Action>,
}
#[derive(Default)]
pub(super) struct Organization {
    latest: u64,
    checking: Option<Target>,
    selected: Option<Grant>,
    details: HashMap<i64, Details>,
    uncertain: HashSet<i64>,
}
impl Organization {
    pub(super) fn switch_busy(&self) -> bool {
        !self.uncertain.is_empty()
    }

    fn invalidate(&mut self) -> Option<Target> {
        let selected = self.selected.take().map(|g| g.target);
        // Cancel the in-flight check; do not advance the UI request sequence.
        self.checking.take().or(selected)
    }
    pub(super) fn touch(&mut self, chat: i64) {
        if let Some(details) = self.details.get_mut(&chat) {
            details.revision = details.revision.saturating_add(1);
        }
    }
    pub(super) fn ingest(&mut self, chat: i64, c: &Value) {
        let revision = self
            .details
            .get(&chat)
            .map_or(1, |d| d.revision.saturating_add(1));
        self.details.insert(
            chat,
            Details {
                revision,
                last_message: latest_message(chat, &c["last_message"]),
                unread_count: count(&c["unread_count"]),
                view_as_topics: c["view_as_topics"].as_bool(),
                notification: notification_settings(&c["notification_settings"]),
            },
        );
        if complete_chat(c, chat) {
            self.uncertain.remove(&chat);
        }
    }
    pub(super) fn unread(&mut self, chat: i64, value: &Value) {
        self.touch(chat);
        if let Some(d) = self.details.get_mut(&chat) {
            d.unread_count = count(value);
        }
    }
    pub(super) fn last(&mut self, chat: i64, v: &Value) {
        if let Some(d) = self.details.get_mut(&chat) {
            d.last_message = latest_message(chat, v);
        }
    }
    pub(super) fn restrict_latest(&mut self, chat: i64, id: i64) {
        if let Some(d) = self.details.get_mut(&chat)
            && d.last_message == Some(id)
        {
            d.last_message = None;
        }
    }
    pub(super) fn view_as_topics(&mut self, chat: i64, value: Option<bool>) {
        self.touch(chat);
        if let Some(d) = self.details.get_mut(&chat) {
            d.view_as_topics = value;
        }
    }
    pub(super) fn notification(&mut self, chat: i64, v: &Value) {
        self.touch(chat);
        if let Some(d) = self.details.get_mut(&chat) {
            d.notification = notification_settings(v);
        }
    }
    fn revision(&self, chat: i64) -> u64 {
        self.details.get(&chat).map_or(0, |d| d.revision)
    }
}

fn count(v: &Value) -> Option<i32> {
    v.as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| *n >= 0)
}
fn complete_chat(v: &Value, chat: i64) -> bool {
    kind(v) == "chat"
        && number(&v["id"]) == chat
        && v["positions"].is_array()
        && v["type"].is_object()
        && v["permissions"].is_object()
        && v["title"].is_string()
        && v["is_marked_as_unread"].is_boolean()
        && v["view_as_topics"].is_boolean()
        && count(&v["unread_count"]).is_some()
        && notification_settings(&v["notification_settings"]).is_some()
}
fn latest_message(chat: i64, v: &Value) -> Option<i64> {
    let id = number(&v["id"]);
    (id > 0
        && !crate::sponsored::is_sponsored_id(id)
        && number(&v["chat_id"]) == chat
        && kind(v) == "message"
        && v["sending_state"].is_null()
        && v["scheduling_state"].is_null()
        && crate::media::unavailable_message_reason(v).is_none())
    .then_some(id)
}

/// setChatNotificationSettings replaces the complete object. Do not manufacture
/// omitted values: only a full typed settings snapshot is eligible, and only
/// the explicit mute/default fields change.
fn notification_settings(v: &Value) -> Option<Value> {
    const BOOLS: [&str; 12] = [
        "use_default_mute_for",
        "use_default_sound",
        "use_default_show_preview",
        "show_preview",
        "use_default_mute_stories",
        "mute_stories",
        "use_default_story_sound",
        "use_default_show_story_poster",
        "show_story_poster",
        "use_default_disable_pinned_message_notifications",
        "disable_pinned_message_notifications",
        "use_default_disable_mention_notifications",
    ];
    if kind(v) != "chatNotificationSettings"
        || BOOLS.iter().any(|field| v[*field].as_bool().is_none())
        || v["disable_mention_notifications"].as_bool().is_none()
        || v["mute_for"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .is_none_or(|n| n < 0)
        || !["sound_id", "story_sound_id"].iter().all(|field| {
            v[*field].as_i64().is_some()
                || v[*field].as_str().is_some_and(|s| s.parse::<i64>().is_ok())
        })
    {
        return None;
    }
    Some(v.clone())
}
impl State {
    pub(super) fn invalidate_organization(&mut self) {
        self.close_members_scope();
        self.close_group_info_scope();
        self.cancel_private_contact_scope();
        self.cancel_context_block_scope(
            "The chat or folder changed before the block was submitted.",
        );
        if let Some(target) = self.organization.invalidate() {
            self.organization_failed(target, "The chat or folder changed. Reopen chat actions.");
        }
    }
    /// Explicit replacement by another contextual information panel drops a
    /// former menu capability, never a native mutation or its refresh.
    pub(super) fn revoke_organization_review(&mut self) {
        if let Some(target) = self.organization.invalidate() {
            self.take_queued_requests(|q| matches!(q, Request::OrganizationQuery(t) | Request::OrganizationVerify(t) if *t==target));
            self.organization_failed(
                target,
                "The chat or action context changed. Reopen chat actions.",
            );
        }
    }
    pub(super) fn receipt_organization_blocked(&self, chat: i64) -> bool {
        // Pending explicit mutations always own their native boundary. An
        // unresolved snapshot of a previous view must not become a permanent
        // suppression of ordinary reading after an explicit reopen; the
        // receipt actor separately pins accepted same-view MarkUnread actions.
        self.organization_busy(chat)
    }
    fn organization_busy(&self, chat: i64) -> bool {
        self.pending.values().any(|r| match r {
            Request::OrganizationChange { target, .. }
            | Request::OrganizationRefresh { target, .. } => target.chat == chat,
            _ => false,
        })
    }
    fn organization_active(&self, target: Target) -> bool {
        self.ready_for_actions()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && self.view.chat == target.chat
            && self.view.generation == target.view_generation
            && self.lists.active() == target.list
            && self.lists.known(target.list)
            && self.chats.contains_key(&target.chat)
            && self.organization.revision(target.chat) == target.revision
    }
    fn organization_failed(&mut self, target: Target, reason: impl Into<String>) {
        self.events.push_back(Event::ChatOrganizationFailed {
            chat_id: target.chat,
            list: target.list,
            generation: target.generation,
            reason: reason.into(),
        })
    }
    fn organization_result(&mut self, target: Target, action: Action, outcome: Outcome) {
        self.events.push_back(Event::ChatOrganizationResult {
            chat_id: target.chat,
            list: target.list,
            generation: target.generation,
            action,
            outcome,
        });
    }
    pub(super) fn inspect_organization(&mut self, chat: i64, list: ChatList, generation: u64) {
        let target = Target {
            chat,
            list,
            generation,
            view_generation: self.view.generation,
            revision: self.organization.revision(chat),
        };
        if generation <= self.organization.latest {
            self.organization_failed(target, "This chat action menu is stale.");
            return;
        }
        self.organization.latest = generation;
        self.organization.selected = None;
        self.organization.checking = None;
        if !self.organization_active(target) || self.organization_busy(chat) {
            self.organization_failed(
                target,
                "Open this chat in a current list and wait for pending changes.",
            );
            return;
        }
        self.organization.checking = Some(target);
        if self.organization.uncertain.contains(&chat) {
            self.request(
                Request::OrganizationVerify(target),
                json!({"@type":"getChat","chat_id":chat}),
            );
        } else {
            self.request(
                Request::OrganizationQuery(target),
                json!({"@type":"getChatListsToAddChat","chat_id":chat}),
            );
        }
    }

    fn latest_markable(&self, chat: i64) -> Option<i64> {
        let id = self.organization.details.get(&chat)?.last_message?;
        if self.view.chat == chat && self.view.contexts.get(&id).is_some_and(|c| c.ephemeral) {
            return None;
        }
        Some(id)
    }

    fn available_organization_actions(
        &self,
        target: Target,
        possible_lists: &Value,
    ) -> Vec<Action> {
        let mut actions = vec![];
        let chat = &self.chats[&target.chat];
        let Some(details) = self.organization.details.get(&target.chat) else {
            return actions;
        };
        let main = self.lists.order(chat.id, ChatList::Main) > 0;
        let archive = self.lists.order(chat.id, ChatList::Archive) > 0;
        if let Some(dest) = match (main, archive) {
            (true, false) => Some(ChatList::Archive),
            (false, true) => Some(ChatList::Main),
            _ => None,
        } && list(possible_lists).any(|l| ChatList::decode(l) == Some(dest))
        {
            actions.push(Action::MoveTo(dest));
        }
        if let Some(pinned) = self.lists.pinned(chat.id, target.list) {
            actions.push(Action::SetPinned(!pinned));
        }
        if details.unread_count == Some(0) {
            if let Some(marked) = chat.marked_unread {
                actions.push(if marked {
                    Action::MarkRead
                } else {
                    Action::MarkUnread
                });
            }
        } else if details.unread_count.is_some_and(|n| n > 0)
            && self.latest_markable(chat.id).is_some()
            && details.view_as_topics == Some(false)
        {
            actions.push(Action::MarkRead);
        }
        if self.access.notification_settings_allowed(chat.id)
            && let Some(settings) = details.notification.as_ref()
        {
            if settings["use_default_mute_for"] == true {
                actions.push(Action::Notifications(NotificationChoice::Mute));
                actions.push(Action::Notifications(NotificationChoice::Unmute));
            } else {
                actions.push(Action::Notifications(
                    if number(&settings["mute_for"]) > 0 {
                        NotificationChoice::Unmute
                    } else {
                        NotificationChoice::Mute
                    },
                ));
                actions.push(Action::Notifications(NotificationChoice::Default));
            }
        }
        actions
    }
    pub(super) fn organization_verify_reply(&mut self, target: Target, v: &Value) {
        if self.organization.checking != Some(target) {
            return;
        }
        if !self.organization_active(target) || !complete_chat(v, target.chat) {
            self.organization.checking = None;
            self.organization_failed(
                target,
                "Current chat state could not be verified. Reopen chat actions to retry.",
            );
            return;
        }
        self.ingest_chat(v);
        let target = Target {
            revision: self.organization.revision(target.chat),
            ..target
        };
        self.organization.checking = Some(target);
        self.request(
            Request::OrganizationQuery(target),
            json!({"@type":"getChatListsToAddChat","chat_id":target.chat}),
        );
    }
    pub(super) fn organization_query_reply(&mut self, target: Target, v: &Value) {
        if target.generation != self.organization.latest
            || self.organization.checking != Some(target)
        {
            return;
        }
        self.organization.checking = None;
        if !self.organization_active(target) || self.organization_busy(target.chat) {
            self.organization_failed(target, "The chat or list changed. Reopen the action menu.");
            return;
        }
        if kind(v) != "chatLists" || !v["chat_lists"].is_array() {
            self.organization_failed(
                target,
                if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected chat action response.".into()
                },
            );
            return;
        }
        let actions = self.available_organization_actions(target, &v["chat_lists"]);
        self.organization.selected = Some(Grant {
            target,
            actions: actions.clone(),
        });
        self.events.push_back(Event::ChatOrganization {
            chat_id: target.chat,
            list: target.list,
            generation: target.generation,
            actions,
        });
    }

    pub(super) fn change_organization(
        &mut self,
        chat: i64,
        list: ChatList,
        generation: u64,
        action: Action,
    ) {
        let requested = Target {
            chat,
            list,
            generation,
            view_generation: self.view.generation,
            revision: self.organization.revision(chat),
        };
        if self.organization_busy(chat) {
            return;
        } // the exact original request will settle once
        let selected = self.organization.selected.as_ref();
        if !selected
            .is_some_and(|grant| grant.target == requested && grant.actions.contains(&action))
            || !self.organization_active(requested)
            || generation != self.organization.latest
        {
            self.organization_result(
                requested,
                action,
                Outcome::Failed(
                    "This chat action is no longer current. Reopen the action menu.".into(),
                ),
            );
            return;
        }
        self.organization.selected = None;
        let details = &self.organization.details[&chat];
        let wire = match action {
            Action::MoveTo(destination) => {
                json!({"@type":"addChatToList","chat_id":chat,"chat_list":destination.wire()})
            }
            Action::SetPinned(pinned) => {
                json!({"@type":"toggleChatIsPinned","chat_list":list.wire(),"chat_id":chat,"is_pinned":pinned})
            }
            Action::MarkUnread => {
                json!({"@type":"toggleChatIsMarkedAsUnread","chat_id":chat,"is_marked_as_unread":true})
            }
            Action::MarkRead if details.unread_count == Some(0) => {
                json!({"@type":"toggleChatIsMarkedAsUnread","chat_id":chat,"is_marked_as_unread":false})
            }
            Action::MarkRead => {
                let Some(latest) = self.latest_markable(chat) else {
                    self.organization_result(requested, action, Outcome::Failed(
                        "The latest message cannot safely be marked read; no viewing request was sent.".into(),
                    ));
                    return;
                };
                // This is sent only after the explicit Mark as read action.
                // TDLib 1.8.66's DialogHistory force_read path also clears
                // the manually marked-unread flag.
                json!({"@type":"viewMessages","chat_id":chat,"message_ids":[latest],"source":{"@type":"messageSourceChatHistory"},"force_read":true})
            }
            Action::Notifications(choice) => {
                let Some(mut settings) = details.notification.clone() else {
                    return;
                };
                if !self.access.notification_settings_allowed(chat) {
                    self.organization_result(
                        requested,
                        action,
                        Outcome::Failed(
                            "Notification settings are unavailable for this chat.".into(),
                        ),
                    );
                    return;
                }
                settings["use_default_mute_for"] = json!(choice == NotificationChoice::Default);
                settings["mute_for"] = json!(if choice == NotificationChoice::Mute {
                    i32::MAX
                } else {
                    0
                });
                json!({"@type":"setChatNotificationSettings","chat_id":chat,"notification_settings":settings})
            }
        };
        self.request(
            Request::OrganizationChange {
                target: requested,
                action,
            },
            wire,
        );
    }
    pub(super) fn allow_native_manual_read_dispatch(&mut self, raw: &Value) -> bool {
        if kind(raw) != "viewMessages" {
            return true;
        }
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return true;
        };
        let Some(Request::OrganizationChange {
            target,
            action: Action::MarkRead,
        }) = self.pending.get(&tag)
        else {
            return true;
        };
        let target = *target;
        if self.organization_active(target)
            && number(&raw["chat_id"]) == target.chat
            && kind(&raw["source"]) == "messageSourceChatHistory"
            && raw["force_read"] == true
            && self
                .latest_markable(target.chat)
                .is_some_and(|id| raw["message_ids"] == json!([id]))
        {
            return true;
        }
        self.pending.remove(&tag);
        self.organization_result(target, Action::MarkRead, Outcome::Failed(
            "The latest message changed or cannot safely be marked read; no viewing request was sent.".into(),
        ));
        false
    }
    pub(super) fn organization_change_reply(&mut self, target: Target, action: Action, v: &Value) {
        if kind(v) != "ok" {
            self.organization_result(
                target,
                action,
                Outcome::Failed(if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected chat action response.".into()
                }),
            );
            return;
        }
        if matches!(action, Action::MarkUnread | Action::MarkRead) {
            self.receipt_manual_mark(
                target.chat,
                target.view_generation,
                action == Action::MarkUnread,
            );
        }
        // Acknowledge only after TDLib accepts the command, then reconcile its
        // chat snapshot. Never manufacture an order, unread count or mute flag.
        if !self.ready_for_actions() {
            self.organization.uncertain.insert(target.chat);
            self.organization_result(target, action, Outcome::AcceptedNeedsRefresh);
            return;
        }
        let revision = self.organization.revision(target.chat);
        self.request(
            Request::OrganizationRefresh {
                target,
                action,
                revision,
            },
            json!({"@type":"getChat","chat_id":target.chat}),
        );
    }
    pub(super) fn organization_refresh_reply(
        &mut self,
        target: Target,
        action: Action,
        revision: u64,
        v: &Value,
    ) {
        let reconciled = complete_chat(v, target.chat)
            && revision == self.organization.revision(target.chat)
            && self.ready_for_actions();
        if reconciled {
            self.ingest_chat(v);
        } else {
            self.organization.uncertain.insert(target.chat);
        }
        // A live update that arrived after the request owns the newer state.
        if self.ready_for_actions() && self.chats_dirty {
            self.publish_chats();
        }
        self.organization_result(
            target,
            action,
            if reconciled {
                Outcome::Applied
            } else {
                Outcome::AcceptedNeedsRefresh
            },
        );
    }
}
