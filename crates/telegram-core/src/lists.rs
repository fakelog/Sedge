//! TDLib list positions and independent page lifecycles. Only the selected list
//! is sent to the new UI; the legacy main-list event remains available.
use super::{PAGE, Request, State, error, kind, list, number, string};
use crate::{AuthStage, Chat, ChatList, Event, Folder};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
impl ChatList {
    pub(super) fn decode(v: &Value) -> Option<Self> {
        match kind(v) {
            "chatListMain" => Some(Self::Main),
            "chatListArchive" => Some(Self::Archive),
            "chatListFolder" => i32::try_from(number(&v["chat_folder_id"]))
                .ok()
                .filter(|id| *id > 0)
                .map(Self::Folder),
            _ => None,
        }
    }
    pub(super) fn wire(self) -> Value {
        match self {
            Self::Main => json!({"@type":"chatListMain"}),
            Self::Archive => json!({"@type":"chatListArchive"}),
            Self::Folder(id) => json!({"@type":"chatListFolder","chat_folder_id":id}),
        }
    }
}
#[derive(Default)]
struct Page {
    loading: bool,
    exhausted: bool,
    started: bool,
    epoch: u64,
}
#[derive(Clone, Copy)]
struct Position {
    order: i64,
    pinned: Option<bool>,
}
pub(super) struct Lists {
    positions: HashMap<i64, HashMap<ChatList, Position>>,
    pages: HashMap<ChatList, Page>,
    folders: Vec<Folder>,
    folder_snapshot_valid: bool,
    active: ChatList,
    selection_enabled: bool,
    epoch: u64,
    selection_revision: u64,
}
impl Default for Lists {
    fn default() -> Self {
        Self {
            positions: HashMap::new(),
            pages: HashMap::new(),
            folders: vec![],
            folder_snapshot_valid: false,
            active: ChatList::Main,
            selection_enabled: false,
            epoch: 0,
            selection_revision: 0,
        }
    }
}
impl Lists {
    pub(super) fn folder_creation_stamp(&self, list: ChatList) -> Option<(u64, u64, Vec<i32>)> {
        (self.folder_snapshot_valid
            && self.known(list)
            && self.active == list
            && (self.selection_enabled || list == ChatList::Main))
            .then(|| {
                (
                    self.epoch,
                    self.selection_revision,
                    self.folders.iter().map(|f| f.id).collect(),
                )
            })
    }
    pub(super) fn known(&self, list: ChatList) -> bool {
        match list {
            ChatList::Main | ChatList::Archive => true,
            ChatList::Folder(id) => self.folders.iter().any(|f| f.id == id),
        }
    }
    pub(super) fn forward_stamp(&self, list: ChatList, chat: i64) -> Option<(u64, u64)> {
        let visible = if self.selection_enabled {
            self.active == list
        } else {
            list == ChatList::Main
        };
        (visible && self.known(list) && self.order(chat, list) > 0)
            .then_some((self.epoch, self.selection_revision))
    }
    pub(super) fn order(&self, i: i64, list: ChatList) -> i64 {
        self.positions
            .get(&i)
            .and_then(|p| p.get(&list))
            .map(|p| p.order)
            .unwrap_or(0)
    }
    pub(super) fn active(&self) -> ChatList {
        self.active
    }
    pub(super) fn pinned(&self, id: i64, list: ChatList) -> Option<bool> {
        self.positions.get(&id)?.get(&list)?.pinned
    }
    fn parse_position(v: &Value) -> Position {
        Position {
            order: number(&v["order"]),
            pinned: if v["source"].is_null() {
                v["is_pinned"].as_bool()
            } else {
                None
            },
        }
    }
    pub(super) fn replace_positions(&mut self, i: i64, v: &Value) {
        let p = list(v)
            .filter_map(|x| Some((ChatList::decode(&x["list"])?, Self::parse_position(x))))
            .filter(|(_, p)| p.order > 0)
            .collect();
        self.positions.insert(i, p);
    }
    pub(super) fn position(&mut self, i: i64, v: &Value) {
        if let Some(list) = ChatList::decode(&v["list"]) {
            self.put(i, list, Self::parse_position(v))
        }
    }
    fn put(&mut self, i: i64, list: ChatList, position: Position) {
        let p = self.positions.entry(i).or_default();
        if position.order > 0 {
            p.insert(list, position);
        } else {
            p.remove(&list);
        }
    }
    pub(super) fn removed(&mut self, i: i64, v: &Value) {
        if let Some(list) = ChatList::decode(v) {
            self.put(
                i,
                list,
                Position {
                    order: 0,
                    pinned: None,
                },
            )
        }
    }
    fn snapshot(&self, known: &HashMap<i64, Chat>, list: ChatList) -> Vec<Chat> {
        let mut rows: Vec<_> = known
            .values()
            .filter_map(|c| {
                let order = self.order(c.id, list);
                if order <= 0 {
                    return None;
                }
                let mut c = c.clone();
                c.order = order;
                c.pinned = self.pinned(c.id, list);
                Some(c)
            })
            .collect();
        rows.sort_by(|a, b| (b.order, b.id).cmp(&(a.order, a.id)));
        rows
    }
    fn event(&self, known: &HashMap<i64, Chat>) -> Option<Event> {
        if !self.selection_enabled {
            return None;
        }
        let list = self.active;
        let page = self.pages.get(&list);
        Some(Event::ListChats {
            list,
            chats: self.snapshot(known, list),
            has_more: page.is_none_or(|p| !p.exhausted),
            loading: page.is_some_and(|p| p.loading),
        })
    }
}
impl State {
    pub(super) fn publish_active_list(&mut self) {
        if let Some(e) = self.lists.event(&self.chats) {
            self.events.push_back(e)
        }
        if let Some(c) = self.chats.get(&self.view.chat) {
            self.events.push_back(Event::OpenChatDetails(c.clone()))
        }
    }
    pub(super) fn open_list(&mut self, list: ChatList) {
        if self.auth != AuthStage::Ready || !self.lists.known(list) {
            self.events.push_back(Event::ListFailed {
                list,
                reason: "This chat list is unavailable.".into(),
            });
            return;
        }
        self.invalidate_organization();
        self.lists.selection_revision += 1;
        self.lists.active = list;
        self.lists.selection_enabled = true;
        self.chats_dirty = true;
        if self.lists.pages.get(&list).is_none_or(|p| !p.started) {
            self.load_list(list)
        }
    }
    pub(super) fn load_list(&mut self, list: ChatList) {
        if self.auth != AuthStage::Ready || !self.lists.known(list) {
            self.events.push_back(Event::ListFailed {
                list,
                reason: "This chat list is unavailable.".into(),
            });
            return;
        }
        let p = self.lists.pages.entry(list).or_default();
        if p.loading {
            return;
        }
        if p.exhausted {
            if list == ChatList::Main {
                self.events.push_back(Event::ChatPage { has_more: false })
            }
            self.chats_dirty = true;
            return;
        }
        p.loading = true;
        p.started = true;
        p.epoch = self.lists.epoch;
        let epoch = p.epoch;
        self.chats_dirty = true;
        self.request(
            Request::ListLoad { list, epoch },
            json!({"@type":"loadChats","chat_list":list.wire(),"limit":PAGE}),
        )
    }
    pub(super) fn list_reply(&mut self, list: ChatList, epoch: u64, v: &Value) {
        let Some(p) = self.lists.pages.get_mut(&list) else {
            return;
        };
        if p.epoch != epoch || !p.loading {
            return;
        }
        p.loading = false;
        if matches!(list, ChatList::Folder(_)) && epoch != self.lists.epoch {
            p.started = false;
            p.exhausted = false;
            self.chats_dirty = true;
            return;
        }
        p.exhausted = kind(v) == "error" && number(&v["code"]) == 404;
        let has_more = !p.exhausted;
        if has_more && kind(v) != "ok" {
            p.started = false;
            let reason = if kind(v) == "error" {
                error(v)
            } else {
                "Unexpected TDLib chat-list response.".into()
            };
            self.events.push_back(Event::ListFailed {
                list,
                reason: reason.clone(),
            });
            if list == ChatList::Main {
                self.fail(reason)
            }
        }
        if list == ChatList::Main {
            if self.chats_dirty {
                self.publish_chats()
            }
            self.events.push_back(Event::ChatPage { has_more });
        }
        self.chats_dirty = true;
    }
    pub(super) fn folders(&mut self, v: &Value) {
        self.invalidate_organization();
        self.lists.epoch += 1;
        let previous: HashSet<_> = self.lists.folders.iter().map(|f| f.id).collect();
        let mut ids = HashSet::new();
        let mut folders = vec![];
        for f in list(&v["chat_folders"]) {
            let Ok(id) = i32::try_from(number(&f["id"])) else {
                continue;
            };
            if id <= 0 || !ids.insert(id) {
                continue;
            }
            let name = string(&f["name"]["text"]["text"]);
            folders.push(Folder { id, name });
        }
        // A redefined folder is not necessarily exhausted any longer. Reset its
        // paging after the old in-flight request settles; don't let its reply
        // complete a newly re-created folder.
        self.lists.pages.retain(|list, p| {
            if let ChatList::Folder(id) = list {
                if !ids.contains(id) {
                    return false;
                }
                p.exhausted = false;
            }
            true
        });
        let removed: HashSet<_> = previous.difference(&ids).copied().collect();
        if !removed.is_empty() {
            for p in self.lists.positions.values_mut() {
                p.retain(|l, _| !matches!(l,ChatList::Folder(id) if removed.contains(id)))
            }
        }
        self.lists.folder_snapshot_valid = v["chat_folders"].as_array().is_some_and(|items| {
            items.len() == folders.len()
                && items.iter().all(|f| {
                    kind(f) == "chatFolderInfo"
                        && f["id"].as_i64().is_some()
                        && kind(&f["name"]) == "chatFolderName"
                        && kind(&f["name"]["text"]) == "formattedText"
                        && f["name"]["text"]["text"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty())
                })
        });
        self.lists.folders = folders;
        let main_position = number(&v["main_chat_list_position"]).max(0) as usize;
        self.events.push_back(Event::Folders {
            folders: self.lists.folders.clone(),
            main_position: main_position.min(self.lists.folders.len()),
        });
        // Do not pick another folder/chat on external updates. If the selected
        // folder disappeared, present it as unavailable until the user chooses.
        if !self.lists.known(self.lists.active) {
            let list = self.lists.active;
            self.events.push_back(Event::ListFailed {
                list,
                reason: "The selected folder was removed.".into(),
            });
            self.lists.selection_enabled = false;
        }
        self.chats_dirty = true;
    }
}
