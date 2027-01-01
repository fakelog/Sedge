//! Project TDLib's per-chat, personal and default rights into simple text eligibility.
//! Unknown and paid destinations fail closed; this client never spends Stars.
use crate::media::MediaKind;
use serde_json::Value;
use std::collections::HashMap;
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum Target {
    User(i64),
    Basic(i64),
    Super(i64),
    Unsupported,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SponsoredPeerIdentity {
    Private(i64),
    Supergroup { id: i64, channel: bool },
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VoiceTarget {
    Saved(i64),
    User(i64),
    Basic(i64),
    Super(i64),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PollTarget {
    Saved(i64),
    Bot(i64),
    Basic(i64),
    Super { id: i64, channel: bool },
}
impl PollTarget {
    pub(super) fn anonymous_only(self) -> bool {
        matches!(self, Self::Super { channel: true, .. })
    }
}
pub(super) struct PollChatProof(ChatRule);
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeliveryTarget {
    Saved(i64),
    User(i64),
    Basic(i64),
    Super(i64),
}
pub(super) struct DeliveryChatProof(ChatRule);
#[derive(Clone, PartialEq, Eq)]
pub(super) struct BasicDeliveryAuthority {
    target: DeliveryTarget,
    own: i64,
    rights: SendRights,
    role: Option<Role>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewedMediaTarget {
    Saved(i64),
    User(i64),
    Basic(i64),
    Super(i64),
}
pub(super) struct ReviewedMediaChatProof(ChatRule);
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReviewedMediaAuthority {
    target: ReviewedMediaTarget,
    media: MediaKind,
    rights: SendRights,
    role: Option<Role>,
    own: i64,
}

pub(super) type VideoTarget = ReviewedMediaTarget;
pub(super) type VideoChatProof = ReviewedMediaChatProof;
pub(super) type VideoAuthority = ReviewedMediaAuthority;
/// Cached authority stamp for invalidating a still-queued poll edit. Actual
/// edit permission is independently verified through getMessageProperties.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct PollStopAuthority {
    target: Target,
    role: Option<Role>,
    admin_edit: Option<bool>,
    defaults: SendRights,
    own_private: bool,
}

#[derive(Clone)]
struct ChatRule {
    target: Target,
    channel_type: Option<bool>,
    default: SendRights,
    blocked: bool,
    poll_block_known: bool,
    block_list_empty: bool,
    protected: bool,
}
#[derive(Default)]
pub(super) struct Access {
    chats: HashMap<i64, ChatRule>,
    groups: HashMap<Target, Group>,
    users: HashMap<i64, bool>,
    poll_bots: HashMap<i64, bool>,
    callback_bots: std::collections::HashSet<i64>,
    delivery_users: HashMap<i64, bool>,
    reviewed_basic_regular_users: std::collections::HashSet<i64>,
    contact_add_people: std::collections::HashSet<i64>,
    block_people: std::collections::HashSet<i64>,
    own: i64,
    person_own: i64,
}
#[derive(Clone)]
struct Group {
    role: Role,
    inactive: bool,
    broadcast: bool,
    channel: Option<bool>,
    direct: Option<bool>,
    paid: bool,
    join_to_send: bool,
    forward_regular: bool,
    paid_free: bool,
    forum: Option<bool>,
    poll_channel: Option<bool>,
    poll_ordinary: Option<bool>,
    poll_edit_admin: Option<bool>,
}
#[derive(Clone, PartialEq, Eq)]
enum Role {
    Owner(bool),
    Admin(Option<bool>),
    Member,
    Restricted(bool, SendRights),
    Left,
    Banned,
    Unknown,
}
#[derive(Clone, Default, PartialEq, Eq)]
struct SendRights {
    text: Option<bool>,
    media: [Option<bool>; 8],
    reactions: Option<bool>,
    polls: Option<bool>,
}
impl SendRights {
    fn project(v: &Value) -> Self {
        use MediaKind::*;
        Self {
            text: v["can_send_basic_messages"].as_bool(),
            reactions: v["can_react_to_messages"].as_bool(),
            polls: v["can_send_polls"].as_bool(),
            media: [
                Photo, Video, Document, Audio, VoiceNote, VideoNote, Sticker, Animation,
            ]
            .map(|m| v[m.permission_field()].as_bool()),
        }
    }
    fn allowed(&self, kind: Option<MediaKind>) -> Option<bool> {
        kind.map_or(self.text, |k| self.media[k as usize])
    }
}
fn id(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}
fn typ(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or("")
}
pub(super) use crate::contact::regular_person_id as block_person;
impl Access {
    pub(super) fn own(&mut self, id: i64) {
        self.own = id
    }
    pub(super) fn chat(&mut self, c: &Value) {
        let t = &c["type"];
        let target = match typ(t) {
            "chatTypePrivate" => Target::User(id(&t["user_id"])),
            "chatTypeBasicGroup" => Target::Basic(id(&t["basic_group_id"])),
            "chatTypeSupergroup" => Target::Super(id(&t["supergroup_id"])),
            _ => Target::Unsupported,
        };
        self.chats.insert(
            id(&c["id"]),
            ChatRule {
                target,
                channel_type: t["is_channel"].as_bool(),
                default: SendRights::project(&c["permissions"]),
                blocked: typ(&c["block_list"]) == "blockListMain",
                poll_block_known: c.get("block_list").is_some_and(|v| {
                    v.is_null() || matches!(typ(v), "blockListMain" | "blockListStories")
                }),
                block_list_empty: c.get("block_list").is_some_and(Value::is_null),
                protected: c["has_protected_content"] != false,
            },
        );
    }
    /// TDLib treats revoke as always true for supergroups, channels and secret chats.
    pub(super) fn local_delete_scope(&self, chat: i64) -> bool {
        self.chats
            .get(&chat)
            .is_some_and(|r| matches!(r.target, Target::User(_) | Target::Basic(_)))
    }
    pub(super) fn permissions(&mut self, chat: i64, p: &Value) {
        if let Some(rule) = self.chats.get_mut(&chat) {
            rule.default = SendRights::project(p)
        }
    }
    pub(super) fn permits_media_download(&self, chat: i64) -> bool {
        self.chats
            .get(&chat)
            .is_some_and(|r| !r.protected && !matches!(r.target, Target::Unsupported))
    }
    pub(super) fn protected(&mut self, chat: i64, protected: bool) {
        if let Some(rule) = self.chats.get_mut(&chat) {
            rule.protected = protected;
        }
    }
    pub(super) fn blocked(&mut self, chat: i64, blocked: bool) {
        if let Some(rule) = self.chats.get_mut(&chat) {
            rule.blocked = blocked;
            rule.poll_block_known = true
        }
    }
    pub(super) fn poll_block_observed(&mut self, chat: i64, value: Option<&Value>) {
        if let Some(rule) = self.chats.get_mut(&chat) {
            rule.block_list_empty = value.is_some_and(Value::is_null);
            rule.poll_block_known = value.is_some_and(|v| {
                v.is_null() || matches!(typ(v), "blockListMain" | "blockListStories")
            });
        }
    }
    pub(super) fn voice_target(&self, chat: i64) -> Option<VoiceTarget> {
        let c = self.chats.get(&chat)?;
        if c.blocked {
            return None;
        }
        match c.target {
            Target::User(i) if i > 0 && i == self.own => Some(VoiceTarget::Saved(i)),
            Target::User(i) if i > 0 => Some(VoiceTarget::User(i)),
            Target::Basic(i) if i > 0 => Some(VoiceTarget::Basic(i)),
            Target::Super(i) if i > 0 && c.channel_type == Some(false) => {
                Some(VoiceTarget::Super(i))
            }
            _ => None,
        }
    }
    pub(super) fn voice_fresh_chat(&self, chat: i64, target: VoiceTarget, raw: &Value) -> bool {
        if typ(raw) != "chat"
            || id(&raw["id"]) != chat
            || raw["has_protected_content"] != false
            || raw["permissions"]["can_send_voice_notes"] != true
            || (!raw["block_list"].is_null() && typ(&raw["block_list"]) != "blockListStories")
        {
            return false;
        }
        let mut check = Access::default();
        check.own(self.own);
        check.chat(raw);
        check.voice_target(chat) == Some(target)
    }
    pub(super) fn voice_fresh_group(
        &self,
        chat: i64,
        target: VoiceTarget,
        raw: &Value,
        chat_raw: &Value,
    ) -> bool {
        let (basic, i, t) = match target {
            VoiceTarget::Basic(i) => (true, i, "basicGroup"),
            VoiceTarget::Super(i) => (false, i, "supergroup"),
            _ => return false,
        };
        if typ(raw) != t || id(&raw["id"]) != i || !self.voice_fresh_chat(chat, target, chat_raw) {
            return false;
        }
        if !basic
            && (raw["is_channel"] != false
                || raw["is_direct_messages_group"] != false
                || raw["is_forum"] != false
                || raw["is_broadcast_group"] != false
                || raw["paid_message_star_count"].as_i64() != Some(0))
        {
            return false;
        }
        let mut check = Access::default();
        check.own(self.own);
        check.chat(chat_raw);
        check.group(raw, basic);
        check.can_send_media(chat, MediaKind::VoiceNote) == Some(true)
    }
    pub(super) fn private_user(&self, chat: i64) -> Option<i64> {
        match self.chats.get(&chat)?.target {
            Target::User(i) if i > 0 && i != self.own => Some(i),
            _ => None,
        }
    }
    fn callback_bot(v: &Value) -> bool {
        typ(v) == "user"
            && (1..(1i64 << 53)).contains(&id(&v["id"]))
            && v["have_access"] == true
            && v["is_support"] == false
            && v["restriction_info"].is_null()
            && v["paid_message_star_count"].as_i64() == Some(0)
            && typ(&v["type"]) == "userTypeBot"
            && v["type"]["has_topics"] == false
    }
    pub(super) fn callback_peer(&self, chat: i64) -> Option<i64> {
        let r = self.chats.get(&chat)?;
        let bot = self.private_user(chat)?;
        (self.known_own_user().is_some_and(|own| own != bot)
            && !r.protected
            && !r.blocked
            && r.block_list_empty
            && self.callback_bots.contains(&bot))
        .then_some(bot)
    }
    pub(super) fn callback_fresh_chat(&self, chat: i64, bot: i64, v: &Value) -> bool {
        self.callback_peer(chat) == Some(bot)
            && typ(v) == "chat"
            && v["id"].as_i64() == Some(chat)
            && typ(&v["type"]) == "chatTypePrivate"
            && v["type"]["user_id"].as_i64() == Some(bot)
            && v["has_protected_content"] == false
            && v.get("block_list").is_some_and(Value::is_null)
    }
    pub(super) fn callback_fresh_bot(&self, bot: i64, v: &Value) -> bool {
        self.callback_bots.contains(&bot) && v["id"].as_i64() == Some(bot) && Self::callback_bot(v)
    }
    fn ordinary_private_peer(&self, chat: i64) -> Option<i64> {
        let rule = self.chats.get(&chat)?;
        let peer = self.private_user(chat)?;
        (self.known_own_user().is_some_and(|own| own != peer)
            && self.block_people.contains(&peer)
            && !rule.protected
            && !rule.blocked
            && rule.block_list_empty)
            .then_some(peer)
    }
    pub(super) fn read_date_peer(&self, chat: i64) -> Option<i64> {
        self.ordinary_private_peer(chat)
    }
    pub(super) fn profile_photo_peer(&self, chat: i64) -> Option<i64> {
        self.ordinary_private_peer(chat)
    }
    pub(super) fn observe_person_own(&mut self, own: i64) {
        self.person_own = if (1..(1i64 << 53)).contains(&own) {
            own
        } else {
            0
        };
    }
    pub(super) fn known_own_user(&self) -> Option<i64> {
        (self.person_own > 0).then_some(self.person_own)
    }
    pub(super) fn observe_contact_management_user(&mut self, v: &Value) {
        let Some(uid) = v["id"].as_i64().filter(|i| *i > 0) else {
            return;
        };
        if v["is_contact"] == false
            && crate::contact::managed_person(v).is_some_and(|p| p.supports_add())
        {
            self.contact_add_people.insert(uid);
        } else {
            self.contact_add_people.remove(&uid);
        }
    }
    pub(super) fn contact_change_uncertain(&mut self, uid: i64) {
        self.contact_add_people.remove(&uid);
    }
    pub(super) fn contact_change_verified(
        &mut self,
        person: &crate::contact::ManagedPerson,
        added: bool,
    ) {
        if !added && person.supports_add() {
            self.contact_add_people.insert(person.user_id);
        } else {
            self.contact_add_people.remove(&person.user_id);
        }
    }
    pub(super) fn add_contact_candidate(&self, chat: i64) -> Option<i64> {
        let rule = self.chats.get(&chat)?;
        let Target::User(uid) = rule.target else {
            return None;
        };
        (self.known_own_user().is_some_and(|owner| owner != uid)
            && rule.block_list_empty
            && !rule.blocked
            && self.contact_add_people.contains(&uid))
        .then_some(uid)
    }
    pub(super) fn observe_block_person(&mut self, v: &Value) {
        let Some(i) = v["id"].as_i64().filter(|id| *id > 0) else {
            return;
        };
        if block_person(v) == Some(i) {
            self.block_people.insert(i);
        } else {
            self.block_people.remove(&i);
        }
    }
    pub(super) fn block_user_candidate(&self, chat: i64) -> Option<i64> {
        let rule = self.chats.get(&chat)?;
        let Target::User(i) = rule.target else {
            return None;
        };
        (self.known_own_user().is_some_and(|owner| owner != i)
            && rule.block_list_empty
            && !rule.blocked
            && self.block_people.contains(&i))
        .then_some(i)
    }
    pub(super) fn member_target(&self, chat: i64) -> Option<crate::members::MemberTarget> {
        use crate::members::{MemberKind as K, MemberTarget};
        let rule = self.chats.get(&chat)?;
        match rule.target {
            Target::Basic(group) if (1..(1i64 << 53)).contains(&group) => Some(MemberTarget {
                kind: K::BasicGroup,
                group,
            }),
            Target::Super(group) if (1..(1i64 << 53)).contains(&group) => Some(MemberTarget {
                kind: if rule.channel_type? {
                    K::Channel
                } else {
                    K::Supergroup
                },
                group,
            }),
            _ => None,
        }
    }
    pub(super) fn supergroup_id(&self, chat: i64) -> Option<i64> {
        match self.chats.get(&chat)?.target {
            Target::Super(id) if id > 0 => Some(id),
            _ => None,
        }
    }
    pub(super) fn sponsored_channel(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(|r| {
            matches!(r.target, Target::Super(id) if id > 0)
                && r.channel_type == Some(true)
                && self
                    .groups
                    .get(&r.target)
                    .is_none_or(|g| g.channel == Some(true) && g.direct == Some(false))
        })
    }
    pub(super) fn channel_source(&self, chat: i64) -> Option<i64> {
        let r = self.chats.get(&chat)?;
        let Target::Super(group) = r.target else {
            return None;
        };
        let g = self.groups.get(&r.target)?;
        (group > 0
            && r.channel_type == Some(true)
            && g.channel == Some(true)
            && g.direct == Some(false)
            && !r.blocked)
            .then_some(group)
    }
    /// If TDLib has already projected a conflicting group update, an older
    /// full-info reply must not re-authorize a discussion.
    pub(super) fn discussion_group_not_conflicting(&self, group: i64) -> bool {
        self.groups.get(&Target::Super(group)).is_none_or(|g| {
            g.channel == Some(false) && g.direct == Some(false) && g.forum == Some(false)
        })
    }
    /// Exact verified native public-peer identity, independent of its title.
    pub(super) fn sponsored_peer_identity(&self, chat: i64) -> Option<SponsoredPeerIdentity> {
        let rule = self.chats.get(&chat)?;
        if rule.blocked || !rule.poll_block_known {
            return None;
        }
        match rule.target {
            Target::User(id) if id > 0 && id != self.own => {
                Some(SponsoredPeerIdentity::Private(id))
            }
            Target::Super(id) if id > 0 => {
                let channel = rule.channel_type?;
                let group = self.groups.get(&rule.target)?;
                (group.direct == Some(false) && !group.inactive && group.channel == Some(channel))
                    .then_some(SponsoredPeerIdentity::Supergroup { id, channel })
            }
            _ => None,
        }
    }
    pub(super) fn sponsored_peer_fresh_chat(
        &self,
        chat: i64,
        identity: SponsoredPeerIdentity,
        raw: &Value,
    ) -> bool {
        if typ(raw) != "chat"
            || id(&raw["id"]) != chat
            || !raw
                .get("block_list")
                .is_some_and(|v| v.is_null() || typ(v) == "blockListStories")
        {
            return false;
        }
        let t = &raw["type"];
        match identity {
            SponsoredPeerIdentity::Private(user) => {
                typ(t) == "chatTypePrivate" && id(&t["user_id"]) == user
            }
            SponsoredPeerIdentity::Supergroup { id: group, channel } => {
                typ(t) == "chatTypeSupergroup"
                    && id(&t["supergroup_id"]) == group
                    && t["is_channel"].as_bool() == Some(channel)
            }
        }
    }
    /// Known non-secret chat type and whether ordinary anchor navigation is supported.
    pub(super) fn global_search_scope(&self, chat: i64) -> Option<(bool, bool)> {
        let rule = self.chats.get(&chat)?;
        let anchor = match rule.target {
            Target::User(id) | Target::Basic(id) if id > 0 => true,
            Target::Super(id) if id > 0 => self
                .groups
                .get(&rule.target)
                .is_some_and(|g| g.forum == Some(false) && g.direct == Some(false) && !g.inactive),
            _ => return None,
        };
        Some((anchor, rule.protected))
    }
    pub(super) fn forum_available(&self, chat: i64) -> Option<bool> {
        match self.chats.get(&chat)?.target {
            Target::Super(id) => self.groups.get(&Target::Super(id))?.forum,
            Target::Basic(_) | Target::User(_) => Some(false),
            _ => None,
        }
    }
    pub(super) fn is_own_user(&self, user: i64) -> bool {
        self.own > 0 && self.own == user
    }
    pub(super) fn typing_scope(&self, chat: i64) -> bool {
        self.own > 0
            && self.chats.get(&chat).is_some_and(|r| {
                !r.blocked
                    && match r.target {
                        Target::User(i) => i > 0 && i != self.own,
                        Target::Basic(i) | Target::Super(i) => {
                            i > 0
                                && self.groups.get(&r.target).is_some_and(|g| {
                                    g.forward_regular
                                        && g.forum == Some(false)
                                        && g.channel == Some(false)
                                        && g.direct == Some(false)
                                        && g.paid_free
                                        && !g.paid
                                        && !g.broadcast
                                        && !g.inactive
                                        && matches!(
                                            &g.role,
                                            Role::Owner(true)
                                                | Role::Admin(_)
                                                | Role::Member
                                                | Role::Restricted(true, _)
                                        )
                                })
                        }
                        Target::Unsupported => false,
                    }
            })
    }
    /// Scoped text sending starts conservatively: a verified actual member,
    /// explicit text grant and paid-free ordinary forum. Never join or pay.
    pub(super) fn forum_text_allowed(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(|r| {
            matches!(r.target, Target::Super(i) if i > 0)
                && !r.blocked
                && r.default.text == Some(true)
                && self.groups.get(&r.target).is_some_and(|g| {
                    g.forum == Some(true)
                        && !g.inactive
                        && !g.broadcast
                        && g.paid_free
                        && !g.paid
                        && match &g.role {
                            Role::Owner(true) | Role::Admin(_) | Role::Member => true,
                            Role::Restricted(true, rights) => rights.text == Some(true),
                            _ => false,
                        }
                })
        })
    }
    pub(super) fn notification_chat_matches(&self, chat: i64, v: &Value) -> bool {
        if typ(v) != "chat"
            || v["id"].as_i64() != Some(chat)
            || v["view_as_topics"] != false
            || !self.notification_settings_allowed(chat)
        {
            return false;
        }
        let t = &v["type"];
        match self.chats.get(&chat).map(|c| c.target) {
            Some(Target::User(uid)) => {
                typ(t) == "chatTypePrivate" && t["user_id"].as_i64() == Some(uid)
            }
            Some(Target::Basic(id)) => {
                typ(t) == "chatTypeBasicGroup" && t["basic_group_id"].as_i64() == Some(id)
            }
            Some(Target::Super(id)) => {
                typ(t) == "chatTypeSupergroup"
                    && t["supergroup_id"].as_i64() == Some(id)
                    && t["is_channel"].as_bool()
                        == self.chats.get(&chat).and_then(|c| c.channel_type)
            }
            _ => false,
        }
    }
    pub(super) fn notification_settings_allowed(&self, chat: i64) -> bool {
        match self.chats.get(&chat).map(|c| c.target) {
            Some(Target::User(id)) => self.own > 0 && id > 0 && id != self.own,
            Some(Target::Basic(id) | Target::Super(id)) => id > 0,
            _ => false,
        }
    }
    pub(super) fn private_verdict(&mut self, user: i64, v: &Value) {
        match typ(v) {
            "canSendMessageToUserResultOk" => {
                self.users.insert(user, true);
            }
            "canSendMessageToUserResultUserIsDeleted"
            | "canSendMessageToUserResultUserRestrictsNewChats"
            | "canSendMessageToUserResultUserHasPaidMessages" => {
                self.users.insert(user, false);
            }
            _ => {
                self.users.remove(&user);
            }
        }
    }
    pub(super) fn reset_private(&mut self, user: i64) {
        self.users.remove(&user);
    }
    pub(super) fn group(&mut self, g: &Value, basic: bool) {
        let s = &g["status"];
        let role = match typ(s) {
            "chatMemberStatusCreator" => Role::Owner(s["is_member"] == true),
            "chatMemberStatusAdministrator" => {
                Role::Admin(s["rights"]["can_post_messages"].as_bool())
            }
            "chatMemberStatusMember" => Role::Member,
            "chatMemberStatusRestricted" => Role::Restricted(
                s["is_member"] == true,
                SendRights::project(&s["permissions"]),
            ),
            "chatMemberStatusLeft" => Role::Left,
            "chatMemberStatusBanned" => Role::Banned,
            _ => Role::Unknown,
        };
        self.groups.insert(
            if basic {
                Target::Basic(id(&g["id"]))
            } else {
                Target::Super(id(&g["id"]))
            },
            Group {
                role,
                inactive: basic && g["is_active"] != true || g["is_direct_messages_group"] == true,
                broadcast: g["is_channel"] == true || g["is_broadcast_group"] == true,
                channel: if basic {
                    Some(false)
                } else {
                    g["is_channel"].as_bool()
                },
                direct: if basic {
                    Some(false)
                } else {
                    g["is_direct_messages_group"].as_bool()
                },
                paid: id(&g["paid_message_star_count"]) > 0,
                join_to_send: basic || g["join_to_send_messages"] == true,
                forward_regular: basic
                    || (g["is_forum"] == false && g["is_direct_messages_group"] == false),
                paid_free: basic || g["paid_message_star_count"].as_i64() == Some(0),
                poll_edit_admin: s["rights"]["can_edit_messages"].as_bool(),
                poll_ordinary: if basic {
                    Some(true)
                } else {
                    g["is_forum"]
                        .as_bool()
                        .zip(g["is_direct_messages_group"].as_bool())
                        .map(|(forum, direct)| !forum && !direct)
                },
                poll_channel: if basic {
                    Some(false)
                } else {
                    g["is_channel"]
                        .as_bool()
                        .zip(g["is_broadcast_group"].as_bool())
                        .map(|(channel, _)| channel)
                },
                forum: if basic {
                    Some(false)
                } else {
                    g["is_forum"]
                        .as_bool()
                        .zip(g["is_channel"].as_bool())
                        .zip(g["is_direct_messages_group"].as_bool())
                        .map(|((forum, channel), direct)| forum && !channel && !direct)
                },
            },
        );
    }
    /// The app has no forum/thread destination picker or secret-chat lifecycle.
    fn forward_regular(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(|r| match r.target {
            Target::User(i) => i > 0,
            Target::Basic(i) | Target::Super(i) => {
                i > 0
                    && self
                        .groups
                        .get(&r.target)
                        .is_some_and(|g| g.forward_regular && !g.inactive)
            }
            Target::Unsupported => false,
        })
    }
    pub(super) fn forward_source_allowed(&self, chat: i64) -> bool {
        self.forward_regular(chat) && self.chats.get(&chat).is_some_and(|r| !r.protected)
    }
    pub(super) fn forward_target_known(&self, chat: i64) -> bool {
        self.forward_regular(chat)
            && self.chats.get(&chat).is_some_and(|r| {
                !r.blocked
                    && match r.target {
                        Target::User(_) => true,
                        Target::Basic(_) | Target::Super(_) => self
                            .groups
                            .get(&r.target)
                            .is_some_and(|g| g.paid_free && !g.paid),
                        Target::Unsupported => false,
                    }
            })
    }
    pub(super) fn forward_target_allowed(&self, chat: i64, private_proven: Option<i64>) -> bool {
        if !self.forward_target_known(chat) {
            return false;
        }
        match self.chats.get(&chat).map(|r| r.target) {
            Some(Target::User(i)) => i == self.own || private_proven == Some(i),
            _ => self.can_send(chat) == Some(true),
        }
    }
    pub(super) fn matches_forward_target(&self, chat: i64, v: &Value) -> bool {
        let t = &v["type"];
        let Some(r) = self.chats.get(&chat) else {
            return false;
        };
        if r.target
            != match typ(t) {
                "chatTypePrivate" => Target::User(id(&t["user_id"])),
                "chatTypeBasicGroup" => Target::Basic(id(&t["basic_group_id"])),
                "chatTypeSupergroup" => Target::Super(id(&t["supergroup_id"])),
                _ => Target::Unsupported,
            }
        {
            return false;
        }
        // For ordinary/restricted members the fresh chat's default right is
        // also necessary; an administrator's role can permit sending despite
        // the member default. Group role/paid state stays update-driven.
        if let Some(group) = self.groups.get(&r.target) {
            if matches!(group.role, Role::Member | Role::Restricted(..)) {
                return v["permissions"]["can_send_basic_messages"] == true;
            }
        }
        true
    }
    /// A reaction is not a text-send permission. Non-posting channel
    /// subscribers can react. Explicit own removal need not satisfy the
    /// addition right, but we still require an ordinary accessible chat.
    /// Native poll sending is separate from ordinary text/media rights. A
    /// bot with private topics is not an ordinary destination in this slice.
    pub(super) fn poll_user(&mut self, user: &Value) {
        let i = id(&user["id"]);
        if i <= 0 {
            return;
        }
        if Self::callback_bot(user) {
            self.callback_bots.insert(i);
        } else {
            self.callback_bots.remove(&i);
        }
        if typ(&user["type"]) == "userTypeRegular" {
            self.reviewed_basic_regular_users.insert(i);
        } else {
            self.reviewed_basic_regular_users.remove(&i);
        }
        match typ(&user["type"]) {
            "userTypeRegular" => {
                self.delivery_users.insert(i, true);
            }
            "userTypeDeleted" => {
                self.delivery_users.insert(i, false);
            }
            "userTypeBot" => {
                if let Some(topics) = user["type"]["has_topics"].as_bool() {
                    self.delivery_users.insert(i, !topics);
                } else {
                    self.delivery_users.remove(&i);
                }
            }
            _ => {
                self.delivery_users.remove(&i);
            }
        }
        match typ(&user["type"]) {
            "userTypeBot" => match user["type"]["has_topics"].as_bool() {
                Some(has_topics) => {
                    self.poll_bots.insert(i, !has_topics);
                }
                None => {
                    self.poll_bots.remove(&i);
                }
            },
            "userTypeRegular" | "userTypeDeleted" => {
                self.poll_bots.insert(i, false);
            }
            _ => {
                self.poll_bots.remove(&i);
            }
        }
    }
    // Outer None = unverified, Some(None) = forbidden.
    fn poll_policy(&self, chat: i64) -> Option<Option<PollTarget>> {
        let r = self.chats.get(&chat)?;
        if !r.poll_block_known {
            return None;
        }
        if r.blocked {
            return Some(None);
        }
        let valid = |i: i64| i > 0 && i.unsigned_abs() <= ((1u64 << 53) - 1);
        let target = match r.target {
            Target::Unsupported => return Some(None),
            Target::User(i) if valid(i) && self.own == i => {
                return Some(r.default.polls?.then_some(PollTarget::Saved(i)));
            }
            Target::User(i) if valid(i) => {
                if !*self.poll_bots.get(&i)? {
                    return Some(None);
                }
                return Some(
                    (r.default.polls? && *self.users.get(&i)?).then_some(PollTarget::Bot(i)),
                );
            }
            Target::Basic(i) if valid(i) => {
                let g = self.groups.get(&r.target)?;
                if g.inactive {
                    return Some(None);
                }
                PollTarget::Basic(i)
            }
            Target::Super(i) if valid(i) => {
                let g = self.groups.get(&r.target)?;
                // Do not infer ordinary/unpaid from missing native fields.
                if !g.poll_ordinary? || g.inactive || g.paid {
                    return Some(None);
                }
                if !g.paid_free {
                    return None;
                }
                PollTarget::Super {
                    id: i,
                    channel: g.poll_channel?,
                }
            }
            _ => return Some(None),
        };
        let g = self.groups.get(&r.target)?;
        let allowed = match &g.role {
            Role::Owner(member) => Some(*member),
            Role::Admin(post) if g.broadcast => *post,
            Role::Admin(_) => Some(true),
            Role::Banned | Role::Restricted(false, _) => Some(false),
            _ if g.broadcast => Some(false),
            Role::Member => r.default.polls,
            Role::Restricted(true, rights) => Some(r.default.polls? && rights.polls?),
            Role::Left | Role::Unknown => Some(false),
        }?;
        Some(allowed.then_some(target))
    }
    pub(super) fn can_send_polls(&self, chat: i64) -> Option<bool> {
        self.poll_policy(chat).map(|target| target.is_some())
    }
    pub(super) fn poll_destination(&self, chat: i64) -> Option<PollTarget> {
        self.poll_policy(chat).flatten()
    }
    pub(super) fn poll_fresh_chat(
        &self,
        chat: i64,
        target: PollTarget,
        raw: &Value,
    ) -> Option<PollChatProof> {
        if typ(raw) != "chat" || id(&raw["id"]) != chat {
            return None;
        }
        let old = self.chats.get(&chat)?;
        let mut check = Access::default();
        check.own(self.own);
        check.chat(raw);
        if let Some(g) = self.groups.get(&old.target) {
            check.groups.insert(old.target, g.clone());
        }
        if let Target::User(i) = old.target {
            if let Some(b) = self.poll_bots.get(&i) {
                check.poll_bots.insert(i, *b);
            }
            if let Some(b) = self.users.get(&i) {
                check.users.insert(i, *b);
            }
        }
        if check.poll_destination(chat) != Some(target) {
            return None;
        }
        Some(PollChatProof(check.chats.remove(&chat)?))
    }
    pub(super) fn poll_fresh_group(
        &self,
        chat: i64,
        target: PollTarget,
        raw: &Value,
        proof: &PollChatProof,
    ) -> bool {
        let (i, basic, kind) = match target {
            PollTarget::Basic(i) => (i, true, "basicGroup"),
            PollTarget::Super { id, .. } => (id, false, "supergroup"),
            _ => return false,
        };
        if typ(raw) != kind || id(&raw["id"]) != i {
            return false;
        }
        // Evaluate the freshly-read group role against the freshly-read chat
        // default permissions, never an older cached permissive default.
        let mut check = Access::default();
        check.chats.insert(chat, proof.0.clone());
        check.group(raw, basic);
        check.poll_destination(chat) == Some(target)
    }
    pub(super) fn poll_fresh_bot(&self, user: i64, raw: &Value) -> bool {
        typ(raw) == "user"
            && id(&raw["id"]) == user
            && typ(&raw["type"]) == "userTypeBot"
            && raw["type"]["has_topics"] == false
            && self.poll_bots.get(&user) == Some(&true)
    }
    /// Poll vote rights belong to the native poll restriction object, not
    /// the chat permission to compose text or create polls. Exclude secret
    /// and unknown chat types but do not conflate reading/voting with posting.
    /// Stopping is an edit, not permission to create or vote. Native
    /// messageProperties is checked separately. Only known ordinary, free,
    /// accessible chats qualify for the initial stop review.
    pub(super) fn poll_stop_scope(&self, chat: i64, channel_post: bool) -> bool {
        self.chats.get(&chat).is_some_and(|r| {
            if !r.poll_block_known || r.blocked {
                return false;
            }
            match r.target {
                Target::User(i) if i > 0 => {
                    !channel_post && (self.own == i || self.users.get(&i) == Some(&true))
                }
                Target::Basic(i) | Target::Super(i) if i > 0 => {
                    self.groups.get(&r.target).is_some_and(|g| {
                        !g.inactive
                            && g.poll_ordinary == Some(true)
                            && g.paid_free
                            && !g.paid
                            && if channel_post {
                                g.poll_channel == Some(true)
                                    && matches!(g.role, Role::Owner(true) | Role::Admin(_))
                            } else {
                                matches!(
                                    g.role,
                                    Role::Owner(true)
                                        | Role::Admin(_)
                                        | Role::Member
                                        | Role::Restricted(true, _)
                                )
                            }
                    })
                }
                _ => false,
            }
        })
    }
    pub(super) fn poll_stop_authority(
        &self,
        chat: i64,
        channel_post: bool,
    ) -> Option<PollStopAuthority> {
        if !self.poll_stop_scope(chat, channel_post) {
            return None;
        }
        let r = self.chats.get(&chat)?;
        let group = self.groups.get(&r.target);
        Some(PollStopAuthority {
            target: r.target,
            role: group.map(|g| g.role.clone()),
            admin_edit: group.and_then(|g| g.poll_edit_admin),
            defaults: r.default.clone(),
            own_private: matches!(r.target,Target::User(i)if self.own==i),
        })
    }
    pub(super) fn poll_vote_scope(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(
            |r| matches!(r.target,Target::User(i)|Target::Basic(i)|Target::Super(i) if i>0),
        )
    }
    pub(super) fn reaction_scope(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(|r| {
            !r.blocked
                && match r.target {
                    Target::User(i) => i > 0,
                    Target::Basic(i) | Target::Super(i) => {
                        i > 0
                            && self.groups.get(&r.target).is_some_and(|g| {
                                !g.inactive
                                    && matches!(
                                        &g.role,
                                        Role::Owner(true)
                                            | Role::Admin(_)
                                            | Role::Member
                                            | Role::Restricted(true, _)
                                    )
                            })
                    }
                    Target::Unsupported => false,
                }
        })
    }
    pub(super) fn can_add_reaction(&self, chat: i64) -> bool {
        self.reaction_scope(chat)
            && self.chats.get(&chat).is_some_and(|r| {
                r.default.reactions == Some(true)
                    && self.groups.get(&r.target).is_none_or(|g| match &g.role {
                        Role::Restricted(true, rights) => rights.reactions == Some(true),
                        _ => true,
                    })
            })
    }
    /// Explicit advanced text mode only in a known free ordinary chat. Do
    /// not infer absence of paid messages, direct groups, or bot topics.
    fn delivery_policy(&self, chat: i64) -> Option<Option<DeliveryTarget>> {
        let r = self.chats.get(&chat)?;
        if !r.poll_block_known {
            return None;
        }
        if r.blocked {
            return Some(None);
        }
        let valid = |i: i64| i > 0 && i.unsigned_abs() <= ((1u64 << 53) - 1);
        let target = match r.target {
            Target::User(i) if valid(i) && i == self.own => DeliveryTarget::Saved(i),
            Target::User(i) if valid(i) => {
                if !*self.delivery_users.get(&i)? {
                    return Some(None);
                }
                DeliveryTarget::User(i)
            }
            Target::Basic(i) if valid(i) => {
                if self.groups.get(&r.target)?.inactive {
                    return Some(None);
                }
                DeliveryTarget::Basic(i)
            }
            Target::Super(i) if valid(i) => {
                let g = self.groups.get(&r.target)?;
                if !g.poll_ordinary? || g.inactive || g.paid {
                    return Some(None);
                }
                if !g.paid_free || g.poll_channel.is_none() || g.direct != Some(false) {
                    return None;
                }
                DeliveryTarget::Super(i)
            }
            _ => return Some(None),
        };
        let permitted = self.can_send(chat)?;
        let permitted = if matches!(target, DeliveryTarget::Saved(_) | DeliveryTarget::User(_)) {
            permitted && r.default.text?
        } else {
            permitted
        };
        Some(permitted.then_some(target))
    }
    pub(super) fn can_send_with_options(&self, chat: i64) -> Option<bool> {
        self.delivery_policy(chat).map(|v| v.is_some())
    }
    pub(super) fn delivery_target(&self, chat: i64) -> Option<DeliveryTarget> {
        self.delivery_policy(chat).flatten()
    }
    /// Contact and static-location are basic-message capabilities, not
    /// attachments or contact-management rights. Reviewed cards exclude
    /// channel, broadcast, forum and paid targets even when advanced text
    /// may be available there.
    pub(super) fn reviewed_basic_target(&self, chat: i64) -> Option<DeliveryTarget> {
        let target = self.delivery_target(chat)?;
        let r = self.chats.get(&chat)?;
        if self.own <= 0 || r.default.text != Some(true) || r.blocked || !r.poll_block_known {
            return None;
        }
        if matches!(target, DeliveryTarget::User(i) if !self.reviewed_basic_regular_users.contains(&i))
        {
            return None;
        }
        (matches!(target, DeliveryTarget::Saved(_)) || self.typing_scope(chat)).then_some(target)
    }
    pub(super) fn reviewed_basic_authority(&self, chat: i64) -> Option<BasicDeliveryAuthority> {
        let target = self.reviewed_basic_target(chat)?;
        let r = self.chats.get(&chat)?;
        Some(BasicDeliveryAuthority {
            target,
            own: self.own,
            rights: r.default.clone(),
            role: self.groups.get(&r.target).map(|g| g.role.clone()),
        })
    }
    pub(super) fn reviewed_basic_readable(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(|r| {
            !r.protected
                && !r.blocked
                && r.poll_block_known
                && match r.target {
                    Target::User(i) => i > 0,
                    Target::Basic(i) => {
                        i > 0 && self.groups.get(&r.target).is_some_and(|g| !g.inactive)
                    }
                    Target::Super(i) => {
                        i > 0
                            && self.groups.get(&r.target).is_some_and(|g| {
                                !g.inactive
                                    && !g.broadcast
                                    && !g.paid
                                    && g.paid_free
                                    && g.forum == Some(false)
                                    && g.channel == Some(false)
                                    && g.direct == Some(false)
                            })
                    }
                    Target::Unsupported => false,
                }
        })
    }
    pub(super) fn delivery_fresh_chat(
        &self,
        chat: i64,
        target: DeliveryTarget,
        raw: &Value,
    ) -> Option<DeliveryChatProof> {
        if typ(raw) != "chat" || id(&raw["id"]) != chat {
            return None;
        }
        let cached = self.chats.get(&chat)?;
        let mut probe = Access::default();
        probe.own(self.own);
        probe.chat(raw);
        if let Some(g) = self.groups.get(&cached.target) {
            probe.groups.insert(cached.target, g.clone());
        }
        if let Target::User(i) = cached.target {
            if let Some(v) = self.delivery_users.get(&i) {
                probe.delivery_users.insert(i, *v);
            }
            if let Some(v) = self.users.get(&i) {
                probe.users.insert(i, *v);
            }
        }
        if probe.delivery_target(chat) != Some(target) {
            return None;
        }
        Some(DeliveryChatProof(probe.chats.remove(&chat)?))
    }
    pub(super) fn delivery_fresh_group(
        &self,
        chat: i64,
        target: DeliveryTarget,
        raw: &Value,
        proof: &DeliveryChatProof,
    ) -> bool {
        let (i, basic, k) = match target {
            DeliveryTarget::Basic(i) => (i, true, "basicGroup"),
            DeliveryTarget::Super(i) => (i, false, "supergroup"),
            _ => return false,
        };
        if typ(raw) != k || id(&raw["id"]) != i {
            return false;
        }
        let mut probe = Access::default();
        probe.chats.insert(chat, proof.0.clone());
        probe.group(raw, basic);
        probe.delivery_target(chat) == Some(target)
    }
    pub(super) fn delivery_fresh_user(&self, user: i64, raw: &Value) -> bool {
        typ(raw) == "user"
            && id(&raw["id"]) == user
            && self.delivery_users.get(&user) == Some(&true)
            && (typ(&raw["type"]) == "userTypeRegular"
                || (typ(&raw["type"]) == "userTypeBot" && raw["type"]["has_topics"] == false))
    }
    /// Verified ordinary, unpaid reviewed media eligibility. Unlike the document
    /// projection, missing paid/forum/direct/channel metadata never opens it.
    fn reviewed_media_policy(
        &self,
        chat: i64,
        media: MediaKind,
    ) -> Option<Option<ReviewedMediaTarget>> {
        if !matches!(
            media,
            MediaKind::Video | MediaKind::VideoNote | MediaKind::Photo | MediaKind::Sticker
        ) {
            return Some(None);
        }
        let r = self.chats.get(&chat)?;
        if self.own <= 0 || !r.poll_block_known {
            return None;
        }
        if r.blocked
            || (matches!(media, MediaKind::Sticker | MediaKind::VideoNote)
                && !r.default.allowed(Some(media))?)
        {
            return Some(None);
        }
        let valid = |i: i64| i > 0 && i.unsigned_abs() <= (1u64 << 53) - 1;
        let media = Some(media);
        let target = match r.target {
            Target::User(i) if valid(i) && i == self.own => {
                return Some(
                    r.default
                        .allowed(media)?
                        .then_some(ReviewedMediaTarget::Saved(i)),
                );
            }
            Target::User(i) if valid(i) => {
                if !*self.delivery_users.get(&i)? {
                    return Some(None);
                }
                return Some(
                    (r.default.allowed(media)? && *self.users.get(&i)?)
                        .then_some(ReviewedMediaTarget::User(i)),
                );
            }
            Target::Basic(i) if valid(i) => {
                if self.groups.get(&r.target)?.inactive {
                    return Some(None);
                }
                ReviewedMediaTarget::Basic(i)
            }
            Target::Super(i) if valid(i) => {
                let g = self.groups.get(&r.target)?;
                let ordinary = g.poll_ordinary?;
                let channel = g.channel?;
                let direct = g.direct?;
                if !ordinary || channel || direct || g.broadcast || g.inactive || g.paid {
                    return Some(None);
                }
                if !g.paid_free || g.forum != Some(false) {
                    return None;
                }
                ReviewedMediaTarget::Super(i)
            }
            _ => return Some(None),
        };
        let g = self.groups.get(&r.target)?;
        let allowed = match &g.role {
            Role::Owner(member) => Some(*member),
            Role::Admin(_) => Some(true),
            Role::Member => r.default.allowed(media),
            Role::Restricted(true, rights) => {
                Some(r.default.allowed(media)? && rights.allowed(media)?)
            }
            _ => Some(false),
        }?;
        Some(allowed.then_some(target))
    }
    pub(super) fn can_send_sticker(&self, chat: i64) -> Option<bool> {
        self.reviewed_media_policy(chat, MediaKind::Sticker)
            .map(|v| v.is_some())
    }
    pub(super) fn sticker_catalog_allowed(&self, chat: i64) -> bool {
        let Some(r) = self.chats.get(&chat) else {
            return false;
        };
        if self.own <= 0 || r.blocked || !r.poll_block_known {
            return false;
        }
        match r.target {
            Target::User(id) => id > 0,
            Target::Basic(id) => id > 0 && self.groups.get(&r.target).is_some_and(|g| !g.inactive),
            Target::Super(id) => {
                id > 0
                    && self.groups.get(&r.target).is_some_and(|g| {
                        r.channel_type == Some(false)
                            && g.poll_ordinary == Some(true)
                            && g.channel == Some(false)
                            && g.direct == Some(false)
                            && !g.broadcast
                            && !g.inactive
                            && g.paid_free
                            && !g.paid
                            && g.forum == Some(false)
                    })
            }
            _ => false,
        }
    }
    pub(super) fn can_send_video_note(&self, chat: i64) -> Option<bool> {
        self.reviewed_media_policy(chat, MediaKind::VideoNote)
            .map(|v| v.is_some())
    }
    pub(super) fn can_send_video(&self, chat: i64) -> Option<bool> {
        self.reviewed_media_policy(chat, MediaKind::Video)
            .map(|v| v.is_some())
    }
    pub(super) fn can_send_photo_album(&self, chat: i64) -> Option<bool> {
        self.reviewed_media_policy(chat, MediaKind::Photo)
            .map(|v| v.is_some())
    }
    pub(super) fn reviewed_media_target(
        &self,
        chat: i64,
        media: MediaKind,
    ) -> Option<ReviewedMediaTarget> {
        self.reviewed_media_policy(chat, media).flatten()
    }
    pub(super) fn reviewed_media_authority(
        &self,
        chat: i64,
        media: MediaKind,
    ) -> Option<ReviewedMediaAuthority> {
        let target = self.reviewed_media_target(chat, media)?;
        let r = self.chats.get(&chat)?;
        Some(ReviewedMediaAuthority {
            target,
            media,
            rights: r.default.clone(),
            role: self.groups.get(&r.target).map(|g| g.role.clone()),
            own: self.own,
        })
    }
    pub(super) fn reviewed_media_fresh_chat(
        &self,
        chat: i64,
        target: ReviewedMediaTarget,
        media: MediaKind,
        raw: &Value,
    ) -> Option<ReviewedMediaChatProof> {
        if typ(raw) != "chat" || id(&raw["id"]) != chat {
            return None;
        }
        let cached = self.chats.get(&chat)?;
        let mut probe = Access::default();
        probe.own(self.own);
        probe.chat(raw);
        if let Some(g) = self.groups.get(&cached.target) {
            probe.groups.insert(cached.target, g.clone());
        }
        if let Target::User(i) = cached.target {
            if let Some(v) = self.delivery_users.get(&i) {
                probe.delivery_users.insert(i, *v);
            }
            if let Some(v) = self.users.get(&i) {
                probe.users.insert(i, *v);
            }
        }
        if probe.reviewed_media_target(chat, media) != Some(target) {
            return None;
        }
        Some(ReviewedMediaChatProof(probe.chats.remove(&chat)?))
    }
    pub(super) fn reviewed_media_fresh_group(
        &self,
        chat: i64,
        target: ReviewedMediaTarget,
        media: MediaKind,
        raw: &Value,
        proof: &ReviewedMediaChatProof,
    ) -> bool {
        let (i, basic, kind) = match target {
            ReviewedMediaTarget::Basic(i) => (i, true, "basicGroup"),
            ReviewedMediaTarget::Super(i) => (i, false, "supergroup"),
            _ => return false,
        };
        if typ(raw) != kind || id(&raw["id"]) != i {
            return false;
        }
        let mut probe = Access::default();
        probe.own(self.own);
        probe.chats.insert(chat, proof.0.clone());
        probe.group(raw, basic);
        probe.reviewed_media_target(chat, media) == Some(target)
    }
    pub(super) fn video_fresh_user(&self, user: i64, raw: &Value) -> bool {
        self.delivery_fresh_user(user, raw)
    }
    pub(super) fn can_send(&self, chat: i64) -> Option<bool> {
        self.can_send_kind(chat, None)
    }
    pub(super) fn can_send_media(&self, chat: i64, kind: MediaKind) -> Option<bool> {
        self.can_send_kind(chat, Some(kind))
    }
    fn can_send_kind(&self, chat: i64, media: Option<MediaKind>) -> Option<bool> {
        let r = self.chats.get(&chat)?;
        if r.blocked {
            return Some(false);
        }
        match r.target {
            Target::Unsupported => Some(false),
            Target::User(i) if i > 0 && i == self.own => Some(true),
            Target::User(i) => self.users.get(&i).copied(),
            t => {
                let g = self.groups.get(&t)?;
                if g.inactive || (media.is_some() && g.paid) {
                    return Some(false);
                }
                // Photo upload never infers a free supergroup from missing policy data.
                if media == Some(MediaKind::Photo) && matches!(t, Target::Super(_)) && !g.paid_free
                {
                    return None;
                }
                match &g.role {
                    Role::Owner(member) => Some(*member),
                    Role::Admin(post) if g.broadcast => *post,
                    Role::Admin(_) => Some(true),
                    Role::Banned => Some(false),
                    _ if g.broadcast || g.paid => Some(false),
                    Role::Member => r.default.allowed(media),
                    Role::Restricted(false, _) => Some(false),
                    Role::Restricted(true, restricted) => {
                        Some(restricted.allowed(media)? && r.default.allowed(media)?)
                    }
                    Role::Left if g.join_to_send => Some(false),
                    Role::Left | Role::Unknown => None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn broadcast_requires_posting_right() {
        let mut a = Access::default();
        a.chat(&json!({"id":10,"type":{"@type":"chatTypeSupergroup","supergroup_id":5},"permissions":{"can_send_basic_messages":true}}));
        assert_eq!(a.can_send(10), None);
        for (status, expected) in [
            (json!({"@type":"chatMemberStatusMember"}), false),
            (
                json!({"@type":"chatMemberStatusAdministrator","rights":{"can_post_messages":false}}),
                false,
            ),
            (
                json!({"@type":"chatMemberStatusAdministrator","rights":{"can_post_messages":true}}),
                true,
            ),
        ] {
            a.group(&json!({"id":5,"is_channel":true,"status":status}), false);
            assert_eq!(a.can_send(10), Some(expected));
        }
    }
    #[test]
    fn restricted_and_default_rights_both_apply() {
        let mut a = Access::default();
        a.chat(&json!({"id":10,"type":{"@type":"chatTypeBasicGroup","basic_group_id":3},"permissions":{"can_send_basic_messages":true}}));
        for (restricted, expected) in [(false, false), (true, true)] {
            a.group(&json!({"id":3,"is_active":true,"status":{"@type":"chatMemberStatusRestricted","is_member":true,"permissions":{"can_send_basic_messages":restricted}}}),true);
            assert_eq!(a.can_send(10), Some(expected));
        }
        a.permissions(10, &json!({"can_send_basic_messages":false}));
        assert_eq!(a.can_send(10), Some(false));
    }
    #[test]
    fn private_or_paid_recipient_never_inferred_writable() {
        let mut a = Access::default();
        a.chat(&json!({"id":10,"type":{"@type":"chatTypePrivate","user_id":123}}));
        assert_eq!(a.can_send(10), None);
        a.private_verdict(
            123,
            &json!({"@type":"canSendMessageToUserResultUserHasPaidMessages"}),
        );
        assert_eq!(a.can_send(10), Some(false));
        a.private_verdict(123, &json!({"@type":"canSendMessageToUserResultOk"}));
        assert_eq!(a.can_send(10), Some(true));
        a.blocked(10, true);
        assert_eq!(a.can_send(10), Some(false));
        a.reset_private(123);
        a.blocked(10, false);
        assert_eq!(a.can_send(10), None);
    }
}
