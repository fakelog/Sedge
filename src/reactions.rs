//! Standard emoji reactions, using only the server's exact available choices.
//! The timeline is never optimistically patched by a local click or native ok.
use crate::{desktop::Desktop, message_actions::Target};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::{
    component::{button::*, dialog::DialogId, notification::Notification, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{Command, EmojiReaction, Message, ReactionChoice, ReactionOperation};

// Prefer an installed emoji face for glyphs only. Never fetch a font;
// normal platform fallback remains valid if none is installed.
struct ReactionTypeface(Option<SharedString>);
impl Global for ReactionTypeface {}
pub(crate) fn init(cx: &mut App) {
    let names = cx.text_system().all_font_names();
    let face = ["Noto Color Emoji", "Apple Color Emoji", "Segoe UI Emoji"]
        .into_iter()
        .find(|candidate| names.iter().any(|name| name == candidate))
        .map(SharedString::from);
    cx.set_global(ReactionTypeface(face));
}
fn emoji_glyph(value: &str, cx: &App) -> Div {
    div()
        .when_some(
            cx.try_global::<ReactionTypeface>()
                .and_then(|f| f.0.clone()),
            |v, face| v.font_family(face),
        )
        .child(value.to_owned())
}
#[derive(Default)]
pub(crate) struct Reactions {
    picker: Option<Picker>,
    serial: u64,
    last_token: u64,
}
struct Picker {
    target: Target,
    serial: u64,
    token: Option<u64>,
    dialog: Option<DialogId>,
    visible: bool,
    excerpt: String,
    source: Source,
    phase: Phase,
}
#[derive(PartialEq, Eq)]
struct Source {
    text: String,
    is_text: bool,
    formatting: telegram_core::TextFormatting,
    media_spoiler: Option<bool>,
    reply_to_id: Option<i64>,
    file_id: Option<i32>,
}
impl Source {
    fn of(m: &Message) -> Self {
        Self {
            text: m.text.clone(),
            is_text: m.is_text,
            formatting: m.formatting.clone(),
            media_spoiler: m.media.as_ref().map(|a| a.spoiler),
            reply_to_id: m.reply_to_id,
            file_id: m.media.as_ref().map(|a| a.file().id),
        }
    }
}
enum Phase {
    Loading,
    Available {
        choices: Vec<ReactionChoice>,
        own: Option<Vec<String>>,
    },
    Applying {
        emoji: String,
        operation: ReactionOperation,
    },
    Finished(Result<(), String>),
}
fn own(reactions: Option<&[EmojiReaction]>) -> Option<Vec<String>> {
    reactions.map(|entries| {
        let mut own: Vec<_> = entries
            .iter()
            .filter(|r| r.is_chosen)
            .map(|r| r.emoji.clone())
            .collect();
        own.sort();
        own.dedup();
        own
    })
}
impl Reactions {
    pub(crate) fn active(&self) -> bool {
        self.picker.is_some()
    }
    fn visible(&self, serial: u64) -> Option<&Picker> {
        self.picker
            .as_ref()
            .filter(|p| p.serial == serial && p.visible)
    }
}
impl Desktop {
    pub(crate) fn open_reactions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reactions.active() || !self.granted(target).is_some_and(|g| g.react) {
            return;
        }
        let Some(m) = self.target_message(target) else {
            return;
        };
        let source = Source::of(m);
        let excerpt = {
            let redacted = m.preview_text();
            let mut chars = redacted.chars();
            let mut text: String = chars.by_ref().take(160).collect();
            if chars.next().is_some() {
                text.push('…');
            }
            text
        };
        if !self.command(
            Command::RequestReactions {
                chat_id: target.chat,
                message_id: target.message,
            },
            cx,
        ) {
            return;
        }
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.reactions.serial = self.reactions.serial.wrapping_add(1);
        let serial = self.reactions.serial;
        self.reactions.picker = Some(Picker {
            target,
            serial,
            token: None,
            dialog: None,
            visible: true,
            excerpt,
            source,
            phase: Phase::Loading,
        });
        let owner = cx.entity();
        let body = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            ReactionPanel {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        let footer = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            ReactionFooter {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        w.close_dialog(cx);
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Reactions")
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| view.dismiss_reactions(serial, cx));
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        self.reactions.picker.as_mut().unwrap().dialog = Some(id);
        cx.notify();
    }
    pub(crate) fn reactions_ready(
        &mut self,
        token: u64,
        target: Target,
        choices: Vec<ReactionChoice>,
        cx: &mut Context<Self>,
    ) {
        if token <= self.reactions.last_token {
            return;
        }
        let Some(p) = self.reactions.picker.as_ref().filter(|p| {
            p.target == target && p.token.is_none() && matches!(p.phase, Phase::Loading)
        }) else {
            return;
        };
        self.reactions.last_token = token;
        if !p.visible
            || self
                .target_message(target)
                .is_none_or(|m| Source::of(m) != p.source)
        {
            if !p.visible {
                self.reactions.picker = None;
            } else {
                let p = self.reactions.picker.as_mut().unwrap();
                p.token = Some(token);
                p.phase = Phase::Finished(Err(
                    "This message changed or is no longer available. Close and reopen to review."
                        .into(),
                ));
            }
            let _ = self.command(Command::CancelReactions { token }, cx);
            cx.notify();
            return;
        }
        let snapshot = own(self
            .target_message(target)
            .and_then(|m| m.reactions.as_deref()));
        let p = self.reactions.picker.as_mut().unwrap();
        p.token = Some(token);
        p.phase = Phase::Available {
            choices,
            own: snapshot,
        };
        cx.notify();
    }
    fn set_reaction(
        &mut self,
        serial: u64,
        emoji: &str,
        operation: ReactionOperation,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.reactions.visible(serial) else {
            return;
        };
        let Phase::Available {
            choices,
            own: snapshot,
        } = &p.phase
        else {
            return;
        };
        let Some(m) = self.target_message(p.target) else {
            return;
        };
        if Source::of(m) != p.source
            || &own(m.reactions.as_deref()) != snapshot
            || !choices
                .iter()
                .any(|c| c.emoji == emoji && c.operation == operation)
        {
            return;
        }
        let Some(token) = p.token else { return };
        let target = p.target;
        let emoji = emoji.to_owned();
        if self.command(
            Command::SetReaction {
                token,
                chat_id: target.chat,
                message_id: target.message,
                emoji: emoji.clone(),
                operation,
            },
            cx,
        ) {
            self.reactions.picker.as_mut().unwrap().phase = Phase::Applying { emoji, operation };
        } else if let Some(reason) = self.error.take() {
            self.reactions.picker.as_mut().unwrap().phase = Phase::Finished(Err(reason));
            let _ = self.command(Command::CancelReactions { token }, cx);
        }
        cx.notify();
    }
    pub(crate) fn reaction_result(
        &mut self,
        token: u64,
        target: Target,
        emoji: Option<String>,
        result: Result<(), String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last_token = self.reactions.last_token;
        let Some(p) =
            self.reactions.picker.as_mut().filter(|p| {
                p.target == target && p.token.map_or(token > last_token, |t| t == token)
            })
        else {
            return;
        };
        let valid = match &p.phase {
            Phase::Loading | Phase::Available { .. } => emoji.is_none() && result.is_err(),
            Phase::Applying {
                emoji: expected, ..
            } => emoji.as_ref() == Some(expected),
            Phase::Finished(_) => false,
        };
        if !valid {
            return;
        }
        let applying = matches!(p.phase, Phase::Applying { .. });
        self.reactions.last_token = self.reactions.last_token.max(token);
        p.token = Some(token);
        if p.visible {
            p.phase = Phase::Finished(result);
        } else {
            self.reactions.picker = None;
            if applying && let Err(reason) = result {
                w.push_notification(Notification::error(reason), cx);
            }
        }
        cx.notify();
    }
    fn dismiss_reactions(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(p) = self
            .reactions
            .picker
            .as_mut()
            .filter(|p| p.serial == serial && p.visible)
        else {
            return;
        };
        p.visible = false;
        let token = p.token;
        match p.phase {
            Phase::Loading | Phase::Applying { .. } => {} // Consume late catalog or terminal result, never replay.
            Phase::Available { .. } => {
                self.reactions.picker = None;
                if let Some(token) = token {
                    let _ = self.command(Command::CancelReactions { token }, cx);
                }
            }
            Phase::Finished(_) => self.reactions.picker = None,
        }
        cx.notify();
    }
    fn close_reactions(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.reactions.visible(serial).and_then(|p| p.dialog);
        self.dismiss_reactions(serial, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn reset_reactions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reactions.last_token = 0;
        self.dismiss_reactions_for_auth_change(w, cx);
    }
    pub(crate) fn dismiss_reactions_for_auth_change(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.reactions.picker.take().and_then(|p| p.dialog) {
            w.close_dialog_by_id(id, cx);
        }
    }
}

struct ReactionPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for ReactionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return base.child("Session closed.");
        };
        let app = owner.read(cx);
        let serial = self.serial;
        let Some(p) = app.reactions.visible(serial) else {
            return base;
        };
        let message = app.target_message(p.target);
        let source_current = message.is_some_and(|m| Source::of(m) == p.source);
        // Never keep an old preview visible if a new revision hides more text.
        let base = base.when(source_current, |v| {
            v.child(
                div()
                    .id("reaction-excerpt")
                    .test_support()
                    .role(Role::Label)
                    .aria_value(p.excerpt.clone())
                    .test_text(p.excerpt.clone())
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(p.excerpt.clone()),
            )
        });
        match &p.phase{
            Phase::Loading=>base.child("Checking available reactions…"),
            Phase::Available{choices,own:snapshot}=>{
                let Some(m)=message else{return base.child("This message is no longer available.")};
                if Source::of(m)!=p.source{
                    return base.child(div().text_sm().child("This message changed. Close and reopen the picker to review."));
                }
                if &own(m.reactions.as_deref())!=snapshot{
                    return base.child(div().text_sm().child("Your reactions changed. Close and reopen the picker for current choices."));
                }
                if choices.is_empty(){return base.child("No standard emoji reactions are available for this message.");}
                let mut content=base;
                for (op,caption) in [(ReactionOperation::Add,"Add a reaction"),(ReactionOperation::Remove,"Remove your reaction")]{
                    if !choices.iter().any(|c|c.operation==op){continue;}
                    let row=h_flex().gap_1().flex_wrap().children(choices.iter().filter(|c|c.operation==op).map(|choice|{
                        let emoji=choice.emoji.clone();
                        let weak=owner.downgrade();
                        let removing=op==ReactionOperation::Remove;
                        let action=if removing{"Remove"}else{"Add"};
                        Button::new(format!("reaction-{action}-{emoji}"))
                            .outline().selected(removing).size_10().child(emoji_glyph(&emoji,cx).text_xl())
                            .accessibility_label(format!("{action} reaction {emoji}"))
                            .tooltip(format!("{action} {emoji}"))
                            .on_click(move|_,_,cx|{let _=weak.update(cx,|app,cx|app.set_reaction(serial,&emoji,op,cx));})
                    }));
                    content=content.child(v_flex().gap_2().child(div().text_sm().font_semibold().child(caption)).child(row));
                }
                content
            }
            Phase::Applying{emoji,operation}=>base.child(div().id("reaction-pending").test_support().text_sm().child(format!("{} {emoji}…",if *operation==ReactionOperation::Add{"Adding"}else{"Removing"}))),
            Phase::Finished(result)=>base.child(div().id("reaction-result").test_support().text_sm()
                .text_color(if result.is_err(){cx.theme().danger}else{cx.theme().foreground})
                .child(match result{Ok(())=>"Telegram accepted the request. Counts refresh when the server reports them.".to_owned(),Err(reason)=>format!("{reason} Close and reopen to retry.")})),
        }
    }
}
struct ReactionFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for ReactionFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().justify_end();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let serial = self.serial;
        let Some(p) = owner.read(cx).reactions.visible(serial) else {
            return base;
        };
        let weak = owner.downgrade();
        base.child(
            Button::new("close-reactions")
                .ghost()
                .label(match p.phase {
                    Phase::Finished(_) => "Done",
                    Phase::Applying { .. } => "Close",
                    _ => "Cancel",
                })
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |app, cx| app.close_reactions(serial, w, cx));
                }),
        )
    }
}

/// Actual server-projected counts. This summary is not a set of extra controls:
/// the existing message-actions button owns the explicit reaction workflow.
pub(crate) fn reaction_summary(message: &Message, cx: &App) -> Option<AnyElement> {
    let reactions = message
        .reactions
        .as_deref()?
        .iter()
        .filter(|r| r.total_count > 0)
        .collect::<Vec<_>>();
    if reactions.is_empty() {
        return None;
    }
    Some(
        h_flex()
            .id(("reaction-summary", message.id as u64))
            .test_support()
            .min_w_0()
            .mt_1()
            .gap_2()
            .flex_wrap()
            .items_center()
            .children(reactions.into_iter().map(|r| {
                let label = format!(
                    "{}: {}{}",
                    r.emoji,
                    r.total_count,
                    if r.is_chosen { ", your reaction" } else { "" }
                );
                h_flex()
                    .id(format!("reaction-count-{}", r.emoji))
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(if r.is_chosen {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground
                    })
                    .role(Role::Group)
                    .aria_label(label)
                    .when(r.is_chosen, |row| row.font_semibold())
                    .child(emoji_glyph(&r.emoji, cx))
                    .child(r.total_count.to_string())
                    .when(r.is_chosen, |row| {
                        row.child(Icon::new(IconName::Check).xsmall())
                    })
            }))
            .into_any_element(),
    )
}
