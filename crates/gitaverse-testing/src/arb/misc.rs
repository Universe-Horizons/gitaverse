//! Strategies for chunkings, model-based command sequences and watcher event streams (port of
//! `arb/misc.ts`).

use std::collections::BTreeMap;

use proptest::prelude::*;

use super::paths::arb_repo_relative_path;

/// Random chunkings of `bytes` (empty chunks included); chunks concatenate back to `bytes`.
pub fn arb_chunking(bytes: Vec<u8>) -> BoxedStrategy<Vec<Vec<u8>>> {
    let len = bytes.len();
    prop::collection::vec(0..=len, 0..(len + 2).min(64))
        .prop_map(move |mut points| {
            points.sort_unstable();
            let mut out = Vec::with_capacity(points.len() + 1);
            let mut prev = 0;
            for p in points {
                out.push(bytes[prev..p].to_vec());
                prev = p;
            }
            out.push(bytes[prev..].to_vec());
            out
        })
        .boxed()
}

/// Reset modes of [`ModelCommand::Reset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelResetMode {
    /// `--soft`.
    Soft,
    /// `--mixed`.
    Mixed,
    /// `--hard`.
    Hard,
}

/// An abstract repository command for model-based undo/redo properties. Names come from small
/// pools so commands interact (checkout of a created branch, deletion of a checked-out one...);
/// the test maps each to an API command and skips the ones its model rejects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelCommand {
    /// Commit `files` (`None` deletes) with `message`.
    Commit {
        /// Message.
        message: String,
        /// File changes.
        files: BTreeMap<String, Option<String>>,
    },
    /// Create branch `name`.
    BranchCreate {
        /// Branch.
        name: String,
    },
    /// Delete branch `name`.
    BranchDelete {
        /// Branch.
        name: String,
    },
    /// Check out `target`.
    Checkout {
        /// Branch.
        target: String,
    },
    /// Create tag `name`.
    TagCreate {
        /// Tag.
        name: String,
        /// Annotated.
        annotated: bool,
    },
    /// Delete tag `name`.
    TagDelete {
        /// Tag.
        name: String,
    },
    /// Stash `files`.
    StashPush {
        /// File contents.
        files: BTreeMap<String, String>,
    },
    /// Pop the newest stash.
    StashPop,
    /// Reset `steps` commits back.
    Reset {
        /// Mode.
        mode: ModelResetMode,
        /// 1 or 2.
        steps: u8,
    },
    /// Stage `files` (`None` deletes).
    Stage {
        /// File changes.
        files: BTreeMap<String, Option<String>>,
    },
    /// Undo.
    Undo,
    /// Redo.
    Redo,
}

impl ModelCommand {
    /// The TypeScript `type` (`commit`, `branch.create`, ...).
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Commit { .. } => "commit",
            Self::BranchCreate { .. } => "branch.create",
            Self::BranchDelete { .. } => "branch.delete",
            Self::Checkout { .. } => "checkout",
            Self::TagCreate { .. } => "tag.create",
            Self::TagDelete { .. } => "tag.delete",
            Self::StashPush { .. } => "stash.push",
            Self::StashPop => "stash.pop",
            Self::Reset { .. } => "reset",
            Self::Stage { .. } => "stage",
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

const BRANCH_POOL: &[&str] = &["main", "feature", "topic/a", "release"];
const TAG_POOL: &[&str] = &["v1", "v2", "rc"];
const FILE_POOL: &[&str] = &[
    "README.md",
    "src/a.ts",
    "src/b.ts",
    "docs/guide.md",
    "with space.txt",
];

fn arb_text(min: usize, max: usize) -> BoxedStrategy<String> {
    prop::collection::vec(any::<char>(), min..=max)
        .prop_map(|cs| cs.into_iter().collect())
        .boxed()
}

fn arb_name(pool: &'static [&'static str]) -> BoxedStrategy<String> {
    prop::sample::select(pool).prop_map(str::to_owned).boxed()
}

fn arb_file_changes() -> BoxedStrategy<BTreeMap<String, Option<String>>> {
    prop::collection::btree_map(
        arb_name(FILE_POOL),
        prop::option::weighted(0.75, arb_text(0, 12)),
        1..=3,
    )
    .boxed()
}

/// One [`ModelCommand`].
pub fn arb_model_command() -> BoxedStrategy<ModelCommand> {
    prop_oneof![
        4 => (arb_text(1, 20), arb_file_changes())
            .prop_map(|(message, files)| ModelCommand::Commit { message, files }),
        2 => arb_name(BRANCH_POOL).prop_map(|name| ModelCommand::BranchCreate { name }),
        1 => arb_name(BRANCH_POOL).prop_map(|name| ModelCommand::BranchDelete { name }),
        2 => arb_name(BRANCH_POOL).prop_map(|target| ModelCommand::Checkout { target }),
        1 => (arb_name(TAG_POOL), any::<bool>())
            .prop_map(|(name, annotated)| ModelCommand::TagCreate { name, annotated }),
        1 => arb_name(TAG_POOL).prop_map(|name| ModelCommand::TagDelete { name }),
        1 => prop::collection::btree_map(arb_name(FILE_POOL), arb_text(0, 12), 1..=2)
            .prop_map(|files| ModelCommand::StashPush { files }),
        1 => Just(ModelCommand::StashPop),
        1 => (
            prop::sample::select(vec![ModelResetMode::Soft, ModelResetMode::Mixed, ModelResetMode::Hard]),
            1..=2u8,
        )
            .prop_map(|(mode, steps)| ModelCommand::Reset { mode, steps }),
        2 => arb_file_changes().prop_map(|files| ModelCommand::Stage { files }),
        3 => Just(ModelCommand::Undo),
        2 => Just(ModelCommand::Redo),
    ]
    .boxed()
}

/// Sequences of up to `max_len` commands (TS default 20).
pub fn arb_command_sequence(max_len: usize) -> BoxedStrategy<Vec<ModelCommand>> {
    prop::collection::vec(arb_model_command(), 0..=max_len).boxed()
}

/// The watch a [`WatcherEvent`] targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WatcherTarget {
    /// The git directory.
    GitDir,
    /// The worktree.
    Worktree,
}

/// One batch a watcher delivers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherEvent {
    /// Which watch.
    pub target: WatcherTarget,
    /// Native absolute paths under the corresponding root.
    pub paths: Vec<String>,
    /// Events were dropped.
    pub overflow: bool,
}

const GIT_DIR_PATHS: &[&str] = &[
    "HEAD",
    "index",
    "index.lock",
    "ORIG_HEAD",
    "FETCH_HEAD",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "packed-refs",
    "config",
    "refs/heads/main",
    "refs/heads/main.lock",
    "refs/heads/feature/x",
    "refs/tags/v1",
    "refs/remotes/origin/main",
    "refs/stash",
    "logs/HEAD",
    "logs/refs/heads/main",
    "objects/ab/cdef0123456789",
    "objects/pack/pack-1.pack",
    "rebase-merge/done",
    "sequencer/todo",
    "worktrees/wt-1/HEAD",
    "gitaverse/journal",
];

/// Options of [`arb_watcher_events`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherEventsOptions {
    /// Git directory (default `/repo/.git`).
    pub git_dir: String,
    /// Worktree root (default `/repo`).
    pub worktree: String,
    /// At most this many batches (default 15).
    pub max_events: usize,
}

impl Default for WatcherEventsOptions {
    fn default() -> Self {
        Self {
            git_dir: "/repo/.git".to_owned(),
            worktree: "/repo".to_owned(),
            max_events: 15,
        }
    }
}

/// Sequences of watcher batches mixing git-dir paths (HEAD, index and locks, refs, logs,
/// objects, operation state), worktree paths (any characters) and overflow batches.
pub fn arb_watcher_events(o: &WatcherEventsOptions) -> BoxedStrategy<Vec<WatcherEvent>> {
    let git_dir = o.git_dir.trim_end_matches(['\\', '/']).to_owned();
    let worktree = o.worktree.trim_end_matches(['\\', '/']).to_owned();
    let sep = if git_dir.contains('\\') { '\\' } else { '/' };
    let join = move |root: &str, rel: &str| {
        let rel = if sep == '\\' {
            rel.replace('/', "\\")
        } else {
            rel.to_owned()
        };
        format!("{root}{sep}{rel}")
    };
    let git_batch = {
        prop::collection::vec(prop::sample::select(GIT_DIR_PATHS), 0..=5).prop_map(move |rels| {
            WatcherEvent {
                target: WatcherTarget::GitDir,
                paths: rels.iter().map(|r| join(&git_dir, r)).collect(),
                overflow: false,
            }
        })
    };
    let wt_batch = prop::collection::vec(arb_repo_relative_path(3), 0..=5).prop_map(move |rels| {
        WatcherEvent {
            target: WatcherTarget::Worktree,
            paths: rels.iter().map(|r| join(&worktree, r)).collect(),
            overflow: false,
        }
    });
    let overflow = prop::sample::select(vec![WatcherTarget::GitDir, WatcherTarget::Worktree])
        .prop_map(|target| WatcherEvent {
            target,
            paths: Vec::new(),
            overflow: true,
        });
    prop::collection::vec(
        prop_oneof![5 => git_batch, 4 => wt_batch, 1 => overflow],
        0..=o.max_events,
    )
    .boxed()
}
