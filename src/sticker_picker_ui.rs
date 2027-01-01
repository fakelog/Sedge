//! Explicit installed regular sticker selection. Native catalog metadata is
//! never presented as an image, and only a verified cached file can preview.
use super::*;
use crate::photo_viewer::{DecodedPhoto, decode_cached_sticker};
use gpui_kit::component::{dialog::DialogId, scroll::ScrollableElement as _};
use telegram_core::sticker_picker::{
    Choice, Command as SC, Event as SE, Outcome, Pack, Page, Permit as SP, Review,
};

struct Lease(SP);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Packs,
    Stickers,
    Review,
    Delivery,
    Closed,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Waiting {
    Packs(usize),
    Stickers(i64, usize),
    Review(i64, i64),
}
enum Preview {
    Unopened,
    Loading,
    Ready(DecodedPhoto),
    Failed(String),
}
struct Picker {
    chat: i64,
    generation: u64,
    session: u64,
    send_right: Option<bool>,
    lease: Lease,
    dialog: Option<DialogId>,
    focus: FocusHandle,
    title: String,
    screen: Screen,
    waiting: Option<Waiting>,
    packs: Option<Page<Pack>>,
    pack: Option<Pack>,
    choices: Option<Page<Choice>>,
    review: Option<Review>,
    preview: Preview,
    error: Option<String>,
    submitted: Option<u64>,
    outcome: Option<Outcome>,
}
struct Pending {
    generation: u64,
    token: u64,
    lease: Lease,
    outcome: Outcome,
    close_requested: bool,
}
#[derive(Default)]
pub(super) struct StickerPicker {
    sequence: u64,
    current: Option<Picker>,
    pending: HashMap<i64, Pending>,
    closing_dialogs: Vec<DialogId>,
    // One bounded local decoder, even when its original review is dismissed.
    preview_inflight: Option<(u64, u64, u64)>,
    notices: HashMap<i64, (String, bool)>,
}
impl StickerPicker {
    pub(super) fn active(&self) -> bool {
        self.current.is_some()
    }
    pub(super) fn work_active(&self) -> bool {
        self.active() || !self.pending.is_empty()
    }
    pub(super) fn switch_busy(&self) -> bool {
        self.work_active() || self.preview_inflight.is_some()
    }
    pub(super) fn reviewing(&self, chat: i64) -> bool {
        self.current.as_ref().is_some_and(|p| p.chat == chat) || self.pending.contains_key(&chat)
    }
    pub(super) fn sending(&self, chat: i64) -> bool {
        self.pending.contains_key(&chat)
    }
    fn claim_preview(&mut self, owner: (u64, u64, u64)) -> bool {
        if self.preview_inflight.is_some() {
            return false;
        }
        self.preview_inflight = Some(owner);
        true
    }
    fn finish_preview(&mut self, owner: (u64, u64, u64)) -> bool {
        if self.preview_inflight != Some(owner) {
            return false;
        }
        self.preview_inflight = None;
        true
    }
    fn current(&self, generation: u64) -> Option<&Picker> {
        self.current
            .as_ref()
            .filter(|p| p.generation == generation && p.dialog.is_some())
    }
}
impl Attachments {
    pub(crate) fn sticker_picker_active(&self) -> bool {
        self.stickers.active()
    }
    pub(crate) fn sticker_work_active(&self) -> bool {
        self.stickers.work_active()
    }
    pub(crate) fn sticker_blocks_person_in(&self, chat: i64) -> bool {
        self.stickers.active() || self.stickers.sending(chat)
    }
}
fn status(outcome: &Outcome) -> (String, bool) {
    match outcome {
        Outcome::Submitting => ("Waiting for Telegram to accept the sticker…".into(), false),
        Outcome::Pending => ("Sticker pending delivery…".into(), false),
        Outcome::Delivered { .. } => ("Telegram confirmed sticker sent".into(), false),
        Outcome::Rejected(reason) => (format!("Sticker not sent. {reason}"), true),
        Outcome::Unverified(reason) => (
            format!("Sticker delivery unverified. Do not resend. {reason}"),
            true,
        ),
    }
}
impl Desktop {
    pub(crate) fn sticker_catalog_available(&self, chat: i64, cx: &App) -> bool {
        let inbox = self.inbox.read(cx);
        let list = inbox.delegate();
        list.forum_available(chat) == Some(false)
            && list.member_kind(chat) != Some(telegram_core::members::MemberKind::Channel)
            && (list.can_send_sticker(chat) == Some(true) || list.can_send(chat) == Some(true))
    }
    fn sticker_context(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(chat)
            && self.sticker_catalog_available(chat, cx)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.active()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.discovery.global_open.is_none()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.voice_recorder.sending(chat)
            && !self.attachments.video_work_active()
            && !self.attachments.album_work_active()
            && !self.attachments.choosing_file()
            && !self.attachments.drafts.contains_key(&chat)
            && !self.attachments.albums.contains_key(&chat)
            && !self.exports.busy()
            && !self.conversation.is_sending(chat)
            && !self.quote_ui.busy_in(chat)
            && !self.scoped_chat_busy(chat)
            && !self.message_tools.intents.contains_key(&chat)
            && !self.edit_request_in(chat)
            && !self
                .message_tools
                .edits_pending
                .iter()
                .any(|t| t.chat == chat)
            && !self.poll_creation.submitted_in(chat)
            && !self.poll_stop.blocks_typing(chat)
            && !self.polls.blocks_typing(chat)
            && !self.text_delivery.submitted_in(chat)
            && self.photo_viewer.available()
            && !self.video_viewer.active()
    }
    pub(super) fn may_select_sticker(&self, chat: i64, cx: &App) -> bool {
        self.sticker_context(chat, cx)
            && !self.attachments.reviewing(chat)
            && !self.attachments.stickers.active()
            && self.attachments.stickers.pending.len() < 2
    }
    fn sticker_visible(&self, generation: u64, w: &mut Window, cx: &mut App) -> bool {
        self.attachments
            .stickers
            .current(generation)
            .is_some_and(|p| {
                p.session == self.session_id()
                    && p.send_right == self.inbox.read(cx).delegate().can_send_sticker(p.chat)
                    && self.sticker_context(p.chat, cx)
                    && w.has_active_dialog(cx)
                    && !w.has_active_sheet(cx)
                    && w.is_window_active()
                    && w.visibility().is_visible()
                    && !(Self::narrow(w) && self.show_inbox)
            })
    }
    pub(super) fn open_sticker_picker(
        &mut self,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_select_sticker(chat, cx)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || (Self::narrow(w) && self.show_inbox)
        {
            return;
        }
        let Some(generation) = self.attachments.stickers.sequence.checked_add(1) else {
            return;
        };
        self.attachments.stickers.sequence = generation;
        let permit = SP::new(chat, generation);
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.stop_outgoing_typing();
        self.suspend_sponsored(cx);
        self.exports.invalidate();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        if !self.command(
            Command::StickerPicker(SC::Open {
                chat_id: chat,
                generation,
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        let title = self
            .inbox
            .read(cx)
            .delegate()
            .title(chat)
            .unwrap_or("Conversation")
            .to_owned();
        self.attachments.stickers.notices.remove(&chat);
        self.attachments.stickers.current = Some(Picker {
            chat,
            generation,
            session: self.session_id(),
            send_right: self.inbox.read(cx).delegate().can_send_sticker(chat),
            lease: Lease(permit),
            dialog: None,
            focus: cx.focus_handle().tab_stop(true),
            title,
            screen: Screen::Packs,
            waiting: Some(Waiting::Packs(0)),
            packs: None,
            pack: None,
            choices: None,
            review: None,
            preview: Preview::Unopened,
            error: None,
            submitted: None,
            outcome: None,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| StickerPanel {
            owner: owner.downgrade(),
            generation,
            _update: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let id = w.open_dialog(cx, move |dialog, w, _| {
            let close = weak.clone();
            let width = (f32::from(w.viewport_size().width) - 40.).clamp(220., 500.);
            dialog
                .title("Stickers")
                .width(px(width))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ =
                        close.update(cx, |v, cx| v.dismiss_sticker_picker(generation, false, cx));
                })
        });
        if let Some(p) = self.attachments.stickers.current.as_mut() {
            p.dialog = Some(id);
        }
        cx.notify();
    }
    fn dismiss_sticker_picker(
        &mut self,
        generation: u64,
        close_dialog: bool,
        cx: &mut Context<Self>,
    ) {
        if !self
            .attachments
            .stickers
            .current
            .as_ref()
            .is_some_and(|p| p.generation == generation)
        {
            return;
        }
        let p = self.attachments.stickers.current.take().unwrap();
        p.lease.0.revoke();
        if close_dialog && let Some(id) = p.dialog {
            self.attachments.stickers.closing_dialogs.push(id);
        }
        let should_close = if let Some(pending) = self
            .attachments
            .stickers
            .pending
            .get_mut(&p.chat)
            .filter(|q| q.generation == generation)
        {
            pending.lease.0.revoke();
            let send = !pending.close_requested;
            pending.close_requested = true;
            send
        } else {
            p.screen != Screen::Closed
        };
        if should_close {
            let _ = self.command(
                Command::StickerPicker(SC::Close {
                    chat_id: p.chat,
                    generation,
                }),
                cx,
            );
        }
        cx.notify();
    }
    fn close_sticker_dialog(&mut self, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_sticker_picker(generation, true, cx);
        self.close_retired_sticker_dialogs(w, cx);
    }
    fn close_retired_sticker_dialogs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        for id in std::mem::take(&mut self.attachments.stickers.closing_dialogs) {
            w.close_dialog_by_id(id, cx);
        }
    }
    pub(crate) fn revoke_sticker_scope(&mut self, cx: &mut Context<Self>) {
        if let Some(generation) = self
            .attachments
            .stickers
            .current
            .as_ref()
            .map(|p| p.generation)
        {
            self.dismiss_sticker_picker(generation, true, cx);
        }
    }
    pub(crate) fn reconcile_sticker_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(generation) = self
            .attachments
            .stickers
            .current
            .as_ref()
            .map(|p| p.generation)
            && !self.sticker_visible(generation, w, cx)
        {
            self.dismiss_sticker_picker(generation, true, cx);
        }
        self.close_retired_sticker_dialogs(w, cx);
    }
    fn change_sticker_page(
        &mut self,
        generation: u64,
        waiting: Waiting,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sticker_visible(generation, w, cx) {
            return;
        }
        let Some(p) = self.attachments.stickers.current(generation).filter(|p| {
            p.waiting.is_none()
                && p.submitted.is_none()
                && p.screen != Screen::Closed
                && p.lease.0.is_allowed()
        }) else {
            return;
        };
        let chat = p.chat;
        let (command, screen) = match waiting {
            Waiting::Packs(offset)
                if p.packs.as_ref().is_some_and(|q| {
                    Some(offset) == q.next || Some(offset) == q.previous || offset == q.offset
                }) =>
            {
                (
                    SC::PagePacks {
                        chat_id: chat,
                        generation,
                        offset,
                    },
                    Screen::Packs,
                )
            }
            Waiting::Stickers(pack_id, offset)
                if p.pack.as_ref().is_some_and(|pack| pack.id == pack_id)
                    && p.choices.as_ref().is_some_and(|q| {
                        Some(offset) == q.next || Some(offset) == q.previous || offset == q.offset
                    }) =>
            {
                (
                    SC::PageStickers {
                        chat_id: chat,
                        generation,
                        pack_id,
                        offset,
                    },
                    Screen::Stickers,
                )
            }
            Waiting::Stickers(pack_id, 0)
                if p.screen == Screen::Packs
                    && p.packs
                        .as_ref()
                        .is_some_and(|q| q.rows.iter().any(|pack| pack.id == pack_id)) =>
            {
                (
                    SC::OpenPack {
                        chat_id: chat,
                        generation,
                        pack_id,
                    },
                    Screen::Stickers,
                )
            }
            Waiting::Review(pack_id, sticker_id)
                if p.screen == Screen::Stickers
                    && p.pack.as_ref().is_some_and(|pack| pack.id == pack_id)
                    && p.choices
                        .as_ref()
                        .is_some_and(|q| q.rows.iter().any(|c| c.id == sticker_id)) =>
            {
                (
                    SC::Review {
                        chat_id: chat,
                        generation,
                        pack_id,
                        sticker_id,
                    },
                    Screen::Review,
                )
            }
            _ => return,
        };
        let selected_pack =
            if matches!(waiting, Waiting::Stickers(_, 0)) && p.screen == Screen::Packs {
                if let Waiting::Stickers(id, _) = waiting {
                    p.packs
                        .as_ref()
                        .and_then(|q| q.rows.iter().find(|r| r.id == id))
                        .cloned()
                } else {
                    None
                }
            } else {
                None
            };
        if !self.command(Command::StickerPicker(command), cx) {
            return;
        }
        let p = self.attachments.stickers.current.as_mut().unwrap();
        if screen == Screen::Packs {
            p.pack = None;
            p.choices = None;
        }
        if let Some(pack) = selected_pack {
            p.pack = Some(pack);
            p.choices = None;
        }
        p.screen = screen;
        p.waiting = Some(waiting);
        p.error = None;
        p.review = None;
        p.preview = Preview::Unopened;
        cx.notify();
    }
    fn preview_cached_sticker(&mut self, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sticker_visible(generation, w, cx) {
            return;
        }
        let Some((review, cached)) = self
            .attachments
            .stickers
            .current(generation)
            .filter(|p| {
                p.screen == Screen::Review
                    && p.waiting.is_none()
                    && matches!(p.preview, Preview::Unopened)
                    && p.lease.0.is_allowed()
            })
            .and_then(|p| p.review.clone())
            .and_then(|r| r.cached.clone().map(|c| (r, c)))
        else {
            return;
        };
        let session = self.session_id();
        let preview_owner = (session, generation, review.token);
        if !self.attachments.stickers.claim_preview(preview_owner) {
            return;
        }
        self.attachments.stickers.current.as_mut().unwrap().preview = Preview::Loading;
        let executor = cx.background_executor().clone();
        cx.spawn_in(w, async move |owner, acx| {
            let proof = cached.clone();
            let choice = review.choice.clone();
            let decoded = executor
                .spawn(async move {
                    decode_cached_sticker(&proof.proof, proof.file_id, choice.width, choice.height)
                })
                .await;
            let _ = owner.update_in(acx, |v, w, cx| {
                // Release only this exact worker, before checking whether its
                // old modal is still visible. An old completion must not
                // paint or unblock a newer worker.
                if !v.attachments.stickers.finish_preview(preview_owner) {
                    return;
                }
                cx.notify();
                if session != v.session_id() || !v.sticker_visible(generation, w, cx) {
                    return;
                }
                let Some(p) = v.attachments.stickers.current.as_mut().filter(|p| {
                    p.generation == generation
                        && p.screen == Screen::Review
                        && matches!(p.preview, Preview::Loading)
                        && p.review.as_ref().is_some_and(|r| {
                            r.token == review.token
                                && r.choice == review.choice
                                && r.cached.as_ref().is_some_and(|c| {
                                    c.file_id == cached.file_id && c.proof == cached.proof
                                })
                        })
                }) else {
                    return;
                };
                p.preview = match decoded {
                    Ok(image) => Preview::Ready(image),
                    Err(reason) => Preview::Failed(reason),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn confirm_sticker(&mut self, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sticker_visible(generation, w, cx) {
            return;
        }
        let Some(p) = self.attachments.stickers.current(generation).filter(|p| {
            p.screen == Screen::Review
                && p.waiting.is_none()
                && p.submitted.is_none()
                && !matches!(p.preview, Preview::Loading | Preview::Failed(_))
                && p.lease.0.is_allowed()
        }) else {
            return;
        };
        let Some(review) = p.review.as_ref().filter(|r| r.choice.sendable) else {
            return;
        };
        let (chat, token, permit) = (p.chat, review.token, p.lease.0.clone());
        if p.send_right != Some(true) {
            return;
        }
        if self.attachments.stickers.pending.contains_key(&chat) {
            return;
        }
        if !self.command(
            Command::StickerPicker(SC::Confirm {
                chat_id: chat,
                generation,
                token,
                permit: permit.clone(),
            }),
            cx,
        ) {
            return;
        }
        self.attachments.stickers.pending.insert(
            chat,
            Pending {
                generation,
                token,
                lease: Lease(permit),
                outcome: Outcome::Submitting,
                close_requested: false,
            },
        );
        let p = self.attachments.stickers.current.as_mut().unwrap();
        p.submitted = Some(token);
        p.screen = Screen::Delivery;
        p.outcome = Some(Outcome::Submitting);
        p.waiting = None;
        p.preview = Preview::Unopened;
        p.focus.focus(w, cx);
        cx.notify();
    }
    pub(crate) fn receive_sticker_picker(
        &mut self,
        event: SE,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SE::Delivery {
            chat_id: chat,
            generation,
            token,
            outcome,
        } = event
        {
            let Some(pending) = self
                .attachments
                .stickers
                .pending
                .get_mut(&chat)
                .filter(|p| p.generation == generation && p.token == token)
            else {
                return;
            };
            // Never regress a physically handed-off/unknown owner to a prior state.
            if matches!(pending.outcome, Outcome::Unverified(_)) && !outcome.definitive()
                || matches!(pending.outcome, Outcome::Pending)
                    && matches!(outcome, Outcome::Submitting)
            {
                return;
            }
            pending.outcome = outcome.clone();
            if outcome.definitive() {
                self.attachments.stickers.pending.remove(&chat);
                if self.attachments.stickers.notices.len() >= 16 {
                    self.attachments.stickers.notices.clear();
                }
                self.attachments
                    .stickers
                    .notices
                    .insert(chat, status(&outcome));
            }
            if let Some(p) = self.attachments.stickers.current.as_mut().filter(|p| {
                p.chat == chat && p.generation == generation && p.submitted == Some(token)
            }) {
                p.outcome = Some(outcome);
                p.screen = Screen::Delivery;
            }
            cx.notify();
            return;
        }
        let (chat, generation) = match &event {
            SE::Packs {
                chat_id,
                generation,
                ..
            }
            | SE::Stickers {
                chat_id,
                generation,
                ..
            }
            | SE::Review {
                chat_id,
                generation,
                ..
            }
            | SE::Closed {
                chat_id,
                generation,
                ..
            } => (*chat_id, *generation),
            SE::Delivery { .. } => unreachable!(),
        };
        if !self
            .attachments
            .stickers
            .current(generation)
            .is_some_and(|p| p.chat == chat)
        {
            return;
        }
        if !self.sticker_visible(generation, w, cx) {
            self.close_sticker_dialog(generation, w, cx);
            return;
        }
        let p = self.attachments.stickers.current.as_mut().unwrap();
        if p.submitted.is_some() {
            return;
        }
        match event {
            SE::Packs { result, .. } => {
                let Some(Waiting::Packs(offset)) = p.waiting else {
                    return;
                };
                match result {
                    Ok(page) if page.offset == offset => p.packs = Some(page),
                    Ok(_) => return,
                    Err(reason) => p.error = Some(reason),
                }
                p.screen = Screen::Packs;
                p.waiting = None;
            }
            SE::Stickers {
                pack_id, result, ..
            } => {
                let Some(Waiting::Stickers(expected, offset)) = p.waiting else {
                    return;
                };
                if pack_id != expected {
                    return;
                }
                match result {
                    Ok(page) if page.offset == offset => p.choices = Some(page),
                    Ok(_) => return,
                    Err(reason) => p.error = Some(reason),
                }
                p.screen = Screen::Stickers;
                p.waiting = None;
            }
            SE::Review { result, .. } => {
                let Some(Waiting::Review(pack_id, sticker_id)) = p.waiting else {
                    return;
                };
                match result {
                    Ok(review)
                        if review.pack.id == pack_id
                            && review.choice.id == sticker_id
                            && review.token != 0 =>
                    {
                        p.pack = Some(review.pack.clone());
                        p.review = Some(review);
                        p.screen = Screen::Review;
                    }
                    Ok(_) => return,
                    Err(reason) => {
                        p.error = Some(reason);
                        p.screen = Screen::Stickers;
                    }
                }
                p.waiting = None;
                p.preview = Preview::Unopened;
            }
            SE::Closed { reason, .. } => {
                p.screen = Screen::Closed;
                p.waiting = None;
                p.review = None;
                p.preview = Preview::Unopened;
                p.error = Some(reason);
                p.lease.0.revoke();
            }
            SE::Delivery { .. } => unreachable!(),
        }
        p.focus.focus(w, cx);
        cx.notify();
    }
    pub(crate) fn sticker_status(&self, chat: i64) -> Option<(String, bool)> {
        if self.discovery.search.is_some()
            || self
                .attachments
                .stickers
                .current
                .as_ref()
                .is_some_and(|p| p.chat == chat)
        {
            return None;
        }
        self.attachments
            .stickers
            .pending
            .get(&chat)
            .map(|p| status(&p.outcome))
            .or_else(|| self.attachments.stickers.notices.get(&chat).cloned())
    }
}

struct StickerPanel {
    owner: WeakEntity<Desktop>,
    generation: u64,
    _update: Subscription,
}
fn label(choice: &Choice) -> String {
    if choice.emoji.is_empty() {
        format!("Sticker {}", choice.ordinal)
    } else {
        format!("Sticker {} · {}", choice.ordinal, choice.emoji)
    }
}
fn muted(value: impl Into<SharedString>, cx: &App) -> Div {
    let value: SharedString = value.into();
    div()
        .flex_shrink_0()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(value)
}
impl StickerPanel {
    fn button(
        &self,
        id: &'static str,
        text: &'static str,
        waiting: Waiting,
        disabled: bool,
    ) -> Button {
        let owner = self.owner.clone();
        let generation = self.generation;
        Button::new(id)
            .label(text)
            .small()
            .disabled(disabled)
            .on_click(move |_, w, cx| {
                let _ = owner.update(cx, |v, cx| {
                    v.change_sticker_page(generation, waiting, w, cx)
                });
            })
    }
    fn pagination<T>(&self, page: &Page<T>, waiting: bool, pack: Option<i64>, cx: &App) -> Div {
        let command = |offset| match pack {
            Some(id) => Waiting::Stickers(id, offset),
            None => Waiting::Packs(offset),
        };
        let start = if page.rows.is_empty() {
            0
        } else {
            page.offset + 1
        };
        let end = page.offset + page.rows.len();
        h_flex()
            .flex_shrink_0()
            .gap_2()
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{start}–{end} of {} shown", page.total)),
            )
            .child(self.button(
                "sticker-previous",
                "Previous",
                command(page.previous.unwrap_or(0)),
                waiting || page.previous.is_none(),
            ))
            .child(self.button(
                "sticker-next",
                "Next",
                command(page.next.unwrap_or(0)),
                waiting || page.next.is_none(),
            ))
    }
}
impl Render for StickerPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = v_flex().gap_3().min_w_0().flex_shrink_0();
        let Some(owner) = self.owner.upgrade() else {
            return base.into_any_element();
        };
        let app = owner.read(cx);
        let Some(p) = app.attachments.stickers.current(self.generation) else {
            return base.into_any_element();
        };
        let busy = p.waiting.is_some();
        let reserved = if p.send_right == Some(true) {
            350.
        } else {
            390.
        };
        let height = (f32::from(w.viewport_size().height) - reserved).clamp(108., 320.);
        let mut body = base
            .id("sticker-picker-region")
            .track_focus(&p.focus)
            .role(Role::Region)
            .aria_label(format!("Installed sticker picker for {}", p.title))
            .when(!matches!(p.screen, Screen::Packs | Screen::Stickers), |v| {
                v.child(
                    div()
                        .font_semibold()
                        .flex_shrink_0()
                        .truncate()
                        .child(p.title.clone()),
                )
            })
            .when(p.send_right != Some(true), |v| {
                v.child(
                    muted(
                        "Read-only catalog. Sending stickers is unavailable in this chat.",
                        cx,
                    )
                    .id("sticker-read-only")
                    .role(Role::Label)
                    .aria_value("Read-only catalog. Sending stickers is unavailable in this chat.")
                    .test_support(),
                )
            })
            .when_some(p.error.clone(), |v, e| {
                v.child(
                    div()
                        .id("sticker-picker-error")
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(e)
                        .test_support(),
                )
            });
        if p.screen == Screen::Packs {
            body = body.child(muted(
                "Installed regular sticker packs. Select a pack to browse its stickers.",
                cx,
            ));
            if let Some(page) = p.packs.as_ref() {
                let mut rows = v_flex()
                    .id("sticker-pack-list")
                    .role(Role::List)
                    .aria_label("Installed sticker packs")
                    .gap_1();
                for pack in &page.rows {
                    let weak = self.owner.clone();
                    let generation = self.generation;
                    let id = pack.id;
                    rows = rows.child(
                        h_flex()
                            .id(("sticker-pack-row", id as u64))
                            .role(Role::ListItem)
                            .flex_shrink_0()
                            .gap_2()
                            .items_center()
                            .px_1()
                            .py_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div().font_semibold().truncate().child(pack.title.clone()),
                                    )
                                    .child(muted(format!("{} stickers", pack.count), cx)),
                            )
                            .child(
                                Button::new(("sticker-pack", id as u64))
                                    .label("Open")
                                    .small()
                                    .disabled(busy)
                                    .accessibility_label(format!(
                                        "Open sticker pack {}",
                                        pack.title
                                    ))
                                    .on_click(move |_, w, cx| {
                                        let _ = weak.update(cx, |v, cx| {
                                            v.change_sticker_page(
                                                generation,
                                                Waiting::Stickers(id, 0),
                                                w,
                                                cx,
                                            )
                                        });
                                    }),
                            )
                            .test_support(),
                    );
                }
                body = body
                    .child(
                        div()
                            .min_h_0()
                            .max_h(px(height))
                            .overflow_y_scrollbar()
                            .child(rows),
                    )
                    .child(self.pagination(page, busy, None, cx))
                    .when(page.rows.is_empty() && !busy, |v| {
                        v.child(muted(
                            "No installed regular sticker packs are available.",
                            cx,
                        ))
                    })
                    .when(page.limited || page.native_count > page.total, |v| {
                        v.child(muted(
                            "Only part of the installed pack catalog is available here.",
                            cx,
                        ))
                    });
            }
        } else if p.screen == Screen::Stickers {
            if let Some(pack) = p.pack.as_ref() {
                body=body.child(div().font_semibold().flex_shrink_0().child(pack.title.clone())).child(muted("Emoji labels identify entries, not sticker images. Choose an entry to review it.",cx));
                if let Some(page) = p.choices.as_ref() {
                    let mut rows = v_flex()
                        .id("sticker-choice-list")
                        .role(Role::List)
                        .aria_label("Regular stickers in the selected pack")
                        .gap_1();
                    for choice in &page.rows {
                        let weak = self.owner.clone();
                        let generation = self.generation;
                        let (pack_id, id) = (pack.id, choice.id);
                        rows = rows.child(
                            h_flex()
                                .id(("sticker-choice-row", id as u64))
                                .role(Role::ListItem)
                                .flex_shrink_0()
                                .gap_2()
                                .items_center()
                                .px_1()
                                .py_2()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(div().font_semibold().child(label(choice)))
                                        .child(muted(
                                            format!(
                                                "{} × {} px · {}",
                                                choice.width,
                                                choice.height,
                                                if choice.sendable {
                                                    "Static WebP"
                                                } else {
                                                    "Not available to send"
                                                }
                                            ),
                                            cx,
                                        )),
                                )
                                .child(
                                    Button::new(("sticker-choice", id as u64))
                                        .label("Review")
                                        .small()
                                        .disabled(busy)
                                        .accessibility_label(format!(
                                            "Review {} in {}",
                                            label(choice),
                                            pack.title
                                        ))
                                        .on_click(move |_, w, cx| {
                                            let _ = weak.update(cx, |v, cx| {
                                                v.change_sticker_page(
                                                    generation,
                                                    Waiting::Review(pack_id, id),
                                                    w,
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                                .test_support(),
                        );
                    }
                    body=body.child(div().min_h_0().max_h(px(height)).overflow_y_scrollbar().child(rows)).child(self.pagination(page,busy,Some(pack.id),cx)).when(page.rows.is_empty()&&!busy,|v|v.child(muted("No supported static stickers in this pack.",cx))).when(page.limited||page.native_count>page.total,|v|v.child(muted("Unsupported entries or results beyond the catalog limit are not shown.",cx)));
                }
            }
        } else if p.screen == Screen::Review {
            if let Some(review) = p.review.as_ref() {
                let selected = &review.choice;
                body = body
                    .child(
                        div()
                            .font_semibold()
                            .flex_shrink_0()
                            .child(review.pack.title.clone()),
                    )
                    .child(
                        div()
                            .id("sticker-review-label")
                            .flex_shrink_0()
                            .text_lg()
                            .font_semibold()
                            .child(label(selected))
                            .test_support(),
                    )
                    .child(muted(
                        format!("{} × {} px · Static WebP", selected.width, selected.height),
                        cx,
                    ));
                match &p.preview {
                    Preview::Unopened if review.cached.is_some() => {
                        let weak = self.owner.clone();
                        let generation = self.generation;
                        let other_worker = app.attachments.stickers.preview_inflight.is_some();
                        body = body.child(
                            Button::new("sticker-cached-preview")
                                .label(if other_worker {
                                    "Waiting for previous preview…"
                                } else {
                                    "View cached image"
                                })
                                .disabled(other_worker)
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |v, cx| {
                                        v.preview_cached_sticker(generation, w, cx)
                                    });
                                }),
                        );
                    }
                    Preview::Unopened => {
                        let explanation = "No verified image in the local cache. Sending uses the exact selected pack entry.";
                        body = body.child(
                            muted(explanation, cx)
                                .id("sticker-preview-unavailable")
                                .role(Role::Label)
                                .aria_value(explanation)
                                .test_support(),
                        );
                    }
                    Preview::Loading => {
                        body = body.child(muted("Checking the cached image…", cx));
                    }
                    Preview::Ready(decoded) => {
                        let scale = (180. / decoded.width.max(decoded.height) as f32).min(1.);
                        body = body.child(
                            div()
                                .id("sticker-cached-image")
                                .flex_shrink_0()
                                .role(Role::Image)
                                .aria_label(format!(
                                    "Verified cached {}, {} by {} pixels",
                                    label(selected),
                                    decoded.width,
                                    decoded.height
                                ))
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(
                                    img(decoded.image.clone())
                                        .w(px(decoded.width as f32 * scale))
                                        .h(px(decoded.height as f32 * scale)),
                                )
                                .test_support(),
                        );
                    }
                    Preview::Failed(reason) => {
                        body = body.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child(format!("Could not verify the cached sticker. {reason}")),
                        );
                    }
                }
                if let Some(reason) = review.explanation.as_ref() {
                    body = body.child(muted(reason.clone(), cx));
                }
                if p.send_right == Some(true) && review.choice.sendable {
                    body = body.child(muted("Nothing is sent until you confirm Send sticker.", cx));
                }
            }
        } else if p.screen == Screen::Delivery {
            if let Some(outcome) = p.outcome.as_ref() {
                let (text, error) = status(outcome);
                body = body.child(
                    div()
                        .id("sticker-delivery-state")
                        .text_sm()
                        .text_color(if error {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(text)
                        .test_support(),
                );
            }
        }
        if busy {
            body = body.child(
                div()
                    .id("sticker-picker-loading")
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Checking Telegram…")
                    .test_support(),
            );
        }
        let mut footer = h_flex().gap_2().justify_end().flex_wrap().flex_shrink_0();
        let weak = self.owner.clone();
        let generation = self.generation;
        footer = footer.child(
            Button::new("sticker-close")
                .ghost()
                .label(if p.submitted.is_some() {
                    "Close"
                } else {
                    "Cancel"
                })
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |v, cx| v.close_sticker_dialog(generation, w, cx));
                }),
        );
        if p.screen == Screen::Stickers {
            if let Some(page) = p.packs.as_ref() {
                footer = footer.child(self.button(
                    "sticker-back-packs",
                    "Installed packs",
                    Waiting::Packs(page.offset),
                    busy,
                ));
            }
        }
        if p.screen == Screen::Review {
            if let (Some(pack), Some(page)) = (p.pack.as_ref(), p.choices.as_ref()) {
                footer = footer.child(self.button(
                    "sticker-back-choices",
                    "Back",
                    Waiting::Stickers(pack.id, page.offset),
                    busy,
                ));
            }
            if let Some(review) = p.review.as_ref() {
                let weak = self.owner.clone();
                let generation = self.generation;
                footer = footer.child(
                    Button::new("sticker-send")
                        .primary()
                        .label("Send sticker")
                        .disabled(
                            busy || p.send_right != Some(true)
                                || !review.choice.sendable
                                || !p.lease.0.is_allowed()
                                || matches!(p.preview, Preview::Loading | Preview::Failed(_)),
                        )
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| v.confirm_sticker(generation, w, cx));
                        }),
                );
            }
        }
        body.child(footer).into_any_element()
    }
}

#[cfg(test)]
mod preview_tests {
    use super::StickerPicker;
    #[test]
    fn cached_decoder_slot_is_shared_and_only_exact_completion_releases_it() {
        let mut state = StickerPicker::default();
        let first = (1, 2, 3);
        let next = (1, 4, 5);
        assert!(state.claim_preview(first));
        // Dismissing/navigating changes only current; not the worker slot.
        state.current = None;
        assert!(!state.claim_preview(next));
        assert!(!state.finish_preview((0, 2, 3)));
        assert!(!state.finish_preview(next));
        assert_eq!(state.preview_inflight, Some(first));
        assert!(
            state.switch_busy(),
            "a dismissed local preview decoder must finish before switching"
        );

        assert!(state.finish_preview(first));
        assert!(state.claim_preview(next));
        assert!(!state.finish_preview(first));
        assert_eq!(state.preview_inflight, Some(next));
        assert!(state.finish_preview(next));
        assert!(state.preview_inflight.is_none());
    }
}
