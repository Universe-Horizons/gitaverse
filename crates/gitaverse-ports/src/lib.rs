//! Gitaverse ports (layer L2): the traits every adapter and service compiles against. Traits
//! and their value types only; the one function is [`engine_has`].
//!
//! Port of `packages/ports` (`@gitaverse/ports`, module M-04), see
//! `docs/management/rust-port-plan.md`. Rules: `docs/documentation/rust-coding-standards.md`.
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Shape
//!
//! - **Object-safe traits.** Ports live as `Arc<dyn Port>` in the [`GitEngine`] record, the
//!   composite engine and the fakes, so async methods return the kernel's
//!   [`BoxFuture`](gitaverse_kernel::BoxFuture) and streaming methods a
//!   [`ResultStream`](gitaverse_kernel::ResultStream). Every port is `Send + Sync`, and every
//!   future is `Send`.
//! - **Borrowed arguments.** Async methods take their arguments by reference with the lifetime
//!   of the returned future, so implementations may borrow them; streams are `'static` and copy
//!   what they need.
//! - **`opts: &CallOptions` last** on every asynchronous or cancellable method (TS
//!   `o?: CallOptions`; pass `&CallOptions::default()` where TS omits it). The synchronous
//!   [`ClockPort`], [`EnvPort`], [`DocumentStorePort::watch`] and [`ChildControl`] take none.
//! - **Named option types** for the TypeScript option objects. Optional booleans are `bool`
//!   (absent meant `false`), optional arrays whose absence meant "no restriction" are empty
//!   `Vec`s, and unions become enums ([`DiffSpec`], [`PathSelection`], [`CommitRefs`],
//!   [`DiffParent`], [`CheckoutTarget`], [`UpdatableRef`], [`ExpectedOld`], [`SignMode`]).
//! - **Graph types are the graph crate's.** [`ColumnarBatch`], [`GraphStoreView`],
//!   [`LaneLayoutOptions`], [`LaneRows`]/[`OwnedLaneRows`], [`AuthorTable`] (alias
//!   [`AuthorLookup`]) and [`GraphOrder`] are re-exported from `gitaverse-graph` instead of being declared
//!   structurally as in TypeScript.
//!
//!
//! # Consolidated ports (wave 2)
//!
//! TypeScript declares some ports next to their first implementer or consumer. In Rust every
//! port lives here (rust-port-plan.md §3), so no other crate declares one:
//!
//! | TypeScript source | Rust |
//! |---|---|
//! | `git-cli-engine/src/remote/types.ts` (`RemotePort`), `application/src/remote/ports.ts` (`AskpassStarterPort`) | [`RemotePort`], [`AskpassStarterPort`], [`AskpassSession`], [`NetworkOperation`] and the remote records |
//! | `git-cli-engine/src/rewrite/types.ts` | [`ConflictPort`], [`MergePort`], [`RebasePort`], [`CherryPickPort`], [`SequencerPort`], [`MergeToolPort`] |
//! | `git-cli-engine/src/blame/types.ts`, `api-productivity` `BlameApiPort` | [`BlamePort`] |
//! | `adapter-credentials/src/types.ts` | [`CredentialStorePort`], [`GitCredential`] |
//! | `adapter-pty/src/pty-port.ts`, `application/src/terminal/types.ts` (`TerminalPtyPort`) | [`PtyPort`], [`PtyHandle`] |
//! | `application/src/integrations/ports.ts` (and its copies in `adapter-hosting-*`) | [`HostingProviderPort`], [`ProviderFactory`], [`LoopbackListenerPort`], [`SecureRandomPort`] and the hosting records |
//! | `application/src/settings/launcher.ts` | [`ExternalLauncherPort`] |
//! | `application/src/maintenance/ports.ts` | [`MaintenanceExtrasPort`] |
//! | `application/src/remote/ports.ts` `PullMergePort`, `PullRebasePort` (subsets) | [`MergePort`], [`RebasePort`] |
//!
//! # Contracts
//!
//! TypeScript reserves `@gitaverse/ports/contracts` for contract suites. In Rust a suite
//! asserts and may need fixtures, so the shared suites live in the `gitaverse-testing` test
//! crate (`gitaverse_testing::contracts`), and engine-only suites in the engine crate's tests.
//! This crate ships none.

mod git;
mod hosting;
mod os;

#[cfg(test)]
mod compile_checks;
#[cfg(test)]
mod consolidated_tests;
#[cfg(test)]
mod tree_listing_tests;

pub use git::blame::{BlameHunk, BlameOptions, BlamePort, BlamePrevious};
pub use git::engine::{
    EngineDisposer, EngineMember, GitCapabilities, GitEngine, GitVersion, NoopDisposer, ReadEngine,
    WriteEngine, engine_has,
};
pub use git::graph::{
    AuthorLookup, AuthorTable, ColumnarBatch, GraphLayoutPort, GraphOrder, GraphSourcePort,
    GraphStoreView, LaneLayoutOptions, LaneRows, OwnedLaneRows,
};
pub use git::maintenance_extras::{ExtraTaskOutcome, MaintenanceExtrasPort};
pub use git::queries::{
    CommitQuery, CommitRefs, CommitTextField, DiffParent, DiffSpec, DiffSpecKind,
    FileHistoryOptions, GraphQuery, Pathspec, PathspecMagic, Pickaxe, StatusOptions,
};
pub use git::read_ports::{
    BlobPort, BlobReadOptions, CommitLogPort, ConfigPort, ConfigScope, ContainingRefKind, DiffPort,
    FileHistoryPort, InitOptions, RefEnrichField, RefListOptions, RefsPort,
    RepositoryDiscoveryPort, StatusPort, TreeListing,
};
pub use git::remote::{
    AskpassHandler, AskpassKind, AskpassRequest, AskpassSession, AskpassStarterPort, CloneFilter,
    CloneKind, CloneOptions, CloneResult, FetchOptions, FetchRemotes, FetchResult, ForceWithLease,
    Lease, LeaseExpect, LfsStatus, LsRemoteOptions, LsRemoteResult, NetworkOperation,
    NetworkOptions, ProgressEvent, ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate,
    ProxySettings, PushOptions, PushRefStatus, PushRefUpdate, PushRejection, PushResult, RefChange,
    RefChangeKind, Remote, RemoteAddOptions, RemotePort, RemoteRef, RemoteSetUrlOptions,
    StallTimeout,
};
pub use git::rewrite::{
    AutostashOutcome, CherryPickOptions, CherryPickPort, ConflictEntry, ConflictEntryType,
    ConflictPort, ConflictSide, ConflictStages, FastForwardMode, FixupMessage, MergeMessage,
    MergeOptions, MergeOutcome, MergePort, MergePreview, MergeToolCommand, MergeToolPort,
    MergeToolResult, RebaseCommitAction, RebaseCommitItem, RebaseMerges, RebasePort, RebaseRange,
    RebaseStartOptions, RebaseTodo, RebaseTodoItem, SequenceOutcome, SequencerPort, SequencerState,
    StageContent, StageInfo, StageReadOptions, StopReason, StoppedOutcome,
};
pub use git::write_ports::{
    ApplyPatchOptions, BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions,
    CheckoutOptions, CheckoutTarget, CleanOptions, CommitGraphInfo, CommitGraphWriteOptions,
    CommitOptions, CommitPort, ExpectedOld, GcOptions, HookInfo, HooksPort, MaintenancePort,
    PathSelection, PathSides, ReadTreeOptions, RefUpdatePort, ResetMode, ResetOptions, ResetPort,
    RevertOptions, RevertPort, SignMode, StashApplyOptions, StashApplyPathsOptions, StashPort,
    StashPushOptions, SubmoduleAddOptions, SubmoduleDeinitOptions, SubmodulePort,
    SubmoduleUpdateOptions, TagCreateOptions, TagPort, UpdatableRef, UpstreamOptions,
    WorkingTreePort, WorktreeAddOptions, WorktreePort, WorktreeRemoveOptions, WriteTreeOptions,
};
pub use hosting::provider::{
    HostingForks, HostingIssues, HostingProviderPort, HostingPullRequests, OAuthEndpoints,
    ProviderContext, ProviderFactory, RemotePathInput, RemotePathMatch, RemoteScheme, TokenSource,
};
pub use hosting::records::{
    HostedAffiliation, HostedCiCheck, HostedCiState, HostedCiStatus, HostedDiffSide,
    HostedForkSpec, HostedIssue, HostedIssuePatch, HostedIssueQuery, HostedIssueSpec,
    HostedIssueState, HostedIssueStateFilter, HostedMergeMethod, HostedMergeResult,
    HostedMergeSpec, HostedPage, HostedPageQuery, HostedPrHead, HostedPrQuery, HostedPrSide,
    HostedPrSpec, HostedPrState, HostedPrStateFilter, HostedPrTemplate, HostedPullRequest,
    HostedRepo, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReview, HostedReviewComment,
    HostedReviewEvent, HostedReviewSpec, HostedReviewState, HostedSshKey, HostedUser,
};
pub use os::clock::ClockPort;
pub use os::credentials::{CredentialStorePort, GitCredential};
pub use os::document_store::{DocumentStorePort, VersionedDocument};
pub use os::env::{EnvPort, PathSeparator, Platform};
pub use os::file_system::{DirEntry, FileKind, FileStat, FileSystemPort, RemoveOptions};
pub use os::file_watcher::{
    FileWatcherPort, WatchBatch, WatchCallback, WatchWorktreeOptions, WatcherBackend,
};
pub use os::gpg::{GpgAlgorithm, GpgKey, GpgKeySpec, GpgPort, GpgValidity};
pub use os::http::{HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse};
pub use os::language_model::{
    BackendLogin, BackendStatus, Effort, LanguageModelPort, ModelRequest, ModelResponse,
    ModelStopReason, ModelUsage, TextBlock,
};
pub use os::launcher::{ExternalLauncherPort, LaunchRequest, LaunchedTool};
pub use os::loopback::{
    LoopbackCallback, LoopbackListener, LoopbackListenerPort, LoopbackOutcome, LoopbackPage,
};
pub use os::process::{
    ChildControl, ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};
pub use os::pty::{
    PtyDataListener, PtyExit, PtyExitListener, PtyHandle, PtyPort, PtySignal, PtySpawnOptions,
    ShellSpec,
};
pub use os::random::SecureRandomPort;
pub use os::secret_store::{SecretBackend, SecretStorePort};
