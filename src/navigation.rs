//! App-local navigation. Native Kit inputs, popup menus and dialogs retain
//! their own key contexts and take precedence over workspace navigation.
use crate::{desktop::Desktop, discovery::SearchScope};
use gpui_kit::{
    base::actions::Cancel,
    component::{button::*, input::AnyInputState, kbd::Kbd, scroll::ScrollableElement as _, *},
    *,
};
use telegram_core::AuthStage;

pub(crate) const CONTEXT: &str = "SedgeWorkspace";
gpui_kit::actions!(
    sedge_navigation,
    [
        FindConversation,
        FindTelegram,
        OpenContacts,
        SwitchPane,
        ShortcutHelp
    ]
);

pub(crate) fn init(cx: &mut App) {
    crate::transcript::init(cx);
    let mac = cx.platform_info().is_mac();
    cx.bind_keys([
        KeyBinding::new(
            if mac { "cmd-f" } else { "ctrl-f" },
            FindConversation,
            Some(CONTEXT),
        ),
        KeyBinding::new(
            if mac { "cmd-shift-f" } else { "ctrl-shift-f" },
            FindTelegram,
            Some(CONTEXT),
        ),
        KeyBinding::new(
            if mac { "cmd-n" } else { "ctrl-n" },
            OpenContacts,
            Some(CONTEXT),
        ),
        KeyBinding::new("f6", SwitchPane, Some(CONTEXT)),
        KeyBinding::new("f1", ShortcutHelp, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Inbox,
    Conversation(i64),
}
pub(crate) struct Navigation {
    pub workspace: FocusHandle,
    pub inbox: FocusHandle,
    pub conversation: FocusHandle,
    pub settings: FocusHandle,
    search_origin: Option<Pane>,
    settings_origin: Option<Pane>,
    settings_topic_editor: Option<(telegram_core::forum::ConversationKey, u64)>,
    settings_comment_editor: Option<(crate::thread_view::CommentDraftKey, u64)>,
    composing_escape: bool,
}

impl Navigation {
    pub fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            workspace: cx.focus_handle(),
            inbox: cx.focus_handle(),
            conversation: cx.focus_handle(),
            settings: cx.focus_handle(),
            search_origin: None,
            settings_origin: None,
            settings_topic_editor: None,
            settings_comment_editor: None,
            composing_escape: false,
        }
    }
    pub fn reset(&mut self) {
        self.search_origin = None;
        self.settings_origin = None;
        self.settings_topic_editor = None;
        self.settings_comment_editor = None;
        self.composing_escape = false;
    }
}

pub(crate) fn composing(window: &mut Window, cx: &mut App) -> bool {
    match window.focused_input(cx) {
        Some(AnyInputState::Input(s)) => s.read(cx).is_composing(),
        Some(AnyInputState::Textarea(s)) => s.read(cx).is_composing(),
        Some(AnyInputState::Editor(s)) => s.read(cx).is_composing(),
        _ => false,
    }
}

impl Desktop {
    pub(crate) fn narrow(window: &Window) -> bool {
        window.viewport_size().width < window.rem_size() * 45.
    }
    pub(crate) fn workspace_ready(&self) -> bool {
        matches!(self.stage, Some(AuthStage::Ready))
            && !self.is_closing()
            && !self.disconnecting
            && !self.account.signout_pending
    }

    /// Restrict application navigation to the mounted, focused workspace.
    /// A modal or popup belongs to Kit; never move focus underneath it.
    fn accepts_shortcut(&self, w: &mut Window, cx: &mut App) -> bool {
        self.workspace_ready()
            && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && self.navigation.workspace.contains_focused(w, cx)
            && !composing(w, cx)
    }

    fn accepts_chat_shortcut(&self, w: &mut Window, cx: &mut App) -> bool {
        !self.settings.visible() && self.accepts_shortcut(w, cx)
    }

    pub(crate) fn remember_settings_origin(&mut self, w: &Window, cx: &App) {
        self.navigation.settings_origin = Some(self.active_pane(w, cx));
        self.navigation.settings_comment_editor = self.thread_view.focused_editor(w, cx);
        self.navigation.settings_topic_editor = self
            .forum_view
            .topic
            .as_ref()
            .filter(|t| t.editor.read(cx).focus_handle(cx).is_focused(w))
            .map(|t| (t.key, t.generation));
    }
    pub(crate) fn restore_settings_origin(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        restore: bool,
    ) {
        let origin = self.navigation.settings_origin.take();
        let topic_editor = self.navigation.settings_topic_editor.take();
        let comment_editor = self.navigation.settings_comment_editor.take();
        if !restore {
            return;
        }
        let pane = origin.unwrap_or_else(|| self.active_pane(w, cx));
        if let Some((target, generation)) = comment_editor
            && self.comment_writable(target, generation)
            && let Some(editor) = self.thread_view.editor(target, generation)
        {
            self.show_inbox = false;
            editor.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
            return;
        }
        if let Some((key, generation)) = topic_editor
            && self.topic_writable(key, generation, cx)
            && let Some(t) = self.forum_view.topic.as_ref()
        {
            self.show_inbox = false;
            t.editor.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
            return;
        }
        // Settings keeps the actual search entity and query alive, but the
        // underlying search input was unmounted. Return to that surface
        // without resetting the query or creating a new request.
        if let Some(scope) = self.discovery.search.as_ref().map(|s| s.scope)
            && match (scope, pane) {
                (SearchScope::Chats | SearchScope::GlobalMessages, Pane::Inbox) => true,
                (SearchScope::Messages(a), Pane::Conversation(b)) => a == b,
                _ => false,
            }
        {
            self.expose_search_scope(scope, w);
            self.search_input.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
        } else {
            self.focus_pane(pane, w, cx);
        }
    }

    fn active_pane(&self, w: &Window, cx: &App) -> Pane {
        if let Some(id) = self.conversation.chat_id
            && if Self::narrow(w) {
                !self.show_inbox
            } else {
                self.navigation.conversation.contains_focused(w, cx)
                    || (!self.navigation.inbox.contains_focused(w, cx) && !self.show_inbox)
            }
        {
            Pane::Conversation(id)
        } else {
            Pane::Inbox
        }
    }

    fn focus_pane(&mut self, pane: Pane, w: &mut Window, cx: &mut Context<Self>) {
        match pane {
            Pane::Conversation(id) if self.conversation.chat_id == Some(id) => {
                self.show_inbox = false;
                self.focus_conversation(id, w, cx);
            }
            _ => {
                self.stop_outgoing_typing();
                self.invalidate_attachment_scope(cx);
                self.dismiss_voice(w, cx);
                self.leave_context_block_scope(w, cx);
                self.close_profile_photos(w, cx);
                self.close_member_overview(w, cx);
                self.close_group_info(w, cx);
                self.leave_private_contact_management_scope(w, cx);
                if Self::narrow(w) {
                    self.suspend_sponsored(cx);
                    self.exports.invalidate();
                    self.dismiss_audio(cx);
                    self.dismiss_video(w, cx);
                    self.leave_poll_creation_scope(w, cx);
                    self.leave_poll_stop_scope(w, cx);
                    self.leave_text_delivery_scope(w, cx);
                    self.clear_poll_drafts(cx);
                }
                self.show_inbox = true;
                self.inbox.update(cx, |s, cx| s.focus(w, cx));
            }
        }
        cx.notify();
    }
    pub(crate) fn go_to_inbox(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.exports.invalidate();
        if self.settings.visible() {
            return;
        }
        self.clear_search(w, cx);
        self.focus_pane(Pane::Inbox, w, cx);
    }

    pub(crate) fn remember_search_origin(&mut self, w: &Window, cx: &App) {
        if self.navigation.search_origin.is_none() {
            self.navigation.search_origin = Some(self.active_pane(w, cx));
        }
    }
    pub(crate) fn expose_search_scope(&mut self, scope: SearchScope, _w: &Window) {
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.revoke_sponsored_binding_now();
        self.exports.invalidate();
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        // Desktop widths keep both panes; a subsequent compact resize must
        // mount the pane that owns the active search and its focus.
        self.show_inbox = scope.is_global();
    }
    pub(crate) fn restore_after_search(
        &mut self,
        scope: SearchScope,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.navigation.search_origin.take().unwrap_or(match scope {
            SearchScope::Chats | SearchScope::GlobalMessages => Pane::Inbox,
            SearchScope::Messages(id) => Pane::Conversation(id),
        });
        self.focus_pane(pane, w, cx);
    }

    pub(crate) fn find_conversation(
        &mut self,
        _: &FindConversation,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_chat_shortcut(w, cx) {
            cx.propagate();
            return;
        }
        if self.scoped_history_active() {
            if self.navigation.conversation.contains_focused(w, cx) {
                // Ctrl+F in a directory focuses its actual topic-name search.
                // Topic-message search is not supported; never open the
                // retained ordinary chat search behind the separate topic scope.
                if self.forum_view.active() && self.forum_view.topic.is_none() {
                    self.focus_forum(w, cx);
                }
                return;
            }
            self.begin_search(SearchScope::Chats, w, cx);
            return;
        }
        let visible = self
            .conversation
            .chat_id
            .filter(|_| !Self::narrow(w) || !self.show_inbox);
        let scope = visible
            .map(SearchScope::Messages)
            .unwrap_or(SearchScope::Chats);
        self.begin_search(scope, w, cx);
    }
    pub(crate) fn find_telegram(
        &mut self,
        _: &FindTelegram,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_chat_shortcut(w, cx) {
            cx.propagate();
            return;
        }
        self.begin_search(
            self.discovery.global_scope().unwrap_or(SearchScope::Chats),
            w,
            cx,
        );
    }
    pub(crate) fn contacts_shortcut(
        &mut self,
        _: &OpenContacts,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_chat_shortcut(w, cx) {
            cx.propagate();
            return;
        }
        self.show_contacts(w, cx);
    }
    pub(crate) fn switch_pane(&mut self, _: &SwitchPane, w: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_chat_shortcut(w, cx) || self.discovery.search.is_some() {
            cx.propagate();
            return;
        }
        let Some(id) = self.conversation.chat_id else {
            cx.propagate();
            return;
        };
        let target = match self.active_pane(w, cx) {
            Pane::Inbox => Pane::Conversation(id),
            Pane::Conversation(_) => Pane::Inbox,
        };
        self.focus_pane(target, w, cx);
    }

    /// Kit's Input Escape unmarks an IME composition before bubbling. Capture
    /// whether composition was active so that same keystroke never navigates.
    pub(crate) fn before_input_escape(
        &mut self,
        _: &gpui_kit::component::input::Escape,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigation.composing_escape = composing(w, cx);
        if self.composer.read(cx).focus_handle(cx).is_focused(w)
            && self.composer.read(cx).is_composing()
        {
            self.typing_preedit();
        }
        cx.propagate();
    }
    pub(crate) fn after_input_escape(
        &mut self,
        _: &gpui_kit::component::input::Escape,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.navigation.composing_escape) {
            // Input already unmarked the text; stop this keystroke before a
            // less-specific Escape/Cancel binding can close the search.
            cx.stop_propagation();
            return;
        }
        self.navigate_back(w, cx);
    }
    /// On platforms that deliver Enter while an IME range is still marked,
    /// commit that range with Kit's native input API. Only a later deliberate
    /// Enter can send a message or submit the search. Other inputs and dialogs
    /// keep complete ownership of Enter.
    pub(crate) fn before_input_enter(
        &mut self,
        _: &gpui_kit::component::input::Enter,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.visible() || w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            cx.propagate();
            return;
        }
        let in_composer = self.composer.read(cx).focus_handle(cx).is_focused(w)
            && self.composer.read(cx).is_composing();
        let in_search = self.discovery.search.is_some()
            && self.search_input.read(cx).focus_handle(cx).is_focused(w)
            && self.search_input.read(cx).is_composing();
        let in_forum = self.forum_view.active()
            && self.forum_view.topic.is_none()
            && self.forum_query.read(cx).focus_handle(cx).is_focused(w)
            && self.forum_query.read(cx).is_composing();
        let comment_editor = self
            .thread_view
            .focused_editor(w, cx)
            .and_then(|(target, generation)| self.thread_view.editor(target, generation))
            .filter(|editor| editor.read(cx).is_composing());
        let topic_editor = self
            .forum_view
            .topic
            .as_ref()
            .filter(|t| {
                t.editor.read(cx).focus_handle(cx).is_focused(w) && t.editor.read(cx).is_composing()
            })
            .map(|t| t.editor.clone());
        if let Some(editor) = comment_editor {
            editor.update(cx, |s, cx| s.unmark_text(w, cx));
            cx.stop_propagation();
        } else if let Some(editor) = topic_editor {
            editor.update(cx, |s, cx| s.unmark_text(w, cx));
            cx.stop_propagation();
        } else if in_forum {
            self.forum_query.update(cx, |s, cx| s.unmark_text(w, cx));
            cx.stop_propagation();
        } else if in_composer && !self.scoped_history_active() {
            self.typing_preedit();
            self.composer.update(cx, |s, cx| s.unmark_text(w, cx));
            cx.stop_propagation();
        } else if in_search {
            self.search_input.update(cx, |s, cx| s.unmark_text(w, cx));
            cx.stop_propagation();
        } else {
            cx.propagate();
        }
    }
    pub(crate) fn back_action(&mut self, _: &Cancel, w: &mut Window, cx: &mut Context<Self>) {
        self.navigate_back(w, cx);
    }
    fn navigate_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_shortcut(w, cx) {
            cx.propagate();
            return;
        }
        let focused_input = w.focused_input(cx);
        if self.settings.visible() {
            if self.navigation.settings.contains_focused(w, cx) && focused_input.is_none() {
                self.close_settings_view(w, cx, true);
            } else {
                cx.propagate();
            }
            return;
        }
        if self.thread_view.active() && self.navigation.conversation.contains_focused(w, cx) {
            // The scoped discussion owns focus; Back restores the exact
            // source channel without activating its retained composer.
            if focused_input.is_none() {
                let _ = self.close_comments(w, cx);
            } else {
                cx.propagate();
            }
            return;
        }
        if self.forum_view.active() && self.navigation.conversation.contains_focused(w, cx) {
            // A topic transcript can go back to the directory; a focused input
            // remains an editor, including the first Escape of IME composition.
            if focused_input.is_none() {
                if self.forum_view.topic.is_some() {
                    self.back_to_topics(w, cx);
                } else {
                    let _ = self.close_topics(w, cx);
                }
            } else {
                cx.propagate();
            }
            return;
        }
        if let Some(search) = &self.discovery.search {
            let relevant = match search.scope {
                SearchScope::Chats | SearchScope::GlobalMessages => {
                    self.navigation.inbox.contains_focused(w, cx)
                }
                SearchScope::Messages(_) => self.navigation.conversation.contains_focused(w, cx),
            };
            if relevant
                && focused_input
                    .as_ref()
                    .is_none_or(|s| s.as_input() == Some(&self.search_input))
            {
                self.clear_search(w, cx);
                return;
            }
            // Search isn't the focused surface; leave it alone.
            cx.propagate();
            return;
        }
        // No Escape navigation from another editable field (composer, caption,
        // or local inbox filter). F6 moves focus without touching the draft.
        if focused_input.is_some() {
            cx.propagate();
            return;
        }
        if self.navigation.conversation.contains_focused(w, cx)
            && self.conversation.chat_id.is_some()
        {
            self.go_to_inbox(w, cx);
        } else {
            cx.propagate();
        }
    }

    pub(crate) fn shortcut_help_action(
        &mut self,
        _: &ShortcutHelp,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_shortcut(w, cx) {
            cx.propagate();
            return;
        }
        self.show_shortcut_help(w, cx);
    }
    pub(crate) fn show_shortcut_help(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready() || w.has_active_dialog(cx) || w.has_active_sheet(cx) {
            return;
        }
        self.stop_outgoing_typing();
        self.suspend_sponsored(cx);
        w.open_dialog(cx, |dialog,w,cx| {
            let actions: [(&str,Box<dyn Action>);6]=[
                ("Find messages, chats or topic names",Box::new(FindConversation)),
                ("Search Telegram chats",Box::new(FindTelegram)),
                ("Open contacts",Box::new(OpenContacts)),
                ("Switch list and conversation",Box::new(SwitchPane)),
                ("Back from search, topic, comments, chat or Settings",Box::new(Cancel)),
                ("Show keyboard shortcuts",Box::new(ShortcutHelp)),
            ];
            let mut rows=v_flex().gap_2();
            for (index,(label,action)) in actions.into_iter().enumerate(){
                let Some(binding)=w.highest_precedence_binding_for_action_in_context(&*action,KeyContext::parse(CONTEXT).expect("workspace context")) else{continue;};
                let shortcut=binding.keystrokes().iter()
                    .map(|stroke|stroke.display(cx.platform_info().os).to_string()).collect::<Vec<_>>().join(" ");
                if let Some(key)=Kbd::binding_for_action(&*action,Some(CONTEXT),w){
                    rows=rows.child(h_flex().id(("shortcut-row",index))
                        .test_support().role(Role::Group).aria_label(format!("{label}: {shortcut}"))
                        .gap_3().items_center().justify_between()
                        .child(div().min_w_0().flex_1().text_sm().child(label))
                        .child(key));
                }
            }
            dialog.title("Keyboard shortcuts").child(
                v_flex().gap_3().max_h(rems(16.)).overflow_y_scrollbar()
                    .child(rows)
                    .child(div().text_xs().text_color(cx.theme().muted_foreground)
                        .child("Search, Contacts and F6 apply to chats, not Settings. Page Up/Down and Home/End navigate the focused transcript. Dialogs and text editors keep their own keyboard behavior."))
            ).footer(h_flex().justify_end().child(Button::new("close-shortcut-help")
                .label("Done").on_click(|_,w,cx|w.close_dialog(cx))))
        });
    }
}
