//! A picker selection is a review draft, not consent to upload. Downloads and
//! their controls belong to the message that initiated them, not just a file ID.
use crate::{desktop::Desktop, message_actions::Target};
use gpui_kit::{
    assets::IconName as AssetIcon,
    component::{
        button::*,
        input::{Textarea, TextareaState},
        label::Label,
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use telegram_core::{
    AuthStage, Command, Message,
    media::{
        FileTransfer, MediaAttachment, MediaKind, SelectedAttachment, SelectedVideo,
        SendAttachmentKind,
    },
    video_upload::{Command as VC, Event as VE, Outcome as VO, Permit},
};

#[path = "album_ui.rs"]
mod album_ui;
#[path = "sticker_picker_ui.rs"]
mod sticker_picker_ui;

gpui_kit::assets::icon_assets!(
    MediaIcons,
    [
        Paperclip,
        Image,
        Film,
        Music,
        Sticker,
        Video,
        Download,
        ChartNoAxesColumnIncreasing,
        Plus,
        X
    ]
);

pub(crate) struct SedgeAssets;
impl AssetSource for SedgeAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match MediaIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut names = gpui_kit::assets::Assets.list(path)?;
        names.extend(MediaIcons.list(path)?);
        Ok(names)
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) struct MediaTarget {
    pub chat: i64,
    pub message: i64,
    pub file: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransferIntent {
    Requested,
    CancelRequested,
}
#[derive(Clone, Copy)]
struct DownloadIntent {
    generation: u64,
    intent: TransferIntent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerKind {
    Document,
    Photo,
    Video,
    Note,
}
impl PickerKind {
    fn media(self) -> MediaKind {
        match self {
            Self::Document => MediaKind::Document,
            Self::Photo => MediaKind::Photo,
            Self::Video => MediaKind::Video,
            Self::Note => MediaKind::VideoNote,
        }
    }
    fn prompt(self) -> &'static str {
        match self {
            Self::Document => "Attach document",
            Self::Photo => "Attach JPEG photo",
            Self::Video => "Attach MP4 video",
            Self::Note => "Choose a silent, pre-cropped video note",
        }
    }
}
struct ReviewImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}
#[derive(Clone)]
enum PickedProof {
    Standard(SelectedAttachment),
    Video(SelectedVideo),
}
impl PickedProof {
    fn media_kind(&self) -> MediaKind {
        match self {
            Self::Standard(p) => p.media_kind(),
            Self::Video(p) => p.media_kind(),
        }
    }
    fn size(&self) -> u64 {
        match self {
            Self::Standard(p) => p.size(),
            Self::Video(p) => p.size(),
        }
    }
}
struct UiVideoPermit(Permit);
impl Drop for UiVideoPermit {
    fn drop(&mut self) {
        self.0.revoke();
    }
}
enum VideoReview {
    NeedsReview,
    Checking {
        generation: u64,
        lease: UiVideoPermit,
    },
    Ready {
        generation: u64,
        token: u64,
        lease: UiVideoPermit,
    },
    Submitted {
        generation: u64,
        token: u64,
        lease: UiVideoPermit,
        cancel_requested: bool,
    },
    Unverified {
        generation: u64,
        token: u64,
    },
}
impl VideoReview {
    fn generation(&self) -> Option<u64> {
        match self {
            Self::Checking { generation, .. }
            | Self::Ready { generation, .. }
            | Self::Submitted { generation, .. }
            | Self::Unverified { generation, .. } => Some(*generation),
            _ => None,
        }
    }
    fn matches(&self, generation: u64, token: u64) -> bool {
        matches!(self,Self::Ready{generation:g,token:t,..}
            |Self::Submitted{generation:g,token:t,..}|Self::Unverified{generation:g,token:t}
            if *g==generation && *t==token)
    }
}
struct AttachmentDraft {
    proof: PickedProof,
    video_review: Option<VideoReview>,
    note_focus: Option<FocusHandle>,
    name: String,
    preview: Option<ReviewImage>,
    caption: Entity<TextareaState>,
    _caption_change: Subscription,
    sending: bool,
    progress: Option<FileTransfer>,
}

#[derive(Default)]
pub(crate) struct Attachments {
    drafts: HashMap<i64, AttachmentDraft>,
    albums: HashMap<i64, album_ui::AlbumDraft>,
    stickers: sticker_picker_ui::StickerPicker,
    album_sequence: u64,
    errors: HashMap<i64, String>,
    /// Unique picker ID plus destination. Closing a view invalidates old callbacks.
    picker: Option<(u64, i64)>,
    picker_sequence: u64,
    video_sequence: u64,
    picker_pending: Option<(u64, u64)>,
    downloads: HashMap<MediaTarget, DownloadIntent>,
    download_sequence: u64,
    transfer_errors: HashMap<MediaTarget, String>,
}

pub(crate) fn bytes(n: u64) -> String {
    for (step, unit) in [(1_u64 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")] {
        if n >= step {
            return format!("{:.1} {unit}", n as f64 / step as f64);
        }
    }
    format!("{n} B")
}
fn total(file: &FileTransfer) -> Option<String> {
    file.size
        .map(bytes)
        .or_else(|| file.expected_size.map(|n| format!("about {}", bytes(n))))
}
fn kind_info(kind: MediaKind) -> (&'static str, AssetIcon) {
    match kind {
        MediaKind::Document => ("Document", AssetIcon::FileText),
        MediaKind::Photo => ("Photo", AssetIcon::Image),
        MediaKind::Video => ("Video", AssetIcon::Video),
        MediaKind::VideoNote => ("Video message", AssetIcon::Video),
        MediaKind::Audio => ("Audio", AssetIcon::Music),
        MediaKind::VoiceNote => ("Voice message", AssetIcon::Mic),
        MediaKind::Sticker => ("Sticker", AssetIcon::Sticker),
        MediaKind::Animation => ("Animation", AssetIcon::Film),
    }
}
fn display_name(name: &str) -> String {
    // Strip direction overrides and control characters: a filename is a label,
    // never executable content or a path to be resolved by the renderer.
    name.chars().filter(|c| !c.is_control() && !matches!(c, '\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect()
}
fn caption_valid(caption: &str) -> bool {
    !caption.contains('\0') && caption.chars().count() <= 1024
}

impl Attachments {
    pub(crate) fn switch_busy(&self) -> bool {
        self.active_transfers()
            || self.stickers.switch_busy()
            || !self.drafts.is_empty()
            || !self.albums.is_empty()
            || self.picker.is_some()
    }

    pub(crate) fn download_pending_file(&self, file: i32) -> bool {
        self.downloads.keys().any(|target| target.file == file)
    }
    pub(crate) fn active_transfers(&self) -> bool {
        self.picker_in_progress()
            || self.video_review_active()
            || self.albums.values().any(|d| d.active_work())
            || self.stickers.work_active()
            || !self.downloads.is_empty()
            || self.drafts.values().any(|d| d.sending)
    }
    pub(crate) fn blocks_typing(&self, chat: i64) -> bool {
        self.reviewing(chat)
            || self.stickers.active()
            || self.picker.is_some()
            || self.picker_pending.is_some()
    }
    pub(crate) fn choosing_file(&self) -> bool {
        self.picker_pending.is_some()
    }
    pub(crate) fn sending(&self, chat: i64) -> bool {
        self.drafts.get(&chat).is_some_and(|d| d.sending)
            || self.albums.get(&chat).is_some_and(|d| d.sending())
            || self.stickers.sending(chat)
    }
    pub(crate) fn reviewing(&self, chat: i64) -> bool {
        self.drafts.contains_key(&chat)
            || self.albums.contains_key(&chat)
            || self.stickers.reviewing(chat)
    }
    pub(crate) fn video_review_active(&self) -> bool {
        self.drafts.values().any(|d| {
            matches!(
                &d.video_review,
                Some(VideoReview::Checking { .. } | VideoReview::Ready { .. })
            )
        })
    }
    pub(crate) fn video_work_active(&self) -> bool {
        self.video_review_active()
            || self
                .drafts
                .values()
                .any(|d| d.sending && d.video_review.is_some())
    }
    pub(crate) fn video_blocks_person_in(&self, chat: i64) -> bool {
        self.video_review_active()
            || self
                .drafts
                .get(&chat)
                .is_some_and(|d| d.sending && d.video_review.is_some())
    }
    pub(crate) fn picker_in_progress(&self) -> bool {
        self.picker_pending.is_some()
    }
    pub(crate) fn invalidate_picker(&mut self) {
        self.picker = None;
    }
    fn revoke_video_reviews(&mut self) -> Vec<(i64, u64)> {
        let mut out = Vec::new();
        for (&chat, draft) in &mut self.drafts {
            let Some(review) = draft.video_review.as_mut() else {
                continue;
            };
            match review {
                VideoReview::Checking { generation, .. }
                | VideoReview::Ready { generation, .. } => {
                    out.push((chat, *generation));
                    *review = VideoReview::NeedsReview;
                }
                VideoReview::Submitted {
                    generation,
                    lease,
                    cancel_requested,
                    ..
                } if !*cancel_requested => {
                    lease.0.revoke();
                    *cancel_requested = true;
                    out.push((chat, *generation));
                }
                _ => {}
            }
        }
        out
    }
    pub(crate) fn focus_caption(
        &self,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> bool {
        if let Some(draft) = self.albums.get(&chat) {
            draft.caption.update(cx, |s, cx| s.focus(w, cx));
            true
        } else if let Some(draft) = self.drafts.get(&chat) {
            if let Some(focus) = &draft.note_focus {
                focus.focus(w, cx);
            } else {
                draft.caption.update(cx, |s, cx| s.focus(w, cx));
            }
            true
        } else {
            false
        }
    }
    pub(crate) fn attachment_outcome(&mut self, chat: i64, failure: Option<String>) -> bool {
        let Some(draft) = self
            .drafts
            .get_mut(&chat)
            .filter(|d| d.sending && d.video_review.is_none())
        else {
            return false;
        };
        if let Some(reason) = failure {
            draft.sending = false;
            draft.progress = None;
            self.errors.insert(chat, reason);
        } else {
            self.drafts.remove(&chat);
            self.errors.remove(&chat);
        }
        true
    }
    pub(crate) fn upload_progress(&mut self, chat: i64, kind: MediaKind, transfer: FileTransfer) {
        if let Some(draft) = self
            .drafts
            .get_mut(&chat)
            .filter(|d| d.sending && d.proof.media_kind() == kind)
        {
            if draft
                .progress
                .as_ref()
                .is_none_or(|old| old.id == transfer.id)
            {
                draft.progress = Some(transfer)
            }
        }
    }
    pub(crate) fn cancel_accepted(&mut self, target: MediaTarget, generation: u64) {
        if let Some(d) = self
            .downloads
            .get_mut(&target)
            .filter(|d| d.generation == generation)
        {
            d.intent = TransferIntent::CancelRequested;
        }
    }
    /// True only for an exact native owner release; a previous local proof
    /// cannot become authorized merely because this terminal event arrived.
    pub(crate) fn download_settled(&mut self, target: MediaTarget, generation: u64) -> bool {
        if self
            .downloads
            .get(&target)
            .is_some_and(|d| d.generation == generation)
        {
            self.downloads.remove(&target);
            self.transfer_errors.remove(&target);
            true
        } else {
            false
        }
    }
    pub(crate) fn failed(
        &mut self,
        target: MediaTarget,
        generation: u64,
        cancel: bool,
        reason: String,
    ) -> bool {
        if let Some(d) = self
            .downloads
            .get_mut(&target)
            .filter(|d| d.generation == generation)
        {
            if cancel {
                d.intent = TransferIntent::Requested;
            } else {
                self.downloads.remove(&target);
            }
            self.transfer_errors.insert(target, reason);
            !cancel
        } else {
            false
        }
    }
    pub(crate) fn observe(&mut self, m: &Message) {
        let keep = |k: &MediaTarget| {
            k.chat != m.chat_id
                || k.message != m.id
                || m.media.as_ref().is_some_and(|a| {
                    a.file().id == k.file
                        && !a.file().download_completed
                        && a.can_save()
                        && a.file().can_be_downloaded
                })
        };
        // Only an exact actor-owned terminal event releases a download. A
        // projected row or a navigation change is not native transfer proof.
        self.transfer_errors.retain(|k, _| keep(k));
    }
}

impl Desktop {
    fn can_attach_kind(&self, chat: i64, kind: MediaKind, cx: &App) -> bool {
        let inbox = self.inbox.read(cx);
        let allowed = match kind {
            MediaKind::Photo => inbox.delegate().can_send_photo(chat),
            MediaKind::Document => inbox.delegate().can_send_document(chat),
            MediaKind::Video => inbox.delegate().can_send_video(chat),
            MediaKind::VideoNote => inbox.delegate().can_send_video_note(chat),
            _ => None,
        };
        self.stage == Some(AuthStage::Ready)
            && !self.disconnecting
            && !self.is_closing()
            && self.conversation.chat_id == Some(chat)
            && allowed == Some(true)
            && !self.conversation.is_sending(chat)
            && !self.quote_ui.busy_in(chat)
            && !self.message_tools.intents.contains_key(&chat)
            && !self.edit_request_in(chat)
            && !self
                .message_tools
                .edits_pending
                .iter()
                .any(|t| t.chat == chat)
            && !self.account.signout_pending
            && !self.settings.visible()
            && !self.scoped_history_active()
            && !self.member_overview.active()
            && !self.group_info.active()
            && !self.scoped_chat_busy(chat)
            && !self.forwarding.active()
            && !self.reactions.active()
            && !self.poll_creation.modal_active()
            && !self.voice_recorder.modal_active()
            && !self.voice_recorder.sending(chat)
            && !self.poll_stop.modal_active()
            && (!matches!(kind, MediaKind::Video | MediaKind::VideoNote)
                || (telegram_core::video::available()
                    && !self.attachments.album_review_active()
                    && !self.attachments.album_sending(chat)
                    && !self.contacts.export_scope_blocked()
                    && !self.contact_management.busy()
                    && !self.block_user.busy()
                    && !self.text_delivery.submitted_in(chat)
                    && self.discovery.search.is_none()
                    && !self.exports.busy()
                    && !self.poll_creation.submitted_in(chat)
                    && !self.poll_stop.blocks_typing(chat)
                    && !self.polls.blocks_typing(chat)))
            && !self.text_delivery.modal_active()
    }
    fn may_select(&self, chat: i64, kind: PickerKind, cx: &App) -> bool {
        self.can_attach_kind(chat, kind.media(), cx)
            && !self.exports.busy()
            && !self.attachments.reviewing(chat)
            && !self.attachments.sticker_picker_active()
            && self.attachments.picker_pending.is_none()
            && (kind != PickerKind::Photo
                || self
                    .attachments
                    .drafts
                    .values()
                    .filter(|d| d.proof.media_kind() == MediaKind::Photo)
                    .count()
                    < 8)
            && (!matches!(kind, PickerKind::Video | PickerKind::Note)
                || self
                    .attachments
                    .drafts
                    .values()
                    .filter(|d| d.video_review.is_some())
                    .count()
                    < 4)
    }
    pub(crate) fn choose_document(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_attachment(chat, PickerKind::Document, w, cx)
    }
    fn choose_photo(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_attachment(chat, PickerKind::Photo, w, cx)
    }
    fn choose_attachment(
        &mut self,
        chat: i64,
        kind: PickerKind,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.exports.busy() || !self.may_select(chat, kind, cx) || w.has_active_dialog(cx) {
            return;
        }
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.stop_outgoing_typing();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        let token = self.attachments.picker_sequence.wrapping_add(1);
        self.attachments.picker_sequence = token;
        let epoch = self.session_id();
        self.attachments.picker = Some((token, chat));
        self.attachments.picker_pending = Some((epoch, token));
        self.attachments.errors.remove(&chat);
        self.suspend_sponsored(cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(kind.prompt().into()),
        });
        let executor = cx.background_executor().clone();
        cx.spawn_in(w, async move |view, acx| {
            let result = match picked.await {
                Ok(Ok(None)) => Ok(None),
                Ok(Ok(Some(mut items))) if items.len() == 1 => {
                    let path = items.remove(0);
                    executor
                        .spawn(async move { picked_attachment(path, kind).map(Some) })
                        .await
                }
                Ok(Ok(Some(_))) => Err("Choose exactly one file."),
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
                if this.can_attach_kind(chat, kind.media(), cx)
                    && !this.attachments.reviewing(chat)
                    && !w.has_active_dialog(cx)
                {
                    match result {
                        Ok(Some((name, proof, preview))) => {
                            this.install_attachment_review(chat, name, proof, preview, w, cx)
                        }
                        Err(reason) => {
                            this.attachments.errors.insert(chat, reason.into());
                        }
                        Ok(None) => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn install_attachment_review(
        &mut self,
        chat: i64,
        name: String,
        proof: PickedProof,
        preview: Option<ReviewImage>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let caption = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .placeholder("Add a caption (optional)")
        });
        let change = cx.observe(&caption, |_, _, cx| cx.notify());
        let video_review =
            matches!(proof, PickedProof::Video(_)).then_some(VideoReview::NeedsReview);
        let note_focus =
            (proof.media_kind() == MediaKind::VideoNote).then(|| cx.focus_handle().tab_stop(true));
        self.attachments.drafts.insert(
            chat,
            AttachmentDraft {
                name,
                proof,
                video_review,
                note_focus,
                preview,
                caption,
                _caption_change: change,
                sending: false,
                progress: None,
            },
        );
        self.attachments.focus_caption(chat, w, cx);
        if self
            .attachments
            .drafts
            .get(&chat)
            .is_some_and(|d| d.video_review.is_some())
        {
            self.review_video(chat, w, cx);
        }
        cx.notify();
    }
    #[cfg(all(test, feature = "ui-tests", unix))]
    pub(crate) fn review_photo_fixture(
        &mut self,
        chat: i64,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !self.may_select(chat, PickerKind::Photo, cx) {
            return Err("Photo fixture cannot be reviewed.");
        }
        let (name, proof, preview) = picked_attachment(path, PickerKind::Photo)?;
        self.install_attachment_review(chat, name, proof, preview, w, cx);
        Ok(())
    }
    fn choose_attachment_kind(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if self.exports.busy()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || (!self.may_select(chat, PickerKind::Document, cx)
                && !self.may_select(chat, PickerKind::Photo, cx)
                && !self.may_select(chat, PickerKind::Video, cx)
                && !self.may_select(chat, PickerKind::Note, cx)
                && !self.may_create_poll(chat, cx)
                && !self.may_select_album(chat, cx)
                && !self.may_select_sticker(chat, cx)
                && !self.may_contact_card(chat, cx)
                && !self.may_share_location(chat, cx))
        {
            return;
        }
        self.interrupt_content_open();
        self.interrupt_read_receipts();
        self.stop_outgoing_typing();
        self.dismiss_audio(cx);
        self.dismiss_video(w, cx);
        let owner = cx.weak_entity();
        let session = self.session_id();
        self.suspend_sponsored(cx);
        w.open_dialog(cx,move|dialog,w,cx|{
            let document=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_select(chat,PickerKind::Document,cx));
            let photo=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_select(chat,PickerKind::Photo,cx));
            let video=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_select(chat,PickerKind::Video,cx));
            let note=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_select(chat,PickerKind::Note,cx));
            let note_allowed=telegram_core::video::available()&&owner.upgrade().is_some_and(|v|v.read(cx).inbox.read(cx).delegate().can_send_video_note(chat)==Some(true));
            let note_owner=owner.clone();
            let video_allowed=telegram_core::video::available()&&owner.upgrade().is_some_and(|v|v.read(cx).inbox.read(cx).delegate().can_send_video(chat)==Some(true));
            let album=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_select_album(chat,cx));
            let album_allowed=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).inbox.read(cx).delegate().can_send_photo_album(chat)==Some(true));
            let sticker=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_select_sticker(chat,cx));
            let sticker_allowed=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).sticker_catalog_available(chat,cx));
            let poll=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_create_poll(chat,cx));
            let card=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_contact_card(chat,cx));
            let card_owner=owner.clone();
            let poll_allowed=owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).inbox.read(cx).delegate().can_send_polls(chat)==Some(true));
            let album_owner=owner.clone();let doc_owner=owner.clone();let photo_owner=owner.clone();let video_owner=owner.clone();let poll_owner=owner.clone();let sticker_owner=owner.clone();
            let height=px((f32::from(w.bounds().size.height)-190.).clamp(180.,440.));
            dialog.title("Attach").width(px(380.)).child(div().w_full().max_h(height).overflow_y_scrollbar().child(v_flex().gap_2()
                .child(Button::new("choose-document").label("Document").icon(AssetIcon::FileText).disabled(!document).on_click(move|_,w,cx|{
                    let _=doc_owner.update(cx,|this,cx|{if this.session_id()==session&&this.may_select(chat,PickerKind::Document,cx){w.close_dialog(cx);this.choose_document(chat,w,cx)}});
                }))
                .child(Button::new("choose-photo").label("JPEG photo").icon(AssetIcon::Image).disabled(!photo).on_click(move|_,w,cx|{
                    let _=photo_owner.update(cx,|this,cx|{if this.session_id()==session&&this.may_select(chat,PickerKind::Photo,cx){w.close_dialog(cx);this.choose_photo(chat,w,cx)}});
                }))
                .when(album_allowed,|v|v.child(Button::new("choose-album").label("JPEG photo album").icon(AssetIcon::Image).disabled(!album)
                    .on_click(move|_,w,cx|{let _=album_owner.update(cx,|this,cx|{if this.session_id()==session&&this.may_select_album(chat,cx){w.close_dialog(cx);this.choose_album(chat,w,cx)}}); })))
                .when(video_allowed,|v|v.child(Button::new("choose-video").label("MP4 video").icon(AssetIcon::Video).disabled(!video)
                    .on_click(move|_,w,cx|{let _=video_owner.update(cx,|this,cx|{
                        if this.session_id()==session&&this.may_select(chat,PickerKind::Video,cx){w.close_dialog(cx);this.choose_attachment(chat,PickerKind::Video,w,cx)}
                    });})))
                .when(note_allowed,|v|v.child(Button::new("choose-video-note").label("Video note…").icon(AssetIcon::Video).disabled(!note)
                    .on_click(move|_,w,cx|{let _=note_owner.update(cx,|this,cx|{
                        if this.session_id()==session&&this.may_select(chat,PickerKind::Note,cx){w.close_dialog(cx);this.choose_attachment(chat,PickerKind::Note,w,cx)}
                    });})))
                .when(sticker_allowed,|v|v.child(Button::new("choose-stickers").label("Stickers…").icon(AssetIcon::Sticker).disabled(!sticker)
                    .on_click(move|_,w,cx|{let _=sticker_owner.update(cx,|this,cx|{if this.session_id()==session&&this.may_select_sticker(chat,cx){w.close_dialog(cx);this.open_sticker_picker(chat,w,cx)}}); })))
                .when(card,|v|v.child(Button::new("choose-contact-card").label("Contact card…").on_click(move|_,w,cx|{let _=card_owner.update(cx,|this,cx|{if this.session_id()==session&&this.may_contact_card(chat,cx){w.close_dialog(cx);this.open_contact_card(chat,w,cx);}}); })))
                .when(owner.upgrade().is_some_and(|v|v.read(cx).session_id()==session&&v.read(cx).may_share_location(chat,cx)),|v|{let weak=owner.clone();v.child(Button::new("choose-location").label("Static location…").on_click(move|_,w,cx|{
                    let _=weak.update(cx,|app,cx|if app.session_id()==session&&app.may_share_location(chat,cx){w.close_dialog(cx);app.start_location(chat,w,cx);});
                }))})
                .when(poll_allowed,|v|v.child(Button::new("choose-poll").label("Poll…").icon(AssetIcon::ChartNoAxesColumnIncreasing).disabled(!poll)
                    .on_click(move|_,w,cx|{let _=poll_owner.update(cx,|this,cx|{
                        if this.session_id()==session&&this.may_create_poll(chat,cx){w.close_dialog(cx);this.start_poll_creation(chat,w,cx)}
                    });})))
                .when(video,|v|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child("MP4 H.264, up to 8 MiB and 720p.")))
                .when(photo,|v|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Photos currently support JPEG only, up to 10 MB. Other files can be sent as documents.")))
                .child(h_flex().justify_end().child(Button::new("cancel-attachment-type").ghost().label("Cancel").on_click(|_,w,cx|w.close_dialog(cx))))))
        });
    }
    pub(crate) fn send_document(&mut self, chat: i64, cx: &mut Context<Self>) {
        self.send_attachment(chat, MediaKind::Document, cx)
    }
    pub(crate) fn send_photo(&mut self, chat: i64, cx: &mut Context<Self>) {
        self.send_attachment(chat, MediaKind::Photo, cx)
    }
    fn send_attachment(&mut self, chat: i64, kind: MediaKind, cx: &mut Context<Self>) {
        if !self.can_attach_kind(chat, kind, cx)
            || self.poll_creation.submitted_in(chat)
            || self.text_delivery.submitted_in(chat)
        {
            return;
        }
        let Some(draft) = self
            .attachments
            .drafts
            .get(&chat)
            .filter(|d| !d.sending && d.proof.media_kind() == kind)
        else {
            return;
        };
        let caption = draft.caption.read(cx).value().to_string();
        if !caption_valid(&caption) {
            return;
        }
        let PickedProof::Standard(attachment) = draft.proof.clone() else {
            return;
        };
        let command = if kind == MediaKind::Photo {
            Command::SendPhoto {
                chat_id: chat,
                attachment,
                caption,
            }
        } else {
            Command::SendDocument {
                chat_id: chat,
                attachment,
                caption,
            }
        };
        if self.command(command, cx) {
            self.attachments.drafts.get_mut(&chat).unwrap().sending = true;
            self.attachments.errors.remove(&chat);
            cx.notify();
        }
    }
    fn cancel_document(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if self.scoped_history_active()
            || self.settings.visible()
            || self.conversation.chat_id != Some(chat)
            || self.attachments.drafts.get(&chat).is_none_or(|d| d.sending)
        {
            return;
        }
        let generation = self
            .attachments
            .drafts
            .get(&chat)
            .and_then(|d| d.video_review.as_ref())
            .and_then(VideoReview::generation);
        self.attachments.drafts.remove(&chat);
        if let Some(generation) = generation {
            let _ = self.command(
                Command::VideoUpload(VC::Cancel {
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
    pub(crate) fn attachment_button(&self, chat: i64, cx: &mut Context<Self>) -> Button {
        Button::new("attach-document")
            .ghost()
            .icon(AssetIcon::Paperclip)
            .tooltip("Attach…")
            .accessibility_label("Attach")
            .disabled(
                self.exports.busy()
                    || (!self.may_select(chat, PickerKind::Document, cx)
                        && !self.may_select(chat, PickerKind::Photo, cx)
                        && !self.may_select(chat, PickerKind::Video, cx)
                        && !self.may_select(chat, PickerKind::Note, cx)
                        && !self.may_create_poll(chat, cx)
                        && !self.may_select_album(chat, cx)
                        && !self.may_select_sticker(chat, cx)
                        && !self.may_contact_card(chat, cx)
                        && !self.may_share_location(chat, cx)),
            )
            .on_click(cx.listener(move |v, _, w, cx| v.choose_attachment_kind(chat, w, cx)))
    }
    pub(crate) fn document_error(&self, chat: i64) -> Option<String> {
        self.attachments.errors.get(&chat).cloned()
    }
    pub(crate) fn document_composer(&self, chat: i64, cx: &mut Context<Self>) -> AnyElement {
        if let Some(d) = self.attachments.albums.get(&chat) {
            // A wide layout may retain the ordinary transcript beside global
            // results. Don't paint its hidden album draft or status controls.
            if self.discovery.global_scope().is_some() {
                return div().into_any_element();
            }
            return self.album_composer(chat, d, cx);
        }
        let Some(d) = self.attachments.drafts.get(&chat) else {
            return div().into_any_element();
        };
        if let PickedProof::Video(video) = &d.proof {
            return self.video_review_panel(chat, d, video, cx);
        }
        let photo = d.proof.media_kind() == MediaKind::Photo;
        let allowed = self.can_attach_kind(chat, d.proof.media_kind(), cx);
        let valid = caption_valid(&d.caption.read(cx).value());
        let status = if d.sending {
            let transfer = d.progress.as_ref();
            if transfer.is_some_and(|f| f.upload_completed) {
                "Awaiting delivery".into()
            } else if let Some(n) = transfer
                .and_then(|f| f.uploaded_size)
                .filter(|_| transfer.is_some_and(|f| f.upload_active))
            {
                match transfer.and_then(total) {
                    Some(size) => format!("Uploading {} of {}", bytes(n), size),
                    None => format!("Uploading {}", bytes(n)),
                }
            } else {
                if photo {
                    "Sending photo…".into()
                } else {
                    "Sending document…".into()
                }
            }
        } else {
            if photo {
                format!("JPEG photo · {}", bytes(d.proof.size()))
            } else {
                bytes(d.proof.size())
            }
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(if photo {
                            AssetIcon::Image
                        } else {
                            AssetIcon::FileText
                        })
                        .small(),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .child(d.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(status),
                            ),
                    )
                    .child(
                        Button::new(if photo {
                            "remove-photo"
                        } else {
                            "remove-document"
                        })
                        .small()
                        .ghost()
                        .label("Cancel")
                        .disabled(d.sending)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.cancel_document(chat, w, cx)),
                        ),
                    ),
            )
            .when(!allowed && !d.sending, |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if photo {
                            "Sending photos is not available in this chat."
                        } else {
                            "Sending documents is not available in this chat."
                        }),
                )
            })
            .when_some(d.preview.as_ref(), |v, image| {
                let ratio = (160. / image.width as f32)
                    .min(110. / image.height as f32)
                    .min(1.);
                v.child(
                    div()
                        .id("selected-photo-preview")
                        .role(Role::Image)
                        .aria_label("Selected JPEG photo preview")
                        .w_full()
                        .flex()
                        .justify_center()
                        .bg(cx.theme().muted)
                        .child(
                            img(image.image.clone())
                                .w(px(image.width as f32 * ratio))
                                .h(px(image.height as f32 * ratio))
                                .object_fit(ObjectFit::Contain),
                        )
                        .test_support(),
                )
            })
            .when(!valid, |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child("Use a caption of up to 1,024 characters without null characters."),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(
                        div().flex_1().min_w_0().child(
                            Textarea::new(&d.caption)
                                .aria_label(if photo {
                                    "Photo caption. Use the Send button to send."
                                } else {
                                    "Document caption. Use the Send button to send."
                                })
                                .readonly(d.sending),
                        ),
                    )
                    .child(
                        Button::new(if photo { "send-photo" } else { "send-document" })
                            .primary()
                            .label("Send")
                            .accessibility_label(if photo { "Send photo" } else { "Send document" })
                            .disabled(
                                !valid
                                    || !allowed
                                    || d.sending
                                    || self.poll_creation.submitted_in(chat)
                                    || self.text_delivery.submitted_in(chat),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if photo {
                                    this.send_photo(chat, cx)
                                } else {
                                    this.send_document(chat, cx)
                                }
                            })),
                    ),
            )
            .into_any_element()
    }
    fn video_scope(&self, chat: i64, w: &mut Window, cx: &mut App) -> bool {
        self.attachments.drafts.get(&chat).is_some_and(|d| {
            matches!(d.proof, PickedProof::Video(_))
                && self.can_attach_kind(chat, d.proof.media_kind(), cx)
        }) && !w.has_active_dialog(cx)
            && !w.has_active_sheet(cx)
            && !(Self::narrow(w) && self.show_inbox)
    }
    /// Immediately revoke local permit ownership before a scope change. The
    /// typed Cancel is best effort for a worker that has not yet dispatched.
    pub(crate) fn revoke_video_scope(&mut self, cx: &mut Context<Self>) {
        let tickets = self.attachments.revoke_video_reviews();
        for (chat_id, generation) in tickets {
            let _ = self.command(
                Command::VideoUpload(VC::Cancel {
                    chat_id,
                    generation,
                }),
                cx,
            );
        }
    }
    pub(crate) fn invalidate_attachment_scope(&mut self, cx: &mut Context<Self>) {
        self.attachments.invalidate_picker();
        self.revoke_video_scope(cx);
        self.revoke_album_scope(cx);
        self.revoke_sticker_scope(cx);
    }
    pub(crate) fn reconcile_outgoing_video(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let invalid = self.attachments.drafts.iter().any(|(&chat, d)| {
            matches!(
                d.video_review,
                Some(
                    VideoReview::Checking { .. }
                        | VideoReview::Ready { .. }
                        | VideoReview::Submitted {
                            cancel_requested: false,
                            ..
                        }
                )
            ) && !self.video_scope(chat, w, cx)
        });
        if invalid {
            self.revoke_video_scope(cx);
        }
    }
    fn review_video(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.video_scope(chat, w, cx) {
            return;
        }
        let Some(video) = self
            .attachments
            .drafts
            .get(&chat)
            .filter(|d| !d.sending && matches!(d.video_review, Some(VideoReview::NeedsReview)))
            .and_then(|d| match &d.proof {
                PickedProof::Video(v) => Some(v.clone()),
                _ => None,
            })
        else {
            return;
        };
        let Some(generation) = self.attachments.video_sequence.checked_add(1) else {
            return;
        };
        self.attachments.video_sequence = generation;
        let lease = UiVideoPermit(Permit::new(chat, generation));
        self.stop_outgoing_typing();
        self.typing.clear_incoming();
        if self.command(
            Command::VideoUpload(VC::Review {
                chat_id: chat,
                generation,
                permit: lease.0.clone(),
                video,
            }),
            cx,
        ) {
            self.attachments.drafts.get_mut(&chat).unwrap().video_review =
                Some(VideoReview::Checking { generation, lease });
            self.attachments.errors.remove(&chat);
            cx.notify();
        }
    }
    fn send_reviewed_video(&mut self, chat: i64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.video_scope(chat, w, cx) {
            return;
        }
        let Some(d) = self.attachments.drafts.get(&chat).filter(|d| !d.sending) else {
            return;
        };
        let Some(VideoReview::Ready {
            generation,
            token,
            lease,
        }) = &d.video_review
        else {
            return;
        };
        if !lease.0.is_allowed() || (d.note_focus.is_none() && d.caption.read(cx).is_composing()) {
            return;
        }
        let caption = if d.note_focus.is_some() {
            String::new()
        } else {
            d.caption.read(cx).value().to_string()
        };
        if !caption_valid(&caption) {
            return;
        }
        let (generation, token) = (*generation, *token);
        let permit = lease.0.clone();
        if self.command(
            Command::VideoUpload(VC::Confirm {
                chat_id: chat,
                generation,
                token,
                permit,
                caption,
            }),
            cx,
        ) {
            let d = self.attachments.drafts.get_mut(&chat).unwrap();
            let Some(VideoReview::Ready { lease, .. }) = d.video_review.take() else {
                return;
            };
            d.video_review = Some(VideoReview::Submitted {
                generation,
                token,
                lease,
                cancel_requested: false,
            });
            d.sending = true;
            self.attachments.errors.remove(&chat);
            cx.notify();
        }
    }
    pub(crate) fn receive_video_upload(
        &mut self,
        event: VE,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            VE::Ready{chat_id:chat,generation,result}=>{
                let scope=self.video_scope(chat,w,cx);
                let Some(d)=self.attachments.drafts.get_mut(&chat) else{return;};
                if !matches!(&d.video_review,Some(VideoReview::Checking{generation:g,..})if *g==generation){return;}
                let Some(VideoReview::Checking{lease,..})=d.video_review.take()else{return;};
                match result {
                    Ok(token) if token!=0&&scope&&lease.0.is_allowed()=>{
                        d.video_review=Some(VideoReview::Ready{generation,token,lease});
                    }
                    Ok(_)=>{
                        d.video_review=Some(VideoReview::NeedsReview);
                        lease.0.revoke();
                        let _=self.command(Command::VideoUpload(VC::Cancel{chat_id:chat,generation}),cx);
                    }
                    Err(reason)=>{
                        d.video_review=Some(VideoReview::NeedsReview);
                        self.attachments.errors.insert(chat,reason);
                    }
                }
            }
            VE::Transfer{chat_id:chat,generation,token,transfer}=>{
                if let Some(d)=self.attachments.drafts.get_mut(&chat).filter(|d|
                    matches!(&d.video_review,Some(VideoReview::Submitted{generation:g,token:t,..})if *g==generation&&*t==token))
                    && d.progress.as_ref().is_none_or(|f|f.id==transfer.id) {
                    d.progress=Some(transfer);
                }
            }
            VE::Result{chat_id:chat,generation,token,outcome}=>{
                let Some(d)=self.attachments.drafts.get_mut(&chat).filter(|d|
                    d.video_review.as_ref().is_some_and(|r|r.matches(generation,token))) else{return;};
                let submitted=matches!(&d.video_review,Some(VideoReview::Submitted{..}|VideoReview::Unverified{..}));
                match outcome {
                    VO::Sent if submitted=>{
                        self.attachments.drafts.remove(&chat);
                        self.attachments.errors.remove(&chat);
                        if self.conversation.chat_id==Some(chat)&&!self.show_inbox
                            &&!self.scoped_history_active()&&!w.has_active_dialog(cx)&&!w.has_active_sheet(cx){
                            self.focus_conversation(chat,w,cx);
                        }
                    }
                    VO::Rejected(reason)=>{
                        // A typed error after an uncertain native dispatch is
                        // not a fresh review permission unless the actor owns it.
                        d.sending=false;
                        d.progress=None;
                        d.video_review=Some(VideoReview::NeedsReview);
                        self.attachments.errors.insert(chat,reason);
                    }
                    VO::Unverified(reason) if submitted=>{
                        d.sending=true;
                        d.video_review=Some(VideoReview::Unverified{generation,token});
                        self.attachments.errors.insert(chat,reason);
                    }
                    _=>return,
                }
            }
        }
        cx.notify();
    }
    fn video_review_panel(
        &self,
        chat: i64,
        d: &AttachmentDraft,
        video: &SelectedVideo,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let metadata = video.metadata();
        let note = video.media_kind() == MediaKind::VideoNote;
        let summary = format!(
            "{} · {} × {} · {:.2} s · {} · {}",
            if note { "Video note" } else { "MP4 video" },
            metadata.width,
            metadata.height,
            metadata.duration_us as f64 / 1_000_000.0,
            bytes(video.size()),
            if metadata.has_audio {
                "AAC audio track"
            } else {
                "No audio track"
            }
        );
        let allowed = self.can_attach_kind(chat, video.media_kind(), cx);
        let ready =
            matches!(&d.video_review,Some(VideoReview::Ready{lease,..})if lease.0.is_allowed());
        let valid = note
            || (caption_valid(&d.caption.read(cx).value()) && !d.caption.read(cx).is_composing());
        let status = match &d.video_review {
            Some(VideoReview::Checking { .. }) => "Checking video permission with Telegram…".into(),
            Some(VideoReview::Ready { .. }) => {
                "Reviewed file. Send only when you are ready.".into()
            }
            Some(VideoReview::NeedsReview) => {
                "Review current video permission again before sending.".into()
            }
            Some(VideoReview::Unverified { .. }) => "Delivery not confirmed. Do not resend.".into(),
            Some(VideoReview::Submitted { .. }) => {
                if d.progress.as_ref().is_some_and(|f| f.upload_completed) {
                    "Uploaded; waiting for Telegram’s delivery result…".into()
                } else if let Some(n) = d
                    .progress
                    .as_ref()
                    .and_then(|f| f.uploaded_size)
                    .filter(|_| d.progress.as_ref().is_some_and(|f| f.upload_active))
                {
                    match d.progress.as_ref().and_then(total) {
                        Some(t) => format!("Uploading {} of {t}", bytes(n)),
                        None => format!("Uploading {}", bytes(n)),
                    }
                } else {
                    "Verifying and submitting video…".into()
                }
            }
            None => "Video review unavailable.".into(),
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_w_0()
                    .when(!note, |v| v.child(Icon::new(AssetIcon::Video).small()))
                    .when_some(d.preview.as_ref().filter(|_| note), |v, preview| {
                        v.child(
                            div()
                                .id("selected-note-preview")
                                .test_support()
                                .role(Role::Image)
                                .aria_label("First frame of the selected circular video note")
                                .child(
                                    img(preview.image.clone())
                                        .size_12()
                                        .object_fit(ObjectFit::Contain),
                                ),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .child(d.name.clone()),
                            )
                            .child(
                                div()
                                    .id("selected-video-metadata")
                                    .test_support()
                                    .role(Role::Label)
                                    .aria_value(summary.clone())
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(summary),
                            ),
                    )
                    .child(
                        Button::new("remove-video")
                            .when_some(d.note_focus.as_ref(), |b, f| b.track_focus(f))
                            .small()
                            .ghost()
                            .label("Cancel")
                            .disabled(d.sending)
                            .on_click(
                                cx.listener(move |this, _, w, cx| {
                                    this.cancel_document(chat, w, cx)
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .id("video-send-status")
                    .test_support()
                    .role(Role::Label)
                    .aria_value(status.clone())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            )
            .when(!allowed && !d.sending, |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Video sending is not available in this chat."),
                )
            })
            .when(!note && !caption_valid(&d.caption.read(cx).value()), |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child("Use a caption of up to 1,024 characters without null characters."),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .justify_end()
                    .when(!note, |v| {
                        v.child(
                            div().flex_1().min_w_0().child(
                                Textarea::new(&d.caption)
                                    .aria_label("Video caption. Use the Send button to send.")
                                    .readonly(d.sending),
                            ),
                        )
                    })
                    .when(
                        matches!(d.video_review, Some(VideoReview::NeedsReview)),
                        |v| {
                            v.child(
                                Button::new("review-video-again")
                                    .label("Check permission")
                                    .disabled(!allowed)
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.review_video(chat, w, cx)
                                    })),
                            )
                        },
                    )
                    .when(
                        !matches!(d.video_review, Some(VideoReview::NeedsReview)),
                        |v| {
                            v.child(
                                Button::new("send-video")
                                    .primary()
                                    .label(if note {
                                        "Send video note"
                                    } else {
                                        "Send video"
                                    })
                                    .disabled(!ready || !valid || !allowed || d.sending)
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.send_reviewed_video(chat, w, cx)
                                    })),
                            )
                        },
                    ),
            )
            .into_any_element()
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-video", unix))]
    pub(crate) fn review_video_fixture(
        &mut self,
        chat: i64,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !self.may_select(chat, PickerKind::Video, cx) {
            return Err("Video fixture cannot be reviewed.");
        }
        let (name, proof, preview) = picked_attachment(path, PickerKind::Video)?;
        self.install_attachment_review(chat, name, proof, preview, w, cx);
        Ok(())
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-video", unix))]
    pub(crate) fn review_note_fixture(
        &mut self,
        chat: i64,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !self.may_select(chat, PickerKind::Note, cx) {
            return Err("Cannot review this note.");
        }
        let (name, proof, preview) = picked_attachment(path, PickerKind::Note)?;
        self.install_attachment_review(chat, name, proof, preview, w, cx);
        Ok(())
    }
    #[cfg(all(test, feature = "ui-tests", feature = "native-video", unix))]
    pub(crate) fn video_caption_fixture(&self, chat: i64) -> Option<Entity<TextareaState>> {
        self.attachments
            .drafts
            .get(&chat)
            .filter(|d| d.video_review.is_some())
            .map(|d| d.caption.clone())
    }
    fn media_command(
        &mut self,
        t: MediaTarget,
        cancel: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ready()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
            || self.settings.visible()
            || self.scoped_history_active()
            || self.member_overview.active()
            || self.group_info.active()
            || self.attachments.sticker_picker_active()
            || (!cancel && self.edit_media_scope_busy(t.chat))
        {
            return;
        }
        let Some(a) = self
            .target_message(Target {
                chat: t.chat,
                message: t.message,
            })
            .and_then(|m| m.media.as_ref())
            .filter(|a| a.file().id == t.file)
        else {
            return;
        };
        let current = self.attachments.downloads.get(&t).copied();
        let (command, next) = if cancel {
            let Some(current) = current.filter(|d| d.intent == TransferIntent::Requested) else {
                return;
            };
            if a.cancel_download_request().is_err() {
                return;
            }
            (
                Command::CancelMediaDownload {
                    chat_id: t.chat,
                    message_id: t.message,
                    file_id: t.file,
                    generation: current.generation,
                },
                DownloadIntent {
                    generation: current.generation,
                    intent: TransferIntent::CancelRequested,
                },
            )
        } else {
            if current.is_some()
                || self.attachments.download_pending_file(t.file)
                || a.download_request().is_err()
            {
                return;
            }
            let Some(generation) = self.attachments.download_sequence.checked_add(1) else {
                return;
            };
            (
                Command::DownloadMedia {
                    chat_id: t.chat,
                    message_id: t.message,
                    file_id: t.file,
                    generation,
                },
                DownloadIntent {
                    generation,
                    intent: TransferIntent::Requested,
                },
            )
        };
        if self.command(command, cx) {
            self.attachments.download_sequence =
                self.attachments.download_sequence.max(next.generation);
            self.attachments.downloads.insert(t, next);
            self.attachments.transfer_errors.remove(&t);
            cx.notify();
        }
    }
}
fn picked_attachment(
    path: PathBuf,
    kind: PickerKind,
) -> Result<(String, PickedProof, Option<ReviewImage>), &'static str> {
    let (selected, preview) = match kind {
        PickerKind::Document => (
            PickedProof::Standard(SelectedAttachment::new(
                &path,
                SendAttachmentKind::Document,
            )?),
            None,
        ),
        PickerKind::Photo => {
            let (selected, p) = SelectedAttachment::select_jpeg(&path)?;
            let mut rgba = image::RgbaImage::from_raw(p.width, p.height, p.rgba)
                .ok_or("The photo preview is invalid.")?;
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2)
            }
            (
                PickedProof::Standard(selected),
                Some(ReviewImage {
                    image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
                    width: p.width,
                    height: p.height,
                }),
            )
        }
        PickerKind::Video => (PickedProof::Video(SelectedVideo::select_mp4(&path)?), None),
        PickerKind::Note => {
            let (proof, frame) = SelectedVideo::select_note(&path)?;
            let side = proof.metadata().width;
            // GPUI consumes BGRA: these are the actual decoded, circularly masked pixels.
            let rgba = image::RgbaImage::from_raw(side, side, frame.pixels)
                .ok_or("Invalid first frame.")?;
            (
                PickedProof::Video(proof),
                Some(ReviewImage {
                    image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
                    width: side,
                    height: side,
                }),
            )
        }
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(display_name)
        .filter(|s| !s.trim().is_empty())
        .ok_or("Choose a file with a valid name.")?;
    Ok((name, selected, preview))
}

pub(crate) fn media_row(
    m: &Message,
    a: &MediaAttachment,
    album: Option<crate::timeline::AlbumPosition>,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> AnyElement {
    let f = a.file();
    let t = MediaTarget {
        chat: m.chat_id,
        message: m.id,
        file: f.id,
    };
    let app = owner.upgrade();
    let controls = app
        .as_ref()
        .and_then(|d| d.read(cx).export_controls(m, t, owner, cx));
    let ui = app.as_ref().map(|app| &app.read(cx).attachments);
    let intent = ui.and_then(|s| s.downloads.get(&t)).map(|d| d.intent);
    let pending_file = ui.is_some_and(|s| s.download_pending_file(t.file));
    let media_scope_blocked = app.as_ref().is_none_or(|d| {
        let desktop = d.read(cx);
        desktop.member_overview.active()
            || desktop.group_info.active()
            || desktop.attachments.sticker_picker_active()
    });
    let edit_blocked = app
        .as_ref()
        .is_none_or(|d| d.read(cx).edit_media_scope_busy(t.chat));
    let view_blocked = media_scope_blocked
        || edit_blocked
        || app.as_ref().is_none_or(|d| {
            let desktop = d.read(cx);
            !desktop.photo_viewer.available()
                || desktop.attachments.video_review_active()
                || desktop.attachments.choosing_file()
        });
    let error = ui.and_then(|s| s.transfer_errors.get(&t).cloned());
    let (kind, icon) = kind_info(a.kind);
    let sticker = a.static_sticker();
    let name = display_name(&a.name);
    let mut metadata = Vec::new();
    if !name.trim().is_empty() {
        metadata.push(kind.to_owned());
    }
    if a.kind == MediaKind::Sticker && sticker.is_none() {
        metadata.push("Preview not supported".into());
    }
    if a.kind == MediaKind::Animation && a.animation_preview().is_none() {
        metadata.push("Silent MP4 preview unavailable".into());
    }
    if let Some(note) = a.video_note() {
        metadata.push(format!(
            "{}:{:02}",
            note.duration() / 60,
            note.duration() % 60
        ));
        metadata.push(if note.viewed() {
            "Viewed".into()
        } else {
            "Not yet marked viewed".into()
        });
    }
    if album.is_some()
        && let (Some(width), Some(height)) = (a.width, a.height)
    {
        metadata.push(format!("{width} × {height}"));
    }
    if let Some(size) = total(f) {
        metadata.push(size);
    }
    let status = if pending_file && m.local_media.is_some() {
        "Awaiting download settlement".into()
    } else if m.local_media.is_some() {
        "Downloaded".into()
    } else if f.download_completed {
        "Local file unavailable".into()
    } else if intent == Some(TransferIntent::CancelRequested) {
        "Cancel requested".into()
    } else if f.download_active {
        f.downloaded_size
            .map(|n| format!("Downloading · {} received", bytes(n)))
            .unwrap_or_else(|| "Downloading".into())
    } else if intent.is_some() {
        "Download requested".into()
    } else if a.download_request().is_err() {
        "Download unavailable".into()
    } else {
        String::new()
    };
    if !status.is_empty() {
        metadata.push(status);
    }
    let can_cancel =
        intent == Some(TransferIntent::Requested) && a.cancel_download_request().is_ok();
    let can_download = !pending_file && m.local_media.is_none() && a.download_request().is_ok();
    let title = if let Some(position) = album {
        format!("Photo {}", position.ordinal)
    } else if let Some(sticker) = sticker {
        if sticker.emoji.is_empty() {
            "Sticker".into()
        } else {
            format!("Sticker · {}", sticker.emoji)
        }
    } else if name.trim().is_empty() {
        kind.to_string()
    } else {
        name
    };
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            h_flex()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).small())
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_sm().font_semibold().child(title.clone()))
                        .when(!metadata.is_empty(), |v| {
                            v.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(metadata.join(" · ")),
                            )
                        }),
                )
                .when(
                    !pending_file && crate::photo_viewer::photo_available(m, t),
                    |v| {
                        let weak = owner.clone();
                        let label = if a.spoiler {
                            "Reveal photo"
                        } else {
                            "View photo"
                        };
                        v.child(
                            Button::new(("view-photo", m.id as u64))
                                .small()
                                .ghost()
                                .label(label)
                                .when(album.is_some(), |b| {
                                    b.accessibility_label(format!("{label}: {title}"))
                                })
                                .disabled(view_blocked)
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |this, cx| this.view_photo(t, w, cx));
                                }),
                        )
                    },
                )
                .when(
                    !pending_file && crate::photo_viewer::sticker_available(m, t),
                    |v| {
                        let weak = owner.clone();
                        v.child(
                            Button::new(("view-sticker", m.id as u64))
                                .small()
                                .ghost()
                                .label("View sticker")
                                .accessibility_label(format!("View {title}"))
                                .disabled(view_blocked)
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |this, cx| this.view_sticker(t, w, cx));
                                }),
                        )
                    },
                )
                .when(can_cancel || can_download, |v| {
                    let weak = owner.clone();
                    let verb = if can_cancel {
                        "Cancel download"
                    } else {
                        "Download"
                    };
                    v.child(
                        Button::new(("media-action", m.id as u64))
                            .small()
                            .ghost()
                            .icon(if can_cancel {
                                AssetIcon::Close
                            } else {
                                AssetIcon::Download
                            })
                            .accessibility_label(format!("{verb}: {title}"))
                            .disabled(media_scope_blocked || (edit_blocked && !can_cancel))
                            .tooltip(verb)
                            .on_click(move |_, w, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.media_command(t, can_cancel, w, cx)
                                });
                            }),
                    )
                }),
        )
        .when_some(controls, |v, controls| v.child(controls))
        .when(
            matches!(a.kind, MediaKind::Audio | MediaKind::VoiceNote),
            |v| v.child(crate::audio_player::audio_controls(m, t, owner, cx)),
        )
        .when(
            !pending_file
                && matches!(
                    a.kind,
                    MediaKind::Video | MediaKind::VideoNote | MediaKind::Animation
                ),
            |v| v.child(crate::video_viewer::video_control(m, t, owner, cx)),
        )
        .when_some(error, |v, err| {
            v.child(div().text_xs().text_color(cx.theme().danger).child(err))
        })
        .when(!a.caption.is_empty(), |v| {
            v.child(
                Label::new(a.caption.clone())
                    .id(("caption", m.id as u64))
                    .selectable(true),
            )
        })
        .into_any_element()
}
