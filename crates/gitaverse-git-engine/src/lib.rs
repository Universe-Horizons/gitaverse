//! Gitaverse git engine (layer L4): one dependency for hosts that need the whole git CLI
//! engine.
//!
//! Port of the barrel `packages/git-cli-engine/src/index.ts`, which re-exports the five module
//! barrels (`read`, `write`, `remote`, `rewrite`, `blame`) and assembles nothing itself. The
//! TypeScript package is split into one crate per module (rust-port-plan.md §2) so that the
//! modules can be ported in parallel; this facade re-exports each crate as a module, plus, at
//! the root, the items each TypeScript module barrel exports (TS `export * from
//! './<module>/index.js'`):
//!
//! | TS module barrel | Root re-exports |
//! |---|---|
//! | `read/index.ts` | [`create_git_cli_read_engine`], [`GitCliReadEngine`], [`GitCliReadEngineDeps`] |
//! | `write/index.ts` | [`create_git_cli_write_engine`], [`GitCliWriteEngineDeps`], [`PoolRegistry`] |
//! | `remote/index.ts` | [`create_git_cli_remote_engine`], [`RemoteEngine`], [`GitCliRemoteEngineDeps`], [`PoolDisposalPolicy`], [`ProgressParser`], [`AskpassBridge`], [`AskpassBridgeSession`], [`AskpassBridgeDeps`], [`classify_prompt`]; the port types ([`RemotePort`], [`NetworkOperation`], [`CloneOptions`], [`ProgressEvent`] and the rest of `types.ts`, defined in `gitaverse-ports` and re-exported by `gitaverse-git-remote`; TS `progressPhases` is [`ProgressPhase::ALL`]) |
//! | `rewrite/index.ts` | [`create_git_cli_rewrite_engine`], [`RewriteEngine`], [`GitCliRewriteEngineDeps`], [`EditorBridge`], [`SequenceEditorBridge`], [`BridgeSession`], [`render_rebase_todo`], [`RenderedRebaseTodo`], [`parse_merge_tree_output`], [`parse_unmerged_entries`], [`MergeTreeOutput`]; the port types ([`MergePort`], [`RebasePort`], [`ConflictPort`], [`MergeOutcome`] and the rest of `types.ts`, defined in `gitaverse-ports` and re-exported by `gitaverse-git-rewrite`) |
//! | `blame/index.ts` | [`create_git_cli_blame`], [`GitCliBlame`], [`GitCliBlameDeps`], [`BlameCli`], [`blame_command`], [`BlameCache`], [`CachingBlamePort`], [`DEFAULT_BLAME_CACHE_BYTES`], [`BlamePorcelainParser`]; the port types [`BlamePort`], [`BlameHunk`], [`BlameOptions`] (defined in `gitaverse-ports`, re-exported by `gitaverse-git-blame`) |
//!
//! Engine-internal modules (`read::internal`, `write::internal`) and the test helpers behind the
//! `test-support` features stay reachable only through the module re-exports, as in TypeScript
//! where they were never part of the barrel. So do the Rust-only root items of the module crates
//! (for example `remote::run_askpass_helper`, the entry point of the `gitaverse-askpass` binary
//! that hosts ship next to their executable, and `rewrite::expand_tool_args`).

pub use gitaverse_git_blame as blame;
pub use gitaverse_git_read as read;
pub use gitaverse_git_remote as remote;
pub use gitaverse_git_rewrite as rewrite;
pub use gitaverse_git_write as write;

pub use gitaverse_git_blame::{
    BlameCache, BlameCli, BlameHunk, BlameOptions, BlamePorcelainParser, BlamePort,
    CachingBlamePort, DEFAULT_BLAME_CACHE_BYTES, GitCliBlame, GitCliBlameDeps, blame_command,
    create_git_cli_blame,
};
pub use gitaverse_git_read::{GitCliReadEngine, GitCliReadEngineDeps, create_git_cli_read_engine};
pub use gitaverse_git_remote::{
    AskpassBridge, AskpassBridgeDeps, AskpassBridgeSession, AskpassHandler, AskpassKind,
    AskpassRequest, AskpassSession, AskpassStarterPort, CloneFilter, CloneKind, CloneOptions,
    CloneResult, FetchOptions, FetchRemotes, FetchResult, ForceWithLease, GitCliRemoteEngineDeps,
    Lease, LeaseExpect, LfsStatus, LsRemoteOptions, LsRemoteResult, NetworkOperation,
    NetworkOptions, PoolDisposalPolicy, ProgressEvent, ProgressMessage, ProgressParser,
    ProgressPhase, ProgressSource, ProgressUpdate, ProxySettings, PushOptions, PushRefStatus,
    PushRefUpdate, PushRejection, PushResult, RefChange, RefChangeKind, Remote, RemoteAddOptions,
    RemoteEngine, RemotePort, RemoteRef, RemoteSetUrlOptions, StallTimeout, classify_prompt,
    create_git_cli_remote_engine,
};
pub use gitaverse_git_rewrite::{
    AutostashOutcome, BridgeSession, CherryPickOptions, CherryPickPort, ConflictEntry,
    ConflictEntryType, ConflictPort, ConflictSide, ConflictStages, EditorBridge, FastForwardMode,
    FixupMessage, GitCliRewriteEngineDeps, MergeMessage, MergeOptions, MergeOutcome, MergePort,
    MergePreview, MergeToolCommand, MergeToolPort, MergeToolResult, MergeTreeOutput,
    RebaseCommitAction, RebaseCommitItem, RebaseMerges, RebasePort, RebaseRange,
    RebaseStartOptions, RebaseTodo, RebaseTodoItem, RenderedRebaseTodo, RewriteEngine,
    SequenceEditorBridge, SequenceOutcome, SequencerPort, SequencerState, StageContent, StageInfo,
    StageReadOptions, StopReason, StoppedOutcome, create_git_cli_rewrite_engine,
    parse_merge_tree_output, parse_unmerged_entries, render_rebase_todo,
};
pub use gitaverse_git_write::{GitCliWriteEngineDeps, PoolRegistry, create_git_cli_write_engine};
