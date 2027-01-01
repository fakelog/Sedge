//! Signed TDLib 1.8.66 own birthday and read-only simple visibility contract.
//! getUserPrivacySettingRules may return TDLib's synchronized cached rules;
//! neither that nor getUserFullInfo is a forced independent server refresh.
use super::super::privacy_settings::{rules, simple};
use crate::{privacy::Policy, self_profile::Birthdate};
use serde_json::{Value, json};
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Visibility {
    pub policy: Policy,
    raw: Vec<Value>,
}
fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or_default()
}
pub(super) fn user(v: &Value, owner: i64) -> bool {
    kind(v) == "user" && v["id"].as_i64() == Some(owner) && kind(&v["type"]) == "userTypeRegular"
}
pub(super) fn date(v: &Value) -> Option<Option<Birthdate>> {
    if kind(v) != "userFullInfo" {
        return None;
    }
    let x = v.get("birthdate")?;
    if x.is_null() {
        return Some(None);
    }
    if kind(x) != "birthdate"
        || !x
            .as_object()?
            .keys()
            .all(|k| matches!(k.as_str(), "@type" | "day" | "month" | "year"))
    {
        return None;
    }
    let day = u8::try_from(x["day"].as_i64()?).ok()?;
    let month = u8::try_from(x["month"].as_i64()?).ok()?;
    let raw_year = u16::try_from(x["year"].as_i64()?).ok()?;
    Birthdate::new(day, month, (raw_year != 0).then_some(raw_year)).map(Some)
}
pub(super) fn visibility(v: &Value) -> Option<Visibility> {
    // The simple parser is the same exact ordered policy parser used by the
    // existing privacy editor. Do not reduce a custom/exception list to a
    // guessed audience; never retain those identities in a birthday review.
    if kind(v) != "userPrivacySettingRules"
        || !v
            .as_object()?
            .keys()
            .all(|k| matches!(k.as_str(), "@type" | "rules" | "@extra" | "@client_id"))
    {
        return None;
    }
    let raw = rules(v)?;
    let policy = simple(&raw)?;
    Some(Visibility { policy, raw })
}
pub(super) fn visibility_get() -> Value {
    json!({"@type":"getUserPrivacySettingRules","setting":{"@type":"userPrivacySettingShowBirthdate"}})
}
pub(super) fn visibility_update(v: &Value) -> bool {
    kind(v) == "updateUserPrivacySettingRules"
        && kind(&v["setting"]) == "userPrivacySettingShowBirthdate"
}
pub(super) fn write(date: Birthdate) -> Option<Value> {
    date.valid_candidate().then(||json!({"@type":"setBirthdate","birthdate":{"@type":"birthdate","day":date.day,"month":date.month,"year":date.year.unwrap_or(0)}}))
}

/// Signed TDLib maps a null birthdate to an empty Birthdate and omits the
/// account.updateBirthday BIRTHDAY_MASK. Do not use zeroed calendar fields.
pub(super) fn remove() -> Value {
    json!({"@type":"setBirthdate","birthdate":null})
}
