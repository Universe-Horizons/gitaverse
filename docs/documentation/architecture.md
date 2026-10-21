# Architecture

Headless-first architecture of Git-Averse. Decided in [ADR-0002](../management/decisions/0002-core-architecture.md) (architectural style and package boundaries) and [ADR-0003](../management/decisions/0003-testing-strategy.md) (testing strategy); the stack comes from [ADR-0001](../management/decisions/0001-tech-stack.md). The module-by-module build order is in the [implementation plan](../management/implementation-plan.md). Last updated: 2026-10-20.

## 1. Principles

1. **Headless core first.** Everything that is not pixels lives in plain Node packages under `packages/`, runs without Electron, and is driven through a typed API. The UI (later) is one more client of that API, hosted in an Electron `utilityProcess`.
2. **git is the source of truth.** The real `git` binary performs every mutation and every network operation. We never reimplement git semantics; we parse its porcelain output and keep the parsers under golden and property tests.
3. **Ports and adapters.** The application core depends only on interfaces (`ports`). Node, the git CLI, the file system, the clock and HTTP are adapters. Every adapter has a fake, and every port has a contract suite that the real adapter and its fake both pass.
4. **Scale is a design input, not a tuning pass.** Data structures are chosen for repositories with 1M+ commits, 50k+ refs and 100k+ files: columnar graph storage, lazy enrichment, two-phase diffs, bounded caches with a global budget, and a scheduler that keeps interactive work ahead of background work.
5. **Nothing is lost silently.** Expected failures are typed `Result` values with redacted details. Destructive operations snapshot first and can be undone. Journals are written before refresh. Refs are updated with compare-and-swap.
6. **Deterministic tests over real git.** Contract and integration tests run against real temporary repositories in an isolated git environment with pinned dates, so object IDs are stable across runs and operating systems.

## 2. Stack (ADR-0001, accepted)

Adopted on 2026-10-20 ([ADR-0001](../management/decisions/0001-tech-stack.md)); the [desktop stack research](../research/desktop-stack/README.md) holds the evaluation. The memory gate from the research stays as a validation step for the UI phase.

| Module | Implementation |
|---|---|
| Shell | Electron + TypeScript, hardened (sandbox, contextIsolation, strict CSP, typed IPC over MessagePort) |
| Git core | git CLI first (bundled via dugite or system git) in a `utilityProcess` worker pool; optional gitoxide (`gix`) napi-rs addon for read hot paths; kept behind an engine interface with no Electron dependency |
| Graph engine | Lane layout in a worker; custom Canvas2D/WebGL renderer with virtualised rows; ARIA treegrid mirror for screen readers |
| Diff engine | CodeMirror 6 diff and blame views; custom 3-way merge editor; staging through `git apply --cached` |
| Integrations | OAuth in the system browser (PKCE or device flow); tokens in `safeStorage`, refusing the plaintext `basic_text` backend |
| UI | Solid or Svelte (React acceptable); xterm.js 6 + node-pty terminal; command palette, JSON themes and keybindings |
| Distribution | electron-builder + electron-updater; Flatpak, AppImage, deb and rpm on Linux; signed and notarised builds on Windows and macOS |

Fallback if the memory gate fails: Qt 6 with C++ (optionally a Rust core via cxx-qt).

Runtime policy for the core (ADR-0002): the production ABI is the Node bundled with the pinned Electron (Node 22). Node 18.20 is a temporary development floor; `@types/node@18` pins the API surface to that floor, CI runs both 18 and 22, and `using`/`Symbol.dispose` and `AbortSignal.any` are banned in favour of kernel helpers.

## 3. Layering

```
 ┌──────────────────────────────────────────────────────────────────────────┐
 │  L6  HOSTS          host-node (dev CLI, composition root)                │
 │                     host-electron (later: utilityProcess + renderer)     │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L5  BOUNDARY       api (schemas, DTOs, server, client, transports)      │
 │                     api-local, api-remote, ... (method groups per area)  │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L4  ADAPTERS       git-cli-exec ─► git-cli-engine ◄─ git-cli-parsers    │
 │                     adapter-node   adapter-gpg   adapter-credentials …   │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L3  APPLICATION    session · queries · commands · local · signing ·     │
 │                     appstate · (remote · rewrite · integrations …)       │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L2  PORTS          Git ports, OS ports, GitEngine record, capabilities  │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L1  DOMAIN         model · graph · patch · text · (conflicts …)         │
 ├──────────────────────────────────────────────────────────────────────────┤
 │  L0  KERNEL         Result, AppError, cancellation, events, caches, log  │
 └──────────────────────────────────────────────────────────────────────────┘

 Dependencies point downwards only. Adapters (L4) and the application (L3)
 both depend on ports (L2); neither depends on the other. Hosts (L6) are the
 only place where an adapter instance meets an application service.
```

Test-only packages sit beside the layers: `testing` (fakes, contract harness, arbitraries, golden helpers) depends on L0–L2; `git-fixtures` (real temporary repositories) depends on L0–L1 and `node:child_process`; `application-testing` (scenario DSL, shared real-git test stack) depends on L3, both, and — for tests only — the L4 packages `git-cli-exec`, `git-cli-engine` and `adapter-node`, which it composes into the one real git engine of the application-level integration tests (see §4).

## 4. Package map and dependency rules

npm workspaces under `packages/*`. Every package is ESM, `TypeScript strict`, built with project references (`composite: true`), and has a single public barrel `src/index.ts`. The `docs/` folder stays Markdown-only.

```mermaid
graph TD
  kernel --> domain --> ports
  ports --> application
  ports --> parsers[git-cli-parsers]
  domain --> parsers
  ports --> exec[git-cli-exec]
  parsers --> engine[git-cli-engine]
  exec --> engine
  ports --> adapterNode[adapter-node]
  ports --> adapterGpg[adapter-gpg]
  application --> api
  api --> apiLocal[api-local]
  application --> apiLocal
  api --> host[host-node]
  apiLocal --> host
  engine --> host
  adapterNode --> host
  adapterGpg --> host
  ports --> testing
  domain --> fixtures[git-fixtures]
  application --> appTesting[application-testing]
  testing --> appTesting
  fixtures --> appTesting
  engine -. tests only .-> appTesting
  exec -. tests only .-> appTesting
  adapterNode -. tests only .-> appTesting
  ports --> adapterCred[adapter-credentials]
  ports --> adapterHosting[adapter-hosting-*]
  ports --> adapterPty[adapter-pty]
  exec --> adapterBundled[adapter-git-bundled]
  api --> apiR2[api-remote / api-rewrite / api-hosting / api-productivity]
  application --> apiR2
  adapterCred --> host
  adapterHosting --> host
  adapterPty --> host
  adapterBundled --> host
  apiR2 --> host
```

| Package | Layer | Purpose | May import (workspace) | Runtime npm deps |
|---|---|---|---|---|
| `@git-averse/kernel` | L0 | `Result`/`AsyncResult`, `AppError` + `ErrorCode`, `Message`, cancellation (`linkSignals`, `timeoutSignal`, `throwIfAborted`), `EventBus`, `Logger` interface + `LoggerSink`, `Lru`, `ByteBoundedLru` + `ByteBudget`, `singleFlight`, `Secret` brand, `redact`, `yieldEvery` time-slicing, `Release` handles | — | none |
| `@git-averse/domain` | L1 | Branded value types (`Oid`, `RefName`, `RepoRelativePath`, `Revspec`), records (`Commit`, `Ref`, `WorkingTreeStatus`, `Diff`, `FileDiff`, `Hunk`, `StashRef`, `Worktree`, `Submodule`, `ConfigEntry`, `RepositoryInfo`, `Identity`), trailers parser, `graph/` (columnar store, lane layout, decorations, filters), `patch/` (hunk/line selection algebra), `text/` (encoding, EOL, word diff) | kernel | none |
| `@git-averse/ports` | L2 | Interfaces only: Git ports, `GitEngine` record, `GitCapabilities`, `GraphSourcePort`, `GraphLayoutPort`, OS ports (`ProcessSpawnerPort`, `FileSystemPort`, `FileWatcherPort`, `ClockPort`, `EnvPort`, `DocumentStorePort`, `HttpClientPort`, `GpgPort`), `CallOptions`, `Priority` | kernel, domain | none |
| `@git-averse/application` | L3 | Use cases: `session/` (registry, lock, refresh, caches, governor, composite engine), `queries/`, `commands/` (pipeline, journal, undo), `local/`, `signing/`, `appstate/`; later `remote/`, `rewrite/`, `integrations/`, … | kernel, domain, ports | zod (persisted documents only) |
| `@git-averse/git-cli-parsers` | L4 (pure) | Byte-level streaming parsers from git porcelain output to domain records; no `node:*` imports | kernel, domain | none |
| `@git-averse/git-cli-exec` | L4 | `GitLocator`, `GitCommandBuilder`, `GitExecutor`, `StderrClassifier`, `ProcessScheduler`, `CatFileBatchPool` | kernel, domain, ports | none |
| `@git-averse/git-cli-engine` | L4 | Port implementations composed from exec + parsers: `read/`, `write/`, `remote/`, `rewrite/`, `blame/` (Round 2); `createGitCliEngine()` | kernel, domain, ports, git-cli-parsers, git-cli-exec | none |
| `@git-averse/adapter-node` | L4 | Node implementations of OS ports: spawner, file system, two-level watcher, clock, env, JSON document store, HTTP client, logger sinks | kernel, ports | @parcel/watcher, pino, undici |
| `@git-averse/adapter-gpg` | L4 | `GpgPort` over `ProcessSpawnerPort` (`gpg --with-colons`) | kernel, domain, ports | none |
| `@git-averse/api` | L5 | zod schemas (source of truth for wire types), DTO mappers, `ApiServer`, `ApiClient`, `InProcessTransport`, `MessagePortTransport`, read + app-state method groups | kernel, domain, ports, application | zod |
| `@git-averse/api-local` | L5 | Method group for local operations and undo | kernel, domain, ports, application, api | zod |
| `@git-averse/adapter-credentials` | L4 | 0.3: `CredentialStorePort` over `git credential fill/approve/reject`, in-memory session store, remembered hosts; `SshKeyService` | kernel, domain, ports | none |
| `@git-averse/adapter-hosting-github`, `-gitlab`, `-bitbucket-cloud`, `-bitbucket-dc`, `-azure`, `-gitea` | L4 | 0.5: one `HostingProviderPort` per provider, over `HttpClientPort` (no `node:*` in production code) | kernel, domain, ports | none (`undici` dev-only, for `MockAgent` in tests) |
| `@git-averse/adapter-pty` | L4 | 0.6: `PtyPort` over node-pty | kernel, ports | node-pty |
| `@git-averse/adapter-git-bundled` | L4 | 1.0: bundled-git locator strategy with a system-git toggle (no git binary is downloaded at install time) | kernel, ports, git-cli-exec | none |
| `@git-averse/api-remote` | L5 | 0.3 method group: remotes, fetch, pull, push, clone, credentials, LFS | kernel, domain, ports, application, api | zod |
| `@git-averse/api-rewrite` | L5 | 0.4 method group: merge, rebase, interactive plan, cherry-pick, conflicts, sequencer | kernel, domain, ports, application, api | zod |
| `@git-averse/api-hosting` | L5 | 0.5 method group: accounts, OAuth flow events, PRs, issues, forks, CI status | kernel, domain, ports, application, api | zod |
| `@git-averse/api-productivity` | L5 | 0.6 method group: blame, search, settings, profiles, workspaces, files, terminal, notifications | kernel, domain, ports, application, api | zod |
| `@git-averse/host-node` | L6 | Composition root `createCore()`, dev CLI `git-averse-core`, graceful shutdown | all of the above | commander |
| `@git-averse/testing` | test | Fakes for OS ports, `ControllableProcessSpawner`, `FakeClock`, `InMemoryReadModel`, scripted write-port stubs, `defineContract`, arbitraries, golden helpers, `eventually`, interleaving helpers | kernel, domain, ports | fast-check, vitest (peer) |
| `@git-averse/git-fixtures` | test | `RepoFixture` builder over real git, `makeIsolatedGitEnv`, `observableState`, `LargeRepoGenerator` (`fast-import`) | kernel, domain | none (uses `node:child_process`) |
| `@git-averse/application-testing` | test | Scenario DSL, `createTestSession`, journal fixtures, `realGitEngineFactory` and `openLocalStack` (the real git engine and local-operations stack for integration tests) | kernel, domain, ports, application, git-cli-exec, git-cli-engine, adapter-node, testing, git-fixtures | — |

Rules, enforced by `dependency-cruiser` and `eslint-plugin-boundaries` in CI (see [coding standards](coding-standards.md)):

- An arrow in the table is the only allowed direction. No package imports a higher layer. No cycles, including through type-only imports.
- `kernel`, `domain`, `ports`, `application` and `git-cli-parsers` never import `node:*`, `electron` or any npm runtime package (the single exception is zod in `application` for persisted-document schemas and in `api`).
- Adapters never import `application`, `api` or hosts. They talk to the core only through port interfaces.
- Production code never imports a test package. Test files (`*.test.ts`) may import any test package. `application` and `api-local` still may not import `git-cli-engine`, but their tests may import `application-testing`, which is allowed to compose the production engine (`git-cli-exec` + `git-cli-engine` + `adapter-node`) for tests: `realGitEngineFactory(repo)` and `openLocalStack(builder)`. Their integration tests therefore run on the real engine in the fixture's isolated git environment; there are no hand-written test-only git engines (Round 2, replacing the three `__fixtures__/cli-engine.ts` copies of Round 1). No production package depends on `application-testing`, so this edge cannot leak into shipped code. The read/write port contract suites live with the engine (`git-cli-engine/src/{read,write}/contracts`) rather than in `ports`.
- Round 2 packages follow the same template and are in the table above. `adapter-gix` (L4, conditional 1.0) and `host-electron` (L6) are not scaffolded yet. `host-node` may import every production package. `createCore()` wires the Round 2 adapters, services and method groups through `host-node/src/features.ts` and serves the groups in this order: read, app-state, local, remote, rewrite, hosting, productivity, maintenance, then caller-supplied groups.
- **As built in Round 2** (see the [Round 2 report](../management/round-2-report.md), §5):
  - The port-extension step was not done. The Round 2 port interfaces live with their first implementer: `RemotePort` in `git-cli-engine/src/remote/types.ts`; the merge, rebase, cherry-pick, sequencer, conflict and mergetool ports in `git-cli-engine/src/rewrite/types.ts`; `BlamePort` in `git-cli-engine/src/blame`; `CredentialStorePort` in `adapter-credentials`; `PtyPort` in `adapter-pty`; `HostingProviderPort` and its contract suite in `application/src/integrations/ports.ts`. The application declares structurally identical ports of its own (`application/src/remote/ports.ts`, `application/src/rewrite`), and each hosting adapter keeps a copy of the hosting port types and contract suite, pinned by a drift test. `GitEngine` and `createCompositeEngine` have no remote or rewrite members; `createCore` passes those engines to the services directly. Moving all of these into `@git-averse/ports` is the first step of the next round.
  - The maintenance and diagnostics methods (`maintenance.capabilities`, `maintenance.run`, `diagnostics.export`) are served by `host-node/src/maintenance-methods.ts`, because no API package owns M-49.
  - `host-node/src/methods.ts` exports `HostMethods` / `HostEvents`, the typed client surface of every group, for the future UI host.
- Module ownership inside a package is by directory (see the [implementation plan](../management/implementation-plan.md)); a module edits only its own directory, and package barrels are updated at the lead's integration step.

## 5. Patterns catalogue

| Pattern | Where | Why |
|---|---|---|
| Ports and adapters (hexagonal) | `ports` ↔ `git-cli-engine`, `adapter-node`, `adapter-gpg` | Core testable without git, Node or Electron; the gitoxide accelerator and a bundled-git locator plug in without touching the core |
| Interface segregation | `GitEngine` is a **record of ports** (`engine.log`, `engine.refs`, …), not one interface; services declare `Pick<GitEngine, 'log' \| 'refs'>` | A fake implements only what a test needs; adding `RebasePort` in 0.4 does not change what 0.1 services compile against |
| Composite | `CompositeGitEngine` in `application/session` | Routes each port (and, for `GraphSourcePort`, each call) to the first delegate that supports it; falls back on `ErrorCode.Unsupported`; same contract suites run against the composite |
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
| Facade | `CommitGraphService`, `createCore()` | Small, stable entry points over many collaborators |
| Interpreter-lite | porcelain v2, unified diff, (0.4) conflict markers | Grammar-driven parsers with golden corpora |
| Plug-in point | `DecorationProvider[]` on `RefDecorator`; `LoggerSink[]`; `MethodGroup[]` | Integrations add PR/CI decorations in 0.5 without changing the graph engine |
| Bridge | (0.3) `AskpassBridge`, (0.4) `SequenceEditorBridge` | git calls back into our process through helper scripts |

Patterns deliberately **not** used: Active Record or ORM-style models (records are plain readonly data), service locator (dependencies are constructor parameters), global singletons (the host owns lifetimes), exceptions for expected failures.

## 6. Core types (kernel)

```ts
export type Result<T, E = AppError> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: E };
export type AsyncResult<T> = Promise<Result<T>>;
export interface ResultStream<T> extends AsyncIterable<T> { readonly completion: Promise<Result<StreamSummary>>; cancel(): void }
export interface StreamSummary { readonly count: number; readonly partial: boolean }

export interface CallOptions { readonly signal?: AbortSignal; readonly priority?: Priority; readonly timeoutMs?: number; readonly correlationId?: string }
export type Priority = 'interactive' | 'visible' | 'background' | 'maintenance';

export interface Message { readonly key: string; readonly fallback: string; readonly params?: Readonly<Record<string, string | number>> }
export interface Release { release(): void }   // explicit release handles; no `using`
```

Cancellation uses the standard `AbortSignal` everywhere. The kernel supplies `linkSignals(...signals): { signal; release }`, `timeoutSignal(clock, ms)`, `onAbort(signal, fn): Release` and `throwIfAborted(signal)`. Nothing else may define a token type.

## 7. Data flow: a read (log → graph)

```
ApiClient.call('graph.open', { repoId, initialLimit: 2000, filters, order: 'topo' })
  │
  ▼ ApiServer: zod-validate → per-request AbortSignal → dispatch
CommitGraphService.open(session, opts)
  │ 1. lock.read('snapshot'): resolve filters → tips (RefsService, cached by refs generation) → release lock
  │ 2. capabilities probe: hasCommitGraph? → order 'topo' : order 'date' (+ schedule commit-graph write at 'maintenance')
  │ 3. GraphSourcePort.stream(repo, { tips, exclude, order, limit })        ── git-cli-engine/read/graph-source
  │        GitCommandBuilder.for(repo).sub('log').flag('-z').opt('--format', FormatSpec.graph(caps)) …
  │        GitExecutor.stream() → stdout chunks (Uint8Array)
  │        CommitRecordParser (byte scanning, sentinel + fixed field count) → ColumnarBatch
  │ 4. CommitGraphStore.append(batch)   (domain/graph: packed OIDs, Uint32Array parents, interned authors)
  │ 5. GraphLayoutPort.extend(store, range) → lanes (domain LaneLayout by default; gix later), time-sliced
  │ 6. RefDecorator + SyntheticRows (WIP per worktree, stashes) → GraphHandle { id, refsGeneration, total, complete }
  ▼
ApiClient.call('graph.rows', { handle, from, to })   ← windowed (≤ 1000 rows), typed-array friendly DTO
```

Column widths: the graph tier loads only `%H %P %at %aN %aE %s`; bodies, committer, signatures and file lists are fetched on demand by `CommitDetailsService` through `CatFileBatchPool` or `show -s`, and cached in a small `Lru<Oid, CommitDetails>`. When refs change, the service builds a **new** handle (fast path: `log <newTips> ^<oldTips>` prepended when the old tips are ancestors; otherwise a full rebuild) and emits `graph.replaced { old, new, anchorMap }`. Old handles keep answering `rows()` until closed; at most two live handles per session.

## 8. Data flow: a write (commit)

```
ApiClient.call('commands.run', { repoId, spec: { type: 'commit', params: { message, amend: false, sign: 'default' } } })
  │
  ▼ ApiServer: validate → CommandExecutor.run(session, spec)
  1. validate(spec)                       zod schema of CommandParams['commit']
  2. lock.write()                         writer priority; worktree reads preempted; lock.events.writeStart → RefreshScheduler buffers
  3. preconditions(ctx)                   operation state (no rebase/merge in progress), stale index.lock → ErrorCode.IndexLocked,
                                          hooks present → stream enabled, published-state warning for amend
  4. snapshot(ctx)                        HEAD, touched refs (packed blob), write-tree (skipped if unmerged), no backup (commit discards nothing)
                                          → snapshot commit appended to refs/git-averse/undo chain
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

```ts
export type ChangeArea = 'refs' | 'head' | 'index' | 'worktree' | 'stash' | 'config' | 'opState' | 'objects';
export type Generations = Readonly<Record<ChangeArea, number>>;
```

Every cached read records the generations it depends on at start and stores its result only if those areas are unchanged at the end (compare-and-set); otherwise it discards and retries once. Caches: `SingleValueCache<T>` (refs, status, op state), `Lru<Oid, CommitDetails>`, `ByteBoundedLru` for diffs and blobs sharing **one global `ByteBudget`** across sessions through the `ResourceGovernor`. Invalidation is by area, so a working-tree edit does not drop refs or graph caches.

### 9.4 Refresh

`RefreshScheduler` subscribes to `WatcherHub` (one watcher per `commonDir`, fan-out to sessions) and to `lock.events`. Events during a write are **buffered and coalesced, never dropped**; on `writeEnd` the handler's `touches()` areas plus the buffered areas are refreshed. Late echoes of our own writes are deduplicated by **fingerprints** (stat of `HEAD`, `index`, `packed-refs`, `reftable/tables.list` and touched loose refs), not timers. Debounce is adaptive: trailing edge, `wait = clamp(2 × lastRefreshMs, 150, 2000)`. Worktree refresh pauses when the host reports the window hidden; `--untracked-files` degrades to `no` above a file-count threshold with a hint event. `PathClassifier` understands `.git/refs/**`, `packed-refs`, `reftable/**` (git 2.45+), `worktrees/<name>/{HEAD,index}`, `MERGE_HEAD` & co, `index`, `config`, and ignores `objects/**` and `logs/**`.

### 9.5 Watching

Two-level `FileWatcherPort`: **git-dir watching** uses shallow `fs.watch` on a handful of directories (cheap on any backend); **worktree watching** uses `@parcel/watcher` (native, recursive, ignore globs applied natively; N-API, so no Electron rebuild). On Linux, hitting `max_user_watches` degrades to "re-status on focus/interval" with a diagnostic. On Linux, `@parcel/watcher` (inotify) adds the watch for a new directory only after it sees that directory created, so entries made in it before then raise no event and such subdirectories are never watched. This is an upstream race: a plain `mkdir -p a/b` loses about 5–10 % of the time, at any point after the watch starts. The adapter closes the gap. It lists every directory that parcel reports as created and reports its entries. Subdirectories that parcel has not confirmed get shallow `fs.watch` watchers (each one is watched before it is listed). Those watchers count against `maxWatchedDirs` and are dropped once a parcel event shows that parcel watches the directory, or when the directory is deleted. The [Round 1 report](../management/round-1-report.md), §7 item 1, has the background. Without `@parcel/watcher` the worktree backend is `fs.watch`: recursive on Windows and macOS, and one shallow watcher per non-ignored directory on Linux. Ignore lists come from `.git/**` plus the top-level ignored directories from one `git ls-files -o -i --directory --exclude-standard` at open. `core.fsmonitor` is preferred where `fsmonitorBuiltin` is available and the user opted in.

### 9.6 Event-loop hygiene

The core is single-threaded. Lane layout and large-buffer parser loops yield every ~8 ms (`yieldEvery`); parsers scan `Uint8Array` for `0x00` and decode strings lazily with a streaming `TextDecoder`; `rows()` is windowed (≤ 1000, enforced in the API schema); `repo.changed` is coalesced per session and progress events are throttled to ≥ 100 ms at the `ApiServer`. `GraphLayoutPort` allows a worker-thread or native implementation later without changing callers. Benchmarks track event-loop lag (p99 < 50 ms while opening a 1M-commit repo).

### 9.7 Multi-repository governance

`ResourceGovernor` holds the global byte budget (weighted per session by recency/visibility), the global `cat-file` process cap with idle kill, and degrades background sessions to git-dir-only watching with no worktree status. `doctor` and diagnostics expose its state.

## 10. Error model

1. **Expected failures are values.** Every port and service method returns `AsyncResult<T>` (or a `ResultStream<T>`). Defects (invariant violations, programming errors) throw and are converted only at the `ApiServer` and `CommandExecutor` boundaries into `ErrorCode.Internal` without any stderr.
2. **One error shape.**
   ```ts
   export interface AppError { readonly code: ErrorCode; readonly message: Message; readonly retryable: boolean;
     readonly details: { readonly exitCode?: number; readonly stderrTail?: string /* redacted, ≤ 4 KB */; readonly gitVersion?: string;
                         readonly command?: readonly string[] /* redacted argv */; readonly path?: string; readonly [k: string]: unknown };
     readonly cause?: unknown }
   ```
   `AppError.create()` is the only constructor and applies `redact()` to every field, so logs and DTOs are covered alike (URL credentials, `Authorization` headers, `Secret` values, askpass responses).
3. **Error codes** (`ErrorCode` is a string union, extended per wave): `NotARepository`, `GitNotFound`, `GitVersionUnsupported`, `IndexLocked`, `OperationInProgress`, `Conflict`, `NonFastForward`, `AuthFailed`, `HookRejected`, `NothingToCommit`, `WouldOverwrite`, `UnrelatedHistories`, `UnstagedChanges`, `StaleInfo`, `DetachedHead`, `UnknownRevision`, `InvalidArgument`, `PreconditionFailed`, `UndoConflict`, `Stale`, `NotFound`, `Unsupported`, `Cancelled`, `Timeout`, `ParseError`, `Io`, `GitFailed`, `Internal`.
4. **Streams** complete with `Result<StreamSummary>`; records already yielded stay valid and consumers must handle `partial: true`.
5. **Classification** maps stderr and exit codes through an ordered matcher list with a golden corpus (≥ 40 cases) asserting both recall and **no false positives**; anything unmatched is `GitFailed` with the raw tail kept for diagnostics.
6. **Cancellation** is `ErrorCode.Cancelled`, never a thrown `AbortError`, at every public surface.

## 11. Git invocation hardening

`GitCommandBuilder.build()` produces `{ executable, args, cwd, env, stdin, timeoutMs, expectedExit }` with:

- argv: `--no-pager`, `-c core.quotepath=false`, `-c color.ui=never`, `-c i18n.logOutputEncoding=UTF-8`, `--literal-pathspecs` (per-call opt-out via a typed `Pathspec` with `magic: 'glob' | 'exclude'`), `--end-of-options` before user-supplied revisions, revisions rejected when they start with `-`, pathspecs always after `--`, `-c` keys from an allowlist, a `Secret` brand that the builder refuses to put in argv (secrets travel through stdin or askpass only);
- env built from an **allowlist** (ADR-0002 amendment 2026-10-21, `git-cli-exec/src/command/env.ts`). Inherited variables pass in these groups:
  - process basics: `PATH`, `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `SystemRoot`, `TEMP`/`TMP`/`TMPDIR`, `LANG`, `XDG_CONFIG_HOME`, `XDG_RUNTIME_DIR`;
  - signing: `GNUPGHOME`;
  - SSH: `SSH_AUTH_SOCK`, `GIT_SSH`, `GIT_SSH_COMMAND`, `GIT_SSH_VARIANT`, `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE`;
  - askpass: `GIT_ASKPASS`;
  - display and keyring: `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `DBUS_SESSION_BUS_ADDRESS`;
  - TLS trust: `GIT_SSL_CAINFO`, `GIT_SSL_CAPATH`, `SSL_CERT_FILE`, `SSL_CERT_DIR`;
  - proxies: `*_proxy`, in any case.

  Explicitly passed extras come next and replace an inherited variable with the same name. The builder then pins `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C`, `GIT_FLUSH=1`, and `GIT_OPTIONAL_LOCKS=0` for reads. `GIT_TRACE*` is inherited only with the host's opt-in (`GitLocatorDeps.envPolicy`, `CoreOptions.inheritGitTrace`), which also pins `GIT_TRACE_REDACT=1`. `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_CONFIG*`, `GIT_EXEC_PATH`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_OBJECT_DIRECTORY`, `GIT_COMMON_DIR`, `GIT_CEILING_DIRECTORIES` and `GIT_NAMESPACE` are never inherited. A command sets `GIT_INDEX_FILE` explicitly only for the undo backup. Every other variable is dropped. The child environment is never logged or put in error details: only the redacted argv and the redacted stderr tail are. As built in Round 2; Round 1 issue #4 is resolved;
- spawn without a shell, `windowsHide`, process-group kill on POSIX and `taskkill /T` on Windows, stdout/stderr as async iterables with back-pressure.

Format strings are produced by one `FormatSpec` builder from the capability set: log records start with a `%x1e` sentinel and have a fixed field count per variant (asserted; mismatch → `ParseError`), `for-each-ref` records end with `%00%1e` so `%(worktreepath)` may contain LF, and C-quoted paths in patch headers go through `unquoteCPath()`.

Capabilities (minimum git **2.39**; see ADR-0002): `aheadBehindFormat` (2.41), `reftable` (2.45), `objectFormat` (`sha1` | `sha256`, per repo), `hasCommitGraph` and `changedPathsBloom` (per-repo probes), `fsmonitorBuiltin`. Everything else we rely on (`--batch-command` 2.36, `merge-tree --write-tree` 2.38, `stash --staged` 2.35, `worktree list -z` 2.36, `--end-of-options` 2.24) is below the minimum. The one fallback, ahead/behind versus HEAD below 2.41, is lazy and limited to visible refs.

## 12. Cross-cutting concerns

| Concern | Mechanism |
|---|---|
| Logging | Kernel `Logger` (structured, child loggers with `repoId`/`correlationId`); sinks in `adapter-node` (pino async destination, console, ring buffer for diagnostics). Never per record in parsing hot paths; counters and sampling instead |
| Metrics | `Metrics` interface in kernel (counters, histograms); lock hold time, scheduler queue depth/wait, refresh durations, cache hit ratios, spawn cost; exported by `doctor` |
| Configuration | Git config through `ConfigPort` (read with `--show-scope --show-origin`, writes scoped); app state through `DocumentStorePort` (JSON documents, zod schemas, numbered migrations, atomic writes, external-change watch) |
| Secrets | `Secret` brand; redaction at `AppError.create` (URL userinfo is redacted, except a bare SSH login such as `ssh://git@host:7999/x`, which is not a credential); credential storage behind `CredentialStorePort` (0.3) using the user's git credential helpers, never argv. As built in Round 2, `createCore` uses `GitCredentialStore` for both git credentials and hosting tokens; there is no OS-keychain store yet and plaintext helpers (`store`) are not refused |
| Internationalisation | `Message { key, fallback, params }` on every user-facing string; hosts translate |
| Cancellation and timeouts | `AbortSignal` only; linked signals (request, session, host); per-command `cancellable: 'queued-only' \| 'cooperative' \| 'kill'`; local writes are `queued-only`, network commands `kill` |
| Stale `index.lock` | Never deleted silently; removed only when created by our own child after our spawn and that process tree is gone; otherwise `ErrorCode.IndexLocked` with guidance |
| Cross-platform | Paths normalised to forward slashes for repo-relative paths (`RepoRelativePath`), native for `RepoPath`; CRLF preserved in patches; long-path prefix and `EBUSY` retries on Windows; `cat-file` pools disposed before `fetch`/`gc`/`maintenance` so pack files can be deleted on Windows |
| Non-UTF-8 paths | Decoded lossily with `pathLossy: true`; asserted in tests, documented as a 0.x limitation |
| Offline and no account | Nothing in 0.1–0.2 calls `HttpClientPort` unless avatars are enabled; an integration suite asserts it |
| Diagnostics | `doctor`: git installation, capabilities, scheduler and governor state, watcher backend, ring-buffer log export |

## 13. Undo and history safety

- `RepoSnapshot = { head, refs (packed blob of for-each-ref output), indexTree?, backup?, at, worktree }`, materialised as a **snapshot commit** appended to a chain under the single ref `refs/git-averse/undo` (parents: previous snapshot, HEAD commit, backup commit). One ref keeps every snapshot reachable through `gc`, costs nothing in `for-each-ref` and `packed-refs`, and is filtered at the port level (`RefsPort` never returns `refs/git-averse/*`). `git push --mirror` would push it; documented.
- The journal is JSONL in app data, keyed by repository identity (`realpath(commonDir)`, upgraded to `.git/git-averse/id` on the first write operation; opening a repository never writes into it), with entries per worktree.
- Backups use `UndoBackupStrategy`: taken only when the operation discards worktree data (`reset --hard`, forced checkout, discard, `clean`) and the touched paths are dirty; built with a temporary index (`add -A`, `--force` only when the discard targets ignored files) and `write-tree`, with a size cap and a warning.
- Guarantees per command kind are tabulated in the implementation plan: refs and HEAD always; index when it was mergeable at snapshot time; worktree only for files captured in the backup. Undo uses compare-and-swap and never forces. Snapshots are pruned by count and age.

## 14. Extension points

| Extension | Contract | How it plugs in |
|---|---|---|
| gitoxide accelerator (`adapter-gix`, later) | implements `GraphSourcePort` (columnar batches), optionally `GraphLayoutPort`, `StatusPort` | `createCompositeEngine([gix, cli])` in the host; must pass the same contract suites and property tests (incremental == batch, lane invariants) as the TypeScript implementations |
| Bundled git (1.0) | `GitLocator` strategy | Locator tries bundled, then preferred path, then `PATH`; capabilities probed per installation |
| Hosting providers (0.5) | `HostingProviderPort` + `ProviderRegistry` | One adapter package per provider (GitHub, GitLab, Bitbucket Cloud and Data Center, Azure DevOps, Gitea/Forgejo) passing a shared contract suite against recorded fixtures |
| Graph decorations | `DecorationProvider` on `RefDecorator` | PR, merged-PR and CI badges from integrations without changing `domain/graph` |
| Commands | `CommandRegistry.register(handler)` | New mutations get validation, locking, snapshots, journaling and palette discovery for free |
| API surface | `MethodGroup` registered on `ApiServer` | `api-local`, `api-remote`, … add methods and events per wave; a compile-time check ensures every method has a schema and a handler |
| Storage | `DocumentStorePort` | JSON files today; a different store (e.g. SQLite) later without touching services |
| Logging and metrics | `LoggerSink`, `Metrics` | Hosts choose sinks |
| Transports | `Transport` interface | In-process and MessagePort now; stdio JSON-RPC (MCP server, companion CLI) later with the same envelope round-trip tests |
| Credential and SSH handling (0.3) | `CredentialStorePort`, `AskpassBridge` | Session store, git credential helpers; OS keychains later (not built in Round 2) |

## 15. Glossary

- **Session**: one opened repository (worktree) with its engine, lock, caches, refresh scheduler and event bus.
- **Generation**: per-area counter bumped on every detected change; caches and handles are versioned by it.
- **Handle**: an immutable, server-side view (e.g. a loaded graph) addressed by id from the API.
- **Contract suite**: a port-level test suite executed against every implementation of that port (real adapter, fake, composite).
- **Golden corpus**: recorded git output per git version, checked into the parser package, with expected parsed results.
