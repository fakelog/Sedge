//! Explicit profile history panel, using the message photo viewer's verified
//! decoder, image sizing, and shared single-flight decode budget.
use crate::{
    desktop::Desktop,
    photo_viewer::{DecodedPhoto, decode_profile_photo, render_static_image},
};
use gpui_kit::{
    component::{button::*, dialog::DialogId, scroll::ScrollableElement as _, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    profile_photos::{self as p, Command as C, Event as E, Permit, Row},
};

#[derive(Default)]
pub(crate) struct ProfilePhotoUi {
    seq: u64,
    current: Option<View>,
}
impl ProfilePhotoUi {
    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }
}
struct View {
    g: u64,
    session: u64,
    chat: i64,
    title: String,
    permit: Permit,
    dialog: Option<DialogId>,
    phase: Phase,
    rows: Vec<Row>,
    total: u32,
    more: bool,
    capped: bool,
    unavailable: u32,
}
impl Drop for View {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
enum Phase {
    Loading,
    List,
    Awaiting(u32),
    Decoding(u32, u64),
    Image(u32, DecodedPhoto),
    Failed(u32, String),
    Unavailable(String),
}
impl Desktop {
    pub(crate) fn person_info_active(&self) -> bool {
        self.member_overview.active() || self.profile_photos.active()
    }
    fn profile_gallery_context(&self, chat: i64, cx: &App) -> bool {
        self.workspace_ready()
            && self.conversation.chat_id == Some(chat)
            && self.inbox.read(cx).delegate().can_view_profile_photos(chat)
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.contacts.export_scope_blocked()
            && self.discovery.search.is_none()
            && self.discovery.location.is_none()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.quote_ui.busy()
            && !self.poll_voters_ui.active()
            && !self.text_delivery.switch_busy()
            && !self.chat_tools.switch_busy()
            && !self.poll_creation.switch_busy()
            && !self.poll_stop.switch_busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.voice_recorder.active_work()
            && !self.read_date_lookup_active()
            && !self.bot_keyboard.switch_busy()
            && !self.exports.busy()
            && !self.video_viewer.active()
            && !self.audio_player.export_scope_blocked()
            && !self.attachments.picker_in_progress()
            && !self.attachments.active_transfers()
            && !self.cache_busy()
            && !self.contact_cards.active_work()
            && !self.locations.busy()
            && !self.edit_lane_busy()
    }
    pub(crate) fn profile_gallery_available(&self, chat: i64, cx: &App) -> bool {
        !self.profile_photos.active()
            && self.photo_viewer.available()
            && self.profile_gallery_context(chat, cx)
    }
    fn gallery_current(&self, g: u64, w: &mut Window, cx: &mut App) -> bool {
        self.profile_photos.current.as_ref().is_some_and(|v| {
            v.g == g
                && v.session == self.session_id()
                && v.permit.active()
                && self.inbox.read(cx).delegate().title(v.chat) == Some(v.title.as_str())
                && self.profile_gallery_context(v.chat, cx)
        }) && w.is_window_active()
            && w.visibility().is_visible()
            && w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
    }
    pub(crate) fn open_profile_photos(
        &mut self,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.profile_gallery_available(chat, cx)
            || !w.has_active_dialog(cx)
            || !w.is_window_active()
            || !w.visibility().is_visible()
        {
            return;
        }
        let Some(g) = self.profile_photos.seq.checked_add(1) else {
            return;
        };
        let Some(title) = self
            .inbox
            .read(cx)
            .delegate()
            .title(chat)
            .map(str::to_owned)
        else {
            return;
        };
        let permit = Permit::new(g);
        if !self.command(
            Command::ProfilePhotos(C::Browse {
                chat,
                generation: g,
                permit: permit.clone(),
            }),
            cx,
        ) {
            permit.revoke();
            return;
        }
        self.profile_photos.seq = g;
        self.chat_tools.invalidate();
        self.message_tools.selected = None;
        self.transcript_paging.cancel();
        self.interrupt_read_receipts();
        self.exports.invalidate();
        self.stop_outgoing_typing();
        self.suspend_sponsored(cx);
        w.close_dialog(cx);
        self.profile_photos.current = Some(View {
            g,
            session: self.session_id(),
            chat,
            title,
            permit,
            dialog: None,
            phase: Phase::Loading,
            rows: vec![],
            total: 0,
            more: false,
            capped: false,
            unavailable: 0,
        });
        let owner = cx.entity();
        let weak = owner.downgrade();
        let panel = cx.new(|cx| Panel {
            owner: weak.clone(),
            g,
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let dialog = w.open_dialog(cx, move |dialog, w, _| {
            let close = weak.clone();
            dialog
                .title("Profile photos")
                .width(px(
                    (f32::from(w.viewport_size().width) - 40.).clamp(220., 620.)
                ))
                .child(panel.clone())
                .on_close(move |_, w, cx| {
                    let _ = close.update(cx, |ui, cx| ui.dismiss_profile_photos(g, w, cx, false));
                })
        });
        if let Some(v) = self.profile_photos.current.as_mut() {
            v.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn dismiss_profile_photos(
        &mut self,
        g: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
        close: bool,
    ) {
        if self
            .profile_photos
            .current
            .as_ref()
            .is_none_or(|v| v.g != g)
        {
            return;
        }
        let mut v = self.profile_photos.current.take().unwrap();
        v.permit.revoke();
        let _ = self.command(Command::ProfilePhotos(C::Dismiss { generation: g }), cx);
        if let Phase::Image(_, photo) = std::mem::replace(&mut v.phase, Phase::List) {
            cx.drop_image(photo.image, Some(w));
        }
        if close && let Some(dialog) = v.dialog {
            w.close_dialog_by_id(dialog, cx);
        }
        cx.notify();
    }
    pub(crate) fn close_profile_photos(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.profile_photos.current.as_ref().map(|v| v.g) {
            self.dismiss_profile_photos(g, w, cx, true);
        }
    }
    pub(crate) fn reconcile_profile_photos(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.profile_photos.current.as_ref().is_some_and(|v| {
            v.session != self.session_id()
                || self.conversation.chat_id != Some(v.chat)
                || self.inbox.read(cx).delegate().title(v.chat) != Some(v.title.as_str())
                || !w.is_window_active()
                || !w.visibility().is_visible()
                || !w.has_active_dialog(cx)
                || w.has_active_sheet(cx)
                || (!matches!(v.phase, Phase::Unavailable(_)) && !self.gallery_current(v.g, w, cx))
        }) {
            self.close_profile_photos(w, cx);
        }
    }
    fn more_profile_photos(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.gallery_current(g, w, cx)
            || !self
                .profile_photos
                .current
                .as_ref()
                .is_some_and(|v| matches!(v.phase, Phase::List) && v.more)
        {
            return;
        }
        if self.command(Command::ProfilePhotos(C::More { generation: g }), cx) {
            self.profile_photos.current.as_mut().unwrap().phase = Phase::Loading;
            cx.notify();
        }
    }
    fn select_profile_photo(
        &mut self,
        g: u64,
        ordinal: u32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.gallery_current(g, w, cx)
            || !self.photo_viewer.available()
            || !self.profile_photos.current.as_ref().is_some_and(|v| {
                matches!(v.phase, Phase::List) && v.rows.iter().any(|r| r.ordinal == ordinal)
            })
        {
            return;
        }
        if self.command(
            Command::ProfilePhotos(C::View {
                generation: g,
                ordinal,
            }),
            cx,
        ) {
            self.profile_photos.current.as_mut().unwrap().phase = Phase::Awaiting(ordinal);
            cx.notify();
        }
    }
    fn back_profile_photos(&mut self, g: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.gallery_current(g, w, cx)
            || !self
                .profile_photos
                .current
                .as_ref()
                .is_some_and(|v| matches!(v.phase, Phase::Image(..) | Phase::Failed(..)))
        {
            return;
        }
        let _ = self.command(Command::ProfilePhotos(C::Back { generation: g }), cx);
        let v = self.profile_photos.current.as_mut().unwrap();
        if let Phase::Image(_, photo) = std::mem::replace(&mut v.phase, Phase::List) {
            cx.drop_image(photo.image, Some(w));
        }
        cx.notify();
    }
    pub(crate) fn receive_profile_photos(
        &mut self,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            E::Closed { generation, reason } => {
                if let Some(v) = self
                    .profile_photos
                    .current
                    .as_mut()
                    .filter(|v| v.g == generation)
                {
                    v.permit.revoke();
                    if let Phase::Image(_, photo) =
                        std::mem::replace(&mut v.phase, Phase::Unavailable(reason))
                    {
                        cx.drop_image(photo.image, Some(w));
                    }
                    v.rows.clear();
                }
            }
            E::Page {
                generation,
                rows,
                total,
                more,
                capped,
                unavailable,
            } => {
                if !self.gallery_current(generation, w, cx) {
                    return;
                }
                let v = self.profile_photos.current.as_mut().unwrap();
                if !matches!(v.phase, Phase::Loading)
                    || rows.len() > p::MAX_ROWS as usize
                    || rows.windows(2).any(|x| x[0].ordinal >= x[1].ordinal)
                    || rows
                        .iter()
                        .any(|r| r.ordinal == 0 || r.ordinal > p::MAX_ROWS || r.ordinal > total)
                {
                    return;
                }
                v.rows = rows;
                v.total = total;
                v.more = more;
                v.capped = capped;
                v.unavailable = unavailable;
                v.phase = Phase::List;
            }
            E::Photo {
                generation,
                ordinal,
                result,
            } => {
                if !self.gallery_current(generation, w, cx) {
                    return;
                }
                let v = self.profile_photos.current.as_ref().unwrap();
                if !matches!(v.phase,Phase::Awaiting(n)if n==ordinal) {
                    return;
                }
                let photo = match result {
                    Ok(photo)
                        if v.rows
                            .iter()
                            .any(|r| r == &photo.row && r.ordinal == ordinal) =>
                    {
                        photo
                    }
                    Err(reason) => {
                        self.profile_photos.current.as_mut().unwrap().phase =
                            Phase::Failed(ordinal, reason);
                        cx.notify();
                        return;
                    }
                    _ => {
                        self.profile_photos.current.as_mut().unwrap().phase = Phase::Failed(
                            ordinal,
                            "The selected photo could not be verified.".into(),
                        );
                        cx.notify();
                        return;
                    }
                };
                let Some(token) = self.photo_viewer.reserve_profile_decode() else {
                    self.profile_photos.current.as_mut().unwrap().phase =
                        Phase::Failed(ordinal, "Another image is still closing.".into());
                    cx.notify();
                    return;
                };
                self.profile_photos.current.as_mut().unwrap().phase =
                    Phase::Decoding(ordinal, token);
                let executor = cx.background_executor().clone();
                cx.spawn_in(w, async move |view, acx| {
                    let result = executor
                        .spawn(async move { decode_profile_photo(&photo) })
                        .await;
                    let _ = view.update_in(acx, |ui, w, cx| {
                        ui.photo_viewer.release_profile_decode(token);
                        if ui.gallery_current(generation, w, cx)
                            && ui.profile_photos.current.as_ref().is_some_and(
                                |v| matches!(v.phase,Phase::Decoding(n,t)if n==ordinal&&t==token),
                            )
                        {
                            ui.profile_photos.current.as_mut().unwrap().phase = match result {
                                Ok(image) => Phase::Image(ordinal, image),
                                Err(reason) => Phase::Failed(ordinal, reason),
                            };
                        } else if let Ok(image) = result {
                            cx.drop_image(image.image, Some(w));
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }
}
fn photo_label(row: &Row) -> String {
    if row.added_date > 0
        && let Ok(when) = jiff::Timestamp::from_second(i64::from(row.added_date))
    {
        format!(
            "Photo {} · {}",
            row.ordinal,
            when.to_zoned(jiff::tz::TimeZone::system()).date()
        )
    } else {
        format!("Photo {} · {} × {}", row.ordinal, row.width, row.height)
    }
}
struct Panel {
    owner: WeakEntity<Desktop>,
    g: u64,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let ui = owner.read(cx);
        let g = self.g;
        let Some(v) = ui.profile_photos.current.as_ref().filter(|v| v.g == g) else {
            return div().into_any_element();
        };
        let mut body = v_flex()
            .gap_3()
            .min_w_0()
            .child(div().font_semibold().child(v.title.clone()));
        match &v.phase {
            Phase::Loading => {
                body = body.child(div().text_sm().child("Loading profile photo history…"))
            }
            Phase::List => {
                let cap = px((f32::from(w.viewport_size().height) - 290.).clamp(100., 430.));
                body=body.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Choose a static photo to view. Personal and public photos are not included in this history."));
                if v.rows.is_empty() {
                    body = body.child(
                        div()
                            .id("profile-photo-empty")
                            .test_support()
                            .role(Role::Label)
                            .aria_value(if v.total == 0 {
                                "No profile photo history is available."
                            } else {
                                "No supported static photos in the loaded history."
                            })
                            .text_sm()
                            .child(if v.total == 0 {
                                "No profile photo history is available."
                            } else {
                                "No supported static photos in the loaded history."
                            }),
                    );
                }
                let mut list = v_flex().gap_1().max_h(cap).overflow_y_scrollbar();
                for row in &v.rows {
                    let weak = self.owner.clone();
                    let ordinal = row.ordinal;
                    list = list.child(
                        Button::new(("profile-photo-row", ordinal as u64))
                            .ghost()
                            .w_full()
                            .accessibility_label(format!("View {}", photo_label(row)))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(div().child(photo_label(row)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("View"),
                                    ),
                            )
                            .on_click(move |_, w, cx| {
                                let _ = weak.update(cx, |ui, cx| {
                                    ui.select_profile_photo(g, ordinal, w, cx)
                                });
                            }),
                    );
                }
                body = body
                    .child(list)
                    .when(v.unavailable > 0, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{} photo(s) have no supported bounded static size.",
                                    v.unavailable
                                )),
                        )
                    })
                    .when(v.capped, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Only the first 50 photos can be browsed here."),
                        )
                    });
                if v.more {
                    let weak = self.owner.clone();
                    body = body.child(
                        h_flex().justify_end().child(
                            Button::new("more-profile-photos")
                                .label("Load more photos")
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        weak.update(cx, |ui, cx| ui.more_profile_photos(g, w, cx));
                                }),
                        ),
                    );
                }
            }
            Phase::Awaiting(n) | Phase::Decoding(n, _) => {
                body = body.child(div().text_sm().child(format!("Opening photo {n}…")))
            }
            Phase::Image(n, photo) => {
                body = body.child(render_static_image(
                    photo,
                    "profile-photo-image",
                    format!(
                        "Profile photo {n}, {} by {} pixels",
                        photo.width, photo.height
                    ),
                    format!("Photo {n} · {} × {}", photo.width, photo.height),
                    false,
                    540.,
                    265.,
                    w,
                    cx,
                ));
            }
            Phase::Failed(n, reason) => {
                body = body
                    .child(
                        div()
                            .font_semibold()
                            .child(format!("Unable to open photo {n}")),
                    )
                    .child(div().text_sm().child(reason.clone()))
            }
            Phase::Unavailable(reason) => body = body.child(div().text_sm().child(reason.clone())),
        }
        let back = self.owner.clone();
        let close = self.owner.clone();
        body.child(
            h_flex()
                .gap_2()
                .justify_end()
                .when(
                    matches!(v.phase, Phase::Image(..) | Phase::Failed(..)),
                    |r| {
                        r.child(
                            Button::new("back-profile-photos")
                                .ghost()
                                .label("Back to photos")
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        back.update(cx, |ui, cx| ui.back_profile_photos(g, w, cx));
                                }),
                        )
                    },
                )
                .child(Button::new("close-profile-photos").label("Close").on_click(
                    move |_, w, cx| {
                        let _ =
                            close.update(cx, |ui, cx| ui.dismiss_profile_photos(g, w, cx, true));
                    },
                )),
        )
        .into_any_element()
    }
}
