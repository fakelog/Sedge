//! A retained, paginated main block list. No raw sender ID is rendered.
use super::{Desktop, Tab};
use gpui_kit::{
    component::{avatar::Avatar, button::*, dialog::DialogId, *},
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::{
    AuthStage, Command,
    blocked::{BlockedCommand as C, BlockedEvent as E, Identity, Outcome, PeerKind, Sender},
    settings::SettingsCommand,
};

const PAGE: usize = 24;
#[derive(Default)]
pub(super) struct BlockedUi {
    opened: bool,
    revision: u64,
    rows: Vec<Identity>,
    unavailable: usize,
    loading: bool,
    more: bool,
    stale: bool,
    truncated: bool,
    error: Option<String>,
    page: usize,
    review: Option<Review>,
    serial: u64,
    dialog: Option<DialogId>,
    pending: Option<(u64, Identity)>,
    result: Option<(String, Outcome)>,
}
struct Review {
    revision: u64,
    identity: Identity,
}
impl BlockedUi {
    pub(super) fn opened(&self) -> bool {
        self.opened
    }
    pub(super) fn loading(&self) -> bool {
        self.loading
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn take_dialog(&mut self) -> Option<DialogId> {
        self.dialog.take()
    }
    fn eligible(&self, row: &Identity) -> bool {
        !self.loading
            && !self.stale
            && !self.truncated
            && !self.busy()
            && !ambiguous(row, &self.rows)
            && self.rows.contains(row)
    }
    fn valid_review(&self, r: &Review) -> bool {
        self.revision == r.revision && self.eligible(&r.identity)
    }
}
fn ambiguous(row: &Identity, rows: &[Identity]) -> bool {
    rows.iter().any(|other| {
        other.sender != row.sender
            && match (&row.username, &other.username) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, None) => {
                    other.kind == row.kind && other.name.to_lowercase() == row.name.to_lowercase()
                }
                _ => false,
            }
    })
}

fn kind_label(kind: PeerKind) -> &'static str {
    match kind {
        PeerKind::Person => "Person",
        PeerKind::Bot => "Bot",
        PeerKind::Group => "Group",
        PeerKind::Channel => "Channel",
    }
}
fn element_id(sender: Sender) -> (&'static str, u64) {
    match sender {
        Sender::User(id) => ("unblock-user", id as u64),
        Sender::Chat(id) => ("unblock-chat", id as u64),
    }
}

impl Desktop {
    pub(super) fn read_blocked_panel(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self
            .settings
            .view
            .as_ref()
            .filter(|v| v.tab == Tab::Blocked && !v.busy() && v.blocked.review.is_none())
        else {
            return;
        };
        let generation = v.generation;
        if !self.command(
            Command::Settings(SettingsCommand::Blocked {
                generation,
                action: C::Browse,
            }),
            cx,
        ) {
            let p = &mut self.settings.view.as_mut().unwrap().blocked;
            p.error = Some("Could not request the block list. Refresh to try again.".into());
            p.stale = true;
            cx.notify();
            return;
        }
        let p = &mut self.settings.view.as_mut().unwrap().blocked;
        let serial = p.serial;
        let revision = p.revision.saturating_add(1);
        *p = BlockedUi {
            opened: true,
            loading: true,
            revision,
            serial,
            ..Default::default()
        };
        cx.notify();
    }
    fn more_blocked(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.tab == Tab::Blocked
                && !v.busy()
                && v.blocked.more
                && !v.blocked.stale
                && !v.blocked.loading
                && v.blocked.review.is_none()
        }) else {
            return;
        };
        let (generation, revision) = (v.generation, v.blocked.revision);
        if self.command(
            Command::Settings(SettingsCommand::Blocked {
                generation,
                action: C::More { revision },
            }),
            cx,
        ) {
            self.settings.view.as_mut().unwrap().blocked.loading = true;
        } else {
            self.settings.view.as_mut().unwrap().blocked.error =
                Some("Could not request the next page. Try again.".into());
        }
        cx.notify();
    }
    pub(crate) fn open_unblock_review(
        &mut self,
        sender: Sender,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stage != Some(AuthStage::Ready)
            || self.account.signout_pending
            || self.disconnecting
            || self.is_closing()
            || self.block_user.pending()
            || w.has_active_dialog(cx)
            || w.has_active_sheet(cx)
        {
            return;
        }
        let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.tab == Tab::Blocked && !v.busy() && v.blocked.review.is_none())
        else {
            return;
        };
        let p = &mut v.blocked;
        let Some(target) = p
            .rows
            .iter()
            .find(|r| r.sender == sender && p.eligible(r))
            .cloned()
        else {
            return;
        };
        p.serial += 1;
        let (generation, serial, revision) = (v.generation, p.serial, p.revision);
        p.review = Some(Review {
            revision,
            identity: target.clone(),
        });
        let owner = cx.weak_entity();
        let dialog=w.open_dialog(cx,move|dialog,_,cx|{
            let cancel=owner.clone();let confirm=owner.clone();let dismissed=owner.clone();
            dialog.title("Unblock this account?")
                .on_ok(|_,_,_|false)
                .on_close(move|_,_,cx|{
                    let _=dismissed.update(cx,|app,cx|{
                        if let Some(v)=app.settings.view.as_mut().filter(|v|v.generation==generation&&v.blocked.serial==serial){
                            v.blocked.review=None;v.blocked.dialog=None;cx.notify();
                        }
                    });
                })
                .child(v_flex().gap_3()
                    .child(h_flex().gap_3().items_center()
                        .child(Avatar::new().name(target.name.clone()).with_size(px(44.)))
                        .child(v_flex().min_w_0().flex_1().gap_1()
                            .child(div().font_semibold().child(target.name.clone()))
                            .when_some(target.username.clone(),|d,u|d.child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("@{u}"))))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(kind_label(target.kind)))))
                    .child(div().text_sm().child("This removes only this account from your main block list. Your other privacy settings still apply. No message is sent."))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Sedge will recheck the account and verify the server list before reporting removal.")))
                .footer(h_flex().gap_2()
                    .child(Button::new("cancel-unblock").label("Cancel").on_click(move|_,w,cx|{
                        let _=cancel.update(cx,|app,cx|app.close_unblock_review(generation,serial,w,cx));
                    }))
                    .child(Button::new("confirm-unblock").danger().label("Unblock account").on_click(move|_,w,cx|{
                        let _=confirm.update(cx,|app,cx|app.confirm_unblock(generation,serial,w,cx));
                    })))
        });
        self.settings.view.as_mut().unwrap().blocked.dialog = Some(dialog);
        cx.notify();
    }
    fn close_unblock_review(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.blocked.serial == serial)
        {
            v.blocked.review = None;
            if let Some(id) = v.blocked.dialog.take() {
                w.close_dialog_by_id(id, cx);
            }
            cx.notify();
        }
    }
    fn confirm_unblock(
        &mut self,
        generation: u64,
        serial: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stage != Some(AuthStage::Ready)
            || self.account.signout_pending
            || self.disconnecting
            || self.is_closing()
            || self.block_user.pending()
            || !w.has_active_dialog(cx)
        {
            return;
        }
        let Some(v) = self.settings.view.as_ref().filter(|v| {
            v.generation == generation
                && v.tab == Tab::Blocked
                && !v.busy()
                && v.blocked.serial == serial
                && v.blocked.dialog.is_some()
        }) else {
            return;
        };
        let Some(r) = v
            .blocked
            .review
            .as_ref()
            .filter(|r| v.blocked.valid_review(r))
        else {
            return;
        };
        let (revision, reviewed) = (r.revision, r.identity.clone());
        if !self.command(
            Command::Settings(SettingsCommand::Blocked {
                generation,
                action: C::Unblock {
                    revision,
                    reviewed: reviewed.clone(),
                },
            }),
            cx,
        ) {
            self.settings.view.as_mut().unwrap().blocked.error =
                Some("Could not queue the request. No unblock was requested.".into());
            self.close_unblock_review(generation, serial, w, cx);
            return;
        }
        let p = &mut self.settings.view.as_mut().unwrap().blocked;
        p.pending = Some((revision, reviewed));
        p.result = None;
        p.error = None;
        self.close_unblock_review(generation, serial, w, cx);
    }
    pub(super) fn receive_blocked(
        &mut self,
        generation: u64,
        event: E,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stage != Some(AuthStage::Ready)
            || self.account.signout_pending
            || self.disconnecting
            || self.is_closing()
        {
            return;
        }
        let Some(v) = self
            .settings
            .view
            .as_mut()
            .filter(|v| v.generation == generation && v.blocked.opened)
        else {
            return;
        };
        let p = &mut v.blocked;
        match event {
            E::Page {
                revision,
                rows,
                loading,
                more,
                unavailable,
                stale,
                truncated,
                error,
            } => {
                if revision < p.revision {
                    return;
                }
                p.revision = revision;
                p.rows = rows;
                p.loading = loading;
                p.more = more;
                p.unavailable = unavailable;
                p.stale = stale;
                p.truncated = truncated;
                p.error = error;
                p.page = p.page.min(p.rows.len().saturating_sub(1) / PAGE);
                if p.review.as_ref().is_some_and(|r| !p.valid_review(r)) {
                    p.review = None;
                    if let Some(id) = p.dialog.take() {
                        w.close_dialog_by_id(id, cx);
                    }
                    p.error =
                        Some("The reviewed account changed. Refresh and review it again.".into());
                }
            }
            E::Changed {
                revision,
                sender,
                outcome,
            } if p
                .pending
                .as_ref()
                .is_some_and(|(r, row)| *r == revision && row.sender == sender) =>
            {
                let (_, row) = p.pending.take().unwrap();
                p.result = Some((row.name, outcome));
                p.stale = true; // wait for the authoritative page before granting another review
            }
            E::Changed { .. } => {}
        }
        cx.notify();
    }
    pub(super) fn blocked_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let p = &v.blocked;
        let start = (p.page * PAGE).min(p.rows.len());
        let end = (start + PAGE).min(p.rows.len());
        let result = p.result.as_ref().map(|(name, outcome)| match outcome {
            Outcome::Verified => (
                format!("{name} is no longer on your main block list."),
                false,
            ),
            Outcome::Rejected(e) | Outcome::Unverified(e) => (format!("{name}: {e}"), true),
        });
        v_flex().gap_4()
            .child(div().text_xl().font_semibold().child("Blocked accounts"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Review your main block list. Unblocking an account requires a separate confirmation."))
            .when_some(p.error.clone(),|d,e|d.child(div().text_sm().text_color(cx.theme().danger).child(e)))
            .when(p.busy(),|d|d.child(div().id("unblock-pending").test_support().text_sm().text_color(cx.theme().muted_foreground).child("Checking the account and verifying removal from the server list…")))
            .when_some(result,|d,(message,problem)|d.child(div().id("unblock-result").test_support().text_sm().text_color(if problem{cx.theme().danger}else{cx.theme().foreground}).child(message)))
            .when(p.loading,|d|d.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Loading blocked accounts…")))
            .when(!p.loading&&!p.stale&&p.rows.is_empty()&&p.unavailable==0&&!p.more,|d|d.child(div().text_sm().child(if p.opened{"No blocked accounts."}else{"Block list not loaded."})))
            .children(p.rows[start..end].iter().map(|row|self.blocked_row(row,cx)).collect::<Vec<_>>())
            .when(p.unavailable>0,|d|d.child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{} account details couldn't be loaded. These entries cannot be unblocked here.",p.unavailable))))
            .when(p.truncated,|d|d.child(div().text_xs().text_color(cx.theme().muted_foreground).child("This list exceeds the verification limit. Unblocking here is unavailable.")))
            .when(p.rows.len()>PAGE,|d|d.child(h_flex().gap_2().items_center()
                .child(Button::new("previous-blocked").small().label("Previous").disabled(start==0||p.busy()).on_click(cx.listener(|app,_,_,cx|{if let Some(v)=app.settings.view.as_mut(){v.blocked.page=v.blocked.page.saturating_sub(1);cx.notify();}})))
                .child(div().flex_1().text_xs().text_color(cx.theme().muted_foreground).child(format!("{}–{} of {} loaded",start+1,end,p.rows.len())))
                .child(Button::new("next-blocked").small().label("Next").disabled(end==p.rows.len()||p.busy())
                    .on_click(cx.listener(|app,_,_,cx|{if let Some(v)=app.settings.view.as_mut(){v.blocked.page+=1;cx.notify();}})))))
            .when(p.more,|d|d.child(Button::new("load-more-blocked").small().label("Load more").disabled(p.loading||v.busy()||p.stale)
                .on_click(cx.listener(|app,_,_,cx|app.more_blocked(cx)))))
            .into_any_element()
    }
    fn blocked_row(&self, row: &Identity, cx: &mut Context<Self>) -> AnyElement {
        let v = self.settings.view.as_ref().unwrap();
        let p = &v.blocked;
        let key = row.sender;
        let ambiguous = ambiguous(row, &p.rows);
        h_flex()
            .items_center()
            .gap_3()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .child(Avatar::new().name(row.name.clone()).with_size(px(36.)))
            .child(
                v_flex()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_semibold().child(row.name.clone()))
                    .when_some(row.username.clone(), |d, u| {
                        d.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("@{u}")),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(kind_label(row.kind)),
                    )
                    .when(ambiguous, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Similar identity; cannot distinguish this account here."),
                        )
                    }),
            )
            .child(
                Button::new(element_id(key))
                    .small()
                    .label("Unblock")
                    .accessibility_label(format!("Unblock {}", row.name))
                    .disabled(v.busy() || self.block_user.pending() || !p.eligible(row))
                    .on_click(
                        cx.listener(move |app, _, w, cx| app.open_unblock_review(key, w, cx)),
                    ),
            )
            .into_any_element()
    }
}
