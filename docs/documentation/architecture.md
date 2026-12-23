# Architecture

Headless-first architecture of Gitaverse. Decided in [ADR-0002](../management/decisions/0002-core-architecture.md) (architectural style and boundaries) and [ADR-0003](../management/decisions/0003-testing-strategy.md) (testing strategy), and carried over to Rust by [ADR-0004](../management/decisions/0004-rust-and-gpui.md); the stack comes from ADR-0004, [ADR-0005](../management/decisions/0005-http-and-watcher.md) and [ADR-0006](../management/decisions/0006-gpui-spike.md). The crate map and the dependency table are in the [Rust port plan](../management/rust-port-plan.md), the code rules in [rust-coding-standards.md](rust-coding-standards.md), and the module-by-module scope in the [implementation plan](../management/implementation-plan.md). Last updated: 2026-10-27 (Rust only: the TypeScript implementation was retired).

The design below was first built in TypeScript and then ported crate by crate; the Rust code keeps its behaviour, error codes and invariants. Where this page names a TypeScript concept that Rust spells differently, the [TypeScript to Rust map](rust-coding-standards.md#typescript-to-rust-map) gives the Rust item (for example `AbortSignal` → `CancellationToken`, `AsyncResult<T>` → `BoxFuture<'_, Result<T>>`, zod schemas → serde types plus `Validate`).

## 1. Principles

1. **Headless core first.** Everything that is not pixels lives in plain Rust crates under `crates/`, runs without a window, and is driven through a typed API. The desktop app is one more client of that API: it runs the core in its own process (`create_core` on GPUI's background executor) and calls it through the in-process client. The `gitaverse-core` command line is another client.
2. **git is the source of truth.** The real `git` binary performs every mutation and every network operation. We never reimplement git semantics (no libgit2, no gitoxide); we parse its porcelain output and keep the parsers under golden and property tests.
3. **Ports and adapters.** The application core depends only on traits (`gitaverse-ports`). The OS, the git CLI, the file system, the clock and HTTP are adapters. Every adapter has a fake, and every port has a contract suite that the real adapter and its fake both pass.
4. **Scale is a design input, not a tuning pass.** Data structures are chosen for repositories with 1M+ commits, 50k+ refs and 100k+ files: columnar graph storage, lazy enrichment, two-phase diffs, bounded caches with a global budget, and a scheduler that keeps interactive work ahead of background work.
5. **Nothing is lost silently.** Expected failures are typed `Result` values with redacted details. Destructive operations snapshot first and can be undone. Journals are written before refresh. Refs are updated with compare-and-swap.
6. **Deterministic tests over real git.** Contract and integration tests run against real temporary repositories in an isolated git environment with pinned dates, so object IDs are stable across runs and operating systems. They run in every `cargo test`.

## 2. Stack (ADR-0004, accepted)

Adopted on 2026-10-25 ([ADR-0004](../management/decisions/0004-rust-and-gpui.md)), with the HTTP client and file watcher of [ADR-0005](../management/decisions/0005-http-and-watcher.md) and the GPUI pin, packaging and updater of [ADR-0006](../management/decisions/0006-gpui-spike.md). The [desktop stack research](../research/desktop-stack/README.md) holds the evaluation.

| Module | Implementation |
|---|---|
| Language | Rust 1.99.1 (pinned in `rust-toolchain.toml`), edition 2024; one Cargo workspace, `crates/gitaverse-<name>` |
| UI | GPUI (`gpui-pre` 0.3.9, an exact snapshot of one Zed revision) and GPUI Kit (`gpui-component` 0.8.0); a UI-agnostic view model (`gitaverse-ui-model`) holds state, actions and key maps |
| Git core | The git CLI (system git, or a bundled git through the locator strategy of `gitaverse-adapter-git-bundled`), minimum 2.39; long-lived `cat-file --batch-command` pools |
| Async | Runtime-agnostic futures on the smol family (`async-process`, `async-channel`, `async-lock`, `blocking`); no tokio. The host spawns long-lived work on GPUI's background executor; tests use `smol` |
| OS adapters | File watcher on `notify` (two levels, no debouncer); HTTP on `ureq` with rustls and the OS trust store, on the `blocking` pool; terminal on `portable-pty`; gpg and git credential helpers over the process spawner |
| Graph and diff | Columnar graph store and lane layout in `gitaverse-graph`; a virtualised GPUI canvas with one accessible row per commit; diff, word diff and the 3-pane merge tool in `gitaverse-ui-diff`; staging through `git apply --cached` |
| API | Typed method and event markers, serde DTOs with `Validate`, an in-process transport and a channel transport (JSON frames, the format of the later stdio JSON-RPC transport) |
| Integrations | OAuth in the system browser (PKCE or device flow); tokens through git credential helpers today, OS keychains later |
| Logging | The `tracing` facade; the kernel `RedactingSubscriber` redacts every record, and hosts install the sinks |
| Distribution | cargo-packager (deb, rpm, AppImage, dmg, NSIS/MSI) as a CI tool, a Flatpak manifest, our own signed updater (ADR-0006) |
| Tests | `cargo test` (unit, property with `proptest`, golden, contract, integration and end-to-end), `cargo llvm-cov`, `cargo-mutants`, `cargo xtask bench` |

History: [ADR-0001](../management/decisions/0001-tech-stack.md) chose Electron and TypeScript. That implementation (the headless core in npm workspaces under `packages/` and the Electron and React prototype in `apps/desktop`) was ported to Rust in six waves and retired on 2026-10-27; it is in the git history up to that date. [desktop-ui.md](desktop-ui.md#history-the-electron-prototype) describes the prototype.

## 3. Layering

```
 ┌──────────────────────────────────────────────────────────────────────────┐
 │  UI   DESKTOP APP   desktop (the `gitaverse` binary, GPUI window)        │
 │                     ui-graph · ui-panels · ui-diff · ui-overlays         │
 │                     ui-imagination (the per-repository sketchbook)       │
 │                     ui-theme · ui-repo (backend over host + api)         │
 │                     ui-model (view model, no GPUI)                       │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L6  HOSTS          host (create_core: the composition root)             │
 │                     cli (the `gitaverse-core` binary)                    │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L5  BOUNDARY       api (DTOs, Validate, server, client, transports)     │
 │                     api-local, api-remote, ... (method groups per area)  │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L4  ADAPTERS       git-exec ─► git-engine (read · write · remote ·      │
 │                     rewrite · blame) ◄─ git-parsers                      │
 │                     adapter-os  adapter-gpg  adapter-credentials …       │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L3  APPLICATION    application (facade over the app-* crates):          │
 │                     session · queries · commands · local · signing ·     │
 │                     appstate · remote · rewrite · integrations …         │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L2  PORTS          Git ports, OS ports, GitEngine record, capabilities  │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L1  DOMAIN         domain (model, text) · graph · patch (+ conflicts)   │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L0  KERNEL         Result, AppError, cancellation, events, caches, log  │
 └──────────────────────────────────────────────────────────────────────────┘

 Dependencies point downwards only. Adapters (L4) and the application (L3)
 both depend on ports (L2); neither depends on the other. Hosts (L6) are the
 only place where an adapter instance meets an application service.
```

Test crates sit beside the layers and appear only in `[dev-dependencies]` of production crates: `gitaverse-test-support` (isolated git environment, golden files, chunking, the bench harness; no workspace dependencies), `gitaverse-testing` (fakes of the ports, contract harness and shared contract suites, proptest strategies), `gitaverse-git-fixtures` (real temporary repositories, scenarios, `observable_state`, large repositories, the test-only real OS ports) and `gitaverse-application-testing` (scenario DSL, the shared real-git test stack), which composes `git-exec`, `git-engine` and `adapter-os` into the one real git engine of the application-level integration tests (see §4). `gitaverse-xtask` is the developer tool (`cargo xtask`).

## 4. Crate map and dependency rules

One Cargo workspace at the repository root; members are `crates/*`, each named `gitaverse-<name>`. Every crate has a single public surface (`src/lib.rs` re-exports its API). The full crate map with each crate's purpose is [rust-port-plan.md §2](../management/rust-port-plan.md#2-crate-map), and the allowed dependency edges of every crate (workspace and third-party) are the table in [rust-port-plan.md §3](../management/rust-port-plan.md#3-crate-dependency-graph). The `docs/` folder stays Markdown-only.

| Layer | Crates (`gitaverse-` prefix omitted) |
|---|---|
| L0 kernel | `kernel`: `Result`, `AppError` and `ErrorCode`, `Message`, `CancellationToken`, `CallOptions`, `Priority`, `ResultStream`, `EventBus`, `Lru`, `ByteBudget`, `SingleFlight`, `Secret` and `redact`, `YieldEvery`, `Release`, `Metrics`, `RedactingSubscriber` |
| L1 domain | `domain` (value newtypes, records, trailers, `text` codecs), `patch` (hunk and line selection algebra, conflict markers), `graph` (columnar store, lane layout, decorations, filters); the repository architecture, pure like `change-map` and `code-evidence` ([ADR-0009](../management/decisions/0009-repository-architecture.md)): `arch-model` (the typed model, ids, evidence, detector facts, tones, `diff`, canonical JSON, the saved document), `arch-manifests` (manifest, deployment and CI detectors), `arch-code` (external systems, configuration names, entry points, schemas), `arch-detect` (walk rules, `plan`, `assemble`, `discover`), `arch-export` (Mermaid diagrams in colour, the Markdown document, the README splice, the lint) |
| L2 ports | `ports`: every port trait (Git ports, OS ports, remote, rewrite, blame, credential, pty and hosting ports, the language-model and secret-store ports), the `GitEngine` record, `GitCapabilities`. `BlobPort` reads a file at a revision and lists a tree: `ls_tree` one directory per call, and `ls_tree_recursive(repo, rev, limit)`, a Rust addition of F-199 that returns every blob and submodule entry of a revision's tree as a `TreeListing` (repository paths, sorted bytewise, at most `limit` entries, `truncated` when more were left out) so that Architecture can read a commit without one git process per directory. Its default walks breadth first with `ls_tree`, so fakes and other engines answer it unchanged; the git engine answers with one `git ls-tree -r -z --long` ([ADR-0009](../management/decisions/0009-repository-architecture.md)) |
| L3 application | `application` (facade) over `app-session`, `app-appstate`, `app-commands`, `app-queries`, `app-settings`, `app-terminal`, `app-local`, `app-signing`, `app-maintenance`, `app-search`, `app-remote`, `app-rewrite`, `app-files`, `app-integrations`, `app-workspaces`, `app-analysis` ("Analyse with Claude": collection, exclusions, the secret choke point, the prompt, validation, the results cache, consent and the key; [ADR-0007](../management/decisions/0007-claude-change-analysis.md)), `app-architecture` (the architecture of a repository or a folder: discovery on the blocking pool, the saved model, the export, excerpts; [ADR-0009](../management/decisions/0009-repository-architecture.md)); `code-evidence` (pure: the changed symbols, links and dependent queries of a diff that the analysis cites) |
| L4 adapters | `git-parsers` (pure), `git-exec`, `git-engine` (facade) over `git-read`, `git-write`, `git-remote`, `git-rewrite`, `git-blame`; `adapter-os`, `adapter-gpg`, `adapter-credentials`, `adapter-pty`, `adapter-git-bundled`; `hosting-common` and `adapter-hosting-{github,gitlab,bitbucket-cloud,bitbucket-dc,azure,gitea}`; `adapter-claude` (the Anthropic Messages API over `HttpClientPort`), `adapter-keyring` (the OS keychain) |
| L5 boundary | `api`, `api-local`, `api-remote`, `api-rewrite`, `api-hosting`, `api-productivity`, `api-analysis`, `api-architecture` |
| L6 hosts | `host` (`create_core`, features, doctor, maintenance and diagnostics methods, graceful shutdown), `cli` (`gitaverse-core`) |
| UI | `change-map` (pure: path layers, packages and test pairing of the changed-files tree), `ui-model`, `ui-repo`, `ui-theme`, `ui-graph`, `ui-panels`, `ui-diff`, `ui-overlays`, `ui-imagination` (the sketchbook tab; files through the view model's `ImaginationFs`, which `ui-repo` implements over `FileSystemPort`), `ui-architecture` (the Architecture view of a repository or folder tab), `ui-macos-pen` (the AppKit pen monitor under `ui-imagination`, the one crate with unsafe code, ADR-0008), `desktop` (`gitaverse`) |
| Test and tools | `test-support`, `testing`, `git-fixtures`, `application-testing`, `xtask`, `imagination-mcp` (the MCP server through which an AI agent draws in Imagination; headless) |

Rules, enforced by `cargo xtask check-crate-graph --strict` in the gate (`cargo xtask check`; from `cargo metadata`, dev-dependencies and the resolved graph included), by Cargo itself (no cycles) and by clippy (see [rust-coding-standards.md §3](rust-coding-standards.md#3-crates-and-boundaries)):

- A dependency edge exists only if the crate's row in the port plan's §3 table lists it. No crate depends on a higher layer. `git2`, `gix`, `tokio`, `async-std` and `async-trait` are banned (the exceptions for GPUI's own graph are listed there).
- `kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers`, the application crates, the API crates, `change-map`, `code-evidence`, the five architecture crates (`arch-model`, `arch-manifests`, `arch-code`, `arch-detect`, `arch-export`) and `ui-model` do no I/O and spawn nothing: each has a `clippy.toml` that bans `std::fs`, `std::process`, `std::net`, the process-state `std::env` functions, `Instant`/`SystemTime` and thread spawning, and the graph check keeps I/O crates out of them.
- Adapters never depend on the application, the API or the hosts. They talk to the core only through port traits, and every port trait lives in `gitaverse-ports` (the per-implementer copies of the TypeScript Round 2 were consolidated in wave 2).
- Production code never depends on a test crate. `application-testing` may compose the production engine (`git-exec` + `git-engine` + `adapter-os`) for tests: `real_git_engine_factory(repo)` and `open_local_stack(builder)`. Application and API tests therefore run on the real engine in the fixture's isolated git environment; there are no hand-written test-only git engines. The read and write contract suites live with the engine crates' tests.
- `host` may depend on every production crate. `create_core()` wires the adapters, services and method groups and serves the groups in this order: read, app-state, local, remote, rewrite, hosting, productivity, analysis, architecture, maintenance, then caller-supplied groups. The maintenance and diagnostics methods live in `host`, because no API crate owns M-49.
- Only `ui-theme`, the four view crates and `desktop` depend on GPUI (ADR-0004 decision 6 as amended by ADR-0006). `ui-model` and `ui-repo` never do, so a toolkit swap replaces only the GPUI crates.
- A pull request changes one crate where possible, and root files (`Cargo.toml`, `Cargo.lock`, `.cargo/`, `.github/`) change in a commit of their own ([rust-coding-standards.md §16](rust-coding-standards.md#16-commits-branches-and-pull-requests) and [§17](rust-coding-standards.md#17-definition-of-done-per-crate)).

## 5. Patterns catalogue

| Pattern | Where | Why |
|---|---|---|
| Ports and adapters (hexagonal) | `ports` ↔ `git-engine`, `adapter-os`, `adapter-gpg` | Core testable without git, the OS or a window; a bundled-git locator (and any later engine) plugs in without touching the core |
| Interface segregation | `GitEngine` is a **record of ports** (`engine.log`, `engine.refs`, …, each an `Arc<dyn Port>`), not one trait; services use only the ports they need | A fake implements only what a test needs; adding `RebasePort` in 0.4 does not change what 0.1 services compile against |
| Composite | `create_composite_engine` in `app-session` | Routes each port (and, for `GraphSourcePort`, each call) to the first delegate that supports it; falls back on `ErrorCode.Unsupported`; same contract suites run against the composite |
| Builder | `GitCommandBuilder`, `RepoFixture`, `RebasePlan` → todo (0.4) | Immutable, validated construction of argv/env; fixture DSL readable as a story |
| Chain of responsibility | `StderrClassifier` matchers | Ordered, testable mapping from stderr/exit code to `ErrorCode`; unmatched falls through to `GitFailed` |
| Object pool | `CatFileBatchPool` | Long-lived `cat-file --batch-command` processes amortise spawn cost; capped, idle-killed, disposed before network and maintenance commands |
| Decorator | `TimingGitExecutor`, `CachedRefsPort`, `LoggingPort` | Cross-cutting behaviour added without changing adapters |
| Streaming iterator | all parsers; `ResultStream<T>` | Chunk-safe, bounded memory, cancellable; completion carries `Result<StreamSummary>` |
| Reader-writer lock with writer priority | `RepoLock` | Serialises our own writes; snapshot reads hold the lock only while resolving refs; working-tree reads are preemptible |
| Observer | `EventBus` in kernel; `lock.events`, `session.events`, `registry.events` | Refresh scheduling is driven by lock events, not by imperative `suspend()`/`resume()` |
| Registry | `RepositoryRegistry`, `CommandRegistry`, `MethodGroup` registration, (later) `ProviderRegistry` | Discoverability for the palette and the API; plugins register, nothing hard-codes a list |
| Single-flight with subscriber count | `StatusService`, `RefsService` | One `git status` per generation; the process is aborted only when every subscriber has aborted |
| Optimistic versioning (compare-and-set) | `SessionCaches` with per-area generations; `RefUpdatePort.update(expectedOld)` | Stale reads never overwrite fresher data; undo never clobbers an external change |
| Command | `CommandHandler<K>` + `CommandExecutor` pipeline | Uniform validation, locking, preconditions, snapshot, execution, journaling and events for every mutation |
| Memento | `RepoSnapshot` pinned by the undo ref chain | Multi-level, gc-safe undo without reimplementing git |
| Template method | `CommandExecutor.run` | Fixed pipeline order; handlers fill in the steps |
| Strategy | reset modes, checkout-with-changes policies, backup strategy, (0.3) pull modes, clone kinds; `AvatarProvider` | Behavioural variants selected by configuration or capability |
| Specification | `GraphFilters` → `LogQuery`, `CommitQuery` | Declarative, serialisable queries that the engine translates to argv |
| Facade | `CommitGraphService`, `create_core()` | Small, stable entry points over many collaborators |
| Interpreter-lite | porcelain v2, unified diff, (0.4) conflict markers | Grammar-driven parsers with golden corpora |
| Plug-in point | `DecorationProvider[]` on `RefDecorator`; `LoggerSink[]`; `MethodGroup[]` | Integrations add PR/CI decorations in 0.5 without changing the graph engine |
| Bridge | (0.3) `AskpassBridge`, (0.4) `SequenceEditorBridge` | git calls back into our process through helper scripts |

Patterns deliberately **not** used: Active Record or ORM-style models (records are plain immutable data), service locator (dependencies are constructor parameters), global singletons (the host owns lifetimes), panics for expected failures.

## 6. Core types (kernel)

```rust
pub type Result<T, E = AppError> = std::result::Result<T, E>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;   // async port methods return BoxFuture<'_, Result<T>>
pub struct ResultStream<T> { /* async stream of T; completion() resolves to Result<StreamSummary>; cancel() */ }
pub struct StreamSummary { pub count: u64, pub partial: bool }

pub struct CallOptions { pub cancel: CancellationToken, pub priority: Option<Priority>, pub timeout: Option<Duration>, pub correlation_id: Option<String> }
pub enum Priority { Interactive, Visible, Background, Maintenance }

pub struct Message { pub key: &'static str, pub fallback: Cow<'static, str>, pub params: Vec<(&'static str, MessageParam)> }
pub struct Release { /* runs its action exactly once, on drop or release() */ }
```

Cancellation uses the kernel `CancellationToken` everywhere (the port of `AbortSignal`): clones share one state, it is cancelled once with a reason (`Cancelled`, or `Timeout` for a `TimeoutToken`), and `LinkedToken` links several tokens. Nothing else may define a token type. Registrations (listeners, timers, subscriptions) return a `Release`, which releases on drop.

## 7. Data flow: a read (log → graph)

```
ApiClient.call('graph.open', { repoId, initialLimit: 2000, filters, order: 'topo' })
  │
  ▼ ApiServer: serde decode + Validate → per-request CancellationToken → dispatch
CommitGraphService.open(session, opts)
  │ 1. lock.read('snapshot'): resolve filters → tips (RefsService, cached by refs generation) → release lock
  │ 2. capabilities probe: hasCommitGraph? → order 'topo' : order 'date' (+ schedule commit-graph write at 'maintenance')
  │ 3. GraphSourcePort.stream(repo, { tips, exclude, order, limit })        ── git-read: graph source
  │        GitCommandBuilder.for(repo).sub('log').flag('-z').opt('--format', FormatSpec.graph(caps)) …
  │        GitExecutor.stream() → stdout chunks (bytes)
  │        CommitRecordParser (byte scanning, sentinel + fixed field count) → ColumnarBatch
  │ 4. CommitGraphStore.append(batch)   (graph: packed OIDs, Vec<u32> parents, interned authors)
  │ 5. GraphLayoutPort.extend(store, range) → lanes (the graph crate's LaneLayout), time-sliced
  │ 6. RefDecorator + SyntheticRows (WIP per worktree, stashes) → GraphHandle { id, refsGeneration, total, complete }
  ▼
ApiClient.call('graph.rows', { handle, from, to })   ← windowed (≤ 1000 rows), compact DTO
```

Column widths: the graph tier loads only `%H %P %at %aN %aE %s`; bodies, committer, signatures and file lists are fetched on demand by `CommitDetailsService` through `CatFileBatchPool` or `show -s`, and cached in a small `Lru<Oid, CommitDetails>`. When refs change, the service builds a **new** handle (fast path: `log <newTips> ^<oldTips>` prepended when the old tips are ancestors; otherwise a full rebuild) and emits `graph.replaced { old, new, anchorMap }`. Old handles keep answering `rows()` until closed; at most two live handles per session.

## 8. Data flow: a write (commit)

```
ApiClient.call('commands.run', { repoId, spec: { type: 'commit', params: { message, amend: false, sign: 'default' } } })
  │
  ▼ ApiServer: validate → CommandExecutor.run(session, spec)
  1. validate(spec)                       Validate of the commit parameters
  2. lock.write()                         writer priority; worktree reads preempted; lock.events.writeStart → RefreshScheduler buffers
  3. preconditions(ctx)                   operation state (no rebase/merge in progress), stale index.lock → ErrorCode.IndexLocked,
                                          hooks present → stream enabled, published-state warning for amend
  4. snapshot(ctx)                        HEAD, touched refs (packed blob), write-tree (skipped if unmerged), no backup (commit discards nothing)
                                          → snapshot commit appended to refs/gitaverse/undo chain
  5. execute(ctx)                         CommitPort.commit: `git commit -F -` (message on stdin), `--no-verify`/`-S` by params;
                                          stdout/stderr chunks → events op.output (hook output live)
  6. journal.append + fsync               BEFORE refresh; a refresh failure can no longer lose the entry
  7. refresh(areas = head, refs, index)   forced; fingerprint recorded so the late watcher echo is a no-op
  8. events                               op.finished, journal.changed, repo.changed { areas, generations }
  9. lock.events.writeEnd                 RefreshScheduler flushes buffered external events
  ▼
Result<CommandResult<Oid>> → DTO (errors redacted) → client
```

Undo of that commit: `UndoJournal.undo(session)` loads the entry, re-reads the snapshot commit, and calls `RefUpdatePort.update('refs/heads/x', snapshot.oid, expectedOld = postOpOid)`. A compare-and-swap failure returns `ErrorCode.UndoConflict`; nothing is forced.

## 9. Concurrency and caching model

### 9.1 Locks and read classes

| Class | Lock held | Examples | Writer arrives |
|---|---|---|---|
| Snapshot read | only while refs/HEAD are resolved to OIDs | graph, search, diff between commits, blob at OID, blame at OID, file history | Unaffected; objects are immutable |
| Working-tree read | short read lock | status, worktree/index diff, `ls-files` | **Preempted**: its signal aborts, the caller retries after the write |
| Write | exclusive | every `CommandHandler`, maintenance | Queued with priority over new readers |

Rules: no read may hold the lock longer than ref resolution (a lock-hold-time metric and a unit test enforce it); preconditions re-check `index.lock` and operation state **inside** the write lock because external git processes (terminal, IDE) are outside our lock; read commands retry once on `index.lock` (`EEXIST` classification).

### 9.2 Process scheduling

`ProcessScheduler` owns a global concurrency budget (`maxConcurrent` = clamp(cpus − 1, 2, 8) on POSIX, clamp(cpus / 2, 2, 4) on Windows, measured by the spawn benchmark). Priority classes `interactive > visible > background > maintenance` with reserved interactive slots, aging for lower classes, per-repository and per-class quotas, preemption of **queued** (not running) background work when interactive work arrives, and queue-depth/wait-time metrics. Long-lived `cat-file` processes consume budget too.

### 9.3 Generations and caches

```rust
pub enum ChangeArea { Refs, Head, Index, Worktree, Stash, Config, OpState, Objects }
// Generations: one counter per ChangeArea, bumped on every detected change of that area.
```

Every cached read records the generations it depends on at start and stores its result only if those areas are unchanged at the end (compare-and-set); otherwise it discards and retries once. Caches: `SingleValueCache<T>` (refs, status, op state), `Lru<Oid, CommitDetails>`, `ByteBoundedLru` for diffs and blobs sharing **one global `ByteBudget`** across sessions through the `ResourceGovernor`. Invalidation is by area, so a working-tree edit does not drop refs or graph caches.

### 9.4 Refresh

`RefreshScheduler` subscribes to `WatcherHub` (one watcher per `commonDir`, fan-out to sessions) and to `lock.events`. Events during a write are **buffered and coalesced, never dropped**; on `writeEnd` the handler's `touches()` areas plus the buffered areas are refreshed. Late echoes of our own writes are deduplicated by **fingerprints** (stat of `HEAD`, `index`, `packed-refs`, `reftable/tables.list` and touched loose refs), not timers. Debounce is adaptive: trailing edge, `wait = clamp(2 × lastRefreshMs, 150, 2000)`. Worktree refresh pauses when the host reports the window hidden; `--untracked-files` degrades to `no` above a file-count threshold with a hint event (`repo.degraded`), and is counted again after 5 minutes. `PathClassifier` understands `.git/refs/**`, `packed-refs`, `reftable/**` (git 2.45+), `worktrees/<name>/{HEAD,index}`, `MERGE_HEAD` & co, `index`, `config`, and ignores `objects/**`, `logs/**` and Gitaverse's own `refs/gitaverse/**` (the undo chain, which every command moves and no read model shows). On the window's side the store loads a `repo.changed` at once, with no debounce of its own, one load per repository at a time, keeping changes that arrive meanwhile and loading them afterwards. It drops results older than the one applied, and skips events that a snapshot already covers: `RepoService` lists the session's generations (`repos.list`) before it reads, so an operation's own echo loads nothing ([ADR-0005](../management/decisions/0005-http-and-watcher.md), amendment of 2026-10-29). The store also keeps the areas of the changes it has not shown: when they are only the worktree, the index or the operation state, it loads the status alone (`GitBridge::refresh_status`, `RepoService::status_snapshot`: the generations and `status.get`, which the scheduler's prefetch has usually filled) and leaves the history, lanes, refs and the graph's index as they are; any other area loads the whole snapshot. A status load counts as covering only its own areas' generations, so a ref change whose counter it happened to read is still loaded. The diff shown reloads only when the change reaches it (never for a commit's diff; for the unstaged side on worktree or index changes, for the staged side on index, HEAD or ref changes), and commit sizes reload only when the history changed.

### 9.5 Watching

Two-level `FileWatcherPort` on `notify` without a debouncer ([ADR-0005](../management/decisions/0005-http-and-watcher.md)); one notify watcher per `OsFileWatcher` is shared by every watch and routes events by path. On macOS each topmost watched directory has its own watcher instead: notify restarts a shared FSEvents stream whenever a directory is added, and every open repository would miss what happens in that moment (`COVER_NESTED` in `watch/backend.rs`). **Git-dir watching** uses non-recursive watches on a handful of directories (the git dir, the common dir, every directory under `refs/`, `worktrees/` and its children, `reftable/`, and `rebase-merge/`, `rebase-apply/` and `sequencer/` while an operation has them), added and removed by a rescan. **Worktree watching** is one recursive watch on macOS and Windows (FSEvents, `ReadDirectoryChangesW`), with events under ignored paths dropped; on Linux it is one non-recursive watch per non-ignored directory, because recursive inotify would also watch ignored trees and exhaust `max_user_watches`. A directory created later is listed when it appears, its entries are reported and it is watched (the gap the TypeScript adapter had to close around `@parcel/watcher`; the [Round 1 report](../archive/round-1-report.md), §7 item 1, has the background), capped by `maxWatchedDirs`, after which the watch reports `overflow`. Events are coalesced on the injected `TimerSource`, so tests drive the coalescer with a fake clock; a notify rescan event sets `overflow`. Hitting the watch limit (`MaxFilesWatch`, `ENOSPC`, `EMFILE`) switches the backend to `None` and degrades to "re-status on focus/interval" with a diagnostic. That fallback is `repos.check` (`RefreshScheduler::check`): it re-fingerprints `HEAD`, `index`, `packed-refs`, `reftable/tables.list` and the branch `HEAD` points at, reports what differs through the scheduler (so echoes are dropped and nothing runs git when nothing changed), and reads status only while the session's worktree is not watched (`repo.degraded` with `worktreeWatchUnavailable` or `watchUnavailable`). The window calls it when it gains focus and, while focused, every 60 s (5 s while degraded); `repo.degraded` reaches the window and shows a status-bar note. Ignore lists are `.git/**` plus the topmost directories an ignore pattern matches (`git status --ignored=matching --untracked-files=normal`, `StatusPort::ignored_directories`), so a build tree such as `target/` costs no watch and a directory created inside it later is not watched either. Untracked directories that only hold ignored files are watched (a new file there is not ignored; `git ls-files --others --ignored --directory` would have listed them). `WatcherHub` lists them every time a worktree watch starts, and again when a batch reports a `.gitignore` or a directory that appeared (`WatchBatch::created_dirs`, so a `target/` or `node_modules/` created after the watch started stops being watched after one check). It restarts the watch only when the list changed; a change to `info/exclude` or `core.excludesFile` applies at the next start (reopening, or the tab coming back from the background). When listing fails the whole worktree is watched. The worktree watch starts in the background: `RepositoryRegistry::open` returns once the git-dir watch is up, and when the worktree watch is up the session gets one worktree change, so an edit made while it was starting is still refreshed. `core.fsmonitor` is preferred where `fsmonitorBuiltin` is available and the user opted in.

### 9.6 Executor hygiene

The core never blocks inside a future: blocking calls (HTTP, the pty, file I/O in adapters) run on the `blocking` pool, and the host runs the core on GPUI's background executor, never on the UI thread. Lane layout and large-buffer parser loops still yield every ~8 ms (`YieldEvery`), so one long task does not starve the others; parsers scan byte slices for `0x00` and decode strings lazily with an explicit encoding; `rows()` is windowed (≤ 1000, enforced by the API's validation); `repo.changed` is coalesced per session and progress events are throttled to ≥ 100 ms at the `ApiServer`. `GraphLayoutPort` allows a threaded implementation later without changing callers. Benchmarks (`cargo xtask bench`) track the graph-open budgets on 100k- and 1M-commit repositories.

### 9.7 Multi-repository governance

`ResourceGovernor` holds the global byte budget (weighted per session by recency/visibility), the global `cat-file` process cap with idle kill, and degrades background sessions to git-dir-only watching with no worktree status. `doctor` and diagnostics expose its state.

## 10. Error model

1. **Expected failures are values.** Every port and service method returns `Result<T>` (async ones through `BoxFuture<'_, Result<T>>`) or a `ResultStream<T>`. Defects (invariant violations, programming errors) panic in debug and are caught (`catch_unwind`) only at the `ApiServer` and `CommandExecutor` boundaries, where they become `ErrorCode::Internal` without any stderr. Library code has no `unwrap`, `expect` or `panic!` (clippy).
2. **One error shape.**
   ```rust
   pub struct AppError { /* code: ErrorCode, message: Message, retryable: bool,
                            details: exit_code, stderr_tail (redacted, ≤ 4 KB), git_version, command (redacted argv), path, extra fields,
                            cause */ }
   ```
   `AppError::new` and its builders are the only constructors and apply `redact()` to every field, so logs and DTOs are covered alike (URL credentials, `Authorization` headers, `Secret` values, askpass responses).
3. **Error codes** (`ErrorCode` is an enum serialised as the same strings as in TypeScript, extended per wave): `NotARepository`, `GitNotFound`, `GitVersionUnsupported`, `IndexLocked`, `OperationInProgress`, `Conflict`, `NonFastForward`, `AuthFailed`, `HookRejected`, `NothingToCommit`, `WouldOverwrite`, `UnrelatedHistories`, `UnstagedChanges`, `StaleInfo`, `DetachedHead`, `UnknownRevision`, `InvalidArgument`, `PreconditionFailed`, `UndoConflict`, `Stale`, `NotFound`, `Unsupported`, `Cancelled`, `Timeout`, `ParseError`, `Io`, `GitFailed`, `Internal`.
4. **Streams** complete with `Result<StreamSummary>`; records already yielded stay valid and consumers must handle `partial: true`.
5. **Classification** maps stderr and exit codes through an ordered matcher list with a golden corpus (≥ 40 cases) asserting both recall and **no false positives**; anything unmatched is `GitFailed` with the raw tail kept for diagnostics.
6. **Cancellation** is `ErrorCode::Cancelled` at every public surface, never a panic or a dropped future without an answer.

## 11. Git invocation hardening

`GitCommandBuilder.build()` produces `{ executable, args, cwd, env, stdin, timeoutMs, expectedExit }` with:

- argv: `--no-pager`, `-c core.quotepath=false`, `-c color.ui=never`, `-c i18n.logOutputEncoding=UTF-8`, `--literal-pathspecs` (per-call opt-out via a typed `Pathspec` with `magic: 'glob' | 'exclude'`), `--end-of-options` before user-supplied revisions, revisions rejected when they start with `-`, pathspecs always after `--`, `-c` keys from an allowlist, a `Secret` brand that the builder refuses to put in argv (secrets travel through stdin or askpass only);
- env built from an **allowlist** (ADR-0002 amendment 2026-10-21, `crates/gitaverse-git-exec/src/command/env.rs`). Inherited variables pass in these groups:
  - process basics: `PATH`, `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `SystemRoot`, `TEMP`/`TMP`/`TMPDIR`, `LANG`, `XDG_CONFIG_HOME`, `XDG_RUNTIME_DIR`;
  - signing: `GNUPGHOME`;
  - SSH: `SSH_AUTH_SOCK`, `GIT_SSH`, `GIT_SSH_COMMAND`, `GIT_SSH_VARIANT`, `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE`;
  - askpass: `GIT_ASKPASS`;
  - display and keyring: `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `DBUS_SESSION_BUS_ADDRESS`;
  - TLS trust: `GIT_SSL_CAINFO`, `GIT_SSL_CAPATH`, `SSL_CERT_FILE`, `SSL_CERT_DIR`;
  - proxies: `*_proxy`, in any case.

  Explicitly passed extras come next and replace an inherited variable with the same name. The builder then pins `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C`, `GIT_FLUSH=1`, and `GIT_OPTIONAL_LOCKS=0` for reads. `GIT_TRACE*` is inherited only with the host's opt-in (`GitLocatorDeps.envPolicy`, `CoreOptions.inheritGitTrace`), which also pins `GIT_TRACE_REDACT=1`. `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_CONFIG*`, `GIT_EXEC_PATH`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_OBJECT_DIRECTORY`, `GIT_COMMON_DIR`, `GIT_CEILING_DIRECTORIES` and `GIT_NAMESPACE` are never inherited. A command sets `GIT_INDEX_FILE` explicitly only for the undo backup. Every other variable is dropped. The child environment is never logged or put in error details: only the redacted argv and the redacted stderr tail are. As built in Round 2; Round 1 issue #4 is resolved;
- spawn without a shell (`async-process` behind `ProcessSpawnerPort`), `windows_hide`, process-group kill on POSIX and `taskkill /T` on Windows, stdout/stderr as async streams with back-pressure.

Format strings are produced by one `FormatSpec` builder from the capability set: log records start with a `%x1e` sentinel and have a fixed field count per variant (asserted; mismatch → `ParseError`), `for-each-ref` records end with `%00%1e` so `%(worktreepath)` may contain LF, and C-quoted paths in patch headers go through `unquote_c_path()`.

Capabilities (minimum git **2.39**; see ADR-0002): `aheadBehindFormat` (2.41), `reftable` (2.45), `objectFormat` (`sha1` | `sha256`, per repo), `hasCommitGraph` and `changedPathsBloom` (per-repo probes), `fsmonitorBuiltin`. Everything else we rely on (`--batch-command` 2.36, `merge-tree --write-tree` 2.38, `stash --staged` 2.35, `worktree list -z` 2.36, `--end-of-options` 2.24) is below the minimum. The one fallback, ahead/behind versus HEAD below 2.41, is lazy and limited to visible refs.

## 12. Cross-cutting concerns

| Concern | Mechanism |
|---|---|
| Logging | The `tracing` facade (structured spans and fields with `repo_id`/`correlation_id`); the kernel `RedactingSubscriber` redacts every record before its `LogSink`s, which hosts install (JSON lines file, console, ring buffer for diagnostics, in `adapter-os`). Never per record in parsing hot paths; counters and sampling instead |
| Metrics | `Metrics` interface in kernel (counters, histograms); lock hold time, scheduler queue depth/wait, refresh durations, cache hit ratios, spawn cost; exported by `doctor` |
| Configuration | Git config through `ConfigPort` (read with `--show-scope --show-origin`, writes scoped); app state through `DocumentStorePort` (JSON documents, serde types with explicit versions, numbered migrations, atomic writes, external-change watch; one schema version per key, and the keys include the saved tabs and the window's bounds and layout, F-020, and the release notes the user has seen, F-148) |
| Secrets | `Secret` newtype; redaction in the `AppError` constructors (URL userinfo is redacted, except a bare SSH login such as `ssh://git@host:7999/x`, which is not a credential); credential storage behind `CredentialStorePort` (0.3) using the user's git credential helpers, never argv. `create_core` uses `GitCredentialStore` for both git credentials and hosting tokens; plaintext helpers (`store`) are not refused there. The Anthropic API key is the exception: it is read from `ANTHROPIC_API_KEY` or kept in the OS keychain behind `SecretStorePort` (`adapter-keyring`), which refuses to store anything when no keychain answers, and it never reaches a child process (`kernel::env::SCRUBBED_VARS`) |
| AI egress | "Analyse with Claude" and flows with Claude (`architecture.flows.run`) are the only features that send repository content off the machine, each only after the user confirms in a consent dialog of its own (for flows, before every request that sends, with the exact prompt shown): see [§12.1](#121-ai-egress) |
| Internationalisation | `Message { key, fallback, params }` on every user-facing string; hosts translate |
| Cancellation and timeouts | `CancellationToken` only; linked tokens (request, session, host); per-command cancellation class `queued-only`, `cooperative` or `kill`; local writes are `queued-only`, network commands `kill` |
| Stale `index.lock` | Never deleted silently; removed only when created by our own child after our spawn and that process tree is gone; otherwise `ErrorCode.IndexLocked` with guidance |
| Cross-platform | Paths normalised to forward slashes for repo-relative paths (`RepoRelativePath`), native for `RepoPath`; CRLF preserved in patches; long-path prefix and `EBUSY` retries on Windows; `cat-file` pools disposed before `fetch`/`gc`/`maintenance` so pack files can be deleted on Windows |
| Non-UTF-8 paths | Decoded lossily with `path_lossy: true`; asserted in tests, documented as a 0.x limitation |
| Offline and no account | Nothing in 0.1–0.2 calls `HttpClientPort` unless avatars are enabled; an integration suite asserts it. "Analyse with Claude" calls it only from `analysis.run`, and flows with Claude only from `architecture.flows.run`, each after its own consent |
| Diagnostics | `doctor`: git installation, capabilities, scheduler and governor state, watcher backend, ring-buffer log export |
| Architecture discovery | `ArchitectureService` of `app-architecture` ([ADR-0009](../management/decisions/0009-repository-architecture.md), [Architecture in desktop-ui.md](desktop-ui.md#architecture)) lists and reads a working folder through `FileSystemPort` (20,000 directories, 200,000 files, 5,000 files read, 32 MiB; no symbolic link followed, no ignored or build folder entered, no write on a link that leaves the folder) and runs the pure `arch-*` crates on the blocking pool. It lists up to 256 folders ahead and stats, then reads, up to 4,096 planned files (16 MiB) ahead of the one it decides on, so a slow download at the front never stops the reads behind it, within limits every scan and quick summary share (at most 32 reads and 32 stats or listings in flight, so at most 64 threads of the blocking pool and 64 descriptors). Each scan asks for one permit at a time and permits go first come, first served, so scans that run at once share them; a call cut short by Stop keeps its permit until the system call returns, so Stop and Refresh, however often, never put more calls in flight. Every decision is made in queue or plan order, so the model is the one reading one file at a time gives; Stop returns at once. It never writes on its own: `.gitaverse/architecture.json` is written by `architecture.saved.write` and an export by `architecture.export.write`, each only when the user asks, atomically and only inside the folder. It names, never copies: environment variables are kept by name (an `.env` file is reduced to its names before anything else sees it; every cited text passes the credential rules of `app-analysis` once more), every part and link cites its file and lines, and discovery sends nothing anywhere (it never calls `HttpClientPort` or a language model; only `architecture.flows.run`, after its own consent, sends a request: [§12.1](#121-ai-egress)). Every budget that is hit is a `Cut` of the model's coverage. **The architecture cache** (F-199): the model of a commit (`architecture.discoverAt`, which lists the commit's tree with `BlobPort::ls_tree_recursive` and reads the files discovery wants within the same budgets as a working folder, four blobs ahead of the one decided on) and the ages of a repository's young parts (`architecture.ages`) are cached under `architecture/` of the document store (`DocumentStorePort`, written `0600` like the analysis cache), keyed by repository, commit and `DETECTORS_VERSION`, so a baseline is computed once and a newer detectors version never reads an older document. It is bounded: at most 60 models and 64 MiB in all, a model above 8 MiB is not kept, at most 32 ages answers, least recently used out first. **The last model of each working folder** is kept there too (`architecture/w/<folder>-<shape>-<detectors>`, listed in a document of its own, `architecture/folders`), with the fingerprint of the scan that made it: the versions (fingerprint, detectors, crate, the app's build with the running executable's size and modification time), the folder, the limits, budget and layers, the ignore rules, every path of the tree, the cuts made before reading and the stat of every planned file (kind, size, modification time, permissions, inode), never a content. A scan whose fingerprint matches reads no planned file and runs no detector, unless it is asked to read again (`architecture.discover` with `fresh`, which Refresh sends); a scan with an unreadable folder or file, a vanished file, unreadable ignore rules or a planned file modified within 2 s of its stats is never kept. At most 256 entries and 64 MiB, one at most 8 MiB, least recently used out first (a hit writes nothing). Every document is named in its list before it is written and removed before it leaves it, so a store stopped at any step leaves nothing that `clear` cannot find. `architecture.cache.clear` empties both, and the analysis settings' "Clear analysis cache" calls it. Nothing in it is written outside the app's own storage |

### 12.1 AI egress

Two features send repository content to Anthropic, each behind its own consent: "Analyse with Claude" and, since the owner's decision of 2026-12-17, flows with Claude (below). "Analyse with Claude" ([ADR-0007](../management/decisions/0007-claude-change-analysis.md)) sends hunks of one change to Anthropic, through the Claude Code CLI with the user's own login (`analysis.backend` `claude-code`, the default) or to `api.anthropic.com` with an API key (`api-key`). The rules:

- **Nothing before consent.** `analysis.prepare` and `analysis.preview` are local. `analysis.run` sends the prompt that was previewed, after the user confirmed it for the repository (asked again when the model, effort, size or cost changes). A global switch and a per-repository switch turn the feature off.
- **Never sent:** binary, git-ignored, secret-looking (`.env`, `*.pem`, `id_*`, credential patterns in the diff) and submodule files, whole files (only hunks), and anything when a credential-looking text appears outside the excluded files (the secret choke point).
- **Untrusted data.** The diff sits in a fenced, JSON-escaped block; the model has no tools and its answer is rendered as plain text. Its claims must cite evidence ids of the request, of the right kind, or they are dropped and counted.
- **One host.** The client never follows redirects and has no configurable base URL; the key is a `Secret` sent only as `x-api-key`.
- **A locked-down CLI.** The Claude Code backend spawns `claude -p` through `ProcessSpawnerPort` with no tools, no MCP servers, no setting sources and no session persistence, in a private temporary directory, the prompt on stdin, a spending cap and no retries; `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN` never reach it, so it uses its own login.
- **Bounded and offline-safe.** Results are cached under `analysis/` of the document store (`0600`, 32 MiB), so reopening costs nothing; tests never reach the API or run the real `claude` (`cargo xtask check-test-egress`).

**Flows with Claude** ([ADR-0009](../management/decisions/0009-repository-architecture.md), "Flows with Claude"; [Flows in desktop-ui.md](desktop-ui.md#flows)) sends something different: windows of code that did not change. It keeps ADR-0007's trust model and widens its egress rule by exactly this, which the owner decided on 2026-12-17 (decision J4, answer A):

- **What is sent.** The model's catalogue (the ids, names and kinds of actors, external systems, containers and components, the relations between them and the entry points) and **numbered windows**: the cited lines of the evidence of entry points and of the relations that call, read and write, publish, consume, send, authenticate or receive a webhook, when that evidence lies in a source file, each with 12 lines of context on both sides (windows that touch are merged, at most 120 lines each, each line cut at 400 characters). A short file whose window covers it from its first line to its last goes whole (with 12 lines of context, a file of about 25 lines or fewer), and the dialog marks it "the whole file" (`WindowRef::whole_file`); no other whole file goes (the owner's decision D10 of 2026-12-17: never a whole file without saying so). Never a workflow or manifest, evidence without lines, a binary, git-ignored, secret-path, secret-content or submodule file (ADR-0007's exclusions; the only file that can be put back is one the user unchecked), a file that is a symbolic link, lies under a folder that is a symbolic link (checked before git is asked, which refuses such a path) or whose real path leaves the repository (it counts as missing, is listed as unreadable and gives no window), or the value of an environment variable. If git cannot say whether a file is ignored, nothing is prepared (fail closed). Windows are left out, the largest first, until the estimate fits `analysis.maxInputTokens`.
- **Nothing before consent, and the user sees what goes.** `architecture.flows.prepare` and `architecture.flows.preview` are local: they choose the windows, render the prompt, scan it and estimate the cost, and the consent dialog lists the files with their line ranges (each can be unchecked, which prepares again) and opens with the whole exact prompt shown (its lines wrap at the dialog's width, so every character is reached by scrolling down; "Hide prompt" closes it). `architecture.flows.run` sends the prompt that was shown, once, after the user pressed Send. **Flows ask before every request that sends**: `architecture.flows.run` refuses with `consent_required` unless the user accepted in the dialog this time; only a request answered from the cache, which sends nothing, runs without the dialog.
- **Git repositories only, and the same two switches.** A folder without git has no ignore rules, so it gets no flows. `analysis.enabled` for every repository and for this repository turn flows off exactly as they turn "Analyse with Claude" off, before anything is prepared.
- **The same choke point.** The whole rendered prompt passes the credential rules of `gitaverse-app-analysis` (`secrets.rs`); any hit fails closed, and the error names the source and the rule, never the text. Repository text is untrusted data: inside a fenced block with a random id, every text outside a window's lines JSON-escaped, no tools, the answer read as plain text and checked against the model (a step must name two parts a relation of the model joins and cite a window of the calling container; what fails is dropped and counted).
- **One model gateway.** Both features send through `ModelGateway` of `gitaverse-app-analysis` (the backend choice, the key lookup, the CLI error mapping, the cost and the spending cap), so the backends, the key and the locked-down CLI are ADR-0007's and there is no second copy of that code. The fixed parts of the flows prompt stay under 16 KiB, because the Claude Code backend puts them on the command line.
- **Its own consent record.** A document of its own per repository (`architecture-consent/<repository key>`), compared with the flows prompt's version (`need_with_version`), so a change of the analysis prompt never changes the flows' reasons and the reverse. The record only gives the dialog its reasons: the first time, a changed model, effort, backend or prompt, a request past twice what was consented to, an estimate past the user's limit, and new files; when none applies the dialog still asks, with "Flows ask before every request" (`everyRequest`).
- **The cache.** A result is stored under `architecture/flows/` of the document store (`0600`, at most 20 results and 4 MiB, least recently used out first), by the repository and the hash of the exact prompt with the model, effort, backend and prompt version, so the same request is never paid twice and a different one never gets an old answer. `architecture.flows.cached` returns the newest result of a repository without any request, checked again against the current model.
- **No test reaches a model.** Tests use `FakeLanguageModel` and the in-memory secret store, and `cargo xtask check-test-egress` enforces it.

## 13. Undo and history safety

- `RepoSnapshot = { head, refs (packed blob of for-each-ref output), indexTree?, backup?, at, worktree }`, materialised as a **snapshot commit** appended to a chain under the single ref `refs/gitaverse/undo` (parents: previous snapshot, HEAD commit, backup commit). One ref keeps every snapshot reachable through `gc`, costs nothing in `for-each-ref` and `packed-refs`, and is filtered at the port level (`RefsPort` never returns `refs/gitaverse/*`). `git push --mirror` would push it; documented.
- The journal is JSONL in app data, keyed by repository identity (`realpath(commonDir)`, upgraded to `.git/gitaverse/id` on the first write operation; opening a repository never writes into it), with entries per worktree.
- Backups use `UndoBackupStrategy`: taken only when the operation discards worktree data (`reset --hard`, forced checkout, discard, `clean`) and the touched paths are dirty; built with a temporary index (`add -A`, `--force` only when the discard targets ignored files) and `write-tree`, with a size cap and a warning.
- Guarantees per command kind are tabulated in the implementation plan: refs and HEAD always; index when it was mergeable at snapshot time; worktree only for files captured in the backup. Undo uses compare-and-swap and never forces. Snapshots are pruned by count and age.

## 14. Extension points

| Extension | Contract | How it plugs in |
|---|---|---|
| Another engine (a gitoxide accelerator was dropped by ADR-0004; reconsidering it needs a new ADR with benchmarks) | implements `GraphSourcePort` (columnar batches), optionally `GraphLayoutPort`, `StatusPort` | `create_composite_engine` in the host; must pass the same contract suites and property tests (incremental == batch, lane invariants) as the git-CLI engine |
| Bundled git (1.0) | `GitLocator` strategy | Locator tries bundled, then preferred path, then `PATH`; capabilities probed per installation |
| Hosting providers (0.5) | `HostingProviderPort` + `ProviderRegistry` | One adapter crate per provider (GitHub, GitLab, Bitbucket Cloud and Data Center, Azure DevOps, Gitea/Forgejo) passing a shared contract suite against recorded fixtures |
| Graph decorations | `DecorationProvider` on `RefDecorator` | PR, merged-PR and CI badges from integrations without changing `domain/graph` |
| Commands | `CommandRegistry.register(handler)` | New mutations get validation, locking, snapshots, journaling and palette discovery for free |
| API surface | `MethodGroup` registered on `ApiServer` | `api-local`, `api-remote`, … add methods and events per wave; typed `Method`/`Event` markers make every method carry its parameter and result types and a handler |
| Storage | `DocumentStorePort` | JSON files today; a different store (e.g. SQLite) later without touching services |
| Logging and metrics | `LogSink`, `Metrics` | Hosts choose sinks |
| Transports | `Transport` interface | In-process and channel (JSON frames over `async-channel`) now; stdio JSON-RPC (MCP server, companion CLI) later with the same envelope round-trip tests |
| Architecture detectors | A detector is a pure function over the texts of the files it asked for (and the tree's paths): it returns facts (`Facts` of `arch-model`: packages, deployables, services, images, processes, hosting, pipelines, configuration names, uses of external systems, entry points, entities, notes), each with its `Evidence` (file, lines, what matched, `Exact`, `Heuristic` or `Guess`), and decides nothing about the model. It reads no environment variable value and does no I/O | A manifest, deployment or CI detector is a function and a name in the `detectors` array of `gitaverse_arch_manifests::detect`, with the files it wants in that crate's `wanted`; a code detector is a call in `gitaverse_arch_code::detect` (and its `wanted`); a known product is one entry of `crates/gitaverse-arch-code/src/catalogue.json`. `gitaverse-arch-detect`'s `assemble` turns the new fact into parts and links by its rules; a changed output raises `DETECTORS_VERSION`. A golden case with its expected facts (and, for a fixture repository, its `truth.json`) comes with it; `gitaverse-arch-export` and `gitaverse-ui-model` need no change, since they read the model |
| Credential and SSH handling (0.3) | `CredentialStorePort`, `AskpassBridge` | Session store, git credential helpers; OS keychains later (not built in Round 2) |

## 15. Glossary

- **Session**: one opened repository (worktree) with its engine, lock, caches, refresh scheduler and event bus.
- **Generation**: per-area counter bumped on every detected change; caches and handles are versioned by it.
- **Handle**: an immutable, server-side view (e.g. a loaded graph) addressed by id from the API.
- **Contract suite**: a port-level test suite executed against every implementation of that port (real adapter, fake, composite).
- **Golden corpus**: recorded git output per git version, checked into the owning crate's `tests/golden/`, with expected parsed results.
