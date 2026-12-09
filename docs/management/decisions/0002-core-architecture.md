# ADR-0002: Core architecture and package boundaries

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-20

## Context

[ADR-0001](0001-tech-stack.md) fixed the stack (Electron + TypeScript, git CLI as the engine, optional gitoxide accelerator) and added a phasing rule: the core logic is built and tested headless before any UI. The product owner confirmed that direction and asked for a code-level architecture that scales, uses appropriate design patterns and engineering practice, and is covered by strong unit and integration tests. Several agents of different capability will implement modules in parallel, so module boundaries must be disjoint and mechanically enforced.

Constraints: Node 18.20 and npm 10 on the development machine (no pnpm), git 2.43 locally, Linux dev box but cross-platform code (Windows paths, CRLF, macOS), TypeScript strict, Vitest, `docs/` Markdown-only, code under `packages/`. The core must not depend on Electron or any UI and must later run inside an Electron `utilityProcess`.

The draft architecture went through three reviews (scalability and concurrency, engineering, feature coverage). The decisions below integrate them; section "What the reviews changed" records what was accepted and what was rejected.

## Options considered

### Architectural style

| Option | Pros | Cons |
|---|---|---|
| **Layered hexagonal (kernel → domain → ports → application → adapters → api → host)** | Core testable without git/Node/Electron; adapters replaceable (gix, bundled git); clear ownership per layer; proven in shipped Git GUIs and editor Git integrations | More packages and interfaces up front |
| Feature-sliced monolith (one package per feature, each owning its git calls) | Fewer cross-package types early | git invocation, parsing, locking and caching would be duplicated or leak between slices; a gix accelerator could not be swapped in |
| Thin wrapper around dugite + ad-hoc services | Fastest first demo | No place for scheduling, caching, undo or capability handling; every reviewer's scalability concern would resurface in the UI phase |

### Engine interface shape

| Option | Pros | Cons |
|---|---|---|
| One `GitEngine` interface extending every port | One type to pass around | Every fake implements ~28 methods; every service compiles against ports it does not use; adding `RebasePort` in 0.4 changes 0.1 code |
| **`GitEngine` as a record of ports; services take `Pick<GitEngine, …>`** | Real interface segregation; minimal fakes; later ports are optional members | Slightly more verbose constructor signatures |

### Git invocation package layout

| Option | Pros | Cons |
|---|---|---|
| One `adapter-git-cli` package with sub-folders | Fewer packages | Seven modules editing one `package.json`/barrel in parallel; pure parsers mixed with Node process code |
| **Three packages: `git-cli-parsers` (pure), `git-cli-exec`, `git-cli-engine`** | Parsers are browser-safe and property-testable in isolation; disjoint ownership; engine folders (`read/`, `write/`, …) owned by one module each | One more package to wire |

### Graph data model

| Option | Pros | Cons |
|---|---|---|
| Stream full `Commit` objects into a store | Simple | 1–2 GB of heap for 1M commits; cannot meet the 100k-rows-under-40 MB target |
| **Columnar store fed by `GraphSourcePort` batches (packed OIDs, `Uint32Array` parents, interned authors), details lazy** | Memory bound by typed arrays (target: 1M rows ≤ 150 MB); zero-copy to a worker or renderer; the gix accelerator returns the same batches | Two read tiers (graph vs details) to keep consistent |

### Undo storage

| Option | Pros | Cons |
|---|---|---|
| One pinned ref per snapshot under `refs/gitaverse/undo/<id>/*` | Trivial to write | Thousands of refs slow `for-each-ref`, bloat `packed-refs`, show in `log --all`, are pushed by `--mirror` |
| Everything under `.git/gitaverse/` outside `refs/` | Invisible to other tools | Not reachable for `gc`; objects would be pruned |
| **One ref `refs/gitaverse/undo` pointing at a chain of snapshot commits + JSONL journal in app data** | gc-safe; constant ref count; pruning rewrites a short chain; filtered at the port level | One ref visible to `--mirror` and `--all` (documented) |

### Watcher

| Option | Pros | Cons |
|---|---|---|
| chokidar 3 for everything | Pure JS, simple | One inotify watch per directory and a JS stat tree per file: hits `max_user_watches` and uses hundreds of MB on Chromium-sized trees; polling fallback is CPU-heavy |
| **Two levels: shallow `fs.watch` for the git dir, `@parcel/watcher` for the worktree** | Native recursive watching with native ignore globs on all three OSes; N-API, so no Electron rebuild; graceful degradation to re-status on focus/interval | A native dependency (prebuilt for win/mac/linux × x64/arm64) |

### Runtime target

| Option | Pros | Cons |
|---|---|---|
| Node 18 as the permanent target | Matches the dev box | EOL since April 2025; Vitest 4 needs Node ≥ 20; the real host (Electron) runs Node 22; APIs like `AbortSignal.any` differ |
| **Electron's Node (22) as the production ABI, Node 18.20 as a temporary dev floor** | Code is written for the real host; the floor keeps the dev box working | A short list of banned APIs and a two-version CI matrix until the box moves to Node 22 |

## Decision

1. **Style:** layered hexagonal architecture with strict downward dependencies, documented in [architecture.md](../../documentation/architecture.md) §3–§4. Layers: kernel (L0), domain (L1), ports (L2), application (L3), adapters (L4), api (L5), hosts (L6). Test packages (`testing`, `git-fixtures`, `application-testing`) sit beside the layers and are never imported by production code.
2. **Packages** (npm workspaces, `packages/*`, ESM, TypeScript project references): `kernel`, `domain`, `ports`, `application`, `git-cli-parsers`, `git-cli-exec`, `git-cli-engine`, `adapter-node`, `adapter-gpg`, `api`, `api-local`, `host-node`, `testing`, `git-fixtures`, `application-testing`. Later waves add `adapter-credentials`, `adapter-hosting-*`, `adapter-pty`, `adapter-gix`, `api-remote`, `api-rewrite`, `api-hosting`, `api-productivity`, `host-electron`. The allowed import matrix is in architecture.md §4 and enforced by `dependency-cruiser` and `eslint-plugin-boundaries` in CI; cycles (including type-only) fail the build.
3. **Module ownership is by directory.** Each implementation module owns exactly one directory and edits nothing outside it; package barrels and `package.json` files are touched only at the lead's integration step. Modules in the same package (for example `application/src/session` and `application/src/queries`) are disjoint.
4. **Engine shape:** `GitEngine` is a record of ports with `capabilities` and `dispose()`; later-wave ports are optional members. Services depend on `Pick<GitEngine, …>`. A `CompositeGitEngine` routes per port (per call for `GraphSourcePort`) and falls back on `ErrorCode.Unsupported`, which is how the gitoxide accelerator will plug in.
5. **Graph:** `GraphSourcePort` yields columnar batches; `domain/graph` stores them in typed arrays with an open-addressing OID index and supports SHA-1 and SHA-256 object formats; `GraphLayoutPort` has a TypeScript default and may be replaced by a worker or native implementation. Commit details are a separate lazy tier.
6. **Concurrency:** reader-writer `RepoLock` with writer priority and three read classes (snapshot, working-tree, write); `ProcessScheduler` with priority classes, reserved interactive slots, aging and per-repo quotas; per-area generations with compare-and-set caches; refresh driven by lock events with buffered, fingerprint-deduplicated watcher events; `ResourceGovernor` for global byte and process budgets. Details in architecture.md §9.
7. **Error model:** `Result`/`AsyncResult` for expected failures, exceptions only for defects and only converted at the API and command boundaries; a single `AppError` shape built by one redacting constructor; stream completion as `Result<StreamSummary>`; ordered stderr classification with a no-false-positive golden corpus. Details in architecture.md §10. Cancellation uses `AbortSignal` only, with kernel helpers.
8. **Git invocation:** immutable `GitCommandBuilder` with allowlisted environment, `--end-of-options`, literal pathspecs by default with a typed opt-out, a `Secret` brand that cannot reach argv, and `FormatSpec`-generated format strings with sentinels and asserted field counts. Minimum supported git is **2.39** (Debian 12); the only capability-gated fallback is ahead/behind versus HEAD (`%(ahead-behind:)`, 2.41), kept lazy and limited to visible refs. The minimum is revisited when bundled git ships (1.0).
9. **Undo:** one ref `refs/gitaverse/undo` pointing at a chain of snapshot commits, a JSONL journal in app data keyed by repository identity, compare-and-swap on restore, port-level filtering of `refs/gitaverse/*`, backups only for data-discarding operations, pruning by count and age. The journal entry is appended and fsynced before refresh.
10. **Runtime:** production ABI is the Node bundled with the pinned Electron (22). Development floor is Node 18.20 (`engines: ">=18.20"`), enforced by `@types/node@18` and a CI matrix on 18 and 22. Banned: `using`/`Symbol.dispose`, `AbortSignal.any`, `Array.prototype.toSorted` and other post-18 APIs. Vitest stays on 3.x until the floor moves.
11. **Boundary:** zod schemas are the single source of wire types (`z.infer`); Round 1 ships `InProcessTransport` and `MessagePortTransport` only; stdio JSON-RPC waits for the MCP/companion-CLI work. zod is also used for persisted documents (app state, journal); never per record in hot paths.
12. **Watcher:** two-level watching with shallow `fs.watch` for the git directory and `@parcel/watcher` for the worktree, behind `FileWatcherPort`.
13. **Logging:** kernel `Logger` interface is dependency-free; pino (async destination) only in `adapter-node`/hosts; a ring-buffer sink for diagnostics.
14. **Scope of Round 1:** the full headless core for 0.1 (read-only) and 0.2 (local operations), including app state needed by 0.1 features, patch algebra, signing, hooks management and the undo journal. See the [implementation plan](../implementation-plan.md).

## What the reviews changed

Accepted (and where it landed):

- Scalability review: columnar graph model and lazy details (decision 5); commit-graph probe with date-order fallback and `commit-graph write` pulled into Round 1 (`MaintenancePort`, `CommitGraphService`); per-area generations, buffered events, fingerprint dedupe, reftable and per-worktree path classification (decision 6); read classes and preemptible worktree reads (6); cheap refs pass plus lazy enrichment and incremental `for-each-ref` for loose refs; scheduler fairness (6); `cat-file --batch-command`, size thresholds, pool disposal before network/maintenance commands; `@parcel/watcher` (12); adaptive debounce, visibility input, untracked-files degradation, idle `update-index --refresh`; two-phase diffs with byte caps and `-M` only by default; cancellation classes per command and the stale `index.lock` policy; single-ref undo storage (9); `CompositeGitEngine`, `GraphSourcePort`, `GraphLayoutPort` (4, 5); `ResourceGovernor` (6); time-slicing, byte-scanning parsers, windowed rows, event coalescing; immutable graph handles with `graph.replaced`; `ControllableProcessSpawner` and `fc.scheduler` interleaving tests (ADR-0003); literal pathspecs as a default, sentinel-framed records, async pino, spawn benchmark, `Release` instead of `Disposable`.
- Engineering review: `testing` split from `application-testing` (2); engine as a record of ports (4); real-git-first contract suites and narrow fakes (`InMemoryReadModel`, scripted write stubs) instead of a full in-memory git model (ADR-0003); three git-cli packages (2); Node runtime policy (10); `AbortSignal` only (7); error-model rules a–e (7); compare-and-set caches and subscriber-counted single-flight (6); lock-event-driven refresh and the external-process policy (6); undo guarantees table, CAS restore, pruning, port-level filtering, observable-state comparison (9); journal append before refresh (9); `ahead-behind` removed from the base format, `FormatSpec`, git-version CI matrix (8); parser framing fixes and `unquoteCPath` (8); allowlisted env, `--end-of-options`, `Secret` brand (8); two transports in Round 1 and zod as the source of truth (11); flakiness controls (ADR-0003); pattern names corrected (reader-writer lock, not Unit of Work); `Identity` type and complete return types on ports; packed-blob snapshot of all refs; Stryker scope and separate benchmark job (ADR-0003); M-14 patch algebra kept separate.
- Coverage review: an `appstate` module in Round 1 for F-003/F-005/F-006/F-019/F-020/F-021; `StashPort.applyPaths` and `rename`; `UndoBackupStrategy` with a temporary index for untracked discards; `SigningService` + `GpgPort` + `adapter-gpg` in Round 1; `HooksService`, `op.output` events and `HookRejected`; `LaneLayoutOptions { compact, pinnedBranch }` and `NearestBranchResolver` in the graph engine; Bitbucket Data Center as an explicit adapter (0.5); `AvatarService` with `HttpClientPort` in ports and `NodeHttpClient` in `adapter-node`; `DecorationProvider` plug-in point; `DiffOptions`, `text/` codecs and word diff; `WorkingTreePort.applyPatch` and `PublishedStateService`; `parseTrailers` in domain; `BlobInfo`; offline integration suite; traceability matrix in the implementation plan; M-34 moved to the 1.0 wave; UI-only features listed explicitly.

Rejected or modified, with reasons:

- **Minimum git 2.41** (engineering review): kept at **2.39**. Debian 12 ships 2.39 and is supported until 2028; with lazy enrichment, the only 2.41-gated feature (`%(ahead-behind:)` against HEAD) is cheap to fall back from, and the CI matrix tests 2.39 in a container. The scalability review reached the same conclusion.
- **chokidar** (engineering review's "fine, pin the major"): replaced by `@parcel/watcher` for the worktree. The inotify and memory limits on large trees are structural, not configuration problems; the native module is N-API and prebuilt for every target.
- **Repository id written to git config on first open** (engineering review): opening a repository must not modify it (a read-only viewer must leave the repository untouched). The journal is keyed by `realpath(commonDir)` and upgraded to a `.git/gitaverse/id` file on the first *write* operation.
- **Reflog-based pinning** (scalability review): a single ref with a chain of snapshot commits gives the same gc safety without depending on per-ref `reflogExpire` configuration, and pruning is explicit.
- **Merging `adapter-node` into `host-node`** (both reviews offered it as a size reduction): rejected; the host is a composition root and must not contain adapter code, and other hosts (Electron) will reuse the adapters.
- **Worker-thread lane layout in Round 1** (scalability review): deferred. `GraphLayoutPort` is designed for it and the time-sliced in-process layout must meet the benchmark first; a worker implementation is added only if it does not.
- **Dedicated `ADR-0003` for the error model** (engineering review): the task reserves 0003 for testing; the error model is decided here (decision 7) and specified in architecture.md §10.
- **Three API transports** (draft): reduced to two for Round 1, as the engineering review suggested.

## Consequences

**Positive**
- Every layer can be built and tested by an independent agent in parallel; the import matrix and directory ownership prevent accidental coupling.
- Large-repository behaviour is designed in: memory bound by typed arrays, lazy enrichment, bounded caches, fair scheduling, no lock held across long reads.
- The gitoxide accelerator, bundled git, hosting providers, extra transports and a different storage backend each have a defined seam.
- Undo is multi-level, gc-safe, and never destroys external changes.

**Negative / costs**
- Fifteen packages in Round 1 and more later; the scaffold step must set up project references, lint boundaries and a shared Vitest config before any module starts.
- Two read tiers (graph vs details) and per-area generations add concepts that every service author must learn; the architecture document and the application-testing DSL exist to keep that cost low.
- A native watcher dependency and, later, a native pty and gix addon require prebuilt binaries in CI.
- The Node 18 floor delays Vitest 4 and some language features until the development machines move to Node 22.

**Follow-up**
- Scaffold step creates the workspace, shared tooling and CI matrix (see the implementation plan, "Scaffold").
- ADR-0003 fixes the testing strategy that enforces these boundaries.
- A later ADR picks the UI framework and the `host-electron` layout; another decides whether `adapter-gix` ships, measured against the `GraphSourcePort` contract and benchmarks.
- The licence decision (README) is still open; every dependency chosen here is MIT, Apache-2.0 or ISC, so any OSI licence remains possible.

## Amendment 2026-10-21: environment passed to git

- **Status:** Accepted (2026-10-21). Resolves Round 1 open issue #4 ([round-1-report.md](../../archive/round-1-report.md) §7, item 5).
- **Amends:** decision 8 (git invocation) and architecture.md §11.

### Context

Round 1 passed git only a narrow allowlist of inherited variables. That broke two things:

- Signing failed for anyone with a non-default GnuPG home, because `GNUPGHOME` was dropped before git ran `gpg.program`.
- The 0.3 remotes work could not honour the user's SSH setup: `GIT_SSH_COMMAND`, `GIT_SSH`, askpass programs and display variables never reached git. The 0.3 plan promises that the core "never overrides `GIT_SSH_COMMAND`".

The original goal still holds. A variable that redirects git to another repository, index, configuration or executable must never leak in from the parent process, and no secret may reach a log.

### Decision

The child environment of every git process is built in one place: `git-cli-exec/src/command/env.ts`, applied by `GitLocator` and `GitCommandBuilder`, and re-checked by `validateCommand`. It is the union of four sets, in increasing precedence:

1. **Inherited, allowlisted.** These variables are copied from the parent process when present. On Windows, names are compared case-insensitively and keep their original spelling.

   | Group | Variables | Why |
   |---|---|---|
   | Process basics | `PATH`, `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `SystemRoot`, `TEMP`, `TMP`, `TMPDIR`, `LANG`, `XDG_CONFIG_HOME`, `XDG_RUNTIME_DIR` | Find programs, the global config and temporary directories. `XDG_RUNTIME_DIR` locates agent and Wayland sockets. |
   | Signing | `GNUPGHOME` | The keyring that `gpg.program` uses. |
   | SSH | `SSH_AUTH_SOCK`, `GIT_SSH`, `GIT_SSH_COMMAND`, `GIT_SSH_VARIANT`, `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE` | The user's SSH client, keys and agent. |
   | Credential prompts | `GIT_ASKPASS` | The user's askpass program. An askpass extra set by the core (0.3 `CredentialStorePort`) replaces it per command. |
   | Display and keyring | `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `DBUS_SESSION_BUS_ADDRESS` | Graphical askpass and pinentry, and the libsecret credential helper. |
   | TLS trust | `GIT_SSL_CAINFO`, `GIT_SSL_CAPATH`, `SSL_CERT_FILE`, `SSL_CERT_DIR` | Corporate certificate authorities. |
   | Proxies | `http_proxy`, `https_proxy`, `ftp_proxy`, `all_proxy`, `no_proxy`, in any letter case | Proxy setup, matched by the pattern `^(http\|https\|ftp\|all\|no)_proxy$` with the `i` flag. |

   These variables come from the user's own environment, so they carry the same trust as `PATH`. Some of them name programs that git runs. Variables that name programs are still refused when they come from the core's own input: as `-c` keys (`core.sshCommand`, `core.askPass`, `gpg.program` and the rest stay off the `-c` allowlist), and as argv options.

2. **Trace variables, opt-in only.** `GIT_TRACE` and every other `GIT_TRACE*` variable (`GIT_TRACE2*`, `GIT_TRACE_CURL`, `GIT_TRACE_PACKET` and so on) are inherited only when the host turns on the `EnvPolicy { inheritTrace: true }` opt-in. The opt-in is set through `GitLocatorDeps.envPolicy`, which `host-node` exposes as `CoreOptions.inheritGitTrace`. It is off by default. When it is on, `GIT_TRACE_REDACT=1` is **pinned**: it is never inherited, an extra cannot override it, and `validateCommand` refuses a traced command without it.

3. **Explicit extras.** These are the variables a command passes with `GitCommandBuilder.env()`, for example `GIT_INDEX_FILE` for the undo backup or an askpass program in 0.3. An extra replaces an inherited variable with the same name. Extra values that contain a registered `Secret` or a credential pattern are refused.

4. **Pinned.** These are always set and cannot be overridden:
   - `GIT_TERMINAL_PROMPT=0`: git never waits on a terminal.
   - `LC_ALL=C`: stable, untranslated output for the stderr classifier and the parsers. It overrides any inherited `LANG`.
   - `GIT_FLUSH=1`.
   - `GIT_OPTIONAL_LOCKS=0` for read-only commands.
   - `GIT_TRACE_REDACT=1` when tracing is on.

**Never inherited.** These names are dropped whatever the other rules say: `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_CONFIG*`, `GIT_EXEC_PATH`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_OBJECT_DIRECTORY`, `GIT_NAMESPACE`, `GIT_COMMON_DIR` and `GIT_CEILING_DIRECTORIES`. Without the opt-in, `GIT_TRACE*` is dropped too. Any variable that is not listed above is also dropped. That includes `GIT_SSL_NO_VERIFY`, `GIT_PROXY_COMMAND`, `GIT_EDITOR`, `EDITOR` and tokens such as `GITHUB_TOKEN`.

**Secrets stay out of logs.**

- The child environment is never logged and never placed in error details. Logs and errors carry `redactedArgv` and, for failures, the stderr tail. Both pass through the kernel's redacting `AppError` constructor and logger. Inherited values such as proxy URLs with credentials, askpass paths and SSH commands are therefore passed to git but never recorded.
- Extra values are checked with `redact()`. A value that redaction would change is refused, so a `Secret` cannot travel through the environment. Secrets travel only on stdin or through askpass.
- With tracing on, git itself redacts `Authorization` headers and cookies, because `GIT_TRACE_REDACT=1` is pinned. Users should point the trace at a file path rather than `1`. A trace sent to stderr ends up in the redacted stderr tail and can confuse error classification.
- Adding a variable to the allowlist is a security review. `allowlists.test.ts` pins the exact lists, so any change shows up as a test diff.

### Tests

- Unit tests: `git-cli-exec/src/command/{allowlists,git-command}.test.ts` cover the lists, the case rules, the trace opt-in, pinning, the precedence of extras and `validateCommand`. `locate/git-locator.test.ts` covers the locator policy. `exec/decorators.test.ts` checks that no env value appears in log records or error details. `host-node/src/core.test.ts` covers `inheritGitTrace`.
- Integration test: `git-cli-exec/src/command/env.int.test.ts` runs real git with local stand-in programs and no network. `GIT_SSH_COMMAND` reaches git. The SSH child sees `GNUPGHOME` and the pinned variables, but not a non-allowlisted variable, `GIT_SSL_NO_VERIFY`, `EDITOR` or a non-opted-in `GIT_TRACE`. `commit.gpgsign` runs `gpg.program` with the inherited `GNUPGHOME`. `GIT_TRACE` takes effect only with the opt-in.

### Consequences

- Signing works with a non-default GnuPG home. The 0.3 remotes work can rely on the user's SSH and askpass setup, and can override askpass per command.
- More of the parent environment can influence git, but only through variables the user controls and that git documents for this purpose. Variables that redirect repositories or configuration remain blocked.
- `GitInstallation` gains the optional `envPolicy`, and `GitCommand` gains the optional `inheritTrace`. Both are additive.
