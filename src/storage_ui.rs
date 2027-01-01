//! The Storage tab is a read-only snapshot of TDLib's own local statistics.
//! No filesystem scan, file removal, cache optimizer, or remote message action.
use super::{Desktop, Tab};
use gpui_kit::{component::*, prelude::FluentBuilder as _, *};
use telegram_core::{
    AuthStage, Command,
    settings::SettingsCommand,
    storage_statistics::{
        Breakdown, FastStatistics, StorageCommand as C, StorageEvent as E, Usage,
    },
};

#[derive(Default)]
pub(super) struct StorageUi {
    sequence: u64,
    current: Option<u64>,
    fast: Option<Result<FastStatistics, String>>,
    detailed: Option<Result<Breakdown, String>>,
}
impl StorageUi {
    pub(super) fn loading(&self) -> bool {
        self.current.is_some() && (self.fast.is_none() || self.detailed.is_none())
    }
    fn begin(&mut self) -> Option<u64> {
        let request = self.sequence.checked_add(1)?;
        self.sequence = request;
        self.current = Some(request);
        self.fast = None;
        self.detailed = None;
        Some(request)
    }
    fn clear(&mut self) -> Option<u64> {
        self.fast = None;
        self.detailed = None;
        self.current.take()
    }
    fn receive(&mut self, event: E) {
        match event {
            E::Fast { request, result } if self.current == Some(request) && self.fast.is_none() => {
                self.fast = Some(result)
            }
            E::Detailed { request, result }
                if self.current == Some(request) && self.detailed.is_none() =>
            {
                self.detailed = Some(result)
            }
            _ => {}
        }
    }
}
fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1
    }
    format!("{value:.1} {}", UNITS[unit])
}
fn usage(u: Usage) -> String {
    format!(
        "{} · {} {}",
        human_bytes(u.bytes),
        u.files,
        if u.files == 1 { "file" } else { "files" }
    )
}
fn heading(title: &'static str, description: &'static str, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().font_semibold().text_base().child(title))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(description),
        )
}
fn row(
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .child(name.into()),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(value.into()),
        )
}
impl Desktop {
    pub(super) fn read_storage_panel(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.tab == Tab::Storage && !v.busy() && v.reviewing.is_none())
        else {
            return;
        };
        let generation = v.generation;
        let Some(request) = v.storage.begin() else {
            return;
        };
        if !self.command(
            Command::Settings(SettingsCommand::Storage {
                generation,
                action: C::Refresh { request },
            }),
            cx,
        ) {
            if let Some(v) = self
                .settings
                .view
                .as_mut()
                .filter(|v| v.generation == generation)
            {
                let why = "The session could not accept the storage read. Refresh to try again."
                    .to_owned();
                v.storage.receive(E::Fast {
                    request,
                    result: Err(why.clone()),
                });
                v.storage.receive(E::Detailed {
                    request,
                    result: Err(why),
                });
            }
        }
        cx.notify();
    }
    pub(super) fn leave_storage_panel(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.settings.view.as_mut() else {
            return;
        };
        let generation = v.generation;
        if let Some(request) = v.storage.clear() {
            let _ = self.command(
                Command::Settings(SettingsCommand::Storage {
                    generation,
                    action: C::Cancel { request },
                }),
                cx,
            );
        }
    }
    pub(super) fn receive_storage(&mut self, generation: u64, event: E, cx: &mut Context<Self>) {
        if self.stage != Some(AuthStage::Ready) || self.account.signout_pending || self.is_closing()
        {
            return;
        }
        if let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.tab == Tab::Storage)
        {
            v.storage.receive(event);
            cx.notify()
        }
    }
    pub(super) fn storage_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.settings.view.as_ref() else {
            return div().into_any_element();
        };
        let s = &v.storage;
        let mut fast = v_flex()
            .id("storage-fast")
            .test_support()
            .gap_3()
            .child(heading(
                "Quick estimate",
                "Approximate local TDLib usage, not whole-disk space.",
                cx,
            ));
        match &s.fast {
            None => {
                fast = fast.child(
                    div()
                        .id("storage-fast-loading")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Reading quick estimate…"),
                )
            }
            Some(Err(e)) => {
                fast = fast.child(
                    div()
                        .id("storage-fast-error")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(e.clone()),
                )
            }
            Some(Ok(f)) => {
                fast = fast
                    .child(
                        div()
                            .id("storage-fast-files")
                            .test_support()
                            .text_xl()
                            .font_semibold()
                            .child(format!("≈ {}", usage(f.files))),
                    )
                    .child(row("Account database", human_bytes(f.database_bytes), cx))
                    .child(row("Language data", human_bytes(f.language_pack_bytes), cx))
                    .child(row("TDLib logs", human_bytes(f.log_bytes), cx));
            }
        }
        let mut detail = v_flex()
            .id("storage-detailed")
            .test_support()
            .gap_3()
            .child(heading(
                "Measured file cache",
                "Exact snapshot reported by TDLib; sizes are rounded for display.",
                cx,
            ));
        match &s.detailed {
            None => {
                detail = detail.child(
                    div()
                        .id("storage-detailed-loading")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Measuring file cache…"),
                )
            }
            Some(Err(e)) => {
                detail = detail.child(
                    div()
                        .id("storage-detailed-error")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(e.clone()),
                )
            }
            Some(Ok(d)) => {
                detail = detail.child(
                    div()
                        .id("storage-exact-total")
                        .test_support()
                        .text_xl()
                        .font_semibold()
                        .child(usage(d.total)),
                );
                if d.categories.is_empty() {
                    detail = detail.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("No cached files included in this snapshot."),
                    );
                } else {
                    let mut list = v_flex()
                        .gap_3()
                        .child(div().text_sm().font_semibold().child("By file type"));
                    for c in &d.categories {
                        let ratio = if d.total.bytes == 0 {
                            0.
                        } else {
                            c.usage.bytes as f64 / d.total.bytes as f64
                        };
                        list = list.child(
                            v_flex()
                                .id(("storage-category", c.category as u64))
                                .test_support()
                                .gap_1()
                                .child(row(c.category.label(), usage(c.usage), cx))
                                .child(
                                    div().h(px(4.)).rounded_full().bg(cx.theme().muted).child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio.clamp(0., 1.) as f32))
                                            .rounded_full()
                                            .bg(cx.theme().primary),
                                    ),
                                ),
                        );
                    }
                    detail = detail.child(list);
                }
                if !d.chats.is_empty() {
                    let mut list = v_flex().gap_2().child(heading(
                        "Largest conversations",
                        "Up to 10; other conversations and unassigned files share one entry.",
                        cx,
                    ));
                    for c in &d.chats {
                        let label = if c.chat_id == 0 {
                            "Other chats and unassigned".into()
                        } else {
                            c.title
                                .clone()
                                .unwrap_or_else(|| format!("Chat {}", c.chat_id))
                        };
                        list = list.child(
                            v_flex()
                                .id(("storage-chat", c.chat_id as u64))
                                .test_support()
                                .gap_1()
                                .child(row(label, usage(c.usage), cx))
                                .when(!c.categories.is_empty(), |r| {
                                    r.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "Top file types: {}",
                                                c.categories
                                                    .iter()
                                                    .take(3)
                                                    .map(|t| {
                                                        format!(
                                                            "{} {}",
                                                            t.category.label(),
                                                            human_bytes(t.usage.bytes)
                                                        )
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join(" · ")
                                            )),
                                    )
                                }),
                        );
                    }
                    detail = detail.child(list);
                }
            }
        }
        v_flex()
            .gap_5()
            .child(heading(
                "Storage",
                "Local statistics only. Refresh to update the snapshot. No files are removed.",
                cx,
            ))
            .child(fast)
            .child(div().h(px(1.)).bg(cx.theme().border))
            .child(detail)
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::{StorageUi, human_bytes};
    use telegram_core::storage_statistics::StorageEvent as E;
    #[test]
    fn byte_labels_and_stale_reply_model() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1024 * 1024 + 512), "1.0 MiB");
        let mut s = StorageUi::default();
        let a = s.begin().unwrap();
        assert!(s.loading());
        let b = s.begin().unwrap();
        s.receive(E::Fast {
            request: a,
            result: Err("stale".into()),
        });
        assert!(s.fast.is_none());
        s.receive(E::Fast {
            request: b,
            result: Err("current".into()),
        });
        assert!(s.fast.is_some());
        assert!(s.loading());
        assert_eq!(s.clear(), Some(b));
        s.receive(E::Detailed {
            request: b,
            result: Err("late".into()),
        });
        assert!(s.detailed.is_none());
    }
}
