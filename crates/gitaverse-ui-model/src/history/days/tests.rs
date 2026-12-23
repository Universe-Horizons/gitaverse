use super::*;
use crate::demo::utc_millis;
use crate::history::HistoryInput;
use crate::types::{Lane, Stash};

/// A history of one branch with these committer times, newest first; `stash` is on the commit at
/// that place.
fn column(times: &[i64], stash: Option<usize>) -> (Vec<Commit>, History) {
    let commits: Vec<Commit> = times
        .iter()
        .enumerate()
        .map(|(i, ts)| Commit {
            id: format!("c{i}"),
            parents: vec![format!("c{}", i + 1)],
            seq: u32::try_from(times.len() - 1 - i).unwrap(),
            // The author's time plays no part.
            ts: 0,
            committed: Some(*ts),
            ..Commit::default()
        })
        .collect();
    let stashes: Vec<Stash> = stash
        .into_iter()
        .map(|i| Stash {
            base: format!("c{i}"),
            msg: String::new(),
            files: Vec::new(),
        })
        .collect();
    let history = History::new(HistoryInput {
        commits: &commits,
        folds: &[],
        lanes: &[Lane::default()],
        visible: &[0],
        wip_lane: 0,
        head: None,
        stashes: &stashes,
    });
    (commits, history)
}

const UTC: &dyn Fn(i64) -> i64 = &|_| 0;

/// The texts of every row, `|` before the first row of a day.
fn texts(times: &[i64], stash: Option<usize>, clock: &Clock<'_>) -> Vec<String> {
    let (commits, history) = column(times, stash);
    (0..history.rows().len())
        .map(|row| {
            let label = history.time_label(&commits, row, row == 0, clock);
            assert_eq!(
                label.is_day,
                !label.text.is_empty() && label.text != "now" && !label.text.contains(':')
            );
            format!("{}{}", if label.starts_day { "|" } else { "" }, label.text)
        })
        .collect()
}

#[test]
fn a_day_starts_at_midnight() {
    let clock = Clock {
        now_ms: utc_millis(2026, 12, 22, 15, 0),
        offset_minutes: UTC,
    };
    let times = [
        utc_millis(2026, 12, 22, 14, 32),
        utc_millis(2026, 12, 22, 0, 0),
        utc_millis(2026, 12, 21, 23, 59),
        utc_millis(2026, 12, 21, 9, 5),
        utc_millis(2026, 12, 16, 9, 5),
        utc_millis(2026, 12, 15, 9, 5),
    ];
    assert_eq!(
        texts(&times, None, &clock),
        [
            "now", "14:32", "00:00", "|Mon 21", "09:05", "|Wed 16", "|Dec 15"
        ]
    );
}

#[test]
fn days_are_local_at_the_time_of_the_commit() {
    // Two hours east until the end of October, then one.
    let summer_ends = utc_millis(2026, 10, 25, 1, 0);
    let madrid = move |ts: i64| if ts < summer_ends { 120 } else { 60 };
    let clock = Clock {
        now_ms: utc_millis(2026, 12, 22, 15, 0),
        offset_minutes: &madrid,
    };
    let times = [
        // 00:30 on the 22nd there.
        utc_millis(2026, 12, 21, 23, 30),
        utc_millis(2026, 12, 21, 22, 30),
        // 00:15 on 2 October there, then 23:50 on the first.
        utc_millis(2026, 10, 1, 22, 15),
        utc_millis(2026, 10, 1, 21, 50),
    ];
    assert_eq!(
        texts(&times, None, &clock),
        ["now", "00:30", "|Mon 21", "|Oct 2", "|Oct 1"]
    );
}

#[test]
fn the_year_shows_when_it_is_another() {
    let clock = Clock {
        now_ms: utc_millis(2027, 1, 2, 8, 0),
        offset_minutes: UTC,
    };
    let times = [
        utc_millis(2027, 1, 1, 0, 5),
        utc_millis(2026, 12, 31, 23, 55),
        utc_millis(2026, 12, 14, 10, 0),
        utc_millis(2026, 12, 14, 9, 0),
    ];
    assert_eq!(
        texts(&times, None, &clock),
        ["now", "|Fri 1", "|Thu 31", "|Dec 14 2026", "09:00"]
    );
    let (commits, history) = column(&times, None);
    assert!(history.shows_years(&commits, &clock));
    let (commits, history) = column(&times[..1], None);
    assert!(!history.shows_years(&commits, &clock));
}

/// Three commits written on three days and rebased together, above a fourth: one day, not four.
#[test]
fn a_rebase_does_not_make_the_days_jump() {
    let mut s = crate::store::initial_state(false);
    let now = demo_now();
    let lane = crate::demo::lane::CRLF;
    let onto = crate::graph::head_of(&s.commits, crate::demo::lane::MAIN)
        .unwrap()
        .id
        .clone();
    let items: Vec<Commit> = crate::graph::lane_commits(&s.commits, lane)
        .into_iter()
        .cloned()
        .collect();
    s.commits = crate::rebase::replay_lane(&s.commits, lane, &onto, &items, now).into();
    let history = History::of(&s);
    let clock = Clock {
        now_ms: now,
        offset_minutes: UTC,
    };
    let labels: Vec<TimeLabel> = (0..history.rows().len())
        .map(|row| history.time_label(&s.commits, row, row == 0, &clock))
        .collect();
    for label in &labels[1..=items.len()] {
        assert_eq!((label.text.as_str(), label.starts_day), ("12:00", false));
    }
    // No day comes twice.
    let mut days: Vec<&str> = labels
        .iter()
        .filter(|l| l.starts_day && !l.text.is_empty())
        .map(|l| l.text.as_str())
        .collect();
    let count = days.len();
    days.sort_unstable();
    days.dedup();
    assert_eq!(days.len(), count);
}

fn demo_now() -> i64 {
    crate::demo::DEMO_NOW
}

#[test]
fn the_top_row_on_screen_shows_its_day() {
    let now_ms = utc_millis(2026, 12, 22, 15, 0);
    let clock = Clock {
        now_ms,
        offset_minutes: UTC,
    };
    let times = [now_ms - 60_000, now_ms - 120_000, now_ms - 180_000];
    let (commits, history) = column(&times, Some(1));
    let label = |row| history.time_label(&commits, row, true, &clock);
    assert_eq!(label(0).text, "now");
    for row in 1..5 {
        assert_eq!(label(row).text, "Tue 22", "row {row}");
        assert!(!label(row).starts_day);
    }
    assert_eq!(label(9), TimeLabel::default());
}

#[test]
fn a_stash_belongs_to_the_day_of_its_commit() {
    let clock = Clock {
        now_ms: utc_millis(2026, 12, 22, 15, 0),
        offset_minutes: UTC,
    };
    let times = [
        utc_millis(2026, 12, 22, 14, 0),
        utc_millis(2026, 12, 21, 12, 0),
        utc_millis(2026, 12, 21, 11, 0),
    ];
    // The line is above the stash, the day beside its commit.
    assert_eq!(
        texts(&times, Some(1), &clock),
        ["now", "14:00", "|", "Mon 21", "11:00"]
    );
}

#[test]
fn without_the_working_changes_the_first_row_shows_its_day() {
    let now_ms = utc_millis(2026, 12, 22, 15, 0);
    let clock = Clock {
        now_ms,
        offset_minutes: UTC,
    };
    let (commits, _) = column(&[now_ms - 60_000], None);
    let history = History::new(HistoryInput {
        commits: &commits,
        folds: &[],
        lanes: &[Lane::default(), Lane::default()],
        visible: &[0],
        wip_lane: 1,
        head: None,
        stashes: &[],
    });
    let label = history.time_label(&commits, 0, true, &clock);
    assert_eq!((label.text.as_str(), label.starts_day), ("Tue 22", false));
}
