//! A small inline poll component. Draft selections are local; the displayed
//! chosen options, votes, percentages, and quiz answers always come from TDLib.
use crate::{desktop::Desktop, message_actions::Target};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        progress::Progress,
        radio::{Radio, RadioGroup},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::{HashMap, HashSet};
use telegram_core::{Command, Message, Poll, PollOption};

#[derive(Clone, PartialEq, Eq)]
struct Ticket {
    id: String,
    revision: u64,
}
impl Ticket {
    fn of(p: &Poll) -> Self {
        Self {
            id: p.id.clone(),
            revision: p.revision,
        }
    }
    fn matches(&self, p: &Poll) -> bool {
        self.revision == p.revision && self.id == p.id
    }
}
struct Draft {
    ticket: Ticket,
    selected: HashSet<String>,
}
struct Submission {
    ticket: Ticket,
    acknowledged: bool,
    observed: bool,
    observed_pending: bool,
}
#[derive(Default)]
pub(crate) struct PollTools {
    drafts: HashMap<Target, Draft>,
    pending: HashMap<Target, Submission>,
    errors: HashMap<Target, (Ticket, String)>,
}
fn chosen(p: &Poll) -> HashSet<String> {
    p.options
        .iter()
        .filter(|o| o.is_chosen == Some(true))
        .map(|o| o.id.clone())
        .collect()
}
fn actionable(p: &Poll) -> bool {
    p.revision != 0 && !p.is_closed
}
impl PollTools {
    pub(crate) fn switch_busy(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn blocks_typing(&self, chat: i64) -> bool {
        self.drafts.keys().any(|t| t.chat == chat) || self.pending.keys().any(|t| t.chat == chat)
    }
    fn draft(&self, target: Target, p: &Poll) -> Option<&Draft> {
        self.drafts.get(&target).filter(|d| d.ticket.matches(p))
    }
    pub(crate) fn busy(&self, t: Target, p: &Poll) -> bool {
        p.pending || self.pending.get(&t).is_some_and(|s| s.ticket.id == p.id)
    }
    fn error(&self, t: Target, p: &Poll) -> Option<&str> {
        self.errors
            .get(&t)
            .filter(|(ticket, _)| ticket.matches(p))
            .map(|(_, msg)| msg.as_str())
    }
    pub(crate) fn observe(&mut self, m: &Message) {
        let t = Target::of(m);
        let Some(p) = &m.poll else {
            self.drafts.remove(&t);
            self.errors.remove(&t);
            self.pending.remove(&t);
            return;
        };
        if self.pending.get(&t).is_some_and(|s| s.ticket.id != p.id) {
            self.pending.remove(&t);
        }
        let submitting = self.pending.contains_key(&t);
        if let Some(s) = self.pending.get_mut(&t) {
            // Committed revisions change for actual choice/permission/source
            // updates, not merely another voter's counter.
            if p.pending {
                s.observed_pending = true;
            }
            if !p.pending && (s.ticket.revision != p.revision || s.observed_pending) {
                s.observed = true;
            }
            if s.observed && s.acknowledged {
                self.pending.remove(&t);
            }
        }
        if self
            .errors
            .get(&t)
            .is_some_and(|(ticket, _)| !ticket.matches(p))
        {
            self.errors.remove(&t);
        }
        if self
            .drafts
            .get(&t)
            .is_some_and(|d| !d.ticket.matches(p) || !actionable(p))
        {
            self.drafts.remove(&t);
            if !submitting && actionable(p) && (p.can_vote || p.can_change) {
                self.errors.insert(
                    t,
                    (
                        Ticket::of(p),
                        "The poll changed. Select your answers again.".into(),
                    ),
                );
            }
        }
    }
    pub(crate) fn observe_page(&mut self, chat: i64, messages: &[Message], replace: bool) {
        if replace {
            let identities: HashSet<_> = messages
                .iter()
                .filter(|m| m.chat_id == chat)
                .map(|m| m.id)
                .collect();
            self.drafts
                .retain(|t, _| t.chat != chat || identities.contains(&t.message));
            self.errors
                .retain(|t, _| t.chat != chat || identities.contains(&t.message));
            self.pending
                .retain(|t, _| t.chat != chat || identities.contains(&t.message));
        }
        for m in messages {
            self.observe(m);
        }
    }
}
impl Desktop {
    fn refresh_poll_row(&self, t: Target, cx: &mut Context<Self>) {
        if self.conversation.chat_id == Some(t.chat)
            && let Some(row) = self
                .conversation
                .messages
                .iter()
                .position(|m| m.id == t.message)
        {
            self.history.update(cx, |state, cx| {
                state.remeasure_items(row..row + 1, cx);
            });
        }
        cx.notify();
    }

    /// Clear only the unsubmitted selection when leaving the ordinary chat
    /// scope. Submitted votes continue reconciling by their exact message.
    pub(crate) fn clear_poll_drafts(&mut self, cx: &mut Context<Self>) {
        let drafts = std::mem::take(&mut self.polls.drafts);
        for (target, _) in drafts {
            self.refresh_poll_row(target, cx);
        }
    }

    fn poll_current(
        &self,
        t: Target,
        ticket: &Ticket,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<&Poll> {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.scoped_history_active()
            || self.forwarding.active()
            || self.reactions.active()
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return None;
        }
        self.target_message(t)
            .and_then(|m| m.poll.as_ref())
            .filter(|p| ticket.matches(p) && actionable(p) && !self.poll_stop.busy(p))
    }
    fn edit_poll_vote(
        &mut self,
        t: Target,
        ticket: &Ticket,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.poll_current(t, ticket, w, cx) else {
            return;
        };
        if !p.can_change || self.polls.busy(t, p) {
            return;
        }
        let selected = chosen(p);
        self.polls.drafts.insert(
            t,
            Draft {
                ticket: ticket.clone(),
                selected,
            },
        );
        self.polls.errors.remove(&t);
        self.refresh_poll_row(t, cx);
    }
    fn cancel_poll_draft(
        &mut self,
        t: Target,
        ticket: &Ticket,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.poll_current(t, ticket, w, cx) else {
            return;
        };
        if self.polls.busy(t, p) || self.polls.draft(t, p).is_none() {
            return;
        }
        self.polls.drafts.remove(&t);
        self.polls.errors.remove(&t);
        self.refresh_poll_row(t, cx);
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn select_poll_visual_fixture(
        &mut self,
        t: Target,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ticket) = self
            .target_message(t)
            .and_then(|m| m.poll.as_ref())
            .map(Ticket::of)
        {
            self.select_poll_option(t, &ticket, id, true, w, cx);
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn submit_poll_fixture(
        &mut self,
        t: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ticket) = self
            .target_message(t)
            .and_then(|m| m.poll.as_ref())
            .map(Ticket::of)
        {
            self.submit_poll(t, &ticket, false, w, cx);
        }
    }

    fn select_poll_option(
        &mut self,
        t: Target,
        ticket: &Ticket,
        id: &str,
        checked: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.poll_current(t, ticket, w, cx) else {
            return;
        };
        if self.polls.busy(t, p)
            || !(p.can_vote || p.can_change && self.polls.draft(t, p).is_some())
            || !p.options.iter().any(|o| o.id == id)
        {
            return;
        }
        let multiple = p.allows_multiple_answers;
        let draft = self.polls.drafts.entry(t).or_insert_with(|| Draft {
            ticket: ticket.clone(),
            selected: HashSet::new(),
        });
        if draft.ticket != *ticket {
            return;
        }
        if multiple {
            if checked {
                draft.selected.insert(id.to_owned());
            } else {
                draft.selected.remove(id);
            }
        } else if checked {
            draft.selected.clear();
            draft.selected.insert(id.to_owned());
        }
        self.polls.errors.remove(&t);
        self.refresh_poll_row(t, cx);
    }
    fn submit_poll(
        &mut self,
        t: Target,
        ticket: &Ticket,
        retract: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.poll_current(t, ticket, w, cx) else {
            return;
        };
        if self.polls.busy(t, p) {
            return;
        }
        let option_ids = if retract {
            if !p.can_retract || chosen(p).is_empty() {
                return;
            }
            Vec::new()
        } else {
            let Some(d) = self.polls.draft(t, p) else {
                return;
            };
            if !(p.can_vote || p.can_change)
                || d.selected.is_empty()
                || (!p.allows_multiple_answers && d.selected.len() != 1)
                || chosen(p) == d.selected
            {
                return;
            }
            let ids: Vec<_> = p
                .options
                .iter()
                .filter(|o| d.selected.contains(&o.id))
                .map(|o| o.id.clone())
                .collect();
            if ids.len() != d.selected.len() {
                return;
            }
            ids
        };
        let command = Command::SubmitPollVote {
            chat_id: t.chat,
            message_id: t.message,
            poll_id: ticket.id.clone(),
            revision: ticket.revision,
            option_ids,
        };
        if self.command(command, cx) {
            self.polls.pending.insert(
                t,
                Submission {
                    ticket: ticket.clone(),
                    acknowledged: false,
                    observed: false,
                    observed_pending: false,
                },
            );
            self.polls.errors.remove(&t);
        } else if let Some(reason) = self.error.take() {
            self.polls.errors.insert(t, (ticket.clone(), reason));
        }
        self.refresh_poll_row(t, cx);
    }
    pub(crate) fn poll_vote_result(
        &mut self,
        t: Target,
        poll_id: String,
        revision: u64,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let ticket = Ticket {
            id: poll_id,
            revision,
        };
        let Some(s) = self
            .polls
            .pending
            .get_mut(&t)
            .filter(|s| s.ticket == ticket)
        else {
            return;
        };
        match result {
            Ok(()) => {
                s.acknowledged = true;
                if s.observed {
                    self.polls.pending.remove(&t);
                }
            }
            Err(reason) => {
                self.polls.pending.remove(&t);
                self.polls.errors.insert(t, (ticket, reason));
            }
        }
        self.refresh_poll_row(t, cx);
    }
}

fn option_detail(p: &Poll, o: &PollOption, t: Target, cx: &App) -> AnyElement {
    let percentage = o.vote_percentage.filter(|n| *n <= 100);
    let result = if p.can_see_results {
        let mut parts = Vec::new();
        if let Some(n) = percentage {
            parts.push(format!("{n}%"));
        }
        if let Some(n) = o.voter_count {
            parts.push(format!("{n} {}", if n == 1 { "vote" } else { "votes" }));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    } else {
        None
    };
    let mut status = Vec::new();
    if o.is_chosen == Some(true) {
        status.push("Your vote");
    }
    if p.is_quiz && p.can_see_results {
        if o.is_correct == Some(true) {
            status.push("Correct answer");
        } else if o.is_correct == Some(false) && o.is_chosen == Some(true) {
            status.push("Incorrect answer");
        }
    }
    v_flex()
        .min_w_0()
        .w_full()
        .gap_1()
        .child(
            h_flex()
                .min_w_0()
                .gap_2()
                .items_start()
                .child(div().flex_1().min_w_0().text_sm().child(o.text.clone()))
                .when_some(result, |row, result| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(result),
                    )
                }),
        )
        .when(!status.is_empty(), |v| {
            v.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().primary)
                    .child(status.join(" · ")),
            )
        })
        .when_some(percentage.filter(|_| p.can_see_results), |v, n| {
            v.child(
                Progress::new(format!("poll-result-{}-{}", t.message, o.id))
                    .xsmall()
                    .color(if o.is_chosen == Some(true) {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground.opacity(0.65)
                    })
                    .value(n.into())
                    .accessibility_label(format!("{}: {} percent", o.text, n)),
            )
        })
        .into_any_element()
}

pub(crate) fn poll_card(
    m: &Message,
    p: &Poll,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> AnyElement {
    let t = Target::of(m);
    let ticket = Ticket::of(p);
    let app = owner.upgrade();
    let tools = app.as_ref().map(|a| &a.read(cx).polls);
    let draft = tools.and_then(|tools| tools.draft(t, p));
    let stop_status = app.as_ref().and_then(|a| a.read(cx).poll_stop.status(p));
    let stop_error = app.as_ref().and_then(|a| a.read(cx).poll_stop.error(t, p));
    let blocked = tools.is_some_and(|tools| tools.busy(t, p)) || p.pending || stop_status.is_some();
    let editor = actionable(p) && (p.can_vote || p.can_change && draft.is_some());
    let selected = draft.map(|d| d.selected.clone()).unwrap_or_default();
    let mut meta = vec![
        if p.is_quiz { "Quiz" } else { "Poll" },
        if p.is_anonymous {
            "Anonymous"
        } else {
            "Non-anonymous"
        },
    ];
    if p.is_closed {
        meta.push("Closed");
    }
    if editor && p.allows_multiple_answers {
        meta.push("Choose several");
    }
    let base = v_flex()
        .min_w_0()
        .w(rems(22.))
        .max_w_full()
        .gap_2()
        .child(
            div()
                .id(("poll-question", m.id as u64))
                .test_support()
                .role(Role::Label)
                .aria_value(p.question.clone())
                .test_text(p.question.clone())
                .text_sm()
                .font_semibold()
                .child(p.question.clone()),
        )
        .when_some(
            p.description.clone().filter(|d| !d.is_empty()),
            |v, text| v.child(div().text_sm().child(text)),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(meta.join(" · ")),
        );
    let options = if editor {
        if p.allows_multiple_answers {
            v_flex()
                .gap_3()
                .children(p.options.iter().map(|o| {
                    let id = o.id.clone();
                    let proof = ticket.clone();
                    let weak = owner.clone();
                    Checkbox::new(format!("poll-option-{}-{id}", t.message))
                        .checked(selected.contains(&id))
                        .disabled(blocked)
                        .accessibility_label(o.text.clone())
                        .on_click(move |checked, w, cx| {
                            let _ = weak.update(cx, |app, cx| {
                                app.select_poll_option(t, &proof, &id, *checked, w, cx)
                            });
                        })
                        .child(option_detail(p, o, t, cx))
                }))
                .into_any_element()
        } else {
            let available: Vec<_> = p.options.iter().map(|o| o.id.clone()).collect();
            let proof = ticket.clone();
            let weak = owner.clone();
            RadioGroup::vertical(("poll-radio", t.message as u64))
                .gap_3()
                .selected_index(p.options.iter().position(|o| selected.contains(&o.id)))
                .disabled(blocked)
                .on_change(move |ix, w, cx| {
                    if let Some(id) = available.get(*ix) {
                        let _ = weak.update(cx, |app, cx| {
                            app.select_poll_option(t, &proof, id, true, w, cx)
                        });
                    }
                })
                .children(p.options.iter().map(|o| {
                    Radio::new(format!("poll-option-{}-{}", t.message, o.id))
                        .accessibility_label(o.text.clone())
                        .child(option_detail(p, o, t, cx))
                }))
                .into_any_element()
        }
    } else {
        v_flex()
            .gap_3()
            .children(p.options.iter().map(|o| option_detail(p, o, t, cx)))
            .into_any_element()
    };
    let valid = !selected.is_empty()
        && selected != chosen(p)
        && (if p.allows_multiple_answers {
            selected.len() <= p.options.len()
        } else {
            selected.len() == 1
        });
    let vote = owner.clone();
    let vote_ticket = ticket.clone();
    let edit = owner.clone();
    let edit_ticket = ticket.clone();
    let cancel = owner.clone();
    let cancel_ticket = ticket.clone();
    let withdraw = owner.clone();
    let withdraw_ticket = ticket;
    base.child(options)
        .when_some(
            p.explanation
                .clone()
                .filter(|s| p.is_quiz && p.can_see_results && !s.is_empty()),
            |v, msg| {
                v.child(
                    div()
                        .id(("poll-explanation", m.id as u64))
                        .test_support()
                        .text_sm()
                        .test_text(msg.clone())
                        .child(msg),
                )
            },
        )
        .when_some(p.total_voter_count, |v, n| {
            v.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{n} {}", if n == 1 { "voter" } else { "voters" })),
            )
        })
        .when_some(
            crate::poll_voter_ui::action(m, p, owner, cx),
            |v, action| v.child(action),
        )
        .when_some(
            p.restriction.clone().filter(|s| !s.is_empty()),
            |v, text| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
            },
        )
        .when_some(tools.and_then(|tools| tools.error(t, p)), |v, text| {
            v.child(
                div()
                    .id(("poll-error", m.id as u64))
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(text.to_owned()),
            )
        })
        .when_some(stop_error, |v, text| {
            v.child(
                div()
                    .id(("poll-stop-error", m.id as u64))
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(text.to_owned()),
            )
        })
        .when(
            !p.is_closed
                && !blocked
                && !p.can_vote
                && !p.can_change
                && !p.can_retract
                && chosen(p).is_empty()
                && p.restriction.is_none(),
            |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Voting is unavailable."),
                )
            },
        )
        .when(blocked, |v| {
            v.child(
                div()
                    .id(("poll-pending", m.id as u64))
                    .test_support()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(stop_status.unwrap_or_else(|| "Waiting for Telegram…".into())),
            )
        })
        .when(editor, |v| {
            v.child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .flex_wrap()
                    .when(draft.is_some(), |row| {
                        row.child(
                            Button::new(("poll-cancel-draft", m.id as u64))
                                .ghost()
                                .small()
                                .label("Cancel")
                                .disabled(blocked)
                                .on_click(move |_, w, cx| {
                                    let _ = cancel.update(cx, |app, cx| {
                                        app.cancel_poll_draft(t, &cancel_ticket, w, cx)
                                    });
                                }),
                        )
                    })
                    .child(
                        Button::new(("poll-vote", m.id as u64))
                            .small()
                            .primary()
                            .label(if p.can_change { "Update vote" } else { "Vote" })
                            .disabled(!valid || blocked)
                            .on_click(move |_, w, cx| {
                                let _ = vote.update(cx, |app, cx| {
                                    app.submit_poll(t, &vote_ticket, false, w, cx)
                                });
                            }),
                    ),
            )
        })
        .when(
            !editor && actionable(p) && (p.can_change || p.can_retract),
            |v| {
                v.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .justify_end()
                        .when(p.can_retract, |row| {
                            row.child(
                                Button::new(("poll-retract", m.id as u64))
                                    .ghost()
                                    .small()
                                    .label("Retract vote")
                                    .disabled(blocked)
                                    .on_click(move |_, w, cx| {
                                        let _ = withdraw.update(cx, |app, cx| {
                                            app.submit_poll(t, &withdraw_ticket, true, w, cx)
                                        });
                                    }),
                            )
                        })
                        .when(p.can_change, |row| {
                            row.child(
                                Button::new(("poll-change", m.id as u64))
                                    .small()
                                    .label("Change vote")
                                    .disabled(blocked)
                                    .on_click(move |_, w, cx| {
                                        let _ = edit.update(cx, |app, cx| {
                                            app.edit_poll_vote(t, &edit_ticket, w, cx)
                                        });
                                    }),
                            )
                        }),
                )
            },
        )
        .into_any_element()
}
