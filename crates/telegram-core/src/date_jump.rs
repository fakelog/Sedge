//! Whole UTC day bounds for TDLib 1.8.66 getChatMessageByDate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateJumpCutoff(i32);
impl DateJumpCutoff {
    /// Inclusive end of a whole UTC day, consistent with global date filters.
    /// The signed native int32 timestamp cannot represent complete days
    /// outside 1970-01-02 through 2038-01-18.
    pub fn from_seconds(seconds: i64) -> Option<Self> {
        let seconds = i32::try_from(seconds).ok()?;
        (seconds >= 172_799 && i64::from(seconds) % 86_400 == 86_399).then_some(Self(seconds))
    }
    pub fn seconds(self) -> i32 {
        self.0
    }
}
/// This is only the selected native server-message identity, not a
/// message payload or a permission to view/read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateJumpAnchor {
    pub message_id: i64,
    pub timestamp: i32,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_utc_day_cutoffs_fit_signed_native_range_and_do_not_round() {
        assert!(DateJumpCutoff::from_seconds(172_799).is_some());
        assert_eq!(
            DateJumpCutoff::from_seconds(1_709_251_199)
                .unwrap()
                .seconds(),
            1_709_251_199
        );
        let last = i64::from(i32::MAX) / 86_400 * 86_400 - 1;
        assert!(DateJumpCutoff::from_seconds(last).is_some());
        for bad in [
            0,
            -1,
            86_399,
            172_800,
            1_709_251_198,
            last + 86_400,
            i64::from(i32::MAX),
            i64::MAX,
        ] {
            assert!(DateJumpCutoff::from_seconds(bad).is_none());
        }
    }
}
