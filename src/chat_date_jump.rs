//! A retained native calendar in the dedicated search panel. Choosing a day
//! is local-only; Go alone authorizes an historical lookup.
use crate::desktop::Desktop;
use calendar_jiff::{
    Timestamp,
    civil::{Date, date},
    tz::TimeZone,
};
use gpui_kit::{
    component::{
        button::*,
        calendar::{Calendar, CalendarState, Matcher},
        scroll::ScrollableElement as _,
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use telegram_core::DateJumpCutoff;
pub(crate) struct Editor {
    pub(crate) token: u64,
    pub(crate) session: u64,
    pub(crate) chat: i64,
    calendar: Entity<CalendarState>,
    today: Date,
    _changes: Subscription,
    pub(crate) pending: Option<(u64, DateJumpCutoff)>,
    pub(crate) requested: bool,
    pub(crate) error: Option<String>,
}
impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChatDateJumpEditor")
    }
}
pub(crate) fn cutoff(date: Date) -> Result<DateJumpCutoff, &'static str> {
    let bounds = crate::global_search_dates::parse_dates("", &date.to_string())?;
    DateJumpCutoff::from_seconds(i64::from(bounds.max_date()))
        .ok_or("Choose a complete UTC day within Telegram's date range.")
}
fn calendar_range(today: Date) -> Matcher {
    Matcher::interval(Some(date(1970, 1, 2)), Some(today.min(date(2038, 1, 18))))
}
impl Editor {
    pub(crate) fn new(
        token: u64,
        session: u64,
        chat: i64,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        let today = TimeZone::UTC.to_datetime(Timestamp::now()).date();
        let calendar = cx.new(|cx| {
            CalendarState::new(w, cx)
                .time_zone(TimeZone::UTC)
                .year_range((1970, 2039))
                .disabled_matcher(calendar_range(today))
        });
        let changes = cx.observe(&calendar, |_, _, cx| cx.notify());
        Self {
            token,
            session,
            chat,
            calendar,
            today,
            _changes: changes,
            pending: None,
            requested: false,
            error: None,
        }
    }
    pub(crate) fn owns(&self, token: u64, session: u64, chat: i64) -> bool {
        (self.token, self.session, self.chat) == (token, session, chat)
    }
    pub(crate) fn focus(&self, w: &mut Window, cx: &mut App) {
        let focus = self.calendar.read(cx).focus_handle.clone();
        focus.focus(w, cx);
    }
    pub(crate) fn chosen(&self, cx: &App) -> Result<DateJumpCutoff, &'static str> {
        let date = self
            .calendar
            .read(cx)
            .date()
            .start()
            .ok_or("Choose a UTC date.")?;
        if date > self.today {
            return Err("Choose today or an earlier UTC date.");
        }
        cutoff(date)
    }
    pub(crate) fn begin(
        &mut self,
        generation: u64,
        cutoff: DateJumpCutoff,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.pending = Some((generation, cutoff));
        self.requested = true;
        self.error = None;
        // Host calendar navigation can remain available while waiting, but
        // not selection: every day is disabled until this exact reply.
        self.calendar.update(cx, |s, cx| {
            s.set_disabled_matcher(Matcher::custom(|_| true), w, cx);
            cx.notify();
        });
    }
    pub(crate) fn settle(&mut self, w: &mut Window, cx: &mut App) {
        self.pending = None;
        let today = self.today;
        self.calendar.update(cx, |s, cx| {
            s.set_disabled_matcher(calendar_range(today), w, cx);
            cx.notify();
        });
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn calendar(&self) -> Entity<CalendarState> {
        self.calendar.clone()
    }
    pub(crate) fn render(&self, cx: &mut Context<Desktop>) -> AnyElement {
        let (token, session, chat) = (self.token, self.session, self.chat);
        let pending = self.pending.is_some();
        let selected = self.chosen(cx);
        let label = self
            .calendar
            .read(cx)
            .date()
            .start()
            .map(|d| d.to_string())
            .unwrap_or_else(|| "Not set".to_owned());
        let today = self.today;
        let calendar = self.calendar.clone();
        let calendar_width = rems(16.);
        // Calendar's native cells scale with rem. Explicitly size the seven
        // columns plus their own padding in the same units rather than using
        // DatePicker's fixed-pixel popup width at the 125% interface size.
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_3()
            .gap_2()
            .child(
                div()
                    .id("date-jump-scroll")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(div().text_lg().font_semibold().child("Jump to date"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Last message through 23:59:59 UTC that day."),
                            )
                            .child(
                                h_flex()
                                    .justify_between()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .id("date-jump-selected")
                                            .test_support()
                                            .role(Role::Label)
                                            .aria_label("Selected UTC date")
                                            .aria_value(label.clone())
                                            .text_sm()
                                            .child(format!("Date (UTC): {label}")),
                                    )
                                    .child(
                                        Button::new("date-jump-today")
                                            .small()
                                            .ghost()
                                            .label("Today (UTC)")
                                            .disabled(pending || cutoff(today).is_err())
                                            .on_click(move |_, w, cx| {
                                                calendar
                                                    .update(cx, |s, cx| s.set_date(today, w, cx))
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("chat-date-calendar")
                                    .test_support()
                                    .w(calendar_width)
                                    .max_w_full()
                                    .child(
                                        Calendar::new(&self.calendar)
                                            .w(calendar_width)
                                            .max_w_full(),
                                    ),
                            )
                            .when_some(self.error.clone(), |v, e| {
                                v.child(
                                    div()
                                        .id("date-jump-error")
                                        .test_support()
                                        .text_sm()
                                        .text_color(cx.theme().danger)
                                        .child(e),
                                )
                            }),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .flex_wrap()
                    .justify_end()
                    .child(
                        Button::new("date-jump-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.cancel_date_jump(token, session, chat, w, cx)
                            })),
                    )
                    .child(
                        Button::new("date-jump-go")
                            .primary()
                            .label("Go")
                            .loading(pending)
                            .disabled(pending || selected.is_err())
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.go_date_jump(token, session, chat, w, cx)
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::cutoff;
    #[test]
    fn leap_day_and_dst_boundary_use_exact_whole_utc_day_cutoff() {
        assert_eq!(
            cutoff("2024-02-29".parse().unwrap()).unwrap().seconds(),
            1709251199
        );
        assert_eq!(
            cutoff("2024-03-31".parse().unwrap()).unwrap().seconds(),
            1711929599
        );
        assert!(cutoff("2038-01-19".parse().unwrap()).is_err());
    }
}
