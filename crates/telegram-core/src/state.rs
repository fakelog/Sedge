#[path = "account.rs"]
mod account;
#[path = "account_settings.rs"]
mod account_settings;
#[path = "actions.rs"]
mod actions;
#[path = "album_send.rs"]
mod album_send;
#[path = "attachments.rs"]
mod attachments;
#[path = "bot_keyboard_state.rs"]
mod bot_keyboard_state;
#[path = "cache_removal_state.rs"]
mod cache_removal_state;
#[path = "cloud_draft_queue.rs"]
mod cloud_draft_queue;
#[path = "cloud_draft_state.rs"]
mod cloud_draft_state;
#[path = "contact_management.rs"]
mod contact_management;
#[path = "contacts.rs"]
mod contacts;
#[path = "content_open_state.rs"]
mod content_open_state;
#[path = "context_block.rs"]
mod context_block;
#[path = "draft_session.rs"]
mod draft_session;
#[path = "export_permission.rs"]
mod export_permission;
#[path = "folder_creation_state.rs"]
mod folder_creation_state;
#[path = "forum_state.rs"]
mod forum_state;
#[path = "forwarding.rs"]
mod forwarding;
#[path = "group_creation_state.rs"]
mod group_creation_state;
#[path = "group_info_state.rs"]
mod group_info_state;
#[path = "lists.rs"]
mod lists;
#[path = "location_state.rs"]
mod location_state;
#[path = "member_add_state.rs"]
mod member_add_state;
#[path = "member_state.rs"]
mod member_state;
#[path = "message_read_date_state.rs"]
mod message_read_date_state;
#[path = "organization.rs"]
mod organization;
#[path = "poll_creation.rs"]
mod poll_creation;
#[path = "polls.rs"]
mod polls;
#[path = "profile_photo_state.rs"]
mod profile_photo_state;
#[path = "reactions.rs"]
mod reactions;
#[path = "receipt_state.rs"]
mod receipt_state;
#[path = "scoped_send.rs"]
mod scoped_send;
#[path = "search.rs"]
mod search;
#[path = "sticker_send.rs"]
mod sticker_send;
#[path = "text_delivery.rs"]
mod text_delivery;
#[path = "text_edit_state.rs"]
mod text_edit_state;
#[path = "thread_state.rs"]
mod thread_state;
#[path = "typing_state.rs"]
mod typing_state;
#[path = "video_send.rs"]
mod video_send;
#[path = "voice_state.rs"]
mod voice_state;
use super::{AuthStage, Chat, Command, Event, Message, Options};
use crate::MessageAction;
use crate::media::{FileTransfer, LocalMedia, MediaKind};
use crate::{
    ChatList, TextFormatting,
    formatting::{parse, preview_value},
};
use actions::{ActionContext, Intent};
use attachments::{Download, Jobs, MediaSnapshot};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

const PAGE: i32 = 50;
fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or("")
}
fn number(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0)
}
fn string(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}
fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn error(v: &Value) -> String {
    // TDLib's free-form error text is not guaranteed free of supplied inputs.
    let code = number(&v["code"]);
    let message = match v["message"].as_str().unwrap_or("") {
        "PHONE_NUMBER_INVALID" => "Invalid phone number.",
        "PHONE_CODE_INVALID" => "Incorrect login code.",
        "PHONE_CODE_EXPIRED" => "Login code expired.",
        "PASSWORD_HASH_INVALID" => "Incorrect password.",
        "API_ID_INVALID" | "API_ID_PUBLISHED_FLOOD" => "Telegram rejected the API credentials.",
        "PHONE_NUMBER_BANNED" => "Telegram does not permit this phone number.",
        "CHAT_WRITE_FORBIDDEN" => "You cannot send messages to this chat.",
        "MESSAGE_TOO_LONG" => "Message is too long.",
        "SLOWMODE_WAIT" => "Slow mode is active in this chat.",
        _ if code == 429 => "Telegram rate limit reached. Try again later.",
        _ if code == 401 => "Telegram authorization is required.",
        _ if code == 403 => "Telegram denied this operation.",
        _ => "Telegram could not complete this request.",
    };
    format!("{message} (TDLib {code})")
}
fn content(v: &Value) -> (String, bool) {
    if let Some(reason) = crate::media::unavailable_content_reason(v) {
        return (reason.into(), false);
    }
    if kind(v) == "messageContact" {
        return ("Contact card".into(), false);
    }
    if matches!(kind(v), "messageLocation" | "messageLiveLocation") {
        return (
            (if kind(v) == "messageLocation" {
                "Location"
            } else {
                "Live location"
            })
            .into(),
            false,
        );
    }
    if kind(v) == "messageText" {
        return (string(&v["text"]["text"]), true);
    }
    let label = match kind(v) {
        "messagePhoto" => "Photo",
        "messageVideo" => "Video",
        "messageDocument" => "File",
        "messageAnimation" => "Animation",
        "messageAudio" => "Audio",
        "messageVoiceNote" => "Voice message",
        "messageVideoNote" => "Video message",
        "messageSticker" => "Sticker",
        "messagePoll" => "Poll",
        "messageCall" => "Call",
        "messageContact" => "Contact",
        "messageLocation" => "Location",
        "messageVenue" => "Place",
        "messageDice" => "Dice",
        "messageStory" => "Story",
        "messageExpiredPhoto" | "messageExpiredVideo" => "Expired media",
        _ => "Unsupported message",
    };
    let caption = preview_value(&v["caption"]);
    (
        if caption.is_empty() {
            label.to_owned()
        } else {
            format!("{label}: {caption}")
        },
        false,
    )
}
fn restrict_projected_media(message: &mut Message, reason: &'static str) {
    message.text = reason.into();
    message.is_text = false;
    message.formatting = TextFormatting::Plain;
    message.static_location = None;
    message.media = None;
    message.local_media = None;
    message.contact_card = None;
    if let Some(member) = &mut message.album {
        member.restrict();
    }
    message.reactions = None;
    message.poll = None;
    message.bot_keyboard = None;
    message.comment_count = None;
    message.reply_to_id = None;
}
#[path = "contact_card_state.rs"]
mod contact_card_state;
#[path = "sponsored_state.rs"]
mod sponsored_state;
enum Request {
    FolderCreate(folder_creation_state::Op),
    GroupCreate(group_creation_state::Op),
    MemberAdd(member_add_state::Op),
    ProfilePhoto(profile_photo_state::Op),
    CloudDraft(cloud_draft_state::Op),
    CloudQueue(cloud_draft_queue::Op),
    PollVoters(polls::voters::Op),
    ContactCard(u64, contact_card_state::Step),
    StaticLocation(u64, location_state::Step),
    SponsoredFetch(sponsored_state::Binding),
    SponsoredView(crate::sponsored::Target, crate::sponsored::Permit),
    SponsoredClick(
        crate::sponsored::Target,
        u64,
        String,
        crate::sponsored::ClickPermit,
    ),
    VoiceCheck(voice_state::Key, voice_state::Step),
    VoiceSend(voice_state::Key),
    TypingAction(typing_state::NativeTyping),
    ViewportReceipt(receipt_state::NativeReceipt),
    MessageReadDate(message_read_date_state::Operation),
    BotKeyboard(bot_keyboard_state::Operation),
    ContentOpened(content_open_state::OwnedProof),
    MediaExport(export_permission::Grant),
    CacheRemoval(
        crate::media::cache_removal::Review,
        cache_removal_state::Step,
    ),
    DesktopNotifications {
        generation: u64,
        enabled: bool,
    },
    Contacts(contacts::Operation),
    Members(member_state::Operation),
    GroupInfo(group_info_state::Operation),
    ManageContact(contact_management::Operation),
    Settings(account_settings::Operation),
    BlockUser(context_block::Operation),
    Params,
    Credential,
    ForumVerify(forum_state::DirectoryRequest),
    ForumTopics {
        directory: forum_state::DirectoryRequest,
        cursor: crate::forum::ForumCursor,
    },
    ForumHistory(forum_state::TopicRequest),
    ScopedSendCheck(scoped_send::Token, scoped_send::Step),
    ScopedSend(scoped_send::Token),
    ThreadCheck(thread_state::RequestKey, thread_state::Step),
    ThreadHistory(thread_state::Page),
    OrganizationQuery(organization::Target),
    OrganizationVerify(organization::Target),
    ChatNotification(organization::chat_notification_change::Operation),
    OrganizationChange {
        target: organization::Target,
        action: crate::ChatOrganizationAction,
    },
    OrganizationRefresh {
        target: organization::Target,
        action: crate::ChatOrganizationAction,
        revision: u64,
    },

    SignOut,
    ListLoad {
        list: ChatList,
        epoch: u64,
    },
    SearchChats {
        generation: u64,
        source: search::SearchSource,
    },
    SponsoredPeerList {
        generation: u64,
    },
    SponsoredPeerChat {
        generation: u64,
        chat: i64,
    },
    SponsoredPeerView(crate::sponsored_peers::Target),
    SponsoredPeerReview(crate::sponsored_peers::OpenKey),
    SponsoredPeerOpen(crate::sponsored_peers::OpenKey),
    SearchChatDetails {
        generation: u64,
        id: i64,
    },
    DateJump {
        generation: u64,
        chat: i64,
        cutoff: crate::DateJumpCutoff,
    },
    SearchMessages {
        generation: u64,
        chat: i64,
        filter: crate::MessageSearchFilter,
    },
    GlobalMessageSearch {
        generation: u64,
    },
    GlobalSearchChat {
        generation: u64,
        id: i64,
    },
    Open(i64, u64),
    Close,
    History {
        i: i64,
        g: u64,
        from: i64,
        anchor: bool,
    },
    Send(i64),
    AdvancedTextClock {
        key: text_delivery::Key,
        epoch: u64,
        started: std::time::Instant,
        final_check: bool,
    },
    QuoteRead(text_delivery::Key, text_delivery::quote_flow::Read),
    AdvancedTextChat(text_delivery::Key),
    AdvancedTextTarget(text_delivery::Key),
    AdvancedTextPrivate(text_delivery::Key),
    AdvancedTextSend(text_delivery::Key),
    AdvancedScheduledList(text_delivery::ListKey),
    ScheduleMutation(text_delivery::edit::Key, text_delivery::edit::Step),
    TextEdit(text_edit_state::Key, text_edit_state::Step),
    PollCreationLimit {
        key: poll_creation::Key,
        epoch: u64,
    },
    PollCreationChat(poll_creation::Key),
    PollCreationTarget(poll_creation::Key),
    PollCreationPrivate(poll_creation::Key),
    PollCreationSend(poll_creation::Key),
    AlbumCheck(album_send::Key, album_send::Step),
    AlbumSend(album_send::Key),
    StickerCheck(sticker_send::Binding, sticker_send::Step, u64),
    StickerSend(sticker_send::Binding, u64),
    VideoUploadCheck(video_send::Key, video_send::Step),
    VideoUploadSend(video_send::Key),
    PollStopBeginMessage(polls::stop::Key),
    PollStopBeginProperties(polls::stop::Key),
    PollStopConfirmMessage(polls::stop::Key),
    PollStopConfirmProperties(polls::stop::Key),
    PollStopSend(polls::stop::Key),
    PollStopRefresh {
        key: polls::stop::Key,
        target: polls::Target,
    },
    PollCheck(polls::Vote),
    PollSend(polls::Vote),
    PollRefresh {
        vote: polls::Vote,
        target: polls::Target,
    },
    ReactionCheck {
        token: u64,
        serial: u64,
        step: reactions::Step,
    },
    ReactionMutation(reactions::Mutation),
    ReactionRefresh {
        mutation: reactions::Mutation,
        revision: u64,
    },
    ForwardCheck {
        token: u64,
        serial: u64,
        phase: forwarding::Phase,
    },
    ForwardSend(forwarding::Receipt),
    MediaTransfer {
        target: Download,
        cancel: bool,
    },
    MediaCancelStatus {
        target: Download,
        version: u64,
    },
    PrivateRights(i64, u64),
    Properties {
        i: i64,
        id: i64,
        g: u64,
        intent: Intent,
        selection: u64,
    },
    Mutation {
        i: i64,
        id: i64,
        action: MessageAction,
    },
}
struct View {
    chat: i64,
    generation: u64,
    rows: BTreeMap<i64, Message>,
    has_more: bool,
    fetching: bool,
    anchored: bool,
    global_anchor: Option<i64>,
    global_anchor_verified: bool,
    date_anchor: Option<crate::DateJumpAnchor>,
    // A late history page must not resurrect a deleted message or undo a live edit.
    deletes: HashSet<i64>,
    edits: HashMap<
        i64,
        (
            String,
            bool,
            Option<text_edit_state::Source>,
            MediaSnapshot,
            TextFormatting,
        ),
    >,
    files: HashMap<i32, (FileTransfer, Option<LocalMedia>)>,
    reaction_edits: HashMap<i64, Option<reactions::ReactionSnapshot>>,
    reaction_edits_overflow: bool,
    comment_edits: HashMap<i64, Option<u32>>,
    comment_edits_overflow: bool,
    poll_states: HashMap<i64, polls::Snapshot>,
    poll_updates: HashSet<i64>,
    poll_updates_overflow: bool,
    bot_edits: HashSet<i64>,
    bot_edits_overflow: bool,
    opened_content: HashSet<i64>,
    opened_content_overflow: bool,
    contexts: HashMap<i64, ActionContext>,
    selection: Option<(i64, String)>,
    selection_epoch: u64,
}
impl View {
    fn new(chat: i64, generation: u64) -> Self {
        Self {
            chat,
            generation,
            rows: BTreeMap::new(),
            has_more: true,
            fetching: false,
            anchored: false,
            global_anchor: None,
            global_anchor_verified: false,
            date_anchor: None,
            deletes: HashSet::new(),
            edits: HashMap::new(),
            files: HashMap::new(),
            reaction_edits: HashMap::new(),
            reaction_edits_overflow: false,
            comment_edits: HashMap::new(),
            comment_edits_overflow: false,
            poll_states: HashMap::new(),
            poll_updates: HashSet::new(),
            poll_updates_overflow: false,
            bot_edits: HashSet::new(),
            bot_edits_overflow: false,
            opened_content: HashSet::new(),
            opened_content_overflow: false,
            contexts: HashMap::new(),
            selection: None,
            selection_epoch: 0,
        }
    }
    fn event(&self) -> Event {
        let mut rows: Vec<_> = self.rows.values().cloned().collect();
        rows.sort_by_key(|m| (m.timestamp, m.id));
        Event::Messages {
            chat_id: self.chat,
            messages: rows,
            replace: true,
            has_more: self.has_more,
        }
    }
}
pub(super) struct State {
    locations: location_state::Locations,
    options: Options,
    database_key: crate::storage::DatabaseKey,
    drafts: draft_session::DraftSession,
    cloud_draft: cloud_draft_state::CloudDraft,
    cloud_queue: cloud_draft_queue::CloudQueue,
    account: account::Account,
    contacts: contacts::Directory,
    members: member_state::Members,
    group_info: group_info_state::GroupInfo,
    contact_management: contact_management::ContactManagement,
    contact_cards: contact_card_state::Cards,
    settings: account_settings::Settings,
    context_block: context_block::ContextBlock,
    auth: AuthStage,
    typing: typing_state::TypingState,
    read_receipts: receipt_state::ReadReceipts,
    message_read_date: message_read_date_state::ReadDate,
    bot_action: bot_keyboard_state::BotAction,
    content_opens: content_open_state::ContentOpens,
    chats: HashMap<i64, Chat>,
    names: HashMap<i64, String>,
    view: View,
    sponsored: sponsored_state::Sponsored,
    cache_removal: cache_removal_state::Removals,
    export_epoch: u64,
    access: crate::access::Access,
    next: u64,
    pending: HashMap<u64, Request>,
    lists: lists::Lists,
    folder_creation: folder_creation_state::Creating,
    group_creation: group_creation_state::Creating,
    member_add: member_add_state::MemberAdding,
    profile_photos: profile_photo_state::ProfilePhotos,
    organization: organization::Organization,
    forum: forum_state::ForumWorkspace,
    scoped_sends: scoped_send::ScopedSends,
    thread: thread_state::ThreadWorkspace,
    search: search::Search,
    sends: HashMap<(i64, i64), ()>,
    forwarding: forwarding::Forwarding,
    reactions: reactions::Reactions,
    polls: polls::Polls,
    poll_voters: polls::voters::Voters,
    poll_creation: poll_creation::Creation,
    video_upload: video_send::Uploads,
    album_upload: album_send::Albums,
    stickers: sticker_send::Stickers,
    text_delivery: text_delivery::Deliveries,
    text_edit: text_edit_state::TextEdit,
    jobs: Jobs,
    voice_record: voice_state::VoiceState,
    early_outcomes: VecDeque<(i64, i64, Result<(), String>)>,
    pub(super) chats_dirty: bool,
    profile_switch_generation: u64,
    pub(super) requests: Vec<Value>,
    pub(super) events: VecDeque<Event>,
}
impl State {
    /// Unlike process/window shutdown, switching must not discard an active
    /// native operation or an unresolved send owner. This is deliberately
    /// conservative: even an in-flight native read delays the explicit switch.
    pub(super) fn approve_profile_switch(&mut self, generation: u64) -> bool {
        // A stale duplicate may not close a session after a prior rejection.
        if generation == 0 || generation <= self.profile_switch_generation {
            return false;
        }
        self.profile_switch_generation = generation;
        if self.profile_switch_ready() {
            return true;
        }
        self.events.push_back(Event::ProfileSwitchRejected {
            generation,
            reason:"Finish pending Telegram operations before switching profiles. The current session remains open.".into(),
        });
        false
    }
    pub(super) fn profile_switch_ready(&self) -> bool {
        self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && !self.profile_identity_blocked()
            && self.pending.is_empty()
            && self.requests.is_empty()
            && self.sends.is_empty()
            && !self.locations.active()
            && !self.cache_removal.busy()
            && !self.jobs.active_transfers()
            && !self.scoped_sends.switch_busy()
            && !self.text_delivery.switch_busy()
            && !self.text_edit.active()
            && !self.poll_creation.switch_busy()
            && !self.forwarding.switch_busy()
            && !self.reactions.switch_busy()
            && !self.polls.switch_busy()
            && !self.poll_voters.active()
            && !self.folder_creation.busy()
            && !self.group_creation.active()
            && !self.member_add.active()
            && !self.profile_photos.busy()
            && !self.cloud_draft.active()
            && !self.cloud_queue.busy()
            && !self.organization.switch_busy()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.voice_record.active_work()
            && !self.read_date_active()
            && !self.bot_action.switch_busy()
            && !self.contact_management_busy()
            && !self.contact_cards.active_work()
            && !self.context_block_busy()
            && !self.group_info_open()
            && !self.settings.switch_busy()
    }
    pub(super) fn new(options: Options, database_key: crate::storage::DatabaseKey) -> Self {
        Self {
            locations: Default::default(),
            options,
            database_key,
            drafts: Default::default(),
            cloud_draft: Default::default(),
            cloud_queue: Default::default(),
            account: Default::default(),
            contacts: Default::default(),
            members: Default::default(),
            group_info: Default::default(),
            contact_management: Default::default(),
            contact_cards: Default::default(),
            settings: Default::default(),
            context_block: Default::default(),
            auth: AuthStage::Connecting,
            typing: Default::default(),
            read_receipts: Default::default(),
            message_read_date: Default::default(),
            bot_action: Default::default(),
            content_opens: Default::default(),
            chats: HashMap::new(),
            names: HashMap::new(),
            view: View::new(0, 0),
            sponsored: Default::default(),
            cache_removal: Default::default(),
            export_epoch: 0,
            access: Default::default(),
            next: 0,
            pending: HashMap::new(),
            lists: Default::default(),
            folder_creation: Default::default(),
            group_creation: Default::default(),
            member_add: Default::default(),
            profile_photos: Default::default(),
            organization: Default::default(),
            forum: Default::default(),
            scoped_sends: Default::default(),
            thread: Default::default(),
            search: Default::default(),
            sends: HashMap::new(),
            forwarding: Default::default(),
            reactions: Default::default(),
            polls: Default::default(),
            poll_voters: Default::default(),
            poll_creation: Default::default(),
            video_upload: Default::default(),
            album_upload: Default::default(),
            stickers: Default::default(),
            text_delivery: Default::default(),
            text_edit: Default::default(),
            jobs: Default::default(),
            voice_record: Default::default(),
            early_outcomes: VecDeque::new(),
            chats_dirty: false,
            profile_switch_generation: 0,
            requests: vec![],
            events: VecDeque::new(),
        }
    }
    fn scoped_history_active(&self) -> bool {
        self.forum.active() || self.thread.active()
    }
    fn ready_for_actions(&self) -> bool {
        self.auth == AuthStage::Ready
            && !self.profile_identity_blocked()
            && !self.account.signing_out()
            && !self.scoped_history_active()
            && !self.self_profile_edit_active()
    }
    pub(super) fn accepting_commands(&self) -> bool {
        self.drafts.blocked || self.pending.len() < 96
    }
    pub(crate) fn profile_identity_blocked(&self) -> bool {
        self.drafts.blocked
    }
    fn request(&mut self, tag: Request, mut v: Value) {
        self.next += 1;
        v["@extra"] = Value::String(self.next.to_string());
        self.pending.insert(self.next, tag);
        self.requests.push(v)
    }
    /// Only cancel requests still in the outbound queue; a matching pending
    /// entry alone may already belong to TDLib and must retain its owner.
    fn take_queued_requests(&mut self, matches: impl Fn(&Request) -> bool) -> Vec<Request> {
        let tags: HashSet<u64> = self
            .requests
            .iter()
            .filter_map(|v| {
                let tag: u64 = v["@extra"].as_str()?.parse().ok()?;
                self.pending.get(&tag).filter(|r| matches(r)).map(|_| tag)
            })
            .collect();
        self.requests.retain_mut(|v| {
            let remove = v["@extra"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .is_some_and(|tag| tags.contains(&tag));
            if remove {
                crate::transport::redact_auth_request(v);
            }
            !remove
        });
        tags.into_iter()
            .filter_map(|tag| self.pending.remove(&tag))
            .collect()
    }
    /// Select one actual native dispatch. Do not drain the batch into a
    /// separate collection: later requests must remain withdrawable by their
    /// exact @extra until immediately before physically reaching TDLib.
    pub(super) fn next_native_request(&mut self) -> Option<Value> {
        loop {
            // Identity quarantine has priority over every outgoing request,
            // including typing cancellations and native schedule rechecks.
            if self.profile_identity_blocked() {
                self.invalidate_content_context();
                self.cancel_text_edit_scope(
                    "Telegram account identity changed before text edit dispatch.",
                );
                self.cancel_video_scope("Telegram account identity changed before video dispatch.");
                self.cancel_contact_card_scope("Account identity changed.");
                self.cancel_location_scope();
                self.close_group_info_session();
                self.close_read_date();
                self.close_bot_action();
                self.cancel_album_scope("Telegram account identity changed before album dispatch.");
                self.cancel_sticker_scope(
                    "Telegram account identity changed before sticker dispatch.",
                );
                for mut request in self.requests.drain(..) {
                    if let Some(tag) = request["@extra"]
                        .as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        self.pending.remove(&tag);
                    }
                    crate::transport::redact_auth_request(&mut request);
                }
                return None;
            }
            self.recheck_cloud_draft();
            self.recheck_cloud_queue();
            self.tick_folder_creation();
            self.tick_group_creation();
            self.tick_member_add();
            self.tick_profile_photos();
            self.tick_chat_notifications();
            self.recheck_members_scope();
            self.recheck_group_info_scope();
            self.recheck_contact_card_scope();
            self.tick_location(std::time::Instant::now());
            self.tick_cache(std::time::Instant::now());
            self.recheck_read_date();
            self.recheck_bot_action();
            self.validate_queued_text_deliveries();
            self.validate_queued_schedule_edits();
            self.recheck_text_edit_scope();
            self.sticker_rights_changed();
            if self.requests.is_empty() {
                return None;
            }
            let mut request = self.requests.remove(0);
            let now = std::time::Instant::now();
            if !self.profile_identity_blocked()
                && self.allow_poll_voters_dispatch(&request)
                && self.validate_peer_ads_envelope(&request)
                && self.validate_video_envelope(&request)
                && self.allow_quote_dispatch(&request)
                && self.allow_text_edit_dispatch(&request, now)
                && self.allow_schedule_edit_dispatch(&request)
                && self.allow_native_profile_dispatch(&request, now)
                && self.allow_native_read_date_privacy_dispatch(&request, now)
                && self.allow_native_archive_dispatch(&request, now)
                && self.allow_cloud_draft_dispatch(&request)
                && self.allow_native_date_jump_dispatch(&request)
                && self.allow_native_chat_message_search_dispatch(&request)
                && self.allow_native_global_search_dispatch(&request)
                && self.allow_native_typing_dispatch(&request, now)
                && self.allow_native_video_dispatch(&request)
                && self.allow_group_info_dispatch(&request, now)
                && self.allow_read_date_dispatch(&request, now)
                && self.allow_bot_dispatch(&request, now)
                && self.allow_native_media_dispatch(&request)
                && self.allow_native_export_dispatch(&request)
                && self.allow_native_manual_read_dispatch(&request)
                && self.allow_sponsored_dispatch(&request, now)
                && self.allow_native_receipt_dispatch(&request, now)
                && self.allow_native_content_dispatch(&request, now)
                && self.allow_native_album_dispatch(&request)
                && self.allow_native_sticker_dispatch(&request)
                && self.allow_peer_ads_dispatch(&request, now)
                && self.allow_chat_notification_dispatch(&request)
                && self.claim_reviewed_operation_dispatch(&request)
            {
                self.mark_advanced_text_dispatch(&request);
                self.mark_schedule_edit_dispatch(&request);
                self.mark_text_edit_dispatch(&request);
                self.mark_global_privacy_dispatch(&request);
                return Some(request);
            }
            crate::transport::redact_auth_request(&mut request);
        }
    }
    pub(super) fn publish_chats(&mut self) {
        let mut person_detail = None;
        for c in self.chats.values_mut() {
            c.can_send_text = self.access.can_send(c.id);
            c.can_send_document = self.access.can_send_media(c.id, MediaKind::Document);
            c.can_send_photo = self.access.can_send_media(c.id, MediaKind::Photo);
            let video = self.access.can_send_video(c.id);
            let note = self.access.can_send_video_note(c.id);
            let video_changed = c.can_send_video != video || c.can_send_video_note != note;
            c.can_send_video_note = note;
            c.can_send_video = video;
            let album = self.access.can_send_photo_album(c.id);
            let album_changed = c.can_send_photo_album != album;
            c.can_send_photo_album = album;
            let sticker = self.access.can_send_sticker(c.id);
            let sticker_changed = c.can_send_sticker != sticker;
            c.can_send_sticker = sticker;
            c.can_send_polls = self.access.can_send_polls(c.id);
            let options = self.access.can_send_with_options(c.id);
            let options_changed = c.can_send_with_options != options;
            c.can_send_with_options = options;
            let basic = self.access.reviewed_basic_target(c.id).is_some();
            let basic_changed = c.can_send_reviewed_basic != basic;
            c.can_send_reviewed_basic = basic;
            let add = self.access.add_contact_candidate(c.id).is_some();
            let block = self.access.block_user_candidate(c.id).is_some();
            let photos = self.access.profile_photo_peer(c.id).is_some();
            let kind = self.access.member_target(c.id).map(|target| target.kind);
            let changed = video_changed
                || album_changed
                || sticker_changed
                || options_changed
                || basic_changed
                || c.can_add_contact != add
                || c.can_block_user != block
                || c.can_view_profile_photos != photos
                || c.member_kind != kind;
            c.member_kind = kind;
            c.can_add_contact = add;
            c.can_block_user = block;
            c.can_view_profile_photos = photos;
            c.order = self.lists.order(c.id, ChatList::Main);
            c.pinned = self.lists.pinned(c.id, ChatList::Main);
            c.forum_available = self.access.forum_available(c.id);
            if changed && c.id == self.view.chat && c.order <= 0 {
                person_detail = Some(c.clone());
            }
        }
        let mut rows: Vec<_> = self
            .chats
            .values()
            .filter(|c| c.order > 0)
            .cloned()
            .collect();
        rows.sort_by(|a, b| (b.order, b.id).cmp(&(a.order, a.id)));
        self.events.push_back(Event::Chats(rows));
        if let Some(chat) = person_detail {
            self.events.push_back(Event::OpenChatDetails(chat));
        }
        self.publish_active_list();
        self.chats_dirty = false;
    }
    fn load(&mut self) {
        self.load_list(ChatList::Main)
    }
    fn history(&mut self, from: i64, anchor: bool) {
        self.view.fetching = true;
        if anchor && self.view.global_anchor == Some(from) {
            self.view.global_anchor_verified = false;
        }
        self.request(Request::History{i:self.view.chat,g:self.view.generation,from,anchor},
        json!({"@type":"getChatHistory","chat_id":self.view.chat,"from_message_id":from,"offset":if anchor{-20}else{0},"limit":PAGE+1,"only_local":false}))
    }
    fn open_chat(&mut self, i: i64, anchor: Option<i64>) {
        if self.auth != AuthStage::Ready || self.account.signing_out() || i == 0 {
            return;
        }
        self.close_cloud_draft(None);
        self.cancel_cloud_queue_scope();
        self.stop_typing();
        self.events
            .push_back(Event::Typing(crate::typing::Event::Clear));
        self.forum.close();
        self.thread.close();
        self.cancel_obsolete_scoped_checks();
        self.cancel_private_contact_scope();
        self.cancel_context_block_scope("The conversation changed before the block was submitted.");
        self.cancel_forward_scope("The source conversation changed.");
        self.cancel_reaction_scope("The conversation changed.");
        self.cancel_poll_preflight("The conversation changed before the vote was submitted.");
        self.cancel_poll_creation_scope(
            "The conversation changed before poll creation was submitted.",
        );
        self.cancel_video_scope("The conversation changed before video dispatch.");
        self.cancel_album_scope("The conversation changed before album dispatch.");
        self.cancel_sticker_scope("The conversation changed before sticker dispatch.");
        self.cancel_text_delivery_scope(
            "The conversation changed before text delivery was submitted.",
        );
        self.clear_search();
        self.invalidate_organization();
        if self.view.chat != 0 {
            let old = self.view.chat;
            self.request(Request::Close, json!({"@type":"closeChat","chat_id":old}))
        }
        self.clear_sponsored_scope();
        self.view = View::new(i, self.view.generation + 1);
        self.view.anchored = anchor.is_some();
        self.request(
            Request::Open(i, self.view.generation),
            json!({"@type":"openChat","chat_id":i}),
        );
        if let Some(user) = self.access.private_user(i) {
            self.access.reset_private(user);
            self.request(
                Request::PrivateRights(user, self.view.generation),
                json!({"@type":"canSendMessageToUser","user_id":user,"only_local":false}),
            );
        }
        self.chats_dirty = true;
        self.history(anchor.unwrap_or(0), anchor.is_some());
    }
    fn ingest_chat(&mut self, c: &Value) {
        let id = number(&c["id"]);
        if id == 0 {
            return;
        }
        let previously_allowed = self.access.permits_media_download(id);
        self.access.chat(c);
        if previously_allowed && !self.access.permits_media_download(id) {
            self.restrict_media(id);
        }
        self.receipt_watermark(id, c.get("last_read_inbox_message_id"));
        self.receipt_marker_update(id, c.get("is_marked_as_unread"));
        self.maybe_publish_sponsored_scope();
        self.poll_creation_rights_changed();
        self.video_rights_changed();
        self.album_rights_changed();
        self.text_delivery_rights_changed();
        self.organization.ingest(id, c);
        self.lists.replace_positions(id, &c["positions"]);
        self.chats.insert(
            id,
            Chat {
                id,
                title: string(&c["title"]),
                last_message: preview(&c["last_message"]),
                unread_count: number(&c["unread_count"]) as i32,
                marked_unread: c["is_marked_as_unread"].as_bool(),
                pinned: self.lists.pinned(id, ChatList::Main),
                forum_available: self.access.forum_available(id),
                order: self.lists.order(id, ChatList::Main),
                can_send_text: self.access.can_send(id),
                can_send_document: self.access.can_send_media(id, MediaKind::Document),
                can_send_photo: self.access.can_send_media(id, MediaKind::Photo),
                can_send_video: self.access.can_send_video(id),
                can_send_video_note: self.access.can_send_video_note(id),
                can_send_photo_album: self.access.can_send_photo_album(id),
                can_send_sticker: self.access.can_send_sticker(id),
                can_send_polls: self.access.can_send_polls(id),
                can_send_with_options: self.access.can_send_with_options(id),
                can_send_reviewed_basic: self.access.reviewed_basic_target(id).is_some(),
                can_add_contact: self.access.add_contact_candidate(id).is_some(),
                can_block_user: self.access.block_user_candidate(id).is_some(),
                can_view_profile_photos: self.access.profile_photo_peer(id).is_some(),
                member_kind: self.access.member_target(id).map(|target| target.kind),
            },
        );
        self.chats_dirty = true;
    }
    fn fail(&mut self, reason: impl Into<String>) {
        self.events.push_back(Event::Error(reason.into()))
    }
    /// Last physical guard. Select exactly one immutable request owner; no
    /// independent validator can consume another owner's permit before the
    /// final native dispatch. The unowned reserved wire types fail closed.
    fn claim_reviewed_operation_dispatch(&mut self, raw: &Value) -> bool {
        let tag = raw["@extra"].as_str().and_then(|v| v.parse::<u64>().ok());
        if matches!(
            tag.and_then(|id| self.pending.get(&id)),
            Some(Request::FolderCreate(_))
        ) || matches!(kind(raw), "createChatFolder")
        {
            return self.allow_folder_creation_dispatch(raw);
        }
        if matches!(
            tag.and_then(|id| self.pending.get(&id)),
            Some(Request::ProfilePhoto(_))
        ) || kind(raw) == "getUserProfilePhotos"
        {
            return self.allow_profile_photo_dispatch(raw);
        }
        if matches!(
            tag.and_then(|id| self.pending.get(&id)),
            Some(Request::MemberAdd(_))
        ) || kind(raw) == "addChatMember"
        {
            return self.allow_member_add_dispatch(raw);
        }
        if matches!(
            tag.and_then(|id| self.pending.get(&id)),
            Some(Request::GroupCreate(_))
        ) || kind(raw) == "createNewBasicGroupChat"
        {
            return self.allow_group_creation_dispatch(raw);
        }
        match tag.and_then(|id| self.pending.get(&id)) {
            Some(Request::CacheRemoval(..)) => self.allow_cache_dispatch(raw),
            Some(Request::ContactCard(..) | Request::StaticLocation(..)) => {
                self.allow_reviewed_basic_dispatch(raw)
            }
            _ => {
                self.allow_cache_dispatch(raw)
                    && self.allow_reviewed_basic_dispatch(raw)
                    && self.claim_quote_dispatch(raw)
            }
        }
    }
    pub(super) fn command(&mut self, cmd: Command) {
        if let Command::JumpToDate {
            generation,
            chat_id,
            cutoff,
        } = cmd
        {
            self.request_date_jump(generation, chat_id, cutoff);
            return;
        }
        // A dismissed pre-wire form has already revoked its lease. Settle
        // only that stale review before a new legitimate user action; live
        // physically submitted owners remain held until native evidence.
        let now = std::time::Instant::now();
        self.tick_cache(now);
        self.tick_contact_cards(now);
        self.tick_location(now);
        self.tick_folder_creation();
        self.tick_group_creation();
        self.tick_member_add();
        self.tick_profile_photos();
        self.tick_chat_notifications();
        self.recheck_cloud_draft();
        self.recheck_cloud_queue();
        if let Command::CloudDraft(c) = cmd {
            self.cloud_draft_command(c);
            return;
        }
        // Explicit scope/work changes revoke a native draft review. Passive
        // normal typing/receipt suspension is not a competing user action.
        if self.cloud_queue.busy() && cmd.invalidates_media_export() {
            self.cancel_cloud_queue_scope();
        }
        if self.cloud_draft.active() && cmd.invalidates_media_export() {
            self.close_cloud_draft(Some(
                "The current conversation action changed. Reopen the draft.",
            ));
        }
        self.profile_photo_competing(&cmd);
        if let Command::ProfilePhotos(c) = cmd {
            self.profile_photo_command(c);
            return;
        }
        self.member_add_competing(&cmd);
        if let Command::MemberAdd(c) = cmd {
            self.member_add_command(c);
            return;
        }
        if let Command::FolderCreation(c) = cmd {
            self.folder_creation_command(c);
            return;
        }
        if let Command::GroupCreation(c) = cmd {
            self.group_creation_command(c);
            return;
        }
        self.folder_creation_competing(&cmd);
        self.group_creation_competing(&cmd);
        if let Command::PollVoters(c) = cmd {
            self.poll_voters_command(c);
            return;
        }
        self.poll_voters_competing(&cmd);
        match cmd {
            Command::ContactCard(c) => {
                self.contact_card_command(c);
                self.reconcile_receipt_context();
                self.reconcile_content_context();
                self.maybe_publish_sponsored_scope();
                return;
            }
            Command::StaticLocation(c) => {
                self.location_command(c);
                self.reconcile_receipt_context();
                self.reconcile_content_context();
                self.maybe_publish_sponsored_scope();
                return;
            }
            Command::CacheRemoval(c) => {
                self.cache_removal_command(c);
                return;
            }
            _ => {}
        }
        // Even while another review is active, acknowledge an exact
        // conflicting download/export owner rather than leaving it pending.
        if self.reject_conflicting_cache_access(&cmd) {
            return;
        }
        // Hidden ordinary callbacks cannot replace any exact review.
        if (self.contact_cards.active()
            || self.locations.active_review()
            || self.cache_removal.active_review())
            && cmd.requires_chat_scope()
            && !matches!(
                &cmd,
                Command::Typing(_) | Command::ReadReceipts(_) | Command::ContentOpen(_)
            )
        {
            return;
        }

        if matches!(&cmd,Command::SearchPublicPeers{generation,..} if !self.search.new_generation(*generation))
        {
            return;
        }
        if let Command::Quote(command) = cmd {
            self.quote_command(command);
            return;
        }
        if let Command::BotKeyboard(command) = cmd {
            self.bot_command(command);
            self.recheck_bot_action();
            self.recheck_text_edit_scope();
            self.reconcile_receipt_context();
            self.reconcile_content_context();
            return;
        }
        // A stale edit callback is not authority to close another native
        // review/search or alter visibility. Gate it before generic changes.
        match cmd {
            Command::EditText {
                chat_id,
                message_id,
                ..
            } => {
                self.events.push_back(Event::ActionResult {
                    chat_id,
                    message_id,
                    action: MessageAction::Edit,
                    result: Err(
                        "Open the reviewed text editor before changing this message.".into(),
                    ),
                });
                return;
            }
            Command::RequestTextEdit {
                chat_id,
                message_id,
                generation,
            } => {
                if self.can_request_text_edit(chat_id, message_id, generation) {
                    self.stop_typing();
                    self.clear_incoming_typing();
                    self.invalidate_receipt_context();
                    self.invalidate_content_context();
                    self.export_epoch = self.export_epoch.wrapping_add(1);
                }
                self.request_text_edit(chat_id, message_id, generation);
                self.recheck_bot_action();
                self.recheck_read_date_context();
                self.recheck_archive_context();
                self.recheck_birthday_profile_context();
                self.sticker_rights_changed();
                self.reconcile_receipt_context();
                self.reconcile_content_context();
                self.maybe_publish_sponsored_scope();
                return;
            }
            Command::SaveTextEdit {
                chat_id,
                message_id,
                generation,
                token,
                text,
                spans,
            } => {
                self.save_text_edit(chat_id, message_id, generation, token, text, spans);
                self.recheck_text_edit_scope();
                return;
            }
            Command::CancelTextEdit {
                chat_id,
                generation,
            } => {
                self.cancel_text_edit(chat_id, generation);
                self.recheck_read_date_context();
                self.recheck_archive_context();
                self.recheck_birthday_profile_context();
                self.reconcile_receipt_context();
                self.reconcile_content_context();
                self.maybe_publish_sponsored_scope();
                return;
            }
            _ => {}
        }
        // Obsolete global query/result callbacks are never authority to
        // withdraw a different foreground read owner or its manual marker.
        let stale_global = match &cmd {
            Command::SearchGlobalMessages {
                generation,
                query,
                offset,
                dates,
            } => !self.global_search_intent_current(*generation, query, offset, *dates),
            Command::OpenGlobalSearchResult {
                generation,
                chat_id,
                message_id,
                destination,
            } => !self.global_result_current(*generation, *chat_id, *message_id, *destination),
            _ => false,
        };
        let hidden_operation = self.search.global_active()
            && matches!(
                &cmd,
                Command::RequestTextDelivery { .. }
                    | Command::SendTextWithOptions { .. }
                    | Command::RequestScheduledMessages { .. }
                    | Command::RequestScheduledTimeEdit { .. }
                    | Command::ConfirmScheduledTimeEdit { .. }
                    | Command::RequestScheduledRemoval { .. }
                    | Command::ConfirmScheduledRemoval { .. }
                    | Command::AlbumUpload(_)
                    | Command::StickerPicker(_)
                    | Command::GroupInfo(_)
                    | Command::MessageReadDate(_)
            );
        if !stale_global && !hidden_operation && self.bot_action_active() {
            if matches!(
                &cmd,
                Command::OpenChat(_)
                    | Command::Settings(crate::settings::SettingsCommand::Browse { .. })
                    | Command::SearchChats { .. }
                    | Command::SearchPublicPeers { .. }
                    | Command::SearchMessages { .. }
                    | Command::SearchGlobalMessages { .. }
                    | Command::OpenSearchMessage { .. }
                    | Command::OpenGlobalSearchResult { .. }
                    | Command::ClearSearch
                    | Command::SignOut
                    | Command::Shutdown
                    | Command::Contacts(_)
            ) {
                self.close_bot_action();
            } else if matches!(&cmd, Command::StickerPicker(_)) {
                // Let the sticker actor settle its own denied intent without
                // invalidating the bot review or claiming a new native owner.
                if let Command::StickerPicker(command) = cmd {
                    self.sticker_command(command);
                }
                return;
            } else if cmd.requires_chat_scope() && !matches!(&cmd, Command::Typing(_)) {
                // A detached competitor from behind the bot review is not authority
                // to clear the review or send anything from another composer/modal.
                return;
            }
        }
        if !stale_global
            && !hidden_operation
            && !matches!(&cmd, Command::StickerPicker(_))
            && (cmd.requires_chat_scope() || cmd.invalidates_media_export())
        {
            self.invalidate_receipt_context();
            self.invalidate_content_context();
            if !matches!(&cmd, Command::MessageReadDate(_) | Command::Typing(_)) {
                self.close_read_date();
            }
        }
        self.apply_command(cmd);
        self.recheck_contact_card_scope();
        self.recheck_text_edit_scope();
        self.recheck_read_date_context();
        self.recheck_archive_context();
        self.recheck_birthday_profile_context();
        self.sticker_rights_changed();
        self.recheck_read_date();
        self.refresh_bot_access();
        self.recheck_bot_action();
        self.reconcile_receipt_context();
        self.reconcile_content_context();
    }
    fn apply_command(&mut self, cmd: Command) {
        if let Command::StickerPicker(command) = cmd {
            self.sticker_command(command);
            return;
        }
        if let Command::ContentOpen(command) = cmd {
            self.content_open_command(command);
            return;
        }
        if let Command::ReadReceipts(command) = cmd {
            self.receipt_command(command);
            return;
        }
        if self.drafts.blocked {
            match cmd {
                Command::PrivateDrafts(command) => self.local_draft_command(command),
                Command::Typing(command) => self.typing_command(command),
                Command::AlbumUpload(command) => self.album_command(command),
                Command::VideoUpload(command) => self.video_upload_command(command),
                Command::Voice(intent @ crate::voice::Intent::Cancel { .. }) => {
                    self.voice_command(intent)
                }
                Command::Shutdown => {}
                _ => self.fail("Telegram account identity changed. Close and reconnect."),
            }
            return;
        }
        if let Command::SponsoredPeers(command) = cmd {
            self.peer_ads_command(command);
            return;
        }
        if let Command::Sponsored(command) = cmd {
            self.sponsored_command(command);
            return;
        }
        if let Command::MessageReadDate(command) = cmd {
            self.read_date_command(command);
            return;
        }
        // A stale global query or result isn't an actual visibility change.
        // Settle it within search before generic media/typing/export revocation.
        match &cmd {
            Command::SearchGlobalMessages {
                generation,
                query,
                offset,
                dates,
            } if !self.global_search_intent_current(*generation, query, offset, *dates) => {
                self.search_global_messages(*generation, query.clone(), offset.clone(), *dates);
                return;
            }
            Command::OpenGlobalSearchResult {
                generation,
                chat_id,
                message_id,
                destination,
            } if !self.global_result_current(*generation, *chat_id, *message_id, *destination) => {
                self.open_global_result(*generation, *chat_id, *message_id, *destination);
                return;
            }
            _ => {}
        }
        // Hidden scheduled-list callbacks must not erase the search first.
        // Route to the exact current-context gate; already dispatched edits
        // still settle only through their original native owner.
        if self.search.global_active() {
            if let Command::GroupInfo(command) = cmd {
                self.group_info_command(command);
                return;
            }
            if let Command::AlbumUpload(command) = cmd {
                // The album gate rejects hidden Review/Confirm; exact Cancel
                // withdraws only a pre-wire owner, never the search or a
                // physically handed-off native album.
                self.album_command(command);
                return;
            }
            match &cmd {
                Command::RequestTextDelivery {
                    chat_id,
                    generation,
                } => {
                    self.request_text_delivery(*chat_id, *generation);
                    return;
                }
                Command::SendTextWithOptions {
                    chat_id,
                    generation,
                    token,
                    text,
                    spans,
                    mode,
                } => {
                    self.send_text_with_options(
                        *chat_id,
                        *generation,
                        *token,
                        text.clone(),
                        spans.clone(),
                        *mode,
                    );
                    return;
                }
                Command::RequestScheduledMessages {
                    chat_id,
                    generation,
                } => {
                    self.request_scheduled_messages(*chat_id, *generation);
                    return;
                }
                Command::RequestScheduledRemoval {
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                } => {
                    self.request_scheduled_removal(
                        *chat_id,
                        *message_id,
                        *list_generation,
                        *generation,
                    );
                    return;
                }
                Command::ConfirmScheduledRemoval {
                    chat_id,
                    message_id,
                    generation,
                    token,
                } => {
                    self.confirm_scheduled_removal(*chat_id, *message_id, *generation, *token);
                    return;
                }
                Command::RequestScheduledTimeEdit {
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                } => {
                    self.request_scheduled_time_edit(
                        *chat_id,
                        *message_id,
                        *list_generation,
                        *generation,
                    );
                    return;
                }
                Command::ConfirmScheduledTimeEdit {
                    chat_id,
                    message_id,
                    generation,
                    token,
                    new_send_date,
                } => {
                    self.confirm_scheduled_time_edit(
                        *chat_id,
                        *message_id,
                        *generation,
                        *token,
                        *new_send_date,
                    );
                    return;
                }
                _ => {}
            }
        }
        if let Command::Typing(command) = cmd {
            self.typing_command(command);
            return;
        }
        if matches!(&cmd, Command::SignOut | Command::Shutdown) {
            self.reset_typing();
        } else if cmd.requires_chat_scope() || cmd.invalidates_media_export() {
            self.stop_typing();
        }
        if matches!(
            &cmd,
            Command::OpenChat(_)
                | Command::Forum(_)
                | Command::Thread(_)
                | Command::SearchGlobalMessages { .. }
                | Command::OpenGlobalSearchResult { .. }
                | Command::Members(crate::members::MemberCommand::Browse { .. })
                | Command::GroupInfo(crate::group_info::Command::Browse { .. })
                | Command::ManageContact(crate::contact::ManageCommand::Review { .. })
                | Command::BlockUser(crate::blocked::BlockUserCommand::Review { .. })
        ) {
            self.clear_incoming_typing();
        }
        if cmd.invalidates_media_export()
            && !matches!(
                &cmd,
                Command::SearchGlobalMessages { .. }
                    | Command::OpenGlobalSearchResult { .. }
                    | Command::ClearSearch
                    | Command::OpenChat(_)
                    | Command::SearchChats { .. }
                    | Command::SearchPublicPeers { .. }
                    | Command::SearchMessages { .. }
                    // Stale competing media commands must retain the search
                    // owner so the native video/voice context guards reject.
                    | Command::VideoUpload(_)
                    | Command::AlbumUpload(_)
                    | Command::Voice(_)
                    // A stale read-only roster callback must hit its current
                    // independent search/visibility gate, not erase search first.
                    | Command::Members(_)
                    | Command::GroupInfo(_)
            )
        {
            self.interrupt_global_search();
        }
        if cmd.invalidates_media_export() {
            self.export_epoch = self.export_epoch.wrapping_add(1);
        }
        if cmd.invalidates_video_scope() {
            self.cancel_video_scope(
                "The conversation or action scope changed before video dispatch.",
            );
            self.cancel_album_scope(
                "The conversation or action scope changed before album dispatch.",
            );
            self.cancel_sticker_scope(
                "The conversation or action scope changed before sticker dispatch.",
            );
        }
        if let Command::AlbumUpload(command) = cmd {
            self.album_command(command);
            return;
        }
        if let Command::VideoUpload(command) = cmd {
            self.video_upload_command(command);
            return;
        }
        if let Command::Voice(intent) = cmd {
            self.voice_command(intent);
            return;
        }
        // A read-only member review must reject existing capture/upload,
        // not revoke it before checking the independent scope.
        if !matches!(
            &cmd,
            Command::Members(_)
                | Command::GroupInfo(_)
                | Command::RequestScheduledTimeEdit { .. }
                | Command::ConfirmScheduledTimeEdit { .. }
                | Command::RequestScheduledRemoval { .. }
                | Command::ConfirmScheduledRemoval { .. }
        ) && ((cmd.invalidates_media_export()
            && !matches!(
                &cmd,
                Command::Settings(crate::settings::SettingsCommand::SelfProfile { .. })
            ))
            || matches!(cmd, Command::PrepareMediaExport { .. }))
        {
            self.cancel_voice_scope("The conversation or action context changed.");
        }
        if let Command::PrepareMediaExport {
            ticket,
            chat_id,
            message_id,
            file_id,
        } = cmd
        {
            self.prepare_media_export(ticket, chat_id, message_id, file_id);
            return;
        }
        if self.account.signing_out() && !matches!(cmd, Command::Shutdown) {
            // These typed rejection paths are safe while signing out: their
            // ready-for-actions gate cannot submit a native request.
            match cmd {
                Command::PrivateDrafts(command) => self.local_draft_command(command),
                Command::Forum(crate::forum::ForumCommand::SendText {
                    key,
                    generation,
                    operation,
                    draft_revision,
                    text,
                }) => {
                    // Same typed settlement for a stale send intent during logout.
                    self.send_topic_text(key, generation, operation, draft_revision, text)
                }
                Command::Thread(crate::thread::ThreadCommand::SendText {
                    source,
                    key,
                    generation,
                    operation,
                    draft_revision,
                    text,
                }) => {
                    self.send_thread_text(source, key, generation, operation, draft_revision, text)
                }
                Command::DesktopNotifications {
                    generation,
                    enabled,
                } => {
                    self.events.push_back(Event::DesktopNotificationConfig {
                        generation,
                        enabled,
                        result: Err("An active Telegram session is required.".into()),
                    });
                }
                Command::Members(c) => self.member_command(c),
                Command::GroupInfo(c) => self.group_info_command(c),
                Command::ContactCard(c) => self.contact_card_command(c),
                Command::ManageContact(c) => self.contact_management_command(c),
                Command::BlockUser(c) => self.block_user_command(c),
                Command::RequestReactions {
                    chat_id,
                    message_id,
                } => self.request_reactions(chat_id, message_id),
                Command::SetReaction {
                    token,
                    chat_id,
                    message_id,
                    emoji,
                    operation,
                } => self.set_reaction(token, chat_id, message_id, emoji, operation),
                Command::CancelReactions { token } => self.cancel_reactions(token),
                Command::RequestTextDelivery {
                    chat_id,
                    generation,
                } => self.request_text_delivery(chat_id, generation),
                Command::SendTextWithOptions {
                    chat_id,
                    generation,
                    token,
                    text,
                    spans,
                    mode,
                } => self.send_text_with_options(chat_id, generation, token, text, spans, mode),
                Command::CancelTextDelivery {
                    chat_id,
                    generation,
                } => self.cancel_text_delivery(chat_id, generation),
                Command::RequestScheduledMessages {
                    chat_id,
                    generation,
                } => self.request_scheduled_messages(chat_id, generation),
                Command::RequestScheduledTimeEdit {
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                } => self.request_scheduled_time_edit(
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                ),
                Command::ConfirmScheduledTimeEdit {
                    chat_id,
                    message_id,
                    generation,
                    token,
                    new_send_date,
                } => self.confirm_scheduled_time_edit(
                    chat_id,
                    message_id,
                    generation,
                    token,
                    new_send_date,
                ),
                Command::CancelScheduledTimeEdit {
                    chat_id,
                    generation,
                } => self.cancel_scheduled_time_edit(chat_id, generation),
                Command::RequestScheduledRemoval {
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                } => {
                    self.request_scheduled_removal(chat_id, message_id, list_generation, generation)
                }
                Command::ConfirmScheduledRemoval {
                    chat_id,
                    message_id,
                    generation,
                    token,
                } => self.confirm_scheduled_removal(chat_id, message_id, generation, token),
                Command::DismissScheduledRemoval {
                    chat_id,
                    generation,
                } => self.dismiss_scheduled_removal(chat_id, generation),
                Command::RequestPollCreation {
                    chat_id,
                    generation,
                } => self.request_poll_creation(chat_id, generation),
                Command::CreatePoll {
                    chat_id,
                    generation,
                    token,
                    draft,
                } => self.create_poll(chat_id, generation, token, draft),
                Command::CancelPollCreation {
                    chat_id,
                    generation,
                } => self.cancel_poll_creation(chat_id, generation),
                Command::RequestPollStop {
                    chat_id,
                    message_id,
                    poll_id,
                    revision,
                    generation,
                } => self.request_poll_stop(chat_id, message_id, poll_id, revision, generation),
                Command::ConfirmPollStop {
                    chat_id,
                    message_id,
                    poll_id,
                    revision,
                    generation,
                    token,
                } => self
                    .confirm_poll_stop(chat_id, message_id, poll_id, revision, generation, token),
                Command::CancelPollStop {
                    chat_id,
                    generation,
                } => self.cancel_poll_stop(chat_id, generation),
                Command::SubmitPollVote {
                    chat_id,
                    message_id,
                    poll_id,
                    revision,
                    option_ids,
                } => self.submit_poll_vote(chat_id, message_id, poll_id, revision, option_ids),
                _ => self.fail("Wait for the current sign-out to finish."),
            }
            return;
        }
        if self.scoped_history_active() && cmd.requires_chat_scope() {
            // For reaction requests keep the keyed result contract. Their
            // native request gate rejects while the separate topic scope is active.
            match cmd {
                Command::Members(c) => self.member_command(c),
                Command::GroupInfo(c) => self.group_info_command(c),
                Command::ContactCard(c) => self.contact_card_command(c),
                Command::BlockUser(c) => self.block_user_command(c),
                Command::RequestReactions {
                    chat_id,
                    message_id,
                } => self.request_reactions(chat_id, message_id),
                Command::SetReaction {
                    token,
                    chat_id,
                    message_id,
                    emoji,
                    operation,
                } => self.set_reaction(token, chat_id, message_id, emoji, operation),
                Command::RequestTextDelivery {
                    chat_id,
                    generation,
                } => self.request_text_delivery(chat_id, generation),
                Command::SendTextWithOptions {
                    chat_id,
                    generation,
                    token,
                    text,
                    spans,
                    mode,
                } => self.send_text_with_options(chat_id, generation, token, text, spans, mode),
                Command::CancelTextDelivery {
                    chat_id,
                    generation,
                } => self.cancel_text_delivery(chat_id, generation),
                Command::RequestScheduledMessages {
                    chat_id,
                    generation,
                } => self.request_scheduled_messages(chat_id, generation),
                Command::RequestScheduledTimeEdit {
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                } => self.request_scheduled_time_edit(
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                ),
                Command::ConfirmScheduledTimeEdit {
                    chat_id,
                    message_id,
                    generation,
                    token,
                    new_send_date,
                } => self.confirm_scheduled_time_edit(
                    chat_id,
                    message_id,
                    generation,
                    token,
                    new_send_date,
                ),
                Command::CancelScheduledTimeEdit {
                    chat_id,
                    generation,
                } => self.cancel_scheduled_time_edit(chat_id, generation),
                Command::RequestScheduledRemoval {
                    chat_id,
                    message_id,
                    list_generation,
                    generation,
                } => {
                    self.request_scheduled_removal(chat_id, message_id, list_generation, generation)
                }
                Command::ConfirmScheduledRemoval {
                    chat_id,
                    message_id,
                    generation,
                    token,
                } => self.confirm_scheduled_removal(chat_id, message_id, generation, token),
                Command::DismissScheduledRemoval {
                    chat_id,
                    generation,
                } => self.dismiss_scheduled_removal(chat_id, generation),
                Command::RequestPollCreation {
                    chat_id,
                    generation,
                } => self.request_poll_creation(chat_id, generation),
                Command::CreatePoll {
                    chat_id,
                    generation,
                    token,
                    draft,
                } => self.create_poll(chat_id, generation, token, draft),
                Command::CancelPollCreation {
                    chat_id,
                    generation,
                } => self.cancel_poll_creation(chat_id, generation),
                Command::RequestPollStop {
                    chat_id,
                    message_id,
                    poll_id,
                    revision,
                    generation,
                } => self.request_poll_stop(chat_id, message_id, poll_id, revision, generation),
                Command::ConfirmPollStop {
                    chat_id,
                    message_id,
                    poll_id,
                    revision,
                    generation,
                    token,
                } => self
                    .confirm_poll_stop(chat_id, message_id, poll_id, revision, generation, token),
                Command::CancelPollStop {
                    chat_id,
                    generation,
                } => self.cancel_poll_stop(chat_id, generation),
                Command::SubmitPollVote {
                    chat_id,
                    message_id,
                    poll_id,
                    revision,
                    option_ids,
                } => self.submit_poll_vote(chat_id, message_id, poll_id, revision, option_ids),
                _ => self.fail("Return to the ordinary chat for this conversation action."),
            }
            return;
        }
        match cmd {
            Command::PrivateDrafts(command) => self.local_draft_command(command),
            Command::Typing(_) => unreachable!("typing is handled separately"),
            Command::Quote(_) => unreachable!("quote actor owns this command"),
            Command::StickerPicker(_) => unreachable!("sticker picker is handled separately"),
            Command::AlbumUpload(_) => unreachable!("album upload is handled separately"),
            Command::Sponsored(_) => unreachable!("sponsored messages are handled separately"),
            Command::VideoUpload(_) => unreachable!("video upload is handled separately"),
            Command::ReadReceipts(_) => unreachable!("viewport receipts handled separately"),
            Command::MessageReadDate(_) => unreachable!("message read date handled separately"),
            Command::BotKeyboard(_) => unreachable!("bot actions handled separately"),
            Command::FolderCreation(_) => unreachable!("folder creation actor owns command"),
            Command::GroupCreation(_) => unreachable!("group creation actor owns command"),
            Command::PollVoters(_) => unreachable!("poll voter actor owns this command"),
            Command::StaticLocation(_) => unreachable!("handled separately"),
            Command::CacheRemoval(_) => unreachable!("cache removal handled separately"),
            Command::ContentOpen(_) => unreachable!("content open handled separately"),
            Command::PrepareMediaExport { .. } => {
                unreachable!("media export is checked separately")
            }
            Command::DesktopNotifications {
                generation,
                enabled,
            } => {
                // Global desktop settings are independent of the selected topic.
                if self.auth == AuthStage::Ready && !self.account.signing_out() {
                    self.request(Request::DesktopNotifications { generation, enabled },json!({
                        "@type":"setOption","name":"notification_group_count_max",
                        "value":{"@type":"optionValueInteger","value":if enabled {"16"} else {"0"}}
                    }));
                } else {
                    self.events.push_back(Event::DesktopNotificationConfig {
                        generation,
                        enabled,
                        result: Err("An active Telegram session is required.".into()),
                    });
                }
            }
            Command::Forum(command) => self.forum_command(command),
            Command::Thread(command) => self.thread_command(command),
            Command::ManageContact(c) => self.contact_management_command(c),
            Command::Contacts(c) => self.contact_command(c),
            Command::Members(c) => self.member_command(c),
            Command::GroupInfo(c) => self.group_info_command(c),
            Command::ContactCard(c) => self.contact_card_command(c),
            Command::BlockUser(c) => self.block_user_command(c),
            Command::Settings(c) => {
                self.cancel_poll_creation_scope(
                    "Settings opened before poll creation was submitted.",
                );
                self.cancel_text_delivery_scope(
                    "Settings opened before text delivery was submitted.",
                );
                self.cancel_poll_stop_scope("Settings opened before poll stopping was submitted.");
                self.settings_command(c)
            }
            Command::EmailAddress(value) => self.email_address(value),
            Command::EmailCode(value) => self.email_code(value),
            Command::Register {
                generation,
                first_name,
                last_name,
                accept_terms,
                confirm_min_age,
                disable_notification,
            } => self.register(
                generation,
                first_name,
                last_name,
                accept_terms,
                confirm_min_age,
                disable_notification,
            ),
            Command::SignOut => self.sign_out(),
            Command::InspectChatOrganization {
                chat_id,
                list,
                generation,
            } => self.inspect_organization(chat_id, list, generation),
            Command::ChangeChatOrganization {
                chat_id,
                list,
                generation,
                action,
            } => self.change_organization(chat_id, list, generation, action),
            Command::OpenList(list) => self.open_list(list),
            Command::LoadList(list) => self.load_list(list),
            Command::SearchPublicPeers {
                generation,
                query,
                lease,
            } => {
                self.close_members_scope();
                self.close_group_info_scope();
                self.cancel_private_contact_scope();
                self.cancel_context_block_scope(
                    "The conversation search changed before the block was submitted.",
                );
                self.search_public_peers(generation, query, lease);
            }
            Command::SearchChats { generation, query } => {
                self.close_members_scope();
                self.close_group_info_scope();
                self.cancel_private_contact_scope();
                self.cancel_context_block_scope(
                    "The conversation search changed before the block was submitted.",
                );
                self.search_chats(generation, query);
            }
            Command::SearchMessages {
                generation,
                chat_id,
                filter,
                query,
                from_message_id,
            } if !self.scoped_history_active() => {
                self.close_members_scope();
                self.close_group_info_scope();
                self.cancel_private_contact_scope();
                self.cancel_context_block_scope(
                    "The conversation search changed before the block was submitted.",
                );
                self.search_messages(generation, chat_id, filter, query, from_message_id)
            }
            Command::SearchGlobalMessages {
                generation,
                query,
                offset,
                dates,
            } => {
                self.cancel_private_contact_scope();
                self.cancel_context_block_scope(
                    "The conversation search changed before the block was submitted.",
                );
                self.search_global_messages(generation, query, offset, dates);
            }
            Command::OpenGlobalSearchResult {
                generation,
                chat_id,
                message_id,
                destination,
            } => self.open_global_result(generation, chat_id, message_id, destination),
            Command::ClearSearch => self.clear_search(),
            Command::OpenSearchMessage {
                generation,
                chat_id,
                message_id,
            } if !self.scoped_history_active() => {
                self.open_result_message(generation, chat_id, message_id)
            }
            Command::RequestQr if self.auth == AuthStage::PhoneNumber => {
                self.submit_auth(json!({"@type":"requestQrCodeAuthentication","other_user_ids":[]}))
            }
            Command::Phone(value)
                if self.auth == AuthStage::PhoneNumber && !value.trim().is_empty() =>
            {
                self.submit_auth(
                    json!({"@type":"setAuthenticationPhoneNumber","phone_number":value.trim()}),
                )
            }
            Command::Code(value) if self.auth == AuthStage::Code && !value.trim().is_empty() => {
                self.submit_auth(json!({"@type":"checkAuthenticationCode","code":value.trim()}))
            }
            Command::Password(value)
                if matches!(self.auth, AuthStage::Password { .. }) && !value.is_empty() =>
            {
                self.submit_auth(json!({"@type":"checkAuthenticationPassword","password":value}))
            }
            Command::RefreshChats if self.auth == AuthStage::Ready => self.load(),
            Command::OpenChat(i) if self.auth == AuthStage::Ready && i != 0 => {
                self.open_chat(i, None)
            }
            Command::LoadOlder {
                chat_id,
                from_message_id,
            } => {
                if self.auth != AuthStage::Ready
                    || self.view.chat != chat_id
                    || from_message_id <= 0
                {
                    self.events.push_back(Event::HistoryFailed {
                        chat_id,
                        reason: "This history is no longer active.".into(),
                    })
                } else if !self.view.fetching {
                    if self.view.has_more {
                        self.history(from_message_id, false)
                    } else {
                        self.events.push_back(self.view.event())
                    }
                }
            }
            Command::SendText { chat_id, text } => self.send_text(chat_id, text, Vec::new(), None),
            Command::SendFormattedText {
                chat_id,
                text,
                spans,
            } => self.send_text(chat_id, text, spans, None),
            Command::RequestTextDelivery {
                chat_id,
                generation,
            } => self.request_text_delivery(chat_id, generation),
            Command::SendTextWithOptions {
                chat_id,
                generation,
                token,
                text,
                spans,
                mode,
            } => self.send_text_with_options(chat_id, generation, token, text, spans, mode),
            Command::CancelTextDelivery {
                chat_id,
                generation,
            } => self.cancel_text_delivery(chat_id, generation),
            Command::RequestScheduledMessages {
                chat_id,
                generation,
            } => self.request_scheduled_messages(chat_id, generation),
            Command::RequestScheduledTimeEdit {
                chat_id,
                message_id,
                list_generation,
                generation,
            } => self.request_scheduled_time_edit(chat_id, message_id, list_generation, generation),
            Command::ConfirmScheduledTimeEdit {
                chat_id,
                message_id,
                generation,
                token,
                new_send_date,
            } => self.confirm_scheduled_time_edit(
                chat_id,
                message_id,
                generation,
                token,
                new_send_date,
            ),
            Command::CancelScheduledTimeEdit {
                chat_id,
                generation,
            } => self.cancel_scheduled_time_edit(chat_id, generation),
            Command::RequestScheduledRemoval {
                chat_id,
                message_id,
                list_generation,
                generation,
            } => self.request_scheduled_removal(chat_id, message_id, list_generation, generation),
            Command::ConfirmScheduledRemoval {
                chat_id,
                message_id,
                generation,
                token,
            } => self.confirm_scheduled_removal(chat_id, message_id, generation, token),
            Command::DismissScheduledRemoval {
                chat_id,
                generation,
            } => self.dismiss_scheduled_removal(chat_id, generation),
            Command::RequestPollCreation {
                chat_id,
                generation,
            } => self.request_poll_creation(chat_id, generation),
            Command::CreatePoll {
                chat_id,
                generation,
                token,
                draft,
            } => self.create_poll(chat_id, generation, token, draft),
            Command::CancelPollCreation {
                chat_id,
                generation,
            } => self.cancel_poll_creation(chat_id, generation),
            Command::RequestPollStop {
                chat_id,
                message_id,
                poll_id,
                revision,
                generation,
            } => self.request_poll_stop(chat_id, message_id, poll_id, revision, generation),
            Command::ConfirmPollStop {
                chat_id,
                message_id,
                poll_id,
                revision,
                generation,
                token,
            } => self.confirm_poll_stop(chat_id, message_id, poll_id, revision, generation, token),
            Command::CancelPollStop {
                chat_id,
                generation,
            } => self.cancel_poll_stop(chat_id, generation),
            Command::SubmitPollVote {
                chat_id,
                message_id,
                poll_id,
                revision,
                option_ids,
            } => self.submit_poll_vote(chat_id, message_id, poll_id, revision, option_ids),
            Command::RequestReactions {
                chat_id,
                message_id,
            } => self.request_reactions(chat_id, message_id),
            Command::SetReaction {
                token,
                chat_id,
                message_id,
                emoji,
                operation,
            } => self.set_reaction(token, chat_id, message_id, emoji, operation),
            Command::CancelReactions { token } => self.cancel_reactions(token),
            Command::BeginForward {
                chat_id,
                message_id,
            } => self.begin_forward(chat_id, message_id),
            Command::ChooseForwardTarget {
                token,
                target_chat_id,
                origin,
            } => self.choose_forward_target(token, target_chat_id, origin),
            Command::ConfirmForward {
                token,
                target_chat_id,
            } => self.confirm_forward(token, target_chat_id),
            Command::CancelForward { token } => self.cancel_forward(token),
            Command::SendPhoto {
                chat_id,
                attachment,
                caption,
            } => self.send_photo(chat_id, attachment, caption),
            Command::SendDocument {
                chat_id,
                attachment,
                caption,
            } => self.send_document(chat_id, attachment, caption),
            Command::DownloadMedia {
                chat_id,
                message_id,
                file_id,
                generation,
            } => self.media_command(chat_id, message_id, file_id, generation, false),
            Command::CancelMediaDownload {
                chat_id,
                message_id,
                file_id,
                generation,
            } => self.media_command(chat_id, message_id, file_id, generation, true),
            Command::SelectMessage {
                chat_id,
                message_id,
            } => self.actions(chat_id, message_id, Intent::Read),
            Command::ReplyText {
                chat_id,
                message_id,
                text,
            } => self.actions(chat_id, message_id, Intent::Reply(text, Vec::new())),
            Command::ReplyFormattedText {
                chat_id,
                message_id,
                text,
                spans,
            } => self.actions(chat_id, message_id, Intent::Reply(text, spans)),
            Command::DeleteMessage {
                chat_id,
                message_id,
                revoke,
            } => self.actions(chat_id, message_id, Intent::Delete { revoke }),
            Command::Shutdown => {}
            _ => self.fail("This operation is unavailable in the current authorization state."),
        }
    }
    fn submit_auth(&mut self, v: Value) {
        if self
            .pending
            .values()
            .any(|r| matches!(r, Request::Credential))
        {
            self.fail("A sign-in request is already pending.");
            return;
        }
        self.request(Request::Credential, v)
    }
    fn authorization(&mut self, v: &Value) {
        let stage = match kind(v) {
            "authorizationStateWaitTdlibParameters" => {
                if !self.pending.values().any(|r| matches!(r, Request::Params)) {
                    let d = &self.options.data_dir;
                    self.request(Request::Params,json!({"@type":"setTdlibParameters","api_id":self.options.api_id,"api_hash":self.options.api_hash,"use_test_dc":self.options.dc == crate::DcMode::Test,"database_directory":d.join("database"),"files_directory":d.join("files"),"database_encryption_key":self.database_key.base64(),"use_file_database":true,"use_chat_info_database":true,"use_message_database":true,"use_secret_chats":false,"system_language_code":"en","device_model":"Desktop","system_version":std::env::consts::OS,"application_version":env!("CARGO_PKG_VERSION")}))
                }
                AuthStage::Connecting
            }
            "authorizationStateWaitPhoneNumber" => AuthStage::PhoneNumber,
            "authorizationStateWaitEmailAddress" => AuthStage::EmailAddress,
            "authorizationStateWaitEmailCode"
                if kind(&v["code_info"]) == "emailAddressAuthenticationCodeInfo" =>
            {
                AuthStage::EmailCode {
                    pattern: string(&v["code_info"]["email_address_pattern"]),
                    length: i32::try_from(number(&v["code_info"]["length"])).unwrap_or(0),
                }
            }
            "authorizationStateWaitRegistration" => self.registration_stage(v),

            "authorizationStateWaitCode" => AuthStage::Code,
            "authorizationStateWaitPassword" => AuthStage::Password {
                hint: string(&v["password_hint"]),
            },
            "authorizationStateWaitOtherDeviceConfirmation" => AuthStage::OtherDevice {
                link: string(&v["link"]),
            },
            "authorizationStateReady" if self.drafts.blocked => AuthStage::Unsupported(
                "Telegram account identity changed. Close and reconnect.".into(),
            ),
            "authorizationStateReady" => AuthStage::Ready,
            "authorizationStateClosed" => {
                self.finished_close();
                return;
            }
            "authorizationStateLoggingOut" => {
                self.observe_logout();
                AuthStage::SigningOut
            }
            "authorizationStateClosing" => {
                if self.account.signing_out() {
                    AuthStage::SigningOut
                } else {
                    AuthStage::Connecting
                }
            }
            s => AuthStage::Unsupported(s.to_owned()),
        };
        self.transition_authorization(stage);
    }
    fn transition_authorization(&mut self, stage: AuthStage) {
        if self.auth != stage {
            self.export_epoch = self.export_epoch.wrapping_add(1);
            let ready = stage == AuthStage::Ready;
            if !ready {
                self.cancel_global_search();
                self.cancel_peer_ads();
                self.reset_read_receipts(self.auth == AuthStage::Ready);
                self.close_cloud_draft(None);
                self.cancel_cloud_queue_scope();
                self.close_read_date();
                self.close_bot_action();
                self.close_members_scope();
                self.close_group_info_session();
                self.cancel_voice_scope("Authorization changed.");
                self.finish_contact_management_session();
                self.finish_context_block_session();
                if self.auth == AuthStage::Ready {
                    self.finish_sponsored_session();
                    self.access.observe_person_own(0);
                }
                self.reset_typing();
                self.contacts.close();
                self.forum.close();
                self.thread.close();
                self.cancel_obsolete_scoped_checks();
                self.close_settings();
                self.invalidate_organization();
                self.cancel_forward_scope("Authorization changed.");
                self.cancel_reaction_scope("Authorization changed.");
                self.cancel_poll_preflight("Authorization changed before voting.");
                self.cancel_poll_creation_scope("Authorization changed before creating the poll.");
                self.cancel_video_scope("Authorization changed before video dispatch.");
                self.cancel_album_scope("Authorization changed before album dispatch.");
                self.cancel_sticker_scope("Authorization changed before sticker dispatch.");
                self.cancel_text_delivery_scope(
                    "Authorization changed before submitting the text.",
                );
                self.cancel_text_edit_scope("Authorization changed before editing the text.");
            }
            self.auth = stage.clone();
            self.events.push_back(Event::Auth(stage));
            if ready {
                self.typing_ready();
                self.open_local_drafts();
                self.load()
            }
        }
    }
    fn clear_closed_session(&mut self) {
        self.close_folder_creation_session();
        self.close_group_creation_session();
        self.close_member_add_session();
        self.close_profile_photos_session();
        self.close_cloud_draft(None);
        self.close_cloud_queue_session();
        self.close_chat_notifications();
        self.finish_poll_voters("Telegram session closed.");
        self.end_cache(crate::media::cache_removal::Status::Unavailable);
        self.finish_sponsored_session();
        self.reset_read_receipts(true);
        self.close_read_date();
        self.finish_bot_session();
        self.close_members_scope();
        self.close_group_info_session();
        self.voice_closed();
        self.finish_contact_management_session();
        self.finish_context_block_session();
        self.reset_typing();
        self.close_settings();
        self.release_closed_profile_photo();
        self.release_closed_global_privacy();
        self.finish_forwarding_session();
        self.finish_reaction_session();
        self.finish_scoped_send_session();
        self.finish_poll_session();
        self.finish_poll_creation_session();
        self.finish_contact_card_session();
        self.finish_location_session();
        self.finish_video_session();
        self.finish_album_session();
        self.finish_sticker_session();
        self.finish_text_delivery_session();
        self.finish_text_edit_session();
        self.contacts.close();
        let mut unknown: HashSet<i64> = self.sends.keys().map(|(i, _)| *i).collect();
        unknown.extend(self.pending.values().filter_map(|q| {
            if let Request::Send(i) = q {
                Some(*i)
            } else {
                None
            }
        }));
        for chat in unknown {
            self.outcome(
                chat,
                Err("The session closed before Telegram confirmed delivery.".into()),
            );
        }
        self.sends.clear();
        self.early_outcomes.clear();
        // Staged uploads can be dropped now that TDLib has actually closed.
        self.jobs = Default::default();
        self.pending.clear();
        for mut request in self.requests.drain(..) {
            crate::transport::redact_auth_request(&mut request);
        }
        self.view = View::new(0, self.view.generation + 1);
        self.clear_search();
        self.chats.clear();
        self.names.clear();
        self.access = Default::default();
        self.lists = Default::default();
        self.organization = Default::default();
        self.forum = Default::default();
        self.thread = Default::default();
        self.chats_dirty = false;
    }
    fn message(&self, v: &Value) -> Option<Message> {
        let id = number(&v["id"]);
        let chat_id = number(&v["chat_id"]);
        if id == 0
            || chat_id == 0
            || kind(v) != "message"
            || !v["sending_state"].is_null()
            || crate::sponsored::is_sponsored_id(id)
            || !v["scheduling_state"].is_null()
        {
            return None;
        }
        let (text, is_text) = content(&v["content"]);
        let s = &v["sender_id"];
        let sender = match kind(s) {
            "messageSenderUser" => {
                let id = number(&s["user_id"]);
                self.names
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| "Telegram user".into())
            }
            "messageSenderChat" => {
                let id = number(&s["chat_id"]);
                self.chats
                    .get(&id)
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| "Chat".into())
            }
            _ => "Unknown sender".into(),
        };
        let projected = self.media_snapshot(v);
        let album =
            crate::received_album::AlbumMembership::from_message(v, projected.media.as_ref());
        let mut projected_message = Message {
            id,
            chat_id,
            timestamp: number(&v["date"]),
            outgoing: v["is_outgoing"] == true,
            sender,
            text,
            is_text,
            formatting: if is_text {
                parse(&v["content"]["text"])
            } else {
                TextFormatting::Plain
            },
            media: projected.media,
            static_location: if self.access.reviewed_basic_readable(chat_id)
                && self.view.chat == chat_id
                && !self.scoped_history_active()
            {
                crate::location::Received::from_message(v)
            } else {
                None
            },
            local_media: projected.local,
            contact_card: if self.view.chat == chat_id
                && !self.scoped_history_active()
                && self.access.reviewed_basic_readable(chat_id)
            {
                crate::contact_card::Received::from_message(v)
            } else {
                None
            },
            album,
            reactions: reactions::ReactionSnapshot::from_message(v).map(|r| r.visible),
            poll: self.read_only_poll(v),
            bot_keyboard: None,
            channel_post: v["is_channel_post"] == true,
            comment_count: if v["is_channel_post"] == true {
                thread_state::comment_count(&v["interaction_info"])
            } else {
                None
            },
            reply_to_id: (kind(&v["reply_to"]) == "messageReplyToMessage"
                && number(&v["reply_to"]["chat_id"]) == chat_id)
                .then(|| number(&v["reply_to"]["message_id"]))
                .filter(|id| *id > 0),
        };
        if let Some(reason) = projected.unavailable_reason {
            restrict_projected_media(&mut projected_message, reason);
        }
        Some(projected_message)
    }
    fn live(&mut self, v: &Value) {
        // Native scheduled entries belong exclusively to the scheduled
        // queue; only their eventual actual ordinary delivery enters history.
        if crate::sponsored::is_sponsored_id(number(&v["id"])) {
            return;
        }
        if !v["scheduling_state"].is_null() {
            self.observe_schedule_edit_message(v);
            return;
        }
        self.forum_live(v);
        self.thread_live(v);
        let source_chat = number(&v["chat_id"]);
        let source_id = number(&v["id"]);
        let restriction = crate::media::unavailable_message_reason(v);
        // A newer restricted native snapshot supersedes a previously shown
        // global preview, even outside the selected ordinary transcript.
        if self.search.global_active()
            && (!Self::global_stored_message(v)
                || v["can_be_saved"] != true
                || !v.get("restriction_info").is_some_and(Value::is_null))
        {
            self.global_result_changed(source_chat, source_id);
        }
        if restriction.is_some() {
            self.organization.restrict_latest(source_chat, source_id);
        }
        if restriction.is_some() || v["can_be_saved"] == false {
            self.revoke_message_download(source_chat, source_id, None);
        }
        if restriction.is_none() {
            self.observe_message_reactions(v);
        }
        if let Some(mut m) = self.message(v)
            && m.chat_id == self.view.chat
            && (!self.view.anchored || self.view.rows.contains_key(&m.id))
        {
            self.invalidate_forward_source(m.chat_id, Some(m.id));
            self.invalidate_reaction_picker(Some(m.chat_id), Some(m.id));
            let mut context = ActionContext::from_message(v);
            let restriction = context.unavailable_reason.or_else(|| {
                self.view
                    .contexts
                    .get(&m.id)
                    .and_then(|old| old.unavailable_reason)
            });
            if let Some(reason) = restriction {
                context.restrict_lifetime(reason);
            }
            self.view.contexts.insert(m.id, context);
            if let Some(reason) = restriction {
                restrict_projected_media(&mut m, reason);
                self.revoke_message_download(m.chat_id, m.id, None);
            } else {
                m.poll = self.install_message_poll(
                    m.chat_id,
                    m.id,
                    polls::Snapshot::from_message(v),
                    false,
                );
                let keep = m
                    .media
                    .as_ref()
                    .filter(|a| a.can_save())
                    .map(|a| a.file().id);
                self.revoke_message_download(m.chat_id, m.id, keep);
            }
            if self.view.opened_content.contains(&m.id)
                && let Some(media) = &mut m.media
            {
                media.mark_content_opened();
            }
            if let Some(previous) = self.view.rows.get(&m.id).and_then(|row| row.album.as_ref()) {
                let mut member = previous.clone();
                member.retain_conservative(m.album.as_ref());
                m.album = Some(member);
            }
            self.project_bot_keyboard(&mut m);
            self.view.rows.insert(m.id, m.clone());
            self.events.push_back(Event::Message(m));
        }
        self.thread_revalidate_source();
    }
    fn outcome(&mut self, i: i64, outcome: Result<(), String>) {
        self.events.push_back(match outcome {
            Ok(()) => Event::Sent { chat_id: i },
            Err(reason) => Event::SendFailed { chat_id: i, reason },
        })
    }
    fn delivery(
        &mut self,
        i: i64,
        old: i64,
        outcome: Result<(), String>,
        native_forward_event: bool,
    ) {
        if native_forward_event && self.forward_delivery(i, old, outcome.clone()) {
            return;
        }
        if self.sends.remove(&(i, old)).is_some() {
            self.jobs.upload_terminal(i);
            self.outcome(i, outcome)
        } else if self
            .pending
            .values()
            .any(|q| matches!(q,Request::Send(chat) if *chat==i))
        {
            if self.early_outcomes.len() >= 128 {
                self.early_outcomes.pop_front();
            }
            self.early_outcomes.push_back((i, old, outcome))
        }
    }
    fn reply(&mut self, q: Request, v: &Value) {
        let failed = kind(v) == "error";
        match q {
            Request::AdvancedTextClock {
                key,
                epoch,
                started,
                final_check,
            } => self.text_clock_reply(key, epoch, started, final_check, v),
            Request::QuoteRead(key, step) => self.quote_read(key, step, v),
            Request::AdvancedTextChat(key) => self.advanced_text_chat(key, v),
            Request::AdvancedTextTarget(key) => self.advanced_text_target(key, v),
            Request::AdvancedTextPrivate(key) => self.advanced_text_private(key, v),
            Request::AdvancedTextSend(key) => self.advanced_text_sent(key, v),
            Request::AdvancedScheduledList(key) => self.scheduled_messages_reply(key, v),
            Request::ScheduleMutation(key, step) => self.schedule_edit_reply(key, step, v),
            Request::TextEdit(key, step) => self.text_edit_reply(key, step, v),
            Request::VoiceCheck(k, step) => self.voice_check_reply(k, step, v),
            Request::VoiceSend(k) => self.voice_send_reply(k, v),
            Request::TypingAction(owner) => self.typing_result(owner, v),
            Request::ViewportReceipt(native) => self.receipt_reply(native, v),
            Request::MessageReadDate(op) => self.read_date_reply(op, v),
            Request::BotKeyboard(op) => self.bot_reply(op, v),
            Request::ContentOpened(proof) => self.content_open_reply(proof, v),
            Request::StaticLocation(token, s) => self.location_reply(token, s, v),
            Request::CacheRemoval(r, step) => self.cache_reply(r, step, v),
            Request::MediaExport(grant) => self.media_export_reply(grant, v),
            Request::PollCreationLimit { key, epoch } => self.poll_creation_limit(key, epoch, v),
            Request::PollCreationChat(key) => self.poll_creation_chat(key, v),
            Request::PollCreationTarget(key) => self.poll_creation_target(key, v),
            Request::PollCreationPrivate(key) => self.poll_creation_private(key, v),
            Request::PollCreationSend(key) => self.poll_creation_sent(key, v),
            Request::AlbumCheck(key, step) => self.album_check_reply(key, step, v),
            Request::AlbumSend(key) => self.album_send_reply(key, v),
            Request::StickerCheck(key, step, serial) => {
                self.sticker_check_reply(key, step, serial, v)
            }
            Request::StickerSend(key, token) => self.sticker_send_reply(key, token, v),
            Request::VideoUploadCheck(key, step) => self.video_check_reply(key, step, v),
            Request::ContactCard(token, step) => self.contact_card_reply(token, step, v),
            Request::VideoUploadSend(key) => self.video_upload_reply(key, v),
            Request::DesktopNotifications {
                generation,
                enabled,
            } => {
                let result = if kind(v) == "ok" {
                    Ok(())
                } else {
                    Err("TDLib could not configure desktop notification groups.".into())
                };
                self.events.push_back(Event::DesktopNotificationConfig {
                    generation,
                    enabled,
                    result,
                });
            }
            Request::PollStopBeginMessage(key) => self.poll_stop_begin_message(key, v),
            Request::PollStopBeginProperties(key) => self.poll_stop_begin_properties(key, v),
            Request::PollStopConfirmMessage(key) => self.poll_stop_confirm_message(key, v),
            Request::PollStopConfirmProperties(key) => self.poll_stop_confirm_properties(key, v),
            Request::PollStopSend(key) => self.poll_stop_reply(key, v),
            Request::PollStopRefresh { key, target } => self.poll_stop_refresh(key, target, v),
            Request::FolderCreate(op) => self.folder_creation_reply(op, v),
            Request::GroupCreate(op) => self.group_creation_reply(op, v),
            Request::MemberAdd(op) => self.member_add_reply(op, v),
            Request::ProfilePhoto(op) => self.profile_photo_reply(op, v),
            Request::CloudDraft(op) => self.cloud_draft_reply(op, v),
            Request::CloudQueue(op) => self.cloud_queue_reply(op, v),
            Request::PollVoters(op) => self.poll_voters_reply(op, v),
            Request::PollCheck(vote) => self.poll_check(vote, v),
            Request::PollSend(vote) => self.poll_vote_reply(vote, v),
            Request::PollRefresh { vote, target } => self.poll_refresh_reply(vote, target, v),
            Request::ForumVerify(request) => self.forum_verify_reply(request, v),
            Request::ForumTopics { directory, cursor } => {
                self.forum_topics_reply(directory, cursor, v)
            }
            Request::ForumHistory(request) => self.forum_history_reply(request, v),
            Request::ScopedSendCheck(token, step) => self.scoped_send_check(token, step, v),
            Request::ScopedSend(token) => self.scoped_send_reply(token, v),
            Request::ThreadCheck(key, step) => self.thread_check(key, step, v),
            Request::ThreadHistory(page) => self.thread_history_reply(page, v),
            Request::ReactionCheck {
                token,
                serial,
                step,
            } => self.reaction_checked(token, serial, step, v),
            Request::ReactionMutation(m) => self.reaction_reply(m, v),
            Request::ReactionRefresh { mutation, revision } => {
                self.reaction_refresh(mutation, revision, v)
            }
            Request::OrganizationQuery(target) => self.organization_query_reply(target, v),
            Request::ChatNotification(op) => self.chat_notification_reply(op, v),
            Request::OrganizationVerify(target) => self.organization_verify_reply(target, v),
            Request::OrganizationChange { target, action } => {
                self.organization_change_reply(target, action, v)
            }
            Request::OrganizationRefresh {
                target,
                action,
                revision,
            } => self.organization_refresh_reply(target, action, revision, v),

            Request::ForwardCheck {
                token,
                serial,
                phase,
            } => self.forward_check(token, serial, phase, v),
            Request::ForwardSend(receipt) => self.forward_reply(receipt, v),
            Request::MediaTransfer { target, cancel } => self.media_reply(target, cancel, v),
            Request::MediaCancelStatus { target, version } => {
                self.media_cancel_status(target, version, v)
            }
            Request::Properties {
                i,
                id,
                g,
                intent,
                selection,
            } => self.properties(i, id, g, selection, intent, v),
            Request::Mutation { i, id, action } => self.mutated(i, id, action, v),
            Request::PrivateRights(user, g) => {
                if self.view.generation == g {
                    self.access.private_verdict(user, v);
                    self.poll_creation_rights_changed();
                    self.video_rights_changed();
                    self.album_rights_changed();
                    self.text_delivery_rights_changed();
                    self.recheck_poll_scope();
                    self.chats_dirty = true
                }
            }
            Request::ListLoad { list, epoch } => self.list_reply(list, epoch, v),
            Request::SearchChats { generation, source } => {
                self.chat_search_reply(generation, source, v)
            }
            Request::SponsoredPeerList { generation } => self.peer_ads_reply(generation, v),
            Request::SponsoredPeerChat { generation, chat } => {
                self.peer_ads_chat_reply(generation, chat, v)
            }
            Request::SponsoredPeerView(_) => {}
            Request::SponsoredPeerReview(target) => self.peer_ads_review_reply(target, v),
            Request::SponsoredPeerOpen(target) => self.peer_ads_open_reply(target, v),
            Request::SearchChatDetails { generation, id } => {
                self.search_chat_details(generation, id, v)
            }
            Request::DateJump {
                generation,
                chat,
                cutoff,
            } => self.date_jump_reply(generation, chat, cutoff, v),
            Request::SearchMessages {
                generation,
                chat,
                filter,
            } => self.message_search_reply(generation, chat, filter, v),
            Request::GlobalMessageSearch { generation } => {
                self.global_message_search_reply(generation, v)
            }
            Request::GlobalSearchChat { generation, id } => {
                self.global_search_chat_reply(generation, id, v)
            }
            Request::Open(chat_id, g) => {
                self.receipt_opened(chat_id, g, kind(v) == "ok");
                if failed && self.view.chat == chat_id && self.view.generation == g {
                    self.fail(error(v))
                } else if kind(v) == "ok" {
                    self.sponsored_opened(chat_id, g);
                }
            }
            Request::SponsoredFetch(scope) => self.sponsored_fetch_reply(scope, v),
            Request::SponsoredView(target, permit) => self.sponsored_view_reply(target, permit),
            Request::SponsoredClick(target, serial, _, _) => {
                self.sponsored_click_reply(target, serial)
            }
            Request::History { i, g, from, anchor } => {
                if (i, g) != (self.view.chat, self.view.generation) {
                    return;
                }
                self.view.fetching = false;
                self.sponsored_latest_history(i, g, from, anchor, v);
                if failed || kind(v) != "messages" {
                    self.events.push_back(Event::HistoryFailed {
                        chat_id: i,
                        reason: if failed {
                            error(v)
                        } else {
                            "Unexpected TDLib history response.".into()
                        },
                    });
                } else {
                    let mut advanced = false;
                    let exact_global_anchor = anchor && self.view.global_anchor == Some(from);
                    let mut returned_global_anchor = false;
                    let exact_date_anchor = self
                        .view
                        .date_anchor
                        .filter(|a| anchor && a.message_id == from);
                    let mut returned_date_anchor = false;
                    for raw in list(&v["messages"]) {
                        if let Some(expected) = exact_date_anchor {
                            returned_date_anchor |=
                                search::native_date_anchor(raw, i, expected.timestamp)
                                    == Some(expected);
                        }
                        let id = number(&raw["id"]);
                        if number(&raw["chat_id"]) != i
                            || id == 0
                            || (self.view.global_anchor.is_some()
                                && (!raw.get("topic_id").is_some_and(Value::is_null)
                                    || !Self::global_stored_message(raw)))
                            || !anchor && from != 0 && id >= from
                        {
                            continue;
                        }
                        if self.view.deletes.contains(&id) {
                            continue;
                        }
                        if let Some(mut m) = self.message(raw) {
                            let mut context = ActionContext::from_message(raw);
                            let restriction = context
                                .unavailable_reason
                                .or_else(|| {
                                    self.view
                                        .contexts
                                        .get(&id)
                                        .and_then(|c| c.unavailable_reason)
                                })
                                .or_else(|| {
                                    self.view
                                        .edits
                                        .get(&id)
                                        .and_then(|(_, _, _, media, _)| media.unavailable_reason)
                                });
                            if exact_global_anchor
                                && id == from
                                && restriction.is_none()
                                && context.ordinary_topic
                                && !context.ephemeral
                                && context.ordinary_media_lifetime
                            {
                                returned_global_anchor = true;
                            }
                            if let Some(reason) = restriction {
                                context.restrict_lifetime(reason);
                                self.organization.restrict_latest(i, id);
                                restrict_projected_media(&mut m, reason);
                                if let Some(c) = self.view.contexts.get_mut(&id) {
                                    c.restrict_lifetime(reason);
                                }
                                if let Some(row) = self.view.rows.get_mut(&id) {
                                    restrict_projected_media(row, reason);
                                }
                                self.revoke_message_download(i, id, None);
                            } else if let Some((text, is_text, edit_source, media, formatting)) =
                                self.view.edits.get(&id)
                            {
                                context.quote_source = None;
                                context.edit_source = edit_source.clone();
                                context.forwardable_text &= *is_text;
                                context.reaction_candidate &= *is_text || media.media.is_some();
                                // A raw older history reply cannot prove the exact
                                // formatting/identity of a newer edited message.
                                context.reaction_identity = None;
                                context.quote_source = None;
                                context.read_date_source = None;
                                m.static_location = None;
                                m.text = text.clone();
                                m.contact_card = None;
                                m.is_text = *is_text;
                                m.formatting = formatting.clone();
                                if let Some(member) = &mut m.album {
                                    member.restrict();
                                }
                                m.media = if context.ephemeral {
                                    None
                                } else {
                                    media.media.clone()
                                };
                                m.local_media = if context.ephemeral {
                                    None
                                } else {
                                    media.local.clone()
                                };
                                if !context.can_save || !self.access.permits_media_download(i) {
                                    if let Some(a) = &mut m.media {
                                        a.restrict_saving();
                                    }
                                    m.local_media = None;
                                }
                            }
                            if !context.reaction_candidate {
                                context.reactions = None;
                            } else if let Some(snapshot) = self.view.reaction_edits.get(&id) {
                                context.reactions = snapshot.clone();
                            } else if self.view.reaction_edits_overflow {
                                context.reactions = None;
                            }
                            m.reactions = context.reactions.as_ref().map(|r| r.visible.clone());
                            if restriction.is_none() && m.channel_post {
                                if let Some(count) = self.view.comment_edits.get(&id) {
                                    m.comment_count = *count;
                                } else if self.view.comment_edits_overflow {
                                    m.comment_count = None;
                                }
                            }
                            self.apply_recent_file(&mut m);
                            if self.view.opened_content.contains(&id)
                                && let Some(media) = &mut m.media
                            {
                                media.mark_content_opened();
                            }
                            let inserted = !self.view.rows.contains_key(&id);
                            if self.view.bot_edits.contains(&id) || self.view.bot_edits_overflow {
                                context.bot_source = None;
                            }
                            self.view.contexts.entry(id).or_insert(context);
                            if inserted {
                                self.project_bot_keyboard(&mut m);
                            }
                            if inserted && restriction.is_none() {
                                m.poll = if self.view.poll_updates.contains(&id) {
                                    self.committed_view_poll(i, id)
                                } else if self.view.poll_updates_overflow {
                                    None
                                } else {
                                    self.install_message_poll(
                                        i,
                                        id,
                                        polls::Snapshot::from_message(raw),
                                        false,
                                    )
                                };
                            }
                            if let Some(member) = self
                                .view
                                .rows
                                .get_mut(&id)
                                .and_then(|row| row.album.as_mut())
                            {
                                member.retain_conservative(m.album.as_ref());
                            }
                            self.view.rows.entry(id).or_insert(m);
                            if inserted {
                                let snapshot = self
                                    .view
                                    .contexts
                                    .get(&id)
                                    .and_then(|c| c.reactions.clone());
                                self.observe_history_reactions(i, id, snapshot.as_ref());
                            }
                            advanced = true;
                        }
                    }
                    // A short page is not an end marker. Empty/no older ID is.
                    self.view.has_more = advanced;
                    self.events.push_back(self.view.event());
                    let anchor_reached = if exact_global_anchor {
                        self.view.global_anchor_verified = returned_global_anchor
                            && self.view.rows.contains_key(&from)
                            && self.view.contexts.get(&from).is_some_and(|c| {
                                c.ordinary_topic && !c.ephemeral && c.ordinary_media_lifetime
                            });
                        self.view.global_anchor_verified
                    } else if let Some(expected) = exact_date_anchor {
                        returned_date_anchor
                            && self
                                .view
                                .rows
                                .get(&from)
                                .is_some_and(|m| m.timestamp == i64::from(expected.timestamp))
                            && self.view.contexts.get(&from).is_some_and(|c| {
                                c.ordinary_topic && !c.ephemeral && c.ordinary_media_lifetime
                            })
                    } else {
                        self.view.rows.contains_key(&from)
                    };
                    if !anchor || anchor_reached {
                        self.events.push_back(Event::HistorySettled {
                            chat_id: i,
                            from_message_id: from,
                        });
                    }
                    if anchor {
                        if anchor_reached {
                            self.events.push_back(Event::MessageAnchor {
                                chat_id: i,
                                message_id: from,
                            })
                        } else {
                            self.events.push_back(Event::HistoryFailed {
                                chat_id: i,
                                reason: "The selected search message is no longer available."
                                    .into(),
                            })
                        }
                    }
                }
                self.view.edits.clear();
                self.view.files.clear();
                self.view.reaction_edits.clear();
                self.view.reaction_edits_overflow = false;
                self.view.comment_edits.clear();
                self.view.comment_edits_overflow = false;
                self.view.poll_updates.clear();
                self.view.poll_updates_overflow = false;
                self.view.bot_edits.clear();
                self.view.bot_edits_overflow = false;
                self.view.deletes.clear();
            }
            Request::Send(i) => {
                let id = number(&v["id"]);
                if failed || kind(v) != "message" || number(&v["chat_id"]) != i || id == 0 {
                    // Only a correlated TDLib error is a definitive terminal result.
                    // Keep a staging file on an inconsistent response until session close.
                    if failed {
                        self.jobs.upload_terminal(i);
                    }
                    self.early_outcomes.retain(|(chat, _, _)| *chat != i);
                    self.outcome(
                        i,
                        Err(if failed {
                            error(v)
                        } else {
                            "Unexpected send response from TDLib.".into()
                        }),
                    );
                    return;
                }
                if let Some(idx) = self
                    .early_outcomes
                    .iter()
                    .position(|(chat, old, _)| (*chat, *old) == (i, id))
                {
                    let (_, _, done) = self.early_outcomes.remove(idx).unwrap();
                    self.jobs.upload_terminal(i);
                    self.outcome(i, done);
                } else {
                    self.upload_response(i, v);
                    match kind(&v["sending_state"]) {
                        "messageSendingStatePending" => {
                            self.sends.insert((i, id), ());
                        }
                        "messageSendingStateFailed" => {
                            self.jobs.upload_terminal(i);
                            self.outcome(i, Err(error(&v["sending_state"]["error"])))
                        }
                        "" if v["sending_state"].is_null() => {
                            self.sends.insert((i, id), ());
                        }
                        _ => self.outcome(
                            i,
                            Err("Unknown TDLib sending state; the message was not retried.".into()),
                        ),
                    }
                }
                self.early_outcomes.retain(|(chat, _, _)| *chat != i);
            }
            Request::Contacts(op) => self.contact_reply(op, v),
            Request::Members(op) => self.member_reply(op, v),
            Request::GroupInfo(op) => self.group_info_reply(op, v),
            Request::ManageContact(op) => self.contact_management_reply(op, v),
            Request::Settings(op) => self.settings_reply(op, v),
            Request::BlockUser(op) => self.context_block_reply(op, v),
            Request::SignOut => self.logout_reply(v),
            Request::Credential | Request::Params => {
                if failed {
                    self.fail(error(v))
                }
            }
            Request::Close => {}
        }
    }
    pub(super) fn consume(&mut self, v: Value) {
        self.observe_profile_photo(&v);
        self.observe_member_add(&v);
        self.apply_native_update(v);
        self.recheck_cloud_draft();
        self.recheck_cloud_queue();
        self.tick_folder_creation();
        self.tick_group_creation();
        self.tick_member_add();
        self.tick_profile_photos();
        self.tick_chat_notifications();
        self.recheck_poll_voters();
        self.recheck_quote_review();
        self.recheck_contact_card_scope();
        self.restrict_reviewed_basic_rows();
        self.tick_location(std::time::Instant::now());
        self.recheck_text_edit_scope();
        self.recheck_read_date_context();
        self.recheck_archive_context();
        self.recheck_birthday_profile_context();
        self.sticker_rights_changed();
        self.recheck_read_date();
        self.refresh_bot_access();
        self.recheck_bot_action();
        self.reconcile_receipt_context();
        self.reconcile_content_context();
        self.maybe_publish_sponsored_scope();
    }
    fn apply_native_update(&mut self, mut v: Value) {
        if self.drafts.blocked {
            // The transport still accepts an explicit local close. Never
            // process later account data or chain old requests under a lost
            // identity, even if TDLib subsequently announces Ready again.
            if kind(&v) == "updateAuthorizationState"
                && kind(&v["authorization_state"]) == "authorizationStateClosed"
            {
                self.finished_close();
            }
            return;
        }
        if let Some(extra) = v.get("@extra") {
            self.settle_global_privacy_dispatch(&v);
            if let Some(tag) = extra.as_str().and_then(|s| s.parse().ok())
                && let Some(q) = self.pending.remove(&tag)
            {
                // TDLib omits documented nullable custom pointers. Canonical
                // nulls are added only on an exact owned native reply.
                crate::native_nullable::canonicalize(&mut v);
                self.reply(q, &v)
            }
            self.tick_typing(std::time::Instant::now());
            return;
        }
        crate::native_nullable::canonicalize(&mut v);
        self.observe_cloud_draft(&v);
        self.observe_cloud_queue(&v);
        self.observe_text_edit_update(&v);
        self.observe_self_profile_update(&v);
        self.note_recipient_update(&v);
        self.voice_native_update(&v);
        if let Some(update) = crate::notification::project(&v) {
            self.events.push_back(Event::DesktopNotification(update));
        }
        let i = number(&v["chat_id"]);
        if matches!(kind(&v), "updateMessageContent" | "updateMessageEdited") {
            self.global_result_changed(i, number(&v["message_id"]));
        }
        match kind(&v) {
            "updateAuthorizationState" => self.authorization(&v["authorization_state"]),
            "updateUserPrivacySettingRules" => self.consume_privacy_update(&v),
            "updateConnectionState" => {
                self.typing_connection(kind(&v["state"]) == "connectionStateReady");
                self.receipt_connection(kind(&v["state"]) == "connectionStateReady");
                let label = match kind(&v["state"]) {
                    "connectionStateReady" => "Connected",
                    "connectionStateWaitingForNetwork" => "Waiting for network",
                    "connectionStateConnecting" => "Connecting",
                    "connectionStateConnectingToProxy" => "Connecting to proxy",
                    "connectionStateUpdating" => "Updating",
                    _ => "Connection state unknown",
                };
                self.events.push_back(Event::Connection(label.into()));
            }
            "updateChatAction" => self.typing_update(&v),
            "updateUser" => {
                let u = &v["user"];
                self.observe_member_user(u);
                self.observe_contact_management_user(u);
                if !self.contact_management_holds(number(&u["id"])) {
                    self.access.observe_contact_management_user(u);
                }
                self.update_contact(u);
                self.recheck_contact_management_scope();
                self.consume_blocked_user_update(u);
                self.access.poll_user(u);
                self.access.observe_block_person(u);
                self.context_block_user_update(u);
                self.poll_creation_rights_changed();
                self.video_rights_changed();
                self.album_rights_changed();
                self.text_delivery_rights_changed();
                self.chats_dirty = true;
                let full = format!("{} {}", string(&u["first_name"]), string(&u["last_name"]));
                if !full.trim().is_empty() {
                    self.names.insert(number(&u["id"]), full.trim().to_owned());
                }
            }
            "updateBasicGroup" => {
                self.access.group(&v["basic_group"], true);
                self.observe_member_group(&v["basic_group"], true);
                self.observe_group_info_role(&v["basic_group"], true);
                self.poll_creation_rights_changed();
                self.video_rights_changed();
                self.album_rights_changed();
                self.text_delivery_rights_changed();
                self.recheck_reaction_permission();
                self.recheck_queued_forward_access();
                self.recheck_poll_scope();
                self.chats_dirty = true
            }
            "updateSupergroup" => {
                self.access.group(&v["supergroup"], false);
                self.maybe_publish_sponsored_scope();
                self.observe_member_group(&v["supergroup"], false);
                self.observe_group_info_role(&v["supergroup"], false);
                self.consume_blocked_group_update(&v["supergroup"]);
                self.poll_creation_rights_changed();
                self.video_rights_changed();
                self.album_rights_changed();
                self.text_delivery_rights_changed();
                self.forum_capability_update(number(&v["supergroup"]["id"]));
                self.thread_group_update(&v["supergroup"]);
                self.recheck_reaction_permission();
                self.recheck_queued_forward_access();
                self.recheck_poll_scope();
                self.chats_dirty = true
            }
            "updateBasicGroupFullInfo" => {
                self.observe_member_full(
                    number(&v["basic_group_id"]),
                    &v["basic_group_full_info"],
                    true,
                );
                self.observe_group_info_full(
                    number(&v["basic_group_id"]),
                    &v["basic_group_full_info"],
                    true,
                );
            }
            "updateChatMember" => self.observe_roster_mutation(i),
            "updateSupergroupFullInfo" => {
                self.observe_member_full(
                    number(&v["supergroup_id"]),
                    &v["supergroup_full_info"],
                    false,
                );
                self.observe_group_info_full(
                    number(&v["supergroup_id"]),
                    &v["supergroup_full_info"],
                    false,
                );
                self.thread_link_update(number(&v["supergroup_id"]), &v["supergroup_full_info"])
            }
            "updateChatPermissions" => {
                self.access.permissions(i, &v["permissions"]);
                self.thread_permissions_update(i, &v["permissions"]);
                self.poll_creation_rights_changed();
                self.video_rights_changed();
                self.album_rights_changed();
                self.text_delivery_rights_changed();
                self.publish_forum_write_access();
                self.invalidate_reaction_picker(Some(i), None);
                self.recheck_queued_forward_access();
                self.recheck_poll_scope();
                self.chats_dirty = true
            }
            "updateChatBlockList" => {
                self.invalidate_reaction_picker(Some(i), None);
                self.access
                    .blocked(i, kind(&v["block_list"]) == "blockListMain");
                self.consume_block_list_update(i, kind(&v["block_list"]) == "blockListMain");
                self.access.poll_block_observed(i, v.get("block_list"));
                self.thread_block_update(i, v.get("block_list"));
                self.recheck_contact_management_scope();
                self.recheck_context_block();
                self.poll_creation_rights_changed();
                self.video_rights_changed();
                self.album_rights_changed();
                self.text_delivery_rights_changed();
                self.thread_revalidate_source();
                self.publish_forum_write_access();
                self.recheck_queued_forward_access();
                self.recheck_poll_scope();
                self.chats_dirty = true
            }
            "updateOption" if v["name"] == "my_id" => {
                let own = number(&v["value"]["value"]);
                let own = if kind(&v["value"]) == "optionValueInteger"
                    && (1..(1i64 << 53)).contains(&own)
                {
                    own
                } else {
                    0
                };
                self.access.own(own);
                self.receipt_identity(own);
                self.observe_typing_identity(own);
                self.observe_draft_identity(own);
                if self.drafts.blocked {
                    self.access.observe_person_own(0);
                    return;
                }
                self.observe_contact_management_owner(own);
                self.observe_context_block_owner(own);
                self.access.observe_person_own(own);
                self.recheck_contact_management_scope();
                self.recheck_context_block();
                self.recheck_members_scope();
                self.recheck_group_info_scope();
                self.poll_creation_rights_changed();
                self.video_rights_changed();
                self.album_rights_changed();
                self.text_delivery_rights_changed();
                self.recheck_poll_scope();
                self.chats_dirty = true
            }
            "updateOption" if v["name"] == "unix_time" => self.text_clock_update(&v["value"]),
            "updateOption" if v["name"] == "poll_answer_count_max" => {
                self.poll_creation_option_update(&v["value"])
            }
            "updateChatFolders" => self.folders(&v),
            "updateNewChat" => {
                self.ingest_chat(&v["chat"]);
                self.recheck_members_scope();
                self.recheck_group_info_scope();
                self.observe_group_info_title(number(&v["chat"]["id"]), &v["chat"]["title"]);
                self.recheck_contact_management_scope();
                self.recheck_context_block();
                self.consume_blocked_chat_update(&v["chat"]);
                self.thread_chat_update(&v["chat"]);
                self.thread_revalidate_source();
                self.publish_forum_write_access();
                self.recheck_reaction_permission();
                self.recheck_queued_forward_access();
                self.recheck_poll_scope();
            }
            "updateChatPosition" => {
                self.organization.touch(i);
                self.lists.position(i, &v["position"]);
                self.chats_dirty = true
            }
            "updateChatAddedToList" => {
                self.organization.touch(i);
                self.chats_dirty = true;
            }
            "updateChatRemovedFromList" => {
                self.organization.touch(i);
                self.lists.removed(i, &v["chat_list"]);
                self.chats_dirty = true
            }
            "updateChatLastMessage" | "updateChatDraftMessage" => {
                self.organization.touch(i);
                if kind(&v) == "updateChatLastMessage" {
                    self.organization.last(i, &v["last_message"]);
                }
                self.lists.replace_positions(i, &v["positions"]);
                if kind(&v) == "updateChatLastMessage"
                    && let Some(c) = self.chats.get_mut(&i)
                {
                    c.last_message = preview(&v["last_message"])
                }
                self.chats_dirty = true
            }
            "updateChatTitle" | "updateChatReadInbox" => {
                if kind(&v) == "updateChatReadInbox" {
                    self.receipt_watermark(i, v.get("last_read_inbox_message_id"));
                }
                if kind(&v) == "updateChatTitle" {
                    self.observe_group_info_title(i, &v["title"]);
                    self.consume_blocked_title_update(i, &v["title"]);
                }
                if kind(&v) == "updateChatTitle"
                    && self
                        .chats
                        .get(&i)
                        .is_some_and(|c| v["title"].as_str() != Some(c.title.as_str()))
                {
                    self.invalidate_forward_destination(i);
                }
                if let Some(c) = self.chats.get_mut(&i) {
                    if kind(&v) == "updateChatTitle" {
                        c.title = string(&v["title"])
                    } else {
                        c.unread_count = number(&v["unread_count"]) as i32;
                        self.organization.unread(i, &v["unread_count"]);
                    }
                    self.chats_dirty = true
                }
            }
            "updateChatIsMarkedAsUnread" => {
                self.receipt_marker_update(i, v.get("is_marked_as_unread"));
                if let Some(c) = self.chats.get_mut(&i) {
                    c.marked_unread = v["is_marked_as_unread"].as_bool();
                    self.organization.touch(i);
                    self.chats_dirty = true;
                }
            }
            "updateChatNotificationSettings" => {
                self.organization
                    .notification(i, &v["notification_settings"]);
                self.chats_dirty = true;
            }
            "updateChatViewAsTopics" => {
                self.organization
                    .view_as_topics(i, v["view_as_topics"].as_bool());
                self.chats_dirty = true;
            }
            "updateForumTopicInfo" => self.forum_info_update(&v["info"]),
            "updateForumTopic" => self.forum_row_update(i, number(&v["forum_topic_id"]), &v),
            "updateFile" => {
                self.voice_file(&v["file"]);
                self.apply_file(&v["file"]);
            }
            "updateActiveEmojiReactions" => self.invalidate_reaction_picker(None, None),
            "updateChatAvailableReactions" => self.invalidate_reaction_picker(Some(i), None),
            "updateMessageInteractionInfo" => {
                let id = number(&v["message_id"]);
                self.comment_interaction_update(i, id, &v["interaction_info"]);
                self.reaction_update(i, id, v.get("interaction_info"));
            }
            "updateChatHasProtectedContent" => {
                let protected = v["has_protected_content"] != false;
                self.access.protected(i, protected);
                if protected {
                    self.global_chat_protected(i);
                    self.restrict_media(i)
                }
                self.invalidate_forward_source(i, None);
                self.invalidate_reaction_picker(Some(i), None);
            }
            "updateMessageEdited" => {
                let id = number(&v["message_id"]);
                self.observe_schedule_edit_metadata(i, id, &v);
                self.bot_message_edit(i, id, &v);
                self.cancel_poll_stop_edit(i, id);
                self.invalidate_forward_source(i, Some(id));
                self.invalidate_reaction_picker(Some(i), Some(id));
                if i == self.view.chat {
                    if let Some(c) = self.view.contexts.get_mut(&id) {
                        c.quote_source = None;
                        c.read_date_source = None;
                        c.edit_source =
                            c.edit_source.take().and_then(|source| source.with_edit(&v));
                        c.stop_source = c
                            .stop_source
                            .take()
                            .and_then(|stamp| stamp.with_edit_date(v["edit_date"].as_i64()?));
                        c.reaction_identity = c
                            .reaction_identity
                            .take()
                            .and_then(|stamp| stamp.with_edit_date(v["edit_date"].as_i64()?));
                    }
                    if let Some((_, _, source, _, _)) = self.view.edits.get_mut(&id) {
                        *source = source.take().and_then(|s| s.with_edit(&v));
                    }
                }
            }
            "updateNewMessage" => self.live(&v["message"]),
            "updateMessageSendSucceeded" | "updateMessageSendFailed" => {
                let m = &v["message"];
                let chat = number(&m["chat_id"]);
                let old = number(&v["old_message_id"]);
                let native_id = number(&m["id"]);
                if kind(&v) == "updateMessageSendSucceeded"
                    && kind(m) == "message"
                    && m["is_outgoing"] == true
                    && m["scheduling_state"].is_null()
                    && (1..=((i32::MAX as i64) << 20)).contains(&native_id)
                    && native_id & ((1 << 20) - 1) == 0
                {
                    self.observe_schedule_edit_removed(chat, old, true);
                }
                let result = if kind(&v) == "updateMessageSendSucceeded" {
                    self.live(m);
                    Ok(())
                } else {
                    Err(error(&v["error"]))
                };
                let native_forward_event =
                    kind(m) == "message" && m["is_outgoing"] == true && number(&m["id"]) != 0;
                let poll_terminal_verified = if kind(&v) == "updateMessageSendSucceeded" {
                    m.get("sending_state").is_some_and(Value::is_null)
                } else {
                    kind(&v["error"]) == "error"
                };
                if !self.contact_card_delivery(&v)
                    && !self.location_delivery(&v)
                    && !self.quote_native_delivery(&v, result.clone())
                    && !self.sticker_delivery(&v)
                    && !self.album_delivery(&v)
                    && !self.video_upload_delivery(&v)
                    && !self.scoped_native_delivery(&v, result.clone())
                    && !self.advanced_text_delivery(&v, result.clone())
                    && !self.voice_delivery(chat, old, result.clone(), m, poll_terminal_verified)
                    && !self.poll_creation_delivery(
                        chat,
                        old,
                        m,
                        result.clone(),
                        poll_terminal_verified,
                    )
                {
                    self.delivery(chat, old, result, native_forward_event);
                }
            }
            "updateInstalledStickerSets" => self.sticker_catalog_changed(&v),
            "updateMessageContentOpened" => {
                self.observe_content_opened(i, number(&v["message_id"]))
            }
            "updateMessageContent" if i == self.view.chat => {
                let id = number(&v["message_id"]);
                self.observe_schedule_edit_content(i, id, &v["new_content"]);
                self.view.opened_content.remove(&id);
                self.forum_edit(i, id, &v["new_content"]);
                self.thread_edit(i, id, &v["new_content"]);
                self.invalidate_forward_source(i, Some(id));
                self.invalidate_reaction_picker(Some(i), Some(id));
                let projected = self.edited_media(i, id, &v["new_content"]);
                let restriction = projected.unavailable_reason;
                if restriction.is_some() {
                    self.organization.restrict_latest(i, id);
                }
                let new =
                    restriction.map_or_else(|| content(&v["new_content"]), |r| (r.into(), false));
                let poll = if restriction.is_some() {
                    self.cancel_poll_target(i, id);
                    None
                } else if self.view.rows.contains_key(&id) || self.view.fetching {
                    if self.view.fetching {
                        if self.view.poll_updates.len() < 128
                            || self.view.poll_updates.contains(&id)
                        {
                            self.view.poll_updates.insert(id);
                        } else {
                            self.view.poll_updates_overflow = true;
                        }
                    }
                    self.install_message_poll(
                        i,
                        id,
                        polls::Snapshot::from_content(&v["new_content"]),
                        true,
                    )
                } else {
                    self.note_offview_poll(i, id, &v["new_content"]);
                    None
                };
                let formatting = if new.1 {
                    parse(&v["new_content"]["text"])
                } else {
                    TextFormatting::Plain
                };
                self.revoke_message_download(
                    i,
                    id,
                    projected
                        .media
                        .as_ref()
                        .filter(|a| a.can_save())
                        .map(|a| a.file().id),
                );
                let edit_source = if restriction.is_none() {
                    self.view
                        .contexts
                        .get(&id)
                        .and_then(|c| c.edit_source.clone())
                        .and_then(|s| s.with_content(&v["new_content"]))
                } else {
                    None
                };
                if self.view.fetching {
                    self.view.edits.insert(
                        id,
                        (
                            new.0.clone(),
                            new.1,
                            edit_source.clone(),
                            projected.clone(),
                            formatting.clone(),
                        ),
                    );
                }
                if let Some(context) = self.view.contexts.get_mut(&id) {
                    context.quote_source = None;
                    context.read_date_source = None;
                    if let Some(reason) = restriction {
                        context.restrict_lifetime(reason);
                    }
                    context.edit_source = if context.ephemeral { None } else { edit_source };
                    context.content_voice_candidate &=
                        !context.ephemeral && kind(&v["new_content"]) == "messageVoiceNote";
                    // A content-only update cannot re-establish signed
                    // message-level note provenance. Fresh full message only.
                    context.content_video_candidate = false;
                    if kind(&v["new_content"]) != "messagePoll" {
                        context.stop_source = None;
                    }
                    context.forwardable_text &= kind(&v["new_content"]) == "messageText";
                    context.reaction_candidate &= reactions::ordinary_content(&v["new_content"]);
                    context.reaction_identity =
                        context.reaction_identity.take().and_then(|stamp| {
                            stamp.with_content(&v["new_content"], projected.media.as_ref())
                        });
                    if !context.reaction_candidate {
                        context.reaction_identity = None;
                        context.reactions = None;
                    }
                }
                if let Some(m) = self.view.rows.get_mut(&id) {
                    if let Some(reason) = restriction {
                        restrict_projected_media(m, reason);
                    }
                    m.static_location = None;
                    (m.text, m.is_text) = new;
                    m.contact_card = None;
                    m.formatting = formatting;
                    m.media = projected.media;
                    m.local_media = projected.local;
                    // A content-only update cannot reprove the exact static
                    // photo/album membership against this stored native row.
                    if let Some(member) = &mut m.album {
                        member.restrict();
                    }
                    m.poll = poll;
                    m.reactions = self
                        .view
                        .contexts
                        .get(&id)
                        .and_then(|c| c.reactions.as_ref())
                        .map(|r| r.visible.clone());
                    self.events.push_back(Event::Message(m.clone()))
                }
                self.bot_content_edit(i, id, &v["new_content"]);
            }
            "updateMessageContent" => {
                if crate::media::unavailable_content_reason(&v["new_content"]).is_some() {
                    let id = number(&v["message_id"]);
                    self.organization.restrict_latest(i, id);
                    self.revoke_message_download(i, id, None);
                }
                self.observe_schedule_edit_content(i, number(&v["message_id"]), &v["new_content"]);
                self.thread_edit(i, number(&v["message_id"]), &v["new_content"]);
                self.note_offview_poll(i, number(&v["message_id"]), &v["new_content"])
            }
            "updateDeleteMessages" => {
                self.album_deleted(&v);
                self.sticker_deleted(&v);
                for id in list(&v["message_ids"]).map(number) {
                    self.observe_schedule_edit_removed(i, id, false);
                    if v["is_permanent"] == true && v["from_cache"] == false {
                        self.poll_creation_deleted(i, id);
                        self.advanced_text_deleted(i, id);
                    }
                    self.forum_delete(i, id);
                    self.thread_delete(i, id);

                    if v["from_cache"] != true {
                        self.revoke_message_download(i, id, None);
                        self.search.deleted(i, id);
                        self.global_result_changed(i, id);
                        self.invalidate_forward_source(i, Some(id));
                        self.reaction_deleted(i, id);
                        self.scoped_pending_deleted(i, id);
                        self.delivery(
                            i,
                            id,
                            Err("Telegram removed the pending message.".into()),
                            true,
                        )
                    }
                    if i == self.view.chat {
                        self.invalidate_reaction_picker(Some(i), Some(id));
                        self.cancel_poll_target(i, id);
                        self.view.poll_states.remove(&id);
                        self.view.rows.remove(&id);
                        self.view.contexts.remove(&id);
                        if self.view.fetching {
                            self.view.deletes.insert(id);
                        }
                    }
                }
                if i == self.view.chat {
                    self.events.push_back(self.view.event())
                }
            }
            _ => {}
        }
        self.tick_typing(std::time::Instant::now());
    }
}
fn preview(v: &Value) -> String {
    if v.is_null() {
        String::new()
    } else if let Some(reason) = crate::media::unavailable_message_reason(v) {
        reason.into()
    } else {
        let c = &v["content"];
        if kind(c) == "messageText" {
            preview_value(&c["text"])
        } else {
            content(c).0
        }
    }
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
