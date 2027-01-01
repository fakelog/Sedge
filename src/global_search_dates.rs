//! Retained, explicitly applied UTC calendar filter for global message search.
//! No input change, expansion, or application of the filter submits a query.
use crate::desktop::Desktop;
use gpui_kit::{
    component::{
        button::*,
        input::{Enter, Input, InputState},
        *,
    },
    prelude::FluentBuilder as _,
    *,
};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use telegram_core::GlobalSearchDates;

fn utc_day(value: &str) -> Option<i64> {
    let b = value.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || b.iter()
            .enumerate()
            .any(|(i, c)| i != 4 && i != 7 && !c.is_ascii_digit())
    {
        return None;
    }
    let date: Date = value.parse().ok()?;
    Some(date.to_zoned(TimeZone::UTC).ok()?.timestamp().as_second())
}
pub(crate) fn parse_dates(from: &str, to: &str) -> Result<GlobalSearchDates, &'static str> {
    fn bound(s: &str, end: bool) -> Result<Option<i32>, &'static str> {
        if s.is_empty() {
            return Ok(None);
        }
        let start = utc_day(s).ok_or("Enter a valid calendar date as YYYY-MM-DD.")?;
        let last = start
            .checked_add(86_399)
            .ok_or("Date is outside the Telegram search range.")?;
        // TDLib min/max are signed int32 seconds; zero is unbounded.
        // A whole day must fit rather than silently clipping either end.
        if start <= 0 || last > i64::from(i32::MAX) {
            return Err("Use UTC dates from 1970-01-02 through 2038-01-18.");
        }
        Ok(Some(if end { last as i32 } else { start as i32 }))
    }
    GlobalSearchDates::new(bound(from, false)?, bound(to, true)?)
        .ok_or("The start date must not follow the end date.")
}
fn bound_label(seconds: i32) -> String {
    if seconds == 0 {
        return String::new();
    }
    Timestamp::from_second(i64::from(seconds))
        .expect("validated TDLib timestamp")
        .to_zoned(TimeZone::UTC)
        .strftime("%Y-%m-%d")
        .to_string()
}
pub(crate) fn summary(dates: GlobalSearchDates) -> String {
    let from = bound_label(dates.min_date());
    let to = bound_label(dates.max_date());
    match (from.is_empty(), to.is_empty()) {
        (true, true) => "Any date".into(),
        (false, true) => format!("From {from} · UTC"),
        (true, false) => format!("Through {to} · UTC"),
        (false, false) => format!("{from} – {to} · UTC"),
    }
}
pub(crate) struct Editor {
    token: u64,
    session: u64,
    from: Entity<InputState>,
    to: Entity<InputState>,
    _changes: [Subscription; 2],
}
impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DateFilterEditor")
    }
}
impl Editor {
    pub(crate) fn new(
        token: u64,
        session: u64,
        dates: GlobalSearchDates,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        let from = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(bound_label(dates.min_date()))
                .placeholder("YYYY-MM-DD")
        });
        let to = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(bound_label(dates.max_date()))
                .placeholder("YYYY-MM-DD")
        });
        let changes = [
            cx.observe(&from, |_, _, cx| cx.notify()),
            cx.observe(&to, |_, _, cx| cx.notify()),
        ];
        Self {
            token,
            session,
            from,
            to,
            _changes: changes,
        }
    }
    pub(crate) fn owns(&self, token: u64, session: u64) -> bool {
        self.token == token && self.session == session
    }
    pub(crate) fn dates(&self, cx: &App) -> Result<GlobalSearchDates, &'static str> {
        let a = self.from.read(cx);
        let b = self.to.read(cx);
        if a.is_composing() || b.is_composing() {
            return Err("Finish the current text input.");
        }
        parse_dates(&a.value().to_string(), &b.value().to_string())
    }
    pub(crate) fn focus(&self, w: &mut Window, cx: &mut App) {
        self.from.read(cx).focus_handle(cx).focus(w, cx);
    }
    pub(crate) fn clear(&self, w: &mut Window, cx: &mut App) {
        self.from.update(cx, |s, cx| s.set_value("", w, cx));
        self.to.update(cx, |s, cx| s.set_value("", w, cx));
    }
    pub(crate) fn render(&self, cx: &mut Context<Desktop>) -> AnyElement {
        let token = self.token;
        let session = self.session;
        let validation = self.dates(cx);
        v_flex().gap_2().min_w_0().w_full().p_2().rounded(cx.theme().radius)
            .border_1().border_color(cx.theme().border)
            .child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("Optional whole UTC days, inclusive. Results use your usual local time. Leave either field empty for no boundary."))
            .child(field(&self.from,"global-date-from","From (UTC)"))
            .child(field(&self.to,"global-date-to","Through (UTC)"))
            .when_some(validation.err(),|v,e|v.child(div().id("global-date-validation").test_support().role(Role::Label)
                .aria_value(e).text_xs().text_color(cx.theme().muted_foreground).child(e)))
            .child(h_flex().gap_2().flex_wrap()
                .child(Button::new("global-date-clear").small().ghost().label("Clear fields").on_click(cx.listener(move|v,_,w,cx|v.clear_global_date_fields(token,session,w,cx))))
                .child(Button::new("global-date-cancel").small().ghost().label("Cancel").on_click(cx.listener(move|v,_,w,cx|v.cancel_global_date_filter(token,session,w,cx))))
                .child(Button::new("global-date-apply").small().label("Apply dates").disabled(validation.is_err())
                    .on_click(cx.listener(move|v,_,w,cx|v.apply_global_date_filter(token,session,w,cx)))))
            .into_any_element()
    }
}
fn field(state: &Entity<InputState>, id: &'static str, label: &'static str) -> impl IntoElement {
    let input = state.clone();
    v_flex()
        .gap_1()
        .min_w_0()
        .child(div().text_xs().font_semibold().child(label))
        .on_action(move |_: &Enter, w, cx| {
            // Enter here commits marked text only; it never applies a filter
            // or submits the account search behind this editor.
            if input.read(cx).focus_handle(cx).is_focused(w) && input.read(cx).is_composing() {
                input.update(cx, |s, cx| s.unmark_text(w, cx));
            }
        })
        .child(Input::new(state).id(id).aria_label(label))
}
#[cfg(test)]
mod tests {
    use super::{parse_dates, summary};
    use telegram_core::GlobalSearchDates;
    #[test]
    fn strict_utc_calendar_ranges_have_inclusive_days_and_no_dst_shift() {
        let d = parse_dates("2024-02-29", "2024-02-29").unwrap();
        assert_eq!(d.min_date(), 1709164800);
        assert_eq!(d.max_date(), 1709251199);
        let dst = parse_dates("2024-03-31", "2024-03-31").unwrap();
        assert_eq!(dst.max_date() - dst.min_date() + 1, 86400);
        assert_eq!(summary(dst), "2024-03-31 – 2024-03-31 · UTC");
        assert_eq!(parse_dates("", "").unwrap(), GlobalSearchDates::default());
        assert_eq!(parse_dates("2024-03-31", "").unwrap().max_date(), 0);
        assert_eq!(parse_dates("", "2024-03-31").unwrap().min_date(), 0);
        for (a, b) in [
            ("2023-02-29", ""),
            ("2024-2-29", ""),
            (" 2024-02-29", ""),
            ("2024-02-29Z", ""),
            ("2024-03-01", "2024-02-29"),
            ("1970-01-01", ""),
            ("", "2038-01-19"),
            ("2024-01-01T00:00:00", ""),
            ("2024-13-01", ""),
        ] {
            assert!(parse_dates(a, b).is_err(), "{a}, {b}");
        }
    }
}
