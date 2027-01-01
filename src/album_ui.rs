//! Ordered local JPEG review and exact native item outcomes, never optimistic
//! upload success. A submitted album is retained even when its chat is hidden.
use super::*;
use telegram_core::{
    album_upload::{Command as A, Event as E, ItemStatus as I, Outcome as O, Permit},
    media::{SelectedAlbum, album_caption_valid},
};

struct Lease(Permit);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
enum Phase {
    Local,
    Checking {
        generation: u64,
        lease: Lease,
    },
    Ready {
        generation: u64,
        token: u64,
        lease: Lease,
    },
    Submitted {
        generation: u64,
        token: u64,
        lease: Lease,
        cancel_requested: bool,
        items: Vec<I>,
    },
    Settled {
        items: Vec<I>,
        grouped: bool,
    },
}
struct Photo {
    name: String,
    summary: String,
    preview: ReviewImage,
}
pub(super) struct AlbumDraft {
    proof: SelectedAlbum,
    photos: Vec<Photo>,
    pub(super) caption: Entity<TextareaState>,
    _change: Subscription,
    phase: Phase,
}
impl AlbumDraft {
    pub(super) fn sending(&self) -> bool {
        matches!(self.phase, Phase::Submitted { .. })
    }
    fn review_active(&self) -> bool {
        matches!(self.phase, Phase::Checking { .. } | Phase::Ready { .. })
    }
    pub(super) fn active_work(&self) -> bool {
        self.review_active() || self.sending()
    }
}
impl Attachments {
    pub(crate) fn album_review_active(&self) -> bool {
        self.albums.values().any(AlbumDraft::review_active)
    }
    pub(crate) fn album_work_active(&self) -> bool {
        self.albums.values().any(AlbumDraft::active_work)
    }
    pub(crate) fn album_sending(&self, chat: i64) -> bool {
        self.albums.get(&chat).is_some_and(AlbumDraft::sending)
    }
    pub(crate) fn album_blocks_person_in(&self, chat: i64) -> bool {
        self.album_review_active() || self.album_sending(chat)
    }
    fn revoke_album_reviews(&mut self) -> Vec<(i64, u64)> {
        let mut cancelled = Vec::new();
        for (&chat, d) in &mut self.albums {
            match &mut d.phase {
                Phase::Checking { generation, .. } | Phase::Ready { generation, .. } => {
                    cancelled.push((chat, *generation));
                    d.phase = Phase::Local;
                }
                Phase::Submitted {
                    generation,
                    lease,
                    cancel_requested,
                    ..
                } if !*cancel_requested => {
                    lease.0.revoke();
                    *cancel_requested = true;
                    cancelled.push((chat, *generation));
                }
                _ => {}
            }
        }
        cancelled
    }
}
fn pick_album(paths: Vec<PathBuf>) -> Result<(SelectedAlbum, Vec<Photo>), &'static str> {
    let (proof, previews) = SelectedAlbum::select_jpegs(&paths)?;
    let mut photos = Vec::with_capacity(previews.len());
    for p in previews {
        let summary = format!("{} × {} · {}", p.width, p.height, bytes(p.size));
        let mut rgba = image::RgbaImage::from_raw(p.image.width, p.image.height, p.image.rgba)
            .ok_or("The album preview is invalid.")?;
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2)
        }
        photos.push(Photo {
            name: p.name,
            summary,
            preview: ReviewImage {
                image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
                width: p.image.width,
                height: p.image.height,
            },
        });
    }
    Ok((proof, photos))
}
impl Desktop {
    fn album_allowed(&self, chat: i64, cx: &App) -> bool {
        self.can_attach_kind(chat, MediaKind::Photo, cx)
            && self.workspace_ready()
            && self.inbox.read(cx).delegate().can_send_photo_album(chat) == Some(true)
            && !self.attachments.video_review_active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.text_delivery.submitted_in(chat)
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.exports.busy()
            && !self.poll_creation.submitted_in(chat)
            && !self.poll_stop.blocks_typing(chat)
            && !self.polls.blocks_typing(chat)
    }
    fn album_visible(&self, chat: i64, w: &mut Window, cx: &mut App) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.contacts.export_scope_blocked()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !(Self::narrow(w) && self.show_inbox)
    }
    fn album_scope(&self, chat: i64, w: &mut Window, cx: &mut App) -> bool {
        self.album_allowed(chat, cx) && self.album_visible(chat, w, cx)
    }
    pub(super) fn may_select_album(&self, chat: i64, cx: &App) -> bool {
        self.album_allowed(chat, cx)
            && !self.attachments.reviewing(chat)
            && !self.attachments.album_review_active()
            && self.attachments.picker_pending.is_none()
            && self.attachments.albums.len() < 2
    }
    pub(super) fn choose_album(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.may_select_album(chat, cx) || !self.album_scope(chat, w, cx) {
            return;
        }
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.suspend_sponsored(cx);
        self.stop_outgoing_typing();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        let Some(token) = self.attachments.picker_sequence.checked_add(1) else {
            return;
        };
        self.attachments.picker_sequence = token;
        let epoch = self.session_id();
        self.attachments.picker = Some((token, chat));
        self.attachments.picker_pending = Some((epoch, token));
        self.attachments.errors.remove(&chat);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select 2–10 JPEG photos".into()),
        });
        let executor = cx.background_executor().clone();
        cx.spawn_in(w, async move |view, acx| {
            let result = match picked.await {
                Ok(Ok(None)) => Ok(None),
                Ok(Ok(Some(paths))) => {
                    executor
                        .spawn(async move { pick_album(paths).map(Some) })
                        .await
                }
                _ => Err("Couldn’t open the file picker. Try again."),
            };
            let _ = view.update_in(acx, |this, w, cx| {
                if this.attachments.picker_pending == Some((epoch, token)) {
                    this.attachments.picker_pending = None;
                    cx.notify();
                }
                if this.session_id() != epoch || this.attachments.picker != Some((token, chat)) {
                    return;
                }
                this.attachments.invalidate_picker();
                if this.may_select_album(chat, cx) && this.album_scope(chat, w, cx) {
                    match result {
                        Ok(Some((proof, photos))) => this.install_album(chat, proof, photos, w, cx),
                        Ok(None) => {}
                        Err(reason) => {
                            this.attachments.errors.insert(chat, reason.into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn install_album(
        &mut self,
        chat: i64,
        proof: SelectedAlbum,
        photos: Vec<Photo>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.suspend_sponsored(cx);
        let caption = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 3)
                .placeholder("Caption for the first photo (optional)")
        });
        let _change = cx.observe(&caption, |_, _, cx| cx.notify());
        self.attachments.albums.insert(
            chat,
            AlbumDraft {
                proof,
                photos,
                caption,
                _change,
                phase: Phase::Local,
            },
        );
        self.attachments.focus_caption(chat, w, cx);
        cx.notify();
    }
    fn reorder_album(
        &mut self,
        chat: i64,
        a: usize,
        b: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.album_scope(chat, w, cx) {
            return;
        }
        let Some(d) = self
            .attachments
            .albums
            .get_mut(&chat)
            .filter(|d| matches!(d.phase, Phase::Local))
        else {
            return;
        };
        if d.proof.swap(a, b) {
            d.photos.swap(a, b);
            cx.notify();
        }
    }
    pub(crate) fn review_album(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.album_scope(chat, w, cx) || self.attachments.album_review_active() {
            return;
        }
        let Some(d) = self
            .attachments
            .albums
            .get(&chat)
            .filter(|d| matches!(d.phase, Phase::Local))
        else {
            return;
        };
        if d.caption.read(cx).is_composing() || !album_caption_valid(&d.caption.read(cx).value()) {
            return;
        }
        let album = d.proof.clone();
        let Some(generation) = self.attachments.album_sequence.checked_add(1) else {
            return;
        };
        self.attachments.album_sequence = generation;
        let permit = Permit::new(chat, generation);
        if self.command(
            Command::AlbumUpload(A::Review {
                chat_id: chat,
                generation,
                permit: permit.clone(),
                album,
            }),
            cx,
        ) {
            self.attachments.errors.remove(&chat);
            self.attachments.albums.get_mut(&chat).unwrap().phase = Phase::Checking {
                generation,
                lease: Lease(permit),
            };
            cx.notify();
        } else {
            permit.revoke();
        }
    }
    pub(crate) fn send_album(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.album_scope(chat, w, cx) {
            return;
        }
        let Some(d) = self.attachments.albums.get(&chat) else {
            return;
        };
        let Phase::Ready {
            generation,
            token,
            lease,
        } = &d.phase
        else {
            return;
        };
        let (generation, token) = (*generation, *token);
        let caption = d.caption.read(cx).value().to_string();
        if !lease.0.is_allowed()
            || d.caption.read(cx).is_composing()
            || !album_caption_valid(&caption)
        {
            return;
        }
        let permit = lease.0.clone();
        if self.command(
            Command::AlbumUpload(A::Confirm {
                chat_id: chat,
                generation,
                token,
                permit,
                caption,
            }),
            cx,
        ) {
            let d = self.attachments.albums.get_mut(&chat).unwrap();
            if let Phase::Ready { lease, .. } = std::mem::replace(&mut d.phase, Phase::Local) {
                d.phase = Phase::Submitted {
                    generation,
                    token,
                    lease,
                    cancel_requested: false,
                    items: vec![I::AwaitingResponse; d.photos.len()],
                };
            }
            cx.notify();
        }
    }
    pub(crate) fn cancel_album(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.album_visible(chat, w, cx) || self.attachments.album_sending(chat) {
            return;
        }
        if let Some(d) = self.attachments.albums.remove(&chat) {
            let generation = match &d.phase {
                Phase::Checking { generation, .. } | Phase::Ready { generation, .. } => {
                    Some(*generation)
                }
                _ => None,
            };
            drop(d);
            if let Some(generation) = generation {
                let _ = self.command(
                    Command::AlbumUpload(A::Cancel {
                        chat_id: chat,
                        generation,
                    }),
                    cx,
                );
            }
            self.attachments.errors.remove(&chat);
            self.focus_conversation(chat, w, cx);
            cx.notify();
        }
    }
    pub(crate) fn revoke_album_scope(&mut self, cx: &mut Context<Self>) {
        for (chat_id, generation) in self.attachments.revoke_album_reviews() {
            let _ = self.command(
                Command::AlbumUpload(A::Cancel {
                    chat_id,
                    generation,
                }),
                cx,
            );
        }
    }
    pub(crate) fn reconcile_outgoing_album(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.attachments.albums.iter().any(|(&chat, d)| {
            (d.review_active()
                || matches!(
                    d.phase,
                    Phase::Submitted {
                        cancel_requested: false,
                        ..
                    }
                ))
                && !self.album_scope(chat, w, cx)
        }) {
            self.revoke_album_scope(cx);
        }
    }
    pub(crate) fn receive_album_upload(
        &mut self,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            E::Ready {
                chat_id: chat,
                generation,
                result,
            } => {
                let scope = self.album_scope(chat, w, cx);
                let Some(d) = self.attachments.albums.get_mut(&chat) else {
                    return;
                };
                if !matches!(&d.phase,Phase::Checking{generation:g,..}if *g==generation) {
                    return;
                }
                let Phase::Checking { lease, .. } = std::mem::replace(&mut d.phase, Phase::Local)
                else {
                    return;
                };
                match result {
                    Ok(token) if scope && lease.0.is_allowed() => {
                        d.phase = Phase::Ready {
                            generation,
                            token,
                            lease,
                        }
                    }
                    Ok(_) => {
                        drop(lease);
                        let _ = self.command(
                            Command::AlbumUpload(A::Cancel {
                                chat_id: chat,
                                generation,
                            }),
                            cx,
                        );
                    }
                    Err(reason) => {
                        self.attachments.errors.insert(chat, reason);
                    }
                }
            }
            E::Result {
                chat_id: chat,
                generation,
                token,
                outcome,
            } => {
                let Some(d) = self.attachments.albums.get_mut(&chat) else {
                    return;
                };
                if !matches!(&d.phase,Phase::Ready{generation:g,token:t,..}|Phase::Submitted{generation:g,token:t,..}if *g==generation&&*t==token)
                {
                    return;
                }
                match outcome {
                    O::Rejected(reason) => {
                        d.phase = Phase::Local;
                        self.attachments.errors.insert(chat, reason);
                    }
                    O::Items {
                        items,
                        settled,
                        grouped,
                    } => {
                        if items.len() != d.photos.len()
                            || !matches!(d.phase, Phase::Submitted { .. })
                        {
                            return;
                        }
                        let exact_settled = items.iter().all(I::definitive);
                        if settled && exact_settled {
                            d.phase = Phase::Settled { items, grouped };
                        } else if let Phase::Submitted { items: old, .. } = &mut d.phase {
                            *old = items;
                        }
                    }
                }
            }
        }
        cx.notify();
    }
    pub(super) fn album_composer(
        &self,
        chat: i64,
        d: &AlbumDraft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let local = matches!(d.phase, Phase::Local);
        let allowed = self.album_allowed(chat, cx);
        let valid =
            album_caption_valid(&d.caption.read(cx).value()) && !d.caption.read(cx).is_composing();
        let items = match &d.phase {
            Phase::Submitted { items, .. } | Phase::Settled { items, .. } => Some(items),
            _ => None,
        };
        let status: String = match &d.phase {
            Phase::Local => "Arrange your photos, then review before sending.".into(),
            Phase::Checking { .. } => "Checking permission with Telegram…".into(),
            Phase::Ready { .. } => {
                "Ready for your confirmation. The caption belongs to photo 1.".into()
            }
            Phase::Submitted { items, .. }
                if items.iter().any(|i| matches!(i, I::Unverified(_))) =>
            {
                "Some item deliveries could not be verified. Do not resend.".into()
            }
            Phase::Submitted { .. } => "Waiting for each photo’s actual Telegram result…".into(),
            Phase::Settled { items, grouped } => format!(
                "{} of {} delivered{}.",
                items
                    .iter()
                    .filter(|i| matches!(i, I::Delivered { .. }))
                    .count(),
                items.len(),
                if *grouped {
                    " together as an album"
                } else {
                    ""
                }
            ),
        };
        let mut rows = v_flex()
            .id("album-photos")
            .max_h(px(148.))
            .overflow_y_scroll()
            .gap_1();
        for (i, p) in d.photos.iter().enumerate() {
            let item = items.and_then(|items| items.get(i));
            let item_label = match item {
                Some(I::AwaitingResponse) => "Awaiting Telegram".to_string(),
                Some(I::Pending) => "Pending delivery".to_string(),
                Some(I::Delivered { .. }) => "Delivered".to_string(),
                Some(I::Failed(_)) => "Failed".to_string(),
                Some(I::Unverified(_)) => "Unverified".to_string(),
                None => p.summary.clone(),
            };
            let label = format!("{}: {}, {}", i + 1, p.name, item_label);
            rows = rows.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .id(("album-photo-index", i as u64))
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}", i + 1)),
                    )
                    .child(
                        div()
                            .size(px(42.))
                            .flex_none()
                            .rounded_md()
                            .bg(cx.theme().muted)
                            .overflow_hidden()
                            .child(
                                img(p.preview.image.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(div().truncate().text_sm().child(p.name.clone()))
                            .child(
                                div()
                                    .id(("album-item-status", i as u64))
                                    .test_support()
                                    .role(Role::Label)
                                    .aria_value(label.clone())
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(item_label),
                            )
                            .when_some(
                                item.and_then(|i| match i {
                                    I::Failed(reason) | I::Unverified(reason) => {
                                        Some(reason.clone())
                                    }
                                    _ => None,
                                }),
                                |v, reason| {
                                    v.child(
                                        div().text_xs().text_color(cx.theme().danger).child(reason),
                                    )
                                },
                            ),
                    )
                    .when(local, |v| {
                        v.child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new(("album-up", i as u64))
                                        .small()
                                        .ghost()
                                        .label("↑")
                                        .accessibility_label(format!(
                                            "Move photo {} earlier",
                                            i + 1
                                        ))
                                        .disabled(i == 0 || !allowed)
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.reorder_album(chat, i, i.saturating_sub(1), w, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("album-down", i as u64))
                                        .small()
                                        .ghost()
                                        .label("↓")
                                        .accessibility_label(format!("Move photo {} later", i + 1))
                                        .disabled(i + 1 == d.photos.len() || !allowed)
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.reorder_album(chat, i, i + 1, w, cx)
                                        })),
                                ),
                        )
                    }),
            );
        }
        let settled = matches!(d.phase, Phase::Settled { .. });
        let ready = matches!(&d.phase,Phase::Ready{lease,..}if lease.0.is_allowed());
        v_flex().gap_2()
            .child(h_flex().gap_2().items_center()
                .child(Icon::new(AssetIcon::Image).small())
                .child(v_flex().min_w_0().flex_1()
                    .child(div().text_sm().font_semibold().child(format!("{} photos · {}",d.photos.len(),bytes(d.proof.size()))))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("JPEG album")))
                .child(Button::new("cancel-album").small().ghost().label(if settled{"Done"}else{"Cancel"}).disabled(d.sending()).on_click(cx.listener(move|this,_,w,cx|this.cancel_album(chat,w,cx)))))
            .child(rows)
            .child(div().id("album-status").test_support().role(Role::Label).aria_value(status.clone()).text_xs().text_color(cx.theme().muted_foreground).child(status))
            .when(!valid,|v|v.child(div().text_xs().text_color(cx.theme().danger).child("Use up to 1,024 characters without surrounding whitespace or control characters.")))
            .when(!settled,|v|v.child(h_flex().items_end().gap_2()
                .child(div().flex_1().min_w_0().child(Textarea::new(&d.caption).aria_label("Caption for photo one. Use the buttons to review and send.").readonly(!local)))
                .when(local,|v|v.child(Button::new("review-album").primary().label("Review").disabled(!allowed||!valid).on_click(cx.listener(move|this,_,w,cx|this.review_album(chat,w,cx)))))
                .when(!local,|v|v.child(Button::new("send-album").primary().label("Send album").disabled(!allowed||!valid||!ready).on_click(cx.listener(move|this,_,w,cx|this.send_album(chat,w,cx)))))))
            .into_any_element()
    }
    #[cfg(all(test, feature = "ui-tests", unix))]
    pub(crate) fn review_album_fixture(
        &mut self,
        chat: i64,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !self.may_select_album(chat, cx) || !self.album_scope(chat, w, cx) {
            return Err("Album fixture cannot be reviewed.");
        }
        let (proof, photos) = pick_album(paths)?;
        self.install_album(chat, proof, photos, w, cx);
        Ok(())
    }
    #[cfg(all(test, feature = "ui-tests", unix))]
    pub(crate) fn album_caption_fixture(&self, chat: i64) -> Option<Entity<TextareaState>> {
        self.attachments
            .albums
            .get(&chat)
            .map(|d| d.caption.clone())
    }
}
