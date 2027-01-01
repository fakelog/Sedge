//! A focused dialog from a non-anonymous poll card. Shows only one explicit
//! native page for one chosen answer. Closing or changing answers revokes its
//! lease before any queued native request can publish voter names.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{button::*, dialog::DialogId, scroll::ScrollableElement as _, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command, Message, Poll,
    poll_voters::{Command as C, Event as E, Page, Permit, Target},
};
#[derive(Default)]
pub(crate) struct VoterUi {
    seq: u64,
    flow: Option<Flow>,
}
struct Flow {
    target: Target,
    serial: u64,
    session: u64,
    dialog: Option<DialogId>,
    option: Option<Answer>,
}
struct Answer {
    id: String,
    generation: u64,
    permit: Permit,
    phase: Phase,
}
impl Drop for Answer {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
enum Phase {
    Loading { offset: u32 },
    Page(Page),
    Unavailable(String),
}
impl VoterUi {
    pub(crate) fn active(&self) -> bool {
        self.flow.is_some()
    }
    fn next(&mut self) -> Option<u64> {
        self.seq = self.seq.checked_add(1)?;
        Some(self.seq)
    }
}
impl Desktop {
    fn voter_poll(&self, t: &Target) -> Option<&Poll> {
        (self.workspace_ready()
            && self.conversation.chat_id == Some(t.chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.discovery.global_scope().is_none()
            && !self.quote_ui.busy()
            && !self.text_delivery.switch_busy()
            && !self.poll_stop.switch_busy()
            && !self.poll_creation.switch_busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.group_info.active()
            && !self.member_overview.active()
            && !self.read_date_lookup_active()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.attachments.active_transfers()
            && !self.voice_recorder.active_work()
            && !self.cache_busy()
            && !self.contact_cards.active_work()
            && !self.locations.busy())
        .then(|| {
            self.conversation
                .messages
                .iter()
                .find(|m| m.chat_id == t.chat && m.id == t.message)
                .and_then(|m| m.poll.as_ref())
        })
        .flatten()
        .filter(|p| {
            p.id == t.poll
                && p.revision == t.revision
                && p.revision != 0
                && p.can_get_voters
                && p.can_see_results
                && !p.is_anonymous
                && !p.pending
        })
    }
    fn voter_foreground(&self, serial: u64, w: &mut Window, cx: &mut App) -> bool {
        self.poll_voters_ui.flow.as_ref().is_some_and(|f| {
            f.serial == serial
                && f.session == self.session_id()
                && f.dialog.is_some()
                && self.voter_poll(&f.target).is_some()
        }) && w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && (!Self::narrow(w) || !self.show_inbox)
    }
    fn open_voters(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        if self.poll_voters_ui.active()
            || self.voter_poll(&target).is_none()
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(serial) = self.poll_voters_ui.next() else {
            return;
        };
        self.stop_outgoing_typing();
        self.poll_voters_ui.flow = Some(Flow {
            target,
            serial,
            session: self.session_id(),
            dialog: None,
            option: None,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let updates = cx.observe(&owner, |_, _, cx| cx.notify());
            Panel {
                owner: owner.downgrade(),
                serial,
                _updates: updates,
            }
        });
        let weak = cx.weak_entity();
        let id = w.open_dialog(cx, move |d, _, _| {
            let weak = weak.clone();
            d.title("Poll voters")
                .width(px(420.))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |ui, cx| ui.close_voters(serial, cx));
                })
                .child(panel.clone())
        });
        self.poll_voters_ui.flow.as_mut().unwrap().dialog = Some(id);
        cx.notify();
    }
    fn close_voter_answer(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self
            .poll_voters_ui
            .flow
            .as_mut()
            .and_then(|f| f.option.take())
        {
            let g = a.generation;
            drop(a);
            let _ = self.command(Command::PollVoters(C::Close { generation: g }), cx);
        }
    }
    fn close_voters(&mut self, serial: u64, cx: &mut Context<Self>) {
        if self
            .poll_voters_ui
            .flow
            .as_ref()
            .is_some_and(|f| f.serial == serial)
        {
            self.close_voter_answer(cx);
            self.poll_voters_ui.flow = None;
            cx.notify();
        }
    }
    pub(crate) fn leave_poll_voters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((serial, d)) = self
            .poll_voters_ui
            .flow
            .as_ref()
            .map(|f| (f.serial, f.dialog))
        {
            self.close_voters(serial, cx);
            if let Some(d) = d {
                w.close_dialog_by_id(d, cx);
            }
        }
    }
    pub(crate) fn reconcile_poll_voters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .poll_voters_ui
            .flow
            .as_ref()
            .is_some_and(|f| !self.voter_foreground(f.serial, w, cx))
        {
            self.leave_poll_voters(w, cx);
        }
    }
    fn choose_voters(
        &mut self,
        serial: u64,
        option: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.voter_foreground(serial, w, cx) {
            return;
        }
        let f = self.poll_voters_ui.flow.as_ref().unwrap();
        if f.option.is_some()
            || !self
                .voter_poll(&f.target)
                .is_some_and(|p| p.options.iter().any(|o| o.id == option))
        {
            return;
        }
        let target = f.target.clone();
        let Some(generation) = self.poll_voters_ui.next() else {
            return;
        };
        let permit = Permit::new(generation);
        if self.command(
            Command::PollVoters(C::Open {
                target,
                option: option.clone(),
                generation,
                permit: permit.clone(),
            }),
            cx,
        ) {
            self.poll_voters_ui.flow.as_mut().unwrap().option = Some(Answer {
                id: option,
                generation,
                permit,
                phase: Phase::Loading { offset: 0 },
            });
            cx.notify();
        } else {
            permit.revoke();
        }
    }
    fn more_voters(&mut self, serial: u64, offset: u32, w: &mut Window, cx: &mut Context<Self>) {
        if !self.voter_foreground(serial, w, cx) {
            return;
        }
        let Some(a) = self
            .poll_voters_ui
            .flow
            .as_ref()
            .and_then(|f| f.option.as_ref())
            .filter(|a| {
                a.permit.active() && matches!(&a.phase,Phase::Page(p) if p.next==Some(offset))
            })
        else {
            return;
        };
        let generation = a.generation;
        let permit = a.permit.clone();
        if self.command(
            Command::PollVoters(C::Next {
                generation,
                offset,
                permit,
            }),
            cx,
        ) {
            self.poll_voters_ui
                .flow
                .as_mut()
                .unwrap()
                .option
                .as_mut()
                .unwrap()
                .phase = Phase::Loading { offset };
            cx.notify();
        }
    }
    pub(crate) fn receive_poll_voters(&mut self, e: E, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.poll_voters_ui.flow.as_ref() else {
            return;
        };
        if !self.voter_foreground(f.serial, w, cx) {
            self.leave_poll_voters(w, cx);
            return;
        }
        let f = self.poll_voters_ui.flow.as_mut().unwrap();
        let Some(a) = f.option.as_mut() else { return };
        match e {
            E::Page {
                target,
                option,
                generation,
                result,
            } if target == f.target
                && option == a.id
                && generation == a.generation
                && a.permit.active()
                && matches!(a.phase, Phase::Loading{offset} if result.as_ref().is_ok_and(|p|p.offset==offset) || result.is_err()) =>
            {
                a.phase = match result {
                    Ok(page) => Phase::Page(page),
                    Err(e) => Phase::Unavailable(e),
                };
            }
            E::Closed { generation, reason } if generation == a.generation => {
                a.permit.revoke();
                a.phase = Phase::Unavailable(reason);
            }
            _ => return,
        }
        cx.notify();
    }
}
pub(crate) fn action(
    m: &Message,
    p: &Poll,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> Option<AnyElement> {
    let target = Target {
        chat: m.chat_id,
        message: m.id,
        poll: p.id.clone(),
        revision: p.revision,
    };
    if !owner
        .upgrade()
        .is_some_and(|a| a.read(cx).voter_poll(&target).is_some())
    {
        return None;
    }
    let weak = owner.clone();
    Some(
        h_flex()
            .child(
                Button::new(("poll-voters", m.id as u64))
                    .ghost()
                    .small()
                    .compact()
                    .label("View voters…")
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |ui, cx| ui.open_voters(target.clone(), w, cx));
                    }),
            )
            .into_any_element(),
    )
}
struct Panel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex()
            .gap_3()
            .min_w_0()
            .id("poll-voters-panel")
            .test_support();
        let Some(owner) = self.owner.upgrade() else {
            return body.child("Session closed.");
        };
        let ui = owner.read(cx);
        let serial = self.serial;
        let Some(f) = ui
            .poll_voters_ui
            .flow
            .as_ref()
            .filter(|f| f.serial == serial)
        else {
            return body.child("Results closed.");
        };
        let Some(p) = ui.voter_poll(&f.target) else {
            return body.child("Results unavailable.");
        };
        let h = px((f32::from(w.bounds().size.height) - 250.).clamp(100., 400.));
        let scroll = |id: &'static str| v_flex().id(id).max_h(h).overflow_y_scrollbar().gap_2();
        let base = body.child(div().text_sm().font_semibold().child(p.question.clone()));
        if let Some(a) = &f.option {
            let back = self.owner.clone();
            let base = base.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        p.options
                            .iter()
                            .find(|o| o.id == a.id)
                            .map(|o| o.text.clone())
                            .unwrap_or_default(),
                    ),
            );
            let base = match &a.phase {
                Phase::Loading { .. } => {
                    base.child("Checking voter permission and loading this page…")
                }
                Phase::Unavailable(s) => base.child(
                    div()
                        .id("poll-voters-unavailable")
                        .test_support()
                        .text_sm()
                        .child(s.clone()),
                ),
                Phase::Page(page) => {
                    let text = format!("Approximately {} voters", page.approximate_count);
                    let mut list = scroll("voter-page");
                    if page.names.is_empty() {
                        list = list.child("Telegram returned no voters on this page.");
                    }
                    for (i, name) in page.names.iter().enumerate() {
                        let label = name.as_deref().unwrap_or("Name unavailable").to_owned();
                        list = list.child(
                            div()
                                .id(("poll-voter-name", i))
                                .test_support()
                                .role(Role::Label)
                                .aria_value(label.clone())
                                .text_sm()
                                .child(label),
                        );
                    }
                    base.child(
                        div()
                            .id("voter-count")
                            .test_support()
                            .role(Role::Label)
                            .aria_value(text.clone())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(text),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(if page.names.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "Shown {}–{}",
                                    page.offset + 1,
                                    page.offset + page.names.len() as u32
                                )
                            }),
                    )
                    .child(list)
                    .when(page.bounded, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .child("This view is limited to 200 results."),
                        )
                    })
                }
            };
            return base.child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        Button::new("voters-back")
                            .ghost()
                            .label("Answers")
                            .on_click(move |_, w, cx| {
                                let _ = back.update(cx, |ui, cx| {
                                    if ui.voter_foreground(serial, w, cx) {
                                        ui.close_voter_answer(cx);
                                        cx.notify();
                                    }
                                });
                            }),
                    )
                    .when_some(
                        match &a.phase {
                            Phase::Page(p) => p.next,
                            _ => None,
                        },
                        |v, n| {
                            let weak = self.owner.clone();
                            v.child(Button::new("voters-next").label("Next").on_click(
                                move |_, w, cx| {
                                    let _ =
                                        weak.update(cx, |ui, cx| ui.more_voters(serial, n, w, cx));
                                },
                            ))
                        },
                    ),
            );
        }
        let list = scroll("poll-voter-options").children(p.options.iter().map(|o| {
            let option = o.id.clone();
            let label = match o.voter_count {
                Some(n) => format!("{} · {n}", o.text),
                None => o.text.clone(),
            };
            let weak = self.owner.clone();
            Button::new(format!("poll-voter-option-{}", o.id))
                .label(label)
                .w_full()
                .on_click(move |_, w, cx| {
                    let _ =
                        weak.update(cx, |ui, cx| ui.choose_voters(serial, option.clone(), w, cx));
                })
        }));
        base.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Choose an answer to view its voters."),
        )
        .child(list)
    }
}
