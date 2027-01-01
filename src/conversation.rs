use crate::attachments::media_row;
use crate::discovery::SearchScope;
use crate::message_actions::{ComposeIntent, Target};
use crate::polls::poll_card;
use crate::reactions::reaction_summary;
use crate::{chat_list::inbox_list, desktop::Desktop};
use gpui_kit::component::{
    avatar::Avatar,
    bubble::{Bubble, BubbleContent, BubbleVariant},
    message::{Message as MessageRow, MessageAlignment, MessageContent, MessageHeader},
};
use gpui_kit::{
    component::{
        button::*, input::Textarea, message_scroller::MessageScroller,
        scroll::ScrollableElement as _, *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::Message;

impl Desktop {
    pub(crate) fn chat_workspace(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Below the combined readable widths, show one pane with a real Back action.
        let narrow = Self::narrow(window);
        h_flex()
            .size_full()
            .items_stretch()
            .when(
                !narrow || self.show_inbox || self.conversation.chat_id.is_none(),
                |row| row.child(self.sidebar(narrow, cx)),
            )
            .when(
                !narrow || (!self.show_inbox && self.conversation.chat_id.is_some()),
                |row| row.child(self.detail(narrow, cx)),
            )
            .into_any_element()
    }
    fn sidebar(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.inbox.read(cx).delegate().is_empty();
        let global_scope = self.discovery.global_scope();
        let searching = global_scope.is_some();
        v_flex()
            .id("inbox-pane")
            .track_focus(&self.navigation.inbox)
            .role(Role::Region)
            .aria_label("Chat list")
            .h_full()
            .min_h_0()
            .min_w_0()
            .when(narrow, |s| s.flex_1())
            .when(!narrow, |s| {
                s.w(relative(0.30))
                    .min_w(rems(15.))
                    .max_w(rems(23.))
                    .border_r_1()
                    .border_color(cx.theme().border)
            })
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(
                h_flex()
                    .h(rems(3.75))
                    .items_center()
                    .px_3()
                    .gap_2()
                    .child(crate::theme::mark(px(26.), cx))
                    .when(searching, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .font_semibold()
                                .child("Search Telegram"),
                        )
                        .child(
                            Button::new("close-chat-search")
                                .small()
                                .ghost()
                                .label("Close")
                                .on_click(cx.listener(|view, _, w, cx| view.clear_search(w, cx))),
                        )
                    })
                    .when(!searching, |row| {
                        row.child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .child(div().text_base().font_semibold().child("Sedge"))
                                .child(self.folder_button(cx)),
                        )
                        .child(
                            Button::new("find-chats")
                                .small()
                                .ghost()
                                .icon(IconName::Search)
                                .accessibility_label("Search Telegram")
                                .tooltip("Search Telegram")
                                .on_click(cx.listener(|view, _, w, cx| {
                                    view.begin_search(SearchScope::Chats, w, cx)
                                })),
                        )
                        .child(self.account_menu(cx))
                    }),
            )
            .when_some(global_scope, |v, scope| {
                v.child(self.search_panel(scope, cx))
            })
            .when(!searching, |v| {
                v.child(div().min_h_0().flex_1().child(inbox_list(&self.inbox)))
            })
            .child(
                v_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .when(!searching && self.more_chats, |v| {
                        v.child(
                            Button::new("load-chats")
                                .small()
                                .label(if empty {
                                    "Load chats"
                                } else {
                                    "Load more chats"
                                })
                                .loading(self.loading_chats)
                                .disabled(self.loading_chats)
                                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                        )
                    })
                    .when_some(
                        self.discovery.list_error.clone().filter(|_| !searching),
                        |v, reason| {
                            v.child(div().text_xs().text_color(cx.theme().danger).child(reason))
                        },
                    )
                    .when_some(self.connection.clone(), |v, text| {
                        v.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(text),
                        )
                    }),
            )
            .when_some(self.error.clone(), |v, e| {
                v.child(
                    div()
                        .px_4()
                        .pb_3()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(e),
                )
            })
    }
    fn detail(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.thread_view.active() {
            return self.thread_panel(cx);
        }
        if self.forum_view.active() {
            return self.forum_panel(cx);
        }
        let Some(id) = self.conversation.chat_id else {
            return v_flex()
                .id("conversation-pane")
                .track_focus(&self.navigation.conversation)
                .role(Role::Region)
                .aria_label("Conversation")
                .flex_1()
                .min_w_0()
                .size_full()
                .items_center()
                .justify_center()
                .p_6()
                .child(
                    v_flex()
                        .gap_2()
                        .max_w(rems(26.))
                        .child(div().text_lg().font_semibold().child("Choose a chat"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Select a conversation to read or reply."),
                        ),
                )
                .into_any_element();
        };
        let title = self
            .inbox
            .read(cx)
            .delegate()
            .title(id)
            .unwrap_or("Conversation")
            .to_owned();
        let has_messages = !self.conversation.messages.is_empty();
        let searching = self.discovery.searching(SearchScope::Messages(id));
        let header = h_flex()
            .h(rems(3.75))
            .items_center()
            .gap_2()
            .px_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(narrow, |h| {
                h.child(
                    Button::new("back-chats")
                        .ghost()
                        .small()
                        .label("Chats")
                        .accessibility_label("Back to chats")
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.go_to_inbox(w, cx);
                        })),
                )
            })
            .child(Avatar::new().name(title.clone()).with_size(px(34.)))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_base().font_semibold().truncate().child(title))
                    .when_some(
                        self.typing.label(id).filter(|_| {
                            self.inbox.read(cx).delegate().forum_available(id) == Some(false)
                        }),
                        |d, label| {
                            d.child(
                                div()
                                    .id("chat-typing-status")
                                    .test_support()
                                    .text_xs()
                                    .text_color(cx.theme().primary)
                                    .truncate()
                                    .child(label),
                            )
                        },
                    ),
            )
            .when(
                !searching && self.inbox.read(cx).delegate().forum_available(id) == Some(true),
                |h| {
                    h.child(
                        Button::new("open-forum")
                            .small()
                            .ghost()
                            .label("Topics")
                            .on_click(cx.listener(move |view, _, w, cx| {
                                view.browse_topics(id, String::new(), w, cx)
                            })),
                    )
                },
            )
            .when(!searching, |h| {
                h.child(
                    Button::new("find-messages")
                        .ghost()
                        .small()
                        .icon(IconName::Search)
                        .tooltip("Search this chat")
                        .accessibility_label("Search this chat")
                        .on_click(cx.listener(move |view, _, w, cx| {
                            view.begin_search(SearchScope::Messages(id), w, cx)
                        })),
                )
            })
            .when(!searching, |h| {
                h.child(
                    Button::new("chat-actions")
                        .small()
                        .ghost()
                        .icon(IconName::Ellipsis)
                        .accessibility_label("Chat actions")
                        .tooltip("Chat actions")
                        .loading(self.chat_tools.is_pending(id))
                        .disabled(self.chat_tools.is_pending(id))
                        .on_click(cx.listener(move |view, _, w, cx| {
                            view.open_chat_organization(id, w, cx)
                        })),
                )
            })
            .when(searching, |h| {
                h.child(
                    Button::new("close-message-search")
                        .small()
                        .ghost()
                        .label("Close search")
                        .on_click(cx.listener(|view, _, w, cx| view.clear_search(w, cx))),
                )
            });
        if searching {
            return v_flex()
                .id("conversation-pane")
                .track_focus(&self.navigation.conversation)
                .role(Role::Region)
                .aria_label("Conversation search")
                .flex_1()
                .h_full()
                .min_h_0()
                .min_w_0()
                .child(header)
                .child(self.search_panel(SearchScope::Messages(id), cx))
                .into_any_element();
        }
        let view = cx.weak_entity();
        let history =
            MessageScroller::new("message-history", self.history.clone(), move |ix, _, cx| {
                let Some(owner) = view.upgrade() else {
                    return div().into_any_element();
                };
                let app = owner.read(cx);
                let rows = &app.conversation.messages;
                let location = app.discovery.location;
                rows.get(ix)
                    .map(|m| {
                        let row = message_row(
                            m,
                            ix.checked_sub(1).and_then(|before| rows.get(before)),
                            app.conversation.album_at(ix),
                            location.is_some_and(|l| {
                                l.chat == m.chat_id && l.message == m.id && l.reached
                            }),
                            &view,
                            cx,
                        );
                        let row = if let Some(ad) = app.sponsored.row_at(ix) {
                            v_flex()
                                .w_full()
                                .child(row)
                                .child(crate::sponsored::card(ad, &view, cx))
                                .into_any_element()
                        } else {
                            row
                        };
                        app.transcript_paging.row(&app.history, ix, row)
                    })
                    .unwrap_or_else(|| div().into_any_element())
            })
            .with_row_style(StyleRefinement::default().px_3().pb_0())
            .size_full();
        let retry = self.conversation.history_error.is_some();
        let message_pane = if has_messages {
            history.into_any_element()
        } else if !self.conversation.loading && !retry && self.sponsored.empty_row().is_some() {
            let row = self.sponsored.empty_row().unwrap();
            v_flex()
                .size_full()
                .min_h_0()
                .p_4()
                .gap_3()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No messages in this chat."),
                )
                .child(crate::sponsored::card(row, &cx.weak_entity(), cx))
                .into_any_element()
        } else {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p_4()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(if self.conversation.loading {
                    "Loading messages…"
                } else if retry {
                    "History is unavailable."
                } else {
                    "No messages in this chat."
                })
                .into_any_element()
        };
        let permission = self.inbox.read(cx).delegate().can_send(id);
        let intent = self.message_tools.intents.get(&id);
        let edit = matches!(intent, Some(ComposeIntent::Edit { .. }));
        let writable = edit || permission == Some(true);
        let reviewing = self.attachments.reviewing(id);
        let attachable = intent.is_none()
            && !self.edit_request_in(id)
            && (self.inbox.read(cx).delegate().can_send_document(id) == Some(true)
                || self.inbox.read(cx).delegate().can_send_photo(id) == Some(true)
                || self.inbox.read(cx).delegate().can_send_photo_album(id) == Some(true)
                || self.sticker_catalog_available(id, cx)
                || (telegram_core::video::available()
                    && (self.inbox.read(cx).delegate().can_send_video(id) == Some(true)
                        || self.inbox.read(cx).delegate().can_send_video_note(id) == Some(true)))
                || self.inbox.read(cx).delegate().can_send_polls(id) == Some(true));
        let scope_busy = self.scoped_chat_busy(id);
        let pending = self.conversation.is_sending(id)
            || self
                .message_tools
                .edits_pending
                .iter()
                .any(|p| p.chat == id);
        let value = self.composer.read(cx).value();
        let mut valid = !value.trim().is_empty()
            && !self.edit_request_in(id)
            && if edit {
                self.edit_valid(id, &value)
            } else {
                self.rich.spans(id, &value).is_ok()
            };
        let context = intent.map(|i| match i {
            ComposeIntent::Edit { .. } => "Editing message".to_owned(),
            ComposeIntent::Reply { target, preview } => {
                valid &= self.target_message(*target).is_some();
                if self.target_message(*target).is_some() {
                    format!("Replying to: {preview}")
                } else {
                    "Replied-to message is no longer available.".into()
                }
            }
        });
        v_flex()
            .id("conversation-pane")
            .track_focus(&self.navigation.conversation)
            .role(Role::Region)
            .aria_label("Conversation")
            .flex_1()
            .h_full()
            .min_h_0()
            .min_w_0()
            .child(header)
            .when_some(self.chat_tools.issue(id).map(str::to_owned),|v,e|v.child(div().px_4().py_1().text_xs().text_color(cx.theme().danger).child(e)))
            .when(narrow, |v| {
                v.when_some(self.error.clone(), |v, e| {
                    v.child(
                        div()
                            .px_4()
                            .py_2()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(e),
                    )
                })
                .when_some(
                    self.connection.clone().filter(|state| state != "Connected"),
                    |v, state| {
                        v.child(
                            div()
                                .px_4()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(state),
                        )
                    },
                )
            })
            .when_some(self.discovery.location, |v, location| {
                v.child(h_flex().px_4().py_2().gap_2().items_center().flex_wrap()
                    .child(div().flex_1().min_w_0().text_xs().text_color(cx.theme().muted_foreground)
                        .child(if location.reached { "Viewing a search result" } else if retry { "Could not open search result" } else { "Opening search result…" }))
                    .child(Button::new("return-latest").small().label("Back to latest")
                        .on_click(cx.listener(move |view, _, w, cx| view.open_chat(id, w, cx)))))
            })
            .when(retry || (has_messages && self.conversation.has_more), |v| {
                v.child(
                    h_flex()
                        .gap_2()
                        .px_4()
                        .pt_2()
                        .items_center()
                        .flex_wrap()
                        .when_some(self.conversation.history_error.clone(), |v, e| {
                            v.child(div().text_xs().text_color(cx.theme().danger).child(e))
                        })
                        .when(!(retry && self.discovery.location.is_some_and(|l|!l.reached)),|v|v.child(
                            Button::new("earlier")
                                .small()
                                .ghost()
                                .label(if retry {
                                    "Retry history"
                                } else {
                                    "Earlier messages"
                                })
                                .loading(self.conversation.loading)
                                .disabled(self.conversation.loading)
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.request_history(w,cx);
                                })),
                        )),
                )
            })
            .when_some(self.sponsored_status(cx),|v,status|v.child(status))
            .child(self.reading_region("transcript","Message history",&self.history,message_pane,cx))
            .child(
                v_flex()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .when_some(self.scoped_chat_busy_label(id).filter(|_| !self.voice_recorder.sending(id)), |v,e|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child(e)))
                    .when_some(self.contact_cards.busy_label(id).map(str::to_owned),|v,e|v.child(div().text_xs().text_color(cx.theme().muted_foreground).child(e)))
                    .when_some(self.document_error(id), |v,e|v.child(div().text_sm().text_color(cx.theme().danger).child(e)))
                    .when_some(self.poll_creation_status(id), |v,(notice,error)|v.child(div().id("poll-create-status").test_support().text_sm().text_color(if error { cx.theme().danger } else { cx.theme().muted_foreground }).child(notice)))
                    .when_some(self.text_delivery_status(id), |v,(notice,error)|v.child(div().id("text-delivery-status").test_support().role(Role::Label).aria_value(notice.clone()).text_sm().text_color(if error { cx.theme().danger } else { cx.theme().muted_foreground }).child(notice)))
                    .when_some(self.sticker_status(id),|v,(notice,error)|v.child(div().id("sticker-send-status").test_support().role(Role::Label).aria_value(notice.clone()).text_sm().text_color(if error{cx.theme().danger}else{cx.theme().muted_foreground}).child(notice)))
                    .when_some(self.voice_recorder.notice(id), |v,(notice,error)|v.child(div().text_sm().text_color(if error { cx.theme().danger } else { cx.theme().muted_foreground }).child(notice)))
                    .when(reviewing,|v|v.child(self.document_composer(id,cx)))
                    .when_some(
                        self.conversation.send_error(id).filter(|_|!reviewing).map(str::to_owned),
                        |v, e| v.child(div().text_sm().text_color(cx.theme().danger).child(e)),
                    )
                    .when_some(self.edit_status(id).map(|(s,error)|(s.to_owned(),error)),|v,(label,error)|v.child(div().id("text-edit-status").test_support().role(Role::Label).aria_value(label.clone()).text_sm().text_color(if error{cx.theme().danger}else{cx.theme().muted_foreground}).child(label)))
                    .when(self.edit_request_in(id),|v|v.child(Button::new("cancel-edit-check").small().ghost().label("Cancel review").on_click(cx.listener(move|app,_,_,cx|{app.cancel_text_edit_for(id,cx);cx.notify();}))))
                    .when_some(self.message_tools.errors.get(&id).cloned(),|v,e|v.child(div().text_sm().text_color(cx.theme().danger).child(e)))
                    .when_some(context,|v,label|v.child(h_flex().gap_2().items_center()
                        .child(div().min_w_0().flex_1().truncate().text_sm().child(label))
                        .child(Button::new("cancel-compose-intent").small().ghost().label("Cancel").disabled(pending)
                            .on_click(cx.listener(move |this,_,w,cx|this.cancel_compose(id,w,cx))))))
                    .when(!reviewing && !writable, |v| {
                        v.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(if permission == Some(false) {
                                    "You can’t send text messages in this chat."
                                } else {
                                    "Text sending permission is not available yet."
                                }),
                        )
                    })
                    .when(!reviewing && !writable && attachable, |v| v.child(h_flex().child(self.attachment_button(id,cx).label("Attach…"))))
                    .when(!reviewing && writable && !self.message_tools.intents.contains_key(&id) && self.draft_notice_visible(crate::private_drafts::chat_key(id)),|v|v.child(self.private_draft_notice(crate::private_drafts::chat_key(id),cx)))
                    .when(!reviewing && writable && self.rich_draft_visible(id,cx),|v| v.child(self.rich_draft_panel(id,cx)))
                    .when(!reviewing && writable, |v| {
                        v.child(
                        h_flex()
                            .gap_2()
                            .items_end()
                            .when(attachable,|v|v.child(self.attachment_button(id,cx)))
                            .when(intent.is_none() && !self.edit_request_in(id) && permission==Some(true),|v|v.child(self.voice_button(id,cx)))
                            .child(
                                div().min_w_0().flex_1()
                                    // Consume plain submit Enter before the platform IME can append a newline.
                                    .on_action(cx.listener(|this, action: &gpui_kit::component::input::Enter, w, cx| {
                                        if action.shift { cx.propagate(); } else { this.submit_composer(w,cx); }
                                    }))
                                    .child(
                                    Textarea::new(&self.composer)
                                        .aria_label(
                                            if edit{"Edit message. Enter to save, Shift Enter for a new line."}else{"Message. Enter to send, Shift Enter for a new line. Select text to format it."},
                                        )
                                        .readonly(pending||self.edit_readonly(id)),
                                ),
                            )
                            .child(
                                self.send_options_button(id, Button::new("send-message")
                                    .primary()
                                    .label(if edit{"Save"}else{"Send"})
                                    .tooltip(if edit{"Save edit (Enter)"}else{"Send message (Enter)"})
                                    .loading(pending)
                                    .disabled(!valid || pending || scope_busy || self.poll_creation.submitted_in(id) || self.text_delivery.submitted_in(id) || self.quote_ui.waiting(id))
                                    .on_click(cx.listener(|this, _, w, cx| this.submit_composer(w,cx))), cx),
                            ),
                    )
                    }),
            )
            .into_any_element()
    }
}
fn message_row(
    message: &Message,
    previous: Option<&Message>,
    album: Option<crate::timeline::AlbumPosition>,
    search_match: bool,
    owner: &WeakEntity<Desktop>,
    cx: &App,
) -> AnyElement {
    let rhythm = crate::transcript::Rhythm::new(message, previous, false).with_album(album);
    let name = if message.outgoing {
        "You"
    } else {
        message.sender.as_str()
    };
    let alignment = if message.outgoing {
        MessageAlignment::End
    } else {
        MessageAlignment::Start
    };
    let time = rhythm.time.clone().unwrap_or_else(|| "Actions".into());
    let target = Target::of(message);
    let weak = owner.clone();
    let actions = Button::new(("actions", message.id as u64))
        .xsmall()
        .ghost()
        .compact()
        .flex_shrink_0()
        .text_color(cx.theme().muted_foreground)
        .label(time)
        .icon(IconName::ChevronDown)
        .tooltip("Message actions")
        .accessibility_label(album.map_or_else(
            || format!("Message actions, {name}"),
            |p| format!("Message actions, {name}, album photo {}", p.ordinal),
        ))
        .on_click(move |_, w, cx| {
            let _ = weak.update(cx, |app, cx| app.open_message_actions(target, w, cx));
        });
    let reply_preview = owner.upgrade().and_then(|app| {
        crate::transcript::reply_preview(message, app.read(cx).conversation.messages.iter())
    });
    let comments = message
        .comment_count
        .filter(|_| message.channel_post)
        .map(|n| {
            let weak = owner.clone();
            let label = format!("{n} {}", if n == 1 { "comment" } else { "comments" });
            Button::new(("review-comments", message.id as u64))
                .xsmall()
                .ghost()
                .compact()
                .text_color(cx.theme().muted_foreground)
                .label(label.clone())
                .accessibility_label(format!("Review comments: {label}"))
                .tooltip("Review channel comments")
                .on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |app, cx| app.review_comments(target, w, cx));
                })
        });
    let row = MessageRow::new()
        .alignment(alignment)
        .with_stack_style(StyleRefinement::default().gap_1())
        .when(rhythm.new_sender && !name.is_empty(), |row| {
            row.header(
                MessageHeader::new()
                    .items_center()
                    .child(div().truncate().child(name.to_owned())),
            )
        })
        .content(
            MessageContent::new().bubble(
                Bubble::new()
                    .alignment(alignment)
                    .when_some(album, |bubble, p| {
                        bubble.w(rems(22.)).content(
                            BubbleContent::new()
                                .w_full()
                                .py_1()
                                .when(!p.first(), |v| v.rounded_t_none())
                                .when(!p.last(), |v| v.rounded_b_none()),
                        )
                    })
                    .with_variant(if message.outgoing {
                        BubbleVariant::Tinted
                    } else {
                        BubbleVariant::Secondary
                    })
                    .child(
                        v_flex()
                            .gap_0()
                            .min_w_0()
                            .max_w(rems(36.))
                            .when_some(album.filter(|p| p.first()), |v, p| {
                                let label = p.label();
                                v.child(
                                    div()
                                        .id(("received-album", message.id as u64))
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_value(label.clone())
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .pb_1()
                                        .child(label),
                                )
                            })
                            .when_some(reply_preview, |v, quote| {
                                v.child(
                                    div()
                                        .id(("reply-preview", message.id as u64))
                                        .role(Role::Label)
                                        .aria_value(quote.clone())
                                        .text_xs()
                                        .truncate()
                                        .child(quote),
                                )
                            })
                            .child(if let Some(card) = &message.contact_card {
                                crate::contact_card_ui::received_card(message.id, card, cx)
                            } else if let Some(poll) = &message.poll {
                                poll_card(message, poll, owner, cx)
                            } else if let Some(point) = message.static_location {
                                let (lat, lon) = point.labels();
                                crate::location_ui::point_card(lat, lon, cx)
                            } else {
                                match &message.media {
                                    Some(media) => media_row(message, media, album, owner, cx),
                                    None => crate::rich_text::message_content(message, owner, cx),
                                }
                            })
                            .when_some(
                                crate::bot_keyboard::keyboard(message, owner, cx),
                                |col, keyboard| col.child(keyboard),
                            )
                            .child(
                                h_flex()
                                    .items_end()
                                    .gap_2()
                                    .justify_end()
                                    .when_some(reaction_summary(message, cx), |footer, summary| {
                                        footer.justify_between().child(summary)
                                    })
                                    .when_some(comments, |footer, button| footer.child(button))
                                    .child(actions),
                            ),
                    ),
            ),
        );
    rhythm.wrap("row", row, None, search_match, cx)
}
