//! Two correlated, read-only storage probes owned by the active Settings
//! generation and an explicit tab-entry/refresh request. No auto retries.
use super::{E, Operation as SettingsOperation, Request, State, TIMEOUT, error, kind};
use crate::{
    Event,
    storage_statistics::{self as stats, StorageCommand as C, StorageEvent as U},
};
use serde_json::{Value, json};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Fast,
    Detailed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) struct Operation {
    generation: u64,
    request: u64,
    probe: Probe,
}
impl Operation {
    pub(super) fn generation(self) -> u64 {
        self.generation
    }
}
#[derive(Default)]
pub(super) struct Storage {
    latest: u64,
    pending: Option<Pending>,
}
struct Pending {
    request: u64,
    deadline: Instant,
    fast: bool,
    detailed: bool,
}
impl State {
    fn storage_event(&mut self, generation: u64, event: U) {
        self.events
            .push_back(Event::Settings(E::Storage { generation, event }));
    }
    fn storage_drop_requests(&mut self, g: u64, request: Option<u64>) {
        let matching = |q: &Request| matches!(q,Request::Settings(SettingsOperation::Storage(o)) if o.generation==g&&request.is_none_or(|r|o.request==r));
        self.take_queued_requests(matching);
        self.pending.retain(|_, q| !matching(q));
    }
    pub(super) fn close_storage_reads(&mut self) {
        self.storage_drop_requests(self.settings.generation, None);
    }
    pub(super) fn storage_command(&mut self, g: u64, cmd: C) {
        if !self.settings_active(g) {
            return;
        }
        match cmd {
            C::Refresh { request } => {
                let w = self.settings.workspace.as_mut().unwrap();
                if request == 0 || request <= w.storage.latest {
                    return;
                }
                w.storage.latest = request;
                let previous = w.storage.pending.take().map(|p| p.request);
                if let Some(old) = previous {
                    self.storage_drop_requests(g, Some(old));
                }
                self.settings.workspace.as_mut().unwrap().storage.pending = Some(Pending {
                    request,
                    deadline: Instant::now() + TIMEOUT,
                    fast: true,
                    detailed: true,
                });
                self.request(
                    Request::Settings(SettingsOperation::Storage(Operation {
                        generation: g,
                        request,
                        probe: Probe::Fast,
                    })),
                    json!({"@type":"getStorageStatisticsFast"}),
                );
                self.request(
                    Request::Settings(SettingsOperation::Storage(Operation {
                        generation: g,
                        request,
                        probe: Probe::Detailed,
                    })),
                    json!({"@type":"getStorageStatistics","chat_limit":stats::CHAT_LIMIT}),
                );
            }
            C::Cancel { request } => {
                let w = self.settings.workspace.as_mut().unwrap();
                if w.storage
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.request == request)
                {
                    w.storage.pending = None;
                    self.storage_drop_requests(g, Some(request));
                }
            }
        }
    }
    pub(super) fn storage_reply(&mut self, o: Operation, v: &Value) {
        if !self.settings_active(o.generation) {
            return;
        }
        let w = self.settings.workspace.as_mut().unwrap();
        let Some(p) = w
            .storage
            .pending
            .as_mut()
            .filter(|p| p.request == o.request)
        else {
            return;
        };
        let flag = match o.probe {
            Probe::Fast => &mut p.fast,
            Probe::Detailed => &mut p.detailed,
        };
        if !*flag {
            return;
        }
        *flag = false;
        let exhausted = !p.fast && !p.detailed;
        if exhausted {
            w.storage.pending = None;
        }
        let failure = || {
            if kind(v) == "error" {
                error(v)
            } else {
                "TDLib returned malformed or inconsistent storage statistics.".into()
            }
        };
        let event = match o.probe {
            Probe::Fast => U::Fast {
                request: o.request,
                result: stats::fast(v).ok_or_else(failure),
            },
            Probe::Detailed => U::Detailed {
                request: o.request,
                result: stats::detailed(v, |id| self.chats.get(&id).map(|c| c.title.clone()))
                    .ok_or_else(failure),
            },
        };
        self.storage_event(o.generation, event);
    }
    pub(super) fn tick_storage(&mut self, g: u64, now: Instant) {
        if !self.settings_active(g) {
            return;
        }
        let w = self.settings.workspace.as_mut().unwrap();
        if !w
            .storage
            .pending
            .as_ref()
            .is_some_and(|p| now >= p.deadline)
        {
            return;
        }
        let p = w.storage.pending.take().unwrap();
        self.storage_drop_requests(g, Some(p.request));
        let why = || "Storage statistics did not arrive. Refresh to try again.".to_owned();
        if p.fast {
            self.storage_event(
                g,
                U::Fast {
                    request: p.request,
                    result: Err(why()),
                },
            );
        }
        if p.detailed {
            self.storage_event(
                g,
                U::Detailed {
                    request: p.request,
                    result: Err(why()),
                },
            );
        }
    }
}
