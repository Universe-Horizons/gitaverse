//! "Fairly new": the age of a part (ui-spec.md section 15.4, design.md section 8).
//!
//! A part's age is the time since the commit in which it first appears on HEAD's first-parent
//! history, as far as that history proves it. The core answers, for each young part, the first
//! commit known to hold it and the newest known to lack it ([`ArchFirstSeen`]); this module turns
//! that into an [`Age`], one of four steps that set how strongly the card glows ([`AgeStep`]),
//! the short text on the card ([`age_chip`]) and the words of the tooltip, Details and the
//! accessible name ([`age_sentence`], [`age_detail`]).
//!
//! Days are whole days between a commit's date and now, in UTC milliseconds ([`DAY_MS`] per
//! day): no calendar and no time zone. A range ("3 to 9 days") takes the step of its older end,
//! so the glow never says more than the history proves.

use super::since::short_oid;
use super::texts::plural;
use super::{ArchAges, ArchModel, ArchView, ElementId};

/// Milliseconds in a day.
pub const DAY_MS: i64 = 86_400_000;
/// The window of "fairly new", in days: a part older than that has no age.
pub const AGE_WINDOW_DAYS: i64 = 90;
/// The legend's line when the history held more commits than were searched.
pub const AGES_CUT_TEXT: &str = "Only the last 512 commits were searched for ages.";

/// How old a part is, as far as the history proves it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Age {
    /// HEAD's model lacks it: it is in the files, not in a commit yet.
    Uncommitted,
    /// It was added by this commit.
    Exact {
        /// The commit's date.
        ms: i64,
        /// The commit.
        oid: String,
    },
    /// It was added after the older commit and by the newer one.
    Between {
        /// The date of the first commit known to hold it.
        newest_ms: i64,
        /// The date of the newest commit known to lack it.
        oldest_ms: i64,
        /// The first commit known to hold it.
        newest_oid: String,
        /// The newest commit known to lack it.
        oldest_oid: String,
    },
}

/// The four steps of "fairly new", each with the strength of its glow and its dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgeStep {
    /// Not committed yet, or added in the last 24 hours.
    Fresh,
    /// Up to 7 days.
    Week,
    /// Up to 30 days.
    Month,
    /// Up to 90 days.
    Quarter,
}

impl AgeStep {
    /// The four steps, freshest first.
    pub const ALL: [Self; 4] = [Self::Fresh, Self::Week, Self::Month, Self::Quarter];

    /// The opacity of the `add` glow around the card.
    pub const fn glow(self) -> f32 {
        match self {
            Self::Fresh => 0.60,
            Self::Week => 0.46,
            Self::Month => 0.30,
            Self::Quarter => 0.15,
        }
    }

    /// The opacity of the age dot.
    pub const fn dot(self) -> f32 {
        match self {
            Self::Fresh => 1.0,
            Self::Week => 0.87,
            Self::Month => 0.57,
            Self::Quarter => 0.35,
        }
    }

    /// The legend's words: "≤ 1 d", "≤ 7 d", "≤ 30 d", "≤ 90 d".
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fresh => "≤ 1 d",
            Self::Week => "≤ 7 d",
            Self::Month => "≤ 30 d",
            Self::Quarter => "≤ 90 d",
        }
    }

    /// The outline filter's word (`age:fresh`, `age:week`, `age:month`, `age:quarter`).
    pub const fn word(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Week => "week",
            Self::Month => "month",
            Self::Quarter => "quarter",
        }
    }

    /// The most days a step holds.
    const fn days(self) -> i64 {
        match self {
            Self::Fresh => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => AGE_WINDOW_DAYS,
        }
    }
}

/// What a card, a row and Details show of a part's age.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgeView {
    /// The step of its glow and dot; `None` when the history only says it is at least a few days
    /// old and the older end lies beyond the window: the card then shows the text alone.
    pub step: Option<AgeStep>,
    /// The text after the dot ("3 d", "3–9 d", "not committed").
    pub chip: String,
    /// The words ("added 3 days ago").
    pub sentence: String,
}

/// The age of the part `id` of `view`: [`Age::Uncommitted`] when the model of HEAD is known and
/// lacks it, an exact or a bracketed age when the core dated it, and `None` otherwise (older
/// than the window, no git, not read yet, or not a part of the shown model: a removed part has
/// no age).
pub fn age_of(view: &ArchView, id: &ElementId) -> Option<Age> {
    age_in(
        view.model.as_deref()?,
        view.head_model.as_deref(),
        view.ages.as_deref(),
        id,
    )
}

/// [`age_of`] from its parts.
pub(crate) fn age_in(
    model: &ArchModel,
    head: Option<&ArchModel>,
    ages: Option<&ArchAges>,
    id: &ElementId,
) -> Option<Age> {
    if !super::details::holds(model, id) {
        return None;
    }
    if head.is_some_and(|h| !super::details::holds(h, id)) {
        return Some(Age::Uncommitted);
    }
    let seen = ages?.parts.get(id)?;
    if seen.exact {
        return Some(Age::Exact {
            ms: seen.by_ms,
            oid: seen.by_oid.clone(),
        });
    }
    let (Some(after_ms), Some(after_oid)) = (seen.after_ms, seen.after_oid.as_ref()) else {
        return None;
    };
    Some(Age::Between {
        newest_ms: seen.by_ms,
        oldest_ms: after_ms,
        newest_oid: seen.by_oid.clone(),
        oldest_oid: after_oid.clone(),
    })
}

/// How long ago `ms` is at `now_ms`, never below zero.
fn elapsed(ms: i64, now_ms: i64) -> i64 {
    now_ms.saturating_sub(ms).max(0)
}

/// Whole days in `elapsed` milliseconds.
const fn whole_days(elapsed: i64) -> i64 {
    elapsed / DAY_MS
}

/// The step of an age `elapsed` milliseconds old: up to 24 hours fresh, up to 7, 30 and 90 days
/// the next steps; `None` beyond.
fn step_of(elapsed: i64) -> Option<AgeStep> {
    AgeStep::ALL
        .into_iter()
        .find(|s| elapsed <= s.days().saturating_mul(DAY_MS))
}

/// The step of `age` at `now_ms`: [`AgeStep::Fresh`] when not committed; an exact age takes the
/// step of its commit; a range the step of its older end, and `None` when that end lies beyond
/// the window (more than 90 days back). `None` for an exact age beyond the window.
pub fn age_step(age: &Age, now_ms: i64) -> Option<AgeStep> {
    match age {
        Age::Uncommitted => Some(AgeStep::Fresh),
        Age::Exact { ms, .. } => step_of(elapsed(*ms, now_ms)),
        Age::Between { oldest_ms, .. } => step_of(elapsed(*oldest_ms, now_ms)),
    }
}

/// Whether the newest end of `age` lies within the window: only then is the part fairly new.
fn within_window(age: &Age, now_ms: i64) -> bool {
    let newest = match age {
        Age::Uncommitted => return true,
        Age::Exact { ms, .. } => *ms,
        Age::Between { newest_ms, .. } => *newest_ms,
    };
    elapsed(newest, now_ms) <= AGE_WINDOW_DAYS * DAY_MS
}

/// The unit an age is written in: days below two weeks, weeks below 60 days, months from then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Day,
    Week,
    Month,
}

const fn unit_of(days: i64) -> Unit {
    if days < 14 {
        Unit::Day
    } else if days < 60 {
        Unit::Week
    } else {
        Unit::Month
    }
}

/// `days` in `unit`, rounded half up.
const fn in_unit(days: i64, unit: Unit) -> i64 {
    let per = match unit {
        Unit::Day => return days,
        Unit::Week => 7,
        Unit::Month => 30,
    };
    (days * 2 + per) / (per * 2)
}

const fn short_unit(unit: Unit) -> &'static str {
    match unit {
        Unit::Day => "d",
        Unit::Week => "w",
        Unit::Month => "mo",
    }
}

fn long_unit(n: i64, unit: Unit) -> &'static str {
    let n = u64::try_from(n).unwrap_or(0);
    match unit {
        Unit::Day => plural(n, "day", "days"),
        Unit::Week => plural(n, "week", "weeks"),
        Unit::Month => plural(n, "month", "months"),
    }
}

/// The card's text of a single age of `days` days: "today", "1 d" to "13 d", "2 w" to "8 w",
/// "2 mo", "3 mo".
fn chip_of_days(days: i64) -> String {
    if days == 0 {
        return "today".to_owned();
    }
    let unit = unit_of(days);
    format!("{} {}", in_unit(days, unit), short_unit(unit))
}

/// The words of a single age of `days` days: "added today", "added yesterday", "added 3 days
/// ago", "added 5 weeks ago", "added 2 months ago".
fn sentence_of_days(days: i64) -> String {
    match days {
        0 => "added today".to_owned(),
        1 => "added yesterday".to_owned(),
        _ => {
            let unit = unit_of(days);
            let n = in_unit(days, unit);
            format!("added {n} {} ago", long_unit(n, unit))
        }
    }
}

/// The ends of a range in days, newest first, and whether the older end lies beyond the window.
fn range_days(newest_ms: i64, oldest_ms: i64, now_ms: i64) -> (i64, i64, bool) {
    let older = elapsed(oldest_ms, now_ms);
    (
        whole_days(elapsed(newest_ms, now_ms)),
        whole_days(older),
        older > AGE_WINDOW_DAYS * DAY_MS,
    )
}

/// The text after the card's age dot: "not committed", "today", "1 d" to "13 d", "2 w" to
/// "8 w" (from 14 days, days / 7 rounded), "2 mo", "3 mo" (from 60 days, days / 30 rounded); for
/// a range both ends in the unit of the older end with an en dash between ("3–9 d"), and the
/// newer end with a plus ("3 d+") when the older end lies beyond the window.
pub fn age_chip(age: &Age, now_ms: i64) -> String {
    match age {
        Age::Uncommitted => "not committed".to_owned(),
        Age::Exact { ms, .. } => chip_of_days(whole_days(elapsed(*ms, now_ms))),
        Age::Between {
            newest_ms,
            oldest_ms,
            ..
        } => {
            let (newer, older, beyond) = range_days(*newest_ms, *oldest_ms, now_ms);
            if beyond {
                let unit = unit_of(newer);
                return format!("{} {}+", in_unit(newer, unit), short_unit(unit));
            }
            let unit = unit_of(older);
            let (a, b) = (in_unit(newer, unit), in_unit(older, unit));
            if a == b {
                chip_of_days(older)
            } else {
                format!("{a}–{b} {}", short_unit(unit))
            }
        }
    }
}

/// The words of an age: "not committed yet", "added today", "added yesterday", "added 3 days
/// ago", "added 5 weeks ago", "added 2 months ago"; for a range "added 3 to 9 days ago" (both
/// ends in the unit of the older end), and "added at least 3 days ago" when the older end lies
/// beyond the window.
pub fn age_sentence(age: &Age, now_ms: i64) -> String {
    match age {
        Age::Uncommitted => "not committed yet".to_owned(),
        Age::Exact { ms, .. } => sentence_of_days(whole_days(elapsed(*ms, now_ms))),
        Age::Between {
            newest_ms,
            oldest_ms,
            ..
        } => {
            let (newer, older, beyond) = range_days(*newest_ms, *oldest_ms, now_ms);
            if beyond {
                let unit = unit_of(newer);
                let n = in_unit(newer, unit);
                return format!("added at least {n} {} ago", long_unit(n, unit));
            }
            let unit = unit_of(older);
            let (a, b) = (in_unit(newer, unit), in_unit(older, unit));
            if a == b {
                sentence_of_days(older)
            } else {
                format!("added {a} to {b} {} ago", long_unit(b, unit))
            }
        }
    }
}

/// Details' line of a part's age: "Fairly new: added 3 days ago, in 9f1c2ab.", "Fairly new:
/// added 3 to 9 days ago, between c0ffee1 and 9f1c2ab." (the older commit first, seven
/// characters of each id), "Not committed yet."
pub fn age_detail(age: &Age, now_ms: i64) -> String {
    match age {
        Age::Uncommitted => "Not committed yet.".to_owned(),
        Age::Exact { oid, .. } => format!(
            "Fairly new: {}, in {}.",
            age_sentence(age, now_ms),
            short_oid(oid)
        ),
        Age::Between {
            newest_oid,
            oldest_oid,
            ..
        } => format!(
            "Fairly new: {}, between {} and {}.",
            age_sentence(age, now_ms),
            short_oid(oldest_oid),
            short_oid(newest_oid)
        ),
    }
}

/// Details' line of a link's age: "This link was added 3 days ago.", "This link is not
/// committed yet."
pub fn link_age_detail(age: &Age, now_ms: i64) -> String {
    match age {
        Age::Uncommitted => "This link is not committed yet.".to_owned(),
        _ => format!("This link was {}.", age_sentence(age, now_ms)),
    }
}

/// What a card and a row show of `age` at `now_ms`; `None` when even its newest end lies more
/// than 90 days back (the part is not fairly new).
pub fn age_view(age: &Age, now_ms: i64) -> Option<AgeView> {
    within_window(age, now_ms).then(|| AgeView {
        step: age_step(age, now_ms),
        chip: age_chip(age, now_ms),
        sentence: age_sentence(age, now_ms),
    })
}

#[cfg(test)]
#[path = "ages_tests.rs"]
mod tests;
