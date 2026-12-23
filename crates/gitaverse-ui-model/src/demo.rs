//! The sample repository `gitaverse-demo`: the port of `apps/desktop/src/data/demo.ts`.
//!
//! Everything here is deterministic, so screenshots and tests are stable: the commits, lanes,
//! working files and stashes of the demo tab, the scripted merge conflict, pull request #42,
//! the recent repositories of the start screen, and the helpers the views share with it
//! (fake SHAs, dates, syntax colouring, word-level diff ranges, commit sizes).
//!
//! Dates are computed in UTC (TS used the local time zone of the renderer): this crate does no
//! I/O, so it cannot read the time zone. [`format_date_at`] takes an offset for views that know
//! the local one.

mod analysis;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use gitaverse_change_map::LayerMap;

use crate::bridge::{HeadState, LocalBranch, OperationKind, RepoOperation};
use crate::fold::{Fold, merged_branch_name};
use crate::state::RepoMeta;
use crate::types::{
    Author, Authors, Check, Churn, Commit, ConflictId, DiffLine, FileChange, FileStat, FileStatus,
    Hunk, Lane, LineKind, MergeBlock, PrComment, PullRequest, Reviewer, Segment, StageState, Stash,
    WipFile,
};
use crate::worktrees::{Worktree, Worktrees};

pub use self::analysis::{DEMO_CANDIDATE_PATH, analysis_for, plan_for};

/// The demo authors (TS `AUTHORS`): key, name, avatar colour.
const AUTHOR_TABLE: [(&str, &str, &str); 5] = [
    ("AR", "Ana Ruiz", "#B9A6FF"),
    ("KM", "Kenji Mori", "#6FD3C1"),
    ("LF", "Lena Fischer", "#F6B48C"),
    ("OH", "Omar Haddad", "#8FB8FF"),
    ("PN", "Priya Nair", "#F29CB5"),
];

/// Name of an author nobody knows (TS `UNKNOWN_AUTHOR`).
pub const UNKNOWN_AUTHOR_NAME: &str = "Unknown";
/// Avatar colour of an unknown author.
pub const UNKNOWN_AUTHOR_COLOR: &str = "#939CAD";

/// The demo authors by key (TS `AUTHORS`).
pub fn authors() -> Authors {
    AUTHOR_TABLE
        .iter()
        .map(|(key, name, color)| {
            (
                (*key).to_owned(),
                Author {
                    name: (*name).to_owned(),
                    color: (*color).to_owned(),
                    initials: None,
                },
            )
        })
        .collect()
}

/// The author shown for `id` (TS `author`): an author registered from a real repository
/// (`registry`, kept in `AppState::authors`), else a demo author, else "Unknown" (or the key
/// itself when it is not empty).
pub fn author(registry: &Authors, id: &str) -> Author {
    if let Some(a) = registry.get(id) {
        return a.clone();
    }
    if let Some((_, name, color)) = AUTHOR_TABLE.iter().find(|(key, _, _)| *key == id) {
        return Author {
            name: (*name).to_owned(),
            color: (*color).to_owned(),
            initials: None,
        };
    }
    Author {
        name: if id.is_empty() {
            UNKNOWN_AUTHOR_NAME.to_owned()
        } else {
            id.to_owned()
        },
        color: UNKNOWN_AUTHOR_COLOR.to_owned(),
        initials: None,
    }
}

/// Two letters for an author's avatar (TS `initials`): the author's own initials, else the
/// first two characters of the key in upper case.
pub fn initials(registry: &Authors, id: &str) -> String {
    author(registry, id)
        .initials
        .unwrap_or_else(|| id.chars().take(2).collect::<String>().to_uppercase())
}

/// True for a real commit id: 40 (SHA-1) or 64 (SHA-256) lower-case hex digits. Demo commits
/// have short names (`c0`, `c1`, ...) (TS `isObjectId`).
pub fn is_object_id(id: &str) -> bool {
    (id.len() == 40 || id.len() == 64) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Month abbreviations (TS `MONTHS`).
pub const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const MS_PER_DAY: i64 = 86_400_000;
const MS_PER_HOUR: i64 = 3_600_000;
const MS_PER_MINUTE: i64 = 60_000;

/// Days since 1970-01-01 of a proleptic Gregorian date (`month` 1 to 12).
pub const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Milliseconds since the Unix epoch of a UTC date and time (`month` 1 to 12); the
/// counterpart of the TS `new Date(year, month - 1, day, hour, minute).getTime()`.
pub const fn utc_millis(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64 {
    days_from_civil(year, month, day) * MS_PER_DAY + hour * MS_PER_HOUR + minute * MS_PER_MINUTE
}

/// "Now" for relative dates in the demo: 22 Oct 2026, noon (TS `DEMO_NOW`).
pub const DEMO_NOW: i64 = utc_millis(2026, 10, 22, 12, 0);

/// A calendar date and time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CivilTime {
    /// Year.
    pub year: i64,
    /// Month, 0 (January) to 11 (TS `getMonth`).
    pub month: usize,
    /// Day of the month, 1 to 31.
    pub day: i64,
    /// Hour, 0 to 23.
    pub hour: i64,
    /// Minute, 0 to 59.
    pub minute: i64,
}

/// The UTC calendar date and time of `ts` (milliseconds since the Unix epoch).
pub fn civil_utc(ts: i64) -> CivilTime {
    let days = ts.div_euclid(MS_PER_DAY);
    let ms = ts.rem_euclid(MS_PER_DAY);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month1 = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month1 <= 2);
    CivilTime {
        year,
        month: usize::try_from(month1 - 1).unwrap_or(0),
        day,
        hour: ms / MS_PER_HOUR,
        minute: (ms % MS_PER_HOUR) / MS_PER_MINUTE,
    }
}

/// The abbreviation of a month index (0 to 11), empty when out of range.
pub fn month_name(month: usize) -> &'static str {
    MONTHS.get(month).copied().unwrap_or("")
}

/// `Sep 12, 2026 · 03:06` in UTC (TS `formatDate`).
pub fn format_date(ts: i64) -> String {
    format_date_at(ts, 0)
}

/// [`format_date`] at a UTC offset in minutes (the local time zone, when the view knows it).
pub fn format_date_at(ts: i64, utc_offset_minutes: i64) -> String {
    let d = civil_utc(ts + utc_offset_minutes * MS_PER_MINUTE);
    format!(
        "{} {}, {} · {:02}:{:02}",
        month_name(d.month),
        d.day,
        d.year,
        d.hour,
        d.minute
    )
}

/// JavaScript `Math.round`: halves round up (towards positive infinity).
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Whole calendar months from `from` to `to` (milliseconds since the Unix epoch, in UTC): the
/// month count goes up on the same day of the month at the same time of day (a month that has
/// no such day, as 31 March to 30 April, counts once the next month starts). Negative when
/// `to` is before `from`.
pub fn calendar_months_between(from: i64, to: i64) -> i64 {
    let (a, b) = (civil_utc(from), civil_utc(to));
    let month_index = |c: &CivilTime| c.year * 12 + i64::try_from(c.month).unwrap_or(0);
    let months = month_index(&b) - month_index(&a);
    // Not there yet within the last month: the day (then the time of day) comes before.
    let (from_ms, to_ms) = (from.rem_euclid(MS_PER_DAY), to.rem_euclid(MS_PER_DAY));
    if months > 0 && (b.day, to_ms) < (a.day, from_ms) {
        months - 1
    } else if months < 0 && (b.day, to_ms) > (a.day, from_ms) {
        months + 1
    } else {
        months
    }
}

/// `just now`, `12 min ago`, `5 hours ago`, `yesterday`, `5 days ago`, `3 months ago`, `3 years
/// ago` (TS `relativeDate`, plus minutes, hours and years; TS defaulted `now` to [`DEMO_NOW`]).
/// The first day counts whole minutes and hours: TS said `just now` for its first half and
/// `yesterday` for the rest of it. Then days round to the nearest whole day and months
/// to the nearest 30 days, as in TS, but never past 11: from twelve whole calendar months
/// ([`calendar_months_between`]) on it says years, those months divided by twelve and rounded
/// as the months are (17 months is `1 year ago`, 18 is `2 years ago`, 35 is `3 years ago`).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "TS number arithmetic on millisecond spans; days fit in an i64 exactly"
)]
pub fn relative_date(ts: i64, now: i64) -> String {
    let span = now - ts;
    match (span / MS_PER_HOUR, span / MS_PER_MINUTE) {
        (_, ..=0) => return "just now".to_owned(),
        (0, minutes) => return format!("{minutes} min ago"),
        (1, _) => return "1 hour ago".to_owned(),
        (hours @ ..=23, _) => return format!("{hours} hours ago"),
        _ => {}
    }
    let d = js_round(span as f64 / MS_PER_DAY as f64) as i64;
    if d < 2 {
        return "yesterday".to_owned();
    }
    if d < 30 {
        return format!("{d} days ago");
    }
    let months = calendar_months_between(ts, now);
    if months >= 12 {
        let years = js_round(months as f64 / 12.0) as i64;
        return format!(
            "{years}{}",
            if years > 1 { " years ago" } else { " year ago" }
        );
    }
    let m = (js_round(d as f64 / 30.0) as i64).clamp(1, 11);
    format!("{m}{}", if m > 1 { " months ago" } else { " month ago" })
}

/// FNV-1a 32-bit hash over the UTF-16 code units of `s`, as TS computed it (TS `hash`).
pub fn hash(s: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for unit in s.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(16_777_619);
    }
    h
}

/// The SHA of a real commit (its first `n` hex digits), or a deterministic fake one for a demo
/// commit (TS `sha`; TS defaulted `n` to 7, see [`short_sha`]).
pub fn sha(id: &str, n: usize) -> String {
    if is_object_id(id) {
        return id.chars().take(n).collect();
    }
    let mut o = String::with_capacity(48);
    let mut x = hash(&format!("{id}#"));
    while o.len() < 40 {
        let _ = write!(o, "{x:08x}");
        x = hash(&o);
    }
    o.chars().take(n).collect()
}

/// The 7-digit SHA shown everywhere (TS `sha(id)`).
pub fn short_sha(id: &str) -> String {
    sha(id, 7)
}

/// The demo's lanes (TS `LANES`).
pub fn lanes() -> Vec<Lane> {
    let lane = |name: &str, color: &str, up: Option<&str>, remote: Option<&str>| Lane {
        name: name.to_owned(),
        color: color.to_owned(),
        up: up.map(str::to_owned),
        remote: remote.map(str::to_owned),
        ..Lane::default()
    };
    vec![
        lane(
            "release/0.3",
            "#E69F00",
            Some("origin/release/0.3"),
            Some("c18"),
        ),
        Lane {
            upstream: Some("c19".to_owned()),
            ..lane("main", "#56B4E9", Some("origin/main"), Some("c24"))
        },
        Lane {
            ahead: 1,
            behind: 1,
            ..lane("develop", "#2BB589", Some("origin/develop"), Some("c17"))
        },
        Lane {
            pr: Some(44),
            ..lane(
                "feature/graph-minimap",
                "#CC79A7",
                Some("origin/feature/graph-minimap"),
                Some("c23"),
            )
        },
        Lane {
            pr: Some(42),
            ..lane(
                "feature/oauth-login",
                "#E8743B",
                Some("origin/feature/oauth-login"),
                Some("c25"),
            )
        },
        Lane {
            ahead: 3,
            conflict: Some("main".to_owned()),
            ..lane("fix/crlf-diff", "#7FA7FF", None, None)
        },
    ]
}

/// The folder of the demo repository; nothing is there.
const DEMO_FOLDER: &str = "/home/ana/code/gitaverse-demo";

/// The demo's worktrees (Rust addition, F-066): the folder of the demo tab, one with changes
/// and a locked one on a commit.
pub fn worktrees() -> &'static Worktrees {
    static LIST: LazyLock<Worktrees> = LazyLock::new(|| {
        Worktrees::new(vec![
            Worktree {
                path: DEMO_FOLDER.to_owned(),
                is_main: true,
                is_current: true,
                ..Worktree::default()
            },
            Worktree {
                path: format!("{DEMO_FOLDER}-oauth"),
                branch: Some("feature/oauth-login".to_owned()),
                changes: Some(2),
                ..Worktree::default()
            },
            Worktree {
                path: format!("{DEMO_FOLDER}-0.2"),
                head: Some("c12".to_owned()),
                locked: true,
                lock_reason: Some("kept to compare with 0.2".to_owned()),
                changes: Some(0),
                ..Worktree::default()
            },
        ])
    });
    &LIST
}

/// The names of the demo repository, as a real one has them, for the "New worktree" dialog.
pub(crate) fn repo_meta(lanes: &[Lane], head: usize) -> RepoMeta {
    let branches = lanes.iter().enumerate().map(|(i, l)| LocalBranch {
        name: l.name.clone(),
        at: String::new(),
        current: i == head,
        upstream: l.up.clone(),
        ahead: l.ahead,
        behind: l.behind,
        lane: Some(i),
    });
    RepoMeta {
        path: DEMO_FOLDER.to_owned(),
        name: "gitaverse-demo".to_owned(),
        head_name: lanes.get(head).map_or_else(String::new, |l| l.name.clone()),
        head_state: HeadState::Branch,
        branches: branches.collect(),
        tags: Vec::new(),
        remotes: Vec::new(),
        operation: RepoOperation {
            kind: OperationKind::None,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: Vec::new(),
        journal: Vec::new(),
        complete: true,
    }
}

/// Lane indexes the scripted scenarios refer to (TS `LANE`).
pub mod lane {
    /// `release/0.3`.
    pub const RELEASE: usize = 0;
    /// `main`.
    pub const MAIN: usize = 1;
    /// `develop` (checked out).
    pub const DEVELOP: usize = 2;
    /// `feature/graph-minimap`.
    pub const MINIMAP: usize = 3;
    /// `feature/oauth-login`.
    pub const OAUTH: usize = 4;
    /// `fix/crlf-diff` (conflicts with main).
    pub const CRLF: usize = 5;
}

/// id, lane, parents, message, author.
type RawCommit = (
    &'static str,
    usize,
    &'static [&'static str],
    &'static str,
    &'static str,
);

const RAW: [RawCommit; 27] = [
    ("c0", 1, &[], "Initial commit", "AR"),
    (
        "c1",
        1,
        &["c0"],
        "Add Electron shell and window chrome",
        "AR",
    ),
    ("c2", 1, &["c1"], "Graph renderer skeleton", "KM"),
    ("c3", 2, &["c2"], "Set up develop branch CI", "LF"),
    ("c4", 2, &["c3"], "Virtualise commit list rows", "KM"),
    ("c5", 1, &["c2"], "Hotfix: crash on empty repository", "OH"),
    ("c6", 2, &["c4", "c5"], "Merge main into develop", "LF"),
    ("c7", 3, &["c6"], "Minimap: canvas activity strip", "PN"),
    ("c8", 2, &["c6"], "Diff viewer: split mode", "OH"),
    ("c9", 4, &["c8"], "OAuth: device flow scaffold", "AR"),
    ("c10", 3, &["c7"], "Minimap: click to jump", "PN"),
    (
        "c11",
        2,
        &["c8", "w3"],
        "Merge branch 'feature/word-diff' into develop",
        "OH",
    ),
    ("c12", 1, &["c5", "c11"], "Merge develop for v0.2.0", "LF"),
    ("c13", 0, &["c12"], "Bump version to 0.3.0-rc.1", "LF"),
    (
        "c14",
        4,
        &["c9"],
        "OAuth: token storage via system keychain",
        "AR",
    ),
    (
        "c15",
        5,
        &["c12"],
        "Normalize line endings before diff",
        "KM",
    ),
    (
        "c16",
        3,
        &["c10"],
        "Minimap: heat colouring by commit density",
        "PN",
    ),
    ("c17", 2, &["c11"], "Staging: hunk and line selection", "OH"),
    ("c18", 0, &["c13"], "Changelog for 0.3", "LF"),
    ("c19", 1, &["c12"], "Fix tab drag on Linux title bars", "OH"),
    ("c20", 4, &["c14"], "OAuth: GitLab provider", "AR"),
    ("c21", 5, &["c15"], "Detect core.autocrlf setting", "KM"),
    ("c22", 2, &["c17"], "Command palette fuzzy ranking", "KM"),
    ("c23", 3, &["c16"], "Minimap: viewport indicator", "PN"),
    ("c24", 1, &["c19"], "Update Electron to 38", "LF"),
    ("c25", 4, &["c20"], "OAuth: account switcher UI", "AR"),
    (
        "c26",
        5,
        &["c21"],
        "Handle mixed line endings in one file",
        "KM",
    ),
];

/// A moment of 2026, in UTC: month, day, hour and minute.
type Moment = (i64, i64, i64, i64);

/// When each commit of [`RAW`] was committed: a few busy days, most of them just before
/// [`DEMO_NOW`], with quiet weeks between them.
const COMMITTED: [Moment; 27] = [
    (4, 6, 10, 0),
    (4, 6, 15, 20),
    (4, 14, 11, 5),
    (5, 4, 9, 40),
    (5, 5, 14, 10),
    (6, 9, 16, 45),
    (6, 10, 9, 30),
    (7, 1, 10, 15),
    (7, 1, 15, 50),
    (7, 7, 16, 5),
    (7, 8, 11, 40),
    (7, 8, 15, 10),
    (9, 1, 10, 0),
    (9, 1, 11, 30),
    (10, 13, 14, 25),
    (10, 13, 17, 0),
    (10, 14, 9, 50),
    (10, 14, 15, 35),
    (10, 19, 10, 10),
    (10, 19, 13, 45),
    (10, 19, 16, 55),
    (10, 20, 9, 20),
    (10, 20, 14, 40),
    (10, 21, 10, 30),
    (10, 21, 11, 15),
    (10, 22, 8, 50),
    (10, 22, 9, 45),
];

/// Commits that were rebased, so that they were written before they were committed.
const AUTHORED: [(&str, Moment); 2] = [("c21", (10, 15, 11, 30)), ("c23", (10, 16, 16, 5))];

const fn moment((month, day, hour, minute): Moment) -> i64 {
    utc_millis(2026, month, day, hour, minute)
}

fn body_of(id: &str) -> &'static str {
    match id {
        "c12" => "Release 0.2.0 — split diff, word-level highlighting and the empty-repo hotfix.",
        "c22" => {
            "Rank by consecutive matches and word starts; recently used commands get a small boost.\n\nCo-authored-by: Priya Nair <priya@example.dev>"
        }
        "c26" => "Files that mix CRLF and LF no longer show every line as changed.",
        "c25" => "Co-authored-by: Kenji Mori <kenji@example.dev>",
        "c14" => {
            "Tokens never touch disk in plain text; uses Keychain, Credential Manager or libsecret."
        }
        _ => "",
    }
}

fn co_authors_of(id: &str) -> &'static [&'static str] {
    match id {
        "c22" => &["PN"],
        "c25" => &["KM"],
        _ => &[],
    }
}

fn tags_of(id: &str) -> &'static [&'static str] {
    match id {
        "c2" => &["v0.1.0"],
        "c12" => &["v0.2.0"],
        "c18" => &["v0.3.0-rc.1"],
        _ => &[],
    }
}

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// The 27 demo commits, oldest first (TS `makeCommits`), at the times of [`COMMITTED`].
pub fn make_commits() -> Vec<Commit> {
    let authored = |id: &str, committed: Moment| {
        let earlier = AUTHORED.iter().find(|(rebased, _)| *rebased == id);
        moment(earlier.map_or(committed, |(_, at)| *at))
    };
    (0_u32..)
        .zip(RAW.iter().zip(COMMITTED))
        .map(|(seq, ((id, lane, parents, msg, au), at))| Commit {
            id: (*id).to_owned(),
            lane: *lane,
            parents: owned(parents),
            msg: (*msg).to_owned(),
            author: (*au).to_owned(),
            seq,
            ts: authored(id, at),
            committed: Some(moment(at)),
            tags: owned(tags_of(id)),
            body: body_of(id).to_owned(),
            co: owned(co_authors_of(id)),
            files: None,
            churn: None,
            signed: None,
        })
        .collect()
}

/// The commits of `feature/word-diff`, merged by c11 and deleted: id, parents, message,
/// author, and when it was made (between c8 and c11).
const WORD_DIFF: [(&str, &[&str], &str, &str, Moment); 3] = [
    (
        "w3",
        &["w2"],
        "Word diff: tests for CRLF and tabs",
        "KM",
        (7, 7, 10, 20),
    ),
    (
        "w2",
        &["w1"],
        "Word diff: highlight changed ranges",
        "OH",
        (7, 6, 14, 30),
    ),
    (
        "w1",
        &["c8"],
        "Word diff: tokenise lines",
        "OH",
        (7, 3, 11, 0),
    ),
];

/// The demo's merged branch folded into its merge commit c11 (Rust addition,
/// [`crate::fold`]): its commits are not drawn while "Show merged work" is off.
pub fn folds() -> Vec<Fold> {
    let merge = &RAW[11];
    vec![Fold {
        merge: merge.0.to_owned(),
        name: merged_branch_name(merge.3).map_or_else(String::new, |m| m.label()),
        named: true,
        commits: WORD_DIFF
            .iter()
            .map(|(id, parents, msg, au, at)| Commit {
                id: (*id).to_owned(),
                lane: merge.1,
                parents: owned(parents),
                msg: (*msg).to_owned(),
                author: (*au).to_owned(),
                seq: 11,
                ts: moment(*at),
                committed: Some(moment(*at)),
                ..Commit::default()
            })
            .collect(),
    }]
}

const FILE_POOL: [&[&str]; 6] = [
    &["package.json", "CHANGELOG.md", "src/version.ts"],
    &[
        "src/main/window.ts",
        "src/main/menu.ts",
        "electron-builder.yml",
        "src/graph/render.ts",
    ],
    &[
        "src/diff/split.ts",
        "src/staging/hunks.ts",
        "src/palette/rank.ts",
        "src/list/virtual.ts",
    ],
    &[
        "src/graph/minimap.ts",
        "src/graph/heat.ts",
        "src/graph/viewport.ts",
    ],
    &[
        "src/auth/oauth.ts",
        "src/auth/keychain.ts",
        "src/auth/providers/gitlab.ts",
        "src/ui/AccountSwitcher.tsx",
    ],
    &[
        "src/diff/eol.ts",
        "src/diff/eol.test.ts",
        "src/git/config.ts",
    ],
];

/// Files changed by a commit (TS `filesFor`): its explicit list, nothing for a real commit
/// whose details are not loaded yet, or a deterministic pick of one to three files from the
/// lane's pool.
pub fn files_for(c: &Commit) -> Vec<FileChange> {
    if let Some(files) = &c.files {
        return files.clone();
    }
    if is_object_id(&c.id) {
        return Vec::new();
    }
    let pool = FILE_POOL.get(c.lane).copied().unwrap_or(FILE_POOL[2]);
    let n = 1 + u64::from(hash(&c.id) % 3);
    let st = u64::from(hash(&format!("{}s", c.id)));
    let len = pool.len() as u64;
    let mut out = Vec::new();
    for k in 0..n.min(len) {
        let index = usize::try_from((st + k) % len).unwrap_or(0);
        let p = pool.get(index).copied().unwrap_or("");
        let mut s = FileStatus::Modified;
        if k == 0 && st % 5 == 0 {
            s = FileStatus::Added;
        }
        if k == 1 && st % 7 == 0 {
            s = FileStatus::Renamed;
        }
        if k == 2 && st % 4 == 0 {
            s = FileStatus::Deleted;
        }
        out.push(FileChange { p: p.to_owned(), s });
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// TS `camel`: `eol-utils` becomes `eolUtils`; the first letter is lower-cased.
fn camel(b: &str) -> String {
    let chars: Vec<char> = b.chars().collect();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '-' | '_' | '.') && chars.get(i + 1).is_some_and(|n| is_word_char(*n)) {
            if let Some(n) = chars.get(i + 1) {
                out.extend(n.to_uppercase());
            }
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    let mut it = out.chars();
    match it.next() {
        Some(first) if is_word_char(first) => first.to_lowercase().chain(it).collect(),
        _ => out,
    }
}

fn line(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
    DiffLine {
        kind,
        old,
        new,
        text: text.to_owned(),
    }
}

/// Sample diff hunks for a file (TS `diffFor`; the shape depends only on the path and status).
pub fn diff_for(path: &str, status: FileStatus) -> Vec<Hunk> {
    use LineKind::{Add, Context, Del};
    let last = path.rsplit('/').next().unwrap_or("");
    let base = match last.rfind('.') {
        Some(dot)
            if dot + 1 < last.len()
                && last
                    .get(dot + 1..)
                    .is_some_and(|ext| ext.chars().all(is_word_char)) =>
        {
            last.get(..dot).unwrap_or(last)
        }
        _ => last,
    };
    let fname = camel(base);
    let fname = if fname.is_empty() {
        "run".to_owned()
    } else {
        fname
    };
    if status == FileStatus::Added {
        return vec![Hunk {
            h: "@@ -0,0 +1,7 @@".to_owned(),
            lines: vec![
                line(
                    Add,
                    None,
                    Some(1),
                    "import { describe, it, expect } from 'vitest';",
                ),
                line(Add, None, Some(2), "import { rank } from './rank';"),
                line(Add, None, Some(3), ""),
                line(Add, None, Some(4), "describe('rank', () => {"),
                line(Add, None, Some(5), "  it('prefers word starts', () => {"),
                line(
                    Add,
                    None,
                    Some(6),
                    "    expect(rank(['git push', 'stash pop'], 'gp')[0].item).toBe('git push');",
                ),
                line(Add, None, Some(7), "  });"),
            ],
        }];
    }
    if status == FileStatus::Deleted {
        return vec![Hunk {
            h: "@@ -1,6 +0,0 @@".to_owned(),
            lines: vec![
                line(
                    Del,
                    Some(1),
                    None,
                    "// Deprecated: replaced by src/palette/Palette.tsx",
                ),
                line(
                    Del,
                    Some(2),
                    None,
                    "export function openOldPalette(el: HTMLElement) {",
                ),
                line(Del, Some(3), None, "  el.classList.add('palette--open');"),
                line(
                    Del,
                    Some(4),
                    None,
                    "  return () => el.classList.remove('palette--open');",
                ),
                line(Del, Some(5), None, "}"),
                line(Del, Some(6), None, ""),
            ],
        }];
    }
    let lines1 = vec![
        line(
            Context,
            Some(12),
            Some(12),
            "import { score } from './score';",
        ),
        line(Context, Some(13), Some(13), ""),
        line(
            Del,
            Some(14),
            None,
            &format!("export function {fname}(items: Item[], query: string) {{"),
        ),
        line(
            Add,
            None,
            Some(14),
            &format!("export function {fname}(items: Item[], query: string, limit = 50) {{"),
        ),
        line(
            Context,
            Some(15),
            Some(15),
            "  const q = query.trim().toLowerCase();",
        ),
        line(
            Del,
            Some(16),
            None,
            "  return items.filter(i => i.label.includes(q));",
        ),
        line(Add, None, Some(16), "  return items"),
        line(
            Add,
            None,
            Some(17),
            "    .map(i => ({ item: i, s: score(i.label, q) }))",
        ),
        line(
            Add,
            None,
            Some(18),
            "    .filter(r => r.s > 0).slice(0, limit);",
        ),
        line(Context, Some(17), Some(19), "}"),
    ];
    let lines2 = vec![
        line(Context, Some(41), Some(43), "export const DEFAULTS = {"),
        line(Del, Some(42), None, "  threshold: 0.2,"),
        line(Add, None, Some(44), "  threshold: 0.35,"),
        line(Add, None, Some(45), "  boostRecent: true,"),
        line(Context, Some(43), Some(46), "};"),
    ];
    vec![
        Hunk {
            h: format!("@@ -12,7 +12,9 @@ export function {fname}"),
            lines: lines1,
        },
        Hunk {
            h: "@@ -41,5 +43,6 @@ export const DEFAULTS".to_owned(),
            lines: lines2,
        },
    ]
}

/// Keywords the minimal syntax colouring knows (TS `KEYWORDS`).
const KEYWORDS: [&str; 13] = [
    "import", "export", "const", "function", "return", "from", "type", "if", "let", "describe",
    "it", "expect", "default",
];

/// Colour of keywords (a theme token, as TS wrote it).
pub const KW_COLOR: &str = "var(--kw)";
/// Colour of single-quoted strings.
pub const STR_COLOR: &str = "var(--str)";
/// Colour of line comments.
pub const COMMENT_COLOR: &str = "var(--faint)";
/// Colour of plain diff text.
pub const TEXT_COLOR: &str = "var(--text)";
/// Background of a segment without highlight.
pub const NO_BG: &str = "transparent";

/// Length in bytes of the token starting at `rest` (a keyword, a string or a comment), if any.
fn token_at(rest: &str, prev_is_word: bool) -> Option<usize> {
    let c = rest.chars().next()?;
    if is_word_char(c) {
        if prev_is_word {
            return None;
        }
        let end = rest
            .find(|ch: char| !is_word_char(ch))
            .unwrap_or(rest.len());
        let word = rest.get(..end)?;
        return KEYWORDS.contains(&word).then_some(end);
    }
    if c == '\'' {
        return rest.get(1..)?.find('\'').map(|j| j + 2);
    }
    if rest.starts_with("//") && !rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return Some(rest.len());
    }
    None
}

fn colour_of(t: &str, base: &'static str) -> &'static str {
    if t.starts_with('\'') {
        STR_COLOR
    } else if t.starts_with("//") {
        COMMENT_COLOR
    } else if KEYWORDS.contains(&t) {
        KW_COLOR
    } else {
        base
    }
}

/// Minimal syntax colouring: keywords, single-quoted strings and line comments (TS `tokens`).
/// Plain text gets `base`; every segment has a transparent background.
pub fn tokens(text: &str, base: &'static str) -> Vec<Segment> {
    let mut pieces: Vec<&str> = Vec::new();
    let mut plain_start = 0;
    let mut i = 0;
    let mut prev_is_word = false;
    while let Some(rest) = text.get(i..) {
        let Some(c) = rest.chars().next() else {
            break;
        };
        if let Some(len) = token_at(rest, prev_is_word) {
            if let Some(plain) = text.get(plain_start..i) {
                pieces.push(plain);
            }
            if let Some(tok) = text.get(i..i + len) {
                pieces.push(tok);
                prev_is_word = tok.chars().last().is_some_and(is_word_char);
            }
            i += len;
            plain_start = i;
        } else {
            prev_is_word = is_word_char(c);
            i += c.len_utf8();
        }
    }
    if let Some(plain) = text.get(plain_start..) {
        pieces.push(plain);
    }
    pieces
        .into_iter()
        .filter(|t| !t.is_empty())
        .map(|t| Segment {
            t: t.to_owned(),
            c: colour_of(t, base),
            bg: NO_BG,
        })
        .collect()
}

/// `text[a..b]` by byte offsets, clamped (JavaScript `slice` semantics); empty when the range
/// is not on character boundaries.
fn slice(text: &str, a: usize, b: usize) -> &str {
    let a = a.min(text.len());
    let b = b.clamp(a, text.len());
    text.get(a..b).unwrap_or("")
}

/// Coloured segments for a line, with an optional highlighted byte range (word-level diff) on
/// `hl_bg` (TS `segments`).
pub fn segments(
    text: &str,
    hl_start: Option<usize>,
    hl_end: Option<usize>,
    hl_bg: &'static str,
) -> Vec<Segment> {
    let (Some(start), Some(end)) = (hl_start, hl_end) else {
        return tokens(text, TEXT_COLOR);
    };
    let a = slice(text, 0, start);
    let b = slice(text, start, end);
    let c = slice(text, end, text.len());
    let mut out = tokens(a, TEXT_COLOR);
    out.push(Segment {
        t: b.to_owned(),
        c: TEXT_COLOR,
        bg: hl_bg,
    });
    out.extend(tokens(c, TEXT_COLOR));
    out.retain(|s| !s.t.is_empty());
    out
}

/// A byte range `[start, end)` of a line.
pub type Range = (usize, usize);

/// The changed range of two lines: the common prefix and suffix trimmed (TS `wordDiff`).
/// Ranges are byte offsets on character boundaries (TS: UTF-16 offsets; the same for ASCII).
pub fn word_diff(a: &str, b: &str) -> (Range, Range) {
    let ac: Vec<(usize, char)> = a.char_indices().collect();
    let bc: Vec<(usize, char)> = b.char_indices().collect();
    let mut p = 0;
    while p < ac.len() && p < bc.len() && ac[p].1 == bc[p].1 {
        p += 1;
    }
    let mut s = 0;
    while s < ac.len() - p && s < bc.len() - p && ac[ac.len() - 1 - s].1 == bc[bc.len() - 1 - s].1 {
        s += 1;
    }
    let offset = |chars: &[(usize, char)], text: &str, k: usize| {
        chars.get(k).map_or(text.len(), |(o, _)| *o)
    };
    (
        (offset(&ac, a, p), offset(&ac, a, ac.len() - s)),
        (offset(&bc, b, p), offset(&bc, b, bc.len() - s)),
    )
}

/// The conflicted file of the scripted rebase, `src/diff/eol.ts` (TS `MERGE`).
pub fn merge_blocks() -> Vec<MergeBlock> {
    vec![
        MergeBlock::Context {
            ctx: owned(&["import { readConfig } from '../git/config';", ""]),
        },
        MergeBlock::Conflict {
            id: ConflictId::H1,
            base: owned(&[
                "export function normalizeEol(text: string) {",
                r"  return text.replace(/\r\n/g, '\n');",
                "}",
            ]),
            cur: owned(&[
                "export function normalizeEol(text: string): string {",
                r"  return text.replace(/\r\n/g, '\n');",
                "}",
            ]),
            inc: owned(&[
                "export function normalizeEol(text: string, mode: EolMode = 'lf'): string {",
                "  if (mode === 'preserve') return text;",
                r"  return text.replace(/\r\n?/g, '\n');",
                "}",
            ]),
        },
        MergeBlock::Context { ctx: owned(&[""]) },
        MergeBlock::Conflict {
            id: ConflictId::H2,
            base: owned(&["const DEFAULT_TAB = 4;"]),
            cur: owned(&["const DEFAULT_TAB = 4;", "const MAX_LINE = 20_000;"]),
            inc: owned(&[
                "const DEFAULT_TAB = 2;",
                "export type EolMode = 'lf' | 'crlf' | 'preserve';",
            ]),
        },
        MergeBlock::Context {
            ctx: owned(&[
                "",
                "export function splitLines(text: string) {",
                r"  return normalizeEol(text).split('\n');",
                "}",
            ]),
        },
    ]
}

/// The conflicted path of the scripted rebase.
pub const MERGE_PATH: &str = "src/diff/eol.ts";

fn wip_file(p: &str, s: FileStatus, st: StageState) -> WipFile {
    WipFile {
        p: p.to_owned(),
        s,
        st,
    }
}

/// The demo's working-copy files (TS `WIP0`).
pub fn wip0() -> Vec<WipFile> {
    use FileStatus::{Added, Deleted, Modified};
    use StageState::{Partial, Staged, Unstaged};
    vec![
        wip_file("src/palette/rank.ts", Modified, Partial),
        wip_file("src/palette/Palette.tsx", Modified, Unstaged),
        wip_file("src/graph/lanes.ts", Modified, Unstaged),
        wip_file("package.json", Modified, Staged),
        wip_file("src/palette/fuzzy.test.ts", Added, Unstaged),
        wip_file("src/legacy/oldPalette.ts", Deleted, Unstaged),
    ]
}

/// The added and deleted lines of the demo diff of `path` ([`diff_for`]).
fn demo_counts(path: &str, status: FileStatus) -> (u32, u32) {
    diff_for(path, status)
        .iter()
        .flat_map(|h| h.lines.iter())
        .fold((0, 0), |(add, del), l| match l.kind {
            LineKind::Add => (add + 1, del),
            LineKind::Del => (add, del + 1),
            LineKind::Context => (add, del),
        })
}

/// A demo file with the line counts of its demo diff.
fn demo_stat(path: &str, status: FileStatus) -> FileStat {
    let (add, del) = demo_counts(path, status);
    FileStat::new(path, status, add, del)
}

/// The changed files of demo commit `c` with the line counts of their demo diffs (Rust
/// addition: the changed-files tree).
pub fn stats_for(c: &Commit) -> Arc<[FileStat]> {
    files_for(c)
        .iter()
        .map(|f| demo_stat(&f.p, f.s))
        .collect::<Vec<_>>()
        .into()
}

/// The demo working copy's staged (`staged`) or unstaged files with the line counts of their
/// demo diffs; a partly staged file is on both sides.
pub fn wip_stats(wip: &[WipFile], staged: bool) -> Arc<[FileStat]> {
    wip.iter()
        .filter(|f| match f.st {
            StageState::Partial => true,
            StageState::Staged => staged,
            StageState::Unstaged => !staged,
        })
        .map(|f| demo_stat(&f.p, f.s))
        .collect::<Vec<_>>()
        .into()
}

/// The demo repository's layers (it is an Electron app, not this workspace): what the
/// composition bar splits its changes by.
pub fn layer_map() -> LayerMap {
    let spec: Vec<(String, Vec<String>)> = [
        (
            "UI",
            &[
                "src/ui/**",
                "src/graph/**",
                "src/list/**",
                "src/palette/**",
                "src/main/**",
            ][..],
        ),
        (
            "Core",
            &[
                "src/diff/**",
                "src/staging/**",
                "src/git/**",
                "src/legacy/**",
                "src/version.ts",
            ][..],
        ),
        ("Adapters", &["src/auth/**"][..]),
        ("Tooling", &["package.json", "electron-builder.yml"][..]),
        ("Docs", &["**/*.md"][..]),
    ]
    .iter()
    .map(|(name, patterns)| {
        (
            (*name).to_owned(),
            patterns.iter().map(|p| (*p).to_owned()).collect(),
        )
    })
    .collect();
    LayerMap::from_spec(&spec).unwrap_or_default()
}

/// The demo's stashes (TS `STASH0`).
pub fn stash0() -> Vec<Stash> {
    vec![
        Stash {
            base: "c22".to_owned(),
            msg: "WIP on develop: palette experiments".to_owned(),
            files: vec![wip_file(
                "src/palette/theme.ts",
                FileStatus::Modified,
                StageState::Unstaged,
            )],
        },
        Stash {
            base: "c17".to_owned(),
            msg: "temp: debug logging".to_owned(),
            files: vec![wip_file(
                "src/main/log.ts",
                FileStatus::Modified,
                StageState::Unstaged,
            )],
        },
        Stash {
            base: "c14".to_owned(),
            msg: "On oauth-login: scopes draft".to_owned(),
            files: vec![wip_file(
                "src/auth/scopes.ts",
                FileStatus::Added,
                StageState::Unstaged,
            )],
        },
    ]
}

/// Pull request #42 of the demo (TS `PR42`).
pub fn pr42() -> PullRequest {
    let reviewer = |a: &str, s: &str, c: &str| Reviewer {
        a: a.to_owned(),
        s: s.to_owned(),
        c: c.to_owned(),
    };
    let check = |n: &str, ok: bool, d: &str| Check {
        n: n.to_owned(),
        ok,
        d: d.to_owned(),
    };
    let comment = |a: &str, t: &str, b: &str| PrComment {
        a: a.to_owned(),
        t: t.to_owned(),
        b: b.to_owned(),
    };
    PullRequest {
        n: 42,
        title: "Add OAuth login for GitHub and GitLab".to_owned(),
        lane: lane::OAUTH,
        target: "develop".to_owned(),
        author: "AR".to_owned(),
        state: "Open".to_owned(),
        reviewers: vec![
            reviewer("KM", "Approved", "var(--add)"),
            reviewer("LF", "Changes requested", "var(--warn)"),
        ],
        checks: vec![
            check("build · ubuntu / macos / windows", true, "2m 41s"),
            check("test · unit", false, "3 failed in auth/keychain.spec.ts"),
            check("lint", true, "18s"),
        ],
        comments: vec![
            comment(
                "LF",
                "2 days ago",
                "Can we fall back to a token prompt when the browser flow is blocked by a proxy?",
            ),
            comment(
                "AR",
                "2 days ago",
                "Yes — added a \"Use a token instead\" link on the device-code screen.",
            ),
            comment(
                "KM",
                "yesterday",
                "Looks good to me. The keychain test is flaky on Linux CI, not a regression.",
            ),
        ],
        files: 12,
        adds: 418,
        dels: 37,
    }
}

/// Fixed sizes of some demo commits: lines added, deleted (TS `CHURN`).
fn fixed_churn(id: &str) -> Option<(u64, u64)> {
    Some(match id {
        "c0" => (2400, 0),
        "c1" => (860, 40),
        "c24" => (1900, 1650),
        "c8" => (520, 90),
        "c17" => (640, 120),
        "c4" => (380, 210),
        "c7" => (290, 12),
        "c9" => (340, 20),
        "c22" => (96, 41),
        "c26" => (48, 22),
        _ => return None,
    })
}

/// Lines added and deleted and files touched by a commit (TS `churn`): the loaded size of a
/// real commit, zero for merges and for real commits still loading, else the demo's fixed or
/// deterministic sizes. `loaded` is the size loaded for it beside the history
/// ([`AppState::loaded_churn`](crate::AppState::loaded_churn)); the commit's own size wins.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "TS number arithmetic on small non-negative values"
)]
pub fn churn(c: &Commit, loaded: Option<Churn>) -> Churn {
    if let Some(ch) = c.churn.or(loaded) {
        return ch;
    }
    if c.parents.len() > 1 || is_object_id(&c.id) {
        return Churn::default();
    }
    let fl = files_for(c).len() as u64;
    if let Some((add, del)) = fixed_churn(&c.id) {
        return Churn {
            add,
            del,
            files: fl,
        };
    }
    if c.files.is_some() {
        return Churn {
            add: fl * 38,
            del: fl * 11,
            files: fl,
        };
    }
    let x = hash(&format!("{}c", c.id));
    let a = js_round((f64::from(x % 1000) / 1000.0).powf(2.2) * 600.0) as u64 + 6;
    let del = js_round((a as f64 * f64::from((x >> 10) % 60)) / 100.0) as u64;
    Churn {
        add: a,
        del,
        files: fl,
    }
}

/// A recent repository of the demo's start screen (TS `RecentRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecentRepo {
    /// Name.
    pub name: String,
    /// Path.
    pub path: String,
    /// Checked-out branch.
    pub branch: String,
    /// When it was last opened.
    pub when: String,
    /// Pinned as a favourite.
    pub favourite: bool,
}

/// The demo's recent repositories (TS `RECENT_REPOS`).
pub fn recent_repos() -> Vec<RecentRepo> {
    let repo = |name: &str, path: &str, branch: &str, when: &str, favourite: bool| RecentRepo {
        name: name.to_owned(),
        path: path.to_owned(),
        branch: branch.to_owned(),
        when: when.to_owned(),
        favourite,
    };
    vec![
        repo(
            "gitaverse-demo",
            "~/code/gitaverse-demo",
            "develop",
            "just now",
            true,
        ),
        repo("linux", "~/src/linux", "master", "2 days ago", true),
        repo(
            "electron-shell",
            "~/code/electron-shell",
            "main",
            "last week",
            false,
        ),
        repo("dotfiles", "~/dotfiles", "main", "3 weeks ago", false),
        repo(
            "design-tokens",
            "~/code/design-tokens",
            "main",
            "2 months ago",
            false,
        ),
    ]
}

#[cfg(test)]
mod tests;
