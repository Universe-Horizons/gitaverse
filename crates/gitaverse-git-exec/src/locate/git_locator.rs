//! [`GitLocator`]: finds a usable git executable and probes per-repository capabilities
//! (architecture.md §11, ADR-0002). Port of `locate/git-locator.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt;
use futures_lite::future::zip;
use gitaverse_domain::{ObjectFormat, RepositoryInfo};
use gitaverse_kernel::{AppError, BoxStream, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    EnvPort, FileKind, FileSystemPort, Platform, ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};

use super::installation::{
    GitInstallation, RefFormat, RepoCapabilities, capabilities_for, compare_git_versions,
    minimum_git_version, parse_git_version,
};
use crate::command::{EnvPolicy, GitCommandBuilder, filter_inherited_env, pinned_env_for};
use crate::paths::PathApi;

/// Default deadline of one probe process (`git --version`, `rev-parse`).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Commit-graph files above this size are not read to look for Bloom chunks (the file system
/// port has no partial read).
pub const MAX_COMMIT_GRAPH_PROBE_BYTES: u64 = 64 * 1024 * 1024;

/// Dependencies of [`GitLocator`].
#[derive(Clone)]
pub struct GitLocatorDeps {
    /// Platform, `PATH` and the inherited environment.
    pub env: Arc<dyn EnvPort>,
    /// Candidate checks and repository probes.
    pub fs: Arc<dyn FileSystemPort>,
    /// Runs `git --version` and `rev-parse`.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// How the inherited environment is filtered for git children (ADR-0002 amendment
    /// 2026-10-21). Default: the allowlist without `GIT_TRACE*`.
    pub env_policy: EnvPolicy,
}

impl std::fmt::Debug for GitLocatorDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitLocatorDeps")
            .field("env_policy", &self.env_policy)
            .finish_non_exhaustive()
    }
}

/// Where a candidate came from (for diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Preferred,
    Path,
    WellKnown,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Self::Preferred => "preferred",
            Self::Path => "PATH",
            Self::WellKnown => "well-known",
        }
    }
}

struct ProbeOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Well-known install locations, searched after `PATH`, in order.
pub fn well_known_git_paths(env: &dyn EnvPort) -> Vec<String> {
    match env.platform() {
        Platform::Win32 => {
            let win = PathApi::of(Platform::Win32);
            let roots = [
                env.get("ProgramFiles"),
                env.get("ProgramW6432"),
                env.get("ProgramFiles(x86)"),
                env.get("LOCALAPPDATA")
                    .map(|local| win.join(&[&local, "Programs"])),
            ];
            let mut out = Vec::new();
            for root in roots.into_iter().flatten().filter(|r| !r.is_empty()) {
                out.push(win.join(&[&root, "Git", "cmd", "git.exe"]));
                out.push(win.join(&[&root, "Git", "bin", "git.exe"]));
            }
            out.push("C:\\Program Files\\Git\\cmd\\git.exe".to_owned());
            out
        }
        // Homebrew (Apple silicon, then Intel), MacPorts, the Command Line Tools; /usr/bin/git
        // is the xcode-select shim, which opens an install dialog when the tools are missing.
        Platform::Darwin => [
            "/opt/homebrew/bin/git",
            "/usr/local/bin/git",
            "/opt/local/bin/git",
            "/Library/Developer/CommandLineTools/usr/bin/git",
            "/usr/bin/git",
        ]
        .map(str::to_owned)
        .to_vec(),
        Platform::Linux => [
            "/usr/bin/git",
            "/usr/local/bin/git",
            "/bin/git",
            "/snap/bin/git",
        ]
        .map(str::to_owned)
        .to_vec(),
    }
}

fn git_not_found(searched: &[String]) -> AppError {
    AppError::new(
        ErrorCode::GitNotFound,
        Message::new(
            "error.git.notInstalled",
            "Git was not found. Install git {minimum} or newer, or choose its location.",
        )
        .with_param("minimum", minimum_git_version().raw),
    )
    .with_detail(
        "searched",
        gitaverse_kernel::DetailValue::List(
            searched
                .iter()
                .map(|s| gitaverse_kernel::DetailValue::from(s.as_str()))
                .collect(),
        ),
    )
}

fn unsupported(path: &str, version: &str) -> AppError {
    AppError::new(
        ErrorCode::GitVersionUnsupported,
        Message::new(
            "error.git.versionUnsupported",
            "Git {version} at {path} is too old; version {minimum} or newer is required.",
        )
        .with_param("version", version)
        .with_param("path", path)
        .with_param("minimum", minimum_git_version().raw),
    )
    .with_path(path)
    .with_git_version(version)
}

/// Locates git and probes repositories.
///
/// Search order of [`locate`](Self::locate): the `preferred` path alone when given (an explicit
/// choice never silently falls back), otherwise every absolute directory of `PATH` (relative
/// entries are skipped so a repository cannot plant a `git`), then [`well_known_git_paths`].
/// Each candidate must be a file whose `git --version` parses and is at least 2.39.
#[derive(Debug, Clone)]
pub struct GitLocator {
    d: GitLocatorDeps,
}

impl GitLocator {
    /// A locator over `deps`.
    pub fn new(deps: GitLocatorDeps) -> Self {
        Self { d: deps }
    }

    /// The first suitable installation.
    ///
    /// # Errors
    ///
    /// `GitNotFound` (nothing found; the detail `searched` lists the candidates),
    /// `GitVersionUnsupported` (only too old gits were found), `Cancelled` or `Timeout`.
    pub async fn locate(
        &self,
        preferred: Option<&str>,
        opts: &CallOptions,
    ) -> Result<GitInstallation> {
        let candidates = self.candidates(preferred);
        let mut too_old: Option<AppError> = None;
        for (path, source) in &candidates {
            if opts.cancel.is_cancelled() {
                return Err(AppError::cancelled());
            }
            match self.d.fs.stat(Path::new(path), opts).await {
                Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                    return Err(e);
                }
                Ok(Some(stat)) if stat.kind == FileKind::File => {}
                Ok(_) | Err(_) => continue,
            }
            match self.inspect(path, opts).await {
                Ok(inst) => {
                    tracing::debug!(
                        executable = path.as_str(),
                        version = inst.version.raw.as_str(),
                        source = source.as_str(),
                        "git.located"
                    );
                    return Ok(inst);
                }
                Err(e) => {
                    let code = e.code();
                    if matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout) {
                        return Err(e);
                    }
                    tracing::debug!(
                        executable = path.as_str(),
                        code = code.as_str(),
                        "git.candidateRejected"
                    );
                    if code == ErrorCode::GitVersionUnsupported && too_old.is_none() {
                        too_old = Some(e);
                    }
                }
            }
        }
        Err(too_old.unwrap_or_else(|| {
            git_not_found(&candidates.into_iter().map(|(p, _)| p).collect::<Vec<_>>())
        }))
    }

    /// Probes per-repository capabilities: object format (`rev-parse --show-object-format`),
    /// reference storage, shallowness, and whether a commit-graph (file or chain) exists and
    /// carries changed-path Bloom filters.
    ///
    /// # Errors
    ///
    /// `NotARepository`, `GitNotFound`, `Cancelled`, `Timeout` or `GitFailed`.
    pub async fn probe_repo(
        &self,
        inst: &GitInstallation,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<RepoCapabilities> {
        let cmd = GitCommandBuilder::new(Some(repo), inst)
            .sub("rev-parse")
            .flag("--show-object-format")
            .read_only()
            .build();
        let spec = ProcessSpec {
            executable: cmd.executable.clone(),
            args: cmd.args.clone(),
            cwd: cmd.cwd.clone(),
            env: cmd.env.clone(),
            stdin: ProcessStdin::Ignore,
            windows_hide: Some(true),
        };
        let out = self.exec(&spec, opts).await?;
        if out.code != Some(0) {
            let not_repo = out.stderr.contains("not a git repository");
            let message = if not_repo {
                Message::new(
                    "error.git.notARepository",
                    "This folder is not a git repository.",
                )
            } else {
                Message::new(
                    "error.git.probeFailed",
                    "Could not probe the repository (exit code {exitCode}).",
                )
            }
            .with_param("exitCode", out.code.unwrap_or(-1));
            let mut e = AppError::new(
                if not_repo {
                    ErrorCode::NotARepository
                } else {
                    ErrorCode::GitFailed
                },
                message,
            );
            if let Some(code) = out.code {
                e = e.with_exit_code(code);
            }
            return Err(e
                .with_stderr_tail(&out.stderr)
                .with_command(&cmd.redacted_argv)
                .with_path(repo.git_dir.as_str()));
        }
        let object_format = if out.stdout.trim() == "sha256" {
            ObjectFormat::Sha256
        } else {
            ObjectFormat::Sha1
        };
        let p = PathApi::of(inst.platform);
        let common = repo.common_dir.as_str();
        let tables = p.join(&[common, &p.join(&["reftable", "tables.list"])]);
        let shallow = p.join(&[common, "shallow"]);
        let (reftable, is_shallow) = zip(
            self.d.fs.exists(Path::new(&tables), opts),
            self.d.fs.exists(Path::new(&shallow), opts),
        )
        .await;
        let (has_commit_graph, changed_paths_bloom) = self.commit_graph(p, common, opts).await;
        Ok(RepoCapabilities {
            object_format,
            has_commit_graph,
            changed_paths_bloom,
            ref_format: if reftable {
                RefFormat::Reftable
            } else {
                RefFormat::Files
            },
            is_shallow,
        })
    }

    fn candidates(&self, preferred: Option<&str>) -> Vec<(String, Source)> {
        if let Some(preferred) = preferred {
            return vec![(preferred.to_owned(), Source::Preferred)];
        }
        let env = &*self.d.env;
        let platform = env.platform();
        let windows = platform == Platform::Win32;
        let p = PathApi::of(platform);
        let name = if windows { "git.exe" } else { "git" };
        let mut out: Vec<(String, Source)> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut add = |path: String, source: Source| {
            let key = if windows {
                path.to_lowercase()
            } else {
                path.clone()
            };
            if seen.insert(key) {
                out.push((path, source));
            }
        };
        let shim = "/usr/bin/git";
        let path_var = env.get("PATH").unwrap_or_default();
        for raw in path_var.split(env.path_separator().as_char()) {
            let dir = if windows {
                raw.strip_prefix('"')
                    .and_then(|r| r.strip_suffix('"'))
                    .unwrap_or(raw)
            } else {
                raw
            };
            if dir.is_empty() || !p.is_absolute(dir) {
                continue;
            }
            let path = p.join(&[dir, name]);
            // On macOS the xcode-select shim is only a last resort (see well_known_git_paths).
            if platform == Platform::Darwin && path == shim {
                continue;
            }
            add(path, Source::Path);
        }
        for path in well_known_git_paths(env) {
            add(path, Source::WellKnown);
        }
        out
    }

    async fn inspect(&self, path: &str, opts: &CallOptions) -> Result<GitInstallation> {
        let env = &*self.d.env;
        let policy = EnvPolicy {
            inherit_trace: self.d.env_policy.inherit_trace,
        };
        let base = filter_inherited_env(env.inherited(), env.platform(), policy);
        let mut child_env: BTreeMap<String, String> = base.clone();
        child_env.extend(pinned_env_for(false, policy));
        let spec = ProcessSpec {
            executable: PathBuf::from(path),
            args: vec!["--version".to_owned()],
            cwd: None,
            env: child_env,
            stdin: ProcessStdin::Ignore,
            windows_hide: Some(true),
        };
        let out = self.exec(&spec, opts).await?;
        if out.code != Some(0) {
            let mut e = AppError::new(
                ErrorCode::GitNotFound,
                Message::new(
                    "error.git.notRunnable",
                    "{path} is not a working git executable.",
                )
                .with_param("path", path),
            )
            .with_path(path);
            if let Some(code) = out.code {
                e = e.with_exit_code(code);
            }
            return Err(e.with_stderr_tail(&out.stderr));
        }
        let version = parse_git_version(&out.stdout)?;
        if compare_git_versions(&version, &minimum_git_version()).is_lt() {
            return Err(unsupported(path, &version.raw));
        }
        Ok(GitInstallation {
            executable: PathBuf::from(path),
            capabilities: capabilities_for(&version, path, env.platform()),
            version,
            env: base,
            platform: env.platform(),
            env_policy: policy,
        })
    }

    /// Runs a short probe process, collecting its output.
    async fn exec(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ProbeOutput> {
        let deadline = opts.timeout.unwrap_or(PROBE_TIMEOUT);
        let spawn_opts = CallOptions {
            cancel: opts.cancel.clone(),
            priority: opts.priority,
            timeout: Some(deadline),
            correlation_id: opts.correlation_id.clone(),
        };
        let child = match self.d.spawner.spawn(spec, &spawn_opts) {
            Ok(child) => child,
            Err(e) if e.code() == ErrorCode::NotFound => {
                return Err(git_not_found(&[spec
                    .executable
                    .to_string_lossy()
                    .into_owned()]));
            }
            Err(e) => return Err(e),
        };
        let ((stdout, stderr), exit) = zip(
            zip(read_all(child.stdout), read_all(child.stderr)),
            child.exit,
        )
        .await;
        if opts.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        if exit.code.is_none() && exit.signal.is_some() {
            // The spawner kills the probe on its deadline; nothing else signals it.
            return Err(AppError::timeout(deadline));
        }
        Ok(ProbeOutput {
            code: exit.code,
            stdout,
            stderr,
        })
    }

    /// Whether a commit-graph exists and whether its tip carries Bloom filters.
    async fn commit_graph(&self, p: PathApi, common: &str, opts: &CallOptions) -> (bool, bool) {
        let fs = &*self.d.fs;
        let info = p.join(&[common, "objects", "info"]);
        let single = p.join(&[&info, "commit-graph"]);
        let chain = p.join(&[&info, "commit-graphs", "commit-graph-chain"]);
        let mut tip: Option<String> = None;
        if fs.exists(Path::new(&chain), opts).await {
            let last = match fs.read_text(Path::new(&chain), opts).await {
                Ok(text) => text
                    .split('\n')
                    .map(|l| l.strip_suffix('\r').unwrap_or(l))
                    .rfind(|l| is_graph_hash(l))
                    .map(str::to_owned),
                Err(_) => None,
            };
            if let Some(last) = last {
                tip = Some(p.join(&[&info, "commit-graphs", &format!("graph-{last}.graph")]));
            }
        }
        if tip.is_none() && fs.exists(Path::new(&single), opts).await {
            tip = Some(single);
        }
        let Some(tip) = tip else {
            return (false, false);
        };
        let Ok(Some(stat)) = fs.stat(Path::new(&tip), opts).await else {
            return (false, false);
        };
        if stat.size > MAX_COMMIT_GRAPH_PROBE_BYTES {
            tracing::debug!(
                path = tip.as_str(),
                size = stat.size,
                "git.commitGraph.tooLargeToProbe"
            );
            return (true, false);
        }
        let Ok(bytes) = fs.read_file(Path::new(&tip), opts).await else {
            return (true, false);
        };
        match commit_graph_chunk_ids(&bytes) {
            Ok(ids) => (
                true,
                ids.iter().any(|i| i == "BIDX") && ids.iter().any(|i| i == "BDAT"),
            ),
            Err(_) => (false, false),
        }
    }
}

/// `^[0-9a-f]{40,64}$`.
fn is_graph_hash(line: &str) -> bool {
    (40..=64).contains(&line.len())
        && line
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

async fn read_all(mut stream: BoxStream<'static, Vec<u8>>) -> String {
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Chunk ids of a commit-graph file (`CGPH` header, version 1; see git's
/// `Documentation/gitformat-commit-graph.txt`).
///
/// # Errors
///
/// `ParseError` when the header or chunk table is malformed.
pub fn commit_graph_chunk_ids(bytes: &[u8]) -> Result<Vec<String>> {
    let bad = |why: &str| {
        AppError::new(
            ErrorCode::ParseError,
            Message::new(
                "error.git.commitGraph",
                "Malformed commit-graph file: {why}.",
            )
            .with_param("why", why),
        )
    };
    let Some(header) = bytes.get(..8) else {
        return Err(bad("short header"));
    };
    if &header[..4] != b"CGPH" {
        return Err(bad("bad signature"));
    }
    if header[4] != 1 {
        return Err(bad("unsupported version"));
    }
    let count = usize::from(header[6]);
    let table_end = 8 + (count + 1) * 12;
    if bytes.len() < table_end {
        return Err(bad("truncated chunk table"));
    }
    let (entries, _) = bytes[8..8 + count * 12].as_chunks::<12>();
    Ok(entries
        .iter()
        .map(|entry| entry[..4].iter().map(|&b| char::from(b)).collect())
        .collect())
}
