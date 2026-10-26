//! Counter-based dates (port of `dates.ts`). Every object a fixture creates gets the next date of
//! a monotonic sequence, so object ids never depend on the wall clock.
//!
//! The format and the constants live in `gitaverse-test-support` (wave 1) and are re-exported
//! here; this module adds the restartable [`DateSequence`] the builder uses per repository.

pub use gitaverse_test_support::git_env::{
    FIXTURE_DATE_STEP_SECONDS, FIXTURE_EPOCH_SECONDS, format_fixture_date,
};

/// A restartable date counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateSequence {
    next: i64,
}

impl DateSequence {
    /// A sequence starting at [`FIXTURE_EPOCH_SECONDS`] (2024-01-01T00:00:00Z).
    pub fn new() -> Self {
        Self::starting_at(FIXTURE_EPOCH_SECONDS)
    }

    /// A sequence starting at `start_seconds` (Unix seconds).
    pub fn starting_at(start_seconds: i64) -> Self {
        Self {
            next: start_seconds,
        }
    }

    /// Returns the current date and advances the counter by one step.
    #[expect(
        clippy::should_implement_trait,
        reason = "the TypeScript name; the sequence is infinite, so an Iterator adds nothing"
    )]
    pub fn next(&mut self) -> String {
        let value = format_fixture_date(self.next);
        self.next += FIXTURE_DATE_STEP_SECONDS;
        value
    }

    /// The date [`Self::next`] would return, without advancing.
    pub fn peek(&self) -> String {
        format_fixture_date(self.next)
    }

    /// The Unix seconds of the date [`Self::next`] would return.
    pub fn peek_seconds(&self) -> i64 {
        self.next
    }
}

impl Default for DateSequence {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Parses `YYYY-MM-DDTHH:MM:SS+0000` back to Unix seconds (test helper; days from civil).
    fn parse(date: &str) -> i64 {
        let n = |range: std::ops::Range<usize>| date[range].parse::<i64>().unwrap();
        let (y, m, d) = (n(0..4), n(5..7), n(8..10));
        let (hh, mm, ss) = (n(11..13), n(14..16), n(17..19));
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        days * 86_400 + hh * 3600 + mm * 60 + ss
    }

    // formatFixtureDate

    #[test]
    fn formats_the_epoch_as_iso_8601_with_a_fixed_0000_offset() {
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS),
            "2024-01-01T00:00:00+0000"
        );
    }

    #[test]
    fn rolls_over_minutes_days_months_and_years() {
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS + 59),
            "2024-01-01T00:00:59+0000"
        );
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS + 86_400 * 31),
            "2024-02-01T00:00:00+0000"
        );
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS + 86_400 * 366),
            "2025-01-01T00:00:00+0000"
        );
    }

    #[test]
    fn handles_the_leap_day() {
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS + 86_400 * 59),
            "2024-02-29T00:00:00+0000"
        );
    }

    proptest! {
        #[test]
        fn is_matched_by_a_strict_pattern_for_any_later_date(s in 0i64..=4_000_000_000) {
            let date = format_fixture_date(s);
            let shape = date.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                10 => b == b'T',
                13 | 16 => b == b':',
                19 => b == b'+',
                _ => b.is_ascii_digit(),
            });
            prop_assert!(date.len() == 24 && shape && date.ends_with("+0000"), "{}", date);
            prop_assert_eq!(parse(&date), s);
        }
    }

    // DateSequence

    #[test]
    fn is_monotonic_every_date_is_exactly_one_step_after_the_previous() {
        let mut seq = DateSequence::new();
        let mut previous = parse(&seq.next());
        for _ in 0..500 {
            let current = parse(&seq.next());
            assert_eq!(current - previous, FIXTURE_DATE_STEP_SECONDS);
            previous = current;
        }
    }

    #[test]
    fn starts_at_the_epoch_and_sorts_lexicographically_in_creation_order() {
        let mut seq = DateSequence::new();
        let dates: Vec<String> = (0..2000).map(|_| seq.next()).collect();
        assert_eq!(dates[0], "2024-01-01T00:00:00+0000");
        let mut sorted = dates.clone();
        sorted.sort();
        assert_eq!(sorted, dates);
    }

    #[test]
    fn peek_does_not_advance() {
        let mut seq = DateSequence::new();
        assert_eq!(seq.peek(), seq.peek());
        assert_eq!(seq.next(), "2024-01-01T00:00:00+0000");
        assert_eq!(seq.peek(), "2024-01-01T00:01:00+0000");
        assert_eq!(seq.peek_seconds(), FIXTURE_EPOCH_SECONDS + 60);
    }

    #[test]
    fn two_sequences_are_independent_and_identical() {
        let mut a = DateSequence::new();
        let mut b = DateSequence::default();
        a.next();
        a.next();
        assert_eq!(b.next(), "2024-01-01T00:00:00+0000");
    }

    #[test]
    fn accepts_a_custom_start() {
        assert_eq!(
            DateSequence::starting_at(0).next(),
            "1970-01-01T00:00:00+0000"
        );
    }
}
