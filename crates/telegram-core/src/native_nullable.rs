//! The signed TDLib 1.8.66 JSON converter (td/generate/tl_json_converter.cpp,
//! to_json) emits custom object pointers only when non-null. Required scalars
//! and vectors are emitted even at their default value. The TL schema
//! documents which custom fields can actually be null.
//!
//! Canonicalize only the documented nullable fields consumed by Sedge, on
//! exact known inbound schema objects. Do not default required data or visit
//! arbitrary/unknown objects, and never apply this adapter to requests.
use serde_json::Value;

const MESSAGE_NULLABLE: &[&str] = &[
    // td_api.tl: message. These exact custom pointers are documented nullable.
    "sending_state",
    "scheduling_state",
    "topic_id",
    "self_destruct_type",
    "forward_info",
    "interaction_info",
    "suggested_post_info",
    "reply_to",
    "restriction_info",
    "reply_markup",
    "receiver_id",
];

fn typed(v: &Value, expected: &str) -> bool {
    v.get("@type").and_then(Value::as_str) == Some(expected)
}
fn nulls(v: &mut Value, schema: &str, fields: &[&str]) {
    if !typed(v, schema) {
        return;
    }
    let Some(object) = v.as_object_mut() else {
        return;
    };
    for &field in fields {
        // Preserve real null, non-null, and malformed values. Only a missing
        // documented nullable pointer acquires its native semantic null.
        if !object.contains_key(field) {
            object.insert(field.to_owned(), Value::Null);
        }
    }
}
fn child(v: &mut Value, field: &str, visit: fn(&mut Value)) {
    if let Some(value) = v.get_mut(field) {
        visit(value);
    }
}
fn items(v: &mut Value, field: &str, visit: fn(&mut Value)) {
    if let Some(rows) = v.get_mut(field).and_then(Value::as_array_mut) {
        for row in rows {
            visit(row);
        }
    }
}
fn interaction(v: &mut Value) {
    nulls(v, "messageInteractionInfo", &["reactions", "reply_info"]);
}
fn message(v: &mut Value) {
    if !typed(v, "message") {
        return;
    }
    nulls(v, "message", MESSAGE_NULLABLE);
    child(v, "interaction_info", interaction);
}
fn draft(v: &mut Value) {
    if !typed(v, "draftMessage") {
        return;
    }
    nulls(v, "draftMessage", &["reply_to", "suggested_post_info"]);
    child(v, "content", |c| {
        nulls(c, "draftMessageContentText", &["link_preview_options"])
    });
}
fn chat(v: &mut Value) {
    if !typed(v, "chat") {
        return;
    }
    nulls(v, "chat", &["block_list", "last_message", "draft_message"]);
    child(v, "draft_message", draft);
    child(v, "last_message", message);
}
fn user(v: &mut Value) {
    nulls(v, "user", &["usernames", "profile_photo"]);
}
fn full_user(v: &mut Value) {
    nulls(
        v,
        "userFullInfo",
        &[
            "block_list",
            "photo",
            "personal_photo",
            "public_photo",
            "birthdate",
        ],
    );
}
fn forum_topic(v: &mut Value) {
    if !typed(v, "forumTopic") {
        return;
    }
    nulls(v, "forumTopic", &["last_message"]);
    child(v, "last_message", message);
}
fn notification_type(v: &mut Value) {
    if typed(v, "notificationTypeNewMessage") {
        child(v, "message", message);
    }
}
fn notification(v: &mut Value) {
    if typed(v, "notification") {
        child(v, "type", notification_type);
    }
}
fn notification_group(v: &mut Value) {
    if typed(v, "notificationGroup") {
        items(v, "notifications", notification);
    }
}

/// Only native envelopes whose TL field actually contains one of the typed
/// children handled above. An arbitrary nested object named "message" or
/// "chat" is never traversed.
fn update(v: &mut Value) {
    match v.get("@type").and_then(Value::as_str) {
        Some("updateNewMessage" | "updateMessageSendSucceeded" | "updateMessageSendFailed") => {
            child(v, "message", message)
        }
        Some("updateNewChat") => child(v, "chat", chat),
        Some("updateChatDraftMessage") => {
            nulls(v, "updateChatDraftMessage", &["draft_message"]);
            child(v, "draft_message", draft);
        }
        Some("updateChatLastMessage") => {
            nulls(v, "updateChatLastMessage", &["last_message"]);
            child(v, "last_message", message);
        }
        Some("updateUser") => child(v, "user", user),
        Some("updateUserFullInfo") => child(v, "user_full_info", full_user),
        Some("updateChatBlockList") => nulls(v, "updateChatBlockList", &["block_list"]),
        Some("updateChatAction") => {
            // Only topic_id may be null. Sender and action are required
            // custom fields; an omitted action is NOT chatActionCancel.
            nulls(v, "updateChatAction", &["topic_id"]);
        }
        Some("updateMessageInteractionInfo") => {
            nulls(v, "updateMessageInteractionInfo", &["interaction_info"]);
            child(v, "interaction_info", interaction);
        }
        Some("updateMessageEdited") => nulls(v, "updateMessageEdited", &["reply_markup"]),
        Some("updateNotification") => child(v, "notification", notification),
        Some("updateNotificationGroup") => items(v, "added_notifications", notification),
        Some("updateActiveNotifications") => items(v, "groups", notification_group),
        _ => {}
    }
}
/// Called on an actual transport object after client validation and (for
/// replies) exact @extra ownership correlation. No kind, client identifier,
/// request correlation, boolean, number, string, vector or required object
/// is synthesized or modified.
pub(super) fn canonicalize(v: &mut Value) {
    match v.get("@type").and_then(Value::as_str) {
        Some("message") => message(v),
        Some("chat") => chat(v),
        Some("user") => user(v),
        Some("userFullInfo") => full_user(v),
        Some("availableReactions") => {
            nulls(v, "availableReactions", &["unavailability_reason"]);
        }
        Some("messages" | "foundChatMessages" | "foundMessages" | "messageThreadInfo") => {
            items(v, "messages", message);
        }
        Some("forumTopic") => forum_topic(v),
        Some("forumTopics") => items(v, "topics", forum_topic),
        Some("messageLinkInfo") => child(v, "message", message),
        Some("updates") => {
            // The TL array contains Update, not arbitrary objects or another
            // Updates envelope. Do not recursively process roots here.
            items(v, "updates", update);
        }
        _ => update(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_nullable_exact_message_omission_matches_explicit_null() {
        let source = json!({
            "@type":"message","id":1048576,"chat_id":11,"sender_id":{"@type":"messageSenderUser","user_id":8},
            "is_outgoing":false,"can_be_saved":true,"date":123,"edit_date":0,
            "self_destruct_in":0.0,"ephemeral_message_id":0,
            "content":{"@type":"messageText","text":{"@type":"formattedText","text":"fixture","entities":[]}},
            "@extra":"exact","@client_id":5,
        });
        let mut omitted = source.clone();
        let mut explicit = source;
        for field in MESSAGE_NULLABLE {
            explicit[*field] = Value::Null;
        }
        canonicalize(&mut omitted);
        canonicalize(&mut explicit);
        assert_eq!(omitted, explicit);
        assert_eq!(omitted["@extra"], "exact");
        assert_eq!(omitted["@client_id"], 5);
        assert_eq!(omitted["ephemeral_message_id"], 0);
        assert_eq!(omitted["self_destruct_in"], 0.);
    }

    #[test]
    fn native_nullable_never_defaults_required_fields_or_unknown_nested_objects() {
        let mut v = json!({
            "@type":"message","topic_id":{"@type":"messageTopicForum","forum_topic_id":4},
            "sending_state":false,"scheduling_state":{"@type":"messageSchedulingStateSendAtDate","send_date":1800000000},
            "self_destruct_type":"malformed","interaction_info":{"@type":"messageInteractionInfo","reactions":false},
            "untrusted":{"@type":"message","id":1},"@extra":{"@type":"message"}
        });
        let original = v.clone();
        canonicalize(&mut v);
        for field in [
            "id",
            "chat_id",
            "sender_id",
            "content",
            "is_outgoing",
            "can_be_saved",
            "ephemeral_message_id",
            "self_destruct_in",
            "date",
            "paid_message_star_count",
            "unread_reactions",
        ] {
            assert!(
                v.get(field).is_none(),
                "required field {field} was synthesized"
            );
        }
        for field in [
            "topic_id",
            "sending_state",
            "scheduling_state",
            "self_destruct_type",
            "untrusted",
            "@extra",
        ] {
            assert_eq!(v[field], original[field]);
        }
        assert_eq!(v["interaction_info"]["reactions"], false);
        assert_eq!(v["interaction_info"]["reply_info"], Value::Null);
        assert!(v["interaction_info"].get("view_count").is_none());
        let mut data = json!({"@type":"unknown","message":{"@type":"message"},"messages":[{"@type":"message"}]});
        let before = data.clone();
        canonicalize(&mut data);
        assert_eq!(data, before);
        let mut malformed =
            json!({"@type":"messages","messages":[false,{"@type":"unknown"}, {"id":1}]});
        let before = malformed.clone();
        canonicalize(&mut malformed);
        assert_eq!(malformed, before);
        let mut outgoing = json!({"@type":"sendChatAction","chat_id":11});
        let before = outgoing.clone();
        canonicalize(&mut outgoing);
        assert_eq!(outgoing, before);
    }

    #[test]
    fn native_nullable_exact_nested_envelopes_arrays_and_required_chat_action() {
        let mut v = json!({"@type":"updates","updates":[
            {"@type":"updateNewChat","chat":{"@type":"chat","id":11,"last_message":{"@type":"message","interaction_info":{"@type":"messageInteractionInfo","view_count":0,"forward_count":0}}}},
            {"@type":"updateUserFullInfo","user_id":8,"user_full_info":{"@type":"userFullInfo","can_be_called":false}},
            {"@type":"updateChatBlockList","chat_id":11},
            {"@type":"updateChatAction","chat_id":11,"sender_id":{"@type":"messageSenderUser","user_id":8}},
            {"@type":"updateMessageInteractionInfo","chat_id":11,"message_id":1048576},
            {"@type":"updateMessageSendSucceeded","old_message_id":91,"message":{"@type":"message"}},
            {"@type":"updateNotificationGroup","added_notifications":[{"@type":"notification","type":{"@type":"notificationTypeNewMessage","message":{"@type":"message"}}}]},
            {"@type":"unknownUpdate","message":{"@type":"message"}}
        ]});
        canonicalize(&mut v);
        let u = &v["updates"];
        assert!(u[0]["chat"].get("block_list").is_some_and(Value::is_null));
        assert!(
            u[0]["chat"]["last_message"]
                .get("topic_id")
                .is_some_and(Value::is_null)
        );
        assert!(
            u[0]["chat"]["last_message"]["interaction_info"]
                .get("reactions")
                .is_some_and(Value::is_null)
        );
        assert!(
            u[1]["user_full_info"]
                .get("block_list")
                .is_some_and(Value::is_null)
        );
        assert!(u[1]["user_full_info"].get("has_private_calls").is_none());
        assert!(
            u[1]["user_full_info"]
                .get("outgoing_paid_message_star_count")
                .is_none()
        );
        assert!(u[2].get("block_list").is_some_and(Value::is_null));
        assert!(u[3].get("topic_id").is_some_and(Value::is_null));
        assert!(
            u[3].get("action").is_none(),
            "required action must remain absent"
        );
        assert!(u[4].get("interaction_info").is_some_and(Value::is_null));
        assert!(
            u[5]["message"]
                .get("sending_state")
                .is_some_and(Value::is_null)
        );
        assert!(u[5]["message"].get("id").is_none());
        assert!(
            u[6]["added_notifications"][0]["type"]["message"]
                .get("topic_id")
                .is_some_and(Value::is_null)
        );
        assert!(u[7]["message"].get("topic_id").is_none());
        for typ in [
            "messages",
            "foundChatMessages",
            "foundMessages",
            "messageThreadInfo",
        ] {
            let mut page = json!({"@type":typ,"messages":[{"@type":"message"},{"@type":"chat"}]});
            canonicalize(&mut page);
            assert!(
                page["messages"][0]
                    .get("sending_state")
                    .is_some_and(Value::is_null)
            );
            assert!(page["messages"][1].get("block_list").is_none());
            assert!(page.get("total_count").is_none());
        }
        let mut catalog = json!({"@type":"availableReactions","top_reactions":[],"are_tags":false});
        canonicalize(&mut catalog);
        assert!(
            catalog
                .get("unavailability_reason")
                .is_some_and(Value::is_null)
        );
        assert!(catalog.get("recent_reactions").is_none());
    }
}
