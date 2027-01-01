//! Minimal, metadata-only projection of TDLib notification updates.
//! The desktop never receives notification text, sender names or hidden previews.
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: i32,
    pub date: i32,
    pub message_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// Startup state: inventory only, never a reason to display a notification.
    Baseline {
        max_id: i32,
    },
    Group {
        group_id: i32,
        chat_id: i64,
        /// Native settings owner for this batch of added notifications.
        /// It can differ from the conversation that contains each message.
        settings_chat_id: i64,
        total_count: u32,
        /// TDLib sends zero sound/settings IDs for inventory backfill, muted
        /// and silent notifications. We deliberately don't alert in those cases.
        alert: bool,
        added: Vec<Entry>,
        removed: Vec<i32>,
    },
    Changed {
        group_id: i32,
        entry: Entry,
    },
    Mute {
        /// Some refers to the native settings owner; None is a scope-wide update.
        chat_id: Option<i64>,
    },
}

fn number(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}
fn positive(v: &Value) -> Option<i64> {
    number(v).filter(|n| *n > 0)
}
fn id(v: &Value) -> Option<i32> {
    i32::try_from(positive(v)?).ok()
}
fn chat(v: &Value) -> Option<i64> {
    number(v).filter(|n| *n != 0)
}
fn entry(v: &Value, chat_id: Option<i64>) -> Option<Entry> {
    if v["@type"] != "notification" {
        return None;
    }
    let date = id(&v["date"]).unwrap_or(0);
    let id = id(&v["id"])?;
    let t = &v["type"];
    let message_id = if v["is_silent"] == false {
        match t["@type"].as_str() {
            Some("notificationTypeNewMessage") => {
                let m = &t["message"];
                (m["@type"] == "message"
                    && m["is_outgoing"] == false
                    && chat(&m["chat_id"]).is_some()
                    && chat_id.is_none_or(|i| chat(&m["chat_id"]) == Some(i)))
                .then(|| positive(&m["id"]))
                .flatten()
            }
            Some("notificationTypeNewPushMessage") if t["is_outgoing"] == false => {
                positive(&t["message_id"])
            }
            _ => None,
        }
    } else {
        None
    };
    Some(Entry {
        id,
        date,
        message_id,
    })
}

pub(super) fn project(v: &Value) -> Option<Update> {
    match v["@type"].as_str()? {
        "updateActiveNotifications" => {
            let groups = v["groups"].as_array()?;
            let max_id = groups
                .iter()
                .filter_map(|g| g["notifications"].as_array())
                .flatten()
                .filter_map(|n| id(&n["id"]))
                .max()
                .unwrap_or(0);
            Some(Update::Baseline { max_id })
        }
        "updateNotificationGroup" => {
            let group_id = id(&v["notification_group_id"])?;
            let chat_id = chat(&v["chat_id"])?;
            let settings_chat_id = number(&v["notification_settings_chat_id"]).unwrap_or(0);
            let total_count = u32::try_from(number(&v["total_count"])?).ok()?;
            let alert = matches!(
                v["type"]["@type"].as_str(),
                Some("notificationGroupTypeMessages" | "notificationGroupTypeMentions")
            ) && settings_chat_id != 0
                && number(&v["notification_sound_id"]).is_some_and(|s| s != 0)
                && total_count > 0;
            let mut added: Vec<_> = v["added_notifications"]
                .as_array()?
                .iter()
                .filter_map(|n| entry(n, Some(chat_id)))
                .collect();
            // Never treat a malformed or duplicated native entry as a candidate.
            added.sort_unstable_by_key(|n| n.id);
            if added.windows(2).any(|pair| pair[0].id == pair[1].id) {
                added.iter_mut().for_each(|n| n.message_id = None);
            }
            let removed = v["removed_notification_ids"]
                .as_array()?
                .iter()
                .filter_map(id)
                .collect();
            Some(Update::Group {
                group_id,
                chat_id,
                settings_chat_id,
                total_count,
                alert,
                added,
                removed,
            })
        }
        "updateNotification" => Some(Update::Changed {
            group_id: id(&v["notification_group_id"])?,
            entry: entry(&v["notification"], None)?,
        }),
        "updateChatNotificationSettings"
            if v["notification_settings"]["use_default_mute_for"] == false
                && positive(&v["notification_settings"]["mute_for"]).is_some() =>
        {
            Some(Update::Mute {
                chat_id: Some(chat(&v["chat_id"])?),
            })
        }
        // No personal notification text is displayed even before a settings
        // update arrives. Clear any banner conservatively when a scope is muted.
        "updateScopeNotificationSettings"
            if positive(&v["notification_settings"]["mute_for"]).is_some() =>
        {
            Some(Update::Mute { chat_id: None })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn group(sound: &str, outgoing: bool, silent: bool, message_chat: i64) -> Value {
        json!({
            "@type":"updateNotificationGroup", "notification_group_id":1,
            "chat_id":-7,"notification_settings_chat_id":-7,
            "notification_sound_id":sound,"type":{"@type":"notificationGroupTypeMessages"},
            "total_count":1,
            "added_notifications":[{"@type":"notification","id":8,"date":100,"is_silent":silent,"type":{
                "@type":"notificationTypeNewMessage","show_preview":true,"message":{
                    "@type":"message","id":12,"chat_id":message_chat,"is_outgoing":outgoing,
                    "content":{"@type":"messageText","text":{"@type":"formattedText","text":"private hidden spoiler"}}
                }
            }}],
            "removed_notification_ids":[2]
        })
    }

    #[test]
    fn native_message_projection_excludes_content_and_requires_exact_chat() {
        let event = project(&group("-1", false, false, -7)).unwrap();
        assert!(!format!("{event:?}").contains("private"));
        assert!(
            matches!(event, Update::Group {alert:true, added, removed, ..}
            if added == [Entry{id:8,date:100,message_id:Some(12)}] && removed == [2])
        );
        for (outgoing, silent, chat) in [(true, false, -7), (false, true, -7), (false, false, 77)] {
            assert!(matches!(project(&group("-1",outgoing,silent,chat)),
                Some(Update::Group{added,..}) if added[0].message_id.is_none()));
        }
    }

    #[test]
    fn native_mention_batch_keeps_conversation_and_settings_chat_independent() {
        // Signed TDLib applies settings_chat_id to added notifications, not
        // to the message's location. A sender/peer's chat can't become the
        // notification's conversation, even when it governs its settings.
        for group_type in [
            "notificationGroupTypeMessages",
            "notificationGroupTypeMentions",
        ] {
            let mut delta = group("-1", false, false, -7);
            delta["type"]["@type"] = json!(group_type);
            delta["notification_settings_chat_id"] = json!(87);
            assert!(
                matches!(project(&delta), Some(Update::Group{chat_id:-7,settings_chat_id:87,alert:true,added,..}) if added==[Entry{id:8,date:100,message_id:Some(12)}])
            );
            delta["added_notifications"][0]["type"]["message"]["chat_id"] = json!(87);
            assert!(
                matches!(project(&delta),Some(Update::Group{chat_id:-7,settings_chat_id:87,added,..}) if added[0].message_id.is_none())
            );
        }
        assert_eq!(
            project(
                &json!({"@type":"updateChatNotificationSettings","chat_id":87,"notification_settings":{"use_default_mute_for":false,"mute_for":3600}})
            ),
            Some(Update::Mute { chat_id: Some(87) })
        );
        assert!(project(&json!({"@type":"updateChatNotificationSettings","chat_id":87,"notification_settings":{"use_default_mute_for":true,"mute_for":3600}})).is_none());
    }

    #[test]
    fn silent_backfill_calls_and_invalid_scope_never_alert() {
        let mut delta = group("0", false, false, -7);
        assert!(matches!(
            project(&delta),
            Some(Update::Group { alert: false, .. })
        ));
        delta["notification_sound_id"] = json!("-1");
        delta["notification_settings_chat_id"] = json!(0);
        assert!(matches!(
            project(&delta),
            Some(Update::Group { alert: false, .. })
        ));
        delta["notification_settings_chat_id"] = json!(-7);
        delta["type"]["@type"] = json!("notificationGroupTypeCalls");
        assert!(matches!(
            project(&delta),
            Some(Update::Group { alert: false, .. })
        ));
    }

    #[test]
    fn native_push_is_metadata_only_and_history_never_projects() {
        let mut delta = group("-1", false, false, -7);
        delta["added_notifications"][0]["type"] = json!({
            "@type":"notificationTypeNewPushMessage","message_id":44,"is_outgoing":false,
            "sender_name":"Private name","content":{"@type":"pushMessageContentText","text":"Private"}
        });
        assert!(
            matches!(project(&delta),Some(Update::Group{added,..}) if added[0].message_id==Some(44))
        );
        assert!(project(&json!({"@type":"updateNewMessage","message":{"id":44}})).is_none());
    }

    #[test]
    fn baseline_and_edit_and_mute_are_not_candidates() {
        assert_eq!(
            project(
                &json!({"@type":"updateActiveNotifications","groups":[{"notifications":[{"id":8},{"id":1}]}]})
            ),
            Some(Update::Baseline { max_id: 8 })
        );
        assert!(matches!(
            project(
                &json!({"@type":"updateNotification","notification_group_id":3,
            "notification": group("-1",false,false,-7)["added_notifications"][0]})
            ),
            Some(Update::Changed { group_id: 3, .. })
        ));
        assert_eq!(
            project(
                &json!({"@type":"updateChatNotificationSettings","chat_id":-7,
            "notification_settings":{"use_default_mute_for":false,"mute_for":100}})
            ),
            Some(Update::Mute { chat_id: Some(-7) })
        );
    }
}
