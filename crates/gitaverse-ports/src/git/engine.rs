//! The git engine: a record of ports (interface segregation). Services hold exactly the ports
//! they use (`Arc<dyn LogPort>`); hosts compose engines. Port of
//! `packages/ports/src/git/engine.ts`.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_kernel::BoxFuture;
use serde::{Deserialize, Serialize};

use super::graph::GraphSourcePort;
use super::read_ports::{
    BlobPort, CommitLogPort, ConfigPort, DiffPort, FileHistoryPort, RefsPort,
    RepositoryDiscoveryPort, StatusPort,
};
use super::write_ports::{
    BranchPort, CommitPort, HooksPort, MaintenancePort, RefUpdatePort, ResetPort, RevertPort,
    StashPort, SubmodulePort, TagPort, WorkingTreePort, WorktreePort,
};

/// A git version (`git version 2.43.0.windows.1` → 2, 43, 0, raw string).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitVersion {
    /// Major version.
    pub major: u32,
    /// Minor version.
    pub minor: u32,
    /// Patch version.
    pub patch: u32,
    /// The full version text after `git version `.
    pub raw: String,
}

/// What the installed git supports; engines adapt commands to it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent git flags, as in TypeScript"
)]
pub struct GitCapabilities {
    /// The git version.
    pub version: GitVersion,
    /// `%(ahead-behind:<ref>)` in `for-each-ref` (git 2.41+).
    pub ahead_behind_format: bool,
    /// `--ref-format=reftable` repositories (git 2.45+).
    pub reftable: bool,
    /// The built-in fsmonitor daemon (Windows/macOS).
    pub fsmonitor_builtin: bool,
    /// Cone-mode sparse checkout.
    pub sparse_cone: bool,
    /// Absolute path of the git executable.
    pub executable: PathBuf,
}

/// Releases an engine's processes and pools.
pub trait EngineDisposer: Send + Sync {
    /// Releases processes and pools; idempotent and never fails.
    fn dispose(&self) -> BoxFuture<'_, ()>;
}

/// An [`EngineDisposer`] with nothing to release.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopDisposer;

impl EngineDisposer for NoopDisposer {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// The read side of an engine: every read port and the capabilities, all required (what the
/// CLI read engine and the in-memory read model implement).
#[derive(Clone)]
pub struct ReadEngine {
    /// What the installed git supports.
    pub capabilities: GitCapabilities,
    /// Discovery, HEAD and operation state.
    pub discovery: Arc<dyn RepositoryDiscoveryPort>,
    /// The columnar commit stream.
    pub graph: Arc<dyn GraphSourcePort>,
    /// Commit details, search and ancestry.
    pub log: Arc<dyn CommitLogPort>,
    /// Refs and stashes.
    pub refs: Arc<dyn RefsPort>,
    /// Working tree status.
    pub status: Arc<dyn StatusPort>,
    /// Diffs.
    pub diff: Arc<dyn DiffPort>,
    /// File contents at a revision.
    pub blob: Arc<dyn BlobPort>,
    /// File history.
    pub history: Arc<dyn FileHistoryPort>,
    /// Configuration.
    pub config: Arc<dyn ConfigPort>,
}

/// The Round 1 write side of an engine, every port required (what the CLI write engine
/// implements).
#[derive(Clone)]
pub struct WriteEngine {
    /// Staging, patches and restoring files.
    pub working_tree: Arc<dyn WorkingTreePort>,
    /// Creating and verifying commits.
    pub commit: Arc<dyn CommitPort>,
    /// Local branches.
    pub branch: Arc<dyn BranchPort>,
    /// Tags.
    pub tag: Arc<dyn TagPort>,
    /// Stash entries.
    pub stash: Arc<dyn StashPort>,
    /// Reset.
    pub reset: Arc<dyn ResetPort>,
    /// Revert.
    pub revert: Arc<dyn RevertPort>,
    /// Ref plumbing.
    pub ref_update: Arc<dyn RefUpdatePort>,
    /// Linked worktrees.
    pub worktree: Arc<dyn WorktreePort>,
    /// Submodules.
    pub submodule: Arc<dyn SubmodulePort>,
    /// Hooks.
    pub hooks: Arc<dyn HooksPort>,
    /// Maintenance.
    pub maintenance: Arc<dyn MaintenancePort>,
}

/// Every port an engine may provide. Read ports are required; write ports are optional so a
/// read-only (or partial) engine is still a `GitEngine`. Later waves add optional members
/// (0.3: `remote`; 0.4: `merge`, `rebase`, `cherry_pick`, `sequencer`, `conflicts`; 0.6:
/// `blame`, `lfs`).
///
/// Cloning clones the `Arc`s: both copies share the same ports.
#[derive(Clone)]
pub struct GitEngine {
    /// What the installed git supports.
    pub capabilities: GitCapabilities,
    /// Discovery, HEAD and operation state.
    pub discovery: Arc<dyn RepositoryDiscoveryPort>,
    /// The columnar commit stream.
    pub graph: Arc<dyn GraphSourcePort>,
    /// Commit details, search and ancestry.
    pub log: Arc<dyn CommitLogPort>,
    /// Refs and stashes.
    pub refs: Arc<dyn RefsPort>,
    /// Working tree status.
    pub status: Arc<dyn StatusPort>,
    /// Diffs.
    pub diff: Arc<dyn DiffPort>,
    /// File contents at a revision.
    pub blob: Arc<dyn BlobPort>,
    /// File history.
    pub history: Arc<dyn FileHistoryPort>,
    /// Configuration.
    pub config: Arc<dyn ConfigPort>,
    /// Staging, patches and restoring files.
    pub working_tree: Option<Arc<dyn WorkingTreePort>>,
    /// Creating and verifying commits.
    pub commit: Option<Arc<dyn CommitPort>>,
    /// Local branches.
    pub branch: Option<Arc<dyn BranchPort>>,
    /// Tags.
    pub tag: Option<Arc<dyn TagPort>>,
    /// Stash entries.
    pub stash: Option<Arc<dyn StashPort>>,
    /// Reset.
    pub reset: Option<Arc<dyn ResetPort>>,
    /// Revert.
    pub revert: Option<Arc<dyn RevertPort>>,
    /// Ref plumbing.
    pub ref_update: Option<Arc<dyn RefUpdatePort>>,
    /// Linked worktrees.
    pub worktree: Option<Arc<dyn WorktreePort>>,
    /// Submodules.
    pub submodule: Option<Arc<dyn SubmodulePort>>,
    /// Hooks.
    pub hooks: Option<Arc<dyn HooksPort>>,
    /// Maintenance.
    pub maintenance: Option<Arc<dyn MaintenancePort>>,
    /// Releases processes and pools ([`GitEngine::dispose`]).
    pub disposer: Arc<dyn EngineDisposer>,
}

impl GitEngine {
    /// A read-only engine: `read`'s ports, no write port, and `disposer`.
    pub fn new(read: ReadEngine, disposer: Arc<dyn EngineDisposer>) -> Self {
        let ReadEngine {
            capabilities,
            discovery,
            graph,
            log,
            refs,
            status,
            diff,
            blob,
            history,
            config,
        } = read;
        Self {
            capabilities,
            discovery,
            graph,
            log,
            refs,
            status,
            diff,
            blob,
            history,
            config,
            working_tree: None,
            commit: None,
            branch: None,
            tag: None,
            stash: None,
            reset: None,
            revert: None,
            ref_update: None,
            worktree: None,
            submodule: None,
            hooks: None,
            maintenance: None,
            disposer,
        }
    }

    /// This engine with every write port of `write` provided.
    #[must_use]
    pub fn with_write(mut self, write: WriteEngine) -> Self {
        let WriteEngine {
            working_tree,
            commit,
            branch,
            tag,
            stash,
            reset,
            revert,
            ref_update,
            worktree,
            submodule,
            hooks,
            maintenance,
        } = write;
        self.working_tree = Some(working_tree);
        self.commit = Some(commit);
        self.branch = Some(branch);
        self.tag = Some(tag);
        self.stash = Some(stash);
        self.reset = Some(reset);
        self.revert = Some(revert);
        self.ref_update = Some(ref_update);
        self.worktree = Some(worktree);
        self.submodule = Some(submodule);
        self.hooks = Some(hooks);
        self.maintenance = Some(maintenance);
        self
    }

    /// The read side (every engine has one).
    pub fn read_engine(&self) -> ReadEngine {
        ReadEngine {
            capabilities: self.capabilities.clone(),
            discovery: Arc::clone(&self.discovery),
            graph: Arc::clone(&self.graph),
            log: Arc::clone(&self.log),
            refs: Arc::clone(&self.refs),
            status: Arc::clone(&self.status),
            diff: Arc::clone(&self.diff),
            blob: Arc::clone(&self.blob),
            history: Arc::clone(&self.history),
            config: Arc::clone(&self.config),
        }
    }

    /// The write side, when every Round 1 write port is provided.
    pub fn write_engine(&self) -> Option<WriteEngine> {
        Some(WriteEngine {
            working_tree: Arc::clone(self.working_tree.as_ref()?),
            commit: Arc::clone(self.commit.as_ref()?),
            branch: Arc::clone(self.branch.as_ref()?),
            tag: Arc::clone(self.tag.as_ref()?),
            stash: Arc::clone(self.stash.as_ref()?),
            reset: Arc::clone(self.reset.as_ref()?),
            revert: Arc::clone(self.revert.as_ref()?),
            ref_update: Arc::clone(self.ref_update.as_ref()?),
            worktree: Arc::clone(self.worktree.as_ref()?),
            submodule: Arc::clone(self.submodule.as_ref()?),
            hooks: Arc::clone(self.hooks.as_ref()?),
            maintenance: Arc::clone(self.maintenance.as_ref()?),
        })
    }

    /// Whether the engine provides `member`; see [`engine_has`].
    pub fn has(&self, member: EngineMember) -> bool {
        engine_has(self, member)
    }

    /// Releases processes and pools; idempotent and never fails.
    pub fn dispose(&self) -> BoxFuture<'_, ()> {
        self.disposer.dispose()
    }
}

impl From<ReadEngine> for GitEngine {
    /// A read-only engine with nothing to dispose.
    fn from(read: ReadEngine) -> Self {
        Self::new(read, Arc::new(NoopDisposer))
    }
}

impl fmt::Debug for GitEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let provided: Vec<&str> = EngineMember::WRITE
            .iter()
            .filter(|m| self.has(**m))
            .map(|m| m.as_str())
            .collect();
        f.debug_struct("GitEngine")
            .field("capabilities", &self.capabilities)
            .field("write_ports", &provided)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ReadEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadEngine")
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for WriteEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteEngine").finish_non_exhaustive()
    }
}

/// A member of [`GitEngine`] (TypeScript's `keyof GitEngine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EngineMember {
    /// [`GitEngine::capabilities`].
    Capabilities,
    /// [`GitEngine::discovery`].
    Discovery,
    /// [`GitEngine::graph`].
    Graph,
    /// [`GitEngine::log`].
    Log,
    /// [`GitEngine::refs`].
    Refs,
    /// [`GitEngine::status`].
    Status,
    /// [`GitEngine::diff`].
    Diff,
    /// [`GitEngine::blob`].
    Blob,
    /// [`GitEngine::history`].
    History,
    /// [`GitEngine::config`].
    Config,
    /// [`GitEngine::working_tree`].
    WorkingTree,
    /// [`GitEngine::commit`].
    Commit,
    /// [`GitEngine::branch`].
    Branch,
    /// [`GitEngine::tag`].
    Tag,
    /// [`GitEngine::stash`].
    Stash,
    /// [`GitEngine::reset`].
    Reset,
    /// [`GitEngine::revert`].
    Revert,
    /// [`GitEngine::ref_update`].
    RefUpdate,
    /// [`GitEngine::worktree`].
    Worktree,
    /// [`GitEngine::submodule`].
    Submodule,
    /// [`GitEngine::hooks`].
    Hooks,
    /// [`GitEngine::maintenance`].
    Maintenance,
    /// [`GitEngine::dispose`].
    Dispose,
}

impl EngineMember {
    /// The members of [`ReadEngine`]: the read ports and the capabilities.
    pub const READ: [Self; 10] = [
        Self::Discovery,
        Self::Graph,
        Self::Log,
        Self::Refs,
        Self::Status,
        Self::Diff,
        Self::Blob,
        Self::History,
        Self::Config,
        Self::Capabilities,
    ];

    /// The members of [`WriteEngine`]: the optional Round 1 write ports.
    pub const WRITE: [Self; 12] = [
        Self::WorkingTree,
        Self::Commit,
        Self::Branch,
        Self::Tag,
        Self::Stash,
        Self::Reset,
        Self::Revert,
        Self::RefUpdate,
        Self::Worktree,
        Self::Submodule,
        Self::Hooks,
        Self::Maintenance,
    ];

    /// The TypeScript member name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capabilities => "capabilities",
            Self::Discovery => "discovery",
            Self::Graph => "graph",
            Self::Log => "log",
            Self::Refs => "refs",
            Self::Status => "status",
            Self::Diff => "diff",
            Self::Blob => "blob",
            Self::History => "history",
            Self::Config => "config",
            Self::WorkingTree => "workingTree",
            Self::Commit => "commit",
            Self::Branch => "branch",
            Self::Tag => "tag",
            Self::Stash => "stash",
            Self::Reset => "reset",
            Self::Revert => "revert",
            Self::RefUpdate => "refUpdate",
            Self::Worktree => "worktree",
            Self::Submodule => "submodule",
            Self::Hooks => "hooks",
            Self::Maintenance => "maintenance",
            Self::Dispose => "dispose",
        }
    }

    /// Whether the member is optional (a write port).
    pub fn is_write(self) -> bool {
        Self::WRITE.contains(&self)
    }
}

/// Whether `engine` provides `member`; callers return `Unsupported` otherwise.
///
/// Read ports, the capabilities and `dispose` are always present; a write port is present when
/// its field is `Some`. Pure: reads one field and never calls a port or the disposer.
pub fn engine_has(engine: &GitEngine, member: EngineMember) -> bool {
    match member {
        EngineMember::Capabilities
        | EngineMember::Discovery
        | EngineMember::Graph
        | EngineMember::Log
        | EngineMember::Refs
        | EngineMember::Status
        | EngineMember::Diff
        | EngineMember::Blob
        | EngineMember::History
        | EngineMember::Config
        | EngineMember::Dispose => true,
        EngineMember::WorkingTree => engine.working_tree.is_some(),
        EngineMember::Commit => engine.commit.is_some(),
        EngineMember::Branch => engine.branch.is_some(),
        EngineMember::Tag => engine.tag.is_some(),
        EngineMember::Stash => engine.stash.is_some(),
        EngineMember::Reset => engine.reset.is_some(),
        EngineMember::Revert => engine.revert.is_some(),
        EngineMember::RefUpdate => engine.ref_update.is_some(),
        EngineMember::Worktree => engine.worktree.is_some(),
        EngineMember::Submodule => engine.submodule.is_some(),
        EngineMember::Hooks => engine.hooks.is_some(),
        EngineMember::Maintenance => engine.maintenance.is_some(),
    }
}

#[cfg(test)]
pub(crate) mod stub;

#[cfg(test)]
mod tests;
