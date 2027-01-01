//! A single-account TDLib worker. No networking, credentials or session data enter
//! the UI crate except via explicit commands and application-level events.
mod access;
mod date_jump;
pub use date_jump::{DateJumpAnchor, DateJumpCutoff};
mod message_search_filter;
pub use message_search_filter::MessageSearchFilter;
pub mod blocked;
pub mod bot_keyboard;
pub mod contact;
pub mod contact_card;
pub mod content_open;
mod formatting;
mod global_search_dates;
pub use global_search_dates::GlobalSearchDates;
pub mod group_info;
pub mod members;
pub mod message_read_date;
mod native_nullable;
pub use formatting::{TextFormatting, TextKind, TextSpan, validate_draft};
pub mod album_upload;
pub mod audio;
pub mod cloud_draft;
mod draft_storage;
pub mod drafts;
pub mod folder_creation;
pub mod forum;
pub mod group_creation;
pub mod location;
pub mod media;
pub mod member_add;
pub mod notification;
#[cfg(target_os = "linux")]
mod pcm;
pub mod poll_voters;
pub mod privacy;
pub mod profile_photos;
pub mod quote;
pub mod read_receipts;
pub mod received_album;
pub mod self_profile;
pub mod settings;
pub mod sponsored;
pub mod sponsored_peers;
mod staging;
mod state;
pub mod sticker_picker;
mod storage;
pub use storage::LocalProfileSelection;
pub mod storage_statistics;
pub mod thread;
mod transport;
pub mod typing;
pub mod video;
pub mod video_content;
pub mod video_upload;
pub mod voice;

use async_channel::{Receiver, Sender};
use std::{fmt, path::PathBuf};

/// The Telegram data center lane is immutable for one worker. Production is
/// the default; test mode requires an explicitly isolated test profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DcMode {
    #[default]
    Production,
    Test,
}
impl DcMode {
    pub const MAX_PROFILES: u16 = 4096;
    pub fn base_name(self) -> &'static str {
        match self {
            Self::Production => "sedge",
            Self::Test => "sedge-test-dc",
        }
    }
    pub fn profile_basename(self, profile: u16) -> String {
        if profile == 0 {
            self.base_name().into()
        } else {
            format!("{}-profile-{profile}", self.base_name())
        }
    }
    pub fn profile_id(self, name: &str) -> Option<u16> {
        if name == self.base_name() {
            return Some(0);
        }
        let suffix = name
            .strip_prefix(self.base_name())?
            .strip_prefix("-profile-")?;
        let id = suffix.parse::<u16>().ok()?;
        (id > 0 && id <= Self::MAX_PROFILES && suffix == id.to_string()).then_some(id)
    }
}

pub struct Options {
    pub dc: DcMode,
    pub api_id: i32,
    pub api_hash: String,
    /// Absolute path to this application's own private session directory, not to XDG_DATA_HOME itself.
    pub data_dir: PathBuf,
}

pub struct Backend {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    /// One success signal only after actual native Closed, profile unlock and
    /// process receiver release. EOF alone is not proof of clean closure.
    pub stopped: Receiver<()>,
}

pub enum Command {
    FolderCreation(folder_creation::Command),
    GroupCreation(group_creation::Command),
    MemberAdd(member_add::Command),
    ProfilePhotos(profile_photos::Command),
    PollVoters(poll_voters::Command),
    Quote(quote::Command),
    ContactCard(contact_card::Command),
    StaticLocation(location::Command),
    CacheRemoval(media::cache_removal::Command),
    AlbumUpload(album_upload::Command),
    StickerPicker(sticker_picker::Command),
    Sponsored(sponsored::Command),
    SponsoredPeers(sponsored_peers::Command),
    VideoUpload(video_upload::Command),
    Voice(voice::Intent),
    PrivateDrafts(drafts::DraftCommand),
    CloudDraft(cloud_draft::Command),
    Typing(typing::Command),
    ReadReceipts(read_receipts::Command),
    MessageReadDate(message_read_date::Command),
    BotKeyboard(bot_keyboard::Command),
    ContentOpen(content_open::Command),
    PrepareMediaExport {
        ticket: u64,
        chat_id: i64,
        message_id: i64,
        file_id: i32,
    },
    DesktopNotifications {
        generation: u64,
        enabled: bool,
    },
    Forum(forum::ForumCommand),
    Thread(thread::ThreadCommand),
    Contacts(contact::ContactCommand),
    Members(members::MemberCommand),
    GroupInfo(group_info::Command),
    ManageContact(contact::ManageCommand),
    Settings(settings::SettingsCommand),
    BlockUser(blocked::BlockUserCommand),
    EmailAddress(String),
    EmailCode(String),
    Register {
        generation: u64,
        first_name: String,
        last_name: String,
        accept_terms: bool,
        confirm_min_age: bool,
        disable_notification: bool,
    },
    /// Explicit sign-out destroys the local TDLib data, unlike Shutdown.
    SignOut,
    InspectChatOrganization {
        chat_id: i64,
        list: ChatList,
        generation: u64,
    },
    ChangeChatOrganization {
        chat_id: i64,
        list: ChatList,
        generation: u64,
        action: ChatOrganizationAction,
    },
    OpenList(ChatList),
    LoadList(ChatList),
    SearchChats {
        generation: u64,
        query: String,
    },
    /// Explicit public-peer discovery. Forwarding continues using SearchChats.
    SearchPublicPeers {
        generation: u64,
        query: String,
        lease: sponsored_peers::QueryLease,
    },
    JumpToDate {
        generation: u64,
        chat_id: i64,
        cutoff: DateJumpCutoff,
    },
    SearchMessages {
        generation: u64,
        chat_id: i64,
        filter: MessageSearchFilter,
        query: String,
        from_message_id: i64,
    },
    SearchGlobalMessages {
        generation: u64,
        query: String,
        offset: String,
        dates: GlobalSearchDates,
    },
    OpenGlobalSearchResult {
        generation: u64,
        chat_id: i64,
        message_id: i64,
        destination: GlobalSearchDestination,
    },
    ClearSearch,
    OpenSearchMessage {
        generation: u64,
        chat_id: i64,
        message_id: i64,
    },
    /// Advanced ordinary text delivery requires an explicit scoped review.
    RequestTextDelivery {
        chat_id: i64,
        generation: u64,
    },
    SendTextWithOptions {
        chat_id: i64,
        generation: u64,
        token: u64,
        text: String,
        spans: Vec<TextSpan>,
        mode: TextDeliveryMode,
    },
    CancelTextDelivery {
        chat_id: i64,
        generation: u64,
    },
    RequestScheduledMessages {
        chat_id: i64,
        generation: u64,
    },
    RequestScheduledTimeEdit {
        chat_id: i64,
        message_id: i64,
        list_generation: u64,
        generation: u64,
    },
    ConfirmScheduledTimeEdit {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        token: u64,
        new_send_date: i64,
    },
    CancelScheduledTimeEdit {
        chat_id: i64,
        generation: u64,
    },
    /// Review a single server-scheduled item owned by this worker.
    RequestScheduledRemoval {
        chat_id: i64,
        message_id: i64,
        list_generation: u64,
        generation: u64,
    },
    ConfirmScheduledRemoval {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        token: u64,
    },
    /// Withdraw a removal review only before actual native dispatch.
    DismissScheduledRemoval {
        chat_id: i64,
        generation: u64,
    },
    /// Open a native-scoped poll creation review in the selected ordinary chat.
    RequestPollCreation {
        chat_id: i64,
        generation: u64,
    },
    CreatePoll {
        chat_id: i64,
        generation: u64,
        token: u64,
        draft: PollDraft,
    },
    CancelPollCreation {
        chat_id: i64,
        generation: u64,
    },
    /// Read-only native permission review before the destructive confirmation.
    RequestPollStop {
        chat_id: i64,
        message_id: i64,
        poll_id: String,
        revision: u64,
        generation: u64,
    },
    ConfirmPollStop {
        chat_id: i64,
        message_id: i64,
        poll_id: String,
        revision: u64,
        generation: u64,
        token: u64,
    },
    CancelPollStop {
        chat_id: i64,
        generation: u64,
    },
    /// Explicit submit/retract for the exact reviewed existing poll.
    SubmitPollVote {
        chat_id: i64,
        message_id: i64,
        poll_id: String,
        revision: u64,
        option_ids: Vec<String>,
    },
    RequestReactions {
        chat_id: i64,
        message_id: i64,
    },
    SetReaction {
        token: u64,
        chat_id: i64,
        message_id: i64,
        emoji: String,
        operation: ReactionOperation,
    },
    CancelReactions {
        token: u64,
    },
    BeginForward {
        chat_id: i64,
        message_id: i64,
    },
    ChooseForwardTarget {
        token: u64,
        target_chat_id: i64,
        origin: ForwardTargetOrigin,
    },
    ConfirmForward {
        token: u64,
        target_chat_id: i64,
    },
    CancelForward {
        token: u64,
    },
    SelectMessage {
        chat_id: i64,
        message_id: i64,
    },
    ReplyText {
        chat_id: i64,
        message_id: i64,
        text: String,
    },
    ReplyFormattedText {
        chat_id: i64,
        message_id: i64,
        text: String,
        spans: Vec<TextSpan>,
    },
    /// Legacy direct edit is no longer a native write path. Use the
    /// exact reviewed editor so existing entities cannot be stripped.
    EditText {
        chat_id: i64,
        message_id: i64,
        text: String,
    },
    RequestTextEdit {
        chat_id: i64,
        message_id: i64,
        generation: u64,
    },
    SaveTextEdit {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        token: u64,
        text: String,
        spans: Vec<TextSpan>,
    },
    /// Withdraw only an exact not-yet-submitted review.
    CancelTextEdit {
        chat_id: i64,
        generation: u64,
    },
    DeleteMessage {
        chat_id: i64,
        message_id: i64,
        revoke: bool,
    },
    RequestQr,
    Phone(String),
    Code(String),
    Password(String),
    RefreshChats,
    OpenChat(i64),
    LoadOlder {
        chat_id: i64,
        from_message_id: i64,
    },
    SendText {
        chat_id: i64,
        text: String,
    },
    SendFormattedText {
        chat_id: i64,
        text: String,
        spans: Vec<TextSpan>,
    },
    DownloadMedia {
        chat_id: i64,
        message_id: i64,
        file_id: i32,
        generation: u64,
    },
    CancelMediaDownload {
        chat_id: i64,
        message_id: i64,
        file_id: i32,
        generation: u64,
    },
    /// Only supplied following a trusted native file picker and explicit Send.
    SendPhoto {
        chat_id: i64,
        attachment: media::SelectedAttachment,
        caption: String,
    },
    SendDocument {
        chat_id: i64,
        attachment: media::SelectedAttachment,
        caption: String,
    },
    CloseForProfileSwitch {
        generation: u64,
    },
    Shutdown,
}

impl Command {
    /// Context changes invalidate any earlier attachment export permission,
    /// even if the user returns to the same chat before a reply arrives.
    pub fn invalidates_media_export(&self) -> bool {
        matches!(
            self,
            Self::Voice(_)
                | Self::OpenChat(_)
                | Self::OpenList(_)
                | Self::Settings(_)
                | Self::Contacts(_)
                | Self::GroupCreation(_)
                | Self::MemberAdd(_)
                | Self::ProfilePhotos(_)
                | Self::Members(
                    members::MemberCommand::Browse { .. } | members::MemberCommand::More { .. }
                )
                | Self::GroupInfo(
                    group_info::Command::Browse { .. }
                        | group_info::Command::Review { .. }
                        | group_info::Command::Confirm { .. }
                )
                | Self::ManageContact(
                    contact::ManageCommand::Review { .. } | contact::ManageCommand::Confirm { .. }
                )
                | Self::BlockUser(
                    blocked::BlockUserCommand::Review { .. }
                        | blocked::BlockUserCommand::Confirm { .. }
                )
                | Self::Forum(_)
                | Self::Thread(_)
                | Self::SearchChats { .. }
                | Self::SearchPublicPeers { .. }
                | Self::SearchMessages { .. }
                | Self::JumpToDate { .. }
                | Self::SearchGlobalMessages { .. }
                | Self::OpenGlobalSearchResult { .. }
                | Self::ClearSearch
                | Self::OpenSearchMessage { .. }
                | Self::BeginForward { .. }
                | Self::RequestReactions { .. }
                | Self::SelectMessage { .. }
                | Self::RequestTextEdit { .. }
                | Self::SaveTextEdit { .. }
                | Self::RequestPollCreation { .. }
                | Self::CreatePoll { .. }
                | Self::AlbumUpload(
                    album_upload::Command::Review { .. } | album_upload::Command::Confirm { .. }
                )
                | Self::StickerPicker(
                    sticker_picker::Command::Open { .. }
                        | sticker_picker::Command::Review { .. }
                        | sticker_picker::Command::Confirm { .. }
                )
                | Self::VideoUpload(
                    video_upload::Command::Review { .. } | video_upload::Command::Confirm { .. }
                )
                | Self::ContactCard(
                    contact_card::Command::Review { .. } | contact_card::Command::Confirm { .. }
                )
                | Self::StaticLocation(_)
                | Self::RequestTextDelivery { .. }
                | Self::SendTextWithOptions { .. }
                | Self::Quote(_)
                | Self::RequestScheduledMessages { .. }
                | Self::RequestScheduledTimeEdit { .. }
                | Self::ConfirmScheduledTimeEdit { .. }
                | Self::RequestScheduledRemoval { .. }
                | Self::ConfirmScheduledRemoval { .. }
                | Self::RequestPollStop { .. }
                | Self::ConfirmPollStop { .. }
                | Self::CloudDraft(
                    cloud_draft::Command::Review { .. }
                        | cloud_draft::Command::Copy { .. }
                        | cloud_draft::Command::ReviewQueue { .. }
                        | cloud_draft::Command::ConfirmQueue { .. }
                )
                | Self::InspectChatOrganization { .. }
                | Self::ChangeChatOrganization { .. }
                | Self::SignOut
                | Self::Shutdown
        )
    }
    /// Competing sends and reviewed person changes must respect the existing
    /// upload owner, not withdraw it. Actual visibility changes revoke it.
    pub fn invalidates_video_scope(&self) -> bool {
        self.invalidates_media_export()
            && !matches!(
                self,
                Self::ContactCard(_)
                    | Self::StaticLocation(_)
                    | Self::VideoUpload(_)
                    | Self::AlbumUpload(_)
                    | Self::StickerPicker(_)
                    | Self::Members(_)
                    | Self::GroupInfo(_)
                    | Self::Voice(_)
                    | Self::Settings(settings::SettingsCommand::SelfProfile { .. })
                    | Self::ManageContact(_)
                    | Self::BlockUser(_)
                    | Self::RequestPollCreation { .. }
                    | Self::CreatePoll { .. }
                    | Self::RequestTextDelivery { .. }
                    | Self::SendTextWithOptions { .. }
                    | Self::Quote(_)
                    | Self::RequestScheduledMessages { .. }
                    | Self::RequestScheduledTimeEdit { .. }
                    | Self::ConfirmScheduledTimeEdit { .. }
                    | Self::RequestScheduledRemoval { .. }
                    | Self::ConfirmScheduledRemoval { .. }
                    | Self::RequestTextEdit { .. }
                    | Self::SaveTextEdit { .. }
            )
    }
    /// These commands act on the ordinary chat's retained message/composer
    /// state, not a separately selected topic.
    pub fn requires_chat_scope(&self) -> bool {
        matches!(
            self,
            Self::PollVoters(poll_voters::Command::Open { .. } | poll_voters::Command::Next { .. })
                | Self::ContactCard(
                    contact_card::Command::Review { .. } | contact_card::Command::Confirm { .. }
                )
                | Self::StaticLocation(_)
                | Self::Voice(voice::Intent::Check { .. } | voice::Intent::Send { .. })
                | Self::Typing(typing::Command::Pulse { .. })
                | Self::Members(
                    members::MemberCommand::Browse { .. } | members::MemberCommand::More { .. }
                )
                | Self::GroupInfo(
                    group_info::Command::Browse { .. }
                        | group_info::Command::Review { .. }
                        | group_info::Command::Confirm { .. }
                )
                | Self::CloudDraft(
                    cloud_draft::Command::Review { .. }
                        | cloud_draft::Command::Copy { .. }
                        | cloud_draft::Command::ReviewQueue { .. }
                        | cloud_draft::Command::ConfirmQueue { .. }
                )
                | Self::InspectChatOrganization { .. }
                | Self::ChangeChatOrganization { .. }
                | Self::SelectMessage { .. }
                | Self::MessageReadDate(message_read_date::Command::Lookup { .. })
                | Self::BotKeyboard(bot_keyboard::Command::Review { .. })
                | Self::ReplyText { .. }
                | Self::ReplyFormattedText { .. }
                | Self::EditText { .. }
                | Self::RequestTextEdit { .. }
                | Self::SaveTextEdit { .. }
                | Self::DeleteMessage { .. }
                | Self::BeginForward { .. }
                | Self::ChooseForwardTarget { .. }
                | Self::ConfirmForward { .. }
                | Self::SendText { .. }
                | Self::SendFormattedText { .. }
                | Self::RequestTextDelivery { .. }
                | Self::SendTextWithOptions { .. }
                | Self::Quote(_)
                | Self::RequestScheduledMessages { .. }
                | Self::RequestScheduledTimeEdit { .. }
                | Self::ConfirmScheduledTimeEdit { .. }
                | Self::RequestScheduledRemoval { .. }
                | Self::ConfirmScheduledRemoval { .. }
                | Self::SendDocument { .. }
                | Self::SendPhoto { .. }
                | Self::AlbumUpload(
                    album_upload::Command::Review { .. } | album_upload::Command::Confirm { .. }
                )
                | Self::StickerPicker(
                    sticker_picker::Command::Open { .. }
                        | sticker_picker::Command::PagePacks { .. }
                        | sticker_picker::Command::OpenPack { .. }
                        | sticker_picker::Command::PageStickers { .. }
                        | sticker_picker::Command::Review { .. }
                        | sticker_picker::Command::Confirm { .. }
                )
                | Self::VideoUpload(
                    video_upload::Command::Review { .. } | video_upload::Command::Confirm { .. }
                )
                | Self::RequestReactions { .. }
                | Self::SetReaction { .. }
                | Self::SubmitPollVote { .. }
                | Self::PrepareMediaExport { .. }
                | Self::RequestPollCreation { .. }
                | Self::CreatePoll { .. }
                | Self::BlockUser(
                    blocked::BlockUserCommand::Review { .. }
                        | blocked::BlockUserCommand::Confirm { .. }
                )
                | Self::RequestPollStop { .. }
                | Self::ConfirmPollStop { .. }
                | Self::DownloadMedia { .. }
                | Self::CancelMediaDownload { .. }
                | Self::LoadOlder { .. }
                | Self::SearchMessages { .. }
                | Self::JumpToDate { .. }
                | Self::OpenSearchMessage { .. }
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthStage {
    Connecting,
    PhoneNumber,
    EmailAddress,
    EmailCode {
        pattern: String,
        length: i32,
    },
    Registration {
        generation: u64,
        terms: String,
        min_age: i32,
        show_popup: bool,
    },
    SigningOut,
    Code,
    Password {
        hint: String,
    },
    OtherDevice {
        link: String,
    },
    Ready,
    Unsupported(String),
    Closed,
}

// Authentication hints and device-confirmation URLs may contain sensitive data.
impl fmt::Debug for AuthStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connecting => "Connecting",
            Self::PhoneNumber => "PhoneNumber",
            Self::EmailAddress => "EmailAddress",
            Self::EmailCode { .. } => "EmailCode",
            Self::Registration { .. } => "Registration",
            Self::SigningOut => "SigningOut",
            Self::Code => "Code",
            Self::Password { .. } => "Password",
            Self::OtherDevice { .. } => "OtherDevice",
            Self::Ready => "Ready",
            Self::Unsupported(_) => "Unsupported",
            Self::Closed => "Closed",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub last_message: String,
    pub unread_count: i32,
    pub marked_unread: Option<bool>,
    /// Projected for the particular list snapshot, not a global pinned flag.
    pub pinned: Option<bool>,
    /// Observed supergroup forum capability; never inferred from its title.
    pub forum_available: Option<bool>,
    pub order: i64,
    pub can_send_text: Option<bool>,
    pub can_send_document: Option<bool>,
    pub can_send_photo: Option<bool>,
    pub can_send_video: Option<bool>,
    pub can_send_video_note: Option<bool>,
    pub can_send_photo_album: Option<bool>,
    pub can_send_sticker: Option<bool>,
    pub can_send_polls: Option<bool>,
    pub can_send_with_options: Option<bool>,
    pub can_send_reviewed_basic: bool,
    /// Native accessible regular non-contact in an unblocked private chat.
    pub can_add_contact: bool,
    /// Native known, ordinary, accessible private person; never inferred from title.
    pub can_block_user: bool,
    /// Explicit ordinary private-peer static photo history capability.
    pub can_view_profile_photos: bool,
    /// Native conversation kind; membership permission is checked on explicit open.
    pub member_kind: Option<members::MemberKind>,
}

/// Actual standard emoji count and the current user's choice from TDLib.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiReaction {
    pub emoji: String,
    pub total_count: u32,
    pub is_chosen: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReactionOperation {
    Add,
    Remove,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionChoice {
    pub emoji: String,
    pub operation: ReactionOperation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextDeliveryMode {
    Regular,
    Silent,
    Scheduled { send_date: i64, silent: bool },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextDeliveryLimits {
    pub token: u64,
    pub native_unix_time: i64,
    pub earliest_send_at: i64,
    pub latest_send_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextDeliveryOutcome {
    Sent,
    /// Acknowledged in the native scheduled queue, not recipient delivery.
    Scheduled {
        message_id: i64,
        send_date: i64,
    },
    Rejected(String),
    Unverified(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduledWhen {
    AtDate { send_date: i64, repeat_period: i32 },
    WhenOnline,
    VideoProcessing { send_date: i64 },
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduledStatus {
    Scheduled,
    Pending,
    Failed,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledMessage {
    pub message_id: i64,
    pub preview: String,
    pub when: ScheduledWhen,
    pub status: ScheduledStatus,
    /// Candidate from the actual native list and this-worker singleton receipt.
    /// Native edit permission is independently checked on request.
    pub may_edit_time: bool,
    /// Same-worker singleton candidate, not native removal permission.
    pub may_remove: bool,
}
/// Current exact native ordinary text and its safely composable spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditGrant {
    pub token: u64,
    pub text: String,
    pub spans: Vec<TextSpan>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextEditOutcome {
    /// Native server-completed response contains the exact reviewed edit.
    Saved,
    /// No native write was dispatched; a new explicit review is required.
    Rejected(String),
    /// Native dispatch occurred, but exact completion is not established.
    Unverified(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledTimeEditLimits {
    pub token: u64,
    pub old_send_date: i64,
    pub native_unix_time: i64,
    pub earliest_send_at: i64,
    pub latest_send_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduledTimeEditOutcome {
    /// Native acknowledgment plus exact committed scheduled readback; not delivery.
    Rescheduled {
        message_id: i64,
        send_date: i64,
    },
    Rejected(String),
    Unverified(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledRemovalGrant {
    pub token: u64,
    pub old_send_date: i64,
    pub native_unix_time: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduledRemovalOutcome {
    /// Native Ok plus complete returned scheduled-list absence. This is
    /// not proof that the item never delivered or that a server read was forced.
    AcknowledgedRemoval,
    Rejected(String),
    Unverified(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledList {
    pub messages: Vec<ScheduledMessage>,
    pub truncated: bool,
}
/// Actor-issued creation grant. The server's current option limit and
/// recipient's anonymity constraint are never inferred by the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollCreationLimits {
    pub token: u64,
    pub max_options: usize,
    pub anonymous_only: bool,
}
#[derive(Clone, PartialEq, Eq)]
pub struct PollQuizDraft {
    /// Strictly increasing zero-based positions in the submitted option vector.
    pub correct_option_ids: Vec<usize>,
    pub explanation: String,
}
#[derive(Clone, PartialEq, Eq)]
pub struct PollDraft {
    pub quiz: Option<PollQuizDraft>,
    pub question: String,
    pub options: Vec<String>,
    pub is_anonymous: bool,
    pub allows_multiple_answers: bool,
    pub allows_revoting: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PollCreationOutcome {
    Sent,
    Rejected(String),
    Unverified(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PollStopOutcome {
    Closed,
    Rejected(String),
    Unverified(String),
}
/// Native poll projection in presentation order. Opaque option IDs are
/// never the wire positions expected by setPollAnswer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollOption {
    pub id: String,
    pub text: String,
    pub is_chosen: Option<bool>,
    pub voter_count: Option<u32>,
    pub vote_percentage: Option<u8>,
    pub is_correct: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Poll {
    /// Candidate for a native edit-permission review, not stop authorization.
    pub may_request_stop: bool,
    pub id: String,
    /// Actor-scoped reviewed identity; zero for read-only snapshots.
    pub revision: u64,
    pub question: String,
    pub description: Option<String>,
    pub options: Vec<PollOption>,
    pub is_anonymous: bool,
    pub is_quiz: bool,
    pub allows_multiple_answers: bool,
    pub allows_revoting: bool,
    pub is_closed: bool,
    pub pending: bool,
    pub can_see_results: bool,
    /// Signed native right; never an authorization without fresh poll proof.
    pub can_get_voters: bool,
    pub total_voter_count: Option<u32>,
    pub explanation: Option<String>,
    pub restriction: Option<String>,
    pub can_vote: bool,
    pub can_change: bool,
    pub can_retract: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub chat_id: i64,
    pub timestamp: i64,
    pub outgoing: bool,
    pub sender: String,
    pub text: String,
    pub is_text: bool,
    pub formatting: TextFormatting,
    pub reply_to_id: Option<i64>,
    /// Loaded, ordinary contact display only; no native user identity.
    pub contact_card: Option<contact_card::Received>,
    /// Native post identity and reply count, not an accessibility grant.
    pub channel_post: bool,
    pub comment_count: Option<u32>,
    pub media: Option<media::MediaAttachment>,
    pub local_media: Option<media::LocalMedia>,
    pub static_location: Option<location::Received>,
    /// Native group/sender witness only; no inferred count, local path or permission.
    pub album: Option<received_album::AlbumMembership>,
    /// None means the interaction state is unknown or unsupported (e.g. tags).
    pub reactions: Option<Vec<EmojiReaction>>,
    pub poll: Option<Poll>,
    /// Display labels only; the native callback bytes never enter the UI.
    pub bot_keyboard: Option<bot_keyboard::Keyboard>,
}

impl Message {
    pub fn preview_text(&self) -> String {
        self.formatting.preview(&self.text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalSearchDestination {
    Message,
    Chat,
}
/// A display-only projection. Never contains hidden text, local paths or raw native messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalSearchHit {
    pub chat_id: i64,
    pub message_id: i64,
    pub chat_title: String,
    pub sender: String,
    pub timestamp: i64,
    pub outgoing: bool,
    pub preview: String,
    pub destination: GlobalSearchDestination,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAction {
    Edit,
    Delete,
}

/// Each TDLib chat list has independent order, loading and pagination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatList {
    Main,
    Archive,
    Folder(i32),
}
/// Bounded timed notification overrides; no arbitrary duration reaches TDLib.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuteDuration {
    Hour,
    EightHours,
    Day,
    Week,
}
impl MuteDuration {
    pub const ALL: [Self; 4] = [Self::Hour, Self::EightHours, Self::Day, Self::Week];
    pub const fn seconds(self) -> i32 {
        match self {
            Self::Hour => 3600,
            Self::EightHours => 8 * 3600,
            Self::Day => 86400,
            Self::Week => 7 * 86400,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hour => "1 hour",
            Self::EightHours => "8 hours",
            Self::Day => "1 day",
            Self::Week => "1 week",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationChoice {
    Mute,
    MuteFor(MuteDuration),
    Unmute,
    Default,
}
impl NotificationChoice {
    pub(crate) fn wire_mute_for(self) -> i32 {
        match self {
            Self::Mute => i32::MAX,
            Self::MuteFor(d) => d.seconds(),
            Self::Unmute | Self::Default => 0,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatOrganizationAction {
    MoveTo(ChatList),
    SetPinned(bool),
    MarkUnread,
    MarkRead,
    Notifications(NotificationChoice),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatOrganizationOutcome {
    /// TDLib accepted the command and a current chat snapshot was reconciled.
    Applied,
    /// TDLib accepted the command, but its current projection could not be refreshed.
    AcceptedNeedsRefresh,
    Failed(String),
}
/// A visible destination must belong to the selected list or exact current
/// server-search generation. A chat identifier alone is not a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardTargetOrigin {
    Listed(ChatList),
    Search { generation: u64 },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: i32,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStorage {
    EncryptedLocalKey,
}
/// Read-only inspection. ExistingWithoutKey is intentionally ambiguous:
/// it may be a legacy profile or a previously keyed profile with a lost key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageState {
    Fresh,
    KeyPresent,
    ExistingWithoutKey,
}
pub fn inspect_session_storage(path: &std::path::Path) -> Result<StorageState, String> {
    inspect_session_storage_for_dc(path, DcMode::Production)
}
/// Validate lane namespace and canonical directory ancestry without opening a
/// session, inspecting its database, or creating any files.
pub fn validate_session_path_for_dc(path: &std::path::Path, mode: DcMode) -> Result<(), String> {
    storage::validate_dc_path(path, mode)
}
pub fn inspect_session_storage_for_dc(
    path: &std::path::Path,
    mode: DcMode,
) -> Result<StorageState, String> {
    storage::inspect_for_dc(path, mode)
}

#[derive(Clone)]
pub enum Event {
    FolderCreation(folder_creation::Event),
    GroupCreation(group_creation::Event),
    MemberAdd(member_add::Event),
    ProfilePhotos(profile_photos::Event),
    PollVoters(poll_voters::Event),
    Quote(quote::Event),
    ContactCard(contact_card::Event),
    StaticLocation(location::Event),
    CacheRemoval(media::cache_removal::Event),
    ProfileSwitchRejected {
        generation: u64,
        reason: String,
    },
    AlbumUpload(album_upload::Event),
    StickerPicker(sticker_picker::Event),
    Sponsored(sponsored::Event),
    SponsoredPeers(sponsored_peers::Event),
    VideoUpload(video_upload::Event),
    TextDeliveryReady {
        chat_id: i64,
        generation: u64,
        result: Result<TextDeliveryLimits, String>,
    },
    TextDeliveryResult {
        chat_id: i64,
        generation: u64,
        token: u64,
        outcome: TextDeliveryOutcome,
    },
    ScheduledMessages {
        chat_id: i64,
        generation: u64,
        result: Result<ScheduledList, String>,
    },
    ScheduledTimeEditReady {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        result: Result<ScheduledTimeEditLimits, String>,
    },
    ScheduledTimeEditResult {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        token: u64,
        outcome: ScheduledTimeEditOutcome,
    },
    ScheduledRemovalReady {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        result: Result<ScheduledRemovalGrant, String>,
    },
    ScheduledRemovalResult {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        token: u64,
        outcome: ScheduledRemovalOutcome,
    },

    Voice(voice::Update),
    PrivateDrafts(drafts::DraftEvent),
    CloudDraft(cloud_draft::Event),
    PollStopReady {
        chat_id: i64,
        message_id: i64,
        poll_id: String,
        revision: u64,
        generation: u64,
        result: Result<u64, String>,
    },
    PollStopResult {
        chat_id: i64,
        message_id: i64,
        poll_id: String,
        revision: u64,
        generation: u64,
        token: u64,
        outcome: PollStopOutcome,
    },
    Typing(typing::Event),
    ReadReceipts(read_receipts::Event),
    MessageReadDate(message_read_date::Event),
    BotKeyboard(bot_keyboard::Event),
    ContentOpen(content_open::Event),
    MediaExportPermission {
        ticket: u64,
        chat_id: i64,
        message_id: i64,
        file_id: i32,
        result: Result<media::LocalMedia, String>,
    },
    PollCreationReady {
        chat_id: i64,
        generation: u64,
        result: Result<PollCreationLimits, String>,
    },
    PollCreationResult {
        chat_id: i64,
        generation: u64,
        token: u64,
        outcome: PollCreationOutcome,
    },
    DesktopNotificationConfig {
        generation: u64,
        enabled: bool,
        result: Result<(), String>,
    },
    DesktopNotification(notification::Update),
    Forum(forum::ForumEvent),
    Thread(thread::ThreadEvent),
    ChatOrganization {
        chat_id: i64,
        list: ChatList,
        generation: u64,
        actions: Vec<ChatOrganizationAction>,
    },
    ChatOrganizationFailed {
        chat_id: i64,
        list: ChatList,
        generation: u64,
        reason: String,
    },
    ChatOrganizationResult {
        chat_id: i64,
        list: ChatList,
        generation: u64,
        action: ChatOrganizationAction,
        outcome: ChatOrganizationOutcome,
    },
    Contacts(contact::ContactEvent),
    Members(members::MemberEvent),
    GroupInfo(group_info::Event),
    ContactManagement(contact::ManageEvent),
    Settings(settings::SettingsEvent),
    BlockUser(blocked::BlockUserEvent),
    SessionStorage(SessionStorage),
    SignOutResult(Result<(), String>),
    Folders {
        folders: Vec<Folder>,
        main_position: usize,
    },
    ListChats {
        list: ChatList,
        chats: Vec<Chat>,
        has_more: bool,
        loading: bool,
    },
    ListFailed {
        list: ChatList,
        reason: String,
    },
    OpenChatDetails(Chat),
    ChatSearch {
        generation: u64,
        query: String,
        chats: Vec<Chat>,
    },
    DateJumpResult {
        generation: u64,
        chat_id: i64,
        cutoff: DateJumpCutoff,
        result: Result<DateJumpAnchor, String>,
    },
    MessageSearch {
        generation: u64,
        chat_id: i64,
        filter: MessageSearchFilter,
        query: String,
        messages: Vec<Message>,
        next_from_message_id: i64,
    },
    GlobalMessageSearch {
        generation: u64,
        query: String,
        hits: Vec<GlobalSearchHit>,
        chats: Vec<Chat>,
        next_offset: String,
        limited: bool,
    },
    GlobalSearchHitInvalidated {
        generation: u64,
        chat_id: i64,
        message_id: i64,
    },
    GlobalSearchInvalidated {
        generation: u64,
        reason: String,
    },
    GlobalSearchOpenFailed {
        generation: u64,
        chat_id: i64,
        message_id: i64,
        reason: String,
    },
    SearchFailed {
        generation: u64,
        chat_id: Option<i64>,
        reason: String,
    },
    /// A successful getChatHistory request, not a live timeline snapshot.
    HistorySettled {
        chat_id: i64,
        from_message_id: i64,
    },
    MessageAnchor {
        chat_id: i64,
        message_id: i64,
    },
    MessageActions {
        chat_id: i64,
        message_id: i64,
        can_reply: bool,
        can_edit: bool,
        can_forward: bool,
        can_react: bool,
        can_comments: bool,
        can_read_date: bool,
        delete_self: bool,
        delete_all: bool,
    },
    /// Actual TDLib vote acknowledgement or rejection, never a new count.
    PollVoteResult {
        chat_id: i64,
        message_id: i64,
        poll_id: String,
        revision: u64,
        result: Result<(), String>,
    },
    ReactionsReady {
        token: u64,
        chat_id: i64,
        message_id: i64,
        choices: Vec<ReactionChoice>,
    },
    /// An actual RPC acknowledgement or rejection, never proof of new counts.
    /// Counts/selection change only via authoritative Message projections.
    ReactionResult {
        token: u64,
        chat_id: i64,
        message_id: i64,
        emoji: Option<String>,
        result: Result<(), String>,
    },
    ForwardReady {
        token: u64,
        source_chat_id: i64,
        message_id: i64,
    },
    ForwardTargetReady {
        token: u64,
        source_chat_id: i64,
        message_id: i64,
        target_chat: Chat,
    },
    /// Success means the matching native terminal send update, not RPC acceptance.
    ForwardResult {
        token: u64,
        source_chat_id: i64,
        message_id: i64,
        target_chat_id: Option<i64>,
        result: Result<(), String>,
    },
    ActionsFailed {
        chat_id: i64,
        message_id: i64,
        reason: String,
    },
    ActionResult {
        chat_id: i64,
        message_id: i64,
        action: MessageAction,
        result: Result<(), String>,
    },
    TextEditReady {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        result: Result<TextEditGrant, String>,
    },
    TextEditResult {
        chat_id: i64,
        message_id: i64,
        generation: u64,
        token: u64,
        outcome: TextEditOutcome,
    },
    Auth(AuthStage),
    Chats(Vec<Chat>),
    ChatPage {
        has_more: bool,
    },
    Messages {
        chat_id: i64,
        messages: Vec<Message>,
        replace: bool,
        has_more: bool,
    },
    Message(Message),
    Error(String),
    Sent {
        chat_id: i64,
    },
    SendFailed {
        chat_id: i64,
        reason: String,
    },
    HistoryFailed {
        chat_id: i64,
        reason: String,
    },
    MediaFailed {
        chat_id: i64,
        message_id: i64,
        file_id: i32,
        generation: u64,
        cancel: bool,
        reason: String,
    },
    /// A cancel RPC was accepted, not proof the native transfer stopped.
    MediaCancelAccepted {
        chat_id: i64,
        message_id: i64,
        file_id: i32,
        generation: u64,
    },
    /// Exact actor-owned download settled by a native file-state observation.
    /// Does not prove the local file is available for saving or playback.
    MediaDownloadSettled {
        chat_id: i64,
        message_id: i64,
        file_id: i32,
        generation: u64,
    },
    /// Native sendMessage/file-state response, never an inferred upload.
    PhotoTransfer {
        chat_id: i64,
        transfer: media::FileTransfer,
    },
    DocumentTransfer {
        chat_id: i64,
        transfer: media::FileTransfer,
    },
    Connection(String),
}

pub fn start(options: Options) -> Result<Backend, String> {
    transport::start(options, None)
}
/// Validate only the local lane and its directory ancestry; never open an
/// inactive account database while listing profile choices.
pub fn validate_local_profile_parent(path: &std::path::Path, mode: DcMode) -> Result<(), String> {
    storage::validate_local_parent(path, mode)
}
pub fn select_local_profile(
    path: &std::path::Path,
    mode: DcMode,
    require_absent: bool,
) -> Result<LocalProfileSelection, String> {
    storage::select(path, mode, require_absent)
}
pub fn validate_local_profile(
    selection: &LocalProfileSelection,
    path: &std::path::Path,
    mode: DcMode,
) -> Result<(), String> {
    storage::validate_selection(selection, path, mode)
}
pub fn start_selected(
    options: Options,
    selection: LocalProfileSelection,
) -> Result<Backend, String> {
    transport::start(options, Some(selection))
}
