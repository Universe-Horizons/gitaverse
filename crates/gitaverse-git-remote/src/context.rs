//! Shared plumbing of the remote engine (port of `remote/internal/context.ts`): the dependency
//! bundle, command construction, local command execution with stderr refinement, and path
//! helpers. The refinement helpers themselves (`Refinement`, `refine`, `recode`, `stderr_of`)
//! are the write engine's, which TypeScript duplicates.

use std::fmt;
use std::sync::Arc;

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_exec::{
    GitCommandBuilder, GitInstallation, GitOutput, GitRunner, RunOptions, StderrClassifier,
};
use gitaverse_git_write::PoolRegistry;
use gitaverse_git_write::internal::{PathApi, Refinement, aborted, refine};
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{ClockPort, FileSystemPort, Platform, StallTimeout};

/// When the repository's `cat-file` pools are closed before a fetch (pack files get rewritten).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PoolDisposalPolicy {
    /// Before every fetch.
    Always,
    /// Only when the installation runs on Windows, which keeps open pack files locked (the
    /// default; elsewhere closing them would only slow auto-fetch down).
    #[default]
    Win32,
    /// Never.
    Never,
}

/// Dependencies of [`create_git_cli_remote_engine`](crate::create_git_cli_remote_engine).
///
/// There is no logger: the engine logs through `tracing` (coding standards §8).
#[derive(Clone)]
pub struct GitCliRemoteEngineDeps {
    /// The located git.
    pub installation: GitInstallation,
    /// A `GitExecutor`, or any decorated [`GitRunner`] around one.
    pub executor: Arc<dyn GitRunner>,
    /// Lock files, clone destinations and `.gitattributes`.
    pub fs: Arc<dyn FileSystemPort>,
    /// The stall watchdog and the lock policy's spawn time.
    pub clock: Arc<dyn ClockPort>,
    /// Closes the read engine's `cat-file` pools of a repository.
    pub pools: Arc<dyn PoolRegistry>,
    /// Classifies push failures that git reports per ref (default: the default chain).
    pub classifier: Option<Arc<StderrClassifier>>,
    /// Default network watchdog (time without output); `EngineDefault` is 120 s.
    pub stall_timeout: StallTimeout,
    /// When `cat-file` pools are closed before a fetch.
    pub pool_disposal: PoolDisposalPolicy,
    /// Upper bound of buffered stdout of a network command (default 256 MiB).
    pub max_output_bytes: Option<usize>,
    /// Runs a background driver per network operation (`fetch`, `push`, `clone`), the
    /// counterpart of TypeScript's free-running promise: with it, a command keeps draining
    /// git's output and finishes (including the stale lock cleanup after a kill) even when the
    /// host polls neither `progress` nor `result`, or drops both. Without it (`None`, the
    /// default) the command advances only while one of them is polled, and dropping both kills
    /// the process tree without the cleanup. Hosts pass their executor's spawn, as for
    /// `AskpassBridgeDeps::spawn`.
    pub spawn: Option<crate::TaskSpawner>,
}

impl GitCliRemoteEngineDeps {
    /// Dependencies with the defaults of every optional field.
    pub fn new(
        installation: GitInstallation,
        executor: Arc<dyn GitRunner>,
        fs: Arc<dyn FileSystemPort>,
        clock: Arc<dyn ClockPort>,
        pools: Arc<dyn PoolRegistry>,
    ) -> Self {
        Self {
            installation,
            executor,
            fs,
            clock,
            pools,
            classifier: None,
            stall_timeout: StallTimeout::EngineDefault,
            pool_disposal: PoolDisposalPolicy::default(),
            max_output_bytes: None,
            spawn: None,
        }
    }
}

impl fmt::Debug for GitCliRemoteEngineDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitCliRemoteEngineDeps")
            .field("installation", &self.installation.executable)
            .field("stall_timeout", &self.stall_timeout)
            .field("pool_disposal", &self.pool_disposal)
            .field("max_output_bytes", &self.max_output_bytes)
            .field("spawn", &self.spawn.is_some())
            .finish_non_exhaustive()
    }
}

/// The runtime shared by the remote engine's parts.
pub(crate) struct RemoteContext {
    pub(crate) deps: GitCliRemoteEngineDeps,
    pub(crate) classifier: Arc<StderrClassifier>,
    pub(crate) path: PathApi,
}

impl fmt::Debug for RemoteContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteContext")
            .field("deps", &self.deps)
            .finish_non_exhaustive()
    }
}

impl RemoteContext {
    pub(crate) fn new(deps: GitCliRemoteEngineDeps) -> Self {
        let classifier = deps
            .classifier
            .clone()
            .unwrap_or_else(|| Arc::new(StderrClassifier::new()));
        let path = PathApi::of(deps.installation.platform);
        Self {
            deps,
            classifier,
            path,
        }
    }

    pub(crate) fn fs(&self) -> &dyn FileSystemPort {
        self.deps.fs.as_ref()
    }

    pub(crate) fn platform(&self) -> Platform {
        self.deps.installation.platform
    }

    /// A command builder for `repo` (`None`: outside any repository).
    pub(crate) fn git(&self, repo: Option<&RepositoryInfo>) -> GitCommandBuilder {
        GitCommandBuilder::new(repo, &self.deps.installation)
    }

    /// Runs a local command, refining a generic failure with `rules`.
    pub(crate) async fn run(
        &self,
        b: &GitCommandBuilder,
        opts: &CallOptions,
        rules: &[Refinement],
    ) -> Result<GitOutput> {
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        let cmd = b.build();
        match self
            .deps
            .executor
            .run(&cmd, RunOptions::default(), opts)
            .await
        {
            Ok(out) => Ok(out),
            Err(e) if rules.is_empty() => Err(e),
            Err(e) => Err(refine(&e, rules)),
        }
    }

    /// Runs a local command for its effect only.
    pub(crate) async fn exec(
        &self,
        b: &GitCommandBuilder,
        opts: &CallOptions,
        rules: &[Refinement],
    ) -> Result<()> {
        self.run(b, opts, rules).await.map(|_| ())
    }
}

/// Node's `dirname` for the platform of `path`: the parent of the last segment (trailing
/// separators ignored), the root for a root or a top-level entry, `.` for a single relative
/// segment.
pub(crate) fn dirname(path: PathApi, p: &str) -> String {
    let windows = path.sep() == '\\';
    let is_sep = |c: char| c == '/' || (windows && c == '\\');
    let mut root_len = 0;
    if windows {
        let mut chars = p.chars();
        if let (Some(letter), Some(':')) = (chars.next(), chars.next())
            && letter.is_ascii_alphabetic()
        {
            root_len = 2;
        }
    }
    let after_drive = p.get(root_len..).unwrap_or("");
    if after_drive.starts_with(is_sep) {
        root_len += 1;
    }
    let root = p.get(..root_len).unwrap_or("");
    let rest = p.get(root_len..).unwrap_or("").trim_end_matches(is_sep);
    match rest.rfind(is_sep) {
        Some(at) => {
            let parent = rest.get(..at).unwrap_or("").trim_end_matches(is_sep);
            if parent.is_empty() {
                root.to_owned()
            } else {
                format!("{root}{parent}")
            }
        }
        None if root.is_empty() => ".".to_owned(),
        None => root.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirname_follows_node_on_both_platforms() {
        let posix = PathApi::of(Platform::Linux);
        assert_eq!(dirname(posix, "/dest/repo"), "/dest");
        assert_eq!(dirname(posix, "/dest/repo/"), "/dest");
        assert_eq!(dirname(posix, "/dest"), "/");
        assert_eq!(dirname(posix, "/"), "/");
        assert_eq!(dirname(posix, "/a//b"), "/a");
        assert_eq!(dirname(posix, "rel"), ".");
        let win = PathApi::of(Platform::Win32);
        assert_eq!(dirname(win, "C:\\dest\\repo"), "C:\\dest");
        assert_eq!(dirname(win, "C:\\dest"), "C:\\");
        assert_eq!(dirname(win, "C:\\"), "C:\\");
        assert_eq!(dirname(win, "C:/a/b"), "C:/a");
        assert_eq!(dirname(win, "\\x"), "\\");
    }
}
