//! Shared plumbing of the write engine (port of `write/internal/context.ts`): the dependency
//! bundle every `*Cli` struct receives, git invocation with local stderr refinement, and small
//! readers (HEAD, one ref, the stash list) that several ports need after they changed
//! something.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::{HeadKind, HeadState, Oid, Ref, RefName, RepositoryInfo, Revspec, StashRef};
use gitaverse_git_exec::{GitCommandBuilder, GitInstallation, GitOutput, GitRunner, RunOptions};
use gitaverse_git_parsers::{
    ForEachRefParser, FormatCapabilities, FormatSpec, GitVersion as FormatGitVersion,
    RefEnrichName, StashListParser, StreamingParser,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCause, ErrorCode,
    Message, MessageParam, Result,
};
use gitaverse_ports::{ClockPort, FileSystemPort, GitCapabilities};
use regex::Regex;

use super::path::PathApi;

/// Closes long-lived readers of a repository (the read engine's `cat-file --batch-command`
/// pools) so that `gc` and `maintenance` can rewrite and delete pack files (Windows keeps open
/// files locked). Implementations resolve once every pool of `repo` has exited; a later read
/// simply starts a fresh pool.
///
/// TypeScript promises never to reject; here an `Err` is allowed but only logged (`warn`): git
/// itself reports a pack it cannot replace, so maintenance goes on.
pub trait PoolRegistry: Send + Sync {
    /// Disposes every pool of `repo`.
    ///
    /// # Errors
    ///
    /// Implementations should not fail; the engine logs an error and continues.
    fn dispose_for<'a>(&'a self, repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>>;
}

/// Dependencies of [`create_git_cli_write_engine`](crate::create_git_cli_write_engine).
///
/// There is no logger: the engine logs through `tracing` (coding standards §8).
#[derive(Clone)]
pub struct GitCliWriteEngineDeps {
    /// The located git.
    pub installation: GitInstallation,
    /// A `GitExecutor`, or any decorated [`GitRunner`] around one.
    pub executor: Arc<dyn GitRunner>,
    /// Hooks, lock files, the commit-graph and temporary indexes.
    pub fs: Arc<dyn FileSystemPort>,
    /// Names of temporary files.
    pub clock: Arc<dyn ClockPort>,
    /// Disposed for the repository before `gc` and `commit-graph write`.
    pub pools: Arc<dyn PoolRegistry>,
}

impl fmt::Debug for GitCliWriteEngineDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitCliWriteEngineDeps")
            .field("installation", &self.installation.executable)
            .finish_non_exhaustive()
    }
}

/// A local stderr pattern that refines an error the shared classifier left generic.
pub struct Refinement {
    /// Stable id (`details.matcher`).
    pub id: &'static str,
    /// Message key, `error.git.<id>`.
    pub key: &'static str,
    /// The compiled pattern (`None` only if the constant pattern failed to compile, a defect
    /// caught by the tests; such a rule never matches).
    pub pattern: Option<Regex>,
    /// The code the error gets.
    pub code: ErrorCode,
    /// English message.
    pub fallback: &'static str,
    /// `details.reason`, when set.
    pub reason: Option<&'static str>,
    /// Codes this rule may replace.
    pub from: &'static [ErrorCode],
}

impl fmt::Debug for Refinement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Refinement")
            .field("id", &self.id)
            .field("code", &self.code)
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

impl Refinement {
    /// A rule with message key `key` (`error.git.<id>`; the id is the part after
    /// `error.git.`), the JavaScript pattern `pattern` (with its `m` flag as `multiline`),
    /// replacing only `GitFailed`.
    pub fn new(
        key: &'static str,
        pattern: &str,
        multiline: bool,
        code: ErrorCode,
        fallback: &'static str,
    ) -> Self {
        let compiled = gitaverse_git_exec::js_regex(pattern, multiline);
        debug_assert!(compiled.is_ok(), "invalid refinement pattern {pattern}");
        Self {
            id: key.strip_prefix("error.git.").unwrap_or(key),
            key,
            pattern: compiled.ok(),
            code,
            fallback,
            reason: None,
            from: &[ErrorCode::GitFailed],
        }
    }

    /// This rule with `details.reason`.
    #[must_use]
    pub fn reason(mut self, reason: &'static str) -> Self {
        self.reason = Some(reason);
        self
    }

    /// This rule replacing the codes `from` (default: only `GitFailed`).
    #[must_use]
    pub fn from_codes(mut self, from: &'static [ErrorCode]) -> Self {
        self.from = from;
        self
    }
}

/// UTF-8 (lossy) text of git output.
pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn message(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> Message {
    params
        .iter()
        .fold(Message::new(key, fallback), |m, (name, value)| {
            m.with_param(name, value.clone())
        })
}

/// `InvalidArgument` raised by the engine itself before git runs (`key` is the full message
/// key, `error.write.<name>`).
pub fn invalid_argument(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message(key, fallback, params))
}

/// An error of `code` raised by the engine itself (no git output involved).
pub fn engine_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    details: Vec<(&str, DetailValue)>,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    details.into_iter().fold(
        AppError::new(code, message(key, fallback, params)),
        |e, (k, v)| e.with_detail(k, v),
    )
}

/// An error chain rebuilt from an [`ErrorCause`], so a recoded error keeps its cause.
#[derive(Debug)]
struct CauseChain {
    message: String,
    next: Option<Box<CauseChain>>,
}

impl CauseChain {
    fn of(cause: &ErrorCause) -> Self {
        Self {
            message: cause.message.clone(),
            next: cause.cause.as_deref().map(|c| Box::new(Self::of(c))),
        }
    }
}

impl fmt::Display for CauseChain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CauseChain {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.next
            .as_deref()
            .map(|c| c as &(dyn std::error::Error + 'static))
    }
}

/// Re-labels `error` with `code` and the message `key` (`error.git.<id>`), keeping its
/// diagnostics and cause, and adding `matcher: <id>` and `extra` details.
pub fn recode(
    error: &AppError,
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    extra: Vec<(&str, DetailValue)>,
) -> AppError {
    let id = key.strip_prefix("error.git.").unwrap_or(key);
    let mut out = with_message(error, code, Message::new(key, fallback)).with_detail("matcher", id);
    for (k, v) in extra {
        out = out.with_detail(k, v);
    }
    out
}

/// `error` with `code` and `message`, keeping its diagnostics and cause.
pub fn with_message(error: &AppError, code: ErrorCode, message: Message) -> AppError {
    let d = error.details();
    let mut out = AppError::new(code, message);
    if let Some(exit) = d.exit_code() {
        out = out.with_exit_code(exit);
    }
    if let Some(stderr) = d.stderr_tail() {
        out = out.with_stderr_tail(stderr);
    }
    if let Some(version) = d.git_version() {
        out = out.with_git_version(version);
    }
    if let Some(argv) = d.command() {
        out = out.with_command(argv);
    }
    if let Some(path) = d.path() {
        out = out.with_path(path);
    }
    for (k, v) in d.extra() {
        out = out.with_detail(k.clone(), v.clone());
    }
    if let Some(cause) = error.cause() {
        out = out.with_cause(&CauseChain::of(cause));
    }
    out
}

/// The redacted stderr tail an executor error carries (`""` when none).
pub fn stderr_of(error: &AppError) -> &str {
    error.details().stderr_tail().unwrap_or("")
}

/// Applies the first matching refinement to `error`; a clone of it when none matches.
pub fn refine(error: &AppError, rules: &[Refinement]) -> AppError {
    let stderr = stderr_of(error);
    for rule in rules {
        if !rule.from.contains(&error.code()) {
            continue;
        }
        if !rule.pattern.as_ref().is_some_and(|p| p.is_match(stderr)) {
            continue;
        }
        let extra = rule
            .reason
            .map(|r| vec![("reason", DetailValue::from(r))])
            .unwrap_or_default();
        return recode(error, rule.code, rule.key, rule.fallback, extra);
    }
    error.clone()
}

/// The cancellation reason (`Cancelled` or `Timeout`) when the call was cancelled, else `None`
/// (checked between steps).
pub fn aborted(opts: &CallOptions) -> Option<AppError> {
    opts.cancel.check().err()
}

/// Parses the first line of git output as an object id.
///
/// # Errors
///
/// `ParseError` when the line is not an object id.
pub fn oid_from_output(out: &GitOutput, what: &str) -> Result<Oid> {
    let all = text(&out.stdout);
    let line = all.split('\n').next().unwrap_or("").trim();
    Oid::parse(line).map_err(|_| {
        let near: String = line.chars().take(200).collect();
        AppError::new(
            ErrorCode::ParseError,
            Message::new(
                "error.write.oidOutput",
                "git {what} did not print an object id.",
            )
            .with_param("what", what.to_owned()),
        )
        .with_detail("output", near)
    })
}

/// The short name of a ref under `prefix` (`refs/heads/`, `refs/tags/`).
///
/// # Errors
///
/// `InvalidArgument` when `name` is outside that namespace.
pub fn short_name(name: &RefName, prefix: &'static str) -> Result<String> {
    match name.as_str().strip_prefix(prefix) {
        Some(short) if !short.is_empty() => Ok(short.to_owned()),
        _ => Err(invalid_argument(
            "error.write.refNamespace",
            "The reference {ref} must be a full name under {prefix}.",
            &[
                ("ref", MessageParam::from(name.as_str())),
                ("prefix", MessageParam::from(prefix)),
            ],
        )),
    }
}

/// The `stash@{n}` selector of an index.
///
/// # Errors
///
/// None in practice (`stash@{<digits>}` is a valid revision); `InvalidArgument` otherwise.
pub fn stash_selector(index: u32) -> Result<Revspec> {
    Revspec::parse(&format!("stash@{{{index}}}"))
}

/// `HEAD` as a revision.
///
/// # Errors
///
/// None in practice (`HEAD` is a valid revision).
pub fn head_rev() -> Result<Revspec> {
    Revspec::parse("HEAD")
}

/// An object id as a revision.
pub fn oid_rev(oid: &Oid) -> Revspec {
    Revspec::from(oid.clone())
}

/// Call options without the cancellation token (for steps that must complete once started):
/// a fresh token nobody cancels, the rest kept.
pub fn without_signal(opts: &CallOptions) -> CallOptions {
    CallOptions {
        cancel: CancellationToken::new(),
        ..opts.clone()
    }
}

/// The parser-side capability facts of an installation.
pub fn format_capabilities(caps: &GitCapabilities) -> FormatCapabilities {
    FormatCapabilities {
        version: FormatGitVersion {
            major: caps.version.major,
            minor: caps.version.minor,
            patch: caps.version.patch,
            raw: caps.version.raw.clone(),
        },
        ahead_behind_format: caps.ahead_behind_format,
    }
}

/// The runtime of every `*Cli` struct: builds commands for the repository, runs them, and
/// provides the readers shared between ports.
pub struct WriteContext {
    deps: GitCliWriteEngineDeps,
    path: PathApi,
}

impl fmt::Debug for WriteContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteContext")
            .field("deps", &self.deps)
            .finish_non_exhaustive()
    }
}

impl WriteContext {
    /// A context over `deps`.
    pub fn new(deps: GitCliWriteEngineDeps) -> Self {
        let path = PathApi::of(deps.installation.platform);
        Self { deps, path }
    }

    /// The dependencies.
    pub fn deps(&self) -> &GitCliWriteEngineDeps {
        &self.deps
    }

    /// The file system.
    pub fn fs(&self) -> &dyn FileSystemPort {
        self.deps.fs.as_ref()
    }

    /// Native path functions of the installation's platform (for paths given by callers or
    /// found on disk).
    pub fn path(&self) -> PathApi {
        self.path
    }

    /// A command builder for `repo`.
    pub fn git(&self, repo: &RepositoryInfo) -> GitCommandBuilder {
        GitCommandBuilder::new(Some(repo), &self.deps.installation)
    }

    /// Runs a built command, refining a generic failure with `rules`.
    ///
    /// # Errors
    ///
    /// The executor's error (refined by `rules`), or the cancellation reason before spawning.
    pub async fn run(
        &self,
        b: GitCommandBuilder,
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

    /// Runs a command for its effect only.
    ///
    /// # Errors
    ///
    /// As [`Self::run`].
    pub async fn exec(
        &self,
        b: GitCommandBuilder,
        opts: &CallOptions,
        rules: &[Refinement],
    ) -> Result<()> {
        self.run(b, opts, rules).await.map(|_| ())
    }

    /// Some commands (`git stash`) fail without a word when `index.lock` exists; a generic
    /// failure while the lock file is present is reported as `IndexLocked`.
    ///
    /// # Errors
    ///
    /// `r`'s error, recoded to `IndexLocked` in that case.
    pub async fn explain_silent_lock<T: Send>(
        &self,
        repo: &RepositoryInfo,
        r: Result<T>,
        opts: &CallOptions,
    ) -> Result<T> {
        let error = match r {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        if error.code() != ErrorCode::GitFailed || !stderr_of(&error).trim().is_empty() {
            return Err(error);
        }
        let lock = self.path.join(&[repo.git_dir.as_str(), "index.lock"]);
        if !self.fs().exists(Path::new(&lock), opts).await {
            return Err(error);
        }
        Err(recode(
            &error,
            ErrorCode::IndexLocked,
            "error.git.indexLockPresent",
            "Another git process holds the index lock.",
            Vec::new(),
        ))
    }

    /// The commit HEAD points at, or `None` when HEAD is unborn.
    ///
    /// # Errors
    ///
    /// The git failure, or `ParseError` for unexpected output.
    pub async fn head_oid(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<Option<Oid>> {
        let rev = Revspec::parse("HEAD^{commit}")?;
        let out = self
            .run(
                self.git(repo)
                    .sub("rev-parse")
                    .flag("-q")
                    .flag("--verify")
                    .rev(&rev)
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        if out.exit_code != 0 {
            return Ok(None);
        }
        oid_from_output(&out, "rev-parse").map(Some)
    }

    /// Where HEAD points (branch, detached or unborn).
    ///
    /// # Errors
    ///
    /// The git failure, or `ParseError` for unexpected output.
    pub async fn read_head(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<HeadState> {
        let sym = self
            .run(
                self.git(repo)
                    .sub("symbolic-ref")
                    .flag("-q")
                    .arg("HEAD")
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        let oid = self.head_oid(repo, opts).await?;
        let ref_text = if sym.exit_code == 0 {
            text(&sym.stdout).trim().to_owned()
        } else {
            String::new()
        };
        // symbolic-ref printed the full name of the branch HEAD points at (validated by git).
        let ref_name = if ref_text.is_empty() {
            None
        } else {
            Some(RefName::parse(&ref_text)?)
        };
        let kind = match (&ref_name, &oid) {
            (_, None) => HeadKind::Unborn,
            (None, Some(_)) => HeadKind::Detached,
            (Some(_), Some(_)) => HeadKind::Branch,
        };
        Ok(HeadState {
            kind,
            ref_name,
            oid,
        })
    }

    /// One ref as `for-each-ref` reports it (annotation included for tags).
    ///
    /// # Errors
    ///
    /// `NotFound` when the ref does not exist, the git failure, or `ParseError`.
    pub async fn read_ref(
        &self,
        repo: &RepositoryInfo,
        name: &RefName,
        opts: &CallOptions,
    ) -> Result<Ref> {
        let enrich: &[RefEnrichName] = if name.as_str().starts_with("refs/tags/") {
            &[RefEnrichName::Annotation]
        } else {
            &[]
        };
        let spec = FormatSpec::for_each_ref(
            &format_capabilities(&self.deps.installation.capabilities),
            enrich,
        );
        let out = self
            .run(
                self.git(repo)
                    .sub("for-each-ref")
                    .opt("--format", &spec.format)
                    .ref_name(name),
                opts,
                &[],
            )
            .await?;
        let parsed = ForEachRefParser::new(&spec.atoms)?.parse_all(&out.stdout)?;
        parsed.into_iter().find(|r| &r.name == name).ok_or_else(|| {
            engine_error(
                ErrorCode::NotFound,
                "error.write.refMissing",
                "The reference {ref} does not exist.",
                Vec::new(),
                &[("ref", MessageParam::from(name.as_str()))],
            )
        })
    }

    /// The stash entries, `stash@{0}` first (empty when there is no stash).
    ///
    /// # Errors
    ///
    /// The git failure, or `ParseError`.
    pub async fn stash_list(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<StashRef>> {
        let spec = FormatSpec::stash_list();
        let out = self
            .run(
                self.git(repo)
                    .sub("stash list")
                    .flag("-z")
                    .opt("--format", &spec.format),
                opts,
                &[],
            )
            .await?;
        StashListParser::new().parse_all(&out.stdout)
    }
}
