/**
 * @git-averse/ports — the interfaces every adapter and service compiles against (module M-04).
 * Interfaces only; the one runtime export is `engineHas`.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-04):
 *
 * 1. `o?: CallOptions` is the last parameter of every async method (coding-standards §6), also
 *    where the sketch omits it: `FileSystemPort.stat/readDir/mkdirp/remove/realpath/rename/
 *    exists` and `FileWatcherPort.watchGitDir/watchWorktree`. Synchronous members
 *    (`ClockPort`, `EnvPort`, `DocumentStorePort.watch`, `ChildProcessHandle`) take none;
 *    `ProcessSpawnerPort.spawn` is synchronous but takes `o` (its signal kills the child).
 * 2. `DocumentStorePort.read` has no type parameter: `doc` is `unknown` and validated by the
 *    caller, so `read<T>` would be an unchecked cast (and is flagged by lint).
 * 3. `RefUpdatePort.update` and `symbolicUpdate` take `UpdatableRef = RefName | 'HEAD'`:
 *    domain's `RefName` (check-ref-format without `--allow-onelevel`) cannot represent `HEAD`.
 *    `readTree` accepts `Revspec | Oid` (the brands are distinct).
 * 4. `WorktreeAddOptions.commitish` is added: the sketch has no way to name what a detached or
 *    new-branch worktree starts from. Worktree paths (`WorktreeAddOptions.path`, `remove`,
 *    `lock`, `unlock`) are `RepoPath`, as `Worktree.path` is.
 * 5. Branch and tag names in write options are full `RefName`s (`refs/heads/x`), matching
 *    `Ref.name`; callers build them with `parseRefName`.
 * 6. Types the sketch names but does not define are defined here: `ProcessExit`, `KillMode`,
 *    `FileKind`, `FileStat`, `DirEntry`, `WatcherBackend`, `Platform`, `VersionedDocument`,
 *    `HttpMethod`, `HttpRequest`, `HttpResponse`, `GpgKey`, `GpgKeySpec`, `GitVersion`,
 *    `HookInfo`, `AuthorLookup`, plus named option types for inline sketch objects
 *    (`InitOptions`, `StatusOptions`, `CommitOptions`, `BranchDeleteOptions`, ...).
 *    `PathspecMagic`, `GraphOrder`, `CommitTextField`, `DiffSpecKind`, `ContainingRefKind`,
 *    `RefEnrichField`, `ConfigScope`, `PathSelection`, `PathSides`, `ResetMode` name unions
 *    used in several places. Plumbing option objects (`readTree`, `gc`, ...) stay inline.
 * 7. `ColumnarBatch`, `GraphStoreView`, `LaneLayoutOptions`, `LaneRows` are declared here
 *    structurally; `domain/graph` and `git-cli-parsers` cannot import ports and declare matching
 *    shapes (`GraphStoreView.authors` is the structural `AuthorLookup`, which domain's
 *    `AuthorTable` satisfies). `ports.type.test.ts` pins the match against the domain barrel.
 *    `GraphStoreView.parentOidAt(row, slot)` is added to the sketch: an incremental layout
 *    (the TypeScript default or a native one) needs the id of an unloaded parent to join lines.
 *    `GitVersion` likewise must match `parseGitVersion`'s result (checked where both are
 *    visible, in `git-cli-engine`).
 * 8. `Pathspec` is an interface (object shapes are interfaces, coding-standards §4).
 * 9. Later-wave `GitEngine` members (remote, merge, rebase, ...) are not declared yet; their
 *    port types do not exist in Round 1.
 * 10. `@git-averse/ports/contracts` is reserved for the per-port contract suites written by the
 *    adapter modules (M-13, M-14); this module ships none.
 */
export type {
  ChildProcessHandle,
  KillMode,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from './os/process.js';
export type { DirEntry, FileKind, FileStat, FileSystemPort } from './os/file-system.js';
export type { FileWatcherPort, WatchBatch, WatcherBackend } from './os/file-watcher.js';
export type { ClockPort } from './os/clock.js';
export type { EnvPort, Platform } from './os/env.js';
export type { DocumentStorePort, VersionedDocument } from './os/document-store.js';
export type { HttpClientPort, HttpMethod, HttpRequest, HttpResponse } from './os/http.js';
export type { GpgKey, GpgKeySpec, GpgPort } from './os/gpg.js';
export type {
  CommitQuery,
  CommitTextField,
  DiffSpec,
  DiffSpecKind,
  FileHistoryOptions,
  GraphOrder,
  GraphQuery,
  Pathspec,
  PathspecMagic,
  StatusOptions,
} from './git/queries.js';
export type {
  AuthorLookup,
  ColumnarBatch,
  GraphLayoutPort,
  GraphSourcePort,
  GraphStoreView,
  LaneLayoutOptions,
  LaneRows,
} from './git/graph.js';
export type {
  BlobPort,
  BlobReadOptions,
  CommitLogPort,
  ConfigPort,
  ConfigScope,
  ContainingRefKind,
  DiffPort,
  FileHistoryPort,
  InitOptions,
  RefEnrichField,
  RefListOptions,
  RefsPort,
  RepositoryDiscoveryPort,
  StatusPort,
} from './git/read-ports.js';
export type {
  ApplyPatchOptions,
  BranchCreateOptions,
  BranchDeleteOptions,
  BranchPort,
  BranchRenameOptions,
  CheckoutOptions,
  CleanOptions,
  CommitOptions,
  CommitPort,
  HookInfo,
  HooksPort,
  MaintenancePort,
  PathSelection,
  PathSides,
  RefUpdatePort,
  ResetMode,
  ResetOptions,
  ResetPort,
  RevertOptions,
  RevertPort,
  StashApplyOptions,
  StashPort,
  StashPushOptions,
  SubmoduleAddOptions,
  SubmodulePort,
  SubmoduleUpdateOptions,
  TagCreateOptions,
  TagPort,
  UpdatableRef,
  UpstreamOptions,
  WorkingTreePort,
  WorktreeAddOptions,
  WorktreePort,
} from './git/write-ports.js';
export { engineHas } from './git/engine.js';
export type {
  GitCapabilities,
  GitEngine,
  GitVersion,
  ReadEngine,
  WriteEngine,
} from './git/engine.js';
