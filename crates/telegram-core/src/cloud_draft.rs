//! Explicit copying of one ordinary native text draft to local input.
//! No remote draft setter or send/open/read operation belongs to this feature.
pub use crate::group_creation::Permit;
use serde_json::{Value, json};
#[derive(Clone, PartialEq, Eq)]
pub struct TextDraft {
    pub text: String,
    pub date: i32,
    /// Distinguishes the exact native default and explicitly disabled preview.
    pub previews_disabled: bool,
}
impl std::fmt::Debug for TextDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextDraft")
            .field("date", &self.date)
            .field("previews_disabled", &self.previews_disabled)
            .finish_non_exhaustive()
    }
}
impl TextDraft {
    pub fn valid(&self) -> bool {
        self.date > 0
            && !self.text.trim().is_empty()
            && self.text.len() <= 16384
            && self.text.chars().count() <= 4096
            && !self.text.chars().any(|c| {
                (c.is_control() && !matches!(c, '\n' | '\t'))
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            && crate::validate_draft(&self.text, &[]).is_ok()
    }
}
fn exact(v: &Value, t: &str, fields: &[&str]) -> bool {
    v["@type"].as_str() == Some(t)
        && v.as_object().is_some_and(|o| {
            o.len() == fields.len() + 1 && fields.iter().all(|k| o.contains_key(*k))
        })
}
pub(crate) fn parse(v: &Value) -> Result<Option<TextDraft>, &'static str> {
    if v.is_null() {
        return Ok(None);
    }
    const UNSUPPORTED: &str = "Only plain text drafts without replies, formatting, message effects, suggested posts or customized link previews can be copied.";
    if !exact(
        v,
        "draftMessage",
        &[
            "reply_to",
            "date",
            "content",
            "effect_id",
            "suggested_post_info",
        ],
    ) || !v["reply_to"].is_null()
        || !v["suggested_post_info"].is_null()
        || !(v["effect_id"].as_i64() == Some(0) || v["effect_id"].as_str() == Some("0"))
    {
        return Err(UNSUPPORTED);
    }
    let content = &v["content"];
    let formatted = &content["text"];
    if !exact(
        content,
        "draftMessageContentText",
        &["text", "link_preview_options"],
    ) || !exact(formatted, "formattedText", &["text", "entities"])
        || !formatted["entities"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(UNSUPPORTED);
    }
    let preview = &content["link_preview_options"];
    // Signed InputMessageText uses null for default options. A precisely
    // disabled preview is also compatible with Sedge's normal text send.
    let disabled = if preview.is_null() {
        false
    } else if *preview
        == json!({"@type":"linkPreviewOptions","is_disabled":true,"url":"","force_small_media":false,"force_large_media":false,"show_above_text":false})
    {
        true
    } else {
        return Err(UNSUPPORTED);
    };
    let draft = TextDraft {
        text: formatted["text"].as_str().ok_or(UNSUPPORTED)?.to_owned(),
        date: v["date"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or(UNSUPPORTED)?,
        previews_disabled: disabled,
    };
    if !draft.valid() {
        return Err("This native draft is empty or outside Sedge's supported text bounds.");
    }
    Ok(Some(draft))
}
pub enum Command {
    Review {
        chat: i64,
        generation: u64,
        permit: Permit,
    },
    Copy {
        chat: i64,
        generation: u64,
        permit: Permit,
    },
    Dismiss {
        generation: u64,
    },
}
#[derive(Clone)]
pub enum Event {
    Ready {
        chat: i64,
        generation: u64,
        draft: Option<TextDraft>,
    },
    Copy {
        chat: i64,
        generation: u64,
        draft: TextDraft,
    },
    Failed {
        chat: i64,
        generation: u64,
        reason: String,
    },
}
impl Event {
    pub fn scope(&self) -> (i64, u64) {
        match self {
            Self::Ready {
                chat, generation, ..
            }
            | Self::Copy {
                chat, generation, ..
            }
            | Self::Failed {
                chat, generation, ..
            } => (*chat, *generation),
        }
    }
}
