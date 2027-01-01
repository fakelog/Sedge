//! TDLib formattedText uses UTF-16 code units, unlike native GPUI text ranges.
//! Validate every entity before exposing styling or sending a formatted draft.
use serde_json::{Value, json};
use std::ops::Range;

const MAX_ENTITIES: usize = 512;
const MAX_INCOMING_BYTES: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextKind {
    Bold,
    Italic,
    Underline,
    Strike,
    Spoiler,
    Code,
    Pre,
    Link,
    Block,
    DateTime,
    Other,
}
impl TextKind {
    pub const COMPOSABLE: [Self; 6] = [
        Self::Bold,
        Self::Italic,
        Self::Underline,
        Self::Strike,
        Self::Code,
        Self::Spoiler,
    ];
    fn flexible(self) -> bool {
        matches!(
            self,
            Self::Bold | Self::Italic | Self::Underline | Self::Strike | Self::Spoiler
        )
    }
    fn exclusive(self) -> bool {
        matches!(self, Self::Code | Self::Pre | Self::DateTime)
    }
    fn td_type(self) -> Option<&'static str> {
        Some(match self {
            Self::Bold => "textEntityTypeBold",
            Self::Italic => "textEntityTypeItalic",
            Self::Underline => "textEntityTypeUnderline",
            Self::Strike => "textEntityTypeStrikethrough",
            Self::Spoiler => "textEntityTypeSpoiler",
            Self::Code => "textEntityTypeCode",
            _ => return None,
        })
    }
    fn read(v: &Value) -> Self {
        match v["@type"].as_str().unwrap_or_default() {
            "textEntityTypeBold" => Self::Bold,
            "textEntityTypeItalic" => Self::Italic,
            "textEntityTypeUnderline" => Self::Underline,
            "textEntityTypeStrikethrough" => Self::Strike,
            "textEntityTypeSpoiler" => Self::Spoiler,
            "textEntityTypeCode" => Self::Code,
            "textEntityTypePre" | "textEntityTypePreCode" => Self::Pre,
            "textEntityTypeUrl"
            | "textEntityTypeTextUrl"
            | "textEntityTypeEmailAddress"
            | "textEntityTypePhoneNumber"
            | "textEntityTypeMention"
            | "textEntityTypeMentionName"
            | "textEntityTypeHashtag"
            | "textEntityTypeCashtag"
            | "textEntityTypeBotCommand" => Self::Link,
            "textEntityTypeBlockQuote" | "textEntityTypeExpandableBlockQuote" => Self::Block,
            "textEntityTypeDateTime" => Self::DateTime,
            _ => Self::Other,
        }
    }
}

/// UTF-8 byte range, suitable for GPUI's text layout and selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSpan {
    pub range: Range<usize>,
    pub kind: TextKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum TextFormatting {
    #[default]
    Plain,
    Styled(Vec<TextSpan>),
    /// Malformed data may include a spoiler whose boundaries cannot be trusted.
    Invalid,
}
impl TextFormatting {
    pub fn spans(&self) -> &[TextSpan] {
        if let Self::Styled(spans) = self {
            spans
        } else {
            &[]
        }
    }
    pub fn has_spoiler(&self) -> bool {
        self.spans().iter().any(|s| s.kind == TextKind::Spoiler)
    }
    pub fn preview(&self, text: &str) -> String {
        if matches!(self, Self::Invalid) {
            return "Formatted text unavailable".into();
        }
        let mut hidden: Vec<_> = self
            .spans()
            .iter()
            .filter(|s| s.kind == TextKind::Spoiler)
            .map(|s| s.range.clone())
            .collect();
        if hidden.is_empty() {
            return text.to_owned();
        }
        hidden.sort_by_key(|r| (r.start, r.end));
        let mut cursor = 0;
        let mut out = String::new();
        for r in hidden {
            if text.get(r.clone()).is_none() {
                return "Formatted text unavailable".into();
            }
            if r.end <= cursor {
                continue;
            }
            if r.start >= cursor {
                out.push_str(&text[cursor..r.start]);
                out.push_str("[Spoiler]");
            }
            cursor = r.end;
        }
        out.push_str(&text[cursor..]);
        out
    }
}

fn contained(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start <= b.start && a.end >= b.end
}
fn permits(parent: TextKind, child: TextKind) -> bool {
    // Signed TDLib 1.8.66 MessageEntity.cpp are_entities_valid:
    // Code/Pre/FormattedDate cannot enclose an entity or be enclosed by
    // any entity other than a blockquote. Do not let a flexible outer
    // entity silently authorize code that TDLib would have to normalize.
    !parent.exclusive()
        && (!child.exclusive() || parent == TextKind::Block)
        && (parent.flexible()
            || child.flexible()
            || (parent == TextKind::Block && child != TextKind::Block))
}
fn validate(text: &str, spans: &[TextSpan], outgoing: bool) -> Result<(), &'static str> {
    if spans.len() > MAX_ENTITIES || text.len() > MAX_INCOMING_BYTES {
        return Err("Too many text entities.");
    }
    for (ix, a) in spans.iter().enumerate() {
        if a.range.is_empty() || text.get(a.range.clone()).is_none() {
            return Err("Formatting range is not a valid character boundary.");
        }
        if outgoing && a.kind.td_type().is_none() {
            return Err("This formatting type cannot be composed.");
        }
        for b in &spans[..ix] {
            if a.range.end <= b.range.start || b.range.end <= a.range.start {
                continue;
            }
            if a.range == b.range && a.kind == b.kind {
                return Err("Duplicate text formatting.");
            }
            let allowed = (contained(&a.range, &b.range) && permits(a.kind, b.kind))
                || (contained(&b.range, &a.range) && permits(b.kind, a.kind));
            if !allowed {
                return Err("The selected formatting ranges are incompatible.");
            }
        }
    }
    Ok(())
}

fn utf16_boundaries(text: &str) -> Vec<Option<usize>> {
    let mut result = vec![Some(0)];
    for (byte, ch) in text.char_indices() {
        if ch.len_utf16() == 2 {
            result.push(None);
        }
        result.push(Some(byte + ch.len_utf8()));
    }
    result
}
pub(crate) fn parse(value: &Value) -> TextFormatting {
    let Some(text) = value["text"].as_str() else {
        return TextFormatting::Plain;
    };
    let Some(entities) = value.get("entities") else {
        return TextFormatting::Plain;
    };
    let Some(entities) = entities.as_array() else {
        return TextFormatting::Invalid;
    };
    if entities.is_empty() {
        return TextFormatting::Plain;
    }
    if entities.len() > MAX_ENTITIES || text.len() > MAX_INCOMING_BYTES {
        return TextFormatting::Invalid;
    }
    let boundaries = utf16_boundaries(text);
    let mut spans = Vec::with_capacity(entities.len());
    for entity in entities {
        let range = (|| {
            let start = usize::try_from(entity["offset"].as_i64()?).ok()?;
            let len = usize::try_from(entity["length"].as_i64()?).ok()?;
            let end = start.checked_add(len)?;
            let from = boundaries.get(start).copied().flatten()?;
            let to = boundaries.get(end).copied().flatten()?;
            Some(from..to)
        })();
        let Some(range) = range else {
            return TextFormatting::Invalid;
        };
        if !entity["type"]["@type"].is_string() {
            return TextFormatting::Invalid;
        }
        spans.push(TextSpan {
            range,
            kind: TextKind::read(&entity["type"]),
        });
    }
    if validate(text, &spans, false).is_err() {
        return TextFormatting::Invalid;
    }
    spans.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
    TextFormatting::Styled(spans)
}
pub fn validate_draft(text: &str, spans: &[TextSpan]) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("A message cannot be blank.");
    }
    if text.chars().count() > 4096 || text.contains('\0') {
        return Err("Message exceeds the 4096-character text limit or contains a null character.");
    }
    validate(text, spans, true)
}
pub(crate) fn json_entities(text: &str, spans: &[TextSpan]) -> Result<Vec<Value>, &'static str> {
    validate_draft(text, spans)?;
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
    sorted
        .into_iter()
        .map(|span| {
            Ok(json!({
                "@type":"textEntity",
                "offset":text[..span.range.start].encode_utf16().count(),
                "length":text[span.range].encode_utf16().count(),
                "type":{"@type":span.kind.td_type().ok_or("Unsupported entity")?}
            }))
        })
        .collect()
}
pub(crate) fn preview_value(value: &Value) -> String {
    parse(value).preview(value["text"].as_str().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entity(offset: i32, length: i32, kind: &str) -> Value {
        json!({"offset":offset,"length":length,"type":{"@type":kind}})
    }
    #[test]
    fn supplementary_character_maps_both_ways_without_splitting() {
        let text = "a🦀éЖ";
        let f = parse(
            &json!({"text":text,"entities":[entity(1,2,"textEntityTypeBold"),entity(1,3,"textEntityTypeItalic")]}),
        );
        assert_eq!(f.spans()[0].range, 1..7);
        assert_eq!(f.spans()[1].range, 1..5);
        let v = json_entities(text, f.spans()).unwrap();
        assert_eq!(v[0]["offset"], 1);
        assert_eq!(v[0]["length"], 3);
        assert_eq!(v[1]["length"], 2);
        assert_eq!(
            parse(&json!({"text":text,"entities":[entity(2,1,"textEntityTypeSpoiler")]})),
            TextFormatting::Invalid
        );
    }
    #[test]
    fn crossing_negative_duplicate_exclusive_and_excessive_are_rejected() {
        for entities in [
            vec![
                entity(0, 3, "textEntityTypeBold"),
                entity(2, 2, "textEntityTypeItalic"),
            ],
            vec![entity(-1, 1, "textEntityTypeBold")],
            vec![
                entity(0, 1, "textEntityTypeBold"),
                entity(0, 1, "textEntityTypeBold"),
            ],
            vec![
                entity(0, 4, "textEntityTypeCode"),
                entity(1, 2, "textEntityTypeBold"),
            ],
            vec![
                entity(0, 4, "textEntityTypeBold"),
                entity(1, 2, "textEntityTypeCode"),
            ],
            vec![
                entity(0, 4, "textEntityTypeItalic"),
                entity(0, 4, "textEntityTypeCode"),
            ],
            vec![entity(0, 1, "textEntityTypeBold"); MAX_ENTITIES + 1],
        ] {
            assert_eq!(
                parse(&json!({"text":"abcd","entities":entities})),
                TextFormatting::Invalid
            );
        }
    }
    #[test]
    fn standalone_code_and_native_blockquote_code_remain_readable() {
        let code = TextSpan {
            range: 1..3,
            kind: TextKind::Code,
        };
        let v = json_entities("abcd", std::slice::from_ref(&code)).unwrap();
        assert_eq!(v[0]["type"]["@type"], "textEntityTypeCode");
        assert_eq!(
            parse(&json!({"text":"abcd","entities":v})).spans(),
            std::slice::from_ref(&code)
        );
        let quote = parse(&json!({"text":"abcd","entities":[
            entity(0,4,"textEntityTypeBlockQuote"),entity(1,2,"textEntityTypeCode")
        ]}));
        assert!(matches!(quote, TextFormatting::Styled(_)));
        assert_eq!(quote.spans()[1], code);
        assert!(
            validate_draft("abcd", quote.spans()).is_err(),
            "blockquote is readable but not a supported composed entity"
        );
    }
    #[test]
    fn hidden_preview_and_invalid_entities_do_not_leak_source() {
        let v = json!({"text":"A secret🦀 B", "entities":[entity(2,8,"textEntityTypeSpoiler"),entity(3,2,"textEntityTypeBold")]});
        assert_eq!(preview_value(&v), "A [Spoiler] B");
        let v = json!({"text":"secret","entities":[entity(0,99,"textEntityTypeSpoiler")]});
        assert_eq!(preview_value(&v), "Formatted text unavailable");
    }
}
