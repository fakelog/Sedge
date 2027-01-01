//! Read-only gallery. A native page belongs to one exact user/view; only the
//! explicitly chosen bounded static file may be fetched. No background pages,
//! personal/public-photo search, export, or use of a bare updateFile as proof.
use super::{Request, State, kind, number};
use crate::{
    ChatList, Event,
    contact::regular_person_id,
    media::{FileTransfer, LocalMedia},
    profile_photos::{self as p, Command as C, Event as E, Permit, ReadyPhoto, Row},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
const WAIT: Duration = Duration::from_secs(45);
#[derive(Clone, Copy, Eq, PartialEq)]
enum Intent {
    Page(u32),
    Image(u32),
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Step {
    Chat,
    Peer(Intent),
    Page(u32),
    File(u32),
    Download(u32),
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Op {
    generation: u64,
    step: Step,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Ready,
    Queued(Step),
    Wire(Step),
}
struct Picture {
    row: Row,
    file: i32,
    unique: String,
}
struct View {
    g: u64,
    chat: i64,
    owner: i64,
    user: i64,
    view: u64,
    list: ChatList,
    permit: Permit,
    phase: Phase,
    deadline: Instant,
    title: String,
    peer_photo: Option<i64>,
    peer_checked: bool,
    photos: Vec<Picture>,
    seen: HashSet<i64>,
    next: u32,
    total: u32,
    more: bool,
    unavailable: u32,
    shown: Option<ReadyPhoto>,
}
#[derive(Default)]
pub(super) struct ProfilePhotos {
    latest: u64,
    view: Option<View>,
    download: Option<Op>,
}
impl ProfilePhotos {
    pub(super) fn active(&self) -> bool {
        self.view.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.active() || self.download.is_some()
    }
}
fn unique(v: &Value) -> Option<&str> {
    v["remote"]["unique_id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
}
fn acceptable(v: &Value) -> Option<FileTransfer> {
    let t = FileTransfer::from_file(v)?;
    if v["local"]["is_downloading_completed"].is_boolean()
        && v["local"]["is_downloading_active"].is_boolean()
        && t.size.is_none_or(|n| n <= p::MAX_BYTES)
        && t.expected_size.is_none_or(|n| n <= p::MAX_BYTES)
        && unique(v).is_some()
        && (t.download_completed || t.can_be_downloaded)
    {
        Some(t)
    } else {
        None
    }
}
fn picture(raw: &Value, ordinal: u32) -> Option<Picture> {
    if kind(raw) != "chatPhoto" {
        return None;
    }
    let id = number(&raw["id"]);
    if id <= 0 {
        return None;
    }
    let added_date = i32::try_from(raw["added_date"].as_i64()?)
        .ok()
        .filter(|d| *d >= 0)?;
    let sizes = raw["sizes"].as_array()?;
    if sizes.len() > 24 {
        return None;
    }
    sizes
        .iter()
        .filter_map(|x| {
            if kind(x) != "photoSize" {
                return None;
            }
            let width = u32::try_from(x["width"].as_u64()?).ok()?;
            let height = u32::try_from(x["height"].as_u64()?).ok()?;
            if !(1..=4096).contains(&width)
                || !(1..=4096).contains(&height)
                || u64::from(width) * u64::from(height) > 12_000_000
            {
                return None;
            }
            let t = acceptable(&x["photo"])?;
            Some(Picture {
                row: Row {
                    ordinal,
                    width,
                    height,
                    added_date,
                },
                file: t.id,
                unique: unique(&x["photo"])?.to_owned(),
            })
        })
        .max_by_key(|x| u64::from(x.row.width) * u64::from(x.row.height))
}
fn peer_photo(v: &Value) -> Option<Option<i64>> {
    let x = &v["profile_photo"];
    if x.is_null() {
        Some(None)
    } else if kind(x) == "profilePhoto" && number(&x["id"]) > 0 {
        Some(Some(number(&x["id"])))
    } else {
        None
    }
}
fn target(f: &View, ordinal: u32) -> Option<&Picture> {
    f.photos.iter().find(|x| x.row.ordinal == ordinal)
}
fn body(f: &View, s: Step) -> Option<Value> {
    Some(match s {
        Step::Chat => json!({"@type":"getChat","chat_id":f.chat}),
        Step::Peer(_) => json!({"@type":"getUser","user_id":f.user}),
        Step::Page(offset) => {
            json!({"@type":"getUserProfilePhotos","user_id":f.user,"offset":offset,"limit":p::PAGE_SIZE.min(p::MAX_ROWS-offset)})
        }
        Step::File(ordinal) => json!({"@type":"getFile","file_id":target(f,ordinal)?.file}),
        Step::Download(ordinal) => {
            json!({"@type":"downloadFile","file_id":target(f,ordinal)?.file,"priority":1,"offset":0,"limit":p::MAX_BYTES,"synchronous":true})
        }
    })
}
impl State {
    pub(super) fn profile_photos_open(&self) -> bool {
        self.profile_photos.active()
    }
    pub(super) fn person_info_open(&self) -> bool {
        self.members_open() || self.profile_photos_open()
    }
    fn profile_photo_current(&self, f: &View) -> bool {
        self.native_visibility_identity() == Some(f.owner)
            && f.permit.current(f.g)
            && self.view.chat == f.chat
            && self.view.generation == f.view
            && self.lists.active() == f.list
            && self.access.profile_photo_peer(f.chat) == Some(f.user)
            && self.chats.get(&f.chat).is_some_and(|c| c.title == f.title)
            && !self.view.anchored
            && !self.receipt_organization_blocked(f.chat)
            && !self.settings_workspace_open()
            && !self.contacts_workspace_open()
            && !self.members_open()
            && !self.group_info_open()
            && !self.read_date_active()
            && !self.bot_action_active()
            && !self.search.export_scope_blocked()
            && !self.contact_management_busy()
            && !self.context_block_busy()
            && !self.voice_record.active_work()
            && !self.contact_cards.active()
            && !self.locations.active_review()
            && !self.video_upload.active_work()
            && !self.album_upload.active_work()
            && !self.stickers.active_work()
            && !self.jobs.active_transfers()
            && !self.advanced_text_busy(f.chat)
            && !self.text_delivery.export_scope_blocked()
            && !self.text_edit.active()
            && !self.forwarding.export_scope_blocked()
            && !self.reactions.export_scope_blocked()
            && !self.poll_creation.export_scope_blocked()
            && !self.polls.stop_review_active()
    }
    fn close_profile_photos(&mut self, reason: &str) {
        let Some(f) = self.profile_photos.view.take() else {
            return;
        };
        f.permit.revoke();
        self.take_queued_requests(|r| matches!(r,Request::ProfilePhoto(op)if op.generation==f.g));
        let download = self.profile_photos.download;
        self.pending.retain(|_,r|!matches!(r,Request::ProfilePhoto(op)if op.generation==f.g && Some(*op)!=download));
        self.events.retain(|e|!matches!(e,Event::ProfilePhotos(E::Photo{generation,..}|E::Page{generation,..})if *generation==f.g));
        self.events.push_back(Event::ProfilePhotos(E::Closed {
            generation: f.g,
            reason: reason.into(),
        }));
    }
    pub(super) fn close_profile_photos_session(&mut self) {
        self.close_profile_photos("Profile photo view closed.");
        if let Some(op) = self.profile_photos.download.take() {
            self.pending
                .retain(|_, r| !matches!(r,Request::ProfilePhoto(other)if *other==op));
        }
    }
    pub(super) fn tick_profile_photos(&mut self) {
        if self.profile_photos.view.as_ref().is_some_and(|f| {
            !self.profile_photo_current(f)
                || (f.phase != Phase::Ready && Instant::now() >= f.deadline)
        }) {
            self.close_profile_photos(
                "The photo view changed or timed out. Reopen to inspect current photos.",
            );
        }
        // A timed-out view hides everything but cannot authorize another
        // download until TDLib settles the exact outstanding request or closes.
    }
    pub(super) fn profile_photo_competing(&mut self, c: &crate::Command) {
        if self.profile_photos.active()
            && !matches!(
                c,
                crate::Command::ProfilePhotos(_)
                    | crate::Command::Typing(_)
                    | crate::Command::ReadReceipts(_)
                    | crate::Command::ContentOpen(_)
            )
            && (c.requires_chat_scope()
                || c.invalidates_media_export()
                || matches!(
                    c,
                    crate::Command::Shutdown
                        | crate::Command::SignOut
                        | crate::Command::CloseForProfileSwitch { .. }
                ))
        {
            self.close_profile_photos("Profile photo view closed.");
        }
    }
    pub(super) fn observe_profile_photo(&mut self, v: &Value) {
        let Some(f) = self.profile_photos.view.as_ref() else {
            return;
        };
        let invalid = match kind(v) {
            "updateUser" if v["user"]["id"].as_i64() == Some(f.user) => {
                regular_person_id(&v["user"]) != Some(f.user)
                    || !v["user"]["restriction_info"].is_null()
                    || f.peer_checked && peer_photo(&v["user"]) != Some(f.peer_photo)
            }
            "updateChatPhoto" if v["chat_id"].as_i64() == Some(f.chat) => f.peer_checked,
            "updateFile" => f.shown.as_ref().is_some_and(|photo| {
                v["file"]["id"].as_i64() == Some(i64::from(photo.file_id))
                    && FileTransfer::from_file(&v["file"])
                        .and_then(|t| {
                            LocalMedia::verify(&self.options.data_dir.join("files"), &v["file"], &t)
                        })
                        .as_ref()
                        != Some(&photo.proof)
            }),
            _ => false,
        };
        if invalid {
            self.close_profile_photos(
                "Telegram changed the peer or photo. Reopen to inspect current photos.",
            );
        }
    }
    fn profile_photo_request(&mut self, s: Step) {
        let Some(f) = self.profile_photos.view.as_mut() else {
            return;
        };
        let Some(raw) = body(f, s) else {
            return;
        };
        let generation = f.g;
        f.phase = Phase::Queued(s);
        f.deadline = Instant::now() + WAIT;
        self.request(
            Request::ProfilePhoto(Op {
                generation,
                step: s,
            }),
            raw,
        );
    }
    fn profile_photo_result(&mut self, ordinal: u32, result: Result<ReadyPhoto, String>) {
        let Some(f) = self.profile_photos.view.as_mut() else {
            return;
        };
        f.shown = result.as_ref().ok().cloned();
        f.phase = Phase::Ready;
        self.events.push_back(Event::ProfilePhotos(E::Photo {
            generation: f.g,
            ordinal,
            result,
        }));
    }
    pub(super) fn profile_photo_command(&mut self, c: C) {
        self.tick_profile_photos();
        match c {
            C::Browse {
                chat,
                generation,
                permit,
            } => {
                let Some((owner, user, title)) = self
                    .native_visibility_identity()
                    .zip(self.access.profile_photo_peer(chat))
                    .and_then(|(o, u)| self.chats.get(&chat).map(|c| (o, u, c.title.clone())))
                else {
                    permit.revoke();
                    self.events.push_back(Event::ProfilePhotos(E::Closed {
                        generation,
                        reason: "Select an ordinary available private conversation.".into(),
                    }));
                    return;
                };
                let f = View {
                    g: generation,
                    chat,
                    owner,
                    user,
                    view: self.view.generation,
                    list: self.lists.active(),
                    permit: permit.clone(),
                    phase: Phase::Ready,
                    deadline: Instant::now() + WAIT,
                    title,
                    peer_checked: false,
                    peer_photo: None,
                    photos: vec![],
                    seen: HashSet::new(),
                    next: 0,
                    total: 0,
                    more: false,
                    unavailable: 0,
                    shown: None,
                };
                if generation == 0
                    || generation <= self.profile_photos.latest
                    || self.profile_photos.busy()
                    || !self.profile_photo_current(&f)
                {
                    if !self
                        .profile_photos
                        .view
                        .as_ref()
                        .is_some_and(|old| old.permit.same(&permit))
                    {
                        permit.revoke();
                        self.events.push_back(Event::ProfilePhotos(E::Closed {
                            generation,
                            reason: "Profile photos are unavailable in this context.".into(),
                        }));
                    }
                    return;
                }
                self.profile_photos.latest = generation;
                self.profile_photos.view = Some(f);
                self.stop_typing();
                self.invalidate_content_context();
                self.profile_photo_request(Step::Chat);
            }
            C::More { generation } => {
                if let Some(f) = self.profile_photos.view.as_mut().filter(|f| {
                    f.g == generation && f.phase == Phase::Ready && f.more && f.next < p::MAX_ROWS
                }) {
                    f.shown = None;
                    let next = f.next;
                    self.profile_photo_request(Step::Peer(Intent::Page(next)));
                }
            }
            C::View {
                generation,
                ordinal,
            } => {
                if let Some(f) = self.profile_photos.view.as_mut().filter(|f| {
                    f.g == generation && f.phase == Phase::Ready && target(f, ordinal).is_some()
                }) {
                    f.shown = None;
                    self.profile_photo_request(Step::Peer(Intent::Image(ordinal)));
                }
            }
            C::Back { generation } => {
                if let Some(f) = self
                    .profile_photos
                    .view
                    .as_mut()
                    .filter(|f| f.g == generation && f.phase == Phase::Ready)
                {
                    f.shown = None;
                }
            }
            C::Dismiss { generation } => {
                if self
                    .profile_photos
                    .view
                    .as_ref()
                    .is_some_and(|f| f.g == generation)
                {
                    self.close_profile_photos("Profile photo view closed.");
                }
            }
        }
    }
    pub(super) fn profile_photo_envelope_valid(&self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::ProfilePhoto(op)) = self.pending.get(&tag) else {
            return false;
        };
        let op = *op;
        self.profile_photos.view.as_ref().is_some_and(|f| {
            f.g == op.generation
                && f.phase == Phase::Queued(op.step)
                && self.profile_photo_current(f)
                && body(f, op.step).is_some_and(|mut expected| {
                    expected["@extra"] = raw["@extra"].clone();
                    expected == *raw
                })
        })
    }
    pub(super) fn allow_profile_photo_dispatch(&mut self, raw: &Value) -> bool {
        let Some(tag) = raw["@extra"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(Request::ProfilePhoto(op)) = self.pending.get(&tag) else {
            return false;
        };
        let op = *op;
        let allowed = self.profile_photo_envelope_valid(raw);
        if !allowed {
            self.close_profile_photos("The selected photo view changed.");
            return false;
        }
        let f = self.profile_photos.view.as_mut().unwrap();
        f.phase = Phase::Wire(op.step);
        if matches!(op.step, Step::Download(_)) {
            self.profile_photos.download = Some(op);
        }
        true
    }
    pub(super) fn profile_photo_reply(&mut self, op: Op, v: &Value) {
        if self.profile_photos.download == Some(op) {
            self.profile_photos.download = None;
        }
        let Some(f) = self
            .profile_photos
            .view
            .as_ref()
            .filter(|f| f.g == op.generation && f.phase == Phase::Wire(op.step))
        else {
            return;
        };
        if !self.profile_photo_current(f) {
            self.close_profile_photos("The selected photo view changed.");
            return;
        }
        match op.step {
            Step::Chat => {
                if kind(v) != "chat"
                    || v["id"].as_i64() != Some(f.chat)
                    || kind(&v["type"]) != "chatTypePrivate"
                    || v["type"]["user_id"].as_i64() != Some(f.user)
                    || v["has_protected_content"] != false
                    || !v["block_list"].is_null()
                    || v["title"].as_str() != Some(f.title.as_str())
                {
                    self.close_profile_photos(
                        "Telegram did not verify this ordinary private conversation.",
                    );
                    return;
                }
                self.profile_photo_request(Step::Peer(Intent::Page(0)));
            }
            Step::Peer(intent) => {
                let photo = peer_photo(v);
                if regular_person_id(v) != Some(f.user)
                    || !v["restriction_info"].is_null()
                    || photo.is_none()
                    || f.peer_checked && photo != Some(f.peer_photo)
                {
                    self.close_profile_photos(
                        "Telegram did not verify the current peer and profile photo.",
                    );
                    return;
                }
                let f = self.profile_photos.view.as_mut().unwrap();
                f.peer_checked = true;
                f.peer_photo = photo.unwrap();
                self.profile_photo_request(match intent {
                    Intent::Page(offset) => Step::Page(offset),
                    Intent::Image(ordinal) => Step::File(ordinal),
                });
            }
            Step::Page(offset) => {
                let Some(total) = v["total_count"]
                    .as_u64()
                    .and_then(|x| u32::try_from(x).ok())
                else {
                    self.close_profile_photos("Telegram did not return a photo page.");
                    return;
                };
                let Some(items) = v["photos"].as_array() else {
                    self.close_profile_photos("Telegram did not return a photo page.");
                    return;
                };
                if kind(v) != "chatPhotos"
                    || offset != f.next
                    || items.len() > p::PAGE_SIZE.min(p::MAX_ROWS - offset) as usize
                    || offset + items.len() as u32 > p::MAX_ROWS
                    || offset + items.len() as u32 > total
                {
                    self.close_profile_photos("The photo page changed or could not be verified.");
                    return;
                }
                let mut seen = f.seen.clone();
                let mut rows = vec![];
                let mut omitted = 0;
                for (i, raw) in items.iter().enumerate() {
                    let id = number(&raw["id"]);
                    if kind(raw) != "chatPhoto" || id <= 0 || !seen.insert(id) {
                        self.close_profile_photos("The photo order changed. Reopen the gallery.");
                        return;
                    }
                    match picture(raw, offset + i as u32 + 1) {
                        Some(photo) => rows.push(photo),
                        None => omitted += 1,
                    }
                }
                let f = self.profile_photos.view.as_mut().unwrap();
                f.next = offset + items.len() as u32;
                f.total = total;
                f.more = !items.is_empty() && f.next < total.min(p::MAX_ROWS);
                f.seen = seen;
                f.photos.extend(rows);
                f.unavailable += omitted;
                f.phase = Phase::Ready;
                self.events.push_back(Event::ProfilePhotos(E::Page {
                    generation: f.g,
                    rows: f.photos.iter().map(|x| x.row.clone()).collect(),
                    total,
                    more: f.more,
                    capped: total > p::MAX_ROWS,
                    unavailable: f.unavailable,
                }));
            }
            Step::File(ordinal) | Step::Download(ordinal) => {
                let Some(photo) = target(f, ordinal) else {
                    return;
                };
                let t = acceptable(v).filter(|t| {
                    t.id == photo.file
                        && unique(v) == Some(photo.unique.as_str())
                        && !t.download_active
                });
                let Some(t) = t else {
                    self.profile_photo_result(
                        ordinal,
                        Err("Telegram did not return this available photo file.".into()),
                    );
                    return;
                };
                if t.download_completed {
                    let proof = t.size.filter(|n| *n <= p::MAX_BYTES).and_then(|_| {
                        LocalMedia::verify(&self.options.data_dir.join("files"), v, &t)
                    });
                    let result = proof
                        .map(|proof| ReadyPhoto {
                            row: photo.row.clone(),
                            file_id: photo.file,
                            proof,
                        })
                        .ok_or_else(|| {
                            "The downloaded photo could not be verified in the private cache."
                                .into()
                        });
                    self.profile_photo_result(ordinal, result);
                } else if matches!(op.step, Step::File(_)) && t.can_be_downloaded {
                    self.profile_photo_request(Step::Download(ordinal));
                } else {
                    self.profile_photo_result(
                        ordinal,
                        Err("The bounded photo download did not complete.".into()),
                    );
                }
            }
        }
    }
}
