//! The invented repository of the `history-` pictures: a garden planner with thirty lanes. Its
//! newest rows hold every kind of mark a row can have: big and small commits one after the other,
//! tags, remote marks, merges with folded work next to each other, stashes, pull requests, a
//! conflict, and HEAD with working changes. Three smaller histories stand beside it: fifty
//! branches at once, a single commit and a detached HEAD.

use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::{
    AppState, AppStore, BranchRef, Churn, Commit, FileStatus, Fold, HeadState, Lane, LaneKind,
    LocalBranch, OperationKind, RepoMeta, RepoOperation, Selection, StageState, Stash, WipFile,
};
use gitaverse_ui_repo::layout::tell_apart;

/// The lanes that others start from.
pub(crate) const MAIN: usize = 0;
/// Merges with folded work side by side, and the branches' start.
pub(crate) const DEVELOP: usize = 1;
/// The checked-out branch.
pub(crate) const HEAD: usize = 2;
/// A lane whose newest commit is further down, is big and has a stash.
pub(crate) const BIG: usize = 14;
/// The lane two merged branches share.
const MERGED: usize = 29;

/// Commits of the older history, before the scripted newest ones.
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

/// The branches: name, colour, remote.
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

/// The keys of the demo's authors.
const AUTHORS: [&str; 5] = ["LF", "OH", "PN", "KM", "AR"];

/// What the commits of each lane say, in turn.
const SUMMARIES: [&[&str]; 30] = [
    &[
        "Release the week's work",
        "Correct two names in the credits",
    ],
    &[
        "Read the settings from one file",
        "Update the plant list",
        "Use one date format everywhere",
        "Drop the old import screen",
    ],
    &[
        "Index plant names in the background",
        "Rank exact names above partial matches",
        "Search in the notes of a bed too",
    ],
    &[
        "Add an empty calendar page",
        "Draw the calendar one week at a time",
        "Show harvest windows by climate zone and by the phase of the moon",
    ],
    &[
        "Read the sensors every ten minutes",
        "Smooth out noisy moisture readings",
    ],
    &[
        "Open the vents when it gets too warm",
        "Close the vents when it rains",
    ],
    &[
        "Open the valves one at a time",
        "Pause watering when rain is forecast",
    ],
    &[
        "Print a passport for every plant",
        "Add the grower's address",
    ],
    &[
        "Shrink photos before the upload",
        "Keep the date and place of a photo",
    ],
    &[
        "Send frost alerts before sunset",
        "Take the time zone from the garden",
    ],
    &["Remove beds that were added twice"],
    &[
        "Make the harvest report four times faster",
        "Read the plots in one query",
    ],
    &[
        "Fit long names on a small label",
        "Wait for the printer to wake up",
    ],
    &["Update the test tools", "Update the web framework"],
    &[
        "Move the plots into a table of their own",
        "Split the first migration in two",
    ],
    &[
        "Explain how to plan the first bed",
        "Add pictures to the first steps",
    ],
    &[
        "Describe when to prune roses",
        "Correct the pruning dates of apple trees",
    ],
    &["Prepare 2.3", "Raise the version number"],
    &["Prepare 2.4", "List what changed since 2.3"],
    &[
        "Keep the map of the garden offline",
        "Try smaller map tiles",
    ],
    &[
        "Record a voice note in a bed",
        "Turn a voice note into text",
    ],
    &[
        "Suggest good neighbours for tomatoes",
        "Score pairs of plants",
    ],
    &["Simulate a week of rain", "Make the storms repeatable"],
    &["Weigh the compost"],
    &["Offer seeds to a neighbour", "List the seeds on offer"],
    &["Translate the calendar into Spanish"],
    &["Translate the start page into Portuguese"],
    &["Accept a semicolon in a CSV file"],
    &[
        "Sync orders with the garden centre",
        "Try again when the centre is closed",
    ],
    &[
        "Count the tools in the shed",
        "Read the rain gauge every hour",
    ],
];

/// One step of the script of the newest commits.
enum Step {
    /// A commit on a lane: lines added and removed.
    Commit(usize, u64, u64),
    /// A merge into a lane: the branch its message names, and how many commits it folds.
    Fold(usize, &'static str, usize),
    /// A merge of one lane into another, drawn with its line.
    Merge(usize, usize),
    /// A tag on the commit before.
    Tag(&'static str),
    /// A branch without a lane of its own on the commit before.
    Ref(&'static str),
    /// A stash on the commit before.
    Stash(&'static str),
}

/// The newest commits, oldest first.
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

/// Builds the history.
struct History {
    commits: Vec<Commit>,
    folds: Vec<Fold>,
    stashes: Vec<Stash>,
    refs: Vec<BranchRef>,
    /// Each lane's newest commit.
    tips: Vec<Option<String>>,
}

impl History {
    fn time(seq: usize) -> i64 {
        DEMO_NOW - i64::try_from(OLDER + 45 - seq).unwrap() * STEP_MS
    }

    fn push(&mut self, lane: usize, msg: String, extra: Vec<String>, churn: Option<Churn>) {
        let seq = self.commits.len();
        // A branch starts from the newest commit of develop, or of main before that.
        let parent = self.tips[lane]
            .clone()
            .or_else(|| self.tips[DEVELOP].clone())
            .or_else(|| self.tips[MAIN].clone());
        let id = format!("r{seq}");
        self.commits.push(Commit {
            id: id.clone(),
            lane,
            parents: parent.into_iter().chain(extra).collect(),
            msg,
            author: AUTHORS[(lane * 2 + seq / 4) % AUTHORS.len()].to_owned(),
            seq: u32::try_from(seq).unwrap(),
            ts: Self::time(seq),
            churn,
            ..Commit::default()
        });
        self.tips[lane] = Some(id);
    }

    fn step(&mut self, step: &Step) {
        match *step {
            Step::Commit(lane, add, del) => {
                let files = 1 + add / 150;
                let done = self.commits.iter().filter(|c| c.lane == lane).count();
                let msg = SUMMARIES[lane][done % SUMMARIES[lane].len()].to_owned();
                self.push(lane, msg, Vec::new(), Some(Churn { add, del, files }));
            }
            Step::Fold(lane, name, n) => {
                let seq = self.commits.len();
                let folded: Vec<Commit> = (0..n)
                    .map(|k| Commit {
                        id: format!("f{seq}-{k}"),
                        lane,
                        msg: format!("Step {} of {name}", n - k),
                        author: "OH".to_owned(),
                        seq: u32::try_from(seq).unwrap(),
                        ts: Self::time(seq) - 1_000,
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
                    merge: format!("r{seq}"),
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

/// The name of a lane.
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

/// The whole history: the older part follows a fixed pattern, the newest commits the script.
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

/// The lanes of the graph over `tips`.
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
            // The remote's mark, where it stands on a commit of the lane.
            let behind_tip = match *remote {
                Tracks(0, 0) | Only => Some(0),
                Tracks(1, 0) => Some(1),
                _ => None,
            };
            let remote = behind_tip.and_then(|back| {
                let mut own = h.commits.iter().rev().filter(|c| c.lane == k);
                own.nth(back).map(|c| c.id.clone())
            });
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
    tell_apart(&mut lanes, &h.commits);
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
/// mark a commit can have.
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

/// The newest commit of lane `lane` (`back` commits before it).
pub(crate) fn commit_on(s: &AppState, lane: usize, back: usize) -> String {
    s.commits
        .iter()
        .filter(|c| c.lane == lane)
        .rev()
        .nth(back)
        .unwrap_or_else(|| panic!("no commit {back} on lane {lane}"))
        .id
        .clone()
}

/// The nouns that name [`fifty_branches`] with [`KINDS`].
const THINGS: [&str; 10] = [
    "seed-trays",
    "bean-poles",
    "tool-loans",
    "rain-barrels",
    "bee-hotel",
    "path-lights",
    "herb-spiral",
    "cold-frames",
    "mulch-calculator",
    "visitor-days",
];
const KINDS: [&str; 5] = ["feature", "fix", "chore", "spike", "docs"];

/// Puts a history into the tab in which 32 local and 18 remote branches are open at once.
pub(crate) fn fifty_branches(store: &AppStore) {
    const LANES: usize = 50;
    const LOCAL: usize = 32;
    let name = |lane: usize| match lane {
        0 => "main".to_owned(),
        1 => "develop".to_owned(),
        _ => {
            let name = format!("{}/{}", KINDS[lane % 5], THINGS[lane / 5]);
            if lane < LOCAL {
                name
            } else {
                format!("origin/{name}")
            }
        }
    };
    let mut commits: Vec<Commit> = Vec::new();
    let mut tips: Vec<Option<String>> = vec![None; LANES];
    // Every branch starts from an old commit and is worked on until today.
    for k in 0..4 * LANES {
        let lane = if k < 4 {
            k % 2
        } else {
            (k * 7 + k / LANES) % LANES
        };
        let parent = tips[lane].clone().or_else(|| tips[k % 2].clone());
        let id = format!("b{k}");
        commits.push(Commit {
            id: id.clone(),
            lane,
            parents: parent.into_iter().collect(),
            msg: SUMMARIES[(lane + k / LANES) % 30][0].to_owned(),
            author: AUTHORS[(lane + k / 9) % AUTHORS.len()].to_owned(),
            seq: u32::try_from(k).unwrap(),
            ts: DEMO_NOW - i64::try_from(4 * LANES - k).unwrap() * STEP_MS / 4,
            churn: Some(Churn {
                add: 8 + 61 * (k as u64 * 7 % 23),
                del: 3 * (k as u64 % 31),
                files: 1 + k as u64 % 5,
            }),
            ..Commit::default()
        });
        tips[lane] = Some(id);
    }
    let mut lanes: Vec<Lane> = (0..LANES)
        .map(|lane| {
            let local = lane < LOCAL;
            Lane {
                name: name(lane),
                color: BRANCHES[lane % BRANCHES.len()].1.to_owned(),
                up: (local && lane % 3 > 0).then(|| format!("origin/{}", name(lane))),
                ahead: u32::try_from(if local { lane % 4 } else { 0 }).unwrap(),
                behind: u32::try_from(if local { lane % 3 } else { 0 }).unwrap(),
                kind: Some(if local {
                    LaneKind::Local
                } else {
                    LaneKind::Remote
                }),
                ..Lane::default()
            }
        })
        .collect();
    tell_apart(&mut lanes, &commits);
    store.update(|s: &mut AppState| {
        s.lanes = lanes.into();
        s.commits = commits.into();
        s.folds = Vec::new().into();
        s.stashes = Vec::new();
        s.refs = Vec::new();
        s.head = 12;
        s.sel = Selection::Wip;
        true
    });
}

/// Puts a repository into the tab that has just had its first commit.
pub(crate) fn one_commit(store: &AppStore) {
    let up = LocalBranch {
        name: "main".to_owned(),
        at: "r0".to_owned(),
        current: true,
        upstream: None,
        ahead: 1,
        behind: 0,
        lane: Some(0),
    };
    store.update(|s: &mut AppState| {
        "herb-garden".clone_into(&mut s.tabs[0].name);
        s.repo = Some(RepoMeta {
            path: "/tmp/herb-garden".to_owned(),
            name: "herb-garden".to_owned(),
            head_name: "main".to_owned(),
            head_state: HeadState::Branch,
            branches: vec![up],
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
        });
        s.lanes = vec![Lane {
            name: "main".to_owned(),
            color: BRANCHES[MAIN].1.to_owned(),
            kind: Some(LaneKind::Local),
            ahead: 1,
            ..Lane::default()
        }]
        .into();
        s.commits = vec![Commit {
            id: "r0".to_owned(),
            msg: "Plan the first bed".to_owned(),
            author: "AR".to_owned(),
            ts: DEMO_NOW - 2 * 3_600_000,
            churn: Some(Churn {
                add: 48,
                del: 0,
                files: 3,
            }),
            ..Commit::default()
        }]
        .into();
        s.folds = Vec::new().into();
        s.stashes = Vec::new();
        s.refs = Vec::new();
        s.wip = Vec::new();
        s.head = 0;
        s.sel = Selection::Commit("r0".to_owned());
        true
    });
}

/// Moves HEAD off its branch, onto a commit of develop that no branch ends at.
pub(crate) fn detach_head(store: &AppStore) {
    store.update(|s: &mut AppState| {
        let at = commit_on(s, DEVELOP, 1);
        let mut lanes = s.lanes.to_vec();
        lanes.push(Lane {
            name: format!("HEAD ({at})"),
            color: "#8FB8FF".to_owned(),
            kind: Some(LaneKind::Detached),
            ..Lane::default()
        });
        let detached = lanes.len() - 1;
        let mut commits = s.commits.to_vec();
        for c in commits.iter_mut().filter(|c| c.id == at) {
            c.lane = detached;
        }
        s.lanes = lanes.into();
        s.commits = commits.into();
        s.head = detached;
        s.sel = Selection::Wip;
        true
    });
}
