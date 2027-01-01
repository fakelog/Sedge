//! A small explicit formatting layer on the real GPUI textarea. No Markdown
//! conversion, browser navigation or fetching of link targets occurs here.
use crate::{
    desktop::Desktop,
    message_actions::{ComposeIntent, Target},
};
use gpui_kit::base::{TestSupportExt as _, TestTextExt as _};
use gpui_kit::{
    component::{button::*, label::Label, scroll::ScrollableElement as _, *},
    prelude::FluentBuilder as _,
    *,
};
use std::{collections::HashMap, ops::Range};
use telegram_core::{Message, TextFormatting, TextKind, TextSpan, validate_draft};

#[derive(Clone, Default)]
struct Draft {
    basis: String,
    spans: Vec<TextSpan>,
    needs_review: bool,
}
impl Draft {
    fn apply_edit(&mut self, old: Range<usize>, new_end: usize, after: &str) {
        if self.needs_review {
            self.needs_review = self.basis != after;
            return;
        }
        if self.basis.get(old.clone()).is_none()
            || new_end < old.start
            || after.get(old.start..new_end).is_none()
            || self.basis.get(..old.start) != after.get(..old.start)
            || self.basis.get(old.end..) != after.get(new_end..)
        {
            self.needs_review = true;
            return;
        }
        let mut spans = self.spans.clone();
        for span in &mut spans {
            if old.start >= span.range.end {
                continue;
            }
            if old.end <= span.range.start {
                span.range =
                    (new_end + span.range.start - old.end)..(new_end + span.range.end - old.end);
            } else {
                // Do not guess which style should own replaced text.
                self.needs_review = true;
                return;
            }
        }
        if spans.iter().any(|s| after.get(s.range.clone()).is_none()) {
            self.needs_review = true;
            return;
        }
        self.basis = after.to_owned();
        self.spans = spans;
    }
    fn valid_for(&self, text: &str) -> bool {
        !self.needs_review && self.basis == text
    }
}

/// Ephemeral formatting owned by one reviewed message edit, never the
/// ordinary chat draft or the private draft store.
#[derive(Clone)]
pub(crate) struct EditFormatting(Draft);
impl EditFormatting {
    pub(crate) fn new(text: String, spans: Vec<TextSpan>) -> Self {
        Self(Draft {
            basis: text,
            spans,
            needs_review: false,
        })
    }
    pub(crate) fn spans(&self, text: &str) -> Result<Vec<TextSpan>, &'static str> {
        if self.0.valid_for(text) {
            Ok(self.0.spans.clone())
        } else {
            Err("Formatting boundaries changed. Undo the change or explicitly clear formatting.")
        }
    }
    pub(crate) fn has(&self) -> bool {
        self.0.needs_review || !self.0.spans.is_empty()
    }
    pub(crate) fn apply(&mut self, old: Range<usize>, new_end: usize, after: &str) {
        let d = &mut self.0;
        if d.needs_review {
            d.needs_review = d.basis != after;
            return;
        }
        if d.basis.get(old.clone()).is_none()
            || new_end < old.start
            || after.get(old.start..new_end).is_none()
            || d.basis.get(..old.start) != after.get(..old.start)
            || d.basis.get(old.end..) != after.get(new_end..)
        {
            d.needs_review = true;
            return;
        }
        let mut spans = d.spans.clone();
        for span in &mut spans {
            if old.start >= span.range.end {
                continue;
            }
            if old.end <= span.range.start {
                span.range =
                    (new_end + span.range.start - old.end)..(new_end + span.range.end - old.end);
            } else if old.start >= span.range.start && old.end <= span.range.end {
                // Replacing text wholly inside a known style preserves that
                // style. Changes crossing a boundary are deliberately not guessed.
                span.range.end = new_end + span.range.end - old.end;
            } else {
                d.needs_review = true;
                return;
            }
        }
        spans.retain(|s| !s.range.is_empty());
        if spans.iter().any(|s| after.get(s.range.clone()).is_none())
            || (!after.trim().is_empty() && validate_draft(after, &spans).is_err())
        {
            d.needs_review = true;
            return;
        }
        d.basis = after.into();
        d.spans = spans;
    }
    fn toggle(
        &mut self,
        text: &str,
        range: Range<usize>,
        kind: TextKind,
    ) -> Result<(), &'static str> {
        let mut spans = self.spans(text)?;
        let target = TextSpan { range, kind };
        if let Some(n) = spans.iter().position(|s| s == &target) {
            spans.remove(n);
        } else {
            spans.push(target);
        }
        validate_draft(text, &spans)?;
        *self = Self::new(text.into(), spans);
        Ok(())
    }
    fn clear(&mut self, text: &str) {
        *self = Self::new(text.into(), Vec::new());
    }
}
#[derive(Default)]
pub(crate) struct RichText {
    drafts: HashMap<i64, Draft>,
    revealed: HashMap<Target, (String, TextFormatting)>,
    selected_text: bool,
    format_sequence: u64,
    format_review: Option<u64>,
}
impl RichText {
    pub fn spans(&self, id: i64, text: &str) -> Result<Vec<TextSpan>, &'static str> {
        match self.drafts.get(&id) {
            None => Ok(Vec::new()),
            Some(d) if d.valid_for(text) => Ok(d.spans.clone()),
            Some(_) => Err(
                "Text changed inside formatting. Clear formatting or undo the change before sending.",
            ),
        }
    }
    pub(crate) fn restore(&mut self, id: i64, text: String, spans: Vec<TextSpan>) {
        self.clear_draft(id);
        if !spans.is_empty() {
            self.drafts.insert(
                id,
                Draft {
                    basis: text,
                    spans,
                    needs_review: false,
                },
            );
        }
    }
    pub fn clear_draft(&mut self, id: i64) {
        self.drafts.remove(&id);
    }
    pub fn observe_selection(&mut self, value: bool) -> bool {
        let changed = self.selected_text != value;
        self.selected_text = value;
        changed
    }
    pub fn observe_message(&mut self, m: &Message) {
        let target = Target::of(m);
        if self.revealed.contains_key(&target) && !self.revealed(m) {
            self.revealed.remove(&target);
        }
    }
    pub fn clear_reveals(&mut self) {
        self.revealed.clear();
    }
    fn has_draft(&self, id: i64) -> bool {
        self.drafts.get(&id).is_some_and(|d| !d.spans.is_empty())
    }
    pub fn on_edit(&mut self, id: i64, old: Range<usize>, new_end: usize, after: &str) {
        if let Some(d) = self.drafts.get_mut(&id) {
            d.apply_edit(old, new_end, after);
        }
    }
    fn toggle(
        &mut self,
        id: i64,
        text: &str,
        range: Range<usize>,
        kind: TextKind,
    ) -> Result<(), &'static str> {
        let mut spans = self.spans(id, text)?;
        let target = TextSpan { range, kind };
        if let Some(n) = spans.iter().position(|s| s == &target) {
            spans.remove(n);
        } else {
            spans.push(target);
        }
        validate_draft(text, &spans)?;
        if spans.is_empty() {
            self.clear_draft(id);
        } else {
            self.drafts.insert(
                id,
                Draft {
                    basis: text.to_owned(),
                    spans,
                    needs_review: false,
                },
            );
        }
        Ok(())
    }
    fn revealed(&self, m: &Message) -> bool {
        self.revealed
            .get(&Target::of(m))
            .is_some_and(|(text, f)| text == &m.text && f == &m.formatting)
    }
}

fn name(kind: TextKind) -> &'static str {
    match kind {
        TextKind::Bold => "Bold",
        TextKind::Italic => "Italic",
        TextKind::Underline => "Underline",
        TextKind::Strike => "Strikethrough",
        TextKind::Code => "Code",
        TextKind::Spoiler => "Spoiler",
        _ => "Formatting",
    }
}
/// Convert nested entities to disjoint styled runs. Hidden text is replaced
/// *before* creating the GPUI layout, so hidden characters cannot be selected,
/// copied or returned from accessibility queries.
fn runs(
    text: &str,
    formatting: &TextFormatting,
    reveal: bool,
    cx: &App,
) -> (String, Vec<(Range<usize>, HighlightStyle)>, bool) {
    if matches!(formatting, TextFormatting::Invalid) {
        return ("Formatted text unavailable".into(), vec![], false);
    }
    let spans = formatting.spans();
    if spans.iter().any(|s| text.get(s.range.clone()).is_none()) {
        return ("Formatted text unavailable".into(), vec![], false);
    }
    let mut bounds = vec![0, text.len()];
    for span in spans {
        bounds.extend([span.range.start, span.range.end]);
    }
    bounds.sort_unstable();
    bounds.dedup();
    let mut visible = String::new();
    let mut highlights = Vec::new();
    let mut last_hidden = false;
    for edges in bounds.windows(2) {
        let (start, end) = (edges[0], edges[1]);
        let kinds = spans
            .iter()
            .filter(|s| s.range.start <= start && s.range.end >= end)
            .map(|s| s.kind)
            .collect::<Vec<_>>();
        let hidden = !reveal && kinds.contains(&TextKind::Spoiler);
        if hidden && last_hidden {
            continue;
        }
        let offset = visible.len();
        if hidden {
            visible.push_str("[Spoiler]");
        } else {
            visible.push_str(&text[start..end]);
        }
        last_hidden = hidden;
        let mut style = HighlightStyle::default();
        if hidden {
            style.background_color = Some(cx.theme().accent);
            style.color = Some(cx.theme().accent_foreground);
        } else {
            for kind in kinds {
                match kind {
                    TextKind::Bold => style.font_weight = Some(FontWeight::BOLD),
                    TextKind::Italic => style.font_style = Some(FontStyle::Italic),
                    TextKind::Underline => {
                        style.underline = Some(UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        })
                    }
                    TextKind::Strike => {
                        style.strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.),
                            ..Default::default()
                        })
                    }
                    TextKind::Link => {
                        style.color = Some(cx.theme().link);
                        style.underline = Some(UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        });
                    }
                    TextKind::Code | TextKind::Pre => {
                        style.background_color = Some(cx.theme().accent)
                    }
                    _ => {}
                }
            }
        }
        if style != HighlightStyle::default() {
            highlights.push((offset..visible.len(), style));
        }
    }
    let monospace = spans
        .iter()
        .any(|s| s.range == (0..text.len()) && matches!(s.kind, TextKind::Code | TextKind::Pre));
    (visible, highlights, monospace)
}

fn formatted_label(
    id: ElementId,
    text: &str,
    formatting: &TextFormatting,
    reveal: bool,
    cx: &App,
) -> AnyElement {
    if matches!(formatting, TextFormatting::Plain) {
        return Label::new(text.to_owned())
            .id(id)
            .selectable(true)
            .into_any_element();
    }
    let (visible, highlights, monospace) = runs(text, formatting, reveal, cx);
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_value(visible.clone())
        .min_w_0()
        .line_height(rems(1.25))
        .text_color(cx.theme().foreground)
        .when(monospace, |el| {
            el.font_family(cx.theme().mono_font_family.clone())
        })
        .child(
            gpui_kit::base::SelectableText::new("formatted-selection", visible.clone())
                .in_paint_order()
                .highlights(highlights),
        )
        .test_text(visible)
        .into_any_element()
}

pub(crate) fn readonly_content(m: &Message, id: &'static str, cx: &App) -> AnyElement {
    // Spoilers default hidden in the separately scoped read-only transcript.
    // Even if the actor sends a poll projection here, only its masked question
    // is rendered, never the action card or quiz result details.
    if let Some(p) = &m.poll {
        let summary = format!(
            "{}: {}",
            if p.is_quiz { "Quiz" } else { "Poll" },
            p.question
        );
        return formatted_label(
            (id, m.id as u64).into(),
            &summary,
            &TextFormatting::Plain,
            false,
            cx,
        );
    }
    formatted_label((id, m.id as u64).into(), &m.text, &m.formatting, false, cx)
}

pub(crate) fn message_content(m: &Message, owner: &WeakEntity<Desktop>, cx: &App) -> AnyElement {
    let revealed = owner
        .upgrade()
        .is_some_and(|owner| owner.read(cx).rich.revealed(m));
    let target = Target::of(m);
    let weak = owner.clone();
    let body = formatted_label(
        ("body", m.id as u64).into(),
        &m.text,
        &m.formatting,
        revealed,
        cx,
    );
    let probe = owner
        .upgrade()
        .and_then(|owner| owner.read(cx).read_receipts.body_probe(m));
    let body = if let Some(probe) = probe {
        div()
            .relative()
            .min_w_0()
            .child(body)
            .child(probe.canvas())
            .into_any_element()
    } else {
        body
    };
    v_flex()
        .gap_1()
        .min_w_0()
        .child(body)
        .when(m.formatting.has_spoiler(), |el| {
            let snapshot = (m.text.clone(), m.formatting.clone());
            el.child(
                Button::new(("reveal-spoiler", m.id as u64))
                    .xsmall()
                    .ghost()
                    .label(if revealed {
                        "Hide spoiler"
                    } else {
                        "Show spoiler"
                    })
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            if !view.target_message(target).is_some_and(|m| {
                                m.formatting.has_spoiler()
                                    && m.text == snapshot.0
                                    && m.formatting == snapshot.1
                            }) {
                                return;
                            }
                            if let Some(m) = view.target_message(target).cloned() {
                                if view.rich.revealed(&m) {
                                    gpui_kit::base::TextSelection::clear(w, cx);
                                    view.rich.revealed.remove(&target);
                                } else {
                                    view.rich.revealed.insert(target, (m.text, m.formatting));
                                }
                                cx.notify();
                            }
                        });
                    }),
            )
        })
        .into_any_element()
}

impl Desktop {
    fn formatting_allowed(&self, id: i64, cx: &App) -> bool {
        if let Some(ComposeIntent::Edit { .. }) = self.message_tools.intents.get(&id) {
            return self.edit_formatting_allowed(id, cx);
        }
        self.workspace_ready()
            && !self.edit_request_in(id)
            && !self.scoped_history_active()
            && !self.settings.visible()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && self.conversation.chat_id == Some(id)
            && !self.conversation.is_sending(id)
            && !self.attachments.reviewing(id)
            && !self.composer.read(cx).is_composing()
            && self.inbox.read(cx).delegate().can_send(id) == Some(true)
    }
    fn composer_formatting_spans(
        &self,
        id: i64,
        text: &str,
    ) -> Result<Vec<TextSpan>, &'static str> {
        match self.message_tools.intents.get(&id) {
            Some(ComposeIntent::Edit { formatting, .. }) => formatting.spans(text),
            _ => self.rich.spans(id, text),
        }
    }
    fn composer_has_formatting(&self, id: i64) -> bool {
        match self.message_tools.intents.get(&id) {
            Some(ComposeIntent::Edit { formatting, .. }) => formatting.has(),
            _ => self.rich.has_draft(id),
        }
    }
    fn format_owner(&self, id: i64) -> (Option<u64>, u64) {
        match self.message_tools.intents.get(&id) {
            Some(ComposeIntent::Edit {
                generation,
                revision,
                ..
            }) => (Some(*generation), *revision),
            _ => (None, self.conversation.revision(id)),
        }
    }
    fn change_formatting(
        &mut self,
        id: i64,
        text: &str,
        span: Option<(Range<usize>, TextKind)>,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if let Some(ComposeIntent::Edit {
            formatting,
            revision,
            ..
        }) = self.message_tools.intents.get_mut(&id)
        {
            if let Some((range, kind)) = span {
                formatting.toggle(text, range, kind)?;
            } else {
                formatting.clear(text);
            }
            *revision = revision.saturating_add(1);
        } else {
            if let Some((range, kind)) = span {
                self.rich.toggle(id, text, range, kind)?;
            } else {
                self.rich.clear_draft(id);
            }
            self.conversation.bump_revision(id);
            self.capture_ordinary_draft(id, cx);
        }
        Ok(())
    }

    pub(crate) fn rich_draft_visible(&self, id: i64, cx: &App) -> bool {
        self.composer_has_formatting(id) || !self.composer.read(cx).selected_range().is_empty()
    }
    pub(crate) fn rich_draft_panel(&self, id: i64, cx: &mut Context<Self>) -> AnyElement {
        let state = self.composer.read(cx);
        let value = state.value();
        let selected = state.selected_range();
        let has = self.composer_has_formatting(id);
        if value.is_empty() && !has {
            return div().into_any_element();
        }
        let spans = self.composer_formatting_spans(id, &value);
        let valid = spans.is_ok();
        let allowed = self.formatting_allowed(id, cx);
        let stamp = self.format_owner(id);
        let epoch = self.session_id();
        v_flex()
            .gap_1()
            .when(has, |el| {
                if let Ok(spans) = spans {
                    let preview = formatted_label(
                        "draft-rich-preview".into(),
                        &value,
                        &TextFormatting::Styled(spans),
                        false,
                        cx,
                    );
                    el.child(
                        v_flex()
                            .gap_1()
                            .max_h(rems(7.))
                            .overflow_y_scrollbar()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Formatted preview"),
                            )
                            .child(preview),
                    )
                } else {
                    el.child(div().text_xs().text_color(cx.theme().danger).child(
                        "Text changed across formatting. Undo or explicitly clear formatting.",
                    ))
                }
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        Button::new("format-selection")
                            .small()
                            .ghost()
                            .label("Format selection")
                            .tooltip("Select text in your message to format it")
                            .disabled(!allowed || !valid || selected.is_empty())
                            .on_click(
                                cx.listener(move |view, _, w, cx| view.format_dialog(id, w, cx)),
                            ),
                    )
                    .when(has, |e| {
                        e.child(
                            Button::new("clear-formatting")
                                .small()
                                .ghost()
                                .label("Clear formatting")
                                .disabled(!allowed)
                                .on_click(cx.listener(move |view, _, w, cx| {
                                    if view.session_id() == epoch
                                        && view.format_owner(id) == stamp
                                        && view.formatting_allowed(id, cx)
                                    {
                                        let text = view.composer.read(cx).value().to_string();
                                        let _ = view.change_formatting(id, &text, None, cx);
                                        view.message_tools.errors.remove(&id);
                                        view.composer.update(cx, |s, cx| s.focus(w, cx));
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn format_dialog(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.formatting_allowed(id, cx) || w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        let state = self.composer.read(cx);
        let value = state.value().to_string();
        let range = state.selected_range();
        let Some(selection) = value.get(range.clone()).filter(|s| !s.is_empty()) else {
            return;
        };
        let selection = if matches!(
            self.message_tools.intents.get(&id),
            Some(ComposeIntent::Edit { .. })
        ) {
            format!("{} selected characters", selection.chars().count())
        } else {
            selection
                .chars()
                .take(160)
                .map(|c| if c.is_whitespace() { ' ' } else { c })
                .collect::<String>()
        };
        let stamp = self.format_owner(id);
        let epoch = self.session_id();
        let Ok(current) = self.composer_formatting_spans(id, &value) else {
            return;
        };
        let Some(serial) = self.rich.format_sequence.checked_add(1) else {
            return;
        };
        self.rich.format_sequence = serial;
        self.rich.format_review = Some(serial);
        let owner = cx.weak_entity();
        self.stop_outgoing_typing();
        self.suspend_sponsored(cx);
        w.open_dialog(cx, move |dialog, _, cx| {
            let dismissed = owner.clone();
            let mut actions = h_flex().gap_2().flex_wrap();
            for kind in TextKind::COMPOSABLE {
                let owner = owner.clone();
                let range = range.clone();
                let snapshot = value.clone();
                let span = TextSpan {
                    range: range.clone(),
                    kind,
                };
                let applied = current.contains(&span);
                actions = actions.child(
                    Button::new(("draft-style", kind as usize))
                        .small()
                        .label(if applied {
                            format!("Remove {}", name(kind))
                        } else {
                            name(kind).to_owned()
                        })
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                if w.has_active_dialog(cx)
                                    && view.rich.format_review == Some(serial)
                                    && view.session_id() == epoch
                                    && view.format_owner(id) == stamp
                                    && view.formatting_allowed(id, cx)
                                    && view.composer.read(cx).value().as_ref() == snapshot
                                {
                                    match view.change_formatting(
                                        id,
                                        &snapshot,
                                        Some((range.clone(), kind)),
                                        cx,
                                    ) {
                                        Ok(()) => {
                                            view.message_tools.errors.remove(&id);
                                        }
                                        Err(reason) => {
                                            view.message_tools.errors.insert(id, reason.into());
                                        }
                                    }
                                    w.close_dialog(cx);
                                    view.composer.update(cx, |s, cx| s.focus(w, cx));
                                    cx.notify();
                                } else {
                                    w.close_dialog(cx);
                                }
                            });
                        }),
                );
            }
            dialog
                .title("Format selected text")
                .on_close(move |_, _, cx| {
                    let _ = dismissed.update(cx, |view, cx| {
                        if view.rich.format_review == Some(serial) {
                            view.rich.format_review = None;
                            cx.notify();
                        }
                    });
                })
                .child(
                    v_flex()
                        .gap_3()
                        .child(Label::new(selection.clone()))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Apply or remove a style. Links stay as text."),
                        )
                        .child(actions),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Draft, RichText};
    use telegram_core::{TextKind, TextSpan};
    #[test]
    fn disjoint_unicode_draft_edits_shift_ranges_and_overlap_blocks_send() {
        let mut d = Draft {
            basis: "🦀 hello!".into(),
            spans: vec![TextSpan {
                range: 5..10,
                kind: TextKind::Bold,
            }],
            needs_review: false,
        };
        d.apply_edit(0..0, 2, "é🦀 hello!");
        assert_eq!(d.spans[0].range, 7..12);
        assert!(d.valid_for("é🦀 hello!"));
        d.apply_edit(8..9, 9, "é🦀 hXllo!");
        assert!(!d.valid_for("é🦀 hXllo!"));
        d.apply_edit(8..9, 9, "é🦀 hello!");
        assert!(d.valid_for("é🦀 hello!"));
    }
    #[test]
    fn drafts_are_chat_scoped_toggle_and_clear_explicitly() {
        let mut r = RichText::default();
        r.toggle(1, "one", 0..3, TextKind::Bold).unwrap();
        assert!(r.spans(2, "two").unwrap().is_empty());
        assert!(r.spans(1, "changed").is_err());
        r.toggle(1, "one", 0..3, TextKind::Bold).unwrap();
        assert!(r.spans(1, "changed").unwrap().is_empty());
    }
}
