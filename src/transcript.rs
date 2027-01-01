//! Shared native transcript rhythm and keyboard paging. The Kit owns list
//! layout, scrolling and focus; this layer only chooses reading positions.
use crate::{desktop::Desktop, discovery::SearchScope};
use gpui_kit::{
    component::{message_scroller::MessageScrollerState, *},
    prelude::FluentBuilder as _,
    *,
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
use telegram_core::{Message, forum::ConversationKey, thread::ThreadSource};

/// Same conversation-local day and sender boundaries for every transcript.
pub(crate) struct Rhythm {
    message_id: u64,
    accessible_name: String,
    pub new_sender: bool,
    day: Option<String>,
    pub time: Option<String>,
    album: Option<crate::timeline::AlbumPosition>,
}
impl Rhythm {
    pub(crate) fn new(message: &Message, previous: Option<&Message>, section_break: bool) -> Self {
        let local = |t: i64| {
            jiff::Timestamp::from_second(t)
                .ok()
                .map(|ts| ts.to_zoned(jiff::tz::TimeZone::system()))
        };
        let current = local(message.timestamp);
        let new_day = previous
            .and_then(|m| local(m.timestamp))
            .map(|ts| ts.date())
            != current.as_ref().map(|ts| ts.date());
        let new_sender = section_break
            || new_day
            || previous.is_none_or(|p| {
                p.outgoing != message.outgoing
                    || p.sender != message.sender
                    || p.album
                        .as_ref()
                        .zip(message.album.as_ref())
                        .is_some_and(|(left, right)| {
                            left.sender().is_none() || left.sender() != right.sender()
                        })
                    || message.timestamp.saturating_sub(p.timestamp) > 300
            });
        // The visible sender header is grouped, but each mounted list item
        // must identify its sender and time independently when navigated by AT.
        let sender = if message.outgoing {
            "You"
        } else if message.sender.is_empty() {
            "Unknown sender"
        } else {
            message.sender.as_str()
        };
        let accessible_name = current.as_ref().map_or_else(
            || sender.to_owned(),
            |ts| format!("{sender}, {}", ts.strftime("%Y-%m-%d %H:%M")),
        );
        Self {
            message_id: message.id as u64,
            accessible_name,
            new_sender,
            day: current
                .as_ref()
                .filter(|_| new_day)
                .map(|ts| ts.strftime("%Y-%m-%d").to_string()),
            time: current.as_ref().map(|ts| ts.strftime("%H:%M").to_string()),
            album: None,
        }
    }
    pub(crate) fn with_album(mut self, album: Option<crate::timeline::AlbumPosition>) -> Self {
        if let Some(position) = album {
            self.new_sender = position.first();
            self.accessible_name.push_str(&format!(
                ", album photo {} of {} loaded photos",
                position.ordinal, position.loaded
            ));
        }
        self.album = album;
        self
    }
    pub(crate) fn wrap(
        &self,
        id: &'static str,
        row: impl IntoElement,
        section: Option<&'static str>,
        search_match: bool,
        cx: &App,
    ) -> AnyElement {
        v_flex()
            .id((id, self.message_id))
            .role(Role::ListItem)
            .aria_label(self.accessible_name.clone())
            .w_full()
            .px_1()
            .gap_1()
            .pt(if self.album.is_some_and(|p| !p.first()) {
                rems(0.)
            } else if self.new_sender {
                rems(0.75)
            } else {
                rems(0.25)
            })
            .when(self.album.is_some_and(|p| !p.last()), |v| v.pb_0())
            .when(!self.album.is_some_and(|p| !p.last()), |v| v.pb_0p5())
            .when_some(self.day.clone(), |v, day| {
                v.child(
                    h_flex()
                        .id(("transcript-day", self.message_id))
                        .test_support()
                        .role(Role::Label)
                        .aria_value(day.clone())
                        .w_full()
                        .justify_center()
                        .py_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(day),
                )
            })
            .when_some(section, |v, label| {
                v.child(
                    div()
                        .id(("discussion-root-label", self.message_id))
                        .test_support()
                        .role(Role::Label)
                        .aria_value(label)
                        .px_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
            })
            .when(search_match, |v| {
                v.child(
                    div()
                        .id(("transcript-search-result", self.message_id))
                        .role(Role::Label)
                        .aria_value("Search result")
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().primary)
                        .child("Search result"),
                )
            })
            .child(row)
            .into_any_element()
    }
}
pub(crate) fn reply_preview<'a>(
    message: &Message,
    rows: impl Iterator<Item = &'a Message>,
) -> Option<String> {
    message.reply_to_id.map(|id| {
        rows.filter(|m| m.chat_id == message.chat_id)
            .find(|m| m.id == id)
            .map(|m| {
                format!(
                    "Reply to: {}",
                    m.preview_text().chars().take(72).collect::<String>()
                )
            })
            .unwrap_or_else(|| "Reply to an earlier message".into())
    })
}

const CONTEXT: &str = "SedgeTranscript";
gpui_kit::actions!(
    sedge_transcript,
    [PageEarlier, PageLater, ReadFirst, ReadLatest]
);
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("pageup", PageEarlier, Some(CONTEXT)),
        KeyBinding::new("pagedown", PageLater, Some(CONTEXT)),
        KeyBinding::new("home", ReadFirst, Some(CONTEXT)),
        KeyBinding::new("end", ReadLatest, Some(CONTEXT)),
    ]);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Chat(i64),
    Forum(ConversationKey, u64),
    Thread(ThreadSource, u64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Earlier,
    Later,
}
#[derive(Default)]
struct Geometry {
    rows: BTreeMap<usize, Bounds<Pixels>>,
    viewport: Option<Bounds<Pixels>>,
    scheduled: bool,
}
#[derive(Clone)]
struct Sample {
    serial: u64,
    session: u64,
    scope: Scope,
    state: Entity<MessageScrollerState>,
    start: ListOffset,
    count: usize,
    direction: Direction,
    geometry: Rc<RefCell<Geometry>>,
}
#[derive(Default)]
pub(crate) struct TranscriptPaging {
    latest: u64,
    pending: Option<Sample>,
}
impl TranscriptPaging {
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
    }
    fn sample_for(&self, state: &Entity<MessageScrollerState>) -> Option<Sample> {
        self.pending.as_ref().filter(|p| p.state == *state).cloned()
    }
    /// Attach a no-paint, no-hitbox probe only for a requested keyboard page.
    /// Ordinary scrolling/rendering does not collect geometry or force refresh.
    pub(crate) fn row(
        &self,
        state: &Entity<MessageScrollerState>,
        index: usize,
        row: AnyElement,
    ) -> AnyElement {
        let Some(sample) = self.sample_for(state) else {
            return row;
        };
        div()
            .relative()
            .w_full()
            .child(row)
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, _, _| {
                        sample.geometry.borrow_mut().rows.insert(index, bounds);
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }
}

#[derive(Debug, PartialEq)]
enum ReadingPosition {
    Row(ListOffset),
    End,
}
fn page_position(sample: &Geometry, direction: Direction, count: usize) -> Option<ReadingPosition> {
    let viewport = sample.viewport?;
    let height = viewport.size.height;
    if count == 0 || height <= px(0.) {
        return None;
    }
    let visible: Vec<_> = sample
        .rows
        .iter()
        .filter(|(i, b)| **i < count && b.top() < viewport.bottom() && b.bottom() > viewport.top())
        .collect();
    let (&first, first_bounds) = *visible.first()?;
    let (&last, last_bounds) = *visible.last()?;
    // Keep a small overlap, including within a single tall message. Kit's
    // private list heights are not guessed: use actual measured row geometry
    // when present, or a visible-row count for earlier unmounted rows.
    let overlap = (height * 0.10).min(px(32.));
    let step = (height - overlap).max(px(1.));
    let offset = |index, inside| {
        ReadingPosition::Row(ListOffset {
            item_ix: index,
            offset_in_item: inside,
        })
    };
    match direction {
        Direction::Later => {
            if last == count - 1 && last_bounds.bottom() <= viewport.bottom() {
                return Some(ReadingPosition::End);
            }
            if last > first {
                return Some(offset(last, px(0.)));
            }
            let top_inside = (viewport.top() - first_bounds.top()).max(px(0.));
            let next_inside = top_inside + step;
            if next_inside < first_bounds.size.height {
                Some(offset(first, next_inside))
            } else if first + 1 < count {
                Some(offset(first + 1, px(0.)))
            } else {
                Some(ReadingPosition::End)
            }
        }
        Direction::Earlier => {
            let y = viewport.top() - step;
            if let Some((&i, b)) = sample
                .rows
                .iter()
                .filter(|(i, b)| **i < count && b.top() <= y && y < b.bottom())
                .next()
            {
                return Some(offset(i, (y - b.top()).max(px(0.))));
            }
            let inside = (viewport.top() - first_bounds.top()).max(px(0.));
            if inside >= step {
                return Some(offset(first, inside - step));
            }
            Some(offset(
                first.saturating_sub(visible.len().saturating_sub(1).max(1)),
                px(0.),
            ))
        }
    }
}
impl Desktop {
    fn current_transcript(&self, w: &Window) -> Option<(Scope, Entity<MessageScrollerState>)> {
        if !self.workspace_ready()
            || self.settings.visible()
            || (Self::narrow(w) && self.show_inbox)
            || !self.reading_focus.is_focused(w)
        {
            return None;
        }
        if let Some((source, generation)) = self.thread_view.scope_identity() {
            return Some((
                Scope::Thread(source, generation),
                self.thread_history.clone(),
            ));
        }
        if self.forum_view.active() {
            let topic = self.forum_view.topic.as_ref()?;
            return Some((
                Scope::Forum(topic.key, topic.generation),
                self.forum_history.clone(),
            ));
        }
        let chat = self.conversation.chat_id?;
        if self.discovery.searching(SearchScope::Messages(chat)) {
            return None;
        }
        Some((Scope::Chat(chat), self.history.clone()))
    }
    fn transcript_action_allowed(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Scope, Entity<MessageScrollerState>)> {
        if w.has_active_dialog(cx) || w.has_active_sheet(cx) || w.focused_input(cx).is_some() {
            return None;
        }
        self.current_transcript(w)
    }
    fn request_page(&mut self, direction: Direction, w: &mut Window, cx: &mut Context<Self>) {
        let Some((scope, state)) = self.transcript_action_allowed(w, cx) else {
            cx.propagate();
            return;
        };
        self.interrupt_read_receipts();
        let count = state.read(cx).item_count();
        if count == 0 {
            return;
        }
        let Some(serial) = self.transcript_paging.latest.checked_add(1) else {
            return;
        };
        self.transcript_paging.latest = serial;
        self.transcript_paging.pending = Some(Sample {
            serial,
            session: self.session_id(),
            scope,
            state: state.clone(),
            start: state.read(cx).logical_scroll_top(),
            count,
            direction,
            geometry: Rc::new(RefCell::new(Geometry::default())),
        });
        // GPUI Fast may retain or overdraw list rows. Request one real full
        // frame so captured row positions and the transcript viewport are
        // from the same layout. No default frame loop or network operation.
        cx.notify();
        w.refresh();
    }
    fn apply_page(&mut self, sample: Sample, w: &mut Window, cx: &mut Context<Self>) {
        if !self
            .transcript_paging
            .pending
            .as_ref()
            .is_some_and(|p| p.serial == sample.serial)
        {
            return;
        }
        self.transcript_paging.pending = None;
        let Some((scope, state)) = self.transcript_action_allowed(w, cx) else {
            return;
        };
        if scope != sample.scope
            || state != sample.state
            || self.session_id() != sample.session
            || state.read(cx).item_count() != sample.count
            || state.read(cx).logical_scroll_top() != sample.start
        {
            return;
        }
        let next = page_position(&sample.geometry.borrow(), sample.direction, sample.count);
        if let Some(position) = next {
            state.update(cx, |s, cx| match position {
                ReadingPosition::Row(offset) => {
                    s.scroll_to_offset(offset, cx);
                }
                ReadingPosition::End => s.scroll_to_end(cx),
            });
        }
        cx.notify();
    }
    fn previous_page(&mut self, _: &PageEarlier, w: &mut Window, cx: &mut Context<Self>) {
        self.interrupt_sponsored_paint();
        self.request_page(Direction::Earlier, w, cx)
    }
    fn next_page(&mut self, _: &PageLater, w: &mut Window, cx: &mut Context<Self>) {
        self.interrupt_sponsored_paint();
        self.request_page(Direction::Later, w, cx)
    }
    fn first_loaded(&mut self, _: &ReadFirst, w: &mut Window, cx: &mut Context<Self>) {
        self.interrupt_sponsored_paint();
        let Some((_, state)) = self.transcript_action_allowed(w, cx) else {
            cx.propagate();
            return;
        };
        self.interrupt_read_receipts();
        self.transcript_paging.pending = None;
        state.update(cx, |s, cx| {
            s.scroll_to_item(0, cx);
        });
        cx.notify();
    }
    fn latest_loaded(&mut self, _: &ReadLatest, w: &mut Window, cx: &mut Context<Self>) {
        self.interrupt_sponsored_paint();
        let Some((_, state)) = self.transcript_action_allowed(w, cx) else {
            cx.propagate();
            return;
        };
        self.interrupt_read_receipts();
        self.transcript_paging.pending = None;
        state.update(cx, |s, cx| s.scroll_to_end(cx));
        cx.notify();
    }
    pub(crate) fn reading_region(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<MessageScrollerState>,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ring = cx.theme().ring;
        let owner = cx.weak_entity();
        let sponsored_owner = owner.clone();
        let receipt_owner = owner.clone();
        div()
            .id(id)
            .test_support()
            .track_focus(&self.reading_focus)
            .role(Role::Region)
            .aria_label(label)
            .key_context(CONTEXT)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .focus_visible(move |style| {
                style.shadow(vec![BoxShadow {
                    color: ring,
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(2.),
                    inset: true,
                }])
            })
            .on_action(cx.listener(Self::previous_page))
            .on_action(cx.listener(Self::next_page))
            .on_action(cx.listener(Self::first_loaded))
            .on_action(cx.listener(Self::latest_loaded))
            .child(
                div()
                    .id("transcript-items")
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .when(state.read(cx).item_count() > 0, |v| {
                        v.role(Role::List).aria_label("Loaded messages")
                    })
                    .child(content),
            )
            .when_some(self.sponsored.viewport_probe(id), move |v, probe| {
                v.child(probe.viewport_canvas(sponsored_owner))
            })
            .when_some(self.read_receipts.viewport_probe(id), move |v, probe| {
                v.child(probe.viewport_canvas(receipt_owner))
            })
            .when_some(
                self.transcript_paging.sample_for(state),
                move |v, sample| {
                    // Painted after the list's probes. Defer the state change
                    // until the native frame is complete, never from a row's
                    // speculative layout or an old retained scroll layer.
                    v.child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |_, bounds, w, cx| {
                                {
                                    let mut measured = sample.geometry.borrow_mut();
                                    measured.viewport = Some(bounds);
                                    if measured.scheduled {
                                        return;
                                    }
                                    measured.scheduled = true;
                                }
                                w.defer(cx, move |w, cx| {
                                    let _ =
                                        owner.update(cx, |view, cx| view.apply_page(sample, w, cx));
                                });
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Direction, Geometry, ReadingPosition, page_position};
    use gpui_kit::{Bounds, ListOffset, Pixels, point, px, size};
    use std::collections::BTreeMap;
    fn bounds(y: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(0.), px(y)),
            size: size(px(400.), px(h)),
        }
    }
    #[test]
    fn actual_page_geometry_excludes_overdraw_and_can_move_within_tall_row() {
        let g = Geometry {
            viewport: Some(bounds(100., 200.)),
            rows: BTreeMap::from([
                (0, bounds(-200., 100.)),
                (1, bounds(90., 60.)),
                (2, bounds(150., 90.)),
                (3, bounds(240., 80.)),
                (4, bounds(320., 100.)),
            ]),
            scheduled: false,
        };
        assert_eq!(
            page_position(&g, Direction::Later, 5),
            Some(ReadingPosition::Row(ListOffset {
                item_ix: 3,
                offset_in_item: px(0.)
            }))
        );
        let tall = Geometry {
            viewport: Some(bounds(100., 200.)),
            rows: BTreeMap::from([(0, bounds(-200., 600.))]),
            scheduled: false,
        };
        assert_eq!(
            page_position(&tall, Direction::Later, 1),
            Some(ReadingPosition::Row(ListOffset {
                item_ix: 0,
                offset_in_item: px(480.)
            }))
        );
        assert_eq!(
            page_position(&tall, Direction::Earlier, 1),
            Some(ReadingPosition::Row(ListOffset {
                item_ix: 0,
                offset_in_item: px(120.)
            }))
        );
    }
}
