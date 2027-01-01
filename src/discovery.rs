//! Folder navigation and explicitly submitted Telegram searches.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        input::{Input, InputState},
        list::{List, ListDelegate, ListItem, ListState},
        menu::{DropdownMenu, PopupMenuItem},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashSet;
use telegram_core::{
    Chat, ChatList, Command, DateJumpAnchor, DateJumpCutoff, Folder, GlobalSearchDates,
    GlobalSearchDestination, GlobalSearchHit, Message, MessageSearchFilter,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchScope {
    Chats,
    GlobalMessages,
    Messages(i64),
}
impl SearchScope {
    pub(crate) fn is_global(self) -> bool {
        matches!(self, Self::Chats | Self::GlobalMessages)
    }
    fn chat(self) -> Option<i64> {
        match self {
            Self::Chats | Self::GlobalMessages => None,
            Self::Messages(id) => Some(id),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Search {
    pub scope: SearchScope,
    generation: u64,
    query: String,
    filter: MessageSearchFilter,
    cursor: i64,
    requested_cursor: i64,
    global_cursor: String,
    requested_global_cursor: String,
    global_limited: bool,
    dates: GlobalSearchDates,
    date_editor: Option<crate::global_search_dates::Editor>,
    jump_editor: Option<crate::chat_date_jump::Editor>,
    pending: bool,
    loaded: bool,
    error: Option<String>,
}
impl Search {
    fn new(scope: SearchScope) -> Self {
        Self {
            scope,
            generation: 0,
            query: String::new(),
            filter: MessageSearchFilter::All,
            cursor: 0,
            requested_cursor: 0,
            global_cursor: String::new(),
            requested_global_cursor: String::new(),
            global_limited: false,
            dates: GlobalSearchDates::default(),
            date_editor: None,
            jump_editor: None,
            pending: false,
            loaded: false,
            error: None,
        }
    }

    fn accepts(&self, generation: u64, scope: SearchScope, query: &str) -> bool {
        self.pending && self.generation == generation && self.scope == scope && self.query == query
    }

    fn submitted(&self) -> bool {
        self.pending || self.loaded || self.error.is_some() || !self.query.is_empty()
    }
    fn has_more(&self) -> bool {
        if self.scope == SearchScope::GlobalMessages {
            !self.global_cursor.is_empty()
        } else {
            self.cursor != 0
        }
    }
    fn invalidate(&mut self) {
        self.pending = false;
        self.loaded = false;
        self.query.clear();
        self.cursor = 0;
        self.requested_cursor = 0;
        self.global_cursor.clear();
        self.requested_global_cursor.clear();
        self.global_limited = false;
        self.error = None;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct MessageLocation {
    generation: u64,
    pub chat: i64,
    pub message: i64,
    pub reached: bool,
    pub global: bool,
}

pub(crate) struct Discovery {
    pub list: ChatList,
    pub folders: Vec<Folder>,
    pub main_position: usize,
    pub list_error: Option<String>,
    pub search: Option<Search>,
    generation: u64,
    date_editor_sequence: u64,
    pub location: Option<MessageLocation>,
    pub(crate) global_open: Option<(u64, i64, i64)>,
}
impl Default for Discovery {
    fn default() -> Self {
        Self {
            list: ChatList::Main,
            folders: Vec::new(),
            main_position: 0,
            list_error: None,
            search: None,
            generation: 0,
            date_editor_sequence: 0,
            location: None,
            global_open: None,
        }
    }
}
impl Discovery {
    pub(crate) fn generation_is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }
    pub(crate) fn reserve_search_generation(&mut self) -> Option<u64> {
        let next = self.generation.checked_add(1)?;
        self.generation = next;
        Some(next)
    }
    pub fn lists(&self) -> Vec<(ChatList, String)> {
        let mut folders: Vec<_> = self
            .folders
            .iter()
            .map(|f| (ChatList::Folder(f.id), f.name.clone()))
            .collect();
        folders.insert(
            self.main_position.min(folders.len()),
            (ChatList::Main, "All chats".into()),
        );
        folders.push((ChatList::Archive, "Archived chats".into()));
        folders
    }

    fn name(&self) -> String {
        self.lists()
            .into_iter()
            .find(|(list, _)| *list == self.list)
            .map(|(_, name)| name)
            .unwrap_or_else(|| "Unavailable folder".into())
    }
    pub(crate) fn global_scope(&self) -> Option<SearchScope> {
        self.search
            .as_ref()
            .map(|s| s.scope)
            .filter(|s| s.is_global())
    }
    pub(crate) fn peer_query_current(&self, generation: u64, query: &str) -> bool {
        self.search.as_ref().is_some_and(|s| {
            s.scope == SearchScope::Chats && s.generation == generation && s.query == query
        })
    }
    pub(crate) fn peer_query_loaded(&self, generation: u64) -> bool {
        self.search.as_ref().is_some_and(|s| {
            s.scope == SearchScope::Chats && s.generation == generation && s.loaded && !s.pending
        })
    }
    pub fn searching(&self, scope: SearchScope) -> bool {
        self.search.as_ref().is_some_and(|s| s.scope == scope)
    }
}

#[derive(Clone)]
pub(crate) enum SearchRow {
    Chat(Chat),
    Message(Message),
    Global(GlobalSearchHit),
    Sponsored(telegram_core::sponsored_peers::Peer),
}
impl SearchRow {
    fn key(&self) -> (u8, i64, i64) {
        match self {
            Self::Chat(c) => (0, c.id, 0),
            Self::Message(m) => (1, m.chat_id, m.id),
            Self::Global(m) => (2, m.chat_id, m.message_id),
            Self::Sponsored(m) => (3, m.target.unique_id, m.target.chat_id),
        }
    }
    fn element_id(&self) -> ElementId {
        match self {
            Self::Chat(c) => ("result", c.id as u64).into(),
            Self::Message(m) => ("result", m.id as u64).into(),
            Self::Global(m) => {
                SharedString::from(format!("global-result-{}-{}", m.chat_id, m.message_id)).into()
            }
            Self::Sponsored(m) => SharedString::from(format!(
                "sponsored-peer-{}-{}",
                m.target.generation, m.target.unique_id
            ))
            .into(),
        }
    }
    fn selection_key(&self) -> SelectionKey {
        match self {
            Self::Chat(c) => (c.id as u64).into(),
            Self::Message(m) => (m.id as u64).into(),
            Self::Global(m) => SharedString::from(format!("{}:{}", m.chat_id, m.message_id)).into(),
            Self::Sponsored(m) => SharedString::from(format!(
                "sponsored-peer-{}-{}",
                m.target.generation, m.target.unique_id
            ))
            .into(),
        }
    }
    fn global_meta(&self) -> Option<String> {
        let Self::Global(m) = self else {
            return None;
        };
        let date = jiff::Timestamp::from_second(m.timestamp).ok().map(|ts| {
            ts.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        });
        let who = if m.outgoing { "You" } else { &m.sender };
        let meta = if let Some(d) = date {
            format!("{who} · {d}")
        } else {
            who.to_owned()
        };
        Some(meta)
    }
    fn chat_only(&self) -> bool {
        matches!(self,Self::Global(m)if m.destination==GlobalSearchDestination::Chat)
    }
    fn title(&self) -> String {
        match self {
            Self::Chat(c) => c.title.clone(),
            Self::Sponsored(m) => m.title.clone(),
            Self::Global(m) => m.chat_title.clone(),
            Self::Message(m) => {
                let date = jiff::Timestamp::from_second(m.timestamp).ok().map(|ts| {
                    ts.to_zoned(jiff::tz::TimeZone::system())
                        .strftime("%Y-%m-%d %H:%M")
                        .to_string()
                });
                let who = if m.outgoing { "You" } else { &m.sender };
                match date {
                    Some(d) if !who.is_empty() => format!("{who} · {d}"),
                    Some(d) => d,
                    None if !who.is_empty() => who.to_owned(),
                    None => "Message".into(),
                }
            }
        }
    }
    fn preview(&self) -> String {
        match self {
            Self::Chat(c) => c.last_message.clone(),
            Self::Sponsored(m) => format!("Sponsored. {} {}", m.sponsor_info, m.additional_info),
            Self::Message(m) => m.preview_text(),
            Self::Global(m) => m.preview.clone(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Results {
    rows: Vec<SearchRow>,
    pub(crate) sponsored: Vec<SearchRow>,
    pub(crate) sponsor_owner: Option<WeakEntity<Desktop>>,
    blocked: bool,
}
impl Results {
    pub fn row(&self, ix: IndexPath) -> Option<&SearchRow> {
        if ix.row < self.rows.len() {
            self.rows.get(ix.row)
        } else {
            self.sponsored.get(ix.row - self.rows.len())
        }
    }
    fn count(&self) -> usize {
        self.sponsored.len() + self.rows.len()
    }
    pub(crate) fn sponsored_peer(
        &self,
        target: telegram_core::sponsored_peers::Target,
    ) -> Option<&telegram_core::sponsored_peers::Peer> {
        self.sponsored.iter().find_map(|r| match r {
            SearchRow::Sponsored(p) if p.target == target => Some(p),
            _ => None,
        })
    }
    fn merge(&mut self, rows: Vec<SearchRow>, append: bool) {
        if !append {
            self.rows.clear();
        }
        let mut ids: HashSet<_> = self.rows.iter().map(SearchRow::key).collect();
        self.rows
            .extend(rows.into_iter().filter(|r| ids.insert(r.key())));
    }
}
impl ListDelegate for Results {
    type Item = ListItem;
    fn items_count(&self, _: usize, _: &App) -> usize {
        self.count()
    }
    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
    fn is_item_disabled(&self, _: IndexPath, _: &App) -> bool {
        self.blocked
    }
    fn item_key(&self, ix: IndexPath, _: &App) -> Option<SelectionKey> {
        Some(self.row(ix)?.selection_key())
    }
    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let result = self.row(ix)?;
        if let SearchRow::Sponsored(p) = result {
            return Some(
                format!(
                    "Sponsored chat: {}. {} {}. Review and open chat",
                    p.title, p.sponsor_info, p.additional_info
                )
                .into(),
            );
        }
        Some(
            match result.global_meta() {
                Some(meta) => format!(
                    "{}, {}, {}, {}",
                    result.title(),
                    meta,
                    result.preview(),
                    if result.chat_only() {
                        "Open chat only"
                    } else {
                        "Open message"
                    }
                ),
                None => format!("{}, {}", result.title(), result.preview()),
            }
            .into(),
        )
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let result = self.row(ix)?;
        if let SearchRow::Sponsored(peer) = result {
            return Some(
                ListItem::new(result.element_id())
                    .disabled(self.blocked)
                    .child(crate::sponsored_peers::card(
                        peer,
                        self.sponsor_owner.as_ref(),
                        cx,
                    )),
            );
        }
        Some(
            ListItem::new(result.element_id())
                .disabled(self.blocked)
                .child(
                    v_flex()
                        .h(rems(match result {
                            SearchRow::Chat(_) => crate::sponsored_peers::PEER_ROW_HEIGHT_REM,
                            SearchRow::Global(_) => 4.6,
                            _ => 3.5,
                        }))
                        .px_2()
                        .gap_1()
                        .justify_center()
                        .min_w_0()
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .font_semibold()
                                        .truncate()
                                        .child(result.title()),
                                )
                                .when(result.chat_only(), |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("Open chat only"),
                                    )
                                }),
                        )
                        .when_some(result.global_meta(), |v, meta| {
                            v.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(meta),
                            )
                        })
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(
                                    result
                                        .preview()
                                        .lines()
                                        .next()
                                        .unwrap_or_default()
                                        .to_owned(),
                                ),
                        ),
                ),
        )
    }
}

impl Desktop {
    pub(crate) fn folder_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.discovery.lists();
        let active = self.discovery.list;
        let can_create = self.can_offer_folder_creation(cx);
        let owner = cx.weak_entity();
        Button::new("chat-folder")
            .small()
            .ghost()
            .label(self.discovery.name())
            .icon(IconName::ChevronDown)
            .max_w_full()
            .accessibility_label(format!("Chat folder: {}", self.discovery.name()))
            .dropdown_menu(move |mut menu, _, _| {
                for (list, name) in &items {
                    let list = *list;
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(active == list)
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |view, cx| view.open_list(list, w, cx));
                            }),
                    );
                }
                let creator = owner.clone();
                menu.item(PopupMenuItem::separator()).item(
                    PopupMenuItem::new("New folder…")
                        .disabled(!can_create)
                        .on_click(move |_, w, cx| {
                            let _ = creator.update(cx, |app, cx| app.open_folder_creation(w, cx));
                        }),
                )
            })
    }

    pub(crate) fn open_list(&mut self, list: ChatList, w: &mut Window, cx: &mut Context<Self>) {
        if self.discovery.list == list && self.discovery.list_error.is_none() {
            return;
        }
        if self.command(Command::OpenList(list), cx) {
            self.discovery.list = list;
            self.chat_tools.invalidate();
            self.discovery.list_error = None;
            self.loading_chats = true;
            self.more_chats = true;
            self.inbox.update(cx, |s, cx| {
                s.delegate_mut().replace(Vec::new());
                s.delegate_mut().loading = true;
                s.set_selected_index(None, w, cx);
                s.set_query("", w, cx);
                cx.notify();
            });
            cx.notify();
        }
    }

    pub(crate) fn update_folders(
        &mut self,
        folders: Vec<Folder>,
        main_position: usize,
        cx: &mut Context<Self>,
    ) {
        self.discovery.folders = folders;
        self.discovery.main_position = main_position;
        if let ChatList::Folder(id) = self.discovery.list
            && !self.discovery.folders.iter().any(|f| f.id == id)
        {
            self.discovery.list_error =
                Some("This folder is no longer available. Choose another folder.".into());
            self.more_chats = false;
            self.loading_chats = false;
            self.inbox.update(cx, |s, cx| {
                s.delegate_mut().replace(Vec::new());
                s.delegate_mut().loading = false;
                cx.notify();
            });
        }
    }

    pub(crate) fn replace_list(
        &mut self,
        list: ChatList,
        chats: Vec<Chat>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inbox.update(cx, |s, cx| {
            if list != self.discovery.list || matches!(list, ChatList::Folder(id) if !self.discovery.folders.iter().any(|f| f.id == id)) {
                s.delegate_mut().remember(chats);
                cx.notify();
                return;
            }
            let selected = s
                .selected_index()
                .and_then(|ix| s.delegate().row(ix))
                .map(|c| c.id);
            s.delegate_mut().replace(chats);
            let ix = selected.and_then(|id| s.delegate().index(id));
            s.set_selected_index(ix, w, cx);
            cx.notify();
        });
        self.sync_forward_list(w, cx);
    }

    pub(crate) fn begin_search(
        &mut self,
        scope: SearchScope,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.read_date_lookup_active()
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
            || self.quote_ui.modal_active()
            || (scope.chat().is_some() && self.scoped_history_active())
            || (scope.chat().is_some() && scope.chat() != self.conversation.chat_id)
        {
            return;
        }
        self.leave_private_contact_management_scope(w, cx);
        self.leave_context_block_scope(w, cx);
        self.close_profile_photos(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        if scope.is_global() && Self::narrow(w) && !self.show_inbox {
            self.leave_poll_creation_scope(w, cx);
            self.leave_poll_stop_scope(w, cx);
            self.leave_text_delivery_scope(w, cx);
            self.clear_poll_drafts(cx);
        }
        if self.discovery.searching(scope) {
            self.expose_search_scope(scope, w);
            if let Some(e) = self
                .discovery
                .search
                .as_ref()
                .and_then(|s| s.jump_editor.as_ref())
            {
                e.focus(w, cx);
            } else {
                self.search_input.update(cx, |s, cx| s.focus(w, cx));
            }
            cx.notify();
            return;
        }
        self.remember_search_origin(w, cx);
        self.expose_search_scope(scope, w);
        if self.discovery.search.is_some() {
            let _ = self.command(Command::ClearSearch, cx);
        }
        self.invalidate_attachment_scope(cx);
        self.dismiss_audio(cx);
        self.dismiss_voice(w, cx);
        self.dismiss_video(w, cx);
        self.discovery.search = Some(Search::new(scope));
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.search_input.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx);
        });
        cx.notify();
    }

    pub(crate) fn global_search_visible(&self, w: &mut Window, cx: &mut App) -> bool {
        self.workspace_ready()
            && !self.settings.visible()
            && !self.contacts.export_scope_blocked()
            && !self.person_info_active()
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && self.show_inbox
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.voice_recorder.modal_active()
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && !self.attachments.picker_in_progress()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
    }
    fn switch_global_search_mode(
        &mut self,
        scope: SearchScope,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.global_search_visible(w, cx)
            || !scope.is_global()
            || self.discovery.global_scope().is_none()
            || self.discovery.searching(scope)
        {
            return;
        }
        self.reset_peer_ads(w, cx);
        let _ = self.command(Command::ClearSearch, cx);
        self.discovery.search = Some(Search::new(scope));
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.search_input.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    /// Covering the search with Settings or Contacts revokes this global
    /// result owner; the unsent text may remain, but never resumes a query.
    pub(crate) fn suspend_global_messages(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_peer_ads(w, cx);
        if !self.discovery.searching(SearchScope::GlobalMessages) {
            return;
        }
        self.discovery.search = Some(Search::new(SearchScope::GlobalMessages));
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        cx.notify();
    }
    pub(crate) fn clear_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_peer_ads(w, cx);
        let Some(search) = self.discovery.search.take() else {
            return;
        };
        // Cancellation affects only the search; the already-opened history remains valid.
        let _ = self.command(Command::ClearSearch, cx);
        self.search_input.update(cx, |s, cx| s.set_value("", w, cx));
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.restore_after_search(search.scope, w, cx);
    }

    fn choose_message_search_filter(
        &mut self,
        session: u64,
        chat: i64,
        filter: MessageSearchFilter,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session_id() != session
            || !self.workspace_ready()
            || self.settings.visible()
            || self.scoped_history_active()
            || self.conversation.chat_id != Some(chat)
            || (Self::narrow(w) && self.show_inbox)
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(search) = self.discovery.search.as_ref().filter(|s| {
            s.scope == SearchScope::Messages(chat) && s.jump_editor.is_none() && s.filter != filter
        }) else {
            return;
        };
        if search.submitted() && !self.command(Command::ClearSearch, cx) {
            if let Some(s) = self.discovery.search.as_mut() {
                s.error = self.error.take();
            }
            cx.notify();
            return;
        }
        let search = self.discovery.search.as_mut().unwrap();
        search.invalidate();
        search.filter = filter;
        // Text belongs to the retained InputState and is never overwritten.
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        cx.notify();
    }

    fn message_search_filter_button(
        &self,
        chat: i64,
        filter: MessageSearchFilter,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let owner = cx.weak_entity();
        let session = self.session_id();
        Button::new("chat-search-filter")
            .small()
            .outline()
            .label(filter.label())
            .icon(IconName::ChevronDown)
            .accessibility_label(format!("Media type: {}", filter.label()))
            .dropdown_menu(move |mut menu, _, _| {
                for item in MessageSearchFilter::ALL {
                    let weak = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(item.label())
                            .checked(item == filter)
                            .on_click(move |_, w, cx| {
                                let _ = weak.update(cx, |v, cx| {
                                    v.choose_message_search_filter(session, chat, item, w, cx)
                                });
                            }),
                    );
                }
                menu
            })
    }

    pub(crate) fn search_text_changed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.discovery.search.as_mut() else {
            return;
        };
        if search.jump_editor.is_some() {
            return;
        }
        let value = self.search_input.read(cx).value();
        if search.query != value.trim() {
            let cancel = search.scope != SearchScope::Chats && search.submitted();
            search.invalidate();
            self.reset_peer_ads(w, cx);
            if cancel {
                let _ = self.command(Command::ClearSearch, cx);
            }
            self.search_results.update(cx, |s, cx| {
                *s.delegate_mut() = Results::default();
                s.set_selected_index(None, w, cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn date_jump_visible(&self, chat: i64, w: &mut Window, cx: &mut App) -> bool {
        self.workspace_ready()
            && !self.folder_ui.modal_active()
            && !self.settings.visible()
            && !self.contacts.export_scope_blocked()
            && self.conversation.chat_id == Some(chat)
            && !self.scoped_history_active()
            && !(Self::narrow(w) && self.show_inbox)
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !self.contact_management.busy()
            && !self.block_user.busy()
            && !self.person_info_active()
            && !self.group_info.active()
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.read_date_lookup_active()
            && !self.voice_recorder.modal_active()
            && !self.attachments.video_review_active()
            && !self.attachments.album_review_active()
            && !self.attachments.sticker_picker_active()
            && !self.attachments.picker_in_progress()
            && !self.poll_creation.modal_active()
            && !self.poll_stop.modal_active()
            && !self.text_delivery.modal_active()
            && !self.quote_ui.modal_active()
            && !self.cache_busy()
            && self.discovery.searching(SearchScope::Messages(chat))
    }
    fn jump_editor(
        &self,
        token: u64,
        session: u64,
        chat: i64,
    ) -> Option<&crate::chat_date_jump::Editor> {
        if self.session_id() != session {
            return None;
        }
        self.discovery
            .search
            .as_ref()
            .filter(|s| s.scope == SearchScope::Messages(chat))?
            .jump_editor
            .as_ref()
            .filter(|e| e.owns(token, session, chat))
    }
    fn open_chat_date_jump(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.date_jump_visible(chat, w, cx) {
            return;
        }
        let Some(search) = self
            .discovery
            .search
            .as_ref()
            .filter(|s| s.jump_editor.is_none())
        else {
            return;
        };
        if search.submitted() && !self.command(Command::ClearSearch, cx) {
            return;
        }
        let Some(token) = self.discovery.date_editor_sequence.checked_add(1) else {
            return;
        };
        self.discovery.date_editor_sequence = token;
        let editor = crate::chat_date_jump::Editor::new(token, self.session_id(), chat, w, cx);
        let s = self.discovery.search.as_mut().unwrap();
        s.invalidate();
        s.jump_editor = Some(editor);
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.discovery
            .search
            .as_ref()
            .unwrap()
            .jump_editor
            .as_ref()
            .unwrap()
            .focus(w, cx);
        cx.notify();
    }
    pub(crate) fn cancel_date_jump(
        &mut self,
        token: u64,
        session: u64,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.jump_editor(token, session, chat) else {
            return;
        };
        if editor.requested && !self.command(Command::ClearSearch, cx) {
            return;
        }
        let s = self.discovery.search.as_mut().unwrap();
        s.jump_editor = None;
        s.invalidate();
        self.search_input.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    pub(crate) fn go_date_jump(
        &mut self,
        token: u64,
        session: u64,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.date_jump_visible(chat, w, cx) {
            return;
        }
        let Some(cutoff) = self
            .jump_editor(token, session, chat)
            .filter(|e| e.pending.is_none())
            .and_then(|e| e.chosen(cx).ok())
        else {
            return;
        };
        let Some(generation) = self.discovery.reserve_search_generation() else {
            return;
        };
        if !self.command(
            Command::JumpToDate {
                generation,
                chat_id: chat,
                cutoff,
            },
            cx,
        ) {
            return;
        }
        let s = self.discovery.search.as_mut().unwrap();
        s.generation = generation;
        let editor = s.jump_editor.as_mut().unwrap();
        editor.begin(generation, cutoff, w, cx);
        cx.notify();
    }
    pub(crate) fn receive_date_jump(
        &mut self,
        generation: u64,
        chat: i64,
        cutoff: DateJumpCutoff,
        result: Result<DateJumpAnchor, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = self.date_jump_visible(chat, w, cx)
            && w.is_window_active()
            && w.visibility().is_visible();
        let session = self.session_id();
        let Some(editor) = self
            .discovery
            .search
            .as_mut()
            .filter(|s| s.scope == SearchScope::Messages(chat) && s.generation == generation)
            .and_then(|s| s.jump_editor.as_mut())
            .filter(|e| {
                e.session == session && e.chat == chat && e.pending == Some((generation, cutoff))
            })
        else {
            return;
        };
        editor.settle(w, cx);
        if !visible || editor.chosen(cx) != Ok(cutoff) {
            editor.error =
                Some("Date lookup is no longer visible. Press Go again when ready.".into());
            let _ = self.command(Command::ClearSearch, cx);
            cx.notify();
            return;
        }
        match result {
            Ok(anchor)
                if telegram_core::read_receipts::server_message_id(anchor.message_id)
                    && anchor.timestamp > 0
                    && anchor.timestamp <= cutoff.seconds() =>
            {
                // The exact still-visible Go action owns this one history
                // navigation; merely picking a day never reaches this path.
                if !self.activate_ordinary_search_anchor(generation, chat, anchor.message_id, w, cx)
                {
                    if let Some(e) = self
                        .discovery
                        .search
                        .as_mut()
                        .and_then(|s| s.jump_editor.as_mut())
                    {
                        e.error =
                            Some("Could not open the date message. Press Go to try again.".into());
                    }
                }
            }
            Ok(_) => editor.error = Some("Telegram returned an invalid date message.".into()),
            Err(e) => editor.error = Some(e),
        }
        cx.notify();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn date_jump_calendar_fixture(
        &self,
    ) -> Option<Entity<gpui_kit::component::calendar::CalendarState>> {
        self.discovery
            .search
            .as_ref()?
            .jump_editor
            .as_ref()
            .map(|e| e.calendar())
    }

    fn date_editor(&self, token: u64, session: u64) -> Option<&crate::global_search_dates::Editor> {
        if self.session_id() != session {
            return None;
        }
        let search = self.discovery.search.as_ref()?;
        if search.scope != SearchScope::GlobalMessages || search.pending {
            return None;
        }
        search
            .date_editor
            .as_ref()
            .filter(|e| e.owns(token, session))
    }
    fn open_global_date_filter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.global_search_visible(w, cx) {
            return;
        }
        let Some(search) = self.discovery.search.as_ref().filter(|s| {
            s.scope == SearchScope::GlobalMessages && !s.pending && s.date_editor.is_none()
        }) else {
            return;
        };
        let dates = search.dates;
        let Some(token) = self.discovery.date_editor_sequence.checked_add(1) else {
            return;
        };
        self.discovery.date_editor_sequence = token;
        let editor =
            crate::global_search_dates::Editor::new(token, self.session_id(), dates, w, cx);
        editor.focus(w, cx);
        self.discovery.search.as_mut().unwrap().date_editor = Some(editor);
        self.search_results.update(cx, |s, cx| {
            s.delegate_mut().blocked = true;
            cx.notify();
        });
        cx.notify();
    }
    pub(crate) fn clear_global_date_fields(
        &mut self,
        token: u64,
        session: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.global_search_visible(w, cx)
            && let Some(e) = self.date_editor(token, session)
        {
            e.clear(w, cx);
            cx.notify();
        }
    }
    pub(crate) fn cancel_global_date_filter(
        &mut self,
        token: u64,
        session: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.global_search_visible(w, cx) && self.date_editor(token, session).is_some() {
            self.discovery.search.as_mut().unwrap().date_editor = None;
            self.search_results.update(cx, |s, cx| {
                s.delegate_mut().blocked = false;
                cx.notify();
            });
            self.search_input.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
        }
    }
    pub(crate) fn apply_global_date_filter(
        &mut self,
        token: u64,
        session: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.global_search_visible(w, cx) {
            return;
        }
        let Some(dates) = self
            .date_editor(token, session)
            .and_then(|e| e.dates(cx).ok())
        else {
            return;
        };
        let search = self.discovery.search.as_ref().unwrap();
        if dates == search.dates {
            self.cancel_global_date_filter(token, session, w, cx);
            return;
        }
        // Changing the applied range invalidates the old cursor/selection.
        // Only the subsequent explicit Search button/Enter may submit a new query.
        if !search.query.is_empty() && !self.command(Command::ClearSearch, cx) {
            if let Some(search) = self.discovery.search.as_mut() {
                search.error = self.error.take();
            }
            cx.notify();
            return;
        }
        let search = self.discovery.search.as_mut().unwrap();
        search.dates = dates;
        search.date_editor = None;
        search.invalidate();
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.search_input.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    pub(crate) fn submit_search(&mut self, more: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.search_input.read(cx).is_composing()
        {
            return;
        }
        let Some(search) = self.discovery.search.as_ref() else {
            return;
        };
        if search.pending || search.date_editor.is_some() || search.jump_editor.is_some() {
            return;
        }
        let value = self.search_input.read(cx).value();
        let query = value.trim().to_owned();
        if !search.filter.accepts_query(&query) {
            return;
        }
        let scope = search.scope;
        let filter = search.filter;
        if scope.is_global() && !self.global_search_visible(w, cx) {
            return;
        }
        if scope.chat().is_some() && scope.chat() != self.conversation.chat_id {
            return;
        }
        if more && (search.query != query || !search.has_more()) {
            return;
        }
        let cursor = if more { search.cursor } else { 0 };
        let global_cursor = if more {
            search.global_cursor.clone()
        } else {
            String::new()
        };
        let Some(generation) = self.discovery.generation.checked_add(1) else {
            return;
        };
        let lease = (scope == SearchScope::Chats)
            .then(|| telegram_core::sponsored_peers::QueryLease::new(generation));
        if let Some(lease) = lease.as_ref()
            && (!w.is_window_active() || !w.visibility().is_visible())
        {
            lease.revoke();
        }
        let command = match scope {
            SearchScope::Chats => Command::SearchPublicPeers {
                generation,
                query: query.clone(),
                lease: lease.as_ref().unwrap().clone(),
            },
            SearchScope::GlobalMessages => Command::SearchGlobalMessages {
                generation,
                query: query.clone(),
                offset: global_cursor.clone(),
                dates: search.dates,
            },
            SearchScope::Messages(chat_id) => Command::SearchMessages {
                generation,
                chat_id,
                filter,
                query: query.clone(),
                from_message_id: cursor,
            },
        };
        if !self.command(command, cx) {
            if let Some(search) = self.discovery.search.as_mut() {
                search.error = self.error.take();
            }
            cx.notify();
            return;
        }
        self.discovery.generation = generation;
        if let Some(lease) = lease {
            self.peer_ads.begin(generation, query.clone(), lease);
        }
        let search = self.discovery.search.as_mut().unwrap();
        search.generation = generation;
        search.query = query;
        search.requested_cursor = cursor;
        search.requested_global_cursor = global_cursor;
        search.pending = true;
        search.error = None;
        if !more {
            search.loaded = false;
            search.cursor = 0;
            search.global_cursor.clear();
            search.global_limited = false;
        }
        self.search_results.update(cx, |s, cx| {
            if !more {
                s.delegate_mut().rows.clear();
                s.set_selected_index(None, w, cx);
            }
            s.delegate_mut().blocked = true;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn accept_chat_search(
        &mut self,
        generation: u64,
        query: String,
        chats: Vec<Chat>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(search) = self.discovery.search.as_mut() else {
            return;
        };
        if !search.accepts(generation, SearchScope::Chats, &query) {
            return;
        }
        search.loaded = true;
        search.pending = false;
        self.inbox.update(cx, |s, cx| {
            s.delegate_mut().remember(chats.clone());
            cx.notify();
        });
        self.search_results.update(cx, |s, cx| {
            s.delegate_mut().blocked = false;
            s.delegate_mut()
                .merge(chats.into_iter().map(SearchRow::Chat).collect(), false);
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
    }

    pub(crate) fn accept_message_search(
        &mut self,
        generation: u64,
        chat_id: i64,
        filter: MessageSearchFilter,
        query: String,
        messages: Vec<Message>,
        next: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(search) = self.discovery.search.as_mut() else {
            return;
        };
        if !search.accepts(generation, SearchScope::Messages(chat_id), &query)
            || search.filter != filter
            || self.conversation.chat_id != Some(chat_id)
        {
            return;
        }
        let append = search.requested_cursor != 0;
        search.pending = false;
        search.loaded = true;
        // Refuse a non-advancing cursor; don't make the same request indefinitely.
        search.cursor = if next != search.requested_cursor {
            next
        } else {
            0
        };
        self.search_results.update(cx, |s, cx| {
            s.delegate_mut().blocked = false;
            s.delegate_mut().merge(
                messages
                    .into_iter()
                    .filter(|m| m.chat_id == chat_id)
                    .map(SearchRow::Message)
                    .collect(),
                append,
            );
            if !append {
                s.set_selected_index(None, w, cx);
            }
            cx.notify();
        });
    }

    pub(crate) fn accept_global_message_search(
        &mut self,
        generation: u64,
        query: String,
        hits: Vec<GlobalSearchHit>,
        chats: Vec<Chat>,
        next: String,
        limited: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.global_search_visible(w, cx) {
            return;
        }
        let Some(search) = self
            .discovery
            .search
            .as_mut()
            .filter(|s| s.accepts(generation, SearchScope::GlobalMessages, &query))
        else {
            return;
        };
        let append = !search.requested_global_cursor.is_empty();
        search.loaded = true;
        search.pending = false;
        search.global_limited = limited;
        search.global_cursor =
            if next != search.requested_global_cursor && next.len() <= 4096 && !next.contains('\0')
            {
                next
            } else {
                String::new()
            };
        self.inbox.update(cx, |s, cx| {
            s.delegate_mut().remember(chats);
            cx.notify();
        });
        self.search_results.update(cx, |s, cx| {
            s.delegate_mut().blocked = false;
            s.delegate_mut()
                .merge(hits.into_iter().map(SearchRow::Global).collect(), append);
            if !append {
                s.set_selected_index(None, w, cx);
            }
            cx.notify();
        });
    }
    pub(crate) fn global_search_hit_invalidated(
        &mut self,
        generation: u64,
        chat: i64,
        message: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .discovery
            .search
            .as_ref()
            .is_some_and(|s| s.scope == SearchScope::GlobalMessages && s.generation == generation)
        {
            return;
        }
        self.search_results.update(cx, |s, cx| {
            s.delegate_mut()
                .rows
                .retain(|r| r.key() != (2, chat, message));
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
    }
    pub(crate) fn global_search_invalidated(
        &mut self,
        generation: u64,
        reason: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self
            .discovery
            .search
            .as_mut()
            .filter(|s| s.scope == SearchScope::GlobalMessages && s.generation == generation)
        else {
            return;
        };
        s.invalidate();
        s.error = Some(reason);
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Results::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
    }
    pub(crate) fn global_search_open_failed(
        &mut self,
        generation: u64,
        chat: i64,
        message: i64,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        if self.discovery.global_open == Some((generation, chat, message))
            && self.conversation.chat_id == Some(chat)
        {
            self.discovery.global_open = None;
            self.conversation.loading = false;
            self.conversation.history_error = Some(reason);
            cx.notify();
        }
    }
    pub(crate) fn search_failed(
        &mut self,
        generation: u64,
        chat_id: Option<i64>,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        // OpenSearchMessage can fail if TDLib removes a result before activation.
        // That failure belongs to the historical view, not a now-dismissed search.
        if self.discovery.location.is_some_and(|l| {
            !l.reached
                && generation == l.generation
                && chat_id == Some(l.chat)
                && self.conversation.chat_id == chat_id
        }) {
            self.conversation.loading = false;
            self.conversation.history_error = Some(reason);
            return;
        }
        let Some(search) = self.discovery.search.as_mut() else {
            return;
        };
        if search.pending && search.generation == generation && search.scope.chat() == chat_id {
            search.pending = false;
            search.error = Some(reason);
            if chat_id.is_none() {
                self.revoke_peer_ads(cx);
            }
            self.search_results.update(cx, |s, cx| {
                s.delegate_mut().blocked = false;
                cx.notify();
            });
        }
    }

    pub(crate) fn select_result(&mut self, row: SearchRow, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready()
            || self.settings.visible()
            || self.contacts.export_scope_blocked()
        {
            return;
        }
        let Some(search) = self.discovery.search.as_ref() else {
            return;
        };
        if !search.loaded
            || search.pending
            || search.date_editor.is_some()
            || search.jump_editor.is_some()
        {
            return;
        }
        let Some(row) = self
            .search_results
            .read(cx)
            .delegate()
            .rows
            .iter()
            .chain(self.search_results.read(cx).delegate().sponsored.iter())
            .find(|r| r.key() == row.key())
            .cloned()
        else {
            return;
        };
        match row {
            SearchRow::Global(hit)
                if search.scope == SearchScope::GlobalMessages
                    && self.global_search_visible(w, cx) =>
            {
                let generation = search.generation;
                if !self.command(
                    Command::OpenGlobalSearchResult {
                        generation,
                        chat_id: hit.chat_id,
                        message_id: hit.message_id,
                        destination: hit.destination,
                    },
                    cx,
                ) {
                    if let Some(s) = self.discovery.search.as_mut() {
                        s.error = self.error.take();
                    }
                    cx.notify();
                    return;
                }
                // Native open is explicitly authorized by this row activation.
                // Mount the matching conversation only; the actor verifies the
                // exact identity and actual history response/anchor.
                self.mount_conversation(hit.chat_id, w, cx);
                self.discovery.global_open = Some((generation, hit.chat_id, hit.message_id));
                if hit.destination == GlobalSearchDestination::Message {
                    self.discovery.location = Some(MessageLocation {
                        generation,
                        chat: hit.chat_id,
                        message: hit.message_id,
                        reached: false,
                        global: true,
                    });
                    self.conversation.history_from = Some(hit.message_id);
                }
                self.reading_focus.focus(w, cx);
                cx.notify();
            }
            SearchRow::Sponsored(peer) if search.scope == SearchScope::Chats => {
                self.review_peer_ad(peer, w, cx);
            }
            SearchRow::Chat(c) if search.scope == SearchScope::Chats => {
                self.inbox
                    .update(cx, |s, _| s.delegate_mut().remember(vec![c.clone()]));
                self.open_chat(c.id, w, cx);
            }
            SearchRow::Message(m)
                if search.scope == SearchScope::Messages(m.chat_id)
                    && self.conversation.chat_id == Some(m.chat_id) =>
            {
                let generation = search.generation;
                self.activate_ordinary_search_anchor(generation, m.chat_id, m.id, w, cx);
            }
            _ => {}
        }
    }

    fn activate_ordinary_search_anchor(
        &mut self,
        generation: u64,
        chat: i64,
        message: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.command(
            Command::OpenSearchMessage {
                generation,
                chat_id: chat,
                message_id: message,
            },
            cx,
        ) {
            if let Some(search) = self.discovery.search.as_mut() {
                search.error = self.error.take();
            }
            cx.notify();
            return false;
        }
        self.clear_search(w, cx);
        self.discovery.location = Some(MessageLocation {
            generation,
            chat: chat,
            message: message,
            reached: false,
            global: false,
        });
        self.invalidate_attachment_scope(cx);
        self.dismiss_photo(w, cx);
        self.dismiss_audio(cx);
        self.dismiss_voice(w, cx);
        self.dismiss_video(w, cx);
        self.leave_poll_creation_scope(w, cx);
        self.leave_private_contact_management_scope(w, cx);
        self.leave_context_block_scope(w, cx);
        self.close_profile_photos(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.leave_poll_stop_scope(w, cx);
        self.leave_text_delivery_scope(w, cx);
        self.clear_poll_drafts(cx);
        self.conversation.select(chat);
        self.restore_ordinary_if_pristine(chat);
        self.chat_tools.invalidate();
        self.conversation.history_from = Some(message);
        self.history.update(cx, |s, cx| s.reset(0, cx));
        self.reading_focus.focus(w, cx);
        cx.notify();
        true
    }

    pub(crate) fn reach_message(
        &mut self,
        chat_id: i64,
        message_id: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace_ready = self.workspace_ready();
        let Some(location) = self.discovery.location.as_mut() else {
            return;
        };
        if location.chat != chat_id
            || location.message != message_id
            || self.conversation.chat_id != Some(chat_id)
        {
            return;
        }
        if let Some(ix) = self
            .conversation
            .messages
            .iter()
            .position(|m| m.id == message_id)
        {
            location.reached = self.history.update(cx, |s, cx| s.scroll_to_item(ix, cx));
            if workspace_ready
                && location.reached
                && self.discovery.search.is_none()
                && !self.show_inbox
                && !self.settings.visible()
            {
                self.reading_focus.focus(w, cx);
            }
        }
    }

    pub(crate) fn search_panel(
        &self,
        scope: SearchScope,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self.search_input.read(cx).value();
        let search = self
            .discovery
            .search
            .as_ref()
            .expect("visible search has state");
        if let Some(editor) = search.jump_editor.as_ref() {
            return editor.render(cx);
        }
        let valid = search.filter.accepts_query(&query);
        let filter = search.filter;
        let rows = self.search_results.read(cx).delegate().count();
        let error = search.error.clone();
        v_flex()
            .min_h_0()
            .flex_1()
            .gap_2()
            .child(
                v_flex()
                    .px_3()
                    .gap_2()
                    .when(scope.is_global(),|v|v.child(h_flex().gap_2()
                        .child(Button::new("search-mode-chats").small().label("Chats").when(scope==SearchScope::Chats,|b|b.primary()).when(scope!=SearchScope::Chats,|b|b.ghost()).on_click(cx.listener(|v,_,w,cx|v.switch_global_search_mode(SearchScope::Chats,w,cx))))
                        .child(Button::new("search-mode-messages").small().label("Messages").when(scope==SearchScope::GlobalMessages,|b|b.primary()).when(scope!=SearchScope::GlobalMessages,|b|b.ghost()).on_click(cx.listener(|v,_,w,cx|v.switch_global_search_mode(SearchScope::GlobalMessages,w,cx))))))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(
                                Input::new(&self.search_input).aria_label(match scope {
                                    SearchScope::Chats => "Search Telegram chats",
                                    SearchScope::GlobalMessages=>"Search messages in your chats",
                                    SearchScope::Messages(_) => "Search messages in this chat",
                                }),
                            ))
                            .child(
                                Button::new("submit-search")
                                    .small()
                                    .label("Search")
                                    .loading(search.pending)
                                    .disabled(!valid || search.pending || search.date_editor.is_some())
                                    .on_click(cx.listener(|view, _, w, cx| {
                                        view.submit_search(false, w, cx)
                                    })),
                            ),
                    )
                    .when_some(scope.chat(),|v,chat|v.child(h_flex().items_center().gap_2().flex_wrap()
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Media type"))
                        .child(self.message_search_filter_button(chat,filter,cx))
                        .child(Button::new("jump-to-date").small().ghost().label("Jump to date…")
                            .on_click(cx.listener(move|v,_,w,cx|v.open_chat_date_jump(chat,w,cx))))))
                    .when(scope==SearchScope::GlobalMessages,|v|v.child(
                        h_flex().gap_2().flex_wrap().items_center()
                            .child(Button::new("global-date-edit").small().ghost().label("Dates…")
                                .accessibility_label("Edit global message search dates")
                                .disabled(search.pending||search.date_editor.is_some())
                                .on_click(cx.listener(|v,_,w,cx|v.open_global_date_filter(w,cx))))
                            .child(div().id("global-date-summary").test_support().role(Role::Label)
                                .aria_value(crate::global_search_dates::summary(search.dates))
                                .text_xs().text_color(cx.theme().muted_foreground)
                                .child(crate::global_search_dates::summary(search.dates)))
                    ))
                    .when_some(search.date_editor.as_ref(),|v,e|v.child(e.render(cx)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(match scope {
                                SearchScope::Chats => {
                                    "Search Telegram, including chats outside this list."
                                }
                                SearchScope::GlobalMessages=>"Your chats, including archive (not secret chats). Topic results open the chat only.",
                                SearchScope::Messages(_) if filter!=MessageSearchFilter::All => "Search text is optional.",
                                SearchScope::Messages(_) => "Search messages in this conversation.",
                            }),
                    )
                    .when(query.trim().chars().count() > 256, |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child("Enter up to 256 characters."),
                        )
                    })
                    .when_some(self.peer_ads.problem_for(search.generation), |v, e| v.child(div().text_xs().text_color(cx.theme().muted_foreground).child(e)))
                    .when_some(error, |v, e| {
                        v.child(div().text_sm().text_color(cx.theme().danger).child(e))
                    })
                    .when(search.date_editor.is_none() && (!search.query.is_empty() || (search.submitted() && filter!=MessageSearchFilter::All)), |v| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(if search.query.is_empty(){format!("Results · {}",filter.label())}
                                    else if filter!=MessageSearchFilter::All{format!("{} · “{}”",filter.label(),search.query)}
                                    else{format!("Results for “{}”",search.query)}),
                        )
                    }),
            )
            .child(div().id("search-result-list").test_support().flex_1().min_h_0().child(if search.date_editor.is_some(){
                div().px_3().text_sm().text_color(cx.theme().muted_foreground).child("Apply or cancel to return to search.").into_any_element()
            }else if rows != 0 {
                List::new(&self.search_results)
                    .size_full()
                    .into_any_element()
            } else {
                v_flex()
                    .px_3()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if search.pending {
                        "Searching…"
                    } else if search.error.is_some() {
                        "Try searching again."
                    } else if search.loaded && search.has_more() {
                        "No results on this page. More results are available."
                    } else if search.loaded {
                        "No results found."
                    } else {
                        if filter==MessageSearchFilter::All {"Enter a query, then press Search."}
                        else {"Press Search to browse this media type."}
                    })
                    .into_any_element()
            }))
            .when(search.date_editor.is_none() && search.global_limited, |v|v.child(div().px_3().pb_2().text_xs().text_color(cx.theme().muted_foreground).child("More results are unavailable in this search. Refine the query.")))
            .when(search.date_editor.is_none() && search.has_more(), |v| {
                v.child(
                    div().p_3().child(
                        Button::new("more-results")
                            .small()
                            .label("More results")
                            .disabled(search.pending||search.date_editor.is_some())
                            .loading(search.pending)
                            .on_click(
                                cx.listener(|view, _, w, cx| view.submit_search(true, w, cx)),
                            ),
                    ),
                )
            })
            .into_any_element()
    }
}

pub(crate) fn new_search_input(w: &mut Window, cx: &mut Context<Desktop>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).placeholder("Search…"))
}

#[cfg(test)]
mod tests {
    use super::{ChatList, Discovery, Folder, Search, SearchScope};

    #[test]
    fn results_must_match_scope_generation_and_submitted_query() {
        let mut s = Search::new(SearchScope::Messages(8));
        s.pending = true;
        s.generation = 3;
        s.query = "query".into();
        assert!(s.accepts(3, SearchScope::Messages(8), "query"));
        assert!(!s.accepts(3, SearchScope::Messages(9), "query"));
        assert!(!s.accepts(2, SearchScope::Messages(8), "query"));
        assert!(!s.accepts(3, SearchScope::Messages(8), "other"));
        s.invalidate();
        assert!(!s.accepts(3, SearchScope::Messages(8), "query"));
    }

    #[test]
    fn folder_order_is_authoritative_and_main_position_is_bounded() {
        let model = Discovery {
            folders: vec![Folder {
                id: 8,
                name: "Work".into(),
            }],
            main_position: 100,
            ..Default::default()
        };
        assert_eq!(
            model.lists(),
            vec![
                (ChatList::Folder(8), "Work".into()),
                (ChatList::Main, "All chats".into()),
                (ChatList::Archive, "Archived chats".into())
            ]
        );
    }
}
