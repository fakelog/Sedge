//! One native, compact group profile panel. A visible capability is never
//! authorization for a write: the actor returns an exact before/after review.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        dialog::DialogId,
        input::{Input, InputState, Textarea, TextareaState},
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    group_info::{Command as C, Event as E, Field, Info, Outcome, Review},
    members::MemberKind as K,
};

#[derive(Default)]
pub(crate) struct GroupInfoUi {
    latest: u64,
    current: Option<PanelState>,
}
impl GroupInfoUi {
    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }
}
struct PanelState {
    chat: i64,
    kind: K,
    serial: u64,
    generation: u64,
    dialog: Option<DialogId>,
    phase: Phase,
}
enum Editor {
    Title {
        input: Entity<InputState>,
        _changed: Subscription,
    },
    Description {
        input: Entity<TextareaState>,
        _changed: Subscription,
    },
}
impl Editor {
    fn new(field: Field, value: &str, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        match field {
            Field::Title => {
                let input = cx.new(|cx| InputState::new(w, cx).default_value(value.to_owned()));
                let sub = cx.observe(&input, |_, _, cx| cx.notify());
                input.update(cx, |s, cx| s.focus(w, cx));
                Self::Title {
                    input,
                    _changed: sub,
                }
            }
            Field::Description => {
                let input = cx.new(|cx| {
                    TextareaState::new(w, cx)
                        .auto_grow(2, 4)
                        .submit_on_enter(false)
                });
                input.update(cx, |s, cx| {
                    s.set_value(value.to_owned(), w, cx);
                    s.focus(w, cx)
                });
                let sub = cx.observe(&input, |_, _, cx| cx.notify());
                Self::Description {
                    input,
                    _changed: sub,
                }
            }
        }
    }
    fn value(&self, cx: &App) -> Option<String> {
        match self {
            Self::Title { input: s, .. } => {
                let s = s.read(cx);
                (!s.is_composing()).then(|| s.value().to_string())
            }
            Self::Description { input: s, .. } => {
                let s = s.read(cx);
                (!s.is_composing()).then(|| s.value().to_string())
            }
        }
    }
    fn element(&self) -> AnyElement {
        match self {
            Self::Title { input, .. } => Input::new(input)
                .id("group-title-input")
                .aria_label("Group title")
                .into_any_element(),
            Self::Description { input, .. } => div()
                .id("group-description-input")
                .test_support()
                .child(Textarea::new(input).aria_label("Group description"))
                .into_any_element(),
        }
    }
}
enum Phase {
    Loading,
    Info(Info, bool),
    Editing {
        info: Info,
        field: Field,
        editor: Editor,
    },
    Checking {
        info: Info,
        field: Field,
        desired: String,
    },
    Reviewed {
        review: Review,
    },
    Saving,
    Error(String),
}
pub(super) fn label(k: K) -> &'static str {
    if k == K::Channel {
        "Channel info"
    } else {
        "Group info"
    }
}
impl Desktop {
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn group_info_title_fixture_input(&self) -> Option<Entity<InputState>> {
        match &self.group_info.current.as_ref()?.phase {
            Phase::Editing {
                editor: Editor::Title { input, .. },
                ..
            } => Some(input.clone()),
            _ => None,
        }
    }
    fn group_info_kind(&self, chat: i64, cx: &App) -> Option<K> {
        if self.workspace_ready()
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.active()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.voice_recorder.active_work()
            && !self.attachments.video_work_active()
            && !self.attachments.album_work_active()
            && !self.attachments.active_transfers()
            && !self.attachments.picker_in_progress()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && !self.text_delivery.schedule_edit_native_write_pending()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.conversation.chat_id == Some(chat)
        {
            self.inbox.read(cx).delegate().member_kind(chat)
        } else {
            None
        }
    }
    pub(crate) fn group_info_available(&self, chat: i64, cx: &App) -> Option<K> {
        (!self.group_info.active())
            .then(|| self.group_info_kind(chat, cx))
            .flatten()
    }
    pub(crate) fn open_group_info(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.group_info_available(chat, cx) else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        let Some(generation) = self.group_info.latest.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::GroupInfo(C::Browse {
                chat_id: chat,
                generation,
            }),
            cx,
        ) {
            return;
        }
        self.group_info.latest = generation;
        self.chat_tools.invalidate();
        self.message_tools.selected = None;
        self.transcript_paging.cancel();
        w.close_dialog(cx);
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.group_info.current = Some(PanelState {
            chat,
            kind,
            serial: generation,
            generation,
            dialog: None,
            phase: Phase::Loading,
        });
        let owner = cx.entity();
        let weak = owner.downgrade();
        let panel = cx.new(|cx| Panel {
            owner: owner.downgrade(),
            serial: generation,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(label(kind))
                .on_ok(|_, _, _| false)
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| v.group_info_dismissed(chat, generation, cx));
                })
        });
        if let Some(s) = self.group_info.current.as_mut() {
            s.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn group_info_dismissed(&mut self, chat: i64, serial: u64, cx: &mut Context<Self>) {
        if self
            .group_info
            .current
            .as_ref()
            .is_some_and(|s| s.chat == chat && s.serial == serial)
        {
            let s = self.group_info.current.take().unwrap();
            let _ = self.command(
                Command::GroupInfo(C::Dismiss {
                    chat_id: chat,
                    generation: s.generation,
                }),
                cx,
            );
            cx.notify();
        }
    }
    pub(crate) fn close_group_info(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.group_info.current.take() {
            let _ = self.command(
                Command::GroupInfo(C::Dismiss {
                    chat_id: s.chat,
                    generation: s.generation,
                }),
                cx,
            );
            if let Some(id) = s.dialog {
                w.close_dialog_by_id(id, cx);
            }
            cx.notify();
        }
    }
    fn refresh_group_info(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.group_info.current.as_ref().filter(|s| {
            s.serial == serial
                && matches!(&s.phase, Phase::Info(..) | Phase::Error(_))
                && self.group_info_kind(s.chat, cx) == Some(s.kind)
        }) else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        let chat_id = s.chat;
        let Some(generation) = self.group_info.latest.checked_add(1) else {
            return;
        };
        if self.command(
            Command::GroupInfo(C::Browse {
                chat_id,
                generation,
            }),
            cx,
        ) {
            self.group_info.latest = generation;
            let s = self.group_info.current.as_mut().unwrap();
            s.generation = generation;
            s.phase = Phase::Loading;
            cx.notify();
        }
    }
    fn edit_group_field(
        &mut self,
        serial: u64,
        field: Field,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.group_info.current.as_ref().filter(|s| {
            s.serial == serial
                && s.kind != K::Channel
                && self.group_info_kind(s.chat, cx) == Some(s.kind)
        }) else {
            return;
        };
        let Phase::Info(info, _) = &s.phase else {
            return;
        };
        if !info.editable || !w.has_active_dialog(cx) {
            return;
        }
        let info = info.clone();
        let editor = Editor::new(field, info.value(field), w, cx);
        self.group_info.current.as_mut().unwrap().phase = Phase::Editing {
            info,
            field,
            editor,
        };
        cx.notify();
    }
    fn review_group_field(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self
            .group_info
            .current
            .as_ref()
            .filter(|s| s.serial == serial && self.group_info_kind(s.chat, cx) == Some(s.kind))
        else {
            return;
        };
        let Phase::Editing {
            info,
            field,
            editor,
        } = &s.phase
        else {
            return;
        };
        let Some(desired) = editor
            .value(cx)
            .filter(|v| field.valid(v) && v != info.value(*field))
        else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        let (chat_id, generation, field, info) = (s.chat, s.generation, *field, info.clone());
        if self.command(
            Command::GroupInfo(C::Review {
                chat_id,
                generation,
                field,
                desired: desired.clone(),
            }),
            cx,
        ) {
            self.group_info.current.as_mut().unwrap().phase = Phase::Checking {
                info,
                field,
                desired,
            };
            cx.notify();
        }
    }
    fn confirm_group_field(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.group_info.current.as_ref().filter(|s| {
            s.serial == serial
                && s.kind != K::Channel
                && self.group_info_kind(s.chat, cx) == Some(s.kind)
        }) else {
            return;
        };
        let Phase::Reviewed { review } = &s.phase else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        if self.command(
            Command::GroupInfo(C::Confirm {
                chat_id: s.chat,
                generation: s.generation,
                token: review.token,
            }),
            cx,
        ) {
            self.group_info.current.as_mut().unwrap().phase = Phase::Saving;
            cx.notify();
        }
    }
    pub(crate) fn receive_group_info(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready() {
            return;
        }
        let (chat_id, generation) = match &event {
            E::Ready {
                chat_id,
                generation,
                ..
            }
            | E::Review {
                chat_id,
                generation,
                ..
            }
            | E::Settled {
                chat_id,
                generation,
                ..
            } => (*chat_id, *generation),
        };
        let Some(s) = self
            .group_info
            .current
            .as_ref()
            .filter(|s| s.chat == chat_id && s.generation == generation)
        else {
            return;
        };
        if self.group_info_kind(chat_id, cx) != Some(s.kind) {
            self.close_group_info(w, cx);
            return;
        }
        let next = match event {
            E::Ready { result, .. } if matches!(&s.phase, Phase::Loading) => match result {
                Ok(mut info) if info.kind == s.kind => {
                    if s.kind == K::Channel {
                        info.editable = false;
                    }
                    Phase::Info(info, false)
                }
                Ok(_) => Phase::Error("Telegram returned a different group identity.".into()),
                Err(e) => Phase::Error(e),
            },
            E::Review { review, .. } => {
                let Phase::Checking {
                    info,
                    field,
                    desired,
                } = &s.phase
                else {
                    return;
                };
                if review.token == 0
                    || review.field != *field
                    || review.before != info.value(*field)
                    || review.after != *desired
                    || s.kind == K::Channel
                {
                    return;
                }
                Phase::Reviewed { review }
            }
            E::Settled { outcome, .. } => match outcome {
                Outcome::Saved(info)
                    if matches!(&s.phase, Phase::Saving)
                        && info.kind == s.kind
                        && s.kind != K::Channel =>
                {
                    Phase::Info(info, true)
                }
                Outcome::Saved(_) => return,
                Outcome::Rejected(reason) | Outcome::Unverified(reason) => Phase::Error(reason),
            },
            _ => return,
        };
        self.group_info.current.as_mut().unwrap().phase = next;
        cx.notify();
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _updates: Subscription,
}
fn detail(id: &'static str, label: &'static str, value: &str, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .role(Role::Label)
                .aria_value(if value.is_empty() { "Not set" } else { value }.to_owned())
                .text_sm()
                .child(if value.is_empty() {
                    "Not set".into()
                } else {
                    value.to_owned()
                })
                .test_support(),
        )
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().gap_3().min_w_0().flex_shrink_0();
        let Some(owner) = self.owner.upgrade() else {
            return body.into_any_element();
        };
        let app = owner.read(cx);
        let Some(s) = app
            .group_info
            .current
            .as_ref()
            .filter(|s| s.serial == self.serial && app.workspace_ready())
        else {
            return body.into_any_element();
        };
        let serial = s.serial;
        let weak = self.owner.clone();
        let close = weak.clone();
        let mut footer = h_flex().justify_end().gap_2().flex_wrap().child(
            Button::new("close-group-info")
                .label("Close")
                .on_click(move |_, w, cx| {
                    let _ = close.update(cx, |v, cx| v.close_group_info(w, cx));
                }),
        );
        let body = match &s.phase {
            Phase::Loading => body.child(
                div()
                    .id("group-info-loading")
                    .text_sm()
                    .child("Checking group identity and access…")
                    .test_support(),
            ),
            Phase::Info(info, saved) => {
                let refresh = weak.clone();
                footer = footer.child(Button::new("refresh-group-info").label("Refresh").on_click(
                    move |_, w, cx| {
                        let _ = refresh.update(cx, |v, cx| v.refresh_group_info(serial, w, cx));
                    },
                ));
                let mut content=v_flex().gap_3().min_w_0()
                    .when(*saved,|v|v.child(div().id("group-info-saved").text_sm().font_semibold().child("Telegram acknowledged the change and the current value matches.").test_support()))
                    .child(detail("group-info-title","Title",&info.title,cx))
                    .child(detail("group-info-description","Description",&info.description,cx));
                if info.editable && info.kind != K::Channel {
                    let a = weak.clone();
                    let b = weak.clone();
                    content = content.child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("edit-group-title")
                                    .label("Edit title")
                                    .on_click(move |_, w, cx| {
                                        let _ = a.update(cx, |v, cx| {
                                            v.edit_group_field(serial, Field::Title, w, cx)
                                        });
                                    }),
                            )
                            .child(
                                Button::new("edit-group-description")
                                    .label("Edit description")
                                    .on_click(move |_, w, cx| {
                                        let _ = b.update(cx, |v, cx| {
                                            v.edit_group_field(serial, Field::Description, w, cx)
                                        });
                                    }),
                            ),
                    );
                } else {
                    content=content.child(div().id("group-info-read-only").text_xs().text_color(cx.theme().muted_foreground).child(if info.kind==K::Channel{"Channel information is read-only here."}else{"Editing requires current owner or administrator permission in an ordinary group."}).test_support());
                }
                body.child(
                    div()
                        .max_h(px(
                            (f32::from(w.bounds().size.height) - 230.).clamp(180., 340.)
                        ))
                        .overflow_y_scrollbar()
                        .child(content),
                )
            }
            Phase::Editing {
                info,
                field,
                editor,
            } => {
                let can = editor
                    .value(cx)
                    .is_some_and(|v| field.valid(&v) && v != info.value(*field));
                let go = weak.clone();
                footer = footer.child(
                    Button::new("review-group-change")
                        .primary()
                        .label("Review change")
                        .disabled(!can)
                        .on_click(move |_, w, cx| {
                            let _ = go.update(cx, |v, cx| v.review_group_field(serial, w, cx));
                        }),
                );
                body.child(
                    div()
                        .font_semibold()
                        .child(format!("Edit {}", field.label().to_lowercase())),
                )
                .child(editor.element())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} characters max. No change is sent before confirmation.",
                            field.limit()
                        )),
                )
            }
            Phase::Checking { .. } => body.child(
                div()
                    .id("group-info-reviewing")
                    .text_sm()
                    .child("Checking the current value and administrator permission…")
                    .test_support(),
            ),
            Phase::Reviewed { review } => {
                let go = weak.clone();
                footer = footer.child(
                    Button::new("confirm-group-change")
                        .primary()
                        .label("Save to Telegram")
                        .on_click(move |_, w, cx| {
                            let _ = go.update(cx, |v, cx| v.confirm_group_field(serial, w, cx));
                        }),
                );
                body.child(div().font_semibold().child(format!("Review {} change",review.field.label().to_lowercase())))
                    .child(div().max_h(px((f32::from(w.bounds().size.height)-245.).clamp(150.,320.))).overflow_y_scrollbar().child(v_flex().gap_3()
                        .child(detail("group-info-before","Current",&review.before,cx))
                        .child(detail("group-info-after","New",if review.field==Field::Description && review.after.is_empty(){"Empty (clear description)"}else{&review.after},cx))))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Members will see this change. Permission and the current information will be checked again before saving."))
            }
            Phase::Saving => body.child(
                div()
                    .id("group-info-saving")
                    .text_sm()
                    .child("Waiting for Telegram acknowledgment and matching current information. Closing this panel will not cancel a submitted change.")
                    .test_support(),
            ),
            Phase::Error(reason) => {
                let go = weak.clone();
                footer = footer.child(Button::new("refresh-group-info").label("Refresh").on_click(
                    move |_, w, cx| {
                        let _ = go.update(cx, |v, cx| v.refresh_group_info(serial, w, cx));
                    },
                ));
                body.child(
                    div()
                        .id("group-info-error")
                        .text_sm()
                        .role(Role::Label)
                        .aria_value(reason.clone())
                        .child(reason.clone())
                        .test_support(),
                )
            }
        };
        body.child(footer).into_any_element()
    }
}
