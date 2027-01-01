use gpui_kit::{
    component::{
        avatar::Avatar,
        list::{List, ListDelegate, ListItem, ListState},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashMap;
use telegram_core::Chat;

#[derive(Default)]
pub(crate) struct Inbox {
    chats: Vec<Chat>,
    known: HashMap<i64, Chat>,
    visible: Vec<usize>,
    query: String,
    pub loading: bool,
    pub active: Option<i64>,
}
impl Inbox {
    pub fn replace(&mut self, chats: Vec<Chat>) {
        self.known.extend(chats.iter().cloned().map(|c| (c.id, c)));
        self.chats = chats;
        self.filter();
    }
    pub fn remember(&mut self, chats: Vec<Chat>) {
        self.known.extend(chats.into_iter().map(|c| (c.id, c)));
    }
    fn filter(&mut self) {
        self.visible = self
            .chats
            .iter()
            .enumerate()
            .filter_map(|(ix, c)| {
                (self.query.is_empty() || c.title.to_lowercase().contains(&self.query))
                    .then_some(ix)
            })
            .collect();
    }
    pub fn listed_chats(&self) -> &[Chat] {
        &self.chats
    }
    pub fn row(&self, ix: IndexPath) -> Option<&Chat> {
        self.visible.get(ix.row).and_then(|i| self.chats.get(*i))
    }
    pub fn title(&self, id: i64) -> Option<&str> {
        self.known.get(&id).map(|c| c.title.as_str())
    }
    pub fn index(&self, id: i64) -> Option<IndexPath> {
        self.visible
            .iter()
            .position(|ix| self.chats[*ix].id == id)
            .map(IndexPath::new)
    }
    pub fn forum_available(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.forum_available)
    }
    pub fn can_send(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_text)
    }
    pub fn can_send_reviewed_basic(&self, id: i64) -> bool {
        self.known
            .get(&id)
            .is_some_and(|c| c.can_send_reviewed_basic)
    }
    pub fn can_send_with_options(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_with_options)
    }
    pub fn can_send_photo(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_photo)
    }
    pub fn can_send_sticker(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_sticker)
    }
    pub fn can_send_photo_album(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_photo_album)
    }
    pub fn member_kind(&self, id: i64) -> Option<telegram_core::members::MemberKind> {
        self.known.get(&id)?.member_kind
    }
    pub fn can_send_video_note(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_video_note)
    }
    pub fn can_send_video(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_video)
    }
    pub fn can_add_contact(&self, id: i64) -> bool {
        self.known.get(&id).is_some_and(|c| c.can_add_contact)
    }
    pub fn can_view_profile_photos(&self, id: i64) -> bool {
        self.known
            .get(&id)
            .is_some_and(|c| c.can_view_profile_photos)
    }
    pub fn can_block_user(&self, id: i64) -> bool {
        self.known.get(&id).is_some_and(|c| c.can_block_user)
    }
    pub fn can_send_polls(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_polls)
    }
    pub fn can_send_document(&self, id: i64) -> Option<bool> {
        self.known.get(&id).and_then(|c| c.can_send_document)
    }
    pub fn is_empty(&self) -> bool {
        self.chats.is_empty()
    }
}
impl ListDelegate for Inbox {
    type Item = ListItem;
    fn items_count(&self, _: usize, _: &App) -> usize {
        self.visible.len()
    }
    fn perform_search(
        &mut self,
        q: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = q.trim().to_lowercase();
        self.filter();
        cx.notify();
        Task::ready(())
    }
    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
    fn item_key(&self, ix: IndexPath, _: &App) -> Option<SelectionKey> {
        Some((self.row(ix)?.id as u64).into())
    }
    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let c = self.row(ix)?;
        let mut name = c.title.clone();
        if c.unread_count > 0 {
            name.push_str(&format!(", {} unread", c.unread_count));
        }
        if c.marked_unread == Some(true) && c.unread_count == 0 {
            name.push_str(", marked unread");
        }
        if c.pinned == Some(true) {
            name.push_str(", pinned");
        }
        if self.active == Some(c.id) {
            name.push_str(", open");
        }
        Some(name.into())
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let c = self.row(ix)?;
        Some(
            ListItem::new(("chat", c.id as u64)).child(
                h_flex()
                    .h(rems(3.5))
                    .px_2()
                    .gap_3()
                    .border_l_2()
                    .border_color(if self.active == Some(c.id) {
                        cx.theme().primary
                    } else {
                        cx.theme().transparent
                    })
                    .items_center()
                    .child(Avatar::new().name(c.title.clone()).with_size(px(36.)))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .truncate()
                                    .child(c.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(
                                        c.last_message
                                            .lines()
                                            .next()
                                            .unwrap_or_default()
                                            .to_owned(),
                                    ),
                            ),
                    )
                    .when(c.pinned == Some(true), |row| {
                        row.child(
                            Icon::new(gpui_kit::assets::IconName::Pin)
                                .size_3()
                                .text_color(cx.theme().muted_foreground),
                        )
                    })
                    .when(c.unread_count > 0 || c.marked_unread == Some(true), |row| {
                        row.child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .px_2()
                                .rounded(cx.theme().radius)
                                .bg(cx.theme().primary)
                                .text_color(cx.theme().primary_foreground)
                                .child(if c.unread_count > 0 {
                                    c.unread_count.to_string()
                                } else {
                                    "Unread".into()
                                }),
                        )
                    }),
            ),
        )
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div()
            .px_4()
            .py_4()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(if self.loading {
                "Loading chats…"
            } else if self.query.is_empty() {
                "No chats loaded."
            } else {
                "No matching chats."
            })
    }
}
pub(crate) fn inbox_list(state: &Entity<ListState<Inbox>>) -> impl IntoElement {
    List::new(state)
        .search_placeholder("Find a loaded chat")
        .size_full()
}
