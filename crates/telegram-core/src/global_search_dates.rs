//! Exact TDLib 1.8.66 global search date bounds (Unix seconds, zero = absent).
//! Filter construction rejects ambiguity instead of rounding invalid dates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlobalSearchDates {
    min: i32,
    max: i32,
}
impl GlobalSearchDates {
    pub fn new(min: Option<i32>, max: Option<i32>) -> Option<Self> {
        if min.is_some_and(|d| d <= 0)
            || max.is_some_and(|d| d <= 0)
            || min.zip(max).is_some_and(|(a, b)| a > b)
        {
            return None;
        }
        Some(Self {
            min: min.unwrap_or(0),
            max: max.unwrap_or(0),
        })
    }
    /// TDLib's min_date; zero is the native unbounded sentinel.
    pub fn min_date(self) -> i32 {
        self.min
    }
    /// TDLib's max_date; zero is the native unbounded sentinel.
    pub fn max_date(self) -> i32 {
        self.max
    }
    pub(crate) fn contains(self, date: Option<i64>) -> bool {
        // Preserve the unfiltered search's existing projection. A filtered
        // query, however, may hydrate/display only a real matching date.
        if self == Self::default() {
            return true;
        }
        date.is_some_and(|d| {
            d > 0
                && d <= i64::from(i32::MAX)
                && (self.min == 0 || d >= i64::from(self.min))
                && (self.max == 0 || d <= i64::from(self.max))
        })
    }
}
