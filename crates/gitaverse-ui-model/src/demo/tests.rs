//! `apps/desktop/src/model/model.test.ts`, `describe('demo data helpers')`.

use super::*;

fn commits() -> Vec<Commit> {
    make_commits()
}

fn by_id(id: &str) -> Commit {
    commits()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no commit {id}"))
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[test]
fn hash_is_fnv_1a_and_stable() {
    assert_eq!(hash(""), 2_166_136_261);
    assert_eq!(hash("c1"), hash("c1"));
    assert_ne!(hash("c1"), hash("c2"));
}

#[test]
fn sha_is_deterministic_hex_of_the_requested_length() {
    assert!(is_hex(&short_sha("c24"), 7));
    assert!(is_hex(&sha("c24", 40), 40));
    assert!(sha("c24", 40).starts_with(&short_sha("c24")));
    assert_ne!(short_sha("c24"), short_sha("c23"));
    // A real object id is its own SHA.
    let real = "ab".repeat(20);
    assert_eq!(short_sha(&real), "abababa");
}

#[test]
fn formats_dates_and_relative_times() {
    assert_eq!(
        format_date(utc_millis(2026, 9, 12, 3, 6)),
        "Sep 12, 2026 · 03:06"
    );
    assert_eq!(
        format_date_at(utc_millis(2026, 9, 12, 3, 6), 120),
        "Sep 12, 2026 · 05:06"
    );
    let ago = |ms: i64| relative_date(DEMO_NOW - ms, DEMO_NOW);
    let (minute, hour) = (60_000, 3_600_000);
    // A clock that is behind the commit's says "just now" too.
    for ms in [-5 * hour, 0, minute - 1] {
        assert_eq!(ago(ms), "just now", "{ms}");
    }
    assert_eq!(ago(minute), "1 min ago");
    assert_eq!(ago(hour - 1), "59 min ago");
    assert_eq!(ago(hour), "1 hour ago");
    assert_eq!(ago(2 * hour - 1), "1 hour ago");
    assert_eq!(ago(16 * hour), "16 hours ago");
    assert_eq!(ago(24 * hour - 1), "23 hours ago");
    assert_eq!(relative_date(DEMO_NOW - 86_400_000, DEMO_NOW), "yesterday");
    assert_eq!(
        relative_date(DEMO_NOW - 5 * 86_400_000, DEMO_NOW),
        "5 days ago"
    );
    assert_eq!(
        relative_date(DEMO_NOW - 31 * 86_400_000, DEMO_NOW),
        "1 month ago"
    );
    assert_eq!(
        relative_date(DEMO_NOW - 95 * 86_400_000, DEMO_NOW),
        "3 months ago"
    );
}

#[test]
fn relative_times_say_years_from_twelve_calendar_months() {
    let now = utc_millis(2026, 12, 9, 10, 0);
    // The demo folder's commits of 1 Jan 2024: 35 whole months, once "36 months ago".
    assert_eq!(
        relative_date(utc_millis(2024, 1, 1, 0, 1), now),
        "3 years ago"
    );
    // Twelve whole months is a year, the minute before it is not.
    assert_eq!(
        relative_date(utc_millis(2025, 12, 9, 10, 0), now),
        "1 year ago"
    );
    assert_eq!(
        relative_date(utc_millis(2025, 12, 9, 10, 1), now),
        "11 months ago"
    );
    // Rounding 360 days to 30-day months would say 12: below a year it never does.
    assert_eq!(
        relative_date(utc_millis(2025, 12, 14, 10, 0), now),
        "11 months ago"
    );
    assert_eq!(
        relative_date(utc_millis(2025, 7, 9, 10, 0), now),
        "1 year ago"
    );
    assert_eq!(
        relative_date(utc_millis(2025, 6, 9, 10, 0), now),
        "2 years ago"
    );
    assert_eq!(
        relative_date(utc_millis(2016, 12, 9, 10, 0), now),
        "10 years ago"
    );
    // A leap day: a year once 1 March comes.
    let leap = utc_millis(2024, 2, 29, 12, 0);
    assert_eq!(
        relative_date(leap, utc_millis(2025, 2, 28, 12, 0)),
        "11 months ago"
    );
    assert_eq!(
        relative_date(leap, utc_millis(2025, 3, 1, 12, 0)),
        "1 year ago"
    );
}

#[test]
fn calendar_months_count_whole_months() {
    let at = |y, m, d| utc_millis(y, m, d, 12, 0);
    assert_eq!(calendar_months_between(at(2026, 1, 15), at(2026, 1, 15)), 0);
    assert_eq!(calendar_months_between(at(2026, 1, 15), at(2026, 2, 14)), 0);
    assert_eq!(calendar_months_between(at(2026, 1, 15), at(2026, 2, 15)), 1);
    assert_eq!(
        calendar_months_between(at(2025, 12, 31), at(2026, 1, 31)),
        1
    );
    // 31 March has no 30 April match: a month once 1 May comes.
    assert_eq!(calendar_months_between(at(2026, 3, 31), at(2026, 4, 30)), 0);
    assert_eq!(calendar_months_between(at(2026, 3, 31), at(2026, 5, 1)), 1);
    // The time of day counts on the same day of the month.
    assert_eq!(
        calendar_months_between(
            utc_millis(2026, 1, 15, 12, 0),
            utc_millis(2026, 2, 15, 11, 59)
        ),
        0
    );
    assert_eq!(calendar_months_between(at(2023, 1, 1), at(2026, 1, 1)), 36);
    // Backwards.
    assert_eq!(
        calendar_months_between(at(2026, 2, 15), at(2026, 1, 15)),
        -1
    );
    assert_eq!(calendar_months_between(at(2026, 2, 15), at(2026, 1, 16)), 0);
}

#[test]
fn builds_27_commits_in_column_order_with_tags_bodies_and_co_authors() {
    let commits = commits();
    assert_eq!(commits.len(), 27);
    assert!(commits.iter().enumerate().all(|(i, c)| c.seq as usize == i));
    assert_eq!(by_id("c12").tags, vec!["v0.2.0"]);
    assert_eq!(by_id("c22").co, vec!["PN"]);
    assert!(by_id("c14").body.contains("Keychain"));
    assert_eq!(by_id("c6").parents, vec!["c4", "c5"]);
}

#[test]
fn picks_1_3_files_from_the_lane_pool_or_returns_explicit_files() {
    for c in commits() {
        let fs = files_for(&c);
        assert!((1..=3).contains(&fs.len()), "{}: {}", c.id, fs.len());
    }
    let explicit = Commit {
        files: Some(vec![FileChange {
            p: "x.ts".to_owned(),
            s: FileStatus::Added,
        }]),
        ..by_id("c1")
    };
    assert_eq!(
        files_for(&explicit),
        vec![FileChange {
            p: "x.ts".to_owned(),
            s: FileStatus::Added
        }]
    );
}

#[test]
fn reports_churn_fixed_values_merges_zero_explicit_files_scaled() {
    let c24 = churn(&by_id("c24"), None);
    assert_eq!((c24.add, c24.del), (1900, 1650));
    assert_eq!(churn(&by_id("c12"), None), Churn::default());
    let explicit = Commit {
        files: Some(vec![
            FileChange {
                p: "a".to_owned(),
                s: FileStatus::Modified,
            },
            FileChange {
                p: "b".to_owned(),
                s: FileStatus::Modified,
            },
        ]),
        ..by_id("c3")
    };
    assert_eq!(
        churn(&explicit, None),
        Churn {
            add: 76,
            del: 22,
            files: 2
        }
    );
    let generic = churn(&by_id("c3"), None);
    assert!(generic.add >= 6);
    assert!(generic.del <= generic.add);
}

#[test]
fn produces_diffs_by_status() {
    let added = diff_for("src/a.test.ts", FileStatus::Added);
    assert!(added[0].lines.iter().all(|l| l.kind == LineKind::Add));
    let deleted = diff_for("src/old.ts", FileStatus::Deleted);
    assert!(deleted[0].lines.iter().all(|l| l.kind == LineKind::Del));
    let m = diff_for("src/palette/rank.ts", FileStatus::Modified);
    assert_eq!(m.len(), 2);
    assert!(m[0].h.contains("export function rank"));
    assert!(
        diff_for("src/diff/eol-utils.ts", FileStatus::Modified)[0]
            .h
            .contains("eolUtils")
    );
}

#[test]
fn tokenizes_keywords_strings_and_comments() {
    let t = tokens("import x from 'y'; // hi", "base");
    let colour = |text: &str| t.iter().find(|x| x.t == text).map(|x| x.c);
    assert_eq!(colour("import"), Some("var(--kw)"));
    assert_eq!(colour("'y'"), Some("var(--str)"));
    assert_eq!(colour("// hi"), Some("var(--faint)"));
    assert_eq!(
        t.iter().map(|x| x.t.as_str()).collect::<String>(),
        "import x from 'y'; // hi"
    );
    // Keywords only match whole words.
    assert!(tokens("important", "base").iter().all(|x| x.c == "base"));
}

#[test]
fn highlights_a_range_inside_a_line() {
    let segs = segments("abcdef", Some(2), Some(4), "HL");
    assert_eq!(
        segs.iter().map(|s| s.t.as_str()).collect::<String>(),
        "abcdef"
    );
    assert_eq!(
        segs.iter().find(|s| s.bg == "HL").map(|s| s.t.as_str()),
        Some("cd")
    );
    assert!(
        segments("abc", None, None, "HL")
            .iter()
            .all(|s| s.bg == "transparent")
    );
}

#[test]
fn word_diff_trims_the_common_prefix_and_suffix() {
    assert_eq!(
        word_diff("threshold: 0.2,", "threshold: 0.35,"),
        ((13, 14), (13, 15))
    );
    assert_eq!(word_diff("same", "same"), ((4, 4), (4, 4)));
    // Offsets are bytes on character boundaries.
    assert_eq!(word_diff("é1", "é22"), ((2, 3), (2, 4)));
}

#[test]
fn authors_fall_back_to_demo_authors_then_unknown() {
    let mut registry = Authors::new();
    assert_eq!(author(&registry, "LF").name, "Lena Fischer");
    assert_eq!(author(&registry, "zed@x").name, "zed@x");
    assert_eq!(author(&registry, "").name, "Unknown");
    assert_eq!(initials(&registry, "ana@example.dev"), "AN");
    registry.insert(
        "ana@example.dev".to_owned(),
        Author {
            name: "Ana Ruiz".to_owned(),
            color: "#B9A6FF".to_owned(),
            initials: Some("AR".to_owned()),
        },
    );
    assert_eq!(author(&registry, "ana@example.dev").name, "Ana Ruiz");
    assert_eq!(initials(&registry, "ana@example.dev"), "AR");
    assert!(is_object_id(&"a".repeat(40)));
    assert!(is_object_id(&"a".repeat(64)));
    assert!(!is_object_id("c1"));
    assert_eq!(authors().len(), 5);
    assert_eq!(recent_repos().len(), 5);
    assert_eq!(pr42().checks.iter().filter(|c| !c.ok).count(), 1);
}
