//! View-model records of the desktop app: the port of `apps/desktop/src/model/types.ts`.
//!
//! They mirror what the headless core feeds the UI (through `gitaverse-ui-repo`) and what the
//! demo repository (`demo`) builds. Field names are the TS names in snake case
//! (rust-coding-standards.md §15.3), so the TS views and tests can be read side by side; a TS
//! field whose name is a Rust keyword gets a descriptive name, noted on the field.
//!
//! Ported by the wave 6 scaffold, because every view crate reads these records.

use std::collections::BTreeMap;
use std::sync::Arc;

/// A file's change status (TS `FileStatus`: `'A' | 'M' | 'D' | 'R' | 'C'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileStatus {
    /// `A`: added.
    Added,
    /// `M`: modified.
    Modified,
    /// `D`: deleted.
    Deleted,
    /// `R`: renamed.
    Renamed,
    /// `C`: copied.
    Copied,
}

impl FileStatus {
    /// The one-letter TS code (`'A'`, `'M'`, ...), as the views show it.
    pub fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
        }
    }

    /// The status for a TS letter; `None` for any other character.
    pub fn from_letter(letter: char) -> Option<Self> {
        match letter {
            'A' => Some(Self::Added),
            'M' => Some(Self::Modified),
            'D' => Some(Self::Deleted),
            'R' => Some(Self::Renamed),
            'C' => Some(Self::Copied),
            _ => None,
        }
    }
}

/// Where a working-copy file stands (TS `StageState`: `'u' | 's' | 'partial'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StageState {
    /// `u`: unstaged.
    Unstaged,
    /// `s`: staged.
    Staged,
    /// `partial`: some hunks or lines staged.
    Partial,
}

/// The kind of a diff line (TS `LineKind`: `' ' | '+' | '-'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// `' '`: context.
    Context,
    /// `'+'`: added.
    Add,
    /// `'-'`: deleted.
    Del,
}

impl LineKind {
    /// The TS character (`' '`, `'+'`, `'-'`).
    pub fn symbol(self) -> char {
        match self {
            Self::Context => ' ',
            Self::Add => '+',
            Self::Del => '-',
        }
    }
}

/// A changed file of a commit (TS `FileChange`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileChange {
    /// Repository-relative path.
    pub p: String,
    /// Status.
    pub s: FileStatus,
}

/// A changed file with its line counts, as the changed-files tree and the composition bar show
/// it (Rust addition): a commit's file, a staged one or an unstaged one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileStat {
    /// Repository-relative path.
    pub path: Arc<str>,
    /// The source of a rename or copy.
    pub orig_path: Option<Arc<str>>,
    /// Rename or copy similarity, in percent.
    pub similarity: Option<u8>,
    /// Status.
    pub status: FileStatus,
    /// Added lines.
    pub add: u32,
    /// Deleted lines.
    pub del: u32,
    /// A binary file (no line counts).
    pub binary: bool,
    /// Not counted: an untracked file past a size or count cap, or counts not loaded yet. Its
    /// lines are reported as unknown, never guessed.
    pub uncounted: bool,
    /// An untracked file (only on the unstaged side).
    pub untracked: bool,
}

impl FileStat {
    /// A file with counts.
    pub fn new(path: &str, status: FileStatus, add: u32, del: u32) -> Self {
        Self {
            path: Arc::from(path),
            orig_path: None,
            similarity: None,
            status,
            add,
            del,
            binary: false,
            uncounted: false,
            untracked: false,
        }
    }

    /// A file whose counts are not known.
    pub fn uncounted(path: &str, status: FileStatus) -> Self {
        Self {
            uncounted: true,
            ..Self::new(path, status, 0, 0)
        }
    }
}

/// A working-copy file (TS `WipFile`, which extends `FileChange`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WipFile {
    /// Repository-relative path.
    pub p: String,
    /// Status.
    pub s: FileStatus,
    /// Staged, unstaged or partial.
    pub st: StageState,
}

/// A commit author as the views show it (TS `Author`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Author {
    /// Display name.
    pub name: String,
    /// Avatar colour (a CSS colour string, as TS).
    pub color: String,
    /// Two letters for avatars (default: the author key).
    pub initials: Option<String>,
}

/// Lines and files changed (TS `Churn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Churn {
    /// Lines added.
    pub add: u64,
    /// Lines deleted.
    pub del: u64,
    /// Files changed.
    pub files: u64,
}

/// A commit of the Universe graph (TS `Commit`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Commit {
    /// Commit id: a full object id for real repositories, a short demo id otherwise.
    pub id: String,
    /// Index into the lanes.
    pub lane: usize,
    /// Parent ids, first parent first.
    pub parents: Vec<String>,
    /// Summary line.
    pub msg: String,
    /// Author key (into the authors map).
    pub author: String,
    /// Its place in time: the oldest loaded commit is 0.
    pub seq: u32,
    /// Author time, milliseconds since the Unix epoch (TS `ts`).
    pub ts: i64,
    /// Committer time, milliseconds since the Unix epoch, where the core reports it
    /// ([`Commit::committed_at`]).
    pub committed: Option<i64>,
    /// Tag names at this commit.
    pub tags: Vec<String>,
    /// Message body.
    pub body: String,
    /// Co-author keys.
    pub co: Vec<String>,
    /// Changed files, when known.
    pub files: Option<Vec<FileChange>>,
    /// Lines and files changed, when known (real repositories load it in the background).
    pub churn: Option<Churn>,
    /// Real repositories: `Some(true)` when the signature verified as good.
    pub signed: Option<bool>,
}

/// What stands for the summary of a commit without a message.
const NO_MESSAGE: &str = "(no message)";

impl Commit {
    /// Its summary, or words that say that it has none.
    pub fn summary(&self) -> &str {
        if self.has_message() {
            &self.msg
        } else {
            NO_MESSAGE
        }
    }

    /// Whether it has a summary (`git commit --allow-empty-message` makes one without).
    pub fn has_message(&self) -> bool {
        !self.msg.trim().is_empty()
    }

    /// When it was committed, milliseconds since the Unix epoch: the graph's Time column and
    /// its days. A rebase renews this time and keeps the author's, so only this one follows
    /// the order of the graph. The author's time stands in where the committer's is not known.
    pub fn committed_at(&self) -> i64 {
        self.committed.unwrap_or(self.ts)
    }
}

/// What a real repository loads for a commit after its history (its details when it is
/// selected, its size in the background). It is kept beside the history, in
/// [`AppState::extras`](crate::AppState::extras), so loading it never copies the commit list;
/// the commit's own fields of the same names hold what the list itself carries (the demo, a
/// commit made in the demo).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommitExtra {
    /// Changed files, when the details are loaded.
    pub files: Option<Vec<FileChange>>,
    /// The changed files with their line counts, when the details are loaded (Rust addition:
    /// the changed-files tree and composition bar). Shared, so the views compare it by identity.
    pub stats: Option<Arc<[FileStat]>>,
    /// Message body.
    pub body: String,
    /// Co-author keys.
    pub co: Vec<String>,
    /// Lines and files changed, when known.
    pub churn: Option<Churn>,
    /// `Some(true)` when the signature verified as good.
    pub signed: Option<bool>,
}

/// What a lane is in a real repository (TS `Lane['kind']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaneKind {
    /// `local`: a local branch.
    Local,
    /// `remote`: a remote-only branch.
    Remote,
    /// `detached`: detached HEAD.
    Detached,
    /// `merged`: merged branches and history no branch reaches.
    Merged,
    /// `overflow`: branches beyond the lane budget sharing a lane.
    Overflow,
}

/// A lane of the graph: one branch, drawn as a vertical line (TS `Lane`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Lane {
    /// Branch name.
    pub name: String,
    /// Lane colour (a CSS colour string, as TS).
    pub color: String,
    /// Upstream tip id, when the upstream differs.
    pub up: Option<String>,
    /// Remote-tracking marker id.
    pub remote: Option<String>,
    /// Upstream name (`origin/main`).
    pub upstream: Option<String>,
    /// Commits ahead of the upstream.
    pub ahead: u32,
    /// Commits behind the upstream.
    pub behind: u32,
    /// Pull request number.
    pub pr: Option<u32>,
    /// Conflict badge text (TS `string | null | undefined`; both absent forms are `None`).
    pub conflict: Option<String>,
    /// Full ref name (`refs/heads/…`, `refs/remotes/…`) for real repositories (TS `ref`, a
    /// Rust keyword).
    pub ref_name: Option<String>,
    /// Real repositories: what the lane is.
    pub kind: Option<LaneKind>,
    /// Every name on a shared lane (merged or overflow), oldest first; empty for a lane of one
    /// branch. The tooltip, the accessible description and Go to branch read it.
    pub names: Vec<String>,
    /// A lane of merged history: the newest commit of each name in [`names`](Self::names), in
    /// the same order (Go to branch goes there); empty for any other lane.
    pub tips: Vec<String>,
    /// A lane of merged history with several names: each commit's index into
    /// [`names`](Self::names), so a commit is named after its own chain (the details header,
    /// the star's accessible name); empty otherwise.
    pub chain_of: BTreeMap<String, usize>,
    /// What a pill's tooltip says in place of ahead/behind (`merged`, `not on a
    /// branch`, `3 more remote branches`).
    pub note: Option<String>,
    /// The branch's newest commit was not among the commits a repository opens with. A main line
    /// that turns up later stands where any branch would
    /// ([`History`](crate::history::History)): at the far left it would push every other lane aside.
    pub past_first_page: bool,
}

/// A stash, shown as a marker on its base commit (TS `Stash`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stash {
    /// Base commit id.
    pub base: String,
    /// Stash message.
    pub msg: String,
    /// Stashed files.
    pub files: Vec<WipFile>,
}

/// A branch or tag name at a commit (TS `BranchRef`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BranchRef {
    /// Name.
    pub name: String,
    /// Commit id.
    pub at: String,
}

/// One diff line: kind, old line number, new line number, text (TS `DiffLine`, a tuple).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffLine {
    /// Context, added or deleted.
    pub kind: LineKind,
    /// Line number in the old file.
    pub old: Option<u32>,
    /// Line number in the new file.
    pub new: Option<u32>,
    /// Text without the leading marker.
    pub text: String,
}

/// A diff hunk (TS `Hunk`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hunk {
    /// Header (`@@ -1,4 +1,5 @@ ...`).
    pub h: String,
    /// Lines.
    pub lines: Vec<DiffLine>,
}

/// The two conflicts of the demo merge (TS `MergeConflict['id']`: `'h1' | 'h2'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConflictId {
    /// `h1`.
    H1,
    /// `h2`.
    H2,
}

/// A block of the 3-pane merge tool (TS `MergeBlock = MergeContext | MergeConflict`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MergeBlock {
    /// Lines both sides agree on (TS `MergeContext`).
    Context {
        /// The lines.
        ctx: Vec<String>,
    },
    /// A conflict (TS `MergeConflict`).
    Conflict {
        /// Conflict id.
        id: ConflictId,
        /// Base (common ancestor) lines.
        base: Vec<String>,
        /// Current (ours) lines.
        cur: Vec<String>,
        /// Incoming (theirs) lines.
        inc: Vec<String>,
    },
}

/// A reviewer of a pull request (TS `PullRequest['reviewers'][number]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reviewer {
    /// Author key.
    pub a: String,
    /// Review state text.
    pub s: String,
    /// Colour.
    pub c: String,
}

/// A CI check of a pull request (TS `PullRequest['checks'][number]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Check {
    /// Name.
    pub n: String,
    /// Passed.
    pub ok: bool,
    /// Duration or detail text.
    pub d: String,
}

/// A comment of a pull request (TS `PullRequest['comments'][number]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrComment {
    /// Author key.
    pub a: String,
    /// Time text.
    pub t: String,
    /// Body.
    pub b: String,
}

/// A pull request (TS `PullRequest`; demo only until hosting is connected).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PullRequest {
    /// Number.
    pub n: u32,
    /// Title.
    pub title: String,
    /// Source lane.
    pub lane: usize,
    /// Target branch.
    pub target: String,
    /// Author key.
    pub author: String,
    /// State text.
    pub state: String,
    /// Reviewers.
    pub reviewers: Vec<Reviewer>,
    /// CI checks.
    pub checks: Vec<Check>,
    /// Conversation.
    pub comments: Vec<PrComment>,
    /// Files changed.
    pub files: u32,
    /// Lines added.
    pub adds: u32,
    /// Lines deleted.
    pub dels: u32,
}

/// A styled run of text in a diff or code line (TS `Segment`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Segment {
    /// Text.
    pub t: String,
    /// Foreground: a theme token name (`var(--kw)` in TS) or a colour; one of a fixed set, so
    /// a line's segments only own their text.
    pub c: &'static str,
    /// Background: a theme token name or a colour, empty for none.
    pub bg: &'static str,
}

/// Authors by key (TS `Readonly<Record<string, Author>>`).
pub type Authors = BTreeMap<String, Author>;
