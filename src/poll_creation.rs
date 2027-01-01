//! Poll creation has its own review and terminal delivery, never the text or
//! attachment composer. The actor supplies all rights, limits and send tokens.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        dialog::DialogId,
        input::{Input, InputState, Textarea, TextareaState},
        radio::{Radio, RadioGroup},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::{HashMap, HashSet};
use telegram_core::{Command, PollCreationLimits, PollCreationOutcome, PollDraft, PollQuizDraft};

const QUESTION_LIMIT: usize = 255;
const OPTION_LIMIT: usize = 100;
const EXPLANATION_LIMIT: usize = 200;

fn field_valid(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value == value.trim()
        && !value.chars().any(char::is_control)
        && value.chars().count() <= limit
}

struct Field {
    id: u64,
    input: Entity<InputState>,
    _subscription: Subscription,
}

fn explanation_valid(value: &str) -> bool {
    value == value.trim()
        && value.chars().count() <= EXPLANATION_LIMIT
        && value.chars().filter(|&c| c == '\n').count() <= 2
        && !value.chars().any(|c| c.is_control() && c != '\n')
}

struct Fields {
    question: Field,
    options: Vec<Field>,
    next: u64,
    anonymous: bool,
    anonymous_required: bool,
    multiple: bool,
    revoting: bool,
    quiz: bool,
    correct: HashSet<u64>,
    explanation: Entity<TextareaState>,
    _explanation_subscription: Subscription,
}
impl Field {
    fn new(id: u64, placeholder: &'static str, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(placeholder));
        let subscription = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            id,
            input,
            _subscription: subscription,
        }
    }
}
impl Fields {
    fn new(max: usize, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let count = max.min(2);
        let explanation = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder("Explain the correct answer(s)")
                .auto_grow(2, 3)
                .submit_on_enter(true)
        });
        let explanation_subscription = cx.observe(&explanation, |_, _, cx| cx.notify());
        Self {
            question: Field::new(0, "Ask a question", w, cx),
            options: (1..=count as u64)
                .map(|id| Field::new(id, "Answer option", w, cx))
                .collect(),
            next: count as u64 + 1,
            anonymous: true,
            anonymous_required: false,
            multiple: false,
            revoting: true,
            quiz: false,
            correct: HashSet::new(),
            explanation,
            _explanation_subscription: explanation_subscription,
        }
    }
    fn draft(&self, limits: &PollCreationLimits, cx: &App) -> Option<PollDraft> {
        let question = self.question.input.read(cx);
        let question_value = question.value().to_string();
        if question.is_composing()
            || !field_valid(&question_value, QUESTION_LIMIT)
            || self.options.is_empty()
            || self.options.len() > limits.max_options
            || limits.anonymous_only && !self.anonymous
        {
            return None;
        }
        let mut options = Vec::with_capacity(self.options.len());
        for field in &self.options {
            let input = field.input.read(cx);
            let value = input.value().to_string();
            if input.is_composing() || !field_valid(&value, OPTION_LIMIT) {
                return None;
            }
            options.push(value);
        }
        let quiz = if self.quiz {
            let explanation = self.explanation.read(cx);
            let value = explanation.value().to_string();
            // Stable local field IDs are translated to native positions only
            // in this actual reviewed options order. Voter choice count and
            // number of correct answers are independent native settings.
            let correct_option_ids: Vec<_> = self
                .options
                .iter()
                .enumerate()
                .filter_map(|(position, field)| {
                    self.correct.contains(&field.id).then_some(position)
                })
                .collect();
            if correct_option_ids.is_empty()
                || correct_option_ids.len() != self.correct.len()
                || explanation.is_composing()
                || !explanation_valid(&value)
            {
                return None;
            }
            Some(PollQuizDraft {
                correct_option_ids,
                explanation: value,
            })
        } else {
            None
        };
        Some(PollDraft {
            question: question_value,
            options,
            is_anonymous: self.anonymous,
            allows_multiple_answers: self.multiple,
            allows_revoting: self.revoting,
            quiz,
        })
    }
}
enum Phase {
    Loading,
    Ready(PollCreationLimits),
    Rejected(String),
    Submitted {
        token: u64,
        uncertain: Option<String>,
    },
}
struct Creation {
    serial: u64,
    generation: u64,
    chat: i64,
    dialog: Option<DialogId>,
    fields: Option<Fields>,
    phase: Phase,
}
impl Creation {
    fn submitted(&self) -> bool {
        matches!(self.phase, Phase::Submitted { .. })
    }
}
struct HiddenSubmission {
    generation: u64,
    token: u64,
    uncertain: Option<String>,
    cancel_requested: bool,
}
#[derive(Default)]
pub(crate) struct PollCreation {
    sequence: u64,
    flow: Option<Creation>,
    hidden: HashMap<i64, HiddenSubmission>,
    notices: HashMap<i64, String>,
}
impl PollCreation {
    pub(crate) fn switch_busy(&self) -> bool {
        self.modal_active()
            || !self.hidden.is_empty()
            || self.flow.as_ref().is_some_and(Creation::submitted)
    }

    pub(crate) fn modal_active(&self) -> bool {
        self.flow.as_ref().is_some_and(|f| f.dialog.is_some())
    }
    pub(crate) fn submitted_in(&self, chat: i64) -> bool {
        self.hidden.contains_key(&chat)
            || self
                .flow
                .as_ref()
                .is_some_and(|f| f.chat == chat && f.submitted())
    }
    fn next(&mut self) -> Option<u64> {
        self.sequence = self.sequence.checked_add(1)?;
        Some(self.sequence)
    }
    fn visible(&self, serial: u64) -> Option<&Creation> {
        self.flow
            .as_ref()
            .filter(|f| f.serial == serial && f.dialog.is_some())
    }
}
#[derive(Clone, Copy)]
enum Setting {
    Anonymous,
    Multiple,
    Revoting,
}

impl Desktop {
    fn poll_creation_scope(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && self.inbox.read(cx).delegate().can_send_polls(chat) == Some(true)
            && !self.voice_recorder.sending(chat)
            && !self.voice_recorder.modal_active()
            && !self.conversation.is_sending(chat)
            && !self.quote_ui.busy_in(chat)
            && !self.scoped_chat_busy(chat)
            && !self.attachments.reviewing(chat)
            && !self.message_tools.intents.contains_key(&chat)
            && !self
                .message_tools
                .edits_pending
                .iter()
                .any(|t| t.chat == chat)
    }

    pub(crate) fn may_create_poll(&self, chat: i64, cx: &App) -> bool {
        self.poll_creation_scope(chat, cx)
            && self.poll_creation.flow.is_none()
            && !self.poll_creation.submitted_in(chat)
            && !self.attachments.picker_in_progress()
    }

    pub(crate) fn start_poll_creation(
        &mut self,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_create_poll(chat, cx)
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(generation) = self.poll_creation.next() else {
            return;
        };
        if !self.command(
            Command::RequestPollCreation {
                chat_id: chat,
                generation,
            },
            cx,
        ) {
            return;
        }
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.poll_creation.notices.remove(&chat);
        self.poll_creation.flow = Some(Creation {
            serial: generation,
            generation,
            chat,
            dialog: None,
            fields: None,
            phase: Phase::Loading,
        });
        let serial = generation;
        let owner = cx.entity();
        let body = cx.new(|cx| {
            let subscription = cx.observe(&owner, |_, _, cx| cx.notify());
            CreationPanel {
                owner: owner.downgrade(),
                serial,
                _subscription: subscription,
            }
        });
        let footer = cx.new(|cx| {
            let subscription = cx.observe(&owner, |_, _, cx| cx.notify());
            CreationFooter {
                owner: owner.downgrade(),
                serial,
                _subscription: subscription,
            }
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title("Create poll")
                .width(px(460.))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| {
                        v.dismiss_poll_creation(serial, cx);
                    });
                })
                .child(body.clone())
                .footer(footer.clone())
        });
        self.poll_creation.flow.as_mut().unwrap().dialog = Some(id);
        cx.notify();
    }

    pub(crate) fn poll_creation_ready(
        &mut self,
        chat: i64,
        generation: u64,
        result: Result<PollCreationLimits, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(flow) = self.poll_creation.flow.as_ref().filter(|f| {
            f.chat == chat
                && f.generation == generation
                && matches!(f.phase, Phase::Loading)
                && f.dialog.is_some()
        }) else {
            return;
        };
        if !self.poll_creation_scope(chat, cx) {
            let serial = flow.serial;
            self.close_poll_creation(serial, w, cx);
            return;
        }
        let limits = match result {
            Ok(limits) if limits.token != 0 && (1..=128).contains(&limits.max_options) => limits,
            Ok(_) => {
                let _ = self.command(
                    Command::CancelPollCreation {
                        chat_id: chat,
                        generation,
                    },
                    cx,
                );
                self.poll_creation.flow.as_mut().unwrap().phase =
                    Phase::Rejected("Telegram returned invalid poll limits.".into());
                cx.notify();
                return;
            }
            Err(reason) => {
                self.poll_creation.flow.as_mut().unwrap().phase = Phase::Rejected(reason);
                cx.notify();
                return;
            }
        };
        let flow = self.poll_creation.flow.as_mut().unwrap();
        let first = flow.fields.is_none();
        let fields = flow
            .fields
            .get_or_insert_with(|| Fields::new(limits.max_options, w, cx));
        fields.anonymous_required = limits.anonymous_only;
        if limits.anonymous_only {
            fields.anonymous = true;
        }
        flow.phase = Phase::Ready(limits);
        if first {
            fields.question.input.update(cx, |s, cx| s.focus(w, cx));
        }
        cx.notify();
    }

    fn edit_fields(
        &mut self,
        serial: u64,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Fields, &PollCreationLimits, &mut Window, &mut Context<Self>),
    ) {
        let Some(flow) = self
            .poll_creation
            .visible(serial)
            .filter(|f| f.generation == generation)
        else {
            return;
        };
        if !self.poll_creation_scope(flow.chat, cx)
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let flow = self.poll_creation.flow.as_mut().unwrap();
        let (Some(fields), Phase::Ready(limits)) = (&mut flow.fields, &flow.phase) else {
            return;
        };
        edit(fields, limits, w, cx);
        cx.notify();
    }

    fn add_poll_option(
        &mut self,
        serial: u64,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_fields(serial, generation, w, cx, |fields, limits, w, cx| {
            if fields.options.len() >= limits.max_options {
                return;
            }
            let Some(next) = fields.next.checked_add(1) else {
                return;
            };
            let field = Field::new(fields.next, "Answer option", w, cx);
            field.input.update(cx, |s, cx| s.focus(w, cx));
            fields.options.push(field);
            fields.next = next;
        })
    }
    fn remove_poll_option(
        &mut self,
        serial: u64,
        generation: u64,
        id: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_fields(serial, generation, w, cx, |fields, _, _, _| {
            if fields.options.len() > 1 {
                fields.options.retain(|o| o.id != id);
                fields.correct.remove(&id);
            }
        })
    }
    fn set_quiz_mode(
        &mut self,
        serial: u64,
        generation: u64,
        quiz: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_fields(serial, generation, w, cx, |fields, _, _, _| {
            fields.quiz = quiz
        });
    }
    fn set_correct_option(
        &mut self,
        serial: u64,
        generation: u64,
        id: u64,
        checked: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_fields(serial, generation, w, cx, |fields, _, _, _| {
            if !fields.quiz || !fields.options.iter().any(|o| o.id == id) {
                return;
            }
            if checked {
                fields.correct.insert(id);
            } else {
                fields.correct.remove(&id);
            }
        });
    }
    fn set_poll_setting(
        &mut self,
        serial: u64,
        generation: u64,
        setting: Setting,
        value: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_fields(
            serial,
            generation,
            w,
            cx,
            |fields, limits, _, _| match setting {
                Setting::Anonymous if !limits.anonymous_only => fields.anonymous = value,
                Setting::Multiple => fields.multiple = value,
                Setting::Revoting => fields.revoting = value,
                Setting::Anonymous => {}
            },
        )
    }

    fn submit_poll_creation(
        &mut self,
        serial: u64,
        generation: u64,
        token: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(flow) = self
            .poll_creation
            .visible(serial)
            .filter(|f| f.generation == generation)
        else {
            return;
        };
        if !self.poll_creation_scope(flow.chat, cx)
            || !w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Phase::Ready(limits) = &flow.phase else {
            return;
        };
        if limits.token != token {
            return;
        }
        let Some(draft) = flow.fields.as_ref().and_then(|f| f.draft(limits, cx)) else {
            return;
        };
        let chat = flow.chat;
        if self.command(
            Command::CreatePoll {
                chat_id: chat,
                generation,
                token,
                draft,
            },
            cx,
        ) {
            self.poll_creation.flow.as_mut().unwrap().phase = Phase::Submitted {
                token,
                uncertain: None,
            };
        } else {
            // No command was accepted; this grant cannot be silently retried.
            let reason = self
                .error
                .take()
                .unwrap_or_else(|| "Poll creation is no longer available.".into());
            let _ = self.command(
                Command::CancelPollCreation {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
            self.poll_creation.flow.as_mut().unwrap().phase = Phase::Rejected(reason);
        }
        cx.notify();
    }

    fn retry_poll_creation(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self
            .poll_creation
            .visible(serial)
            .filter(|f| matches!(f.phase, Phase::Rejected(_)))
        else {
            return;
        };
        let chat = flow.chat;
        if !self.poll_creation_scope(chat, cx) || !w.has_active_dialog(cx) || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(generation) = self.poll_creation.next() else {
            return;
        };
        if self.command(
            Command::RequestPollCreation {
                chat_id: chat,
                generation,
            },
            cx,
        ) {
            let flow = self.poll_creation.flow.as_mut().unwrap();
            flow.generation = generation;
            flow.phase = Phase::Loading;
            cx.notify();
        }
    }

    pub(crate) fn poll_creation_result(
        &mut self,
        chat: i64,
        generation: u64,
        token: u64,
        outcome: PollCreationOutcome,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(flow) = self.poll_creation.flow.as_mut().filter(|f| {
            f.chat == chat
                && f.generation == generation
                && matches!(f.phase, Phase::Submitted { token: t, .. } if t == token)
        }) {
            match outcome {
                PollCreationOutcome::Sent => {
                    let dialog = flow.dialog;
                    self.poll_creation.flow = None;
                    if let Some(id) = dialog {
                        w.close_dialog_by_id(id, cx);
                    }
                }
                PollCreationOutcome::Rejected(reason) => flow.phase = Phase::Rejected(reason),
                PollCreationOutcome::Unverified(reason) => {
                    flow.phase = Phase::Submitted {
                        token,
                        uncertain: Some(reason),
                    };
                }
            }
        } else if let Some(hidden) = self
            .poll_creation
            .hidden
            .get_mut(&chat)
            .filter(|s| s.generation == generation && s.token == token)
        {
            match outcome {
                PollCreationOutcome::Sent => {
                    self.poll_creation.hidden.remove(&chat);
                }
                PollCreationOutcome::Rejected(reason) => {
                    self.poll_creation.hidden.remove(&chat);
                    self.poll_creation.notices.insert(chat, reason);
                }
                PollCreationOutcome::Unverified(reason) => hidden.uncertain = Some(reason),
            }
        } else {
            return;
        }
        cx.notify();
    }

    fn dismiss_poll_creation(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(flow) = self.poll_creation.visible(serial) else {
            return;
        };
        if flow.submitted() {
            // Closing this form cannot retract a native submission. Drop the
            // input entities, retaining only the exact unresolved chat ticket.
            let flow = self.poll_creation.flow.take().unwrap();
            if let Phase::Submitted { token, uncertain } = flow.phase {
                self.poll_creation.hidden.insert(
                    flow.chat,
                    HiddenSubmission {
                        generation: flow.generation,
                        token,
                        uncertain,
                        cancel_requested: false,
                    },
                );
            }
        } else {
            let (chat, generation) = (flow.chat, flow.generation);
            let cancel = matches!(flow.phase, Phase::Loading | Phase::Ready(_));
            self.poll_creation.flow = None;
            if cancel {
                let _ = self.command(
                    Command::CancelPollCreation {
                        chat_id: chat,
                        generation,
                    },
                    cx,
                );
            }
        }
        cx.notify();
    }
    fn close_poll_creation(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.poll_creation.visible(serial).and_then(|f| f.dialog);
        self.dismiss_poll_creation(serial, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    /// A real scope transition may still withdraw a queued submission.
    /// Ordinary modal Close merely hides the submitted ticket; it does not
    /// request withdrawal. Actor cancellation cannot retract a dispatched
    /// native send, so never unlock until the exact terminal event.
    pub(crate) fn leave_poll_creation_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // A stale visible form belongs to its reviewed destination, not
        // whatever chat happened to become active before reconciliation.
        let chat = self
            .poll_creation
            .flow
            .as_ref()
            .filter(|f| f.dialog.is_some())
            .map(|f| f.chat)
            .or(self.conversation.chat_id);
        if let Some(serial) = self
            .poll_creation
            .flow
            .as_ref()
            .filter(|f| f.dialog.is_some())
            .map(|f| f.serial)
        {
            self.close_poll_creation(serial, w, cx);
        }
        if let Some(chat) = chat
            && let Some(generation) = self
                .poll_creation
                .hidden
                .get(&chat)
                .filter(|s| !s.cancel_requested)
                .map(|s| s.generation)
            && self.command(
                Command::CancelPollCreation {
                    chat_id: chat,
                    generation,
                },
                cx,
            )
            && let Some(pending) = self
                .poll_creation
                .hidden
                .get_mut(&chat)
                .filter(|p| p.generation == generation)
        {
            pending.cancel_requested = true;
        }
    }
    pub(crate) fn reset_poll_creation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.poll_creation.flow.take().and_then(|f| f.dialog);
        self.poll_creation.hidden.clear();
        self.poll_creation.notices.clear();
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn reconcile_poll_creation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self
            .poll_creation
            .flow
            .as_ref()
            .filter(|f| f.dialog.is_some())
        else {
            return;
        };
        if self.conversation.chat_id != Some(flow.chat)
            || self.settings.visible()
            || self.scoped_history_active()
            || (Self::narrow(w) && self.show_inbox)
            || !self.workspace_ready()
        {
            self.leave_poll_creation_scope(w, cx);
            return;
        }
        if !self.poll_creation_scope(flow.chat, cx)
            && matches!(flow.phase, Phase::Loading | Phase::Ready(_))
        {
            let (chat, generation) = (flow.chat, flow.generation);
            let _ = self.command(
                Command::CancelPollCreation {
                    chat_id: chat,
                    generation,
                },
                cx,
            );
            self.poll_creation.flow.as_mut().unwrap().phase =
                Phase::Rejected("Poll creation is no longer available in this chat.".into());
            cx.notify();
        }
    }
    pub(crate) fn poll_creation_status(&self, chat: i64) -> Option<(String, bool)> {
        if let Some(pending) = self.poll_creation.hidden.get(&chat) {
            return Some(match &pending.uncertain {
                Some(reason) => (
                    format!(
                        "Poll delivery not confirmed. {reason} Do not resend until Telegram confirms."
                    ),
                    true,
                ),
                None => ("Waiting for Telegram to confirm the poll…".into(), false),
            });
        }
        self.poll_creation
            .notices
            .get(&chat)
            .map(|msg| (msg.clone(), true))
    }
}

fn validation_hint(value: &str, limit: usize) -> Option<&'static str> {
    if value.is_empty() {
        None
    } else if value.chars().count() > limit {
        Some("Too many characters.")
    } else if value != value.trim() {
        Some("Remove spaces at the beginning or end.")
    } else if value.chars().any(char::is_control) {
        Some("Use a single line without control characters.")
    } else {
        None
    }
}

// Kit's generic dialog normally maps propagated Input Enter to Confirm.
// Here only the explicit footer action submits. A platform IME sees Enter
// first; if the field still has marked text when the action reaches this
// wrapper, commit that preedit without dispatching a dialog confirmation.
fn review_input(
    field: &Field,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    editable: bool,
) -> impl IntoElement {
    let input = field.input.clone();
    div()
        .w_full()
        .min_w_0()
        .on_action(move |_: &gpui_kit::component::input::Enter, w, cx| {
            if input.read(cx).focus_handle(cx).is_focused(w) && input.read(cx).is_composing() {
                input.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(
            Input::new(&field.input)
                .id(id)
                .aria_label(label)
                .readonly(!editable),
        )
}

// Like the question fields, plain Enter must never confirm the creator.
// The optional explanation allows at most two deliberate Shift+Enter breaks.
fn quiz_explanation(input: &Entity<TextareaState>, editable: bool) -> impl IntoElement {
    let editor = input.clone();
    div()
        .id("quiz-explanation")
        .test_support()
        .w_full()
        .min_w_0()
        .on_action(move |action: &gpui_kit::component::input::Enter, w, cx| {
            if action.shift {
                cx.propagate();
                return;
            }
            if editor.read(cx).focus_handle(cx).is_focused(w) && editor.read(cx).is_composing() {
                editor.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(
            Textarea::new(input)
                .aria_label("Quiz explanation. Optional, Shift Enter for a new line.")
                .readonly(!editable),
        )
}

struct CreationPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for CreationPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep the native footer fixed and preserve input hit targets. Short
        // windows spend less vertical space on inter-section decoration.
        let compact = window.viewport_size().height < px(720.);
        let base = v_flex().min_w_0().gap_4().when(compact, |v| v.gap_2());
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let Some(flow) = app.poll_creation.visible(self.serial) else {
            return base;
        };
        let serial = self.serial;
        let generation = flow.generation;
        let base = base.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "In {}",
                    app.inbox
                        .read(cx)
                        .delegate()
                        .title(flow.chat)
                        .unwrap_or("this chat")
                )),
        );
        let (editable, limits) = match &flow.phase {
            Phase::Ready(l) => (app.poll_creation_scope(flow.chat, cx), Some(l)),
            _ => (false, None),
        };
        let mut content = base;
        if let Some(fields) = &flow.fields {
            let weak = owner.downgrade();
            content = content.child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .child(div().text_sm().font_semibold().child("Poll type"))
                    .child(
                        RadioGroup::horizontal("poll-type")
                            .gap_4()
                            .selected_index(Some(if fields.quiz { 1 } else { 0 }))
                            .disabled(!editable)
                            .on_change(move |ix, w, cx| {
                                if *ix <= 1 {
                                    let _ = weak.update(cx, |v, cx| {
                                        v.set_quiz_mode(serial, generation, *ix == 1, w, cx)
                                    });
                                }
                            })
                            .child(Radio::new("poll-type-regular").label("Regular"))
                            .child(Radio::new("poll-type-quiz").label("Quiz")),
                    ),
            );
            let question = fields.question.input.read(cx).value();
            let q_hint = validation_hint(question.as_ref(), QUESTION_LIMIT);
            content = content.child(
                v_flex()
                    .gap_2()
                    .when(compact, |v| v.gap_1())
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().font_semibold().child("Question"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{}/{}",
                                        question.chars().count(),
                                        QUESTION_LIMIT
                                    )),
                            ),
                    )
                    .child(review_input(
                        &fields.question,
                        "poll-create-question",
                        "Poll question",
                        editable,
                    ))
                    .when_some(q_hint, |v, hint| {
                        v.child(div().text_xs().text_color(cx.theme().danger).child(hint))
                    }),
            );
            let count = fields.options.len();
            let mut options = v_flex().gap_2().when(compact, |v| v.gap_1()).child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_semibold().child("Answers"))
                    .when_some(limits, |row, l| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{count}/{}", l.max_options)),
                        )
                    }),
            );
            if fields.quiz {
                options = options.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Mark every correct answer."),
                );
            }
            for (index, field) in fields.options.iter().enumerate() {
                let id = field.id;
                let weak = owner.downgrade();
                let correct_owner = owner.downgrade();
                let value = field.input.read(cx).value();
                let hint = validation_hint(value.as_ref(), OPTION_LIMIT);
                options = options.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(if fields.quiz {
                                    Checkbox::new(("quiz-correct", id))
                                        .checked(fields.correct.contains(&id))
                                        .disabled(!editable)
                                        .accessibility_label(format!(
                                            "Mark answer {} correct",
                                            index + 1
                                        ))
                                        .on_click(move |checked, w, cx| {
                                            let _ = correct_owner.update(cx, |v, cx| {
                                                v.set_correct_option(
                                                    serial, generation, id, *checked, w, cx,
                                                )
                                            });
                                        })
                                        .into_any_element()
                                } else {
                                    div()
                                        .w_4()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("{}", index + 1))
                                        .into_any_element()
                                })
                                .child(div().flex_1().min_w_0().child(review_input(
                                    field,
                                    ("poll-create-option", id),
                                    format!("Answer {}", index + 1),
                                    editable,
                                )))
                                .when(count > 1, |row| {
                                    row.child(
                                        Button::new(("poll-remove-option", id))
                                            .small()
                                            .ghost()
                                            .icon(gpui_kit::assets::IconName::X)
                                            .accessibility_label(format!(
                                                "Remove answer {}",
                                                index + 1
                                            ))
                                            .tooltip("Remove answer")
                                            .disabled(!editable)
                                            .on_click(move |_, w, cx| {
                                                let _ = weak.update(cx, |v, cx| {
                                                    v.remove_poll_option(
                                                        serial, generation, id, w, cx,
                                                    )
                                                });
                                            }),
                                    )
                                }),
                        )
                        .when_some(hint, |v, hint| {
                            v.child(
                                div()
                                    .pl_6()
                                    .text_xs()
                                    .text_color(cx.theme().danger)
                                    .child(hint),
                            )
                        }),
                );
            }
            if let Some(limits) = limits {
                let weak = owner.downgrade();
                options = options
                    .child(
                        Button::new("poll-add-option")
                            .ghost()
                            .small()
                            .icon(gpui_kit::assets::IconName::Plus)
                            .label("Add answer")
                            .disabled(!editable || count >= limits.max_options)
                            .on_click(move |_, w, cx| {
                                let _ = weak.update(cx, |v, cx| {
                                    v.add_poll_option(serial, generation, w, cx)
                                });
                            }),
                    )
                    .when(count > limits.max_options, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child("Remove extra answers to meet the current limit."),
                        )
                    });
            }
            content = content.child(options);
            if fields.quiz {
                let explanation = fields.explanation.read(cx).value();
                let hint=(!explanation.is_empty() && !explanation_valid(explanation.as_ref()))
                    .then_some("Use up to 200 characters and two line breaks, without leading/trailing whitespace or other control characters.");
                content=content.child(v_flex().gap_2().when(compact, |v|v.gap_1())
                    .child(h_flex().justify_between().items_center()
                        .child(div().text_sm().font_semibold().child("Explanation (optional)"))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground)
                            .child(format!("{}/{}",explanation.chars().count(),EXPLANATION_LIMIT))))
                    .child(quiz_explanation(&fields.explanation,editable))
                    .when_some(hint,|v,h|v.child(div().text_xs().text_color(cx.theme().danger).child(h)))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground)
                        .child("Shown after Telegram discloses quiz results. Shift+Enter for a new line.")));
            }
            let mut settings = v_flex()
                .gap_3()
                .when(compact, |v| v.gap_1())
                .pt_2()
                .when(compact, |v| v.pt_1())
                .border_t_1()
                .border_color(cx.theme().border)
                .child(div().text_sm().font_semibold().child("Voting"));
            if fields.anonymous_required {
                settings = settings.child(
                    div()
                        .text_sm()
                        .child("Anonymous voting is required in this chat."),
                );
            } else {
                let weak = owner.downgrade();
                settings = settings
                    .child(
                        Checkbox::new("poll-anonymous")
                            .checked(fields.anonymous)
                            .disabled(!editable)
                            .label("Anonymous voting")
                            .on_click(move |checked, w, cx| {
                                let _ = weak.update(cx, |v, cx| {
                                    v.set_poll_setting(
                                        serial,
                                        generation,
                                        Setting::Anonymous,
                                        *checked,
                                        w,
                                        cx,
                                    )
                                });
                            }),
                    )
                    .when(!fields.anonymous, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("People in this chat can see who voted for each answer."),
                        )
                    });
            }
            let weak = owner.downgrade();
            settings = settings.child(
                Checkbox::new("poll-multiple")
                    .checked(fields.multiple)
                    .disabled(!editable)
                    .label("Allow multiple answers")
                    .on_click(move |checked, w, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            v.set_poll_setting(
                                serial,
                                generation,
                                Setting::Multiple,
                                *checked,
                                w,
                                cx,
                            )
                        });
                    }),
            );
            let weak = owner.downgrade();
            settings = settings.child(
                Checkbox::new("poll-revoting")
                    .checked(fields.revoting)
                    .disabled(!editable)
                    .label("Allow voters to change their answers")
                    .on_click(move |checked, w, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            v.set_poll_setting(
                                serial,
                                generation,
                                Setting::Revoting,
                                *checked,
                                w,
                                cx,
                            )
                        });
                    }),
            );
            content = content.child(settings);
        }
        match &flow.phase {
            Phase::Loading => content.child(
                div()
                    .id("poll-create-loading")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Checking poll permissions…"),
            ),
            Phase::Ready(_) => content,
            Phase::Rejected(reason) => content
                .child(
                    div()
                        .id("poll-create-error")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(reason.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Check permissions again before reviewing and sending."),
                ),
            Phase::Submitted { uncertain, .. } => content
                .child(
                    div()
                        .id("poll-create-pending")
                        .test_support()
                        .text_sm()
                        .text_color(if uncertain.is_some() {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(
                            uncertain
                                .as_ref()
                                .map(|reason| format!("Delivery not confirmed. {reason}"))
                                .unwrap_or_else(|| {
                                    "Waiting for Telegram to confirm the poll…".into()
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Closing this form does not cancel a submitted poll."),
                ),
        }
    }
}

struct CreationFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _subscription: Subscription,
}
impl Render for CreationFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().gap_2().justify_end();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        let serial = self.serial;
        let Some(flow) = app.poll_creation.visible(serial) else {
            return base;
        };
        let weak = owner.downgrade();
        let base = base.child(
            Button::new("poll-create-cancel")
                .ghost()
                .label(if flow.submitted() { "Close" } else { "Cancel" })
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_poll_creation(serial, w, cx));
                }),
        );
        match &flow.phase {
            Phase::Ready(limits) => {
                let generation = flow.generation;
                let token = limits.token;
                let valid = app.poll_creation_scope(flow.chat, cx)
                    && flow
                        .fields
                        .as_ref()
                        .and_then(|f| f.draft(limits, cx))
                        .is_some();
                let weak = owner.downgrade();
                base.child(
                    Button::new("poll-create-submit")
                        .primary()
                        .label(if flow.fields.as_ref().is_some_and(|f| f.quiz) {
                            "Create quiz"
                        } else {
                            "Create poll"
                        })
                        .disabled(!valid)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| {
                                v.submit_poll_creation(serial, generation, token, w, cx)
                            });
                        }),
                )
            }
            Phase::Rejected(_) => {
                let weak = owner.downgrade();
                base.child(
                    Button::new("poll-create-retry")
                        .label("Check again")
                        .disabled(!app.poll_creation_scope(flow.chat, cx))
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| v.retry_poll_creation(serial, w, cx));
                        }),
                )
            }
            _ => base,
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
impl Desktop {
    pub(crate) fn quiz_explanation_fixture(&self) -> Option<Entity<TextareaState>> {
        Some(
            self.poll_creation
                .flow
                .as_ref()?
                .fields
                .as_ref()?
                .explanation
                .clone(),
        )
    }
    pub(crate) fn quiz_mode_fixture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.poll_creation.flow.as_ref() {
            self.set_quiz_mode(f.serial, f.generation, true, w, cx);
        }
    }
    pub(crate) fn quiz_correct_fixture(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.poll_creation.flow.as_ref() {
            self.set_correct_option(f.serial, f.generation, id, true, w, cx);
        }
    }
    /// Fixture-only access to the actual input entity for IME and renderer tests.
    pub(crate) fn poll_creation_input(&self, id: u64) -> Option<Entity<InputState>> {
        let fields = self.poll_creation.flow.as_ref()?.fields.as_ref()?;
        if id == 0 {
            Some(fields.question.input.clone())
        } else {
            Some(fields.options.iter().find(|o| o.id == id)?.input.clone())
        }
    }
}
