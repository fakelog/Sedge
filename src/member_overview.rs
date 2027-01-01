//! One contextual, read-only member overview. Native roles and permission
//! results only; no row actions, raw IDs, search or export.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{avatar::Avatar, button::*, dialog::DialogId, scroll::ScrollableElement as _, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    Command,
    members::{MemberCommand as C, MemberEvent as E, MemberKind as K, MemberRole as R, MemberRow},
};
#[derive(Default)]
pub(crate) struct MemberOverview {
    latest: u64,
    current: Option<Directory>,
}
struct Directory {
    serial: u64,
    chat: i64,
    generation: u64,
    kind: K,
    title: String,
    dialog: Option<DialogId>,
    rows: Vec<MemberRow>,
    count: Option<u32>,
    loaded: usize,
    unavailable: usize,
    limited: bool,
    more: bool,
    capped: bool,
    loading: bool,
    error: Option<String>,
}
impl MemberOverview {
    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }
}
pub(super) fn label(kind: K) -> &'static str {
    if kind == K::Channel {
        "Subscribers"
    } else {
        "Members"
    }
}
fn role_text(kind: K, role: R) -> &'static str {
    match role {
        R::Owner => "Owner",
        R::Administrator => "Administrator",
        R::Member if kind == K::Channel => "Subscriber",
        R::Member => "Member",
        R::Restricted => "Restricted member",
    }
}
impl Desktop {
    fn member_kind(&self, chat: i64, cx: &App) -> Option<K> {
        if self.workspace_ready()
            && !self.settings.visible()
            && !self.profile_photos.active()
            && !self.group_info.active()
            && !self.read_date_lookup_active()
            && !self.scoped_history_active()
            && !self.contacts.export_scope_blocked()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.voice_recorder.active_work()
            && !self.attachments.video_work_active()
            && self.photo_viewer.available()
            && !self.video_viewer.active()
            && !self.attachments.album_work_active()
            && !self.attachments.sticker_work_active()
            && !self.text_delivery.modal_active()
            && !self.text_delivery.submitted_in(chat)
            && self.discovery.search.is_none()
            && self.conversation.chat_id == Some(chat)
        {
            self.inbox.read(cx).delegate().member_kind(chat)
        } else {
            None
        }
    }
    pub(crate) fn member_overview_available(&self, chat: i64, cx: &App) -> Option<K> {
        (!self.member_overview.active())
            .then(|| self.member_kind(chat, cx))
            .flatten()
    }
    pub(crate) fn open_member_overview(
        &mut self,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.member_overview_available(chat, cx) else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        let Some(generation) = self.member_overview.latest.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::Members(C::Browse {
                chat_id: chat,
                generation,
            }),
            cx,
        ) {
            return;
        }
        self.member_overview.latest = generation;
        let title = self
            .inbox
            .read(cx)
            .delegate()
            .title(chat)
            .unwrap_or("Conversation")
            .to_owned();
        self.chat_tools.invalidate();
        self.message_tools.selected = None;
        self.transcript_paging.cancel();
        w.close_dialog(cx);
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        self.member_overview.current = Some(Directory {
            serial: generation,
            chat,
            generation,
            kind,
            title,
            dialog: None,
            rows: vec![],
            count: None,
            loaded: 0,
            unavailable: 0,
            limited: false,
            more: false,
            capped: false,
            loading: true,
            error: None,
        });
        let owner = cx.entity();
        let panel = cx.new(|cx| MemberPanel {
            serial: generation,
            owner: owner.downgrade(),
            _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let weak = owner.downgrade();
        let dialog = w.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(label(kind))
                .on_ok(|_, _, _| false)
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = weak.update(cx, |v, cx| {
                        v.member_overview_dismissed(chat, generation, cx)
                    });
                })
        });
        if let Some(d) = self.member_overview.current.as_mut() {
            d.dialog = Some(dialog);
        }
        cx.notify();
    }
    fn member_overview_dismissed(&mut self, chat: i64, serial: u64, cx: &mut Context<Self>) {
        if self
            .member_overview
            .current
            .as_ref()
            .is_some_and(|v| v.chat == chat && v.serial == serial)
        {
            let current = self.member_overview.current.take().unwrap();
            let _ = self.command(
                Command::Members(C::Dismiss {
                    chat_id: chat,
                    generation: current.generation,
                }),
                cx,
            );
            cx.notify();
        }
    }
    pub(crate) fn close_member_overview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.member_overview.current.take() {
            let _ = self.command(
                Command::Members(C::Dismiss {
                    chat_id: d.chat,
                    generation: d.generation,
                }),
                cx,
            );
            if let Some(dialog) = d.dialog {
                w.close_dialog_by_id(dialog, cx);
            }
            cx.notify();
        }
    }
    fn refresh_members(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self
            .member_overview
            .current
            .as_ref()
            .filter(|d| !d.loading && self.member_kind(d.chat, cx) == Some(d.kind))
        else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        let chat_id = d.chat;
        let Some(generation) = self.member_overview.latest.checked_add(1) else {
            return;
        };
        if !self.command(
            Command::Members(C::Browse {
                chat_id,
                generation,
            }),
            cx,
        ) {
            return;
        }
        self.member_overview.latest = generation;
        let d = self.member_overview.current.as_mut().unwrap();
        d.generation = generation;
        d.rows.clear();
        d.count = None;
        d.loaded = 0;
        d.unavailable = 0;
        d.more = false;
        d.capped = false;
        d.limited = false;
        d.loading = true;
        d.error = None;
        cx.notify();
    }
    fn more_members(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self
            .member_overview
            .current
            .as_ref()
            .filter(|d| d.more && !d.loading && self.member_kind(d.chat, cx) == Some(d.kind))
        else {
            return;
        };
        if !w.has_active_dialog(cx) {
            return;
        }
        let (chat_id, generation) = (d.chat, d.generation);
        if self.command(
            Command::Members(C::More {
                chat_id,
                generation,
            }),
            cx,
        ) {
            self.member_overview.current.as_mut().unwrap().loading = true;
            cx.notify();
        }
    }
    pub(crate) fn receive_members(&mut self, event: E, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready() {
            return;
        }
        let (chat, generation) = match &event {
            E::Page {
                chat_id,
                generation,
                ..
            }
            | E::Unavailable {
                chat_id,
                generation,
                ..
            } => (*chat_id, *generation),
        };
        let Some(d) = self
            .member_overview
            .current
            .as_ref()
            .filter(|d| d.chat == chat && d.generation == generation)
        else {
            return;
        };
        if self.member_kind(chat, cx) != Some(d.kind) {
            self.close_member_overview(w, cx);
            return;
        }
        let expected = d.kind;
        let d = self.member_overview.current.as_mut().unwrap();
        match event {
            E::Page {
                kind,
                count,
                rows,
                loaded,
                unavailable,
                limited,
                more,
                capped,
                ..
            } if kind == expected => {
                d.count = count;
                d.rows = rows;
                d.loaded = loaded;
                d.unavailable = unavailable;
                d.limited = limited;
                d.more = more;
                d.capped = capped;
                d.loading = false;
                d.error = None;
            }
            E::Unavailable { reason, .. } => {
                d.count = None;
                d.rows.clear();
                d.loaded = 0;
                d.unavailable = 0;
                d.more = false;
                d.capped = false;
                d.limited = false;
                d.loading = false;
                d.error = Some(reason);
            }
            _ => return,
        }
        cx.notify();
    }
}
struct MemberPanel {
    serial: u64,
    owner: WeakEntity<Desktop>,
    _updates: Subscription,
}
impl Render for MemberPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().gap_3().min_w_0().flex_shrink_0();
        let Some(owner) = self.owner.upgrade() else {
            return body.into_any_element();
        };
        let app = owner.read(cx);
        let Some(d) = app
            .member_overview
            .current
            .as_ref()
            .filter(|d| app.workspace_ready() && d.serial == self.serial)
        else {
            return body.into_any_element();
        };
        let kind = d.kind;
        let count = d.count;
        // Reserve room for the conversation label, permission explanation and actions.
        // The list scrolls before the surrounding dialog needs to scroll.
        let height = (f32::from(w.bounds().size.height) - 380.).clamp(112., 340.);
        let weak = self.owner.clone();
        let close = self.owner.clone();
        let more_owner = self.owner.clone();
        let body=body.child(div().id("member-chat-title").role(Role::Label).aria_value(d.title.clone()).font_semibold().flex_shrink_0().truncate().child(d.title.clone()).test_support())
            .when_some(count,|el,n|el.child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child(format!("{n} {}",if kind==K::Channel{if n==1{"subscriber"}else{"subscribers"}}else if n==1{"member"}else{"members"}))))
            .when(d.error.is_none()&&kind!=K::BasicGroup,|el|el.child(div().text_sm().text_color(cx.theme().muted_foreground).child(
                if d.limited{"Telegram hides regular members. This limited recent list shows visible administrators and bots."}
                else if kind==K::Channel{"Recently active subscribers visible to administrators, not a complete subscriber directory."}
                else{"Recently active members returned by Telegram, not a complete directory."})))
            .when_some(d.error.clone(),|el,err|el.child(div().id("members-unavailable").role(Role::Label).aria_value(err.clone()).text_sm().text_color(cx.theme().muted_foreground).child(err).test_support()))
            .when(d.loading,|el|el.child(div().id("members-loading").text_sm().text_color(cx.theme().muted_foreground)
                .child(if d.loaded==0{"Checking membership and member-list permission…"}else{"Checking permission and loading the next page…"}).test_support()))
            .when(!d.loading&&d.error.is_none()&&d.loaded==0,|el|el.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Telegram returned no visible members.")))
            .when(!d.rows.is_empty(),|el|{
                let mut rows=v_flex().id("member-roster").role(Role::List)
                    .aria_label(if kind == K::Channel {"Visible subscribers"} else {"Visible members"})
                    .gap_1().min_w_0();
                for (ix,row) in d.rows.iter().enumerate(){
                    let detail=match (row.is_self,row.bot){
                        (true,true)=>format!("{} · Bot · You",role_text(kind,row.role)),
                        (true,false)=>format!("{} · You",role_text(kind,row.role)),
                        (false,true)=>format!("{} · Bot",role_text(kind,row.role)),
                        _=>role_text(kind,row.role).into()
                    };
                    rows=rows.child(
                        h_flex().id(("member-row",ix as u64)).role(Role::ListItem)
                            .aria_label(format!("{}, {detail}",row.name)).w_full().gap_3().items_center().px_2().py_2()
                            .child(Avatar::new().name(row.name.clone()).small())
                            .child(v_flex().gap_1().min_w_0().flex_1()
                                .child(div().font_semibold().truncate().child(row.name.clone()))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail)))
                            .test_support()
                    );
                }
                el.child(div().max_h(px(height)).overflow_y_scrollbar().child(rows))
            })
            .when(d.loaded>0,|el|el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                if d.unavailable>0{format!("{} entries received · {} unavailable identities",d.loaded,d.unavailable)}
                else{format!("{} entries received",d.loaded)})))
            .when(d.capped,|el|el.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Overview limit reached. The complete directory is not collected.")));
        body.child(
            h_flex()
                .gap_2()
                .justify_end()
                .flex_wrap()
                .child(
                    Button::new("members-close")
                        .label("Close")
                        .on_click(move |_, w, cx| {
                            let _ = close.update(cx, |v, cx| v.close_member_overview(w, cx));
                        }),
                )
                .child(
                    Button::new("members-refresh")
                        .label("Refresh")
                        .disabled(d.loading)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| v.refresh_members(w, cx));
                        }),
                )
                .when(d.more, |el| {
                    el.child(
                        Button::new("members-more")
                            .primary()
                            .label("Load more")
                            .disabled(d.loading)
                            .on_click(move |_, w, cx| {
                                let _ = more_owner.update(cx, |v, cx| v.more_members(w, cx));
                            }),
                    )
                }),
        )
        .into_any_element()
    }
}
