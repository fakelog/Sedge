//! One contextual forwarding transaction. Selection/search never opens the
//! recipient chat and confirmation cannot be inferred from a selected row.
use crate::{desktop::Desktop, message_actions::Target};
use gpui_kit::{
    component::{
        avatar::Avatar,
        button::*,
        dialog::DialogId,
        input::{Input, InputEvent, InputState},
        list::{List, ListDelegate, ListEvent, ListItem, ListState},
        notification::Notification,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{Chat, Command, ForwardTargetOrigin, Message, TextFormatting};

#[derive(Default)]
pub(crate) struct Forwarding {
    flow: Option<Flow>,
    sequence: u64,
}
struct Flow {
    serial: u64,
    source: Target,
    source_title: String,
    text: String,
    formatting: TextFormatting,
    preview: String,
    token: Option<u64>,
    dialog: Option<DialogId>,
    visible: bool,
    phase: Phase,
    recipients: Entity<ListState<Recipients>>,
    input: Entity<InputState>,
    search: Option<RecipientSearch>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}
impl Flow {
    fn matches_source(&self, m: &Message) -> bool {
        m.is_text
            && m.text == self.text
            && m.formatting == self.formatting
            && !matches!(m.formatting, TextFormatting::Invalid)
    }
}
enum Phase {
    CheckingSource,
    Choose,
    CheckingTarget(i64),
    Review(Chat),
    Sending(Chat),
    Settled {
        recipient: Option<Chat>,
        result: Result<(), String>,
    },
}
struct RecipientSearch {
    generation: u64,
    query: String,
    pending: bool,
}
#[derive(Default)]
struct Recipients {
    rows: Vec<Chat>,
    origin: Option<ForwardTargetOrigin>,
}
impl ListDelegate for Recipients {
    type Item = ListItem;
    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }
    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
    fn item_key(&self, ix: IndexPath, _: &App) -> Option<SelectionKey> {
        Some((self.rows.get(ix.row)?.id as u64).into())
    }
    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.rows.get(ix.row).map(|c| {
            if self.duplicate_title(c) {
                format!("{}, chat ID {}", c.title, c.id).into()
            } else {
                c.title.clone().into()
            }
        })
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let c = self.rows.get(ix.row)?;
        let last = c.last_message.lines().next().unwrap_or_default();
        let duplicate = self.duplicate_title(c);
        let secondary = if duplicate && !last.is_empty() {
            format!("{} · Chat ID {}", last, c.id)
        } else if duplicate {
            format!("Chat ID {}", c.id)
        } else {
            last.to_owned()
        };
        Some(
            ListItem::new(("forward-recipient", c.id as u64)).child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .items_center()
                    .px_2()
                    .py_1()
                    .child(Avatar::new().name(c.title.clone()).small())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .truncate()
                                    .child(c.title.clone()),
                            )
                            .when(!secondary.is_empty(), |v| {
                                v.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(secondary),
                                )
                            }),
                    ),
            ),
        )
    }
}
impl Recipients {
    fn duplicate_title(&self, chat: &Chat) -> bool {
        self.rows
            .iter()
            .any(|other| other.id != chat.id && other.title.eq_ignore_ascii_case(&chat.title))
    }
}

impl Forwarding {
    pub(crate) fn active(&self) -> bool {
        self.flow.is_some()
    }
    fn visible(&self, serial: u64) -> Option<&Flow> {
        self.flow
            .as_ref()
            .filter(|f| f.serial == serial && f.visible)
    }
}
impl Desktop {
    pub(crate) fn start_forward(&mut self, source: Target, w: &mut Window, cx: &mut Context<Self>) {
        if self.forwarding.active() || !self.granted(source).is_some_and(|g| g.forward) {
            return;
        }
        let Some(m) = self
            .target_message(source)
            .filter(|m| m.is_text && !matches!(m.formatting, TextFormatting::Invalid))
        else {
            return;
        };
        let text = m.text.clone();
        let formatting = m.formatting.clone();
        let preview = m.preview_text();
        let title = self
            .inbox
            .read(cx)
            .delegate()
            .title(source.chat)
            .unwrap_or("Conversation")
            .to_owned();
        // Search generations share one server-side context. Resolve an ordinary
        // search before requesting the new source, not after beginning a plan.
        self.clear_search(w, cx);
        if !self.command(
            Command::BeginForward {
                chat_id: source.chat,
                message_id: source.message,
            },
            cx,
        ) {
            return;
        }
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.forwarding.sequence = self.forwarding.sequence.wrapping_add(1);
        let serial = self.forwarding.sequence;
        let rows = self.inbox.read(cx).delegate().listed_chats().to_vec();
        let origin = ForwardTargetOrigin::Listed(self.discovery.list);
        let recipients = cx.new(|cx| {
            ListState::new(
                Recipients {
                    rows,
                    origin: Some(origin),
                },
                w,
                cx,
            )
        });
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Find a recipient…"));
        let subscriptions = vec![
            cx.subscribe_in(&recipients, w, move |this, state, event, w, cx| {
                if let ListEvent::Confirm(ix) = event {
                    let d = state.read(cx).delegate();
                    if let Some((chat, origin)) = d.rows.get(ix.row).zip(d.origin) {
                        this.choose_forward(serial, chat.id, origin, w, cx);
                    }
                }
            }),
            cx.subscribe_in(&input, w, move |this, _, event, w, cx| match event {
                InputEvent::Change => this.forward_query_changed(serial, w, cx),
                InputEvent::PressEnter { .. } => this.search_recipients(serial, w, cx),
                _ => {}
            }),
        ];
        self.forwarding.flow = Some(Flow {
            serial,
            source,
            source_title: title,
            text,
            formatting,
            preview,
            token: None,
            dialog: None,
            visible: true,
            phase: Phase::CheckingSource,
            recipients,
            input,
            search: None,
            error: None,
            _subscriptions: subscriptions,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            ForwardPanel {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        let footer = cx.new(|cx| {
            let update = cx.observe(&owner, |_, _, cx| cx.notify());
            ForwardFooter {
                owner: owner.downgrade(),
                serial,
                _update: update,
            }
        });
        w.close_dialog(cx);
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let owner = weak.clone();
            dialog
                .title("Forward message")
                .overlay_closable(false)
                .close_button(false)
                // No default dialog confirmation, in particular no Enter
                // dispatch from the recipient search or list.
                .on_ok(|_, _, _| false)
                .on_close(move |_, w, cx| {
                    let _ = owner.update(cx, |this, cx| this.dismiss_forward(serial, w, cx));
                })
                .child(panel.clone())
                .footer(footer.clone())
        });
        self.forwarding.flow.as_mut().unwrap().dialog = Some(dialog);
        cx.notify();
    }
    fn set_recipient_rows(
        &self,
        rows: Vec<Chat>,
        origin: Option<ForwardTargetOrigin>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(f) = self.forwarding.flow.as_ref() {
            f.recipients.update(cx, |s, cx| {
                *s.delegate_mut() = Recipients { rows, origin };
                s.set_selected_index(None, w, cx);
                cx.notify();
            });
        }
    }
    pub(crate) fn sync_forward_list(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.forwarding.flow.as_ref().is_some_and(|f| {
            f.visible
                && matches!(f.phase, Phase::Choose | Phase::CheckingSource)
                && f.search.is_none()
                && f.input.read(cx).value().trim().is_empty()
        }) {
            self.set_recipient_rows(
                self.inbox.read(cx).delegate().listed_chats().to_vec(),
                Some(ForwardTargetOrigin::Listed(self.discovery.list)),
                w,
                cx,
            );
        }
    }
    fn forward_query_changed(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.forwarding.visible(serial) else {
            return;
        };
        if !matches!(f.phase, Phase::Choose) {
            return;
        }
        let query = f.input.read(cx).value().trim().to_owned();
        if f.search.as_ref().is_some_and(|s| s.query == query) {
            return;
        }
        let previous = f.search.is_some();
        if previous {
            let _ = self.command(Command::ClearSearch, cx);
        }
        let f = self.forwarding.flow.as_mut().unwrap();
        f.search = None;
        f.error = None;
        // Typing is local; network search requires Enter or a Search button.
        if query.is_empty() {
            self.sync_forward_list(w, cx);
        } else {
            self.set_recipient_rows(Vec::new(), None, w, cx);
        }
        cx.notify();
    }
    fn search_recipients(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.forwarding.visible(serial) else {
            return;
        };
        if !matches!(f.phase, Phase::Choose)
            || !self
                .target_message(f.source)
                .is_some_and(|m| f.matches_source(m))
            || f.search.as_ref().is_some_and(|s| s.pending)
        {
            return;
        }
        let query = f.input.read(cx).value().trim().to_owned();
        if query.is_empty() || query.chars().count() > 256 || query.contains('\0') {
            return;
        }
        let Some(generation) = self.discovery.reserve_search_generation() else {
            return;
        };
        if !self.command(
            Command::SearchChats {
                generation,
                query: query.clone(),
            },
            cx,
        ) {
            self.forwarding.flow.as_mut().unwrap().error = self.error.take();
            cx.notify();
            return;
        }
        let f = self.forwarding.flow.as_mut().unwrap();
        f.search = Some(RecipientSearch {
            generation,
            query,
            pending: true,
        });
        f.error = None;
        self.set_recipient_rows(Vec::new(), None, w, cx);
        cx.notify();
    }
    pub(crate) fn forward_search_result(
        &mut self,
        generation: u64,
        query: &str,
        chats: &[Chat],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(f) = self
            .forwarding
            .flow
            .as_mut()
            .filter(|f| f.visible && matches!(f.phase, Phase::Choose))
        else {
            return false;
        };
        let Some(s) = f
            .search
            .as_mut()
            .filter(|s| s.generation == generation && s.query == query && s.pending)
        else {
            return false;
        };
        if f.input.read(cx).value().trim() != query {
            return false;
        }
        s.pending = false;
        f.error = None;
        self.set_recipient_rows(
            chats.to_vec(),
            Some(ForwardTargetOrigin::Search { generation }),
            w,
            cx,
        );
        cx.notify();
        true
    }
    pub(crate) fn forward_search_failed(
        &mut self,
        generation: u64,
        reason: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(f) = self
            .forwarding
            .flow
            .as_mut()
            .filter(|f| f.visible && matches!(f.phase, Phase::Choose))
        else {
            return false;
        };
        let Some(s) = f
            .search
            .as_mut()
            .filter(|s| s.generation == generation && s.pending)
        else {
            return false;
        };
        s.pending = false;
        f.error = Some(reason.to_owned());
        cx.notify();
        true
    }
    pub(crate) fn forward_ready(
        &mut self,
        token: u64,
        source: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.forwarding.flow.as_mut().filter(|f| {
            f.source == source && f.token.is_none() && matches!(f.phase, Phase::CheckingSource)
        }) else {
            return;
        };
        if !f.visible {
            self.forwarding.flow = None;
            let _ = self.command(Command::CancelForward { token }, cx);
        } else {
            f.token = Some(token);
            f.phase = Phase::Choose;
            f.input.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn choose_forward_for_visual_fixture(
        &mut self,
        id: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.forwarding.flow.as_ref() else {
            return;
        };
        let Some(origin) = f.recipients.read(cx).delegate().origin else {
            return;
        };
        self.choose_forward(f.serial, id, origin, w, cx);
    }
    fn choose_forward(
        &mut self,
        serial: u64,
        id: i64,
        origin: ForwardTargetOrigin,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.forwarding.visible(serial) else {
            return;
        };
        if !matches!(f.phase, Phase::Choose)
            || !self
                .target_message(f.source)
                .is_some_and(|m| f.matches_source(m))
            || f.recipients.read(cx).delegate().origin != Some(origin)
            || !f
                .recipients
                .read(cx)
                .delegate()
                .rows
                .iter()
                .any(|c| c.id == id)
        {
            return;
        }
        let Some(token) = f.token else { return };
        if self.command(
            Command::ChooseForwardTarget {
                token,
                target_chat_id: id,
                origin,
            },
            cx,
        ) {
            let f = self.forwarding.flow.as_mut().unwrap();
            f.phase = Phase::CheckingTarget(id);
            f.error = None;
            cx.notify();
        } else {
            self.forwarding.flow.as_mut().unwrap().error = self.error.take();
            cx.notify();
        }
    }
    pub(crate) fn forward_target_ready(
        &mut self,
        token: u64,
        source: Target,
        chat: Chat,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.forwarding.flow.as_mut().filter(|f| {
            f.visible
                && f.source == source
                && f.token == Some(token)
                && matches!(f.phase,Phase::CheckingTarget(id) if id==chat.id)
        }) else {
            return;
        };
        f.phase = Phase::Review(chat);
        cx.notify();
    }
    fn confirm_forward(&mut self, serial: u64, id: i64, cx: &mut Context<Self>) {
        let Some(f) = self.forwarding.visible(serial) else {
            return;
        };
        let Phase::Review(chat) = &f.phase else {
            return;
        };
        let Some(token) = f.token else { return };
        if id != chat.id
            || self
                .target_message(f.source)
                .is_none_or(|m| !f.matches_source(m))
        {
            return;
        }
        let chat = chat.clone();
        if self.command(
            Command::ConfirmForward {
                token,
                target_chat_id: id,
            },
            cx,
        ) {
            let f = self.forwarding.flow.as_mut().unwrap();
            f.phase = Phase::Sending(chat);
            f.error = None;
            cx.notify();
        } else {
            self.forwarding.flow.as_mut().unwrap().error = self.error.take();
            cx.notify();
        }
    }
    pub(crate) fn forward_result(
        &mut self,
        token: u64,
        source: Target,
        target: Option<i64>,
        result: Result<(), String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self
            .forwarding
            .flow
            .as_mut()
            .filter(|f| f.source == source && f.token.is_none_or(|t| t == token))
        else {
            return;
        };
        let recipient = match &f.phase {
            Phase::CheckingSource | Phase::Choose if target.is_none() && result.is_err() => None,
            Phase::CheckingTarget(id) if target == Some(*id) && result.is_err() => None,
            Phase::Sending(c) if target == Some(c.id) => Some(c.clone()),
            // Can fail while reviewed but before explicit Confirm if the actor invalidates source.
            Phase::Review(c) if target == Some(c.id) && result.is_err() => Some(c.clone()),
            _ => return,
        };
        f.token = Some(token);
        if !f.visible {
            let sent = matches!(f.phase, Phase::Sending(_));
            let search_generation = f.search.as_ref().map(|s| s.generation);
            self.forwarding.flow = None;
            if search_generation.is_some_and(|g| self.discovery.generation_is_current(g))
                && self.discovery.search.is_none()
            {
                let _ = self.command(Command::ClearSearch, cx);
            }
            if !sent {
                return;
            }
            match result {
                Ok(()) => w.push_notification(Notification::success("Message forwarded"), cx),
                Err(reason) => w.push_notification(Notification::error(reason), cx),
            }
        } else {
            f.phase = Phase::Settled { recipient, result };
            cx.notify();
        }
    }
    fn dismiss_forward(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self
            .forwarding
            .flow
            .as_mut()
            .filter(|f| f.serial == serial && f.visible)
        else {
            return;
        };
        f.visible = false;
        let sending = matches!(f.phase, Phase::Sending(_));
        let awaiting = matches!(f.phase, Phase::CheckingSource);
        let settled = matches!(f.phase, Phase::Settled { .. });
        let search_generation = f.search.as_ref().map(|s| s.generation);
        let token = f.token;
        if !sending && !awaiting {
            self.forwarding.flow = None;
            if !settled && let Some(token) = token {
                let _ = self.command(Command::CancelForward { token }, cx);
            }
            if search_generation.is_some_and(|g| self.discovery.generation_is_current(g))
                && self.discovery.search.is_none()
            {
                let _ = self.command(Command::ClearSearch, cx);
            }
        }
        cx.notify();
        let _ = w;
    }
    fn close_forward(&mut self, serial: u64, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.forwarding.visible(serial).and_then(|f| f.dialog);
        self.dismiss_forward(serial, w, cx);
        if let Some(id) = dialog {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn clear_forward_on_session_close(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(f) = self.forwarding.flow.take() {
            if let Some(id) = f.dialog {
                w.close_dialog_by_id(id, cx);
            }
        }
    }
}

struct ForwardPanel {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for ForwardPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().min_w_0().gap_3();
        let Some(owner) = self.owner.upgrade() else {
            return base.child("Session closed.");
        };
        let app = owner.read(cx);
        if !app.workspace_ready() {
            return base;
        }
        let serial = self.serial;
        let Some(f) = app.forwarding.visible(serial) else {
            return base;
        };
        let source_valid = app
            .target_message(f.source)
            .is_some_and(|m| f.matches_source(m));
        let excerpt = if !source_valid {
            "The source message changed. Cancel and review it again.".into()
        } else if matches!(f.phase, Phase::Review(_)) {
            f.preview.clone()
        } else {
            let mut chars = f.preview.chars();
            let mut value: String = chars.by_ref().take(240).collect();
            if chars.next().is_some() {
                value.push('…');
            }
            value
        };
        let base = base.child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("From {}", f.source_title)),
                )
                .child(
                    gpui_kit::component::label::Label::new(excerpt)
                        .id("forward-source-preview")
                        .selectable(true)
                        .text_sm(),
                ),
        );
        let base = base.when_some(f.error.clone(), |v, e| {
            v.child(div().text_sm().text_color(cx.theme().danger).child(e))
        });
        // Do not keep a now-hidden original excerpt or selectable recipients alive
        // after updates change the reviewed message. Delivery receipts can still settle.
        if !source_valid && !matches!(f.phase, Phase::Sending(_) | Phase::Settled { .. }) {
            return base;
        }
        let base = match &f.phase {
            Phase::CheckingSource => base.child("Checking whether this message can be forwarded…"),
            Phase::Choose => {
                let value = f.input.read(cx).value();
                let query = value.trim();
                let pending = f.search.as_ref().is_some_and(|s| s.pending);
                let valid =
                    !query.is_empty() && query.chars().count() <= 256 && !query.contains('\0');
                let has_search = f.search.is_some();
                let rows = f.recipients.read(cx).delegate().rows.len();
                let weak = owner.downgrade();
                let list_title = if has_search {
                    "Search results".into()
                } else {
                    app.discovery
                        .lists()
                        .into_iter()
                        .find(|(list, _)| *list == app.discovery.list)
                        .map(|(_, name)| name)
                        .unwrap_or_else(|| "Loaded chats".to_string())
                };
                let list_height = w.rem_size() * 12.;
                base.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&f.input).aria_label("Find a recipient")),
                        )
                        .child(
                            Button::new("forward-search")
                                .label("Search")
                                .loading(pending)
                                .disabled(!valid || pending)
                                .on_click(move |_, w, cx| {
                                    let _ = weak
                                        .update(cx, |app, cx| app.search_recipients(serial, w, cx));
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if !query.is_empty() && !has_search {
                            "Search Telegram to find the recipient.".into()
                        } else {
                            list_title
                        }),
                )
                .when(rows > 0, |v| {
                    v.child(
                        div()
                            .h(list_height)
                            .min_w_0()
                            .child(List::new(&f.recipients).size_full()),
                    )
                })
                .when(
                    rows == 0 && !pending && f.error.is_none() && (query.is_empty() || has_search),
                    |v| {
                        v.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(if has_search {
                                    "No matching chats."
                                } else {
                                    "No loaded chats. Search Telegram for a recipient."
                                }),
                        )
                    },
                )
            }
            Phase::CheckingTarget(_) => {
                base.child("Checking whether this recipient can receive the message…")
            }
            Phase::Review(chat) => base.child(
                v_flex()
                    .gap_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_3()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("To"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(Avatar::new().name(chat.title.clone()).small())
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .gap_1()
                                    .child(div().font_semibold().child(chat.title.clone()))
                                    .when(
                                        f.recipients.read(cx).delegate().duplicate_title(chat),
                                        |v| {
                                            v.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!("Chat ID {}", chat.id)),
                                            )
                                        },
                                    ),
                            ),
                    ),
            ),
            Phase::Sending(chat) => base.child(
                div()
                    .id("forward-waiting")
                    .test_support()
                    .text_sm()
                    .child(format!(
                        "Waiting for Telegram to confirm delivery to {}…",
                        chat.title
                    )),
            ),
            Phase::Settled { recipient, result } => base.child(
                div()
                    .id("forward-result")
                    .test_support()
                    .text_sm()
                    .text_color(if result.is_ok() {
                        cx.theme().foreground
                    } else {
                        cx.theme().danger
                    })
                    .child(match result {
                        Ok(()) => format!(
                            "Forwarded to {}.",
                            recipient
                                .as_ref()
                                .map(|c| c.title.as_str())
                                .unwrap_or("the recipient")
                        ),
                        Err(reason) => {
                            format!("{reason} You can close this dialog and start a new forward.")
                        }
                    }),
            ),
        };
        base
    }
}
struct ForwardFooter {
    owner: WeakEntity<Desktop>,
    serial: u64,
    _update: Subscription,
}
impl Render for ForwardFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = h_flex().justify_end().gap_2();
        let Some(owner) = self.owner.upgrade() else {
            return base;
        };
        let app = owner.read(cx);
        if !app.workspace_ready() {
            return base;
        }
        let serial = self.serial;
        let Some(f) = app.forwarding.visible(serial) else {
            return base;
        };
        let source_valid = app
            .target_message(f.source)
            .is_some_and(|m| f.matches_source(m));
        let weak = owner.downgrade();
        base.child(
            Button::new("cancel-forward")
                .ghost()
                .label(match &f.phase {
                    Phase::Settled { .. } => "Done",
                    Phase::Sending(_) => "Close",
                    _ => "Cancel",
                })
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |app, cx| app.close_forward(serial, w, cx));
                }),
        )
        .when_some(
            match &f.phase {
                Phase::Review(chat) => Some(chat),
                _ => None,
            },
            |row, chat| {
                let weak = owner.downgrade();
                let id = chat.id;
                row.child(
                    Button::new("confirm-forward")
                        .primary()
                        .label("Forward")
                        .disabled(!source_valid)
                        .accessibility_label(format!("Forward to {}", chat.title))
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |app, cx| app.confirm_forward(serial, id, cx));
                        }),
                )
            },
        )
    }
}
