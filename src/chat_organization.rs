//! Native contextual commands for a single, explicitly opened chat.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        radio::{Radio, RadioGroup},
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::HashMap;
use telegram_core::{
    AuthStage, ChatList, ChatOrganizationAction as Action, ChatOrganizationOutcome as Outcome,
    Command, MuteDuration, NotificationChoice,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    chat: i64,
    list: ChatList,
    generation: u64,
}
enum Availability {
    Checking,
    Ready(Vec<Action>),
    Rejected(String),
    ChoosingMute {
        actions: Vec<Action>,
        selected: Option<MuteDuration>,
    },
    Applying(Action),
    Finished(Action, Outcome),
}
#[derive(Default)]
pub(crate) struct ChatTools {
    generation: u64,
    menu: Option<(Target, Availability)>,
    pending: HashMap<i64, (Target, Action)>,
    errors: HashMap<i64, String>,
}
impl ChatTools {
    pub(crate) fn switch_busy(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn is_pending(&self, id: i64) -> bool {
        self.pending.contains_key(&id)
    }
    pub fn issue(&self, id: i64) -> Option<&str> {
        self.errors.get(&id).map(String::as_str)
    }
    pub fn invalidate(&mut self) {
        self.menu = None;
    }
}

impl Desktop {
    pub(crate) fn open_chat_organization(
        &mut self,
        id: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.stage, Some(AuthStage::Ready))
            || self.account.signout_pending
            || self.conversation.chat_id != Some(id)
            || self.chat_tools.is_pending(id)
            // The member entry lives in this dialog. Opening it cannot
            // revoke an existing voice/video/album review or unsettled owner.
            || self.voice_recorder.active_work()
            || self.attachments.video_work_active()
            || self.attachments.album_work_active()
            || self.attachments.sticker_work_active()
            || self.text_delivery.modal_active()
            || self.text_delivery.submitted_in(id)
        {
            return;
        }
        let Some(generation) = self.chat_tools.generation.checked_add(1) else {
            return;
        };
        let target = Target {
            chat: id,
            list: self.discovery.list,
            generation,
        };
        if !self.command(
            Command::InspectChatOrganization {
                chat_id: id,
                list: target.list,
                generation,
            },
            cx,
        ) {
            return;
        }
        self.chat_tools.generation = generation;
        self.chat_tools.menu = Some((target, Availability::Checking));
        self.chat_tools.errors.remove(&id);
        let owner = cx.entity();
        let panel = cx.new(|cx| {
            let updates = cx.observe(&owner, |_, _, cx| cx.notify());
            Panel {
                owner: owner.downgrade(),
                target,
                _updates: updates,
            }
        });
        let dismissed = owner.downgrade();
        w.open_dialog(cx, move |dialog, _, _| {
            let dismissed = dismissed.clone();
            dialog
                .title("Chat actions")
                .child(panel.clone())
                .on_close(move |_, _, cx| {
                    let _ = dismissed.update(cx, |v, cx| {
                        if v.chat_tools
                            .menu
                            .as_ref()
                            .is_some_and(|(t, _)| *t == target)
                        {
                            v.chat_tools.invalidate();
                            cx.notify();
                        }
                    });
                })
        });
        cx.notify();
    }
    pub(crate) fn chat_organization_reply(
        &mut self,
        chat: i64,
        list: ChatList,
        generation: u64,
        actions: Result<Vec<Action>, String>,
        cx: &mut Context<Self>,
    ) {
        let target = Target {
            chat,
            list,
            generation,
        };
        if self.conversation.chat_id == Some(chat)
            && self.discovery.list == list
            && (matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Checking))if *t==target)
                || (actions.is_err()
                    && matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Ready(_)))if *t==target)))
        {
            self.chat_tools.menu = Some((
                target,
                match actions {
                    Ok(actions) => Availability::Ready(actions),
                    Err(error) => Availability::Rejected(error),
                },
            ));
            cx.notify();
        }
    }
    fn add_contact_from_chat_actions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Ready(_)))if *t==target)
            && self.discovery.list == target.list
            && self.conversation.chat_id == Some(target.chat)
        {
            self.open_add_contact_review(target.chat, w, cx);
        }
    }
    fn context_block_from_chat_actions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.chat_tools.menu.as_ref(), Some((t, Availability::Ready(_))) if *t == target)
            && self.discovery.list == target.list
            && self.conversation.chat_id == Some(target.chat)
        {
            self.open_context_block(target.chat, w, cx);
        }
    }
    fn cloud_draft_from_chat_actions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Ready(_)))if *t==target)
            && self.discovery.list == target.list
            && self.conversation.chat_id == Some(target.chat)
        {
            self.open_cloud_draft(target.chat, w, cx);
        }
    }
    fn profile_photos_from_chat_actions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Ready(_)))if *t==target)
            && self.discovery.list == target.list
            && self.conversation.chat_id == Some(target.chat)
        {
            self.open_profile_photos(target.chat, w, cx);
        }
    }
    fn info_from_chat_actions(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Ready(_)))if *t==target)
            && self.discovery.list == target.list
            && self.conversation.chat_id == Some(target.chat)
        {
            self.open_group_info(target.chat, w, cx);
        }
    }
    fn members_from_chat_actions(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.chat_tools.menu.as_ref(), Some((t, Availability::Ready(_))) if *t == target)
            && self.discovery.list == target.list
            && self.conversation.chat_id == Some(target.chat)
        {
            self.open_member_overview(target.chat, w, cx);
        }
    }
    fn open_mute_duration(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.conversation.chat_id != Some(target.chat)
            || self.discovery.list != target.list
            || self.chat_tools.is_pending(target.chat)
        {
            return;
        }
        let Some((t, Availability::Ready(actions))) = self.chat_tools.menu.as_ref() else {
            return;
        };
        if *t != target
            || !actions
                .iter()
                .any(|a| matches!(a, Action::Notifications(NotificationChoice::MuteFor(_))))
        {
            return;
        }
        self.chat_tools.menu = Some((
            target,
            Availability::ChoosingMute {
                actions: actions.clone(),
                selected: None,
            },
        ));
        cx.notify();
    }
    fn select_mute_duration(
        &mut self,
        target: Target,
        duration: MuteDuration,
        cx: &mut Context<Self>,
    ) {
        if self.conversation.chat_id != Some(target.chat) || self.discovery.list != target.list {
            return;
        }
        if let Some((t, Availability::ChoosingMute { actions, selected })) =
            self.chat_tools.menu.as_mut()
        {
            if *t == target
                && actions.contains(&Action::Notifications(NotificationChoice::MuteFor(
                    duration,
                )))
            {
                *selected = Some(duration);
                cx.notify();
            }
        }
    }
    fn back_mute_duration(&mut self, target: Target, cx: &mut Context<Self>) {
        if let Some((t, Availability::ChoosingMute { actions, .. })) = self.chat_tools.menu.as_ref()
        {
            if *t == target {
                self.chat_tools.menu = Some((target, Availability::Ready(actions.clone())));
                cx.notify();
            }
        }
    }
    fn apply_chat_organization(&mut self, target: Target, action: Action, cx: &mut Context<Self>) {
        if self.conversation.chat_id != Some(target.chat)
            || self.discovery.list != target.list
            || self.chat_tools.is_pending(target.chat)
            || !self.chat_tools.menu.as_ref().is_some_and(|(t, state)| {
                *t == target
                    && match state {
                        Availability::Ready(actions) => {
                            actions.contains(&action)
                                && !matches!(
                                    action,
                                    Action::Notifications(NotificationChoice::MuteFor(_))
                                )
                        }
                        Availability::ChoosingMute {
                            actions,
                            selected: Some(d),
                        } => {
                            action == Action::Notifications(NotificationChoice::MuteFor(*d))
                                && actions.contains(&action)
                        }
                        _ => false,
                    }
            })
        {
            return;
        }
        if self.command(
            Command::ChangeChatOrganization {
                chat_id: target.chat,
                list: target.list,
                generation: target.generation,
                action,
            },
            cx,
        ) {
            self.chat_tools
                .pending
                .insert(target.chat, (target, action));
            self.chat_tools.menu = Some((target, Availability::Applying(action)));
            cx.notify();
        }
    }
    pub(crate) fn chat_organization_result(
        &mut self,
        chat: i64,
        list: ChatList,
        generation: u64,
        action: Action,
        outcome: Outcome,
        cx: &mut Context<Self>,
    ) {
        let target = Target {
            chat,
            list,
            generation,
        };
        if self.chat_tools.pending.get(&chat) != Some(&(target, action)) {
            return;
        }
        self.chat_tools.pending.remove(&chat);
        match &outcome {
            Outcome::Failed(error) => {
                self.chat_tools.errors.insert(chat, error.clone());
            }
            Outcome::AcceptedNeedsRefresh => {
                self.chat_tools.errors.insert(chat,if matches!(action,Action::Notifications(_)){"Requested notification setting not verified. Check before repeating it.".into()}else{"Telegram accepted the action, but current state could not be refreshed. Check before repeating it.".into()});
            }
            Outcome::Applied => {
                self.chat_tools.errors.remove(&chat);
            }
        }
        if matches!(self.chat_tools.menu.as_ref(),Some((t,Availability::Applying(a)))if *t==target&&*a==action)
        {
            self.chat_tools.menu = Some((target, Availability::Finished(action, outcome)));
        }
        cx.notify();
    }
}

fn label(action: Action, list_name: &str) -> String {
    match action {
        Action::MoveTo(ChatList::Archive) => "Archive chat".into(),
        Action::MoveTo(ChatList::Main) => "Move out of archive".into(),
        Action::MoveTo(ChatList::Folder(_)) => "Move to folder".into(),
        Action::SetPinned(true) => format!("Pin in {list_name}"),
        Action::SetPinned(false) => format!("Unpin from {list_name}"),
        Action::MarkUnread => "Mark as unread".into(),
        Action::MarkRead => "Mark as read".into(),
        Action::Notifications(NotificationChoice::Mute) => "Mute indefinitely".into(),
        Action::Notifications(NotificationChoice::MuteFor(d)) => format!("Mute for {}", d.label()),
        Action::Notifications(NotificationChoice::Unmute) => "Unmute notifications".into(),
        Action::Notifications(NotificationChoice::Default) => {
            "Use default notification setting".into()
        }
    }
}
fn action_id(action: Action) -> &'static str {
    match action {
        Action::MoveTo(ChatList::Archive) => "archive-chat",
        Action::MoveTo(ChatList::Main) => "unarchive-chat",
        Action::MoveTo(ChatList::Folder(_)) => "move-folder",
        Action::SetPinned(true) => "pin-chat",
        Action::SetPinned(false) => "unpin-chat",
        Action::MarkUnread => "mark-chat-unread",
        Action::MarkRead => "mark-chat-read",
        Action::Notifications(NotificationChoice::Mute) => "mute-chat",
        Action::Notifications(NotificationChoice::MuteFor(d)) => match d {
            MuteDuration::Hour => "mute-for-hour",
            MuteDuration::EightHours => "mute-for-eight-hours",
            MuteDuration::Day => "mute-for-day",
            MuteDuration::Week => "mute-for-week",
        },
        Action::Notifications(NotificationChoice::Unmute) => "unmute-chat",
        Action::Notifications(NotificationChoice::Default) => "default-chat-notifications",
    }
}

struct Panel {
    owner: WeakEntity<Desktop>,
    target: Target,
    _updates: Subscription,
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().gap_3().min_w_0();
        let Some(owner) = self.owner.upgrade() else {
            return body.child("Session closed.").into_any_element();
        };
        let view = owner.read(cx);
        let target = self.target;
        let action_state = view
            .chat_tools
            .menu
            .as_ref()
            .filter(|(t, _)| *t == target)
            .map(|(_, state)| state);
        let title = view
            .inbox
            .read(cx)
            .delegate()
            .title(target.chat)
            .unwrap_or("Conversation")
            .to_owned();
        let list_name = view
            .discovery
            .lists()
            .into_iter()
            .find(|(l, _)| *l == target.list)
            .map(|(_, name)| name)
            .unwrap_or_else(|| "this list".into());
        let body = body.child(div().font_semibold().truncate().child(title));
        if view.conversation.chat_id != Some(target.chat) || view.discovery.list != target.list {
            return body
                .child("The chat or folder changed. Reopen its actions.")
                .into_any_element();
        }
        match action_state {
            Some(Availability::Checking) => body
                .child("Checking available chat actions…")
                .into_any_element(),
            Some(Availability::Ready(actions)) => {
                let add_contact =
                    view.add_contact_available(target.chat, cx) && !view.contact_management.busy();
                let last_contact = view.contact_management.last_add(target.chat);
                let can_block = view.can_start_block_user(target.chat, cx);
                let member_kind = view.member_overview_available(target.chat, cx);
                let info_kind = view.group_info_available(target.chat, cx);
                let profile_photos = view.profile_gallery_available(target.chat, cx);
                let cloud_draft = view.cloud_draft_available(target.chat, cx);
                let last_block = view.block_user.last_for(target.chat);
                if actions.is_empty()
                    && !add_contact
                    && !can_block
                    && member_kind.is_none()
                    && info_kind.is_none()
                    && !profile_photos
                    && !cloud_draft
                    && last_contact.is_none()
                    && last_block.is_none()
                {
                    return body.child("No organization actions are available for this chat in the current list.").into_any_element();
                }
                let mut organization = v_flex().gap_1();
                let mut notifications = v_flex().gap_1();
                let mut has_org = false;
                let mut has_notifications = false;
                let has_timed = actions
                    .iter()
                    .any(|a| matches!(a, Action::Notifications(NotificationChoice::MuteFor(_))));
                if has_timed {
                    let weak = owner.downgrade();
                    notifications = notifications.child(
                        Button::new("choose-mute-duration")
                            .ghost()
                            .w_full()
                            .label("Mute for…")
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |ui, cx| ui.open_mute_duration(target, cx));
                            }),
                    );
                    has_notifications = true;
                }
                for &action in actions {
                    if matches!(
                        action,
                        Action::Notifications(NotificationChoice::MuteFor(_))
                    ) {
                        continue;
                    }
                    let weak = owner.downgrade();
                    let button = Button::new(action_id(action))
                        .ghost()
                        .w_full()
                        .label(label(action, &list_name))
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.apply_chat_organization(target, action, cx)
                            });
                        });
                    if matches!(action, Action::Notifications(_)) {
                        notifications = notifications.child(button);
                        has_notifications = true;
                    } else {
                        organization = organization.child(button);
                        has_org = true;
                    }
                }
                let controls = v_flex()
                    .gap_3()
                    .min_w_0()
                    .when(cloud_draft, |v| {
                        let weak = owner.downgrade();
                        v.child(
                            Button::new("view-cloud-draft")
                                .ghost()
                                .w_full()
                                .label("Cloud draft…")
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |ui, cx| {
                                        ui.cloud_draft_from_chat_actions(target, w, cx)
                                    });
                                }),
                        )
                    })
                    .when(profile_photos, |v| {
                        let weak = owner.downgrade();
                        v.child(
                            Button::new("open-profile-photos")
                                .ghost()
                                .w_full()
                                .label("Profile photos…")
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |ui, cx| {
                                        ui.profile_photos_from_chat_actions(target, w, cx)
                                    });
                                }),
                        )
                    })
                    .when_some(info_kind, |v, kind| {
                        let weak = owner.downgrade();
                        v.child(
                            Button::new("open-group-info")
                                .ghost()
                                .w_full()
                                .label(crate::group_info::label(kind))
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |view, cx| {
                                        view.info_from_chat_actions(target, w, cx)
                                    });
                                }),
                        )
                    })
                    .when_some(member_kind, |v, kind| {
                        let weak = owner.downgrade();
                        v.child(
                            Button::new("open-member-overview")
                                .ghost()
                                .w_full()
                                .label(crate::member_overview::label(kind))
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |view, cx| {
                                        view.members_from_chat_actions(target, w, cx)
                                    });
                                }),
                        )
                    })
                    .when(has_org, |v| {
                        v.child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Organization"),
                                )
                                .child(organization),
                        )
                    })
                    .when(has_notifications, |v| {
                        v.child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Notifications"),
                                )
                                .child(notifications),
                        )
                    })
                    .when(
                        add_contact || can_block || last_contact.is_some() || last_block.is_some(),
                        |v| {
                            let contact_owner = owner.downgrade();
                            let block_owner = owner.downgrade();
                            v.child(
                                v_flex()
                                    .gap_1()
                                    .border_t_1()
                                    .border_color(cx.theme().border)
                                    .pt_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("Contact"),
                                    )
                                    .when(add_contact, |d| {
                                        d.child(
                                            Button::new("add-contact-action")
                                                .ghost()
                                                .w_full()
                                                .label("Add to contacts…")
                                                .on_click(move |_, w, cx| {
                                                    let _ = contact_owner.update(cx, |v, cx| {
                                                        v.add_contact_from_chat_actions(
                                                            target, w, cx,
                                                        )
                                                    });
                                                }),
                                        )
                                    })
                                    .when(can_block, |d| {
                                        d.child(
                                            Button::new("block-user-action")
                                                .ghost()
                                                .danger()
                                                .w_full()
                                                .label("Block user…")
                                                .on_click(move |_, w, cx| {
                                                    let _ = block_owner.update(cx, |v, cx| {
                                                        v.context_block_from_chat_actions(
                                                            target, w, cx,
                                                        )
                                                    });
                                                }),
                                        )
                                    })
                                    .when_some(last_contact, |d, text| {
                                        d.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(text),
                                        )
                                    })
                                    .when_some(last_block, |d, text| {
                                        d.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(text),
                                        )
                                    }),
                            )
                        },
                    );
                let cap = px((f32::from(w.viewport_size().height) - 190.).clamp(150., 620.));
                body.child(
                    // Observe the viewport, not the scrollable wrapper's
                    // internally assigned element ID.
                    div()
                        .id("chat-actions-scroll")
                        .test_support()
                        .w_full()
                        .min_h_0()
                        .max_h(cap)
                        .child(
                            controls
                                .max_h(cap)
                                .overflow_y_scrollbar()
                                .id("chat-actions-content-scroll"),
                        ),
                )
                .into_any_element()
            }
            Some(Availability::ChoosingMute { actions, selected }) => {
                let durations = actions
                    .iter()
                    .filter_map(|a| match a {
                        Action::Notifications(NotificationChoice::MuteFor(d)) => Some(*d),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let select_owner = owner.downgrade();
                let select_values = durations.clone();
                let back = owner.downgrade();
                let submit = owner.downgrade();
                let chosen = *selected;
                body.child(div().font_semibold().child("Mute this chat for"))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Only this chat’s mute timer changes. When it expires, the chat is explicitly unmuted. Use default restores the inherited setting."))
                    .child(RadioGroup::vertical("chat-mute-duration-options").gap_2()
                        .selected_index(durations.iter().position(|d|Some(*d)==chosen))
                        .on_change(move|ix,_,cx|{
                            if let Some(d)=select_values.get(*ix){
                                let _=select_owner.update(cx,|ui,cx|ui.select_mute_duration(target,*d,cx));
                            }
                        }).children(durations.iter().map(|d|Radio::new(action_id(Action::Notifications(NotificationChoice::MuteFor(*d)))).label(d.label()))))
                    .child(h_flex().justify_end().gap_2()
                        .child(Button::new("back-mute-duration").ghost().label("Back").on_click(move|_,_,cx|{let _=back.update(cx,|ui,cx|ui.back_mute_duration(target,cx));}))
                        .child(Button::new("confirm-mute-duration").primary().label(chosen.map(|d|format!("Mute for {}",d.label())).unwrap_or_else(||"Mute".into()))
                            .disabled(chosen.is_none()).on_click(move|_,w,cx|{
                                if w.is_window_active()&&w.visibility().is_visible()&&let Some(d)=chosen {
                                    let _=submit.update(cx,|ui,cx|ui.apply_chat_organization(target,Action::Notifications(NotificationChoice::MuteFor(d)),cx));
                                }
                            })))
                    .into_any_element()
            }
            Some(Availability::Rejected(reason)) => body
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(reason.clone()),
                )
                .child(
                    Button::new("close-chat-actions")
                        .label("Close")
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                )
                .into_any_element(),
            Some(Availability::Applying(action)) => body
                .child(format!("{}…", label(*action, &list_name)))
                .child(if matches!(action, Action::Notifications(_)) {
                    "Checking current notification settings and verifying the requested change…"
                } else {
                    "Waiting for Telegram to accept the change."
                })
                .into_any_element(),
            Some(Availability::Finished(action, outcome)) => {
                let message = match (action,outcome) {
                    (Action::Notifications(choice),Outcome::Applied)=>format!("{} Current Telegram setting verified; server synchronization is not independently confirmed.", match choice {
                        NotificationChoice::Mute=>"Muted indefinitely.".to_owned(),
                        NotificationChoice::MuteFor(d)=>format!("Muted for {}.",d.label()),
                        NotificationChoice::Unmute=>"Explicitly unmuted.".to_owned(),
                        NotificationChoice::Default=>"Using the chat type’s default notification setting.".to_owned(),
                    }),
                    (_,Outcome::Applied)=>"Telegram accepted the action. The chat state has been refreshed.".to_owned(),
                    (Action::Notifications(_),Outcome::AcceptedNeedsRefresh)=>"The Telegram client accepted the change, but the requested notification setting could not be verified. Check before repeating it.".to_owned(),
                    (_,Outcome::AcceptedNeedsRefresh)=>"Telegram accepted the action, but current state could not be refreshed. Check before repeating it.".to_owned(),
                    (_,Outcome::Failed(e))=>e.clone(),
                };
                body.child(
                    div()
                        .id("chat-organization-result")
                        .test_support()
                        .role(Role::Label)
                        .aria_value(message.clone())
                        .text_sm()
                        .when(!matches!(outcome, Outcome::Applied), |v| {
                            v.text_color(cx.theme().danger)
                        })
                        .child(message),
                )
                .child(
                    Button::new("close-chat-actions")
                        .label("Done")
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                )
                .into_any_element()
            }
            None => body
                .child("The action selection expired. Reopen chat actions.")
                .into_any_element(),
        }
    }
}
