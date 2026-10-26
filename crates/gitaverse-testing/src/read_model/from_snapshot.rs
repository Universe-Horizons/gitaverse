//! Converts a fixture snapshot (`RepoFixture.snapshot()` of git-fixtures) into
//! [`ScenarioData`], so a contract suite can bind real git and the in-memory read model to the
//! same scenario (port of `read-model/from-snapshot.ts`). The input type is declared
//! structurally here, as in TypeScript, so this crate does not depend on git-fixtures; it
//! deserialises from the snapshot's JSON form.

use std::collections::BTreeMap;

use gitaverse_domain::{
    Commit, ConfigEntry, HeadKind, HeadState, ObjectFormat, Oid, Ref, RefName, RefObjectType,
    RefTrack, RepoId, RepoPath, RepositoryInfo, RepositoryOperationState, Signature, StashRef,
    StatusEntry, UntrackedMode, UpstreamStatus, WorkingTreeStatus, Worktree, WorktreeFlag,
};
use serde::{Deserialize, Serialize};

use super::git_objects::split_message;
use super::scenario_data::ScenarioData;

/// A person of a snapshot commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotPerson {
    /// Name.
    pub name: String,
    /// E-mail.
    pub email: String,
    /// Unix seconds.
    pub time: i64,
}

/// HEAD of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SnapshotHead {
    /// `branch`, `detached` or `unborn` (anything else reads as unborn).
    pub kind: String,
    /// The branch ref.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// The commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oid: Option<String>,
}

/// Ref state of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SnapshotState {
    /// HEAD.
    pub head: SnapshotHead,
    /// Every ref name with its object id.
    pub refs: BTreeMap<String, String>,
}

/// A commit of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotCommit {
    /// Commit id.
    pub oid: String,
    /// Parent ids.
    pub parents: Vec<String>,
    /// Tree id.
    pub tree: String,
    /// Author.
    pub author: SnapshotPerson,
    /// Committer.
    pub committer: SnapshotPerson,
    /// Raw message.
    pub message: String,
}

/// A tag of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotTag {
    /// Short name.
    pub name: String,
    /// The tag ref's object id.
    pub oid: String,
    /// The tagged commit.
    pub target: String,
    /// An annotated tag.
    pub annotated: bool,
}

/// A stash entry of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotStash {
    /// `stash@{n}`.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// The stash commit.
    pub oid: String,
    /// The stash message.
    pub message: String,
}

/// A worktree of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotWorktree {
    /// Absolute path.
    pub path: String,
    /// HEAD commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Checked-out branch ref.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Detached HEAD.
    pub detached: bool,
    /// Bare.
    pub bare: bool,
    /// Locked.
    pub locked: bool,
}

/// The parts of a fixture snapshot the converter reads (TS `FixtureSnapshot`, camelCase JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureSnapshot {
    /// Object format.
    pub object_format: ObjectFormat,
    /// A bare repository.
    pub bare: bool,
    /// A shallow repository.
    pub shallow: bool,
    /// HEAD and refs.
    pub state: SnapshotState,
    /// Every commit.
    pub commits: Vec<SnapshotCommit>,
    /// Tags.
    pub tags: Vec<SnapshotTag>,
    /// Stash entries.
    pub stashes: Vec<SnapshotStash>,
    /// Worktrees, the main one first.
    pub worktrees: Vec<SnapshotWorktree>,
}

/// Where the snapshotted repository lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotLocation {
    /// Worktree root (or the bare repository).
    pub path: String,
    /// Git directory.
    pub git_dir: String,
    /// Common directory.
    pub common_dir: String,
}

/// Status fields replacing the defaults (TS `Partial<WorkingTreeStatus>`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusPatch {
    /// HEAD.
    pub head: Option<HeadState>,
    /// Upstream.
    pub upstream: Option<UpstreamStatus>,
    /// Entries.
    pub entries: Option<Vec<StatusEntry>>,
    /// Stash count (`Some(None)` removes it).
    pub stash_count: Option<Option<u32>>,
    /// Operation.
    pub operation: Option<RepositoryOperationState>,
    /// Untracked mode.
    pub untracked_mode: Option<UntrackedMode>,
    /// Truncated.
    pub truncated: Option<bool>,
}

/// Upstream and tracking data merged into a ref (TS `Partial<Ref>` overrides).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RefPatch {
    /// Upstream ref.
    pub upstream: Option<RefName>,
    /// Upstream remote name.
    pub upstream_remote: Option<String>,
    /// Tracking counts.
    pub track: Option<RefTrack>,
    /// Checked out in this worktree.
    pub worktree_path: Option<String>,
}

/// Data the snapshot does not contain, supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FromSnapshotOptions {
    /// `RepositoryInfo::id`; default `fixture:<commonDir>` (whitespace replaced by `_`).
    pub id: Option<String>,
    /// File contents keyed `"<commitOid>:<path>"` (see [`ScenarioData::blobs`]).
    pub blobs: BTreeMap<String, Vec<u8>>,
    /// Config entries.
    pub config: Vec<ConfigEntry>,
    /// Status fields to use instead of the defaults (no entries, no operation).
    pub status: StatusPatch,
    /// Stash entries with their real base/index commits (the snapshot has only the stash oid).
    pub stashes: Option<Vec<StashRef>>,
    /// Upstream and tracking data per ref name, merged into the refs.
    pub ref_overrides: BTreeMap<String, RefPatch>,
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap_or_else(|e| panic!("snapshot object id {s:?}: {e}"))
}

fn ref_name(s: &str) -> RefName {
    RefName::parse(s).unwrap_or_else(|e| panic!("snapshot ref {s:?}: {e}"))
}

fn repo_path(s: &str) -> RepoPath {
    RepoPath::parse(s).unwrap_or_else(|e| panic!("snapshot path {s:?}: {e}"))
}

fn signature(p: &SnapshotPerson) -> Signature {
    // Fixture dates are pinned to UTC (+0000).
    Signature {
        name: p.name.clone(),
        email: p.email.clone(),
        time: p.time,
        offset_minutes: 0,
    }
}

fn to_commit(c: &SnapshotCommit) -> Commit {
    let split = split_message(&c.message);
    Commit {
        oid: oid(&c.oid),
        tree: oid(&c.tree),
        parents: c.parents.iter().map(|p| oid(p)).collect(),
        author: signature(&c.author),
        committer: signature(&c.committer),
        subject: split.subject,
        body: split.body,
        signature: None,
        trailers: None,
    }
}

fn to_head(h: &SnapshotHead) -> HeadState {
    HeadState {
        kind: match h.kind.as_str() {
            "branch" => HeadKind::Branch,
            "detached" => HeadKind::Detached,
            _ => HeadKind::Unborn,
        },
        ref_name: h.ref_name.as_deref().map(ref_name),
        oid: h.oid.as_deref().map(oid),
    }
}

/// Converts a fixture snapshot; see [`FromSnapshotOptions`] for what must be supplied. Panics
/// for ids, refs or paths a snapshot of a real repository never contains.
pub fn scenario_from_snapshot(
    snapshot: &FixtureSnapshot,
    location: &SnapshotLocation,
    opts: FromSnapshotOptions,
) -> ScenarioData {
    let commits: Vec<Commit> = snapshot.commits.iter().map(to_commit).collect();
    let head = to_head(&snapshot.state.head);
    let tags: BTreeMap<String, &SnapshotTag> = snapshot
        .tags
        .iter()
        .map(|t| (format!("refs/tags/{}", t.name), t))
        .collect();
    let mut refs: Vec<Ref> = snapshot
        .state
        .refs
        .iter()
        .map(|(name, id)| {
            let annotated = tags.get(name).filter(|t| t.annotated);
            let mut r = Ref {
                name: ref_name(name),
                oid: oid(id),
                object_type: if annotated.is_some() {
                    RefObjectType::Tag
                } else {
                    RefObjectType::Commit
                },
                peeled: annotated.map(|t| oid(&t.target)),
                is_head: head.kind == HeadKind::Branch
                    && head.ref_name.as_ref().map(RefName::as_str) == Some(name.as_str()),
                upstream: None,
                upstream_remote: None,
                track: None,
                worktree_path: None,
                annotation: None,
                ahead_behind_head: None,
            };
            if let Some(patch) = opts.ref_overrides.get(name) {
                if patch.upstream.is_some() {
                    r.upstream.clone_from(&patch.upstream);
                }
                if patch.upstream_remote.is_some() {
                    r.upstream_remote.clone_from(&patch.upstream_remote);
                }
                if patch.track.is_some() {
                    r.track = patch.track;
                }
                if patch.worktree_path.is_some() {
                    r.worktree_path.clone_from(&patch.worktree_path);
                }
            }
            r
        })
        .collect();
    refs.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    let none = Oid::null(snapshot.object_format);
    let stashes: Vec<StashRef> = opts.stashes.clone().unwrap_or_else(|| {
        snapshot
            .stashes
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let stash_oid = oid(&s.oid);
                let commit = commits.iter().find(|c| c.oid == stash_oid);
                let parents = commit.map(|c| c.parents.clone()).unwrap_or_default();
                let index = s
                    .ref_name
                    .split_once('{')
                    .and_then(|(_, rest)| rest.trim_end_matches('}').parse::<u32>().ok())
                    .unwrap_or_else(|| u32::try_from(i).unwrap_or(u32::MAX));
                StashRef {
                    index,
                    oid: stash_oid,
                    base_oid: parents.first().cloned().unwrap_or_else(|| none.clone()),
                    index_oid: parents.get(1).cloned().unwrap_or_else(|| none.clone()),
                    untracked_oid: parents.get(2).cloned(),
                    message: s.message.clone(),
                    time: commit.map_or(0, |c| c.committer.time),
                }
            })
            .collect()
    });
    let worktrees: Vec<Worktree> = snapshot
        .worktrees
        .iter()
        .enumerate()
        .map(|(i, w)| Worktree {
            path: repo_path(&w.path),
            head: w.head.as_deref().map(oid),
            branch: w.branch.as_deref().map(ref_name),
            is_bare: w.bare,
            is_detached: w.detached,
            locked: w.locked.then(WorktreeFlag::default),
            prunable: None,
            is_main: i == 0,
        })
        .collect();
    let stash_count = u32::try_from(stashes.len()).unwrap_or(u32::MAX);
    let patch = opts.status;
    let status = WorkingTreeStatus {
        head: patch.head.unwrap_or(head),
        upstream: patch.upstream,
        entries: patch.entries.unwrap_or_default(),
        stash_count: patch
            .stash_count
            .unwrap_or((stash_count > 0).then_some(stash_count)),
        operation: patch.operation.unwrap_or(RepositoryOperationState::None),
        untracked_mode: patch.untracked_mode.unwrap_or(UntrackedMode::Normal),
        truncated: patch.truncated.unwrap_or(false),
    };
    let id = opts.id.unwrap_or_else(|| {
        let dir: String = location
            .common_dir
            .chars()
            .map(|c| if c.is_whitespace() { '_' } else { c })
            .collect();
        format!("fixture:{dir}")
    });
    ScenarioData {
        repo: RepositoryInfo {
            id: RepoId::parse(&id).unwrap_or_else(|e| panic!("snapshot id {id:?}: {e}")),
            worktree: (!snapshot.bare).then(|| repo_path(&location.path)),
            git_dir: repo_path(&location.git_dir),
            common_dir: repo_path(&location.common_dir),
            is_bare: snapshot.bare,
            is_shallow: snapshot.shallow,
            object_format: snapshot.object_format,
        },
        commits,
        refs,
        stashes,
        status,
        blobs: opts.blobs,
        config: opts.config,
        worktrees,
        index: None,
        worktree_files: None,
        modes: BTreeMap::new(),
    }
}
