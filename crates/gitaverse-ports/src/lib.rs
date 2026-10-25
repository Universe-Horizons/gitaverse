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
//! # Contracts
//!
//! `@gitaverse/ports/contracts` is reserved for per-port contract suites written by the adapter
//! and engine modules; the TypeScript package ships none, and neither does this crate yet (see
//! [`contracts`]).

mod git;
mod os;

pub mod contracts;

#[cfg(test)]
mod compile_checks;

pub use git::engine::{
    EngineDisposer, EngineMember, GitCapabilities, GitEngine, GitVersion, NoopDisposer, ReadEngine,
    WriteEngine, engine_has,
};
pub use git::graph::{
    AuthorLookup, AuthorTable, ColumnarBatch, GraphLayoutPort, GraphOrder, GraphSourcePort,
    GraphStoreView, LaneLayoutOptions, LaneRows, OwnedLaneRows,
};
pub use git::queries::{
    CommitQuery, CommitRefs, CommitTextField, DiffParent, DiffSpec, DiffSpecKind,
    FileHistoryOptions, GraphQuery, Pathspec, PathspecMagic, Pickaxe, StatusOptions,
};
pub use git::read_ports::{
    BlobPort, BlobReadOptions, CommitLogPort, ConfigPort, ConfigScope, ContainingRefKind, DiffPort,
    FileHistoryPort, InitOptions, RefEnrichField, RefListOptions, RefsPort,
    RepositoryDiscoveryPort, StatusPort,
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
pub use os::clock::ClockPort;
pub use os::document_store::{DocumentStorePort, VersionedDocument};
pub use os::env::{EnvPort, PathSeparator, Platform};
pub use os::file_system::{DirEntry, FileKind, FileStat, FileSystemPort, RemoveOptions};
pub use os::file_watcher::{
    FileWatcherPort, WatchBatch, WatchCallback, WatchWorktreeOptions, WatcherBackend,
};
pub use os::gpg::{GpgAlgorithm, GpgKey, GpgKeySpec, GpgPort, GpgValidity};
pub use os::http::{HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse};
pub use os::process::{
    ChildControl, ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};
