//! The invented repository of the `rows-` pictures: a seed catalogue with thirty rows in the
//! graph. Its newest columns hold every kind of mark a row can have: big and small commits side
//! by side, tags, remote marks, merges with folded work next to each other, stashes, pull
//! requests, a conflict, and HEAD with working changes. As in a real repository, every commit
//! has a column of its own.

use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::{
    AppState, AppStore, BranchRef, Churn, Commit, FileStatus, Fold, Lane, LaneKind, Selection,
    StageState, Stash, WipFile,
};

/// The rows that others start from.
const MAIN: usize = 0;
/// Merges with folded work side by side, and the branches' start.
pub(crate) const DEVELOP: usize = 1;
/// The checked-out branch.
const HEAD: usize = 2;
/// A row further down whose newest commit is big and has a stash.
pub(crate) const BIG: usize = 14;
/// The row two merged branches share.
const MERGED: usize = 29;

/// Commits of the older history, before the scripted newest columns.
const OLDER: usize = 150;
/// Milliseconds between two commits: about seven a day.
const STEP_MS: i64 = 3 * 3_600_000 + 1_260_000;

/// How a branch stands to its remote.
enum Remote {
    /// Ahead and behind its upstream.
    Tracks(u32, u32),
    /// Never pushed; commits of its own.
    Local(u32),
    /// Only on the remote.
    Only,
}
use Remote::{Local, Only, Tracks};

/// The branches, top to bottom: name, colour, remote.
const BRANCHES: [(&str, &str, Remote); 29] = [
    ("main", "#56B4E9", Tracks(0, 0)),
    ("develop", "#2BB589", Tracks(4, 0)),
    ("feature/seed-search", "#7FA7FF", Tracks(2, 1)),
    (
        "feature/harvest-calendar-with-moon-phases",
        "#CC79A7",
        Local(6),
    ),
    ("feature/soil-sensors", "#E8743B", Tracks(3, 0)),
    (
        "feature/greenhouse/climate-control",
        "#6FD3C1",
        Tracks(1, 12),
    ),
    (
        "feature/greenhouse/irrigation-schedule",
        "#F29CB5",
        Local(2),
    ),
    ("feature/plant-passport", "#C9D86B", Tracks(0, 7)),
    ("feature/photo-upload", "#B9A6FF", Tracks(5, 0)),
    ("fix/frost-alert-timezone", "#E69F00", Tracks(1, 3)),
    ("fix/duplicate-beds", "#8FB8FF", Local(1)),
    (
        "fix/slow-harvest-report-with-many-plots",
        "#F6B48C",
        Tracks(2, 48),
    ),
    ("fix/label-printer", "#CC79A7", Local(3)),
    ("chore/update-dependencies", "#6FD3C1", Tracks(0, 0)),
    ("chore/split-database-migrations", "#7FA7FF", Local(9)),
    ("docs/getting-started", "#C9D86B", Tracks(1, 0)),
    ("docs/pruning-guide", "#E8743B", Tracks(0, 2)),
    ("release/2.3", "#E69F00", Tracks(0, 0)),
    ("release/2.4", "#B9A6FF", Tracks(1, 0)),
    ("spike/offline-maps", "#F29CB5", Local(4)),
    ("spike/voice-notes", "#8FB8FF", Local(2)),
    (
        "experiment/companion-planting-suggestions",
        "#F6B48C",
        Local(7),
    ),
    ("test/weather-simulator", "#2BB589", Tracks(3, 1)),
    ("origin/feature/compost-tracker", "#E8743B", Only),
    ("origin/feature/seed-exchange", "#C9D86B", Only),
    ("origin/translations/spanish", "#6FD3C1", Only),
    ("origin/translations/portuguese", "#CC79A7", Only),
    ("origin/fix/csv-import", "#7FA7FF", Only),
    ("origin/partner/garden-centre-sync", "#B9A6FF", Only),
];

/// One step of the script of the newest columns.
enum Step {
    /// A commit on a lane: lines added and removed.
    Commit(usize, u64, u64),
    /// A merge into a lane: the branch its message names, and how many commits it folds.
    Fold(usize, &'static str, usize),
    /// A merge of one lane into another, drawn with its line.
    Merge(usize, usize),
    /// A tag on the commit before.
    Tag(&'static str),
    /// A branch without a row of its own on the commit before.
    Ref(&'static str),
    /// A stash on the commit before.
    Stash(&'static str),
}

/// The newest columns, oldest first.
const SCRIPT: &[Step] = &[
    Step::Commit(19, 35, 4),
    Step::Commit(24, 260, 31),
    Step::Commit(28, 12, 2),
    Step::Commit(16, 48, 9),
    Step::Commit(26, 1_340, 1_290),
    Step::Commit(21, 610, 44),
    Step::Commit(17, 22, 8),
    Step::Tag("v2.3.4"),
    Step::Commit(13, 1_120, 980),
    Step::Commit(23, 95, 13),
    Step::Commit(20, 7, 1),
    Step::Commit(14, 4_800, 3_900),
    Step::Stash("WIP: move the plots table"),
    Step::Commit(27, 64, 20),
    Step::Commit(8, 730, 88),
    Step::Commit(12, 8, 8),
    Step::Commit(7, 410, 52),
    Step::Merge(MAIN, 17),
    Step::Tag("v2.4.0-rc.1"),
    Step::Commit(10, 3, 3),
    Step::Commit(22, 180, 16),
    Step::Commit(DEVELOP, 1_900, 240),
    Step::Fold(DEVELOP, "feature/bulk-seed-import", 7),
    Step::Fold(DEVELOP, "fix/bed-overlap", 2),
    Step::Fold(DEVELOP, "chore/node-22", 1),
    Step::Commit(DEVELOP, 24, 6),
    Step::Ref("backup/before-import"),
    Step::Commit(11, 9_400, 6_100),
    Step::Commit(18, 14, 3),
    Step::Commit(3, 2_750, 310),
    Step::Commit(4, 520, 77),
    Step::Commit(9, 31, 12),
    Step::Commit(5, 1_460, 205),
    Step::Commit(MERGED, 66, 5),
    Step::Commit(HEAD, 86, 14),
    Step::Stash("temp: log the ranking"),
    Step::Fold(MAIN, "feature/watering-reminders", 5),
    Step::Tag("v2.4.0"),
    Step::Fold(MAIN, "fix/sowing-dates-in-leap-years", 1),
    Step::Commit(15, 18, 2),
    Step::Commit(6, 3_300, 1_150),
    Step::Commit(HEAD, 1_240, 96),
    Step::Commit(DEVELOP, 8, 8),
];

/// Builds the history, a commit per column.
struct History {
    commits: Vec<Commit>,
    folds: Vec<Fold>,
    stashes: Vec<Stash>,
    refs: Vec<BranchRef>,
    /// Each lane's newest commit.
    tips: Vec<Option<String>>,
}

impl History {
    fn time(col: usize) -> i64 {
        DEMO_NOW - i64::try_from(OLDER + 45 - col).unwrap() * STEP_MS
    }

    fn push(&mut self, lane: usize, msg: String, extra: Vec<String>, churn: Option<Churn>) {
        let col = self.commits.len();
        // A branch starts from the newest commit of develop, or of main before that.
        let parent = self.tips[lane]
            .clone()
            .or_else(|| self.tips[DEVELOP].clone())
            .or_else(|| self.tips[MAIN].clone());
        let id = format!("r{col}");
        self.commits.push(Commit {
            id: id.clone(),
            lane,
            parents: parent.into_iter().chain(extra).collect(),
            msg,
            author: ["LF", "OH", "PN"][col % 3].to_owned(),
            col: u32::try_from(col).unwrap(),
            ts: Self::time(col),
            churn,
            ..Commit::default()
        });
        self.tips[lane] = Some(id);
    }

    fn step(&mut self, step: &Step) {
        match *step {
            Step::Commit(lane, add, del) => {
                let files = 1 + add / 150;
                let msg = format!("Update {}", lane_name(lane));
                self.push(lane, msg, Vec::new(), Some(Churn { add, del, files }));
            }
            Step::Fold(lane, name, n) => {
                let col = self.commits.len();
                let folded: Vec<Commit> = (0..n)
                    .map(|k| Commit {
                        id: format!("f{col}-{k}"),
                        lane,
                        msg: format!("Step {} of {name}", n - k),
                        author: "OH".to_owned(),
                        col: u32::try_from(col).unwrap(),
                        ts: Self::time(col) - 1_000,
                        churn: Some(Churn {
                            add: 40 + 17 * k as u64,
                            del: 6 * k as u64,
                            files: 2,
                        }),
                        ..Commit::default()
                    })
                    .collect();
                let side = folded[0].id.clone();
                self.push(lane, format!("Merge branch '{name}'"), vec![side], None);
                self.folds.push(Fold {
                    merge: format!("r{col}"),
                    name: name.to_owned(),
                    named: true,
                    commits: folded,
                });
            }
            Step::Merge(into, from) => {
                let side = self.tips[from].clone().into_iter().collect();
                self.push(into, format!("Merge {}", lane_name(from)), side, None);
            }
            Step::Tag(tag) => {
                let c = self.commits.last_mut().unwrap();
                c.tags.push(tag.to_owned());
            }
            Step::Ref(name) => self.refs.push(BranchRef {
                name: name.to_owned(),
                at: self.commits.last().unwrap().id.clone(),
            }),
            Step::Stash(msg) => self.stashes.push(Stash {
                base: self.commits.last().unwrap().id.clone(),
                msg: msg.to_owned(),
                files: vec![file("src/garden/plots.ts", StageState::Unstaged)],
            }),
        }
    }
}

/// The name of a row.
fn lane_name(lane: usize) -> &'static str {
    BRANCHES.get(lane).map_or("merged work", |(name, ..)| *name)
}

fn file(path: &str, st: StageState) -> WipFile {
    WipFile {
        p: path.to_owned(),
        s: FileStatus::Modified,
        st,
    }
}

/// The whole history: the older part follows a fixed pattern, the newest columns the script.
fn history() -> History {
    let mut h = History {
        commits: Vec::new(),
        folds: Vec::new(),
        stashes: Vec::new(),
        refs: Vec::new(),
        tips: vec![None; BRANCHES.len() + 1],
    };
    for k in 0..OLDER {
        let step = match k % 10 {
            0 => Step::Fold(MAIN, "fix/spelling-of-plant-names", 1 + k / 10 % 4),
            3 | 7 => Step::Commit(DEVELOP, 20 + 97 * (k as u64 % 13), 3 * (k as u64 % 29)),
            5 => Step::Fold(DEVELOP, "feature/small-improvements", 1 + k / 10 % 3),
            _ => Step::Commit(
                (3 + k * 7) % (BRANCHES.len() + 1),
                5 + 53 * (k as u64 % 17),
                2 * (k as u64 % 23),
            ),
        };
        h.step(&step);
    }
    for step in SCRIPT {
        h.step(step);
    }
    h
}

/// The rows of the graph over `tips`.
fn lanes(h: &History) -> Vec<Lane> {
    let mut lanes: Vec<Lane> = BRANCHES
        .iter()
        .enumerate()
        .map(|(k, (name, color, remote))| {
            let own = |up: bool| up.then(|| format!("origin/{name}"));
            let (kind, up, ahead, behind) = match *remote {
                Tracks(ahead, behind) => (LaneKind::Local, own(true), ahead, behind),
                Local(ahead) => (LaneKind::Local, own(false), ahead, 0),
                Only => (LaneKind::Remote, None, 0, 0),
            };
            // The remote's mark, where it stands on a commit of the row.
            let remote = matches!(*remote, Tracks(0..=1, _) | Only)
                .then(|| h.tips[k].clone())
                .flatten();
            Lane {
                name: (*name).to_owned(),
                color: (*color).to_owned(),
                up,
                remote,
                ahead,
                behind,
                kind: Some(kind),
                ..Lane::default()
            }
        })
        .collect();
    lanes[HEAD].pr = Some(42);
    lanes[4].pr = Some(318);
    lanes[9].conflict = Some("main".to_owned());
    let merged: Vec<&Commit> = h.commits.iter().filter(|c| c.lane == MERGED).collect();
    let names = ["feature/tool-shed", "fix/rain-gauge"];
    lanes.push(Lane {
        name: "feature/tool-shed +1".to_owned(),
        color: "#939CAD".to_owned(),
        kind: Some(LaneKind::Merged),
        note: Some("merged".to_owned()),
        names: names.map(str::to_owned).to_vec(),
        tips: merged
            .iter()
            .rev()
            .take(2)
            .rev()
            .map(|c| c.id.clone())
            .collect(),
        ..Lane::default()
    });
    lanes
}

/// Puts the invented repository into the demo's tab, its working changes selected.
pub(crate) fn show(store: &AppStore) {
    let h = history();
    let lanes = lanes(&h);
    store.update(|s: &mut AppState| {
        "garden-planner".clone_into(&mut s.tabs[0].name);
        s.lanes = lanes.into();
        s.commits = h.commits.into();
        s.folds = h.folds.into();
        s.stashes = h.stashes;
        s.refs = h.refs;
        s.head = HEAD;
        s.sel = Selection::Wip;
        s.wip = vec![
            file("src/search/rank.ts", StageState::Staged),
            file("src/search/index.ts", StageState::Unstaged),
            file("src/search/index.test.ts", StageState::Unstaged),
        ];
        true
    });
}

/// Makes HEAD's newest commit the newest of all, next to the working changes, and gives it every
/// mark that stands above a star.
pub(crate) fn crowd_head(store: &AppStore) {
    store.update(|s: &mut AppState| {
        let mut commits = s.commits.to_vec();
        while commits.last().is_some_and(|c| c.lane != HEAD) {
            commits.pop();
        }
        let newest = commits.last_mut().expect("a commit of HEAD");
        newest.tags.push("v2.4.1".to_owned());
        let id = newest.id.clone();
        s.commits = commits.into();
        let mut lanes = s.lanes.to_vec();
        lanes[HEAD].remote = Some(id.clone());
        s.lanes = lanes.into();
        s.refs.push(BranchRef {
            name: "release/2026.1".to_owned(),
            at: id.clone(),
        });
        for msg in ["WIP: rank by season", "temp: try fuzzy names"] {
            s.stashes.push(Stash {
                base: id.clone(),
                msg: msg.to_owned(),
                files: Vec::new(),
            });
        }
        true
    });
}

/// The newest commit of row `lane` (`back` commits before it).
pub(crate) fn commit_on(s: &AppState, lane: usize, back: usize) -> String {
    s.commits
        .iter()
        .filter(|c| c.lane == lane)
        .rev()
        .nth(back)
        .unwrap_or_else(|| panic!("no commit {back} on row {lane}"))
        .id
        .clone()
}
