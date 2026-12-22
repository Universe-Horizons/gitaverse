//! What the Time column shows: "14:32", or on the first row of a day the day itself.
//!
//! Every time is the committer's ([`Commit::committed_at`]) in local time. The offset from UTC is
//! asked for at the time of the commit, so a commit of the winter keeps its winter hour when it
//! is read in summer.

use super::{History, Row};
use crate::demo::{CivilTime, civil_utc, days_from_civil, month_name};
use crate::types::Commit;

const MS_PER_MINUTE: i64 = 60_000;
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// Days ago up to which the weekday says enough: one more and it would name two days.
const WEEKDAY_DAYS: i64 = 6;

/// The time now and the local time zone.
#[derive(Clone, Copy)]
pub struct Clock<'a> {
    /// Now, in milliseconds since the Unix epoch.
    pub now_ms: i64,
    /// Minutes east of UTC at a time in milliseconds since the Unix epoch.
    pub offset_minutes: &'a dyn Fn(i64) -> i64,
}

impl Clock<'_> {
    fn local(&self, ts: i64) -> CivilTime {
        civil_utc(ts.saturating_add((self.offset_minutes)(ts) * MS_PER_MINUTE))
    }
}

/// The Time column of a row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimeLabel {
    /// `now`, `14:32`, `Mon 21`, `Dec 14`, `Dec 14 2025`; empty for a stash.
    pub text: String,
    /// The text is a day, not a time of day.
    pub is_day: bool,
    /// A day starts at this row: a thin line goes above it.
    pub starts_day: bool,
}

impl History {
    /// The Time column of row `row`. `top` is true for the first row on screen, which always
    /// shows its day.
    pub fn time_label(
        &self,
        commits: &[Commit],
        row: usize,
        top: bool,
        clock: &Clock<'_>,
    ) -> TimeLabel {
        let Some(kind) = self.rows.get(row) else {
            return TimeLabel::default();
        };
        let Some(ts) = self.committed_below(commits, row) else {
            return TimeLabel {
                text: "now".to_owned(),
                ..TimeLabel::default()
            };
        };
        let time = clock.local(ts);
        let day = day_number(&time);
        // The working changes above are of today.
        let above = self.rows.get(..row).and_then(|above| {
            above.iter().rev().find_map(|r| match r {
                Row::Wip => Some(clock.now_ms),
                Row::Commit(pos) => commits.get(*pos).map(Commit::committed_at),
                Row::Stash(_) => None,
            })
        });
        let new_day = above.is_none_or(|ts| day_number(&clock.local(ts)) != day);
        // Stashes stand above their commit and share its day: the line goes above the first of
        // them, the day stays with the commit.
        let after_stash = row
            .checked_sub(1)
            .and_then(|r| self.rows.get(r))
            .is_some_and(|r| matches!(r, Row::Stash(_)));
        let is_stash = matches!(kind, Row::Stash(_));
        let is_day = top || (new_day && !is_stash);
        let text = if is_day {
            day_text(&time, &clock.local(clock.now_ms))
        } else if is_stash {
            String::new()
        } else {
            format!("{:02}:{:02}", time.hour, time.minute)
        };
        TimeLabel {
            text,
            is_day,
            starts_day: new_day && row > 0 && !after_stash,
        }
    }

    /// Whether a day of the Time column needs its year, which takes more room: the oldest row is
    /// not of this year.
    pub fn shows_years(&self, commits: &[Commit], clock: &Clock<'_>) -> bool {
        self.rows
            .len()
            .checked_sub(1)
            .and_then(|last| self.committed_below(commits, last))
            .is_some_and(|ts| clock.local(ts).year != clock.local(clock.now_ms).year)
    }

    /// The time of the commit in `row`, for a stash that of the commit it was made on; `None` for
    /// the working changes.
    fn committed_below(&self, commits: &[Commit], row: usize) -> Option<i64> {
        self.rows.iter().skip(row).find_map(|r| match r {
            Row::Wip => Some(None),
            Row::Stash(_) => None,
            Row::Commit(pos) => Some(commits.get(*pos).map(Commit::committed_at)),
        })?
    }
}

/// Days since 1970-01-01.
fn day_number(t: &CivilTime) -> i64 {
    let month = i64::try_from(t.month).unwrap_or(0) + 1;
    days_from_civil(t.year, month, t.day)
}

/// `Mon 21` within the last six days, `Dec 14` before that, `Dec 14 2025` in another year.
fn day_text(t: &CivilTime, now: &CivilTime) -> String {
    let day = day_number(t);
    if (0..=WEEKDAY_DAYS).contains(&(day_number(now) - day)) {
        // 1970-01-01 was a Thursday.
        let weekday = usize::try_from((day + 4).rem_euclid(7)).unwrap_or(0);
        let name = WEEKDAYS.get(weekday).copied().unwrap_or("");
        return format!("{name} {}", t.day);
    }
    let month = month_name(t.month);
    if t.year == now.year {
        format!("{month} {}", t.day)
    } else {
        format!("{month} {} {}", t.day, t.year)
    }
}

#[cfg(test)]
mod tests;
