use super::{Request, State, error, kind, number};
use crate::{
    AuthStage, Event,
    contact::{Contact, ContactCommand as C, ContactEvent as E, managed_person},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const PAGE: usize = 24;
const SEARCH_LIMIT: usize = 100;
const MAX_IDS: usize = 100_000;

pub(super) enum Operation {
    Ids(u64),
    User(u64, i64),
    Verify(u64, i64, u64),
    Open(u64, i64, u64),
}
#[derive(Default)]
pub(super) struct Directory {
    // The high-water mark survives dismissal; old commands cannot reopen a panel.
    generation: u64,
    listing: Option<Listing>,
}
#[derive(Default)]
struct Listing {
    ids: Vec<i64>,
    values: HashMap<i64, Contact>,
    // Live updates take precedence over in-flight getUser replies.
    overrides: HashMap<i64, Option<Contact>>,
    pending: HashSet<i64>,
    cursor: usize,
    truncated: bool,
    query: bool,
    waiting_ids: bool,
    failed: usize,
    stale: bool,
    opening: Option<Contact>,
    serial: u64,
}
impl Directory {
    pub(super) fn export_scope_blocked(&self) -> bool {
        self.listing.is_some()
    }
    pub(super) fn close(&mut self) {
        self.listing = None;
    }
}
fn positive_id(id: i64) -> bool {
    id > 0 && id <= (1i64 << 53) - 1
}
fn project(v: &Value, own: Option<i64>) -> Option<Contact> {
    let id = number(&v["id"]);
    if kind(v) != "user"
        || !positive_id(id)
        || v["is_contact"] != true
        || !matches!(kind(&v["type"]), "userTypeRegular" | "userTypeBot")
    {
        return None;
    }
    fn part(v: &Value) -> String {
        v.as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            .take(128)
            .collect::<String>()
            .trim()
            .to_string()
    }
    let first = part(&v["first_name"]);
    let last = part(&v["last_name"]);
    let username = v["usernames"]["active_usernames"]
        .as_array()
        .and_then(|v| v.first())
        .and_then(Value::as_str)
        .filter(|u| {
            !u.is_empty()
                && u.len() <= 64
                && u.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
        .map(str::to_owned);
    let name = [first.as_str(), last.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let name = if name.is_empty() {
        username.clone()?
    } else {
        name
    };
    Some(Contact {
        user_id: id,
        name,
        username,
        can_remove: own.is_some_and(|own| own != id) && managed_person(v).is_some(),
    })
}
impl State {
    fn contact_failure(&mut self, g: u64, s: impl Into<String>) {
        self.events.push_back(Event::Contacts(E::Failed {
            generation: g,
            reason: s.into(),
        }))
    }
    fn active_contacts(&self, g: u64) -> bool {
        self.auth == AuthStage::Ready
            && !self.account.signing_out()
            && self.contacts.generation == g
            && self.contacts.listing.is_some()
    }
    pub(super) fn saved_contact_management_allowed(&self, g: u64, contact: &Contact) -> bool {
        self.active_contacts(g)
            && !self.settings_workspace_open()
            && self
                .access
                .known_own_user()
                .is_some_and(|own| own != contact.user_id)
            && self.contacts.listing.as_ref().is_some_and(|l| {
                !l.stale
                    && !l.waiting_ids
                    && l.pending.is_empty()
                    && l.opening.is_none()
                    && contact.can_remove
                    && l.values.get(&contact.user_id) == Some(contact)
                    && !l.values.values().any(|other| {
                        other.user_id != contact.user_id
                            && match (&contact.username, &other.username) {
                                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                                (None, None) => {
                                    contact.name.to_lowercase() == other.name.to_lowercase()
                                }
                                _ => false,
                            }
                    })
            })
    }
    /// Only a complete page of the existing unfiltered saved-directory projection.
    /// The group feature cannot fetch or enumerate additional contacts.
    pub(super) fn group_contacts_current(&self, g: u64, selected: &[Contact]) -> bool {
        !selected.is_empty()
            && self.active_contacts(g)
            && self.contacts.listing.as_ref().is_some_and(|l| {
                !l.query
                    && !l.stale
                    && !l.waiting_ids
                    && l.pending.is_empty()
                    && l.opening.is_none()
                    && selected.iter().all(|c| {
                        self.saved_contact_management_allowed(g, c)
                            && l.ids
                                .get(..l.cursor)
                                .is_some_and(|loaded| loaded.contains(&c.user_id))
                    })
            })
    }
    pub(super) fn group_contact_matches(&self, c: &Contact, v: &Value) -> bool {
        project(v, self.access.known_own_user()).as_ref() == Some(c) && c.can_remove
    }
    pub(super) fn contacts_workspace_open(&self) -> bool {
        self.contacts.listing.is_some()
    }
    pub(super) fn verified_contact_removed(&mut self, g: u64, user_id: i64) {
        if !self.active_contacts(g) {
            return;
        }
        if let Some(l) = self.contacts.listing.as_mut() {
            if let Some(ix) = l.ids.iter().position(|i| *i == user_id) {
                l.ids.remove(ix);
                if ix < l.cursor {
                    l.cursor -= 1;
                }
            }
            l.values.remove(&user_id);
            l.overrides.remove(&user_id);
            l.pending.remove(&user_id);
        }
        self.publish_contacts();
    }
    pub(super) fn contact_management_list_uncertain(&mut self, g: u64) {
        if self.active_contacts(g) {
            if let Some(l) = self.contacts.listing.as_mut() {
                l.stale = true;
            }
        }
    }
    fn publish_contacts(&mut self) {
        if let Some(l) = self.contacts.listing.as_ref()
            && !l.stale
            && !l.waiting_ids
            && l.pending.is_empty()
        {
            // A status/name burst can affect many users at once. Do not enqueue
            // a copy of the entire visible directory for each unconsumed update.
            let current = self.contacts.generation;
            self.events.retain(
                |e| !matches!(e, Event::Contacts(E::Page{generation,..}) if *generation==current),
            );
            self.events.push_back(Event::Contacts(E::Page {
                generation: self.contacts.generation,
                rows: l.ids[..l.cursor]
                    .iter()
                    .filter_map(|id| l.values.get(id).cloned())
                    .collect(),
                more: l.cursor < l.ids.len(),
                truncated: l.truncated,
                unavailable: l.failed,
            }));
        }
    }
    fn contact_page(&mut self, g: u64) {
        let Some(l) = self.contacts.listing.as_mut() else {
            return;
        };
        if l.stale || l.waiting_ids || !l.pending.is_empty() || l.opening.is_some() {
            return;
        }
        let end = (l.cursor + PAGE).min(l.ids.len());
        let ids = l.ids[l.cursor..end].to_vec();
        l.cursor = end;
        l.pending.extend(ids.iter().copied());
        for id in ids {
            self.request(
                Request::Contacts(Operation::User(g, id)),
                json!({"@type":"getUser","user_id":id}),
            );
        }
        self.publish_contacts()
    }
    pub(super) fn contact_command(&mut self, c: C) {
        match c {
            C::Browse {
                generation: g,
                query,
            } => {
                if g == 0 || self.contacts.generation >= g {
                    return;
                }
                self.close_members_scope();
                self.close_group_info_scope();
                self.cancel_contact_management_scope(
                    "The contact directory changed before submission.",
                );
                self.cancel_context_block_scope(
                    "The saved contacts opened before the block was submitted.",
                );
                if self.contact_management_busy() {
                    return self.contact_failure(
                        g,
                        "Wait for the reviewed contact change to settle, then refresh.",
                    );
                }
                self.contacts.generation = g;
                self.contacts.close();
                if self.auth != AuthStage::Ready || self.account.signing_out() {
                    return self.contact_failure(g, "Sign in to view contacts.");
                }
                let q = query.trim();
                if q.chars().count() > 128 || q.chars().any(char::is_control) {
                    return self.contact_failure(g, "Enter a shorter contact search.");
                }
                self.contacts.listing = Some(Listing {
                    query: !q.is_empty(),
                    waiting_ids: true,
                    ..Default::default()
                });
                let request = if q.is_empty() {
                    json!({"@type":"getContacts"})
                } else {
                    json!({"@type":"searchContacts","query":q,"limit":SEARCH_LIMIT})
                };
                self.request(Request::Contacts(Operation::Ids(g)), request);
            }
            C::More { generation: g }
                if self.active_contacts(g) && !self.contact_management_busy() =>
            {
                self.contact_page(g)
            }
            C::Dismiss { generation: g } if self.contacts.generation == g => {
                self.cancel_saved_contact_scope(g);
                self.contacts.close();
            }
            C::Open {
                generation: g,
                contact,
            } if self.active_contacts(g) => {
                if self.contact_management_busy() {
                    return self
                        .contact_failure(g, "Wait for the reviewed contact change to settle.");
                }
                let l = self.contacts.listing.as_mut().unwrap();
                let id = contact.user_id;
                if l.opening.is_some() {
                    return;
                }
                if l.stale || l.values.get(&id) != Some(&contact) || !l.pending.is_empty() {
                    return self.contact_failure(g, "Contact changed. Choose it again.");
                }
                l.opening = Some(contact);
                l.serial += 1;
                let serial = l.serial;
                self.request(
                    Request::Contacts(Operation::Verify(g, id, serial)),
                    json!({"@type":"getUser","user_id":id}),
                );
            }
            _ => {}
        }
    }
    pub(super) fn update_contact(&mut self, v: &Value) {
        if self.contact_management_holds(number(&v["id"])) {
            return;
        }
        let own = self.access.known_own_user();
        let Some(l) = self.contacts.listing.as_mut() else {
            return;
        };
        if l.stale {
            return;
        }
        let id = number(&v["id"]);
        if !l.values.contains_key(&id) && !l.pending.contains(&id) {
            return;
        }
        let current = project(v, own);
        if !l.pending.contains(&id) && current.as_ref() == l.values.get(&id) {
            return;
        }
        if l.pending.contains(&id) {
            l.overrides.insert(id, current.clone());
        }
        if let Some(c) = &current {
            l.values.insert(id, c.clone());
        } else {
            l.values.remove(&id);
        }
        let revoked = l
            .opening
            .as_ref()
            .is_some_and(|c| c.user_id == id && Some(c) != current.as_ref());
        if revoked {
            l.opening = None;
            self.contact_failure(
                self.contacts.generation,
                "Contact changed. Choose it again.",
            );
        }
        self.publish_contacts()
    }
    pub(super) fn contact_reply(&mut self, op: Operation, v: &Value) {
        let g = match op {
            Operation::Ids(g)
            | Operation::User(g, _)
            | Operation::Verify(g, _, _)
            | Operation::Open(g, _, _) => g,
        };
        if !self.active_contacts(g) {
            return;
        }
        let own = self.access.known_own_user();
        let l = self.contacts.listing.as_mut().unwrap();
        match op {
            Operation::Ids(_) => {
                l.waiting_ids = false;
                let ids = v["user_ids"].as_array();
                if kind(v) != "users"
                    || ids.is_none_or(|ids| {
                        ids.len() > MAX_IDS || (l.query && ids.len() > SEARCH_LIMIT)
                    })
                {
                    self.contacts.close();
                    return self.contact_failure(
                        g,
                        if kind(v) == "error" {
                            error(v)
                        } else {
                            "Invalid contact list from Telegram.".into()
                        },
                    );
                }
                let mut seen = HashSet::new();
                l.ids = ids
                    .unwrap()
                    .iter()
                    .map(number)
                    .filter(|&id| positive_id(id) && seen.insert(id))
                    .collect();
                l.truncated = l.query && number(&v["total_count"]) > l.ids.len() as i64;
                self.contact_page(g);
            }
            Operation::User(_, id) => {
                if !l.pending.remove(&id) {
                    return;
                }
                let current = l.overrides.remove(&id).unwrap_or_else(|| {
                    if kind(v) != "user" || number(&v["id"]) != id {
                        l.failed += 1;
                        return None;
                    }
                    project(v, own)
                });
                if let Some(c) = current {
                    l.values.insert(id, c);
                } else {
                    l.values.remove(&id);
                }
                self.publish_contacts()
            }
            Operation::Verify(_, id, serial) => {
                if serial != l.serial {
                    return;
                }
                let Some(selection) = l.opening.as_ref().filter(|c| c.user_id == id) else {
                    return;
                };
                if Some(selection) != project(v, own).as_ref()
                    || l.values.get(&id) != Some(selection)
                {
                    l.opening = None;
                    if kind(v) == "user" && number(&v["id"]) == id {
                        self.update_contact(v);
                    }
                    return self.contact_failure(
                        g,
                        if kind(v) == "error" {
                            error(v)
                        } else {
                            "Contact changed. Choose it again.".into()
                        },
                    );
                }
                self.request(
                    Request::Contacts(Operation::Open(g, id, serial)),
                    json!({"@type":"createPrivateChat","user_id":id,"force":false}),
                );
            }
            Operation::Open(_, id, serial) => {
                if serial != l.serial {
                    return;
                }
                let Some(selection) = l.opening.take().filter(|c| c.user_id == id) else {
                    return;
                };
                if l.values.get(&id) != Some(&selection)
                    || kind(v) != "chat"
                    || !positive_id(number(&v["id"]))
                    || kind(&v["type"]) != "chatTypePrivate"
                    || number(&v["type"]["user_id"]) != id
                {
                    return self.contact_failure(
                        g,
                        if kind(v) == "error" {
                            error(v)
                        } else {
                            "Telegram did not return this contact's private chat.".into()
                        },
                    );
                }
                let chat_id = number(&v["id"]);
                self.ingest_chat(v);
                let chat = self.chats[&chat_id].clone();
                self.contacts.close();
                self.events.push_back(Event::Contacts(E::Opened {
                    generation: g,
                    user_id: id,
                    chat,
                }));
            }
        }
    }
}
