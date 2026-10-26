//! Gitaverse remote engine (layer L4): the git CLI implementation of `RemotePort` (remotes,
//! `ls-remote`, fetch, push, clone, LFS facts), the progress parser and the askpass bridge
//! (`AskpassStarterPort`).
//!
//! Port of `packages/git-cli-engine/src/remote` (module M-25), see
//! `docs/management/rust-port-plan.md` (wave 2, engine split). The port traits and records are
//! in `gitaverse-ports` (wave 2 port consolidation). Depends on `gitaverse-git-write` for its
//! `PoolRegistry` and the stderr refinement helpers, as TS `remote/internal/context.ts` imports
//! `PoolRegistry` from `write/index.ts`. Deviations from TypeScript are listed in this crate's
//! `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `createGitCliRemoteEngine(deps)` → `{ remote }` | [`create_git_cli_remote_engine`] → [`RemoteEngine`] |
//! | `GitCliRemoteEngineDeps`, `PoolDisposalPolicy` | [`GitCliRemoteEngineDeps`] (no logger: `tracing`), [`PoolDisposalPolicy`] |
//! | `NetworkOperation<R>` (eager, buffered) | `gitaverse_ports::NetworkOperation` built by the engine (see below) |
//! | `ProgressParser`, `parseProgressLine` | [`ProgressParser`] (a `StreamingParser`), [`parse_progress_line`] |
//! | `AskpassBridge`, `AskpassBridgeSession`, `classifyPrompt` | [`AskpassBridge`] (also an `AskpassStarterPort`), [`AskpassBridgeSession`], [`classify_prompt`] |
//! | the `askpass.cjs` helper script run by Node | the `gitaverse-askpass` binary of this crate, or a host's own executable calling [`run_askpass_helper`] |
//!
//! Notes carried over from the TypeScript module (see `remote/index.ts`):
//!
//! 1. `fetch`, `push` and `clone_repository` return a `NetworkOperation`: a progress stream
//!    plus the typed `result`. The command starts when the operation is created; progress is
//!    buffered (at most 256 events, meter updates coalesced first), so ignoring it never
//!    blocks git. No task is spawned: whoever awaits `result`, iterates `progress` or awaits
//!    its completion drives the command. Cancelling or dropping `progress` before its end, or
//!    cancelling the call's token, kills the process tree (cancellation class `kill`).
//! 2. Push rejections: the per-ref rows of `push --porcelain` are rendered back into git's
//!    human table and classified by the shared `StderrClassifier` (`StaleInfo`,
//!    `NonFastForward`, `HookRejected`); the error's `details.updates` lists every ref.
//! 3. Pools are closed before a fetch per [`PoolDisposalPolicy`] (default: on Windows only).
//! 4. Stale lock policy after a kill (`Cancelled`/`Timeout`): within the command's scope
//!    (`refs/**`, `packed-refs.lock`, `shallow.lock`, `config.lock`), lock files that did not
//!    exist before the spawn and were written after it are removed once the killed process
//!    group has exited. A failed or killed clone removes its destination instead.
//! 5. The watchdog timer starts when the command is submitted, so scheduler queueing counts
//!    toward the stall timeout.
//!
//! Known dependency limitations (as in TypeScript): git-exec refuses every argv value that
//! `redact` would change, so `https://user@host/x` cannot be added, cloned or listed by URL
//! (refused up front with `reason: urlUserinfo`; existing remotes with such URLs work by
//! name); `lfs` is not an allowed subcommand (LFS support is `lfs_status`, `filtering`
//! progress and `lfs_skip_smudge`); `remote set-head` is not an allowed `remote` action.

// Tests assert emptiness and single variants plainly (as in gitaverse-testing).
#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        clippy::match_wildcard_for_single_variants,
        clippy::format_collect,
        reason = "plain assertions in tests"
    )
)]

mod askpass;
mod clone;
mod context;
mod engine;
mod fetch;
mod lfs;
mod locks;
mod ls_remote;
mod network;
mod operation;
mod progress;
mod push;
mod remotes;
mod validate;

#[cfg(test)]
mod clone_tests;
#[cfg(test)]
mod fetch_tests;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod ls_remote_tests;
#[cfg(test)]
mod props;
#[cfg(test)]
mod push_tests;
#[cfg(test)]
mod remotes_tests;

pub use askpass::{
    ASKPASS_SOCKET_ENV, ASKPASS_TIMEOUT_ENV, ASKPASS_TOKEN_ENV, AskpassBridge, AskpassBridgeDeps,
    AskpassBridgeSession, AskpassRuntime, TaskSpawner, classify_prompt, launcher_script,
    run_askpass_helper,
};
pub use context::{GitCliRemoteEngineDeps, PoolDisposalPolicy};
pub use engine::{RemoteEngine, create_git_cli_remote_engine};
pub use ls_remote::parse_ls_remote;
pub use progress::{MAX_PROGRESS_LINE_BYTES, ProgressParser, parse_progress_line};
pub use push::parse_push_porcelain;

// The port types of the TS barrel (`remote/index.ts` exports them from `types.ts`); they are
// defined in `gitaverse-ports` (rust-port-plan.md §3) and re-exported here, as
// `gitaverse-git-blame` does for the blame port. TS `progressPhases` is `ProgressPhase::ALL`.
pub use gitaverse_ports::{
    AskpassHandler, AskpassKind, AskpassRequest, AskpassSession, AskpassStarterPort, CloneFilter,
    CloneKind, CloneOptions, CloneResult, FetchOptions, FetchRemotes, FetchResult, ForceWithLease,
    Lease, LeaseExpect, LfsStatus, LsRemoteOptions, LsRemoteResult, NetworkOperation,
    NetworkOptions, ProgressEvent, ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate,
    ProxySettings, PushOptions, PushRefStatus, PushRefUpdate, PushRejection, PushResult, RefChange,
    RefChangeKind, Remote, RemoteAddOptions, RemotePort, RemoteRef, RemoteSetUrlOptions,
    StallTimeout,
};
