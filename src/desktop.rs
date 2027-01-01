use crate::attachments::{Attachments, MediaTarget};
use crate::forwarding::Forwarding;
use crate::message_actions::{Availability, ComposeIntent, Grants, MessageTools, Target};
use crate::reactions::Reactions;
use crate::{
    account::{Account, valid_email, valid_email_code},
    chat_list::Inbox,
    chat_organization::ChatTools,
    discovery::{Discovery, Results, new_search_input},
    forum::{ForumView, TopicRows},
    timeline::{Conversation, HistoryRequest},
};
use async_channel::Sender;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme,
    input::{InputEvent, InputState, TextareaState},
    list::{ListEvent, ListState},
    message_scroller::MessageScrollerState,
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use telegram_core::{AuthStage, ChatList, Command, DcMode, Event, Options};

pub(crate) struct Desktop {
    pub account: Account,
    pub(crate) profile_switch: crate::profile_switch::ProfileSwitch,
    pub settings: crate::settings_workspace::Settings,
    pub(crate) notifications: crate::notifications::Notifications,
    pub(crate) private_drafts: crate::private_drafts::PrivateDrafts,
    pub(crate) cloud_draft: crate::cloud_draft_ui::CloudDraftUi,
    pub(crate) typing: crate::typing::Typing,
    pub(crate) read_receipts: crate::read_receipts::ReadReceipts,
    pub contacts: crate::contacts::Contacts,
    pub member_overview: crate::member_overview::MemberOverview,
    pub(crate) profile_photos: crate::profile_photo_ui::ProfilePhotoUi,
    pub group_info: crate::group_info::GroupInfoUi,
    pub contact_management: crate::contact_management::ContactManagement,
    pub(crate) contact_cards: crate::contact_card_ui::ContactCardUi,
    pub forwarding: Forwarding,
    pub reactions: Reactions,
    pub polls: crate::polls::PollTools,
    pub poll_creation: crate::poll_creation::PollCreation,
    pub poll_stop: crate::poll_stop::PollStopTools,
    pub folder_ui: crate::folder_creation_ui::FolderUi,
    pub poll_voters_ui: crate::poll_voter_ui::VoterUi,
    pub quote_ui: crate::quote_ui::QuoteUi,
    pub text_delivery: crate::text_delivery::TextDelivery,
    pub attachments: Attachments,
    pub(crate) locations: crate::location_ui::Locations,
    pub(crate) exports: crate::attachment_export::Exports,
    pub photo_viewer: crate::photo_viewer::PhotoViewer,
    pub audio_player: crate::audio_player::AudioPlayer,
    pub video_viewer: crate::video_viewer::VideoViewer,
    pub voice_recorder: crate::voice_recorder::VoiceRecorder,
    pub stage: Option<AuthStage>,
    pub error: Option<String>,
    pub auth_pending: bool,
    pub disconnecting: bool,
    pub commands: Option<Sender<Command>>,
    pub connection: Option<String>,
    pub inbox: Entity<ListState<Inbox>>,
    pub chat_tools: ChatTools,
    pub block_user: crate::block_user::BlockUser,
    pub forum_view: ForumView,
    pub thread_view: crate::thread_view::ThreadView,
    pub thread_history: Entity<MessageScrollerState>,
    pub forum_rows: Entity<ListState<TopicRows>>,
    pub forum_query: Entity<InputState>,
    pub forum_history: Entity<MessageScrollerState>,
    pub discovery: Discovery,
    pub search_input: Entity<InputState>,
    pub search_results: Entity<ListState<Results>>,
    pub loading_chats: bool,
    pub more_chats: bool,
    pub conversation: Conversation,
    pub message_tools: MessageTools,
    pub(crate) bot_keyboard: crate::bot_keyboard::BotKeyboardUi,
    pub rich: crate::rich_text::RichText,
    pub history: Entity<MessageScrollerState>,
    pub composer: Entity<TextareaState>,
    pub reading_focus: FocusHandle,
    pub transcript_paging: crate::transcript::TranscriptPaging,
    pub(crate) sponsored: crate::sponsored::SponsoredUi,
    pub(crate) peer_ads: crate::sponsored_peers::Ui,
    pub navigation: crate::navigation::Navigation,
    pub show_inbox: bool,
    closing: bool,
    session_epoch: u64,
    _subscriptions: Vec<Subscription>,
}

impl Desktop {
    #[cfg(all(test, feature = "ui-tests"))]
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_dc(window, cx, DcMode::Production)
    }
    pub fn new_with_dc(window: &mut Window, cx: &mut Context<Self>, dc: DcMode) -> Self {
        let account = Account::new(window, cx, dc);
        let inbox = cx.new(|cx| ListState::new(Inbox::default(), window, cx).searchable(true));
        let search_input = new_search_input(window, cx);
        let search_results = cx.new(|cx| ListState::new(Results::default(), window, cx));
        let forum_rows = cx.new(|cx| ListState::new(TopicRows::default(), window, cx));
        let forum_query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search topic names…"));
        let forum_history =
            cx.new(|cx| MessageScrollerState::new(0, cx).with_alignment(ListAlignment::Bottom));
        let thread_history =
            cx.new(|cx| MessageScrollerState::new(0, cx).with_alignment(ListAlignment::Bottom));
        let history =
            cx.new(|cx| MessageScrollerState::new(0, cx).with_alignment(ListAlignment::Bottom));
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write a message")
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        let mut subscriptions = vec![
            cx.subscribe_in(&inbox, window, |this, entity, event, w, cx| {
                if let ListEvent::Confirm(ix) = event {
                    if let Some(id) = entity.read(cx).delegate().row(*ix).map(|c| c.id) {
                        this.open_chat(id, w, cx);
                    }
                }
            }),
            cx.subscribe_in(&forum_query, window, |view, _, event, w, cx| match event {
                InputEvent::PressEnter { .. }
                    if view.forum_query.read(cx).focus_handle(cx).is_focused(w) =>
                {
                    view.submit_topic_query(w, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&forum_rows, window, |view, state, event, w, cx| {
                if let ListEvent::Confirm(ix) = event {
                    if let Some(key) = state.read(cx).delegate().row(*ix).map(|t| t.key) {
                        view.select_topic(key, w, cx);
                    }
                }
            }),
            cx.subscribe_in(&search_input, window, |this, _, event, w, cx| match event {
                InputEvent::Change => this.search_text_changed(w, cx),
                InputEvent::PressEnter { .. }
                    if this.search_input.read(cx).focus_handle(cx).is_focused(w) =>
                {
                    this.submit_search(false, w, cx)
                }
                _ => {}
            }),
            cx.subscribe_in(&search_results, window, |this, entity, event, w, cx| {
                if let ListEvent::Confirm(ix) = event {
                    if let Some(row) = entity.read(cx).delegate().row(*ix).cloned() {
                        this.select_result(row, w, cx);
                    }
                }
            }),
            cx.subscribe_in(&composer, window, |this, _, event, _, cx| match event {
                InputEvent::Change => {
                    this.interrupt_sponsored_paint();
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.interrupt_sponsored_paint();
                    this.stop_outgoing_typing();
                    if this.read_receipts.active() {
                        this.interrupt_read_receipts();
                        cx.notify();
                    }
                }
                InputEvent::Focus => {
                    if this.sponsored.active() {
                        this.interrupt_sponsored_paint();
                        cx.notify();
                    }
                    if this.read_receipts.active() {
                        this.interrupt_read_receipts();
                        cx.notify();
                    }
                }
                _ => {}
            }),
            cx.subscribe_in(
                &composer,
                window,
                |this, state, event: &gpui_kit::component::input::InputEditsEvent, w, cx| {
                    this.interrupt_sponsored_paint();
                    this.composer_typing_edit(event, w, cx);
                    if let Some(id) = this.conversation.chat_id
                        && this.edit_request_in(id)
                    {
                        if state.read(cx).value().as_ref() != this.conversation.draft(id) {
                            this.sync_composer(id, w, cx);
                        }
                        return;
                    }
                    if let Some(id) = this.conversation.chat_id
                        && matches!(
                            this.message_tools.intents.get(&id),
                            Some(ComposeIntent::Edit { .. })
                        )
                    {
                        this.edit_input(id, event, w, cx);
                        return;
                    }
                    if let Some(id) = this.conversation.chat_id
                        && !matches!(
                            this.message_tools.intents.get(&id),
                            Some(ComposeIntent::Edit { .. })
                        )
                    {
                        let Some((_, after)) = event.edits().last() else {
                            return;
                        };
                        let value = after.to_string();
                        if state.read(cx).is_composing() || state.read(cx).value().as_ref() != value
                        {
                            return;
                        }
                        if !this.ordinary_edit_surface(id, w, cx) {
                            // A late editor callback from underneath a modal or
                            // hidden scope must not alter either the model or
                            // the retained input shown when the user returns.
                            if state.read(cx).value().as_ref() != this.conversation.draft(id) {
                                this.sync_composer(id, w, cx);
                            }
                            return;
                        }
                        for (edit, after) in event.edits() {
                            this.rich.on_edit(
                                id,
                                edit.start_byte..edit.old_end_byte,
                                edit.new_end_byte,
                                &after.to_string(),
                            );
                        }
                        this.conversation.record_edit(id, value);
                        this.capture_ordinary_draft(id, cx);
                        cx.notify();
                    }
                },
            ),
            cx.observe(&composer, |this, state, cx| {
                this.reconcile_cloud_queue_text(cx);
                if state.read(cx).is_composing() {
                    this.interrupt_read_receipts();
                    this.typing_preedit();
                }
                if this
                    .rich
                    .observe_selection(!state.read(cx).selected_range().is_empty())
                {
                    cx.notify();
                }
            }),
        ];
        for field in [
            &account.api_id,
            &account.api_hash,
            &account.phone,
            &account.code,
            &account.password,
            &account.email,
            &account.email_code,
            &account.first_name,
            &account.last_name,
        ] {
            subscriptions.push(cx.subscribe_in(field, window, |this, state, event, w, cx| {
                match event {
                    InputEvent::PressEnter { .. }
                        if this.stage.is_none() && state == &this.account.api_id =>
                    {
                        this.account.api_hash.update(cx, |s, cx| s.focus(w, cx));
                    }
                    InputEvent::PressEnter { .. }
                        if matches!(this.stage, Some(AuthStage::Registration { .. })) =>
                    {
                        // Registration requires its own explicit action after consent;
                        // typing in a name must never submit the account.
                        if state == &this.account.first_name {
                            this.account.last_name.update(cx, |s, cx| s.focus(w, cx));
                        }
                    }
                    InputEvent::PressEnter { .. } => this.submit_account(w, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            }));
        }
        subscriptions.push(cx.observe_window_activation(window, |this, w, cx| {
            this.reconcile_notifications(w);
            this.reconcile_contact_card(w, cx);
            this.reconcile_cloud_draft(w, cx);
            this.reconcile_location(w, cx);
            this.cancel_inactive_capture(w, cx);
            this.reconcile_typing(w, cx);
            cx.notify();
        }));
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            view.update(cx, |this, cx| {
                if this.commands.is_none() {
                    return true;
                }
                // A switch request may still be refused by the native owner.
                // Do not turn it into a forced process shutdown.
                if this.profile_switch.pending() {
                    return false;
                }
                if !this.closing {
                    if !this.command(Command::Shutdown, cx) {
                        return true;
                    }
                    this.closing = true;
                    this.dismiss_workspace_on_auth_change(w, cx);
                    cx.notify();
                }
                false
            })
            .unwrap_or(true)
        });
        let reading_focus = cx.focus_handle().tab_index(0).tab_stop(true);
        subscriptions.push(cx.on_blur(&reading_focus, window, |view, _, cx| {
            view.interrupt_sponsored_paint();
            view.transcript_paging.cancel();
            view.interrupt_read_receipts();
            cx.notify();
        }));
        subscriptions.push(cx.on_focus(&reading_focus, window, |view, w, cx| {
            if view.read_receipts.active() {
                view.interrupt_read_receipts();
                w.refresh();
                cx.notify();
            }
        }));
        subscriptions.push(cx.observe_window_bounds(window, |view, w, cx| {
            if view.read_receipts.active() {
                view.interrupt_read_receipts();
                w.refresh();
                cx.notify();
            }
        }));
        subscriptions.push(cx.observe_window_visibility(window, |view, _, w, cx| {
            view.reconcile_contact_card(w, cx);
            view.reconcile_cloud_draft(w, cx);
            view.reconcile_location(w, cx);
            view.reconcile_notifications(w);
            if !w.visibility().is_visible() {
                view.invalidate_cache_ui();
                view.reset_peer_ads(w, cx);
                view.leave_quote(w, cx);
                view.leave_poll_voters(w, cx);
                view.leave_folder_creation(w, cx);
                view.leave_contact_group_workflow(cx);
                view.close_profile_photos(w, cx);
                view.dismiss_hidden_animation(w, cx);
                view.close_bot_callback(w, cx);
                view.interrupt_content_open();
                view.revoke_sticker_scope(cx);
            }
            if view.read_receipts.active() {
                view.interrupt_read_receipts();
                w.refresh();
                cx.notify();
            }
        }));
        subscriptions.push(cx.observe(&history, |view, _, cx| {
            if view.read_receipts.active() {
                view.interrupt_read_receipts();
                cx.notify();
            }
        }));
        subscriptions.push(cx.observe_window_activation(window, |view, w, cx| {
            if view.read_receipts.active() {
                view.interrupt_read_receipts();
                w.refresh();
                cx.notify();
            }
            if !w.is_window_active() {
                view.invalidate_cache_ui();
                view.reset_peer_ads(w, cx);
                view.leave_quote(w, cx);
                view.leave_poll_voters(w, cx);
                view.leave_folder_creation(w, cx);
                view.leave_contact_group_workflow(cx);
                view.close_profile_photos(w, cx);
                view.dismiss_hidden_animation(w, cx);
                view.close_bot_callback(w, cx);
                view.interrupt_content_open();
                view.revoke_sticker_scope(cx);
                view.suspend_sponsored(cx);
                view.transcript_paging.cancel();
                cx.notify();
            } else if view.sponsored.active() {
                cx.notify();
            }
        }));
        subscriptions.push(
            cx.observe_window_visibility(window, |view, visibility, _, cx| {
                if view.sponsored.active() {
                    if !visibility.is_visible() {
                        view.suspend_sponsored(cx);
                    }
                    cx.notify();
                }
            }),
        );
        subscriptions.push(cx.observe_window_bounds(window, |view, w, cx| {
            view.interrupt_peer_ad_paint();
            if view.sponsored.active() {
                view.interrupt_sponsored_paint();
                if Self::narrow(w) && view.show_inbox {
                    view.suspend_sponsored(cx);
                }
                cx.notify();
            }
        }));
        account.api_id.update(cx, |s, cx| s.focus(window, cx));
        Self {
            reactions: Reactions::default(),
            polls: Default::default(),
            poll_creation: Default::default(),
            poll_stop: Default::default(),
            folder_ui: Default::default(),
            poll_voters_ui: Default::default(),
            quote_ui: Default::default(),
            text_delivery: Default::default(),
            contacts: Default::default(),
            member_overview: Default::default(),
            profile_photos: Default::default(),
            group_info: Default::default(),
            contact_management: Default::default(),
            contact_cards: Default::default(),
            settings: Default::default(),
            notifications: Default::default(),
            private_drafts: Default::default(),
            cloud_draft: Default::default(),
            typing: Default::default(),
            read_receipts: Default::default(),
            forwarding: Forwarding::default(),
            attachments: Attachments::default(),
            locations: Default::default(),
            exports: Default::default(),
            photo_viewer: Default::default(),
            audio_player: Default::default(),
            video_viewer: Default::default(),
            voice_recorder: Default::default(),
            account,
            profile_switch: Default::default(),
            stage: None,
            error: None,
            auth_pending: false,
            disconnecting: false,
            commands: None,
            connection: None,
            inbox,
            chat_tools: Default::default(),
            block_user: Default::default(),
            forum_view: Default::default(),
            thread_view: Default::default(),
            thread_history,
            forum_rows,
            forum_query,
            forum_history,
            discovery: Default::default(),
            search_input,
            search_results,
            loading_chats: false,
            more_chats: true,
            conversation: Default::default(),
            message_tools: Default::default(),
            bot_keyboard: Default::default(),
            rich: Default::default(),
            history,
            composer,
            reading_focus,
            transcript_paging: Default::default(),
            sponsored: Default::default(),
            peer_ads: Default::default(),
            navigation: crate::navigation::Navigation::new(cx),
            show_inbox: true,
            closing: false,
            session_epoch: 0,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing
    }
    pub(crate) fn session_id(&self) -> u64 {
        self.session_epoch
    }
    pub(crate) fn command(&mut self, command: Command, cx: &mut Context<Self>) -> bool {
        if self.contact_group_modal_active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::Typing(_) | Command::ReadReceipts(_) | Command::ContentOpen(_)
            )
        {
            return false;
        }
        if self.folder_ui.modal_active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::FolderCreation(_)
                    | Command::Typing(_)
                    | Command::ReadReceipts(_)
                    | Command::ContentOpen(_)
            )
        {
            return false;
        }
        if self.poll_voters_ui.active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::PollVoters(_)
                    | Command::Typing(_)
                    | Command::ReadReceipts(_)
                    | Command::ContentOpen(_)
            )
        {
            return false;
        }
        if self.cache_busy()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::CacheRemoval(_)
                    | Command::Typing(_)
                    | Command::ReadReceipts(_)
                    | Command::ContentOpen(_)
            )
        {
            return false;
        }
        if (matches!(
            &command,
            Command::ContactCard(_) | Command::StaticLocation(_)
        ) && self.cache_busy())
            || (matches!(&command, Command::CacheRemoval(_))
                && (self.contact_cards.active_work() || self.locations.busy()))
        {
            return false;
        }

        if self.quote_ui.modal_active()
            && command.requires_chat_scope()
            && !matches!(&command, Command::Quote(_))
        {
            // A detached competing ordinary action does not own the
            // current quote modal or its pending native reply.
            return false;
        }
        if command.requires_chat_scope()
            && ((self.contact_cards.active()
                && !matches!(
                    &command,
                    Command::ContactCard(_)
                        | Command::Typing(_)
                        | Command::ReadReceipts(_)
                        | Command::ContentOpen(_)
                ))
                || (self.locations.active_review()
                    && !matches!(
                        &command,
                        Command::StaticLocation(_)
                            | Command::Typing(_)
                            | Command::ReadReceipts(_)
                            | Command::ContentOpen(_)
                    )))
        {
            return false;
        }
        if matches!(&command, Command::ContactCard(_)) && self.locations.busy()
            || matches!(&command, Command::StaticLocation(_)) && self.contact_cards.active_work()
        {
            return false;
        }

        if self.discovery.global_scope().is_some()
            && matches!(
                &command,
                Command::RequestTextDelivery { .. }
                    | Command::SendTextWithOptions { .. }
                    | Command::RequestScheduledMessages { .. }
                    | Command::RequestScheduledTimeEdit { .. }
                    | Command::ConfirmScheduledTimeEdit { .. }
                    | Command::RequestScheduledRemoval { .. }
                    | Command::ConfirmScheduledRemoval { .. }
            )
        {
            // Reject hidden callbacks without revoking the current search,
            // receipt/content proof, or a physically submitted schedule owner.
            return false;
        }
        if (self.discovery.search.is_some() || self.discovery.location.is_some())
            && matches!(
                &command,
                Command::GroupInfo(
                    telegram_core::group_info::Command::Browse { .. }
                        | telegram_core::group_info::Command::Review { .. }
                        | telegram_core::group_info::Command::Confirm { .. }
                ) | Command::MessageReadDate(
                    telegram_core::message_read_date::Command::Lookup { .. }
                )
            )
        {
            return false;
        }
        if command.requires_chat_scope() || command.invalidates_media_export() {
            self.interrupt_content_open();
            self.interrupt_read_receipts();
        }
        if matches!(
            &command,
            Command::Shutdown
                | Command::CloseForProfileSwitch { .. }
                | Command::SignOut
                | Command::SendText { .. }
                | Command::SendFormattedText { .. }
                | Command::SendTextWithOptions { .. }
                | Command::ReplyText { .. }
                | Command::ReplyFormattedText { .. }
                | Command::Voice(telegram_core::voice::Intent::Check { .. })
                | Command::Forum(telegram_core::forum::ForumCommand::SendText { .. })
        ) {
            self.flush_private_drafts(cx);
        }
        if self.account.signout_pending
            && !matches!(
                &command,
                Command::Shutdown
                    | Command::CancelPollCreation { .. }
                    | Command::Voice(telegram_core::voice::Intent::Cancel { .. })
                    | Command::CancelPollStop { .. }
                    | Command::VideoUpload(telegram_core::video_upload::Command::Cancel { .. })
                    | Command::AlbumUpload(telegram_core::album_upload::Command::Cancel { .. })
                    | Command::StickerPicker(telegram_core::sticker_picker::Command::Close { .. })
                    | Command::CancelTextDelivery { .. }
                    | Command::CancelScheduledTimeEdit { .. }
                    | Command::DismissScheduledRemoval { .. }
            )
        {
            return false;
        }
        if (!self.workspace_ready() || self.scoped_history_active() || self.settings.visible())
            && command.requires_chat_scope()
        {
            return false;
        }
        if self.attachments.sticker_picker_active()
            && (command.requires_chat_scope()
                || matches!(
                    &command,
                    Command::SearchChats { .. }
                        | Command::SearchPublicPeers { .. }
                        | Command::SearchMessages { .. }
                        | Command::JumpToDate { .. }
                        | Command::SearchGlobalMessages { .. }
                        | Command::OpenGlobalSearchResult { .. }
                        | Command::OpenSearchMessage { .. }
                ))
            && !matches!(&command, Command::StickerPicker(_))
        {
            return false;
        }
        if self.bot_keyboard.active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::BotKeyboard(_)
                    | Command::SearchMessages { .. }
                    | Command::JumpToDate { .. }
                    | Command::OpenSearchMessage { .. }
            )
        {
            return false;
        }
        if self.bot_keyboard.active()
            && matches!(
                &command,
                Command::OpenChat(_)
                    | Command::Settings(telegram_core::settings::SettingsCommand::Browse { .. })
                    | Command::SearchChats { .. }
                    | Command::SearchPublicPeers { .. }
                    | Command::SearchMessages { .. }
                    | Command::JumpToDate { .. }
                    | Command::SearchGlobalMessages { .. }
                    | Command::OpenSearchMessage { .. }
                    | Command::OpenGlobalSearchResult { .. }
                    | Command::ClearSearch
                    | Command::SignOut
                    | Command::Shutdown
                    | Command::Contacts(_)
            )
        {
            self.bot_keyboard.revoke();
        }
        if self.cloud_draft.active()
            && command.requires_chat_scope()
            && !matches!(&command, Command::CloudDraft(_))
        {
            return false;
        }
        if self.person_info_active()
            && (command.requires_chat_scope()
                || matches!(&command, Command::Thread(_) | Command::Forum(_)))
            && !matches!(&command, Command::Members(_) | Command::ProfilePhotos(_))
        {
            return false;
        }
        if self.group_info.active()
            && (command.requires_chat_scope()
                || matches!(&command, Command::Thread(_) | Command::Forum(_)))
            && !matches!(&command, Command::GroupInfo(_))
        {
            return false;
        }
        if self.voice_recorder.modal_active()
            && command.requires_chat_scope()
            && !matches!(command, Command::Voice(_))
        {
            return false;
        }
        if self.poll_creation.modal_active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::RequestPollCreation { .. }
                    | Command::CreatePoll { .. }
                    | Command::CancelPollCreation { .. }
            )
        {
            return false;
        }
        if self.poll_stop.modal_active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::RequestPollStop { .. }
                    | Command::ConfirmPollStop { .. }
                    | Command::CancelPollStop { .. }
            )
        {
            return false;
        }
        if self.text_delivery.modal_active()
            && command.requires_chat_scope()
            && !matches!(
                &command,
                Command::RequestTextDelivery { .. }
                    | Command::SendTextWithOptions { .. }
                    | Command::CancelTextDelivery { .. }
                    | Command::RequestScheduledMessages { .. }
                    | Command::RequestScheduledTimeEdit { .. }
                    | Command::ConfirmScheduledTimeEdit { .. }
                    | Command::CancelScheduledTimeEdit { .. }
                    | Command::RequestScheduledRemoval { .. }
                    | Command::ConfirmScheduledRemoval { .. }
                    | Command::DismissScheduledRemoval { .. }
            )
        {
            return false;
        }
        if matches!(
            &command,
            Command::OpenChat(_)
                | Command::OpenList(_)
                | Command::Settings(_)
                | Command::Contacts(_)
                | Command::Forum(_)
                | Command::Thread(_)
                | Command::SearchChats { .. }
                | Command::SearchMessages { .. }
                | Command::JumpToDate { .. }
                | Command::SearchGlobalMessages { .. }
                | Command::OpenSearchMessage { .. }
                | Command::OpenGlobalSearchResult { .. }
                | Command::BeginForward { .. }
                | Command::RequestReactions { .. }
                | Command::SignOut
                | Command::Shutdown
        ) {
            self.interrupt_text_edit_scope(cx);
        }
        if command.requires_chat_scope() || command.invalidates_media_export() {
            self.interrupt_sponsored_paint();
            self.interrupt_peer_ad_paint();
            self.stop_outgoing_typing();
        }
        if matches!(
            &command,
            Command::OpenChat(_)
                | Command::Forum(_)
                | Command::Thread(_)
                | Command::Settings(_)
                | Command::Contacts(_)
                | Command::Members(telegram_core::members::MemberCommand::Browse { .. })
                | Command::GroupInfo(telegram_core::group_info::Command::Browse { .. })
                | Command::ManageContact(telegram_core::contact::ManageCommand::Review { .. })
                | Command::BlockUser(telegram_core::blocked::BlockUserCommand::Review { .. })
                | Command::SearchChats { .. }
                | Command::SearchPublicPeers { .. }
                | Command::SearchMessages { .. }
                | Command::JumpToDate { .. }
                | Command::SearchGlobalMessages { .. }
                | Command::OpenGlobalSearchResult { .. }
        ) {
            self.typing.clear_incoming();
        }
        if command.invalidates_media_export() {
            self.invalidate_cache_ui();
            self.suspend_sponsored(cx);
            self.revoke_peer_ads(cx);
            if !matches!(&command, Command::StaticLocation(_)) {
                self.locations.invalidate();
            }
            self.exports.invalidate();
        }
        if command.invalidates_video_scope() {
            self.revoke_video_scope(cx);
            self.revoke_album_scope(cx);
            if !matches!(&command, Command::StickerPicker(_)) {
                self.revoke_sticker_scope(cx);
            }
        }
        if matches!(
            &command,
            Command::OpenChat(_)
                | Command::OpenSearchMessage { .. }
                | Command::OpenGlobalSearchResult { .. }
        ) {
            self.forget_sponsored_scope(cx);
        }
        if let Some(tx) = self.commands.as_ref() {
            if tx.try_send(command).is_ok() {
                return true;
            }
        }
        self.error = Some("The session could not accept this action. Try again.".into());
        cx.notify();
        false
    }

    fn start_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.auth_pending
            || self.commands.is_some()
            || self.account.restart_required
            || self.stage.is_some()
        {
            return;
        }
        let Ok(api_id) = self.account.api_id.read(cx).value().trim().parse::<i32>() else {
            return;
        };
        let api_hash = self.account.api_hash.read(cx).value().trim().to_owned();
        if !crate::account::valid_app(api_id, &api_hash) {
            return;
        }
        let Some(selection) = self.preflight_profile(cx) else {
            return;
        };
        let data_dir = selection.path().to_owned();
        let options = Options {
            dc: self.account.dc,
            api_id,
            api_hash,
            data_dir,
        };
        self.error = None;
        self.account.storage = None;
        self.account.signed_out = false;
        self.account.signout_error = None;
        self.stage = Some(AuthStage::Connecting);
        self.reset_read_receipts_ui();
        self.reset_content_open_ui();
        self.private_drafts = Default::default();
        self.auth_pending = true;
        self.notifications.reset();
        self.reset_sponsored_ui(window, cx);
        self.reset_typing();
        self.locations.invalidate();
        self.exports.invalidate();
        self.session_epoch = self.session_epoch.wrapping_add(1);
        let epoch = self.session_epoch;
        let started = cx
            .background_executor()
            .spawn(async move { telegram_core::start_selected(options, selection) });
        cx.spawn_in(window, async move |view, acx| {
            let backend = match started.await {
                Ok(backend) => backend,
                Err(e) => {
                    let _ = view.update_in(acx, |this, _, cx| {
                        if this.session_epoch == epoch {
                            this.stage = None;
                            this.auth_pending = false;
                            this.error = Some(e);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let tx = backend.commands;
            let accepted = view
                .update_in(acx, |this, w, cx| {
                    if this.session_epoch != epoch {
                        return false;
                    }
                    this.commands = Some(tx.clone());
                    this.account.fresh_profile = false;
                    this.account.profile_selection = None;
                    if let Ok(base) = this.account.profile_base.clone() {
                        this.account.profiles = crate::profile::existing(&base, this.account.dc);
                    }
                    this.account
                        .api_hash
                        .update(cx, |s, cx| s.set_value("", w, cx));
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !accepted {
                let _ = tx.send(Command::Shutdown).await;
                return;
            }
            while let Ok(event) = backend.events.recv().await {
                let closed = matches!(event, Event::Auth(AuthStage::Closed));
                if closed {
                    let verified = backend.stopped.recv().await.is_ok();
                    let _ = view.update_in(acx, |this, w, cx| {
                        if this.session_epoch == epoch {
                            this.worker_stopped(verified, w, cx);
                        }
                    });
                    return;
                }
                if !view
                    .update_in(acx, |this, w, cx| {
                        this.receive_worker_event(epoch, event, w, cx)
                    })
                    .unwrap_or(false)
                {
                    let _ = tx.try_send(Command::Shutdown);
                    return;
                }
            }
            let verified = backend.stopped.recv().await.is_ok();
            let _ = view.update_in(acx, |this, w, cx| {
                if this.session_epoch == epoch {
                    this.worker_stopped(verified, w, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn clear_stopped_account(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_contact_card(w, cx);
        self.reset_contact_management(w, cx);
        self.reset_context_block(w, cx);
        self.close_profile_photos(w, cx);
        self.close_cloud_draft(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.private_drafts = Default::default();
        self.dismiss_photo(w, cx);
        self.dismiss_audio(cx);
        self.dismiss_voice(w, cx);
        self.dismiss_video(w, cx);
        self.clear_forward_on_session_close(w, cx);
        self.reset_reactions(w, cx);
        if self.account.signout_pending
            && !self.account.signed_out
            && self.account.signout_error.is_none()
        {
            self.account.signout_error =
                Some("The session closed without a confirmed Telegram sign-out.".into());
        }
        self.account.signout_pending = false;
        self.account.storage = None;
        self.disconnecting = false;
        self.commands = None;
        self.auth_pending = false;
        self.loading_chats = false;
        self.connection = None;
        self.show_inbox = true;
        self.navigation.reset();
        self.more_chats = true;
        self.discovery = Default::default();
        self.chat_tools = Default::default();
        self.forum_view = Default::default();
        self.thread_view = Default::default();
        self.forum_query.update(cx, |s, cx| s.set_value("", w, cx));
        self.forum_rows.update(cx, |s, cx| {
            *s.delegate_mut() = Default::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.forum_history.update(cx, |s, cx| s.reset(0, cx));
        self.thread_history.update(cx, |s, cx| s.reset(0, cx));
        self.transcript_paging = Default::default();
        self.contacts = Default::default();
        self.settings = Default::default();
        self.locations = Default::default();
        self.exports = Default::default();
        self.search_results.update(cx, |s, cx| {
            *s.delegate_mut() = Default::default();
            s.set_selected_index(None, w, cx);
            cx.notify();
        });
        self.search_input.update(cx, |s, cx| s.set_value("", w, cx));
        self.conversation = Default::default();
        self.message_tools = Default::default();
        self.quote_ui.reset_session();
        self.folder_ui.reset_session();
        self.bot_keyboard.reset_session();
        self.rich = Default::default();
        self.attachments = Default::default();
        self.history.update(cx, |s, cx| s.reset(0, cx));
        self.inbox.update(cx, |s, cx| {
            *s.delegate_mut() = Default::default();
            cx.notify();
        });
        self.account.clear_login(w, cx);
        self.account
            .api_hash
            .update(cx, |s, cx| s.set_value("", w, cx));
        self.composer.update(cx, |s, cx| s.set_value("", w, cx));
    }
    pub(crate) fn worker_stopped(
        &mut self,
        verified: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = self.profile_switch.take_pending();
        // There is no live receiver now. Never let cleanup or old callbacks
        // target the retired session, even in an isolated fixture channel.
        self.commands = None;
        // Invalidate old profile callbacks before clearing the account. A new
        // session gets a different epoch again when the user explicitly opens it.
        self.session_epoch = self.session_epoch.wrapping_add(1);
        if !verified {
            self.dismiss_workspace_on_auth_change(w, cx);
            self.reset_poll_creation(w, cx);
            self.reset_poll_stop(w, cx);
            self.reset_text_delivery(w, cx);
            self.clear_stopped_account(w, cx);
            self.reset_read_receipts_ui();
            self.reset_content_open_ui();
            self.account.restart_required = true;
            self.account.set_qr(&AuthStage::Connecting);
            self.stage = Some(AuthStage::Unsupported(
                "Native closure was not confirmed.".into(),
            ));
            self.error = Some(
                "The native worker did not confirm closure. No other profile was opened.".into(),
            );
            if self.closing {
                w.remove_window();
            }
            cx.notify();
            return;
        }
        self.receive(Event::Auth(AuthStage::Closed), w, cx);
        if let Some(plan) = pending {
            self.account.profile = plan.id;
            self.account.fresh_profile = plan.fresh;
            self.account.profile_selection = Some(plan.selection);
            self.account.profiles = self
                .account
                .profile_base
                .clone()
                .ok()
                .map(|p| crate::profile::existing(&p, self.account.dc))
                .unwrap_or_else(|| vec![0]);
            self.account.storage_warning = None;
            self.error = None;
            self.account.signed_out = false;
            self.account.signout_error = None;
            self.account
                .api_id
                .update(cx, |s, cx| s.set_value("", w, cx));
            self.account
                .api_hash
                .update(cx, |s, cx| s.set_value("", w, cx));
            self.stage = None;
            self.account.api_id.update(cx, |s, cx| s.focus(w, cx));
        }
        cx.notify();
    }

    pub(crate) fn submit_account(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.auth_pending || self.closing || self.disconnecting || self.account.signout_pending {
            return;
        }
        let field: &Entity<InputState> = match &self.stage {
            None => return self.start_session(w, cx),
            Some(AuthStage::PhoneNumber) => &self.account.phone,
            Some(AuthStage::EmailAddress) => &self.account.email,
            Some(AuthStage::EmailCode { .. }) => &self.account.email_code,
            Some(AuthStage::Code) => &self.account.code,
            Some(AuthStage::Password { .. }) => &self.account.password,
            _ => return,
        };
        let text = field.read(cx).value().to_string();
        let command = match &self.stage {
            Some(AuthStage::PhoneNumber) if !text.trim().is_empty() => {
                Command::Phone(text.trim().to_owned())
            }
            Some(AuthStage::EmailAddress) if valid_email(&text) => {
                Command::EmailAddress(text.trim().to_owned())
            }
            Some(AuthStage::EmailCode { length, .. }) if valid_email_code(&text, *length) => {
                Command::EmailCode(text.trim().to_owned())
            }
            Some(AuthStage::Code) if !text.trim().is_empty() => {
                Command::Code(text.trim().to_owned())
            }
            Some(AuthStage::Password { .. }) if !text.is_empty() => Command::Password(text),
            _ => return,
        };
        if self.command(command, cx) {
            self.auth_pending = true;
            self.error = None;
            cx.notify();
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let command = if self.discovery.list == ChatList::Main {
            Command::RefreshChats
        } else {
            Command::LoadList(self.discovery.list)
        };
        if !self.loading_chats && self.command(command, cx) {
            self.loading_chats = true;
            self.error = None;
            self.discovery.list_error = None;
            self.set_list_busy(true, cx);
            cx.notify();
        }
    }
    fn set_list_busy(&self, busy: bool, cx: &mut Context<Self>) {
        self.inbox.update(cx, |s, cx| {
            s.delegate_mut().loading = busy;
            cx.notify();
        });
    }
    pub(crate) fn open_chat(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_ready() {
            return;
        }
        if self.conversation.chat_id == Some(id)
            && self.conversation.history_error.is_none()
            && self.discovery.location.is_none()
        {
            if self.forum_view.active() && !self.close_topics(w, cx) {
                return;
            }
            if self.thread_view.active() && !self.close_comments(w, cx) {
                return;
            }
            self.clear_search(w, cx);
            self.show_inbox = false;
            self.focus_conversation(id, w, cx);
            cx.notify();
            return;
        }
        if !self.command(Command::OpenChat(id), cx) {
            return;
        }
        self.mount_conversation(id, w, cx);
    }
    pub(crate) fn mount_conversation(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.close_contact_card(w, cx);
        self.transcript_paging.cancel();
        self.leave_poll_creation_scope(w, cx);
        self.leave_private_contact_management_scope(w, cx);
        self.leave_context_block_scope(w, cx);
        self.close_profile_photos(w, cx);
        self.close_cloud_draft(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.leave_poll_stop_scope(w, cx);
        self.leave_quote(w, cx);
        self.leave_poll_voters(w, cx);
        self.leave_folder_creation(w, cx);
        self.leave_text_delivery_scope(w, cx);
        self.clear_forum_view(w, cx);
        self.clear_thread_view(cx);
        self.clear_search(w, cx);
        self.discovery.location = None;
        self.discovery.global_open = None;
        self.show_inbox = false;
        self.error = None;
        self.dismiss_photo(w, cx);
        self.locations.invalidate();
        self.exports.invalidate();
        self.dismiss_audio(cx);
        self.dismiss_voice(w, cx);
        self.dismiss_video(w, cx);
        self.invalidate_attachment_scope(cx);
        self.rich.clear_reveals();
        self.clear_poll_drafts(cx);
        self.conversation.select(id);
        self.restore_ordinary_if_pristine(id);
        self.chat_tools.invalidate();
        self.message_tools.selected = None;
        self.history.update(cx, |s, cx| s.reset(0, cx));
        self.sync_composer(id, w, cx);
        self.focus_conversation(id, w, cx);
        self.inbox.update(cx, |s, cx| {
            s.delegate_mut().active = Some(id);
            cx.notify();
        });
        cx.notify();
    }
    pub(crate) fn focus_conversation(&self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        // Delivery events may settle while Settings covers the conversation.
        // They still update the original draft, but must not focus hidden controls.
        if !self.workspace_ready()
            || self.settings.visible()
            || self.poll_creation.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
        {
            return;
        }
        if self.thread_view.active() {
            self.reading_focus.focus(w, cx);
            return;
        }
        if self.forum_view.active() {
            self.focus_forum(w, cx);
            return;
        }
        if self.attachments.focus_caption(id, w, cx) {
            return;
        }
        if self.inbox.read(cx).delegate().can_send(id) == Some(true)
            || matches!(
                self.message_tools.intents.get(&id),
                Some(ComposeIntent::Edit { .. })
            )
        {
            self.composer.update(cx, |s, cx| s.focus(w, cx));
        } else {
            self.reading_focus.focus(w, cx);
        }
    }
    pub(crate) fn request_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.scoped_history_active() || self.settings.visible() || self.conversation.loading {
            return;
        }
        let Some(chat_id) = self.conversation.chat_id else {
            return;
        };
        if self.discovery.location.is_some_and(|l| !l.reached) {
            return; // Back to latest is the explicit recovery for an unavailable search anchor.
        }
        let request = if self.conversation.history_error.is_some() {
            self.conversation.last_request
        } else if self.conversation.has_more
            && let Some(first) = self.conversation.messages.first()
        {
            HistoryRequest::Older(first.id)
        } else {
            return;
        };
        match request {
            HistoryRequest::Initial => self.open_chat(chat_id, w, cx),
            HistoryRequest::Older(anchor) => {
                if self.command(
                    Command::LoadOlder {
                        chat_id,
                        from_message_id: anchor,
                    },
                    cx,
                ) {
                    self.conversation.last_request = request;
                    self.conversation.history_from = Some(anchor);
                    self.conversation.loading = true;
                    self.conversation.history_error = None;
                    cx.notify();
                }
            }
        }
    }
    pub(crate) fn send_text(&mut self, cx: &mut Context<Self>) {
        if self.settings.visible()
            || self.scoped_history_active()
            || self.poll_creation.modal_active()
            || self.voice_recorder.modal_active()
            || self.poll_stop.modal_active()
            || self.text_delivery.modal_active()
        {
            return;
        }
        let Some(id) = self.conversation.chat_id else {
            return;
        };
        if self.composer.read(cx).is_composing() {
            return;
        }
        if self.edit_request_in(id)
            || matches!(
                self.message_tools.intents.get(&id),
                Some(ComposeIntent::Edit { .. })
            )
        {
            return;
        }
        let text = self.composer.read(cx).value().to_string();
        if self.poll_creation.submitted_in(id)
            || self.quote_ui.busy_in(id)
            || self.text_delivery.submitted_in(id)
            || self.voice_recorder.sending(id)
            || self.closing
            || self.attachments.reviewing(id)
            || self.scoped_chat_busy(id)
            || self.conversation.is_sending(id)
            || text.trim().is_empty()
        {
            return;
        }
        let target = self
            .message_tools
            .intents
            .get(&id)
            .map(|intent| match intent {
                ComposeIntent::Edit { target, .. } => (*target, true),
                ComposeIntent::Reply { target, .. } => (*target, false),
            });
        if let Some((t, edit)) = target
            && !self.recheck_intent(t, edit, cx)
        {
            return;
        }
        let spans = match self.rich.spans(id, &text) {
            Ok(spans) => spans,
            Err(reason) => {
                self.message_tools.errors.insert(id, reason.into());
                cx.notify();
                return;
            }
        };
        let command = match self.message_tools.intents.get(&id) {
            Some(ComposeIntent::Edit { .. }) => return,
            Some(ComposeIntent::Reply { target, .. }) if self.target_message(*target).is_some() => {
                if spans.is_empty() {
                    Command::ReplyText {
                        chat_id: id,
                        message_id: target.message,
                        text: text.clone(),
                    }
                } else {
                    Command::ReplyFormattedText {
                        chat_id: id,
                        message_id: target.message,
                        text: text.clone(),
                        spans,
                    }
                }
            }
            Some(ComposeIntent::Reply { .. }) => return,
            None => {
                if spans.is_empty() {
                    Command::SendText {
                        chat_id: id,
                        text: text.clone(),
                    }
                } else {
                    Command::SendFormattedText {
                        chat_id: id,
                        text: text.clone(),
                        spans,
                    }
                }
            }
        };
        if self.inbox.read(cx).delegate().can_send(id) != Some(true) {
            return;
        }
        if self.command(command, cx) {
            self.message_tools.errors.remove(&id);
            self.conversation.set_draft(id, text.clone());
            self.conversation.mark_sending(id, text);
            cx.notify();
        }
    }
    fn apply_delta(&self, change: Option<(std::ops::Range<usize>, usize)>, cx: &mut Context<Self>) {
        if let Some((old, new)) = change.filter(|(range, n)| !range.is_empty() || *n != 0) {
            self.history.update(cx, |s, cx| s.splice(old, new, cx));
        }
    }
    pub(crate) fn dismiss_workspace_on_auth_change(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_contact_card(w, cx);
        self.interrupt_text_edit_scope(cx);
        self.close_bot_callback(w, cx);
        self.reset_sponsored_ui(w, cx);
        self.reset_peer_ads(w, cx);
        self.notifications.reset();
        self.reset_typing();
        self.locations.invalidate();
        self.exports.invalidate();
        self.dismiss_photo(w, cx);
        self.dismiss_audio(cx);
        self.reset_voice(w, cx);
        self.dismiss_video(w, cx);
        self.reset_context_block(w, cx);
        self.close_profile_photos(w, cx);
        self.close_member_overview(w, cx);
        self.close_group_info(w, cx);
        self.clear_forward_on_session_close(w, cx);
        self.dismiss_reactions_for_auth_change(w, cx);
        self.polls = Default::default();
        self.leave_poll_creation_scope(w, cx);
        self.leave_private_contact_management_scope(w, cx);
        self.reset_contact_management(w, cx);
        self.leave_poll_stop_scope(w, cx);
        self.leave_quote(w, cx);
        self.leave_poll_voters(w, cx);
        self.leave_folder_creation(w, cx);
        self.leave_text_delivery_scope(w, cx);
        self.close_contact_view(w, cx, false);
        self.close_settings_view(w, cx, false);
        self.clear_forum_view(w, cx);
        self.clear_thread_view(cx);
        self.invalidate_attachment_scope(cx);
        // Message-action, formatting, organization and other confirmation
        // dialogs are rooted independently of the desktop's mounted view.
        self.message_tools.selected = None;
        self.chat_tools.invalidate();
        self.rich.clear_reveals();
        w.close_all_dialogs(cx);
        w.blur(cx);
    }
    fn revoke_static_download_snapshot(&mut self, file_id: i32, cx: &mut Context<Self>) {
        let mut range = None;
        for (index, message) in self.conversation.messages.iter_mut().enumerate() {
            if message.local_media.is_some()
                && message.media.as_ref().is_some_and(|a| {
                    a.file().id == file_id
                        && matches!(
                            a.kind,
                            telegram_core::media::MediaKind::Photo
                                | telegram_core::media::MediaKind::Sticker
                        )
                })
            {
                message.local_media = None;
                let (start, _) = range.unwrap_or((index, index));
                range = Some((start, index));
            }
        }
        if let Some((start, end)) = range {
            self.apply_delta(Some((start..end + 1, end - start + 1)), cx);
        }
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn receive_fixture(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        self.receive(event, w, cx);
    }
    fn receive_worker_event(
        &mut self,
        epoch: u64,
        event: Event,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session_epoch != epoch {
            return false;
        }
        self.receive(event, w, cx);
        true
    }
    fn receive(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(&event, Event::SponsoredPeers(_)) {
            self.interrupt_peer_ad_paint();
        }
        if !matches!(
            &event,
            Event::ReadReceipts(_)
                | Event::Sponsored(_)
                | Event::SponsoredPeers(_)
                | Event::Typing(
                    telegram_core::typing::Event::Activity { .. }
                        | telegram_core::typing::Event::Clear
                )
        ) {
            self.interrupt_read_receipts();
        }
        // A peer's typing label is not a new reading position. Any actual
        // header/layout change is still caught by the next fresh geometry.
        match event {
            Event::ProfileSwitchRejected { generation, reason } => {
                self.profile_switch_rejected(generation, reason, w, cx)
            }
            Event::Sponsored(event) => self.receive_sponsored(event, w, cx),
            Event::SponsoredPeers(event) => self.receive_peer_ads(event, w, cx),
            Event::ReadReceipts(event) => self.receive_read_receipts(event, cx),
            Event::ContentOpen(event) => self.receive_content_open(event),
            Event::PrivateDrafts(event) => self.receive_private_drafts(event, cx),
            Event::CloudDraft(event) => self.receive_cloud_draft(event, w, cx),
            Event::Auth(stage) => {
                if stage != AuthStage::Ready {
                    self.invalidate_cache_ui();
                    self.close_bot_callback(w, cx);
                    self.reset_sponsored_ui(w, cx);
                    self.reset_peer_ads(w, cx);
                    self.reset_read_receipts_ui();
                    self.reset_content_open_ui();
                    self.invalidate_pending_drafts();
                    self.reset_typing();
                    self.locations.invalidate();
                    self.exports.invalidate();
                    if self.stage == Some(AuthStage::Ready) {
                        self.dismiss_workspace_on_auth_change(w, cx);
                    }
                    self.reset_poll_creation(w, cx);
                    self.reset_poll_stop(w, cx);
                    self.reset_text_delivery(w, cx);
                }
                let transitioned = self.stage.as_ref().map(std::mem::discriminant)
                    != Some(std::mem::discriminant(&stage))
                    || matches!(
                        &stage,
                        AuthStage::EmailCode { .. } | AuthStage::Registration { .. }
                    ) && self.stage.as_ref() != Some(&stage);
                if transitioned {
                    self.auth_pending = false;
                    self.error = None;
                }
                match &stage {
                    AuthStage::PhoneNumber
                    | AuthStage::Code
                    | AuthStage::Password { .. }
                    | AuthStage::EmailAddress
                    | AuthStage::EmailCode { .. }
                        if transitioned =>
                    {
                        self.account.clear_login(w, cx);
                        match stage {
                            AuthStage::PhoneNumber => &self.account.phone,
                            AuthStage::Code => &self.account.code,
                            AuthStage::EmailAddress => &self.account.email,
                            AuthStage::EmailCode { .. } => &self.account.email_code,
                            _ => &self.account.password,
                        }
                        .update(cx, |s, cx| s.focus(w, cx));
                    }
                    AuthStage::Registration { generation, .. } if transitioned => {
                        if !matches!(self.stage, Some(AuthStage::Registration { .. })) {
                            self.account.clear_login(w, cx);
                        }
                        self.account.reset_registration(Some(*generation));
                        self.account.first_name.update(cx, |s, cx| s.focus(w, cx));
                    }
                    AuthStage::Ready if transitioned => {
                        self.account.clear_login(w, cx);
                        self.loading_chats = true;
                        self.set_list_busy(true, cx);
                        self.inbox.update(cx, |s, cx| s.focus(w, cx));
                    }
                    AuthStage::Closed => {
                        self.clear_stopped_account(w, cx);
                        if self.closing {
                            w.remove_window();
                            return;
                        }
                    }
                    _ => {}
                }
                self.account.set_qr(&stage);
                self.stage = Some(stage);
            }
            Event::ChatOrganization {
                chat_id,
                list,
                generation,
                actions,
            } => self.chat_organization_reply(chat_id, list, generation, Ok(actions), cx),
            Event::ChatOrganizationFailed {
                chat_id,
                list,
                generation,
                reason,
            } => self.chat_organization_reply(chat_id, list, generation, Err(reason), cx),
            Event::ChatOrganizationResult {
                chat_id,
                list,
                generation,
                action,
                outcome,
            } => self.chat_organization_result(chat_id, list, generation, action, outcome, cx),
            Event::Forum(event) => self.receive_forum(event, w, cx),
            Event::Thread(event) => self.receive_thread(event, w, cx),
            Event::ContactManagement(event) => self.receive_contact_management(event, w, cx),
            Event::Contacts(event) => self.receive_contacts(event, w, cx),
            Event::Members(event) => self.receive_members(event, w, cx),
            Event::ProfilePhotos(event) => self.receive_profile_photos(event, w, cx),
            Event::GroupInfo(event) => self.receive_group_info(event, w, cx),
            Event::BlockUser(event) => self.receive_context_block(event, w, cx),
            Event::Settings(event) => self.receive_settings(event, w, cx),
            Event::Typing(event) => self.receive_typing(event, w, cx),
            Event::DesktopNotification(update) => self.receive_notification(update, w, cx),
            Event::DesktopNotificationConfig {
                generation,
                enabled,
                result,
            } => self.receive_notification_config(generation, enabled, result),
            Event::SessionStorage(storage) => self.account.storage = Some(storage),
            Event::SignOutResult(result) => {
                if self.account.signout_pending {
                    match result {
                        Ok(()) => {
                            // Closed must follow the confirmed sign-out; until then
                            // never remount the previous account's workspace.
                            self.account.signed_out = true;
                            self.account.signout_error = None;
                        }
                        Err(e) => {
                            self.account.signout_pending = false;
                            self.account.signed_out = false;
                            self.account.signout_error = Some(e.clone());
                            self.error = Some(e);
                            if self.stage == Some(AuthStage::Ready) && !self.settings.visible() {
                                if let Some(id) =
                                    self.conversation.chat_id.filter(|_| !self.show_inbox)
                                {
                                    self.focus_conversation(id, w, cx);
                                } else {
                                    self.inbox.update(cx, |s, cx| s.focus(w, cx));
                                }
                            }
                        }
                    }
                }
            }
            Event::Connection(text) => {
                if text != "Connected" {
                    self.stop_outgoing_typing();
                    self.typing.clear_incoming();
                }
                self.connection = Some(text);
            }
            Event::ChatPage { has_more } if self.discovery.list == ChatList::Main => {
                self.loading_chats = false;
                self.more_chats = has_more;
                self.set_list_busy(false, cx);
            }
            Event::ChatPage { .. } => {}
            Event::Chats(chats) => self.replace_list(ChatList::Main, chats, w, cx),
            Event::Folders {
                folders,
                main_position,
            } => self.update_folders(folders, main_position, cx),
            Event::ListChats {
                list,
                chats,
                has_more,
                loading,
            } => {
                self.replace_list(list, chats, w, cx);
                if self.discovery.list == list {
                    self.loading_chats = loading;
                    self.more_chats = has_more;
                    self.set_list_busy(loading, cx);
                }
            }
            Event::ListFailed { list, reason } if self.discovery.list == list => {
                self.discovery.list_error = Some(reason);
                self.loading_chats = false;
                self.set_list_busy(false, cx);
            }
            Event::ListFailed { .. } => {}
            Event::OpenChatDetails(chat) => self.inbox.update(cx, |s, cx| {
                s.delegate_mut().remember(vec![chat]);
                cx.notify();
            }),
            Event::ChatSearch {
                generation,
                query,
                chats,
            } => {
                if !self.forward_search_result(generation, &query, &chats, w, cx) {
                    self.accept_chat_search(generation, query, chats, w, cx)
                }
            }
            Event::DateJumpResult {
                generation,
                chat_id,
                cutoff,
                result,
            } => self.receive_date_jump(generation, chat_id, cutoff, result, w, cx),
            Event::MessageSearch {
                generation,
                chat_id,
                filter,
                query,
                messages,
                next_from_message_id,
            } => self.accept_message_search(
                generation,
                chat_id,
                filter,
                query,
                messages,
                next_from_message_id,
                w,
                cx,
            ),
            Event::GlobalMessageSearch {
                generation,
                query,
                hits,
                chats,
                next_offset,
                limited,
            } => self.accept_global_message_search(
                generation,
                query,
                hits,
                chats,
                next_offset,
                limited,
                w,
                cx,
            ),
            Event::GlobalSearchHitInvalidated {
                generation,
                chat_id,
                message_id,
            } => self.global_search_hit_invalidated(generation, chat_id, message_id, w, cx),
            Event::GlobalSearchInvalidated { generation, reason } => {
                self.global_search_invalidated(generation, reason, w, cx)
            }
            Event::GlobalSearchOpenFailed {
                generation,
                chat_id,
                message_id,
                reason,
            } => self.global_search_open_failed(generation, chat_id, message_id, reason, cx),
            Event::SearchFailed {
                generation,
                chat_id,
                reason,
            } => {
                if chat_id.is_some() || !self.forward_search_failed(generation, &reason, cx) {
                    self.search_failed(generation, chat_id, reason, cx)
                }
            }
            Event::MessageAnchor {
                chat_id,
                message_id,
            } => self.reach_message(chat_id, message_id, w, cx),
            Event::Messages {
                chat_id,
                messages,
                replace,
                has_more,
            } => {
                if self.conversation.chat_id == Some(chat_id) {
                    self.interrupt_sponsored_paint();
                }
                if self.conversation.chat_id == Some(chat_id)
                    && self.conversation.messages.iter().any(|old| {
                        messages
                            .iter()
                            .find(|m| m.id == old.id)
                            .map_or(replace, |new| {
                                old.text != new.text || old.formatting != new.formatting
                            })
                    })
                {
                    gpui_kit::base::TextSelection::clear(w, cx);
                }
                self.polls.observe_page(chat_id, &messages, replace);
                for m in &messages {
                    self.poll_stop.observe(m);
                    self.rich.observe_message(m);
                    self.attachments.observe(m);
                }
                let change = self
                    .conversation
                    .apply_page(chat_id, messages, replace, has_more);
                self.apply_delta(change, cx);
            }
            Event::HistorySettled {
                chat_id,
                from_message_id,
            } => {
                self.conversation.settle_history(chat_id, from_message_id);
                if self.discovery.global_open.is_some_and(|(_, c, m)| {
                    c == chat_id && (from_message_id == 0 || from_message_id == m)
                }) {
                    self.discovery.global_open = None;
                }
            }
            Event::Message(m) => {
                if self.conversation.chat_id == Some(m.chat_id) {
                    self.interrupt_sponsored_paint();
                }
                if self.conversation.chat_id == Some(m.chat_id)
                    && self.conversation.messages.iter().any(|old| {
                        old.id == m.id && (old.text != m.text || old.formatting != m.formatting)
                    })
                {
                    gpui_kit::base::TextSelection::clear(w, cx);
                }
                self.polls.observe(&m);
                self.poll_stop.observe(&m);
                self.rich.observe_message(&m);
                self.attachments.observe(&m);
                let change = self.conversation.upsert(m);
                self.apply_delta(change, cx);
            }
            Event::ForwardReady {
                token,
                source_chat_id,
                message_id,
            } => self.forward_ready(
                token,
                Target {
                    chat: source_chat_id,
                    message: message_id,
                },
                w,
                cx,
            ),
            Event::ForwardTargetReady {
                token,
                source_chat_id,
                message_id,
                target_chat,
            } => self.forward_target_ready(
                token,
                Target {
                    chat: source_chat_id,
                    message: message_id,
                },
                target_chat,
                cx,
            ),
            Event::ForwardResult {
                token,
                source_chat_id,
                message_id,
                target_chat_id,
                result,
            } => self.forward_result(
                token,
                Target {
                    chat: source_chat_id,
                    message: message_id,
                },
                target_chat_id,
                result,
                w,
                cx,
            ),
            Event::Quote(event) => self.receive_quote(event, w, cx),
            Event::TextDeliveryReady {
                chat_id,
                generation,
                result,
            } => self.text_delivery_ready(chat_id, generation, result, w, cx),
            Event::TextDeliveryResult {
                chat_id,
                generation,
                token,
                outcome,
            } => self.text_delivery_result(chat_id, generation, token, outcome, w, cx),
            Event::ScheduledTimeEditReady {
                chat_id,
                message_id,
                generation,
                result,
            } => self.scheduled_time_edit_ready(chat_id, message_id, generation, result, w, cx),
            Event::ScheduledTimeEditResult {
                chat_id,
                message_id,
                generation,
                token,
                outcome,
            } => {
                self.scheduled_time_edit_result(chat_id, message_id, generation, token, outcome, cx)
            }
            Event::ScheduledRemovalReady {
                chat_id,
                message_id,
                generation,
                result,
            } => self.scheduled_removal_ready(chat_id, message_id, generation, result, w, cx),
            Event::ScheduledRemovalResult {
                chat_id,
                message_id,
                generation,
                token,
                outcome,
            } => self.scheduled_removal_result(chat_id, message_id, generation, token, outcome, cx),
            Event::ScheduledMessages {
                chat_id,
                generation,
                result,
            } => self.scheduled_messages_result(chat_id, generation, result, cx),
            Event::PollCreationReady {
                chat_id,
                generation,
                result,
            } => self.poll_creation_ready(chat_id, generation, result, w, cx),
            Event::PollCreationResult {
                chat_id,
                generation,
                token,
                outcome,
            } => self.poll_creation_result(chat_id, generation, token, outcome, w, cx),
            Event::PollStopReady {
                chat_id,
                message_id,
                poll_id,
                revision,
                generation,
                result,
            } => self.poll_stop_ready(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                poll_id,
                revision,
                generation,
                result,
                w,
                cx,
            ),
            Event::PollStopResult {
                chat_id,
                message_id,
                poll_id,
                revision,
                generation,
                token,
                outcome,
            } => self.poll_stop_result(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                poll_id,
                revision,
                generation,
                token,
                outcome,
                w,
                cx,
            ),
            Event::FolderCreation(e) => self.receive_folder_creation(e, w, cx),
            Event::GroupCreation(e) => self.receive_group_creation(e, w, cx),
            Event::MemberAdd(e) => self.receive_member_add(e, w, cx),
            Event::PollVoters(e) => self.receive_poll_voters(e, w, cx),
            Event::PollVoteResult {
                chat_id,
                message_id,
                poll_id,
                revision,
                result,
            } => self.poll_vote_result(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                poll_id,
                revision,
                result,
                cx,
            ),
            Event::ReactionsReady {
                token,
                chat_id,
                message_id,
                choices,
            } => self.reactions_ready(
                token,
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                choices,
                cx,
            ),
            Event::ReactionResult {
                token,
                chat_id,
                message_id,
                emoji,
                result,
            } => self.reaction_result(
                token,
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                emoji,
                result,
                w,
                cx,
            ),
            Event::TextEditReady {
                chat_id,
                message_id,
                generation,
                result,
            } => self.text_edit_ready(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                generation,
                result,
                w,
                cx,
            ),
            Event::TextEditResult {
                chat_id,
                message_id,
                generation,
                token,
                outcome,
            } => self.text_edit_result(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                generation,
                token,
                outcome,
                w,
                cx,
            ),
            Event::MessageActions {
                chat_id,
                message_id,
                can_reply,
                can_edit,
                can_forward,
                can_react,
                can_comments,
                can_read_date,
                delete_self,
                delete_all,
            } => {
                self.actions_reply(
                    Target {
                        chat: chat_id,
                        message: message_id,
                    },
                    Availability::Ready(Grants {
                        reply: can_reply,
                        edit: can_edit,
                        forward: can_forward,
                        react: can_react,
                        comments: can_comments,
                        read_date: can_read_date,
                        delete_self,
                        delete_all,
                    }),
                    cx,
                );
            }
            Event::MessageReadDate(e) => self.receive_read_date(e, w, cx),
            Event::BotKeyboard(e) => self.receive_bot_callback(e, w, cx),
            Event::ActionsFailed {
                chat_id,
                message_id,
                reason,
            } => self.actions_reply(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                Availability::Failed(reason),
                cx,
            ),
            Event::ActionResult {
                chat_id,
                message_id,
                action,
                result,
            } => self.action_result(
                Target {
                    chat: chat_id,
                    message: message_id,
                },
                action,
                result,
                w,
                cx,
            ),
            Event::MediaExportPermission {
                ticket,
                chat_id,
                message_id,
                file_id,
                result,
            } => self.receive_export_permission(
                ticket,
                MediaTarget {
                    chat: chat_id,
                    message: message_id,
                    file: file_id,
                },
                result,
                w,
                cx,
            ),
            Event::StaticLocation(e) => self.receive_location(e, w, cx),
            Event::CacheRemoval(event) => self.cache_event(event, w, cx),
            Event::MediaFailed {
                chat_id,
                message_id,
                file_id,
                generation,
                cancel,
                reason,
            } => {
                if self.attachments.failed(
                    MediaTarget {
                        chat: chat_id,
                        message: message_id,
                        file: file_id,
                    },
                    generation,
                    cancel,
                    reason,
                ) {
                    self.revoke_static_download_snapshot(file_id, cx);
                }
            }
            Event::MediaCancelAccepted {
                chat_id,
                message_id,
                file_id,
                generation,
            } => self.attachments.cancel_accepted(
                MediaTarget {
                    chat: chat_id,
                    message: message_id,
                    file: file_id,
                },
                generation,
            ),
            Event::MediaDownloadSettled {
                chat_id,
                message_id,
                file_id,
                generation,
            } => {
                if self.attachments.download_settled(
                    MediaTarget {
                        chat: chat_id,
                        message: message_id,
                        file: file_id,
                    },
                    generation,
                ) {
                    self.revoke_static_download_snapshot(file_id, cx);
                }
            }
            Event::Voice(event) => self.receive_voice(event, w, cx),
            Event::AlbumUpload(event) => self.receive_album_upload(event, w, cx),
            Event::ContactCard(event) => self.receive_contact_card(event, w, cx),
            Event::StickerPicker(event) => self.receive_sticker_picker(event, w, cx),
            Event::VideoUpload(event) => self.receive_video_upload(event, w, cx),
            Event::DocumentTransfer { chat_id, transfer } => self.attachments.upload_progress(
                chat_id,
                telegram_core::media::MediaKind::Document,
                transfer,
            ),
            Event::PhotoTransfer { chat_id, transfer } => self.attachments.upload_progress(
                chat_id,
                telegram_core::media::MediaKind::Photo,
                transfer,
            ),
            Event::Sent { chat_id } if self.attachments.attachment_outcome(chat_id, None) => {
                if self.conversation.chat_id == Some(chat_id)
                    && !self.show_inbox
                    && !self.scoped_history_active()
                    && self.discovery.search.is_none()
                {
                    self.focus_conversation(chat_id, w, cx);
                }
            }
            Event::SendFailed { chat_id, reason }
                if self.attachments.reviewing(chat_id)
                    && self
                        .attachments
                        .attachment_outcome(chat_id, Some(reason.clone())) => {}
            Event::Sent { chat_id } => {
                let reply = matches!(
                    self.message_tools.intents.get(&chat_id),
                    Some(ComposeIntent::Reply { .. })
                );
                if self.conversation.chat_id == Some(chat_id)
                    && self.composer.read(cx).is_composing()
                {
                    self.conversation.bump_revision(chat_id);
                }
                let revision = self.conversation.revision(chat_id);
                if matches!(
                    self.message_tools.intents.get(&chat_id),
                    Some(ComposeIntent::Reply { .. })
                ) {
                    self.message_tools.intents.remove(&chat_id);
                }
                if self.conversation.sent(chat_id) {
                    if !reply {
                        self.private_draft_delivered(
                            crate::private_drafts::chat_key(chat_id),
                            revision,
                            cx,
                        );
                    }
                    self.rich.clear_draft(chat_id);
                    if self.conversation.chat_id == Some(chat_id) {
                        self.composer.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                }
            }
            Event::SendFailed { chat_id, reason } => {
                if matches!(
                    self.message_tools.intents.get(&chat_id),
                    Some(ComposeIntent::Reply { .. })
                ) && self
                    .message_tools
                    .selected
                    .as_ref()
                    .is_some_and(|(t, _)| t.chat == chat_id)
                {
                    self.message_tools.selected = None;
                }
                self.conversation.send_failed(chat_id, reason);
            }
            Event::HistoryFailed { chat_id, reason }
                if self.conversation.chat_id == Some(chat_id) =>
            {
                self.conversation.loading = false;
                self.conversation.history_error = Some(reason);
            }
            Event::HistoryFailed { .. } => {}
            Event::Error(error) => {
                self.auth_pending = false;
                self.error = Some(error);
            }
        }
        self.reconcile_text_edit(w, cx);
        self.reconcile_read_date_ui(w, cx);
        self.reconcile_bot_callback(w, cx);
        self.reconcile_profile_photos(w, cx);
        self.reconcile_cloud_draft(w, cx);
        self.reconcile_photo(w, cx);
        self.reconcile_export(w, cx);
        self.reconcile_location(w, cx);
        self.reconcile_cache_ui(w, cx);
        self.reconcile_poll_creation(w, cx);
        self.reconcile_poll_stop(w, cx);
        self.reconcile_poll_voters(w, cx);
        self.reconcile_folder_creation(w, cx);
        self.reconcile_contact_group_workflow(w, cx);
        self.reconcile_text_delivery(w, cx);
        self.reconcile_audio(w, cx);
        self.reconcile_content_open(w, cx);
        self.reconcile_video(w, cx);
        self.reconcile_outgoing_video(w, cx);
        self.reconcile_outgoing_album(w, cx);
        self.reconcile_sticker_picker(w, cx);
        self.reconcile_contact_card(w, cx);
        self.reconcile_voice(w, cx);
        self.reconcile_notifications(w);
        self.reconcile_typing(w, cx);
        cx.notify();
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reconcile_text_edit(window, cx);
        self.reconcile_quote(window, cx);
        self.reconcile_notifications(window);
        self.reconcile_typing(window, cx);
        self.reconcile_export(window, cx);
        self.reconcile_location(window, cx);
        self.reconcile_cache_ui(window, cx);
        self.reconcile_outgoing_video(window, cx);
        self.reconcile_outgoing_album(window, cx);
        self.reconcile_sticker_picker(window, cx);
        self.reconcile_contact_card(window, cx);
        self.reconcile_voice(window, cx);
        self.reconcile_sponsored(window, cx);
        self.reconcile_peer_ads(window, cx);
        self.reconcile_receipt_render(window, cx);
        self.reconcile_content_open(window, cx);
        let body = if self.closing || self.disconnecting {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(if self.profile_switch.pending() {
                    "Closing current profile…"
                } else {
                    "Closing session…"
                })
                .into_any_element()
        } else if matches!(self.stage, Some(AuthStage::Ready)) && !self.account.signout_pending {
            if self.settings.visible() {
                self.settings_workspace(cx)
            } else {
                self.chat_workspace(window, cx)
            }
        } else {
            self.account_screen(cx)
        };
        let body = if let Some(strip) = self.deferred_notification_strip(window, cx) {
            v_flex()
                .size_full()
                .child(strip)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .child(body),
                )
                .into_any_element()
        } else {
            body
        };
        div()
            .id("sedge-workspace")
            .track_focus(&self.navigation.workspace)
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .when(self.workspace_ready(), |el| {
                el.key_context(crate::navigation::CONTEXT)
                    .on_action(cx.listener(Self::find_conversation))
                    .on_action(cx.listener(Self::find_telegram))
                    .on_action(cx.listener(Self::contacts_shortcut))
                    .on_action(cx.listener(Self::switch_pane))
                    .on_action(cx.listener(Self::shortcut_help_action))
                    .on_action(cx.listener(Self::back_action))
                    .capture_action(cx.listener(Self::before_input_enter))
                    .capture_action(cx.listener(Self::before_input_escape))
                    .on_action(cx.listener(Self::after_input_escape))
            })
            .when(
                self.read_receipts.active() || self.sponsored.active() || self.peer_ads.active(),
                |v| {
                    v.capture_key_down(cx.listener(|view, _, w, cx| {
                        if view.read_receipts.active() {
                            view.interrupt_read_receipts();
                        }
                        if view.sponsored.active() {
                            view.interrupt_sponsored_paint();
                        }
                        view.interrupt_peer_ad_paint();
                        w.refresh();
                        cx.notify();
                    }))
                },
            )
            .when(self.read_receipts.active(), |v| {
                v.child(self.receipt_input_capture(cx))
            })
            .child(if self.account.dc == DcMode::Test {
                v_flex()
                    .size_full()
                    .child(
                        h_flex()
                            .id("test-dc-banner")
                            .test_support()
                            .flex_none()
                            .w_full()
                            .px_4()
                            .py_2()
                            .gap_3()
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .child(div().font_semibold().child("Test DC"))
                            .child(div().text_sm().child("Isolated test session")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(body),
                    )
                    .into_any_element()
            } else {
                body
            })
            .when(self.sponsored.active(), |el| {
                el.child(self.sponsored_input_capture(cx))
            })
            .when(self.peer_ads.active(), |el| {
                el.child(self.peer_ads_input_capture(cx))
            })
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(tx) = &self.commands {
            let _ = tx.try_send(Command::Shutdown);
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "ui_tests.rs"]
mod tests;
