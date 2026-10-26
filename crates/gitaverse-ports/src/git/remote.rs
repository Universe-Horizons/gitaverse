//! Remote port (architecture.md §5, implementation-plan.md M-25): remotes, `ls-remote`, fetch,
//! push, clone, LFS facts, progress events and the askpass session.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/git-cli-engine/src/remote/types.ts`, where TypeScript declares it next to its
//! implementation. The structural copies in `packages/application/src/remote/ports.ts`
//! (`RemotePort`, `AskpassStarterPort`) are the same trait here; its `PullMergePort` and
//! `PullRebasePort` subsets are [`MergePort`](crate::MergePort) and
//! [`RebasePort`](crate::RebasePort).
//!
//! Network commands ([`RemotePort::ls_remote`], [`RemotePort::fetch`], [`RemotePort::push`],
//! [`RemotePort::clone_repository`]) run with cancellation class `kill` and honour
//! [`NetworkOptions`] (askpass, stall watchdog, proxy). When killed they apply the stale lock
//! policy: lock files that appeared after the spawn inside the command's scope are removed once
//! the process tree is gone; pre-existing locks are never touched. Configuration commands
//! (`add`, `remove`, `rename`, `set_url`) are local writes (`queued-only`).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::{Oid, RepoPath, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Result, ResultStream, Secret};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------------------------------

/// The phases git reports with `--progress` (the `progress.c` titles), plus `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgressPhase {
    /// `Enumerating objects`.
    Enumerating,
    /// `Counting objects`.
    Counting,
    /// `Compressing objects`.
    Compressing,
    /// `Receiving objects`.
    Receiving,
    /// `Resolving deltas`.
    Resolving,
    /// `Unpacking objects`.
    Unpacking,
    /// `Writing objects`.
    Writing,
    /// `Updating files` (checkout after a clone).
    CheckingOut,
    /// `Checking connectivity`.
    Connectivity,
    /// `Filtering content` (LFS and other filters).
    Filtering,
    /// Any other meter.
    Other,
}

impl ProgressPhase {
    /// Every phase, in the TypeScript `progressPhases` order.
    pub const ALL: [Self; 11] = [
        Self::Enumerating,
        Self::Counting,
        Self::Compressing,
        Self::Receiving,
        Self::Resolving,
        Self::Unpacking,
        Self::Writing,
        Self::CheckingOut,
        Self::Connectivity,
        Self::Filtering,
        Self::Other,
    ];
}

/// Where a progress line came from: our git (`Local`) or the server (`remote: ` sideband).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgressSource {
    /// Printed by the local git.
    Local,
    /// Relayed from the server (`remote: `).
    Remote,
}

/// One progress meter update (`Receiving objects:  40% (2/5), 1.20 MiB | 600.00 KiB/s`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressUpdate {
    /// Where the line came from.
    pub source: ProgressSource,
    /// The meter's phase.
    pub phase: ProgressPhase,
    /// The meter title as git printed it (`Receiving objects`).
    pub title: String,
    /// Items done so far.
    pub current: u64,
    /// Item total; `None` for count-only meters (`Enumerating objects: 5`).
    pub total: Option<u64>,
    /// 0..=100 when git printed a percentage.
    pub percent: Option<u8>,
    /// Transferred bytes when git printed a throughput (`1.20 MiB`), rounded to whole bytes.
    pub bytes: Option<u64>,
    /// Throughput in bytes per second when printed, rounded to whole bytes.
    pub bytes_per_second: Option<u64>,
    /// True for the final line of a meter (`, done.`).
    pub done: bool,
}

/// A non-meter line on stderr (ref summary, `remote:` text, hints, warnings), redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressMessage {
    /// Where the line came from.
    pub source: ProgressSource,
    /// The redacted text.
    pub text: String,
}

/// What a network operation streams (TS `ProgressUpdate | ProgressMessage`, tagged by `kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProgressEvent {
    /// A meter update.
    Progress(ProgressUpdate),
    /// Any other line.
    Message(ProgressMessage),
}

/// A running network command: a stream of [`ProgressEvent`]s plus its typed `result`.
///
/// The command starts at once, whether or not the stream is polled: progress is buffered in a
/// bounded queue that coalesces meter updates (messages are kept), so an ignored stream never
/// blocks git while `result` is awaited. `result` settles when git has exited and the outcome
/// was interpreted. Rust futures are lazy: the command advances while `result` or `progress` is
/// polled, or always when the implementation runs a background driver (the git CLI engine
/// does when its host gives it a task spawner); without one, dropping both before the end
/// kills the command without its post-kill cleanup.
/// `progress.cancel()` (or dropping the stream, or cancelling the call's token) kills the
/// process tree (cancellation class `kill`); `progress.completion()` is then `Err(Cancelled)`
/// and `result` is `Err(Cancelled)` unless git had already finished.
///
/// TypeScript's `NetworkOperation<R> extends ResultStream<ProgressEvent>` becomes a struct with
/// public fields, so the stream and the result can move to different consumers.
pub struct NetworkOperation<R> {
    /// Progress events; `completion()` reports how the command ended.
    pub progress: ResultStream<ProgressEvent>,
    /// The interpreted outcome, settled once git exited.
    pub result: BoxFuture<'static, Result<R>>,
}

impl<R> fmt::Debug for NetworkOperation<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkOperation")
            .field("progress", &self.progress)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------------------------
// Askpass
// ---------------------------------------------------------------------------------------------

/// What git or ssh asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AskpassKind {
    /// `Username for '<url>':`.
    Username,
    /// `Password for '<url>':` or `user@host's password:`.
    Password,
    /// `Enter passphrase for key '<path>':`.
    Passphrase,
    /// An ssh host key confirmation.
    HostKey,
    /// Anything else.
    Other,
}

/// One credential prompt relayed from git (or ssh) through the askpass helper. Every text is
/// redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskpassRequest {
    /// What was asked for.
    pub kind: AskpassKind,
    /// The prompt text, redacted (URL credentials removed), at most 4 KiB.
    pub prompt: String,
    /// The URL from `Username for '<url>'` / `Password for '<url>'`, redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Host name parsed from `url`, or from `user@host's password:`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// User name from `Password for 'https://user@host'` or `user@host's password:`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Key file from `Enter passphrase for key '<path>':`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
}

/// Answers one prompt: `Ok(Some(secret))` answers, `Ok(None)` declines (git then fails with
/// `AuthFailed`), and `Err` likewise declines. The token is cancelled when the session is
/// released, the helper disconnects or the request timed out (TS `{ signal }`).
pub type AskpassHandler = Arc<
    dyn Fn(AskpassRequest, CancellationToken) -> BoxFuture<'static, Result<Option<Secret>>>
        + Send
        + Sync,
>;

/// A started askpass bridge: the environment to give git (through
/// [`NetworkOptions::askpass`]) and the number of prompts waiting for the handler (the network
/// watchdog never kills while one is pending).
///
/// TS `release()` is `Drop`: dropping the last reference stops the listener and deletes the
/// helper files.
pub trait AskpassSession: Send + Sync {
    /// The variables that route git's and ssh's prompts to this session (`GIT_ASKPASS`,
    /// `SSH_ASKPASS`, ...). They carry no secret.
    fn env(&self) -> &BTreeMap<String, String>;

    /// Prompts currently waiting for the handler.
    fn pending(&self) -> usize;
}

/// Starts askpass sessions (the `AskpassBridge` of the remote engine). TS
/// `AskpassStarterPort` of `packages/application/src/remote/ports.ts`.
pub trait AskpassStarterPort: Send + Sync {
    /// Starts a session whose prompts go to `handler`.
    ///
    /// # Errors
    ///
    /// `Io` when the helper files or the listener cannot be created, `Cancelled` / `Timeout`
    /// from `opts`.
    fn start<'a>(
        &'a self,
        handler: AskpassHandler,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<dyn AskpassSession>>>;
}

// ---------------------------------------------------------------------------------------------
// Options shared by network commands
// ---------------------------------------------------------------------------------------------

/// Per-command proxy and TLS trust (F-084). Credentials never appear here (askpass asks).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySettings {
    /// `http(s)://host:port` (or `socks5://`) without userinfo; sets `http_proxy` and
    /// `https_proxy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Comma-separated host list for `no_proxy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_proxy: Option<String>,
    /// Absolute path of a PEM bundle; sets `GIT_SSL_CAINFO`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_info: Option<PathBuf>,
}

/// The network watchdog: kill a command when neither stdout nor stderr produced anything for
/// this long and no askpass prompt is pending (`Err(Timeout)` with
/// `details.reason = "networkStalled"`). TS `stallTimeoutMs?: number` (`Infinity` disables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StallTimeout {
    /// The engine's default (120 s). TS: absent.
    #[default]
    EngineDefault,
    /// This limit.
    After(Duration),
    /// No watchdog. TS: `Infinity`.
    Disabled,
}

/// Options of every command that talks to a remote (TS `NetworkOptions extends CallOptions`;
/// the call options are the separate last parameter).
#[derive(Clone, Default)]
pub struct NetworkOptions {
    /// Credential prompts go to this session (from [`AskpassStarterPort::start`]).
    pub askpass: Option<Arc<dyn AskpassSession>>,
    /// The stall watchdog.
    pub stall_timeout: StallTimeout,
    /// Proxy and TLS trust.
    pub proxy: Option<ProxySettings>,
}

impl fmt::Debug for NetworkOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkOptions")
            .field(
                "askpass",
                &self.askpass.as_ref().map(|session| session.pending()),
            )
            .field("stall_timeout", &self.stall_timeout)
            .field("proxy", &self.proxy)
            .finish()
    }
}

// ---------------------------------------------------------------------------------------------
// Remotes
// ---------------------------------------------------------------------------------------------

/// A configured remote (`remote.<name>.*`). URLs are redacted (`credentials_in_url` tells).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    /// The remote's name.
    pub name: String,
    /// `remote.<name>.url`, or `None` when only push URLs are configured.
    pub fetch_url: Option<String>,
    /// `remote.<name>.pushurl` values; empty when pushes go to `fetch_url`.
    pub push_urls: Vec<String>,
    /// `remote.<name>.fetch` refspecs.
    pub fetch_refspecs: Vec<String>,
    /// True when a configured URL embeds userinfo (redacted in the URLs above).
    pub credentials_in_url: bool,
}

/// Input of [`RemotePort::add`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAddOptions {
    /// The new remote's name.
    pub name: String,
    /// Its URL (no credentials).
    pub url: String,
    /// `--no-tags`: never fetch tags from this remote.
    #[serde(default)]
    pub no_tags: bool,
}

/// Input of [`RemotePort::set_url`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSetUrlOptions {
    /// Change the push URL (`--push`) instead of the fetch URL.
    #[serde(default)]
    pub push: bool,
}

/// One ref advertised by a remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRef {
    /// Full name (`refs/heads/main`) or `HEAD`.
    pub name: String,
    /// The advertised object.
    pub oid: Oid,
    /// The commit an annotated tag points at (from the `^{}` line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peeled: Option<Oid>,
    /// Target of a symbolic ref (`HEAD` → `refs/heads/main`) when advertised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symref: Option<String>,
}

/// Options of [`RemotePort::ls_remote`] (TS `LsRemoteOptions extends NetworkOptions`; the
/// network options are a separate parameter).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LsRemoteOptions {
    /// `--heads`.
    #[serde(default)]
    pub heads: bool,
    /// `--tags`.
    #[serde(default)]
    pub tags: bool,
    /// Ref patterns (`refs/heads/feat*`, `main`), matched by git from the tail; empty: every
    /// ref.
    #[serde(default)]
    pub patterns: Vec<String>,
}

/// What `ls-remote` reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LsRemoteResult {
    /// Every advertised ref.
    pub refs: Vec<RemoteRef>,
    /// Where the remote HEAD points (`refs/heads/main`), when advertised.
    pub head: Option<String>,
}

/// Which remotes a fetch contacts (TS `readonly string[] | 'all'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchRemotes {
    /// These remotes, by name.
    Names(Vec<String>),
    /// Every remote (`--all`).
    All,
}

impl Default for FetchRemotes {
    fn default() -> Self {
        Self::Names(Vec::new())
    }
}

/// Input of [`RemotePort::fetch`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FetchOptions {
    /// One or more remote names, or every remote.
    pub remotes: FetchRemotes,
    /// `--prune`: delete remote-tracking refs that no longer exist on the remote (F-082).
    pub prune: bool,
    /// `--prune-tags` (with `prune`): also delete local tags gone from the remote.
    pub prune_tags: bool,
    /// `Some(true)`: `--tags`; `Some(false)`: `--no-tags`; `None`: git's default.
    pub tags: Option<bool>,
    /// Explicit refspecs (only with a single remote); empty: the configured ones.
    pub refspecs: Vec<String>,
    /// `--depth=<n>` (shallow fetch).
    pub depth: Option<u32>,
    /// `--unshallow`.
    pub unshallow: bool,
}

/// How a ref changed in the local repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefChangeKind {
    /// The ref is new.
    Created,
    /// The ref moved.
    Updated,
    /// The ref is gone.
    Deleted,
}

/// One local ref that a fetch or push created, moved or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefChange {
    /// Full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// What happened.
    pub kind: RefChangeKind,
    /// Value before (`None` when created).
    pub from: Option<Oid>,
    /// Value after (`None` when deleted).
    pub to: Option<Oid>,
}

/// Outcome of a fetch: the local refs that changed (from before/after snapshots).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResult {
    /// The changed refs.
    pub updates: Vec<RefChange>,
}

/// The expected remote value of a [`Lease`] (TS `expect?: Oid | null`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum LeaseExpect {
    /// The remote-tracking ref's value (TS: absent).
    #[default]
    TrackingRef,
    /// The remote ref must not exist (TS `null`).
    Absent,
    /// The remote ref must have this value.
    Oid(Oid),
}

/// An expected remote value for `--force-with-lease=<ref>:<expect>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lease {
    /// Remote ref (`refs/heads/main` or `main`).
    pub ref_name: String,
    /// The required current value.
    pub expect: LeaseExpect,
}

/// `--force-with-lease` of a push (TS `forceWithLease?: boolean | readonly Lease[]`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ForceWithLease {
    /// No forcing (TS absent or `false`).
    #[default]
    Off,
    /// `--force-with-lease`: expect the remote-tracking refs (TS `true`).
    TrackingRefs,
    /// One explicit lease per ref.
    Leases(Vec<Lease>),
}

/// Input of [`RemotePort::push`].
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per git option, as in the TypeScript option record"
)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PushOptions {
    /// The remote's name.
    pub remote: String,
    /// Refspecs (`main`, `HEAD:refs/heads/x`, `+a:b`, `:gone`); may be empty with `tags`.
    pub refspecs: Vec<String>,
    /// Lease-protected forcing.
    pub force_with_lease: ForceWithLease,
    /// `--force-if-includes` (with a lease).
    pub force_if_includes: bool,
    /// `-u`: record the upstream of each pushed branch.
    pub set_upstream: bool,
    /// `--tags`: push every tag as well.
    pub tags: bool,
    /// `--follow-tags`: push annotated tags reachable from the pushed commits.
    pub follow_tags: bool,
    /// `--delete`: the refspecs name remote refs to delete.
    pub delete: bool,
    /// `--atomic`: all refs or none.
    pub atomic: bool,
    /// `--no-verify`: skip the `pre-push` hook.
    pub no_verify: bool,
}

/// Status of one ref in a push (git's porcelain flag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PushRefStatus {
    /// ` `: fast-forward.
    FastForward,
    /// `+`: forced update.
    Forced,
    /// `*`: new ref.
    Created,
    /// `-`: deleted ref.
    Deleted,
    /// `=`: up to date.
    UpToDate,
    /// `!`: rejected.
    Rejected,
}

/// Why the remote or git refused one ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PushRejection {
    /// `stale info` (a lease failed).
    StaleInfo,
    /// `non-fast-forward`.
    NonFastForward,
    /// `fetch first`.
    FetchFirst,
    /// `already exists`.
    AlreadyExists,
    /// `remote rejected` (a hook or a server rule).
    RemoteRejected,
    /// Anything else.
    Other,
}

/// One line of `git push --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRefUpdate {
    /// Local side (`refs/heads/main`, `HEAD`), `None` for a deletion.
    pub src: Option<String>,
    /// Remote side.
    pub dst: String,
    /// The porcelain flag.
    pub status: PushRefStatus,
    /// `abc..def` / `abc...def` summary or the bracketed text.
    pub summary: String,
    /// Why the ref was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<PushRejection>,
    /// Reason in parentheses (`stale info`, `pre-receive hook declined`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Outcome of a push. When some refs were rejected the operation's `result` is an `Err`
/// (`StaleInfo`, `NonFastForward`, `HookRejected`, ...) whose `details.updates` lists every
/// ref (the accepted ones were pushed: git does not roll back without `atomic`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushResult {
    /// One entry per ref.
    pub updates: Vec<PushRefUpdate>,
}

/// Partial-clone object filter (TS `'blob:none' | 'tree:0' | { blobLimitBytes }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloneFilter {
    /// `blob:none` (blobless).
    BlobNone,
    /// `tree:0` (treeless).
    TreeZero,
    /// `blob:limit=<n>`.
    BlobLimit {
        /// Largest blob fetched eagerly, in bytes.
        blob_limit_bytes: u64,
    },
}

/// Input of [`RemotePort::clone_repository`].
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per git option, as in the TypeScript option record"
)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CloneOptions {
    /// `--depth=<n>`.
    pub depth: Option<u32>,
    /// `--shallow-since`: Unix seconds.
    pub since: Option<i64>,
    /// `--single-branch`.
    pub single_branch: bool,
    /// `--branch=<name>`: branch or tag to check out.
    pub branch: Option<String>,
    /// Partial clone.
    pub filter: Option<CloneFilter>,
    /// Sparse checkout in cone mode with these directories (repository-relative). `None`: no
    /// sparse checkout. `Some(vec![])` is a sparse request without paths, which the engine
    /// refuses (`InvalidArgument`), as TypeScript's `sparsePaths: []` is.
    pub sparse_paths: Option<Vec<String>>,
    /// `--recurse-submodules`.
    pub recurse_submodules: bool,
    /// `--bare`.
    pub bare: bool,
    /// `--no-checkout`.
    pub no_checkout: bool,
    /// Name of the remote (`--origin`); `origin` when `None`.
    pub origin: Option<String>,
    /// `--no-tags`.
    pub no_tags: bool,
    /// `GIT_LFS_SKIP_SMUDGE=1`: leave LFS pointer files instead of downloading content.
    pub lfs_skip_smudge: bool,
}

/// The clone strategies a clone combined (Strategy pattern of the remote engine).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloneKind {
    /// Full history.
    Full,
    /// `--depth` or `--shallow-since`.
    Shallow,
    /// `--filter`.
    Partial,
    /// Sparse checkout.
    Sparse,
    /// `--bare`.
    Bare,
}

/// Outcome of a clone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneResult {
    /// The new repository (worktree root, or the bare directory).
    pub path: RepoPath,
    /// The strategies combined.
    pub kinds: Vec<CloneKind>,
}

/// What the engine can tell about Git LFS in a repository without running `git lfs`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LfsStatus {
    /// The LFS filter is configured (`filter.lfs.process` or `filter.lfs.smudge`).
    pub installed: bool,
    /// The worktree's root `.gitattributes` routes paths through `filter=lfs`.
    pub tracked: bool,
    /// The `filter=lfs` patterns of that `.gitattributes`.
    pub patterns: Vec<String>,
}

/// Remote operations over the git CLI (F-068 basics, F-071–F-073, F-076–F-082, F-084).
pub trait RemotePort: Send + Sync {
    /// Remotes in configuration order.
    ///
    /// # Errors
    ///
    /// `NotARepository`, `GitFailed`, `Cancelled` / `Timeout` from `opts`.
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>>;

    /// `git remote add`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (bad name, URL with credentials or a forbidden transport),
    /// `PreconditionFailed` (`reason: alreadyExists`).
    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a RemoteAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>>;

    /// `git remote remove` (also deletes its remote-tracking refs).
    ///
    /// # Errors
    ///
    /// `NotFound` when the remote does not exist.
    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// `git remote rename` (moves refs and upstream configuration).
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument`, `PreconditionFailed` (`alreadyExists`).
    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        from: &'a str,
        to: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>>;

    /// `git remote set-url [--push]`.
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument` (credentials in the URL, forbidden transport).
    fn set_url<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        url: &'a str,
        set_url: &'a RemoteSetUrlOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>>;

    /// `git ls-remote --symref` against a remote name (needs `repo`) or a URL (`repo` may be
    /// `None`).
    ///
    /// # Errors
    ///
    /// `AuthFailed`, `Io` (network failures, retryable), `NotFound` (no such remote),
    /// `GitFailed`, `Timeout` (stalled), `Cancelled`.
    fn ls_remote<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        remote_or_url: &'a str,
        ls: &'a LsRemoteOptions,
        network: &'a NetworkOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>>;

    /// `git fetch --progress`.
    fn fetch(
        &self,
        repo: &RepositoryInfo,
        fetch: &FetchOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<FetchResult>;

    /// `git push --progress --porcelain`.
    fn push(
        &self,
        repo: &RepositoryInfo,
        push: &PushOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<PushResult>;

    /// `git clone --progress` into `dest` (absolute; missing or an empty directory). A failed
    /// or killed clone removes what it created. TS `clone` (renamed: `clone` would be shadowed
    /// by `Clone::clone` on `Arc<dyn RemotePort>`).
    fn clone_repository(
        &self,
        url: &str,
        dest: &Path,
        clone: &CloneOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<CloneResult>;

    /// Additive (LFS basics): whether LFS is configured and used, read without `git lfs`.
    ///
    /// # Errors
    ///
    /// `NotARepository`, `Io`, `Cancelled` / `Timeout` from `opts`.
    fn lfs_status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_events_serialise_tagged_by_kind_with_the_ts_phase_names() {
        let update = ProgressEvent::Progress(ProgressUpdate {
            source: ProgressSource::Remote,
            phase: ProgressPhase::CheckingOut,
            title: "Updating files".to_owned(),
            current: 2,
            total: Some(5),
            percent: Some(40),
            bytes: None,
            bytes_per_second: None,
            done: false,
        });
        let json = serde_json::to_value(&update).unwrap();
        assert_eq!(json["kind"], "progress");
        assert_eq!(json["phase"], "checkingOut");
        assert_eq!(json["source"], "remote");
        assert_eq!(json["bytesPerSecond"], serde_json::Value::Null);
        let back: ProgressEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back, update);

        let message = ProgressEvent::Message(ProgressMessage {
            source: ProgressSource::Local,
            text: "hint".to_owned(),
        });
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(json["kind"], "message");
        assert_eq!(ProgressPhase::ALL.len(), 11);
    }

    #[test]
    fn ref_changes_use_the_ts_ref_key_and_options_default_to_git_defaults() {
        let change = RefChange {
            ref_name: "refs/heads/main".to_owned(),
            kind: RefChangeKind::Deleted,
            from: None,
            to: None,
        };
        let json = serde_json::to_value(&change).unwrap();
        assert_eq!(json["ref"], "refs/heads/main");
        assert_eq!(json["kind"], "deleted");
        let network = NetworkOptions::default();
        assert_eq!(network.stall_timeout, StallTimeout::EngineDefault);
        assert!(format!("{network:?}").contains("askpass: None"));
        assert_eq!(PushOptions::default().force_with_lease, ForceWithLease::Off);
        assert_eq!(Lease::default().expect, LeaseExpect::TrackingRef);
        assert_eq!(
            FetchOptions::default().remotes,
            FetchRemotes::Names(Vec::new())
        );
    }
}
