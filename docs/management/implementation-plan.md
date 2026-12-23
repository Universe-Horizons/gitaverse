# Implementation plan — headless core

> Much of this page is the history of the 2026 TypeScript-to-Rust port. The traceability table of section 7 is current: the workspace check `cargo xtask check-traceability` reads it, so update it when you add a feature.

Module-level plan for building the Gitaverse core before any UI, per [ADR-0002](decisions/0002-core-architecture.md) and [ADR-0003](decisions/0003-testing-strategy.md). The [architecture](../documentation/architecture.md) describes the design; this page says who builds what, in which order, with which tests. Last updated: 2026-10-21 (Round 1 closed; see the [Round 1 report](../archive/round-1-report.md)).

> **Status (2026-10-27):** this plan was written for the TypeScript core of Rounds 1 and 2, and its module sections keep the TypeScript package paths (`packages/...`), interfaces and tooling as they were planned and built. That implementation was ported to Rust and retired on 2026-10-27. Each module now lives in the Rust crate mapped in [rust-port-plan.md §2](rust-port-plan.md#2-crate-map) ([section 9](#9-module-ids-and-their-crates) lists the crate of each module ID); the scaffold of section 2 is replaced by the Cargo workspace ([contributing.md](../documentation/contributing.md)). The module IDs, features, test codes and the traceability table (section 7, checked by `cargo xtask check-traceability`) still apply.

## 1. How to read this plan

- **Module** = one unit of work owned by one agent, with exactly one directory it may edit. Directories are disjoint, so modules in the same wave run in parallel without conflicts. Package barrels, `package.json` files and CI are edited only by the lead at the integration step that closes each wave.
- **Wave** = a set of modules with no dependencies among themselves. A module starts when all modules in its `depends on` list are integrated. Waves are numbered by dependency depth; a wave may contain modules of different product versions (pure work is pulled forward).
- **Complexity → tier**: H → Opus agent, M/L → Sonnet agent. The lead (Fable) owns the architecture, freezes ports, integrates every wave, reviews every H module and runs the gates. A Sonnet "test auditor" reviews coverage, mutation and flakiness per wave.
- **Test codes**: U unit, T type-level, P property, G golden, C contract, I integration (real git), E end-to-end (API), B benchmark, M mutation. See [testing.md](../documentation/testing.md).
- **Round 1** = Waves 0–7: the headless core for 0.1 (read-only) and 0.2 (local operations). Later waves are scoped but not detailed to the same depth.

## 2. Scaffold step (lead, before Wave 0)

The scaffold creates the workspace and shared tooling; no module may add root-level tooling later.

| Item | Content |
|---|---|
| Root `package.json` | `"private": true`, `"type": "module"`, `"workspaces": ["packages/*"]`, `"engines": { "node": ">=18.20" }`, scripts: `build` (`tsc -b`), `check` (types + lint + format + boundaries), `test`, `test:int`, `test:all`, `coverage`, `bench`, `mutation`, `golden:record`, `clean` |
| Root dev dependencies | `typescript@5`, `vitest@3`, `@vitest/coverage-v8@3`, `fast-check@4`, `@types/node@18`, `eslint@9`, `@eslint/js@9`, `typescript-eslint@8`, `eslint-plugin-import-x@4`, `eslint-plugin-boundaries@5`, `eslint-config-prettier@10`, `prettier@3`, `dependency-cruiser@16`, `@stryker-mutator/core@8`, `@stryker-mutator/vitest-runner@8`, `tsx@4`, `npm-run-all2@7` (≥ 7.0.1), `rimraf@5` |
| `tsconfig.base.json` | strict set from coding-standards.md §1 (the TypeScript standards, retired 2026-10-27); `tsconfig.json` at the root with `references` to every package; each package has `tsconfig.json` (`composite: true`, `rootDir: src`, `outDir: dist`) and `tsconfig.test.json` |
| `vitest.workspace.ts` | one project per package; `*.int.test.ts`/`*.e2e.test.ts` in a `forks` pool project; coverage thresholds per package group; `setupFiles` for `FC_SEED`/`FC_NUM_RUNS` |
| `eslint.config.js` | flat config per coding standards; `boundaries` element types = packages; per-package `no-restricted-imports`/`no-restricted-globals` |
| `.dependency-cruiser.cjs` | allowed edges from architecture §4; `no-circular`, `no-orphans`, `not-to-test-packages` |
| `stryker.config.json` | per scoped package |
| `.github/workflows/` | `check.yml` (ubuntu, Node 18 and 22), `matrix.yml` (OS × git), `bench.yml`, `mutation.yml`; container images with git 2.39 and latest. None at present: removed on 2026-10-28, see [ci-cd.md](../infrastructure/ci-cd.md) |
| Package template | `packages/<name>/{package.json, tsconfig.json, tsconfig.test.json, vitest.config.ts, src/index.ts, README.md}` created empty for every Round 1 package so modules only fill their directory |
| Misc | `.nvmrc` (18.20.8 now, 22 later), `.editorconfig`, `.prettierrc`, `.gitattributes` (`* text=auto eol=lf`, golden inputs `-text`), `CODEOWNERS` per module directory |

Runtime dependencies per package: `adapter-node` → `@parcel/watcher@2`, `pino@9`, `undici@6`; `application`, `api`, `api-local` → `zod@3`; `host-node` → `commander@12`; `testing` → `fast-check@4` (peer: `vitest@3`). All are MIT or Apache-2.0 and support Node 18.

## 3. Round 1 at a glance

| Wave | Modules (tier) | Gate to the next wave |
|---|---|---|
| 0 | M-01 kernel (Opus) · M-02 domain-model (Sonnet) · M-03 git-fixtures (Sonnet) | boundaries lint passes; fixtures deterministic (same OIDs twice and across OSes); isolated env verified |
| 1 | M-04 ports (Opus) · M-05 git-cli-parsers (Opus) · M-06 graph-engine (Opus) · M-07 text-codecs (Sonnet) · M-08 patch-algebra (Opus) | ports frozen (lead sign-off); golden corpus for git 2.43 recorded for every parser; graph bench baseline; patch oracle green |
| 2 | M-09 test-doubles (Opus) · M-10 adapter-node (Opus) | contract harness binds fakes; spawner/watcher I tests green on the OS matrix; spawn-cost bench per OS recorded |
| 3 | M-11 git-cli-exec (Opus) · M-12 repo-session (Opus) | builder safety properties; stderr corpus ≥ 40 cases with no false positives; lock/cache/refresh interleaving properties green |
| 4 | M-13 git-cli-read-engine (Opus) · M-14 git-cli-write-engine (Opus) · M-15 app-state (Sonnet) · M-16 application-testing (Sonnet) | all read and write port contracts green on the git-version matrix (2.39 / 2.43 / latest × 3 OSes) |
| 5 | M-17 query-services (Opus) · M-18 command-pipeline (Opus) | graph open bench targets; watcher-driven invalidation e2e; journal-before-refresh and CAS tests green |
| 6 | M-19 api (Opus) · M-20 local-services (Opus) · M-21 signing-service (Sonnet) · M-22 adapter-gpg (Sonnet) | API e2e through both transports; every command on real repos with undo/redo against `observableState` |
| 7 | M-23 host-node (Sonnet) · M-24 api-local (Sonnet) | `gitaverse-core open . graph --json` on all OSes → **0.1 core milestone**; lead integrates `api-local` into `createCore` → **0.2 core milestone** (end of Round 1) |

24 modules: 15 Opus, 9 Sonnet. Critical path: M-01 → M-04 → M-09 → M-11 → M-13 → M-17 → M-19 → M-23.

### Round 1 status (2026-10-21)

All 24 modules are **Done**: implemented, reviewed (Fable; M-20 by Opus) and integrated. `createCore` registers `api-local`, so the **0.1** and **0.2 core milestones are reached** on Linux with git 2.43. Numbers and issues are in the [Round 1 report](../archive/round-1-report.md).

| Wave | Modules | Status | Gate evidence and gaps |
|---|---|---|---|
| 0 | M-01, M-02, M-03 | Done | boundaries lint and isolated env verified |
| 1 | M-04, M-05, M-06, M-07, M-08 | Done | golden corpus for git 2.43 only; patch oracle green; graph bench exists but no baseline gate |
| 2 | M-09, M-10 | Done | contract harness binds fakes; watcher/spawner I tests green on Linux only; open defect: `@parcel/watcher` misses some new nested directories |
| 3 | M-11, M-12 | Done | builder safety properties and interleaving properties green |
| 4 | M-13, M-14, M-15, M-16 | Done | read and write contracts green on Linux and git 2.43; OS × git-version matrix not run yet |
| 5 | M-17, M-18 | Done | journal-before-refresh and CAS tests green; graph open bench targets not gated |
| 6 | M-19, M-20, M-21, M-22 | Done | API e2e through both transports; every local command undone and redone against `observableState` (application tests use a test-only git engine) |
| 7 | M-23, M-24 | Done | CLI smoke and `createCore` e2e on Linux; OS matrix pending |

Round 2 (Waves 8–12) ran with Opus (H modules, all reviews) and Sonnet (M/L modules) agents only; its status follows.

### Round 2 status (2026-10-21)

Modules M-25 to M-50 are **Done**: implemented, reviewed by Opus and wired into `createCore()` (`host-node/src/features.ts`). The **0.3, 0.4, 0.5 and 0.6 core milestones are reached** on Linux with git 2.43, and the 1.0 backend modules M-49 and M-50 are done. M-51 (`adapter-gix`) is **deferred** until benchmarks justify it. The Round 1 open items on the watcher, the test-only engines and the env allowlist were resolved in the Prepare step. Numbers and issues are in the [Round 2 report](../archive/round-2-report.md).

| Wave | Modules | Status | Gate evidence and gaps |
|---|---|---|---|
| Prepare | watcher fix, ADR-0002 env amendment, shared real test engine, Round 2 scaffolds | Done | parcel retry removed; 2,000 stress rounds per backend without a miss; application and api-local integration tests run on the real engine |
| 8 | M-25, M-26, M-27, M-28 | Done | remote contracts against local bare repos, `git http-backend` and `git daemon` on 127.0.0.1; kill-during-fetch leaves a valid repo; askpass on Linux only; auto-fetch latency bench not gated |
| 9 | M-29, M-30, M-31, M-32 | Done | every conflict type on real git; plans round-trip through real `rebase -i`; rebase undo restores the branch; conflict model mutation 95.06 %, rewrite core 84.03 % |
| 10 | M-33, M-34–M-39, M-40 | Done | shared provider contract green for all six adapters on mocked HTTP; no live endpoint called; Azure root `connectionData` unconfirmed |
| 11 | M-41–M-48 | Done | blame goldens for git 2.43; real node-pty on Linux only; search bench not gated |
| 12 | M-49, M-50 (M-51 deferred) | Done | maintenance on real repos; bundled-git layouts for Windows and macOS not run |
| Integration | `createCore` wiring, 46 e2e flows | Done | all four new API groups end-to-end over both transports; port-extension step still open (report §5) |

The next phase was the Electron UI. ADR-0004 replaced it with the Rust port (the port consolidation step became the first step of its wave 2) and the GPUI app; see the [Rust port plan](rust-port-plan.md).

## 4. Round 1 modules

Each card lists: package · directory · depends on · complexity/tier · features · public interface · patterns · tests.

### Wave 0

#### M-01 `kernel` — `@gitaverse/kernel` · `packages/kernel/src` · deps: — · **H / Opus**
Features: F-149, F-150 (infrastructure). Purpose: the dependency-free primitives every other package uses.
```ts
export type Result<T, E = AppError> = Ok<T> | Err<E>; export type AsyncResult<T> = Promise<Result<T>>;
export const ok: <T>(v: T) => Ok<T>; export const err: <E>(e: E) => Err<E>;
export const Result: { map, mapErr, andThen, all, unwrapOr, fromThrowable, isOk, isErr };
export interface ResultStream<T> extends AsyncIterable<T> { readonly completion: Promise<Result<StreamSummary>>; cancel(): void }
export function createResultStream<T>(producer: (push: (t: T) => Promise<void>, signal: AbortSignal) => Promise<Result<StreamSummary>>): ResultStream<T>;
export type ErrorCode = 'NotARepository' | 'GitNotFound' | 'GitVersionUnsupported' | 'IndexLocked' | 'OperationInProgress' | 'Conflict' | 'NonFastForward' | 'AuthFailed' | 'HookRejected' | 'NothingToCommit' | 'WouldOverwrite' | 'UnrelatedHistories' | 'UnstagedChanges' | 'StaleInfo' | 'DetachedHead' | 'UnknownRevision' | 'InvalidArgument' | 'PreconditionFailed' | 'UndoConflict' | 'Stale' | 'NotFound' | 'Unsupported' | 'Cancelled' | 'Timeout' | 'ParseError' | 'Io' | 'GitFailed' | 'Internal';
export interface Message { readonly key: string; readonly fallback: string; readonly params?: Readonly<Record<string, string | number>> }
export interface AppError { readonly code: ErrorCode; readonly message: Message; readonly retryable: boolean; readonly details: ErrorDetails; readonly cause?: unknown }
export const AppError: { create(init: AppErrorInit): AppError; is(x: unknown): x is AppError; cancelled(): AppError; timeout(ms: number): AppError };
export type Secret = string & { readonly __brand: 'Secret' }; export const secret: (s: string) => Secret; export const redact: (value: unknown) => unknown;
export type Priority = 'interactive' | 'visible' | 'background' | 'maintenance';
export interface CallOptions { readonly signal?: AbortSignal; readonly priority?: Priority; readonly timeoutMs?: number; readonly correlationId?: string }
export interface Release { release(): void }
export function linkSignals(...signals: readonly (AbortSignal | undefined)[]): { readonly signal: AbortSignal } & Release;
export function timeoutSignal(clock: TimerSource, ms: number): { readonly signal: AbortSignal } & Release;
export function onAbort(signal: AbortSignal, fn: () => void): Release; export function throwIfAborted(signal?: AbortSignal): void;
export function deferred<T>(): { promise: Promise<T>; resolve(v: T): void; reject(e: unknown): void };
export interface TimerSource { now(): number; setTimeout(fn: () => void, ms: number): Release }
export class EventBus<M extends Record<string, unknown>> { on<K extends keyof M>(k: K, fn: (e: M[K]) => void): Release; once; emit<K extends keyof M>(k: K, e: M[K]): void; readonly size: number }
export interface Logger { child(bindings: Record<string, unknown>): Logger; trace/debug/info/warn/error(msg: string, fields?: Record<string, unknown>): void }
export interface LoggerSink { write(record: LogRecord): void; flush?(): Promise<void> } export function createLogger(sinks: readonly LoggerSink[], level: LogLevel): Logger;
export interface Metrics { counter(name: string, tags?: Tags): Counter; histogram(name: string, tags?: Tags): Histogram } export const noopMetrics: Metrics;
export class Lru<K, V> { constructor(max: number); get; set; delete; clear; readonly size }
export class ByteBudget { constructor(totalBytes: number); reserve(owner: string, weight: number): ByteBudgetSlice }
export class ByteBoundedLru<K, V> { constructor(slice: ByteBudgetSlice, sizeOf: (v: V) => number); get; set; delete; clear; readonly bytes }
export class SingleValueCache<T> { get(): { value: T; generations: Generations } | undefined; setIfUnchanged(value: T, seen: Generations, current: Generations): boolean; invalidate(): void }
export function singleFlight<A extends unknown[], T>(fn: (...a: A) => Promise<T>, key: (...a: A) => string): (...a: A) => Promise<T>; // subscriber-counted abort
export function yieldEvery(budgetMs: number, clock: TimerSource): { tick(): Promise<void> | undefined };
export function assertNever(x: never): never; export function invariant(cond: unknown, msg: string): asserts cond;
export type Brand<T, B extends string> = T & { readonly __brand: B };
```
Patterns: Result monad, Observer, Null object (`noopMetrics`), Budget. Tests: U (every helper incl. `linkSignals` listener release and `singleFlight` abort counting), P (redact never leaks a `Secret` or URL credential; `ByteBoundedLru` never exceeds its slice; `SingleValueCache.setIfUnchanged` rejects stale writes), T (public surface, `Result` narrowing). I: none. Mutation ≥ 80%.

#### M-02 `domain-model` — `@gitaverse/domain` · `packages/domain/src/model` · deps: M-01 · **M / Sonnet**
Features: F-027, F-053 (trailers), F-149. Purpose: branded value types with validated constructors and the plain records shared by every layer.
```ts
export type Oid = Brand<string, 'Oid'>; export const parseOid: (s: string) => Result<Oid>; export const oidFormat: (o: Oid) => 'sha1' | 'sha256'; export const oidToBytes/oidFromBytes;
export type RefName = Brand<string, 'RefName'>; export const parseRefName: (s: string) => Result<RefName>;   // git check-ref-format rules
export const refKind: (r: RefName) => 'branch' | 'remoteBranch' | 'tag' | 'stash' | 'note' | 'internal' | 'other'; export const shortRef: (r: RefName) => string;
export type RepoPath = Brand<string, 'RepoPath'>; export type RepoRelativePath = Brand<string, 'RepoRelativePath'>; export const parseRepoRelativePath; export const joinRepoPath;
export type Revspec = Brand<string, 'Revspec'>; export const parseRevspec: (s: string) => Result<Revspec>;   // rejects leading '-', NUL, control chars
export interface Identity { readonly name: string; readonly email: string } export const formatIdentity: (i: Identity) => string; export const parseIdentity: (s: string) => Result<Identity>;
export interface RepositoryInfo { readonly id: RepoId; readonly worktree: RepoPath | null; readonly gitDir: RepoPath; readonly commonDir: RepoPath; readonly isBare: boolean; readonly isShallow: boolean; readonly objectFormat: 'sha1' | 'sha256' }
export interface Commit { readonly oid: Oid; readonly tree: Oid; readonly parents: readonly Oid[]; readonly author: Signature; readonly committer: Signature; readonly subject: string; readonly body: string; readonly signature?: SignatureStatus; readonly trailers?: readonly Trailer[] }
export interface Signature extends Identity { readonly time: number; readonly offsetMinutes: number }
export type SignatureStatus = { readonly state: 'good' | 'bad' | 'untrusted' | 'expired' | 'expiredKey' | 'revoked' | 'missingKey' | 'none'; readonly signer?: string; readonly key?: string };
export interface Ref { readonly name: RefName; readonly oid: Oid; readonly objectType: 'commit' | 'tag' | 'tree' | 'blob'; readonly peeled?: Oid; readonly isHead: boolean; readonly upstream?: RefName; readonly upstreamRemote?: string; readonly track?: { ahead: number; behind: number; gone?: boolean }; readonly worktreePath?: string; readonly annotation?: TagAnnotation; readonly aheadBehindHead?: { ahead: number; behind: number } }
export interface HeadState { readonly kind: 'branch' | 'detached' | 'unborn'; readonly ref?: RefName; readonly oid?: Oid }
export interface WorkingTreeStatus { readonly head: HeadState; readonly upstream?: { ref: RefName; ahead: number; behind: number }; readonly entries: readonly StatusEntry[]; readonly stashCount?: number; readonly operation: RepositoryOperationState; readonly untrackedMode: 'all' | 'normal' | 'no'; readonly truncated: boolean }
export interface StatusEntry { readonly path: RepoRelativePath; readonly origPath?: RepoRelativePath; readonly index: StatusCode; readonly worktree: StatusCode; readonly submodule?: SubmoduleStatus; readonly modes: ...; readonly conflict?: ConflictKind; readonly pathLossy: boolean }
export type RepositoryOperationState = { kind: 'none' } | { kind: 'merge'; heads: Oid[] } | { kind: 'rebase'; interactive: boolean; onto?: Oid; headName?: RefName; current?: number; total?: number } | { kind: 'cherryPick'; head: Oid } | { kind: 'revert'; head: Oid } | { kind: 'bisect' };
export interface Diff { readonly files: readonly FileDiffSummary[]; readonly truncated: boolean } export interface FileDiffSummary { path; origPath?; status: 'A'|'M'|'D'|'R'|'C'|'T'|'U'|'X'; similarity?; additions?; deletions?; binary: boolean; modeOld?; modeNew?; submodule?: boolean }
export interface FileDiff extends FileDiffSummary { readonly hunks: readonly Hunk[]; readonly eol: 'lf' | 'crlf' | 'mixed'; readonly truncated: boolean; readonly noNewlineAtEof: { old: boolean; new: boolean } }
export interface Hunk { readonly header: HunkHeader; readonly lines: readonly DiffLine[] } export interface DiffLine { readonly kind: 'context' | 'add' | 'del'; readonly text: string; readonly oldNo?: number; readonly newNo?: number; readonly noNewline?: boolean }
export interface DiffOptions { readonly ignoreWhitespace?: 'none' | 'eol' | 'change' | 'all'; readonly context?: number; readonly renames?: boolean; readonly copies?: boolean; readonly renameLimit?: number; readonly algorithm?: 'myers' | 'minimal' | 'patience' | 'histogram'; readonly maxBytes?: number }
export interface StashRef { readonly index: number; readonly oid: Oid; readonly baseOid: Oid; readonly indexOid: Oid; readonly untrackedOid?: Oid; readonly message: string; readonly time: number }
export interface Worktree { readonly path: RepoPath; readonly head?: Oid; readonly branch?: RefName; readonly isBare: boolean; readonly isDetached: boolean; readonly locked?: { reason?: string }; readonly prunable?: { reason?: string }; readonly isMain: boolean }
export interface Submodule { readonly name: string; readonly path: RepoRelativePath; readonly url?: string; readonly head?: Oid; readonly state: 'initialized' | 'uninitialized' | 'modified' | 'conflict' | 'missing' }
export interface ConfigEntry { readonly key: string; readonly value: string; readonly scope: 'system' | 'global' | 'local' | 'worktree' | 'command'; readonly origin: string }
export interface Blob { readonly oid: Oid; readonly size: number; readonly bytes: Uint8Array; readonly truncated: boolean; readonly info: BlobInfo } export interface BlobInfo { readonly isBinary: boolean; readonly mime?: string; readonly size: number }
export interface Trailer { readonly token: string; readonly value: string } export const parseTrailers: (body: string) => { trailers: Trailer[]; bodyWithoutTrailers: string }; export const formatTrailers;
export interface TreeEntry { readonly path: RepoRelativePath; readonly mode: string; readonly type: 'blob' | 'tree' | 'commit'; readonly oid: Oid; readonly size?: number }
export interface FileHistoryEntry { readonly commit: CommitSummary; readonly path: RepoRelativePath; readonly previousPath?: RepoRelativePath; readonly status: 'A'|'M'|'D'|'R'|'C'|'T' }
export interface CommitSummary { readonly oid: Oid; readonly parents: readonly Oid[]; readonly author: Signature; readonly committed?: number; readonly subject: string }
export type ChangeArea = 'refs' | 'head' | 'index' | 'worktree' | 'stash' | 'config' | 'opState' | 'objects'; export type Generations = Readonly<Record<ChangeArea, number>>;
```
Patterns: Value object, Branded types, Smart constructors. Tests: U (every parser incl. `check-ref-format` rules, trailers incl. folded values and `Co-authored-by`), P (`parseRefName` agrees with real `git check-ref-format` on arbitrary strings — this one is an I test via M-03; `formatTrailers∘parseTrailers` identity; `RepoRelativePath` normalisation idempotent), T (brands do not widen). I: `refname-vs-git.int.test.ts` oracle.

#### M-03 `git-fixtures` — `@gitaverse/git-fixtures` · `packages/git-fixtures/src` · deps: M-01, M-02 (types only) · **M / Sonnet**
Features: infrastructure for every I/C/E test. Purpose: deterministic real-git repositories and the isolated environment.
```ts
export interface IsolatedGitEnv { readonly env: Readonly<Record<string, string>>; readonly home: string; readonly git: string; nextDate(): string; dispose(): Promise<void> }
export function makeIsolatedGitEnv(opts?: { git?: string; autocrlf?: boolean; extraConfig?: Record<string, string> }): Promise<IsolatedGitEnv>;
export class RepoFixture { static in(env: IsolatedGitEnv, opts?: { name?: string; bare?: boolean; objectFormat?: 'sha1' | 'sha256' }): RepoFixtureBuilder }
export interface RepoFixtureBuilder { commit(label, { files?, remove?, message?, author?, allowEmpty?, amend? }); branch(name, { at?, checkout? }); checkout(target, { detach? }); merge(source, { noFf?, squash?, label? }); tag(name, { at?, message?, sign? }); stash({ message?, files?, includeUntracked? }); worktree(name, { branch?, detach? }); submodule(name, { from: RepoFixtureBuilder | string, path? }); remote(name, { from?: 'bare'; url? }); config(key, value); hook(name, script: string, { exit?: number }); lock(); unlock(); conflict(spec); detach(at?); orphan(name); files(map); binary(path, bytes); crlf(path, text); largeFile(path, bytes); exec(args: string[]); build(): Promise<Repo> }
export interface Repo { readonly path: string; readonly gitDir: string; readonly commonDir: string; readonly env: Readonly<Record<string, string>>; oid(label: string): string; git(args: readonly string[], o?: { stdin?: string; cwd?: string; expectFail?: boolean }): Promise<{ stdout: Uint8Array; stderr: string; code: number }>; writeFile(rel: string, content: string | Uint8Array): Promise<void>; deleteFile(rel: string): Promise<void>; state(): Promise<ObservableState>; snapshot(): Promise<ScenarioData>; dispose(): Promise<void> }
export interface ObservableState { readonly head: { kind: string; ref?: string; oid?: string }; readonly refs: Record<string, string>; readonly index: readonly string[] /* ls-files -s lines */; readonly trackedHashes: Record<string, string> }
export const scenarios: Record<ScenarioName, (b: RepoFixtureBuilder) => RepoFixtureBuilder>;   // basic, tracked-branch, detached, bare, shallow, worktrees, submodules, sha256, unicode-paths, crlf, conflict, octopus, orphan, large-tags, hooks-reject, index-locked, dirty-tree, binary, renames, empty
export class LargeRepoGenerator { static generate(opts: { commits: number; branches: number; files: number; seed: number; cacheDir: string }, env: IsolatedGitEnv): Promise<Repo> }   // git fast-import
export function withExternalGit<T>(repo: Repo, fn: (git: (args: string[]) => Promise<void>) => Promise<T>): Promise<T>;
export function skipUnlessGit(range: string): void; export function skipUnlessOs(...os: NodeJS.Platform[]): void;
```
Patterns: Builder, Test data builder, Scenario catalogue. Tests: I (each builder step produces the expected `git` state; two builds of the same recipe give identical OIDs; the isolated env ignores `~/.gitconfig` and `GIT_*` from the parent; `LargeRepoGenerator` 10k commits under 10 s and cache hit on second call; `EBUSY` retry on dispose), U (date counter, env assembly, Windows hook shim).

### Wave 1

#### M-04 `ports` — `@gitaverse/ports` · `packages/ports/src` · deps: M-01, M-02 · **H / Opus**
Features: F-149 (all ports are infrastructure); this is the contract every adapter and service compiles against. Interfaces only (plus `defineContract`-compatible scenario type aliases).
```ts
// OS ports
export interface ProcessSpawnerPort { spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> }
export interface ProcessSpec { readonly executable: string; readonly args: readonly string[]; readonly cwd?: string; readonly env: Readonly<Record<string, string>>; readonly stdin?: Uint8Array | 'ignore'; readonly windowsHide?: boolean }
export interface ChildProcessHandle { readonly pid?: number; readonly stdout: AsyncIterable<Uint8Array>; readonly stderr: AsyncIterable<Uint8Array>; readonly exit: Promise<{ code: number | null; signal: string | null }>; writeStdin(data: Uint8Array): Promise<void>; closeStdin(): void; kill(mode: 'graceful' | 'tree'): void }
export interface FileSystemPort { readFile(p, o?): AsyncResult<Uint8Array>; readText(p, o?): AsyncResult<string>; writeFileAtomic(p, data, o?): AsyncResult<void>; stat(p): AsyncResult<FileStat | null>; readDir(p): AsyncResult<readonly DirEntry[]>; mkdirp(p): AsyncResult<void>; remove(p, { recursive }): AsyncResult<void>; realpath(p): AsyncResult<string>; rename(a, b): AsyncResult<void>; exists(p): Promise<boolean> }
export interface FileWatcherPort { watchGitDir(gitDir: string, commonDir: string, cb: (batch: WatchBatch) => void): AsyncResult<Release>; watchWorktree(root: string, opts: { ignore: readonly string[] }, cb): AsyncResult<Release>; readonly backend: 'parcel' | 'fs' | 'polling' | 'none' }
export interface WatchBatch { readonly paths: readonly string[]; readonly overflow: boolean }
export interface ClockPort extends TimerSource { now(): number; monotonic(): number; setTimeout(fn, ms): Release; setInterval(fn, ms): Release }
export interface EnvPort { readonly platform: 'linux' | 'win32' | 'darwin'; readonly cpuCount: number; get(name: string): string | undefined; readonly homeDir: string; readonly appDataDir: string; readonly tmpDir: string; readonly pathSeparator: ':' | ';'; readonly inherited: Readonly<Record<string, string>> }
export interface DocumentStorePort { read<T>(name: string, o?): AsyncResult<{ doc: unknown; version: number } | null>; write(name: string, doc: unknown, expectedVersion: number | null, o?): AsyncResult<number>; watch(name: string, cb: () => void): Release; appendLine(name: string, line: string, o?): AsyncResult<void>; readLines(name: string, o?): AsyncResult<readonly string[]> }
export interface HttpClientPort { request(req: HttpRequest, o?): AsyncResult<HttpResponse> }
export interface GpgPort { listSecretKeys(o?): AsyncResult<readonly GpgKey[]>; generateKey(spec: GpgKeySpec, o?): AsyncResult<GpgKey>; version(o?): AsyncResult<string | null> }
// Git ports (read)
export interface RepositoryDiscoveryPort { discover(path: string, o?): AsyncResult<RepositoryInfo>; head(repo: RepositoryInfo, o?): AsyncResult<HeadState>; operationState(repo, o?): AsyncResult<RepositoryOperationState>; init(path: string, opts: { bare?: boolean; initialBranch?: string; objectFormat? }, o?): AsyncResult<RepositoryInfo> }
export interface GraphSourcePort { stream(repo, q: GraphQuery, o?): ResultStream<ColumnarBatch> }
export interface GraphQuery { readonly include: readonly Revspec[]; readonly exclude: readonly Revspec[]; readonly order: 'topo' | 'date'; readonly limit?: number; readonly skip?: number; readonly paths?: readonly Pathspec[]; readonly firstParent?: boolean; readonly since?: number; readonly until?: number; readonly authors?: readonly string[] }
export interface ColumnarBatch { readonly count: number; readonly oidLen: 20 | 32; readonly oids: Uint8Array; readonly parentOffsets: Uint32Array; readonly parentOids: Uint8Array; readonly authorTimes: Float64Array; readonly authorNames: readonly string[]; readonly authorEmails: readonly string[]; readonly subjects: readonly string[]; readonly isMerge: Uint8Array }
export interface CommitLogPort { commit(repo, oid: Oid, o?): AsyncResult<Commit>; commits(repo, oids: readonly Oid[], o?): AsyncResult<readonly Commit[]>; search(repo, q: CommitQuery, o?): ResultStream<CommitSummary>; revParse(repo, rev: Revspec, o?): AsyncResult<Oid>; mergeBase(repo, a: Revspec, b: Revspec, o?): AsyncResult<Oid | null>; isAncestor(repo, a, b, o?): AsyncResult<boolean>; containingRefs(repo, oid, kind: 'branch' | 'remote' | 'tag', o?): AsyncResult<readonly RefName[]> }
export interface RefsPort { list(repo, opts?: { patterns?: readonly string[] }, o?): AsyncResult<readonly Ref[]>; enrich(repo, refs: readonly RefName[], fields: readonly ('annotation' | 'aheadBehindHead')[], o?): AsyncResult<readonly Ref[]>; stashes(repo, o?): AsyncResult<readonly StashRef[]> }
export interface StatusPort { status(repo, opts: { untracked: 'all' | 'normal' | 'no'; ignored?: boolean; paths?: readonly Pathspec[] }, o?): AsyncResult<WorkingTreeStatus> }
export interface DiffPort { summary(repo, spec: DiffSpec, opts: DiffOptions, o?): AsyncResult<Diff>; file(repo, spec: DiffSpec, path: RepoRelativePath, opts: DiffOptions, o?): AsyncResult<FileDiff>; patch(repo, spec, paths, opts, o?): ResultStream<FileDiff>; combinedSummary(repo, oids: readonly Oid[], opts, o?): AsyncResult<Diff> }
export type DiffSpec = { kind: 'worktree' } | { kind: 'index' } | { kind: 'head' } | { kind: 'commit'; oid: Oid; parent?: Oid | 'first' | 'all' } | { kind: 'range'; from: Revspec; to: Revspec } | { kind: 'stash'; index: number } | { kind: 'commitVsWorktree'; oid: Oid };
export interface BlobPort { read(repo, rev: Revspec, path: RepoRelativePath, opts: { maxBytes?: number }, o?): AsyncResult<Blob>; info(repo, rev, path, o?): AsyncResult<BlobInfo>; lsTree(repo, rev, path?, o?): AsyncResult<readonly TreeEntry[]> }
export interface FileHistoryPort { history(repo, path: RepoRelativePath, opts: { follow: boolean; limit?: number; skip?: number; since?: Revspec }, o?): ResultStream<FileHistoryEntry> }
export interface ConfigPort { list(repo: RepositoryInfo | null, o?): AsyncResult<readonly ConfigEntry[]>; get(repo, key, o?): AsyncResult<string | null>; set(repo, key, value, scope: 'local' | 'global' | 'worktree', o?): AsyncResult<void>; unset(repo, key, scope, o?): AsyncResult<void> }
// Git ports (write)
export interface WorkingTreePort { stage(repo, paths: readonly Pathspec[] | 'all', o?): AsyncResult<void>; unstage(repo, paths | 'all', o?): AsyncResult<void>; applyPatch(repo, patch: string, opts: { index: boolean; worktree: boolean; reverse: boolean; check?: boolean }, o?): AsyncResult<void>; discard(repo, paths, opts: { staged: boolean; worktree: boolean }, o?): AsyncResult<void>; clean(repo, paths?, opts: { directories: boolean; ignored: boolean; dryRun?: boolean }, o?): AsyncResult<readonly RepoRelativePath[]>; restore(repo, rev, paths, opts: { staged: boolean; worktree: boolean }, o?): AsyncResult<void>; removeFromIndex(repo, paths, { cached: true }, o?): AsyncResult<void> }
export interface CommitPort { commit(repo, opts: { message: string; amend?: boolean; noVerify?: boolean; sign?: boolean | 'default'; allowEmpty?: boolean; author?: Identity; resetAuthor?: boolean; date?: string }, o?): AsyncResult<Oid>; verify(repo, oid, o?): AsyncResult<SignatureStatus> }
export interface BranchPort { create(repo, { name, startPoint?, checkout?, track?, force? }, o?): AsyncResult<Ref>; delete(repo, { name, force? }, o?): AsyncResult<void>; rename(repo, { from, to, force? }, o?): AsyncResult<Ref>; checkout(repo, { target: Revspec | RefName; createBranch?; detach?; force?; merge? }, o?): AsyncResult<HeadState>; setUpstream(repo, { branch, upstream: RefName | null }, o?): AsyncResult<void> }
export interface TagPort { create(repo, { name, target?, message?, sign?, force? }, o?): AsyncResult<Ref>; delete(repo, name, o?): AsyncResult<void> }
export interface StashPort { push(repo, { message?, paths?, includeUntracked?, keepIndex?, staged? }, o?): AsyncResult<StashRef | null>; apply(repo, index, { reinstateIndex? }, o?): AsyncResult<void>; pop(repo, index, { reinstateIndex? }, o?): AsyncResult<void>; drop(repo, index, o?): AsyncResult<void>; applyPaths(repo, index, paths, { staged? }, o?): AsyncResult<void>; rename(repo, index, message, o?): AsyncResult<StashRef>; create(repo, paths?, o?): AsyncResult<Oid | null>; store(repo, oid, message, o?): AsyncResult<void> }
export interface ResetPort { reset(repo, { target: Revspec; mode: 'soft' | 'mixed' | 'hard' | 'keep'; paths? }, o?): AsyncResult<void> }
export interface RevertPort { revert(repo, { oids, noCommit?, mainline? }, o?): AsyncResult<void> }
export interface RefUpdatePort { update(repo, ref: RefName, newOid: Oid, expectedOld: Oid | null | undefined, reason: string, o?): AsyncResult<void>; delete(repo, ref, expectedOld?, o?): AsyncResult<void>; symbolicUpdate(repo, ref, target: RefName, o?): AsyncResult<void>; writeTree(repo, opts?: { indexFile?: string }, o?): AsyncResult<Oid>; readTree(repo, treeish, { reset?, indexFile? }, o?): AsyncResult<void>; commitTree(repo, tree, parents, message, o?): AsyncResult<Oid>; mktree(repo, entries: readonly TreeEntry[], o?): AsyncResult<Oid>; hashObject(repo, data: Uint8Array, { write: true }, o?): AsyncResult<Oid>; updateIndexRefresh(repo, o?): AsyncResult<void> }
export interface WorktreePort { list(repo, o?): AsyncResult<readonly Worktree[]>; add(repo, { path, branch?, newBranch?, detach?, force? }, o?): AsyncResult<Worktree>; remove(repo, path, { force }, o?): AsyncResult<void>; lock(repo, path, reason?, o?): AsyncResult<void>; unlock(repo, path, o?): AsyncResult<void>; prune(repo, o?): AsyncResult<void> }
export interface SubmodulePort { list(repo, o?): AsyncResult<readonly Submodule[]>; add(repo, { url, path, name?, branch? }, o?): AsyncResult<Submodule>; init(repo, paths?, o?): AsyncResult<void>; update(repo, { paths?, init?, recursive? }, o?): AsyncResult<void>; deinit(repo, path, { force }, o?): AsyncResult<void>; remove(repo, path, o?): AsyncResult<void> }
export interface HooksPort { list(repo, o?): AsyncResult<readonly HookInfo[]>; hooksPath(repo, o?): AsyncResult<string>; setEnabled(repo, name, enabled: boolean, o?): AsyncResult<void> }
export interface MaintenancePort { writeCommitGraph(repo, { changedPaths: boolean }, o?): AsyncResult<void>; hasCommitGraph(repo, o?): AsyncResult<{ present: boolean; changedPaths: boolean }>; gc(repo, { prune?: string; auto? }, o?): AsyncResult<void> }
// Engine
export interface GitCapabilities { readonly version: GitVersion; readonly aheadBehindFormat: boolean; readonly reftable: boolean; readonly fsmonitorBuiltin: boolean; readonly sparseCone: boolean; readonly executable: string }
export interface GitEngine { readonly capabilities: GitCapabilities; readonly discovery: RepositoryDiscoveryPort; readonly graph: GraphSourcePort; readonly log: CommitLogPort; readonly refs: RefsPort; readonly status: StatusPort; readonly diff: DiffPort; readonly blob: BlobPort; readonly history: FileHistoryPort; readonly config: ConfigPort;
  readonly workingTree?: WorkingTreePort; readonly commit?: CommitPort; readonly branch?: BranchPort; readonly tag?: TagPort; readonly stash?: StashPort; readonly reset?: ResetPort; readonly revert?: RevertPort; readonly refUpdate?: RefUpdatePort; readonly worktree?: WorktreePort; readonly submodule?: SubmodulePort; readonly hooks?: HooksPort; readonly maintenance?: MaintenancePort;
  /* 0.3+: remote?, 0.4+: merge?, rebase?, cherryPick?, sequencer?, conflicts?, 0.6+: blame?, lfs? */ dispose(): Promise<void> }
export type ReadEngine = Required<Pick<GitEngine, 'discovery' | 'graph' | 'log' | 'refs' | 'status' | 'diff' | 'blob' | 'history' | 'config' | 'capabilities'>>;
export type WriteEngine = Required<Pick<GitEngine, 'workingTree' | 'commit' | 'branch' | 'tag' | 'stash' | 'reset' | 'revert' | 'refUpdate' | 'worktree' | 'submodule' | 'hooks' | 'maintenance'>>;
export interface GraphLayoutPort { extend(store: GraphStoreView, from: number, to: number, opts: LaneLayoutOptions, o?): AsyncResult<LaneRows> }
export type Pathspec = { readonly path: string; readonly magic?: 'literal' | 'glob' | 'exclude' | 'top' | 'icase' };
export interface CommitQuery { readonly text?: string; readonly textIn?: readonly ('message' | 'author' | 'committer')[]; readonly pickaxe?: { text: string; regex?: boolean }; readonly grepRegex?: boolean; readonly authors?; readonly paths?; readonly since?; readonly until?; readonly refs?: readonly Revspec[] | 'all'; readonly limit?; readonly skip?; readonly shaPrefix?: string }
```
Patterns: Ports and adapters, ISP (record of ports), Specification (`GraphQuery`, `CommitQuery`, `DiffSpec`). Tests: T (`expectTypeOf` for every port method's return type, `ReadEngine`/`WriteEngine` projections, no method without `CallOptions`), U for the few helpers (`engineHas(engine, 'stash')`). Contract suites (`*.contract.ts`) are authored here in Waves 4 (read, write) by M-13/M-14 owners under `ports/src/contracts/` (_as built:_ they live in `git-cli-engine/src/{read,write}/contracts/`, and `@gitaverse/ports/contracts` stays an empty, test-only subpath) — exception to directory ownership agreed with the lead: the suite file is created by the adapter module and reviewed with the port.

#### M-05 `git-cli-parsers` — `@gitaverse/git-cli-parsers` · `packages/git-cli-parsers/src` · deps: M-01, M-02, M-03 (golden recording) · **H / Opus**
Features: F-001, F-007, F-022, F-023, F-024, F-027, F-032, F-033, F-035, F-054, F-066, F-067. Purpose: pure, byte-level, chunk-safe parsers from git output to domain records, with the `FormatSpec` builder that produces the matching format strings.
```ts
export interface StreamingParser<T> { push(chunk: Uint8Array): readonly T[]; end(): Result<readonly T[]> }   // every parser also has a `parseAll(bytes): Result<T[]>`
export const FormatSpec: { graph(caps): { format: string; fields: number }; commitFull(caps, { signatures }): ...; forEachRef(caps, { enrich? }): ...; stashList(): ...; fileHistory(caps): ...; RS: 0x1e };
export class GraphRecordParser implements StreamingParser<ColumnarBatch> { constructor(opts: { oidLen: 20 | 32; batchSize?: number }) }
export class CommitRecordParser implements StreamingParser<Commit>;      // full records (details tier, `show -s`/`log -1`)
export class ForEachRefParser implements StreamingParser<Ref>;             // records end with \0\x1e\n
export class StatusV2Parser { parseAll(bytes, opts: { untrackedMode }): Result<Omit<WorkingTreeStatus, 'operation'>> }
export class OperationStateReader { constructor(fs: FileSystemPort); read(repo: RepositoryInfo, o?): AsyncResult<RepositoryOperationState> }
export class DiffRawParser { parseAll(bytes): Result<readonly FileDiffSummary[]> }  // --raw -z --numstat combined
export class UnifiedDiffParser implements StreamingParser<FileDiff>;      // headers, hunks, \ No newline, binary, mode/rename/copy, submodule, C-quoted paths, CRLF content
export class StashListParser; export class RevParseParser; export class ConfigListParser; export class WorktreeListParser; export class SubmoduleStatusParser; export class LsTreeParser; export class CatFileBatchParser; export class FileHistoryParser; export class LsFilesParser; export class CheckRefFormatParser;
export function unquoteCPath(bytes: Uint8Array): { path: string; lossy: boolean }; export function cquotePath(path: string): string;
export function parseGitVersion(stdout: string): Result<GitVersion>;
export class Utf8StreamDecoder { decode(chunk: Uint8Array, final?: boolean): string }   // handles split multi-byte sequences
```
Patterns: Streaming iterator, Interpreter-lite, Builder (`FormatSpec`). Tests: G (corpus per git version for every parser; recorded from `git-fixtures` scenarios), P (chunk invariance for every streaming parser incl. 1-byte chunks and splits inside UTF-8; `parse(render(x)) == x` for status/for-each-ref/graph records; `unquoteCPath∘cquotePath` identity over arbitrary bytes; field-count mismatch → `ParseError` never misalignment), U edge cases (empty output, CRLF in diff content, unicode/space/LF/TAB paths, rename with score, `\ No newline` both sides, binary, 0-parent and octopus commits, `%(worktreepath)` with LF, sha256 OIDs), B (parse 1M graph records < 2 s). Mutation ≥ 80%.

#### M-06 `graph-engine` — `@gitaverse/domain` · `packages/domain/src/graph` · deps: M-01, M-02 · **H / Opus**
Features: F-001, F-002, F-004, F-005, F-006, F-007, F-011, F-012, F-014, F-015, F-016, F-018. Purpose: columnar commit graph store, incremental lane layout, decorations and filter resolution; pure TypeScript, time-sliced.
```ts
export class CommitGraphStore implements GraphStoreView { constructor(opts: { oidLen: 20 | 32; initialCapacity?: number }); append(batch: ColumnarBatch): { from: number; to: number }; prepend(batch): ...; readonly length: number; indexOf(oid: Oid | Uint8Array): number; oidAt(i): Oid; parentsOf(i): Uint32Array /* indices, 0xFFFFFFFF when not loaded */; authorAt(i): AuthorRef; timeAt(i): number; subjectAt(i): string; isMergeAt(i): boolean; readonly bytes: number; readonly authors: AuthorTable; pendingParents(): readonly Oid[] }
export class OidIndex { /* open addressing over packed bytes */ }
export class AuthorTable { intern(name: string, email: string): number; get(id): Identity; readonly size: number }
export interface LaneLayoutOptions { readonly compact: boolean; readonly pinnedBranchTip?: Oid; readonly maxLanes?: number }
export class LaneLayout implements GraphLayoutPort { constructor(store: GraphStoreView, opts: LaneLayoutOptions, clock: TimerSource); extend(from, to, o?): AsyncResult<LaneRows>; readonly rows: LaneRows /* lane: Uint16Array, color: Uint16Array, edges: packed Uint32Array per row with (fromLane,toLane,toRow,kind) */; invalidateFrom(row: number): void }
export class RefDecorator { constructor(providers: readonly DecorationProvider[]); decorate(refs: readonly Ref[], head: HeadState, hidden: RefVisibility): Map<Oid, readonly RowLabel[]> }
export interface DecorationProvider { decorationsFor(ref: Ref): readonly Decoration[] }
export class SyntheticRows { static wip(worktrees: readonly { worktree: Worktree; status?: WorkingTreeStatus }[]): readonly SyntheticRow[]; static stashes(stashes: readonly StashRef[]): readonly SyntheticRow[] }
export interface GraphFilters { readonly hidden: readonly RefName[]; readonly soloed: readonly RefName[]; readonly hideRemotes?: boolean; readonly hideTags?: boolean; readonly hideStashes?: boolean; readonly focusHead?: boolean; readonly authors?: readonly string[]; readonly firstParent?: boolean }
export function resolveGraphQuery(filters: GraphFilters, refs: readonly Ref[], head: HeadState, order: 'topo' | 'date', limit?: number): GraphQuery;
export class NearestBranchResolver { constructor(store: GraphStoreView, tips: ReadonlyMap<number, readonly RefName[]>); nearest(row: number): RefName | undefined }
export function renderAscii(store: GraphStoreView, rows: LaneRows, labels?: Map<Oid, readonly RowLabel[]>): string;   // for golden tests
```
Patterns: Flyweight (interning), Plug-in point (`DecorationProvider`), Strategy (layout options), Specification (filters → query). Tests: U (ASCII golden renderings for linear, merge, octopus, criss-cross, orphan, pinned, compact), P (incremental == batch for random DAGs; lane uniqueness per row; edge continuity; pinned tip leftmost; `prepend` of descendants yields the same rows as a full rebuild; memory per row ≤ 48 bytes), B (100k rows layout < 1.5 s and < 40 MB; 1M rows store ≤ 150 MB), T (`GraphStoreView` read-only). Mutation ≥ 75%.

#### M-07 `text-codecs` — `@gitaverse/domain` · `packages/domain/src/text` · deps: M-01 · **M / Sonnet**
Features: F-032 (word diff), F-035 (encoding, CRLF), F-039 (binary/image detection). Purpose: pure text utilities used by diff and blob services.
```ts
export function detectEncoding(bytes: Uint8Array, hint?: string): { encoding: 'utf-8' | 'utf-16le' | 'utf-16be' | 'latin1' | 'binary'; bom: boolean; confidence: number };
export function decodeText(bytes: Uint8Array, encoding: string): { text: string; lossy: boolean }; export function encodeText(text: string, encoding: string, bom: boolean): Uint8Array;
export function detectEol(text: string): 'lf' | 'crlf' | 'mixed' | 'none'; export function normalizeEol(text, eol): string;
export function sniffBinary(bytes: Uint8Array): boolean; export function sniffMime(bytes: Uint8Array, path?: string): string | undefined;   // images by magic number
export function wordDiff(a: string, b: string, opts?: { tokenizer?: 'word' | 'char' }): readonly WordDiffSegment[];   // Myers over tokens
export function intralineDiff(lines: readonly DiffLine[]): readonly IntralinePair[];
```
Patterns: Pure functions, Strategy (tokenizer). Tests: U (BOM variants, UTF-16 with and without BOM, invalid sequences lossy flag, CRLF/mixed detection, PNG/JPEG/GIF/WebP/SVG sniffing), P (`decode∘encode` identity for valid text; `wordDiff` segments reassemble both inputs; `wordDiff(a,a)` has only equal segments), B (word diff of 20k-line file < 100 ms).

#### M-08 `patch-algebra` — `@gitaverse/domain` · `packages/domain/src/patch` · deps: M-01, M-02, M-03 (oracle I tests) · **H / Opus**
Features: F-041, F-042, F-045. Purpose: turn hunk/line selections into patches that `git apply` accepts, in both directions, preserving CRLF and `\ No newline`.
```ts
export interface HunkSelection { readonly path: RepoRelativePath; readonly hunks: ReadonlyArray<{ readonly index: number; readonly lines?: readonly number[] }> }
export const PatchAlgebra: { build(file: FileDiff, sel: HunkSelection, mode: 'stage' | 'unstage' | 'discard' | 'revert'): Result<string>; reverse(patch: string): Result<string>; renderFileDiff(f: FileDiff): string; splitHunk(h: Hunk, at: number): [Hunk, Hunk]; selectLines(h: Hunk, lines: readonly number[], mode): Result<Hunk>; recount(h: Hunk): Hunk };
```
Patterns: Pure algebra, Builder. Tests: U (every edge: partial add-only/del-only selections, context recomputation, `\ No newline` old/new/both, CRLF lines, mode changes, new/deleted files, binary → `Unsupported`), P (`reverse∘reverse` identity; full selection == original; header counts match body; selecting disjoint subsets then applying both equals applying the union), I (oracle: `git apply --check --cached`/`--reverse` accepts every generated patch over random selections on fixture diffs). Mutation ≥ 80%.

### Wave 2

#### M-09 `test-doubles` — `@gitaverse/testing` · `packages/testing/src` · deps: M-01, M-02, M-04 · **H / Opus**
Features: infrastructure for U/P/C tests. Purpose: fakes for every OS port, a data-driven read model for the read ports, scripted stubs for write ports, the contract harness, arbitraries and golden helpers.
```ts
export class FakeProcessSpawner implements ProcessSpawnerPort { on(match: ArgvMatcher): ScriptedResponse; readonly calls: readonly RecordedSpawn[]; verifyAllConsumed(): void }
export class ControllableProcessSpawner implements ProcessSpawnerPort { readonly processes: readonly ControllableProcess[]; next(): Promise<ControllableProcess> }
export interface ControllableProcess { readonly spec: ProcessSpec; emitStdout(b: Uint8Array | string): void; emitStderr(...): void; exit(code: number): void; readonly killed: Promise<'graceful' | 'tree'>; readonly stdin: Uint8Array }
export class FakeClock implements ClockPort { advance(ms: number): Promise<void>; runAll(): Promise<void>; readonly pendingTimers: number }
export class InMemoryFileSystem implements FileSystemPort { seed(files: Record<string, string | Uint8Array>): void; readonly writes: readonly string[] }
export class FakeFileWatcher implements FileWatcherPort { emitGitDir(paths: string[], overflow?: boolean): void; emitWorktree(paths, overflow?): void; readonly active: number }
export class FakeEnv implements EnvPort; export class InMemoryDocumentStore implements DocumentStorePort; export class FakeHttpClient implements HttpClientPort; export class RecordingLogger implements Logger; export class FakeMetrics implements Metrics;
export interface ScenarioData { repo: RepositoryInfo; commits: Commit[]; refs: Ref[]; stashes: StashRef[]; status: WorkingTreeStatus; blobs: Record<string, Uint8Array>; config: ConfigEntry[]; worktrees: Worktree[] }
export class InMemoryReadModel implements ReadEngine { constructor(data: ScenarioData, caps?: Partial<GitCapabilities>); mutate(fn: (d: ScenarioData) => void): void }
export function scriptedPort<T extends object>(name: string): T & { expectCall<K extends keyof T>(method: K, matcher?): { returns(v: Awaited<ReturnType<T[K]>>): void; delays(ms): ...; throws(e): ... }; readonly calls; verifyNoUnexpectedCalls(): void };
export function defineContract<P>(name: string, body: (make: (scenario: ScenarioName) => Promise<{ port: P; repo: Repo | ScenarioData; env? }>) => void): { bind(opts: { make }): void };
export const arb: { oid(format?), refFragment, refName, repoRelativePath({ allowInvalidUtf8? }), porcelainV2Entry, statusV2Output, forEachRefOutput, commitDag({ maxCommits, octopus, crissCross }), unifiedDiff, hunkSelection(fd), chunking(bytes), commandSequence, watcherEvents, generations };
export function recordGolden(name: string, produce: () => Promise<Uint8Array>): Promise<Uint8Array>; export function verifyGolden(name: string, actual: unknown): void; export function chunkedVariants(bytes: Uint8Array, seed?: number): Iterable<readonly Uint8Array[]>;
export function eventually(pred: () => boolean | Promise<boolean>, opts?: { timeoutMs?: number; clock?: FakeClock }): Promise<void>;
export function interleave(fc, tasks: readonly (() => Promise<void>)[]): Promise<void>;   // fc.scheduler wrapper
```
Patterns: Test double (fake, stub, spy), Builder, Scenario. Tests: U (fakes behave: `FakeClock` ordering, `singleFlight` with `ControllableProcessSpawner`, `InMemoryFileSystem` atomic write semantics), C (`InMemoryReadModel` is bound to the read contract suites once they exist in Wave 4; until then a smoke suite on `basic`), P (arbitraries produce valid values: `arb.refName` passes `parseRefName`; `arb.statusV2Output` parses; `arb.commitDag` is acyclic).

#### M-10 `adapter-node` — `@gitaverse/adapter-node` · `packages/adapter-node/src` · deps: M-01, M-04 · **H / Opus**
Features: F-149, F-008 (HTTP), F-003/F-019/F-020/F-021 (document store), F-153 (watcher). Purpose: Node implementations of the OS ports.
```ts
export class NodeProcessSpawner implements ProcessSpawnerPort { constructor(opts?: { highWaterMark?: number }) }   // no shell, windowsHide, detached process group on POSIX, taskkill /T on Windows, back-pressured async iterables
export class NodeFileSystem implements FileSystemPort;    // atomic write (tmp + rename, fsync), EBUSY/EPERM retry with backoff on Windows, \\?\ long-path prefix
export class NodeFileWatcher implements FileWatcherPort;  // git dir: shallow fs.watch on gitDir, commonDir, refs/, refs/heads, refs/tags, refs/remotes/*, logs excluded, worktrees/*, reftable/; worktree: @parcel/watcher with native ignore, overflow + degrade to 'none' on ENOSPC
export class SystemClock implements ClockPort; export class NodeEnv implements EnvPort;   // XDG / APPDATA / Library paths
export class JsonFileDocumentStore implements DocumentStorePort { constructor(dir: string, fs: FileSystemPort, watcher?: FileWatcherPort) }   // versioned writes, external change notification, JSONL append
export class NodeHttpClient implements HttpClientPort { constructor(opts: { userAgent: string; proxy?: string; timeoutMs?: number }) }   // undici
export class PinoLoggerSink implements LoggerSink; export class ConsoleLoggerSink; export class RingBufferSink { snapshot(): readonly LogRecord[] }
```
Patterns: Adapter, Retry with backoff, Two-level watcher. Tests: U (temp dirs: atomic write leaves no partial file on simulated failure; long paths; JSONL append; store versioning rejects stale writes), I (spawn `node -e` scripts: stdout/stderr interleaving, back-pressure with 50 MB output, `kill('tree')` kills grandchildren on all OSes, stdin close; watcher: write → classified event via `eventually`, overflow handling, ignore of `node_modules`; HTTP against a local `http.createServer`), B (spawn cost per OS, watcher readiness on a 100k-file tree).

### Wave 3

#### M-11 `git-cli-exec` — `@gitaverse/git-cli-exec` · `packages/git-cli-exec/src` · deps: M-01, M-02, M-04, M-09, M-10 (real-git I tests), M-03 · **H / Opus**
Features: F-149, F-065 (hook output streaming). Purpose: everything about invoking git safely.
```ts
export class GitLocator { constructor(deps: { env: EnvPort; fs: FileSystemPort; spawner: ProcessSpawnerPort; logger: Logger }); locate(preferred?: string, o?): AsyncResult<GitInstallation>; probeRepo(inst, repo, o?): AsyncResult<RepoCapabilities> }
export interface GitInstallation { readonly executable: string; readonly version: GitVersion; readonly capabilities: GitCapabilities }
export class GitCommandBuilder { static for(repo: RepositoryInfo | null, inst: GitInstallation): GitCommandBuilder; sub(name: GitSubcommand): this; flag(f: `-${string}`): this; opt(name: `-${string}`, value: NonSecret<string>): this; config(key: AllowedConfigKey, value: string): this; rev(r: Revspec): this; ref(r: RefName): this; pathspecs(p: readonly Pathspec[]): this; stdin(data: Uint8Array | string | Secret): this; env(extra: Readonly<Record<string, string>>): this; cwd(p: string): this; timeout(ms: number): this; expectExit(...codes: number[]): this; readOnly(): this; progress(): this; build(): GitCommand }
export interface GitCommand { readonly executable: string; readonly args: readonly string[]; readonly cwd?: string; readonly env: Readonly<Record<string, string>>; readonly stdin?: Uint8Array; readonly timeoutMs: number; readonly expectedExit: readonly number[]; readonly readOnly: boolean; readonly redactedArgv: readonly string[] }
export class GitExecutor { constructor(deps: { spawner; scheduler: ProcessScheduler; clock; logger; metrics; classifier: StderrClassifier }); run(cmd: GitCommand, o?): AsyncResult<GitOutput>; stream(cmd: GitCommand, o?): { stdout: ResultStream<Uint8Array>; stderr: AsyncIterable<string>; done: Promise<Result<GitOutputMeta>> } }
export interface GitOutput { readonly stdout: Uint8Array; readonly stderr: string; readonly exitCode: number; readonly durationMs: number }
export class StderrClassifier { constructor(matchers?: readonly StderrMatcher[]); classify(cmd: GitCommand, exitCode: number | null, signal: string | null, stderr: string): AppError }
export class ProcessScheduler { constructor(opts: { maxConcurrent: number; reservedInteractive: number; perRepoMax: number; clock; metrics }); acquire(key: { repoId?: string; priority: Priority }, signal?: AbortSignal): Promise<Release>; readonly stats: SchedulerStats }
export class CatFileBatchPool { constructor(executor: GitExecutor, repo: RepositoryInfo, opts: { max: number; idleMs: number; inlineMaxBytes: number }); read(spec: string, o?): AsyncResult<{ oid: Oid; type: string; size: number; body: Uint8Array; truncated: boolean }>; info(spec, o?): AsyncResult<{ oid; type; size }>; dispose(): Promise<void> }
export function defaultMaxConcurrent(env: EnvPort): number;
```
Env/argv hardening per architecture §11. Patterns: Builder, Chain of responsibility, Object pool, Decorator (`TimingGitExecutor`, `LoggingGitExecutor`), Scheduler with priority classes. Tests: U with `FakeProcessSpawner` (argv snapshots per builder method; env allowlist; `readOnly()` adds `GIT_OPTIONAL_LOCKS=0`; timeout → kill; cancel → kill for `kill`-class, queued cancel never spawns; exit mapping; scheduler fairness/aging/reserved slots/per-repo quota under `FakeClock`; pool: head-of-line avoidance, inline threshold, kill-and-evict on cancel mid-body), P (builder safety: no secret in argv; revisions never start with `-`; pathspecs after `--`; env ⊆ allowlist ∪ extras), G (stderr corpus ≥ 40 cases → `ErrorCode`, plus a "benign stderr" set that must map to `GitFailed` only when exit ≠ 0 and to success otherwise), I (real git: locator on all OSes incl. `git.exe` and Homebrew paths, kill semantics with a hung `git` child, `cat-file --batch-command` round-trips incl. sha256 repo, pool disposal then `gc --prune=now` on Windows). Mutation ≥ 80% for `command/` and `errors/`.

#### M-12 `repo-session` — `@gitaverse/application` · `packages/application/src/session` · deps: M-01, M-02, M-04, M-09, M-10 (watcher I tests), M-03 · **H / Opus**
Features: F-019, F-020 (worktree grouping data), F-066, F-153. Purpose: lifecycle and coordination per opened repository, the lock, generations, refresh, caches, governance and engine composition.
```ts
export class RepositoryRegistry { constructor(deps: { engineFactory: EngineFactory; watcher: FileWatcherPort; fs; clock; logger; metrics; governor: ResourceGovernor }); open(path: string, o?): AsyncResult<RepositorySession>; get(id: RepoId): RepositorySession | undefined; close(id, o?): Promise<void>; list(): readonly RepoSummary[]; readonly events: EventBus<RegistryEvents>; dispose(): Promise<void> }
export interface EngineFactory { create(repo: RepositoryInfo, o?): AsyncResult<GitEngine> }
export interface RepositorySession { readonly id: RepoId; readonly info: RepositoryInfo; readonly engine: GitEngine; readonly lock: RepoLock; readonly caches: SessionCaches; readonly generations: GenerationClock; readonly refresh: RefreshScheduler; readonly events: EventBus<RepoEventMap>; readonly logger: Logger; readonly visibility: 'visible' | 'hidden' | 'background'; setVisibility(v): void; dispose(): Promise<void> }
export type RepoEventMap = { 'repo.changed': { areas: readonly ChangeArea[]; generations: Generations; cause: 'watcher' | 'command' | 'manual' }; 'repo.degraded': { reason: string }; 'refresh.failed': { error: AppError } };
export interface RepoLock { snapshotRead<T>(resolve: (signal: AbortSignal) => Promise<T>, o?): Promise<T>; worktreeRead<T>(fn: (signal: AbortSignal) => Promise<T>, o?): Promise<T>; write<T>(fn: (signal: AbortSignal) => Promise<T>, o?: CallOptions & { touches: readonly ChangeArea[] }): Promise<T>; readonly state: { readers: number; writer: boolean; queued: number }; readonly events: EventBus<{ writeStart: { touches }; writeEnd: { touches } }> }
export class GenerationClock { current(): Generations; bump(areas: readonly ChangeArea[]): Generations; changedSince(seen: Generations, areas?): boolean }
export class SessionCaches { readonly refs: SingleValueCache<readonly Ref[]>; readonly status: SingleValueCache<WorkingTreeStatus>; readonly opState: SingleValueCache<RepositoryOperationState>; readonly details: Lru<Oid, CommitDetails>; readonly diffs: ByteBoundedLru<string, Diff | FileDiff>; readonly blobs: ByteBoundedLru<string, Blob>; invalidate(areas: readonly ChangeArea[]): void }
export class RefreshScheduler { constructor(session, deps: { clock; fs; logger }, opts: { minWaitMs: 150; maxWaitMs: 2000 }); start(): AsyncResult<void>; stop(): void; forceRefresh(areas, cause): Promise<void>; recordFingerprint(): Promise<void>; readonly stats }
export class PathClassifier { constructor(info: RepositoryInfo); classify(changedPath: string): { area: ChangeArea; ref?: RefName } | null }
export class WatcherHub { constructor(watcher: FileWatcherPort, logger); attach(session): AsyncResult<Release> }   // one watcher per commonDir, fan-out to all sessions sharing it
export class ResourceGovernor { constructor(opts: { totalBytes: number; maxCatFileProcesses: number; backgroundAfterMs: number }, clock); budgetFor(sessionId): ByteBudgetSlice; register(session): Release; readonly stats }
export function createCompositeEngine(delegates: readonly Partial<GitEngine>[], caps: GitCapabilities): GitEngine;
export class CommitGraphMaintenance { ensure(session, o?): AsyncResult<'present' | 'scheduled' | 'unsupported'> }
```
Patterns: Registry, Reader-writer lock with writer priority, Observer, Composite, Single-flight, Optimistic versioning, Governor. Tests: U with fakes (lock: writer priority, snapshot read releases before streaming, worktree read preempted and re-run, cancel-while-queued; refresh: adaptive wait with `FakeClock`, buffered-not-dropped during write, fingerprint dedupe of self-echo, visibility pause; `PathClassifier` table incl. reftable and per-worktree paths; cache CAS by area; governor budget redistribution; composite routing and `Unsupported` fallback), P (`fc.scheduler` interleavings of watcher events, reads and writes: after quiescence cache == fresh read; no snapshot read holds the lock across an `await` of the stream), I (real repo + real watcher + `InMemoryReadModel`: `RepoFixture` edits produce `repo.changed` with the right areas; two worktrees share one watcher; chaos with `withExternalGit`), T (`RepositorySession` is not constructible outside the registry).

### Wave 4

#### M-13 `git-cli-read-engine` — `@gitaverse/git-cli-engine` · `packages/git-cli-engine/src/read` · deps: M-04, M-05, M-11, M-09, M-03, M-10 · **H / Opus**
Features: F-001, F-007, F-022, F-023, F-024, F-025, F-027, F-032, F-033, F-035, F-039, F-054, F-056. Purpose: implement the read ports by composing the executor and parsers, with capability-driven argument variants; author the read contract suites.
```ts
export function createGitCliReadEngine(deps: { installation: GitInstallation; executor: GitExecutor; pool: (repo) => CatFileBatchPool; fs: FileSystemPort; clock; logger; capabilitiesOverride?: Partial<GitCapabilities> }): ReadEngine;
// internal: GraphSourceCli (log -z + GraphRecordParser → ColumnarBatch, topo/date), CommitLogCli (show -s via pool, rev-list search with --grep/--author/-S/-G/paths/dates), RefsCli (cheap pass; enrich: tags via for-each-ref patterns, aheadBehindHead via %(ahead-behind:) or lazy rev-list --left-right --count at 'background' with concurrency 4; filters refs/gitaverse/*), StatusCli (porcelain v2 + OperationStateReader, GIT_OPTIONAL_LOCKS=0, retry once on index.lock), DiffCli (two-phase, byte caps, -M by default, -l<renameLimit>), BlobCli (pool for ≤ inlineMaxBytes, streaming `cat-file blob` beyond, BlobInfo via text-codecs sniff), FileHistoryCli (--follow --name-status), ConfigCli (--list -z --show-scope --show-origin)
```
Patterns: Adapter, Strategy (capability variants), Facade. Tests: C (authors `ports/src/contracts/{discovery,graph,log,refs,status,diff,blob,history,config}.contract.ts` and binds them to real git over every scenario), I (edge-case catalogue: shallow, bare, sha256, detached, unborn, 10k tags, unicode paths, CRLF, binary, submodule entries, `index.lock` retry; capability fallbacks forced via `capabilitiesOverride`), U with `FakeProcessSpawner` (argv composition per option combination; no `--literal-pathspecs` when magic requested), B (graph source 1M records streaming memory flat).

#### M-14 `git-cli-write-engine` — `@gitaverse/git-cli-engine` · `packages/git-cli-engine/src/write` · deps: M-04, M-05, M-11, M-09, M-03, M-10 · **H / Opus**
Features: F-028, F-040–F-047, F-051, F-055–F-063, F-064 (CAS ref updates), F-065, F-066, F-067. Purpose: implement the write ports and `MaintenancePort`; author the write contract suites.
```ts
export function createGitCliWriteEngine(deps: { installation; executor; fs; clock; logger; pools: PoolRegistry /* disposed before gc/maintenance */ }): WriteEngine;
// commit via `-F -` stdin; stash rename = create/store/drop preserving order; applyPaths = `checkout stash@{n} -- paths` (+ `restore --staged` when !staged); RefUpdate via `update-ref` with old-value CAS and `--create-reflog`; hooks via HooksPort over fs + core.hooksPath; submodule remove = deinit + rm + config cleanup
```
Patterns: Adapter, Strategy (reset modes, checkout policies), Template (stash reorder algorithm). Tests: C (write contract suites over scripted expectations plus real git: every port method, CAS failure returns `PreconditionFailed`), I (each operation on real repos: hooks blocking commits with output captured, `index.lock` present → `IndexLocked`, dirty-tree checkout refusal → `WouldOverwrite`, Windows CRLF, unicode paths, stash rename keeps indices, `applyPatch` with patch-algebra output, worktree add/lock/remove, submodule add/update/remove, `writeCommitGraph` then `hasCommitGraph`), U (argv snapshots per method and option).

#### M-15 `app-state` — `@gitaverse/application` · `packages/application/src/appstate` · deps: M-01, M-04, M-09 · **M / Sonnet**
Features: F-003, F-005, F-006, F-019, F-020, F-021. Purpose: persisted application state for 0.1 features over `DocumentStorePort`, with schemas, migrations and change events.
```ts
export class AppStateService { constructor(store: DocumentStorePort, clock, logger); load(o?): AsyncResult<void>; readonly events: EventBus<{ 'appstate.changed': { keys: readonly AppStateKey[] } }>;
  recents: { list(): readonly RecentRepo[]; touch(path, alias?): AsyncResult<void>; remove(path): AsyncResult<void>; markMissing(path): AsyncResult<void> };
  favourites: { list(); add(path); remove(path) };
  tabs: { list(): readonly OpenTab[]; set(tabs: readonly OpenTab[]): AsyncResult<void> };   // { repoPath, alias?, worktreeGroup?, order }
  repoUi: { get(repoKey): PerRepoUiState; update(repoKey, patch: Partial<PerRepoUiState>): AsyncResult<void> } }   // graphColumns, hiddenRefs, soloedRefs, filters, initialCommitLimit
export const appStateSchemas: { recents: ZodType; favourites; tabs; repoUi }; export const migrations: readonly Migration[];
```
Patterns: Repository (persistence), Memento, Migration chain. Tests: U (round-trips through `InMemoryDocumentStore`; migrations v0→vN with fixture documents; external change reload; stale-version write rejected; invalid document → `ParseError` with a backup copy), P (any valid state survives save/load), T (schema-inferred types equal public types).

#### M-16 `application-testing` — `@gitaverse/application-testing` · `packages/application-testing/src` · deps: M-12, M-09, M-03 · **M / Sonnet**
Features: infrastructure. Purpose: the scenario DSL and session factory used by every application module's tests.
```ts
export function createTestSession(opts: { readModel?: InMemoryReadModel | ScenarioData; write?: Partial<WriteEngine>; spawner?; clock?: FakeClock; watcher?: FakeFileWatcher; store?: InMemoryDocumentStore; repo?: Repo }): Promise<TestSession>;
export interface TestSession extends RepositorySession { readonly clock: FakeClock; readonly watcher: FakeFileWatcher; readonly recorded: { events: RecordedEvents; calls: readonly RecordedCall[] }; emitChange(paths: string[]): Promise<void>; stateBefore: ObservableState | undefined }
export function scenario(): ScenarioBuilder;   // .repo(name | RepoFixtureBuilder) .withFakes() | .withRealGit(engineFactory) .open() → TestSession with run/undo/redo/state helpers filled in by M-18
export const journalFixtures: Record<string, string[]>;   // JSONL journals per schema version
```
Patterns: Builder, Facade. Tests: U (factory wiring; recorded events ordering; `emitChange` bumps the right generations through a real `RefreshScheduler` with `FakeClock`).

### Wave 5

#### M-17 `query-services` — `@gitaverse/application` · `packages/application/src/queries` · deps: M-12, M-06, M-07, M-13 (I tests), M-09, M-16, M-03 · **H / Opus**
Features: F-001, F-002, F-007, F-008, F-010, F-012, F-013 (author data), F-022–F-027, F-032, F-033, F-035, F-039, F-054. Purpose: read use cases over sessions, caches and the graph engine.
```ts
export class CommitGraphService { constructor(deps: { layout: (store, opts) => GraphLayoutPort; maintenance: CommitGraphMaintenance; clock; logger }); open(session, opts: { initialLimit: number; filters: GraphFilters; order: 'topo' | 'date' | 'auto'; layout: LaneLayoutOptions }, o?): AsyncResult<GraphHandle>; rows(handle: GraphHandleId, from: number, to: number): Result<GraphRowsView>; loadMore(handle, count: number | 'all', o?): AsyncResult<{ total: number; complete: boolean }>; setFilters(handle, filters, o?): AsyncResult<GraphHandle>; close(handle): void; readonly events: EventBus<{ 'graph.replaced': { old; new; anchorMap }; 'graph.progress': { handle; loaded; complete } }> }
export interface GraphHandle { readonly id: GraphHandleId; readonly refsGeneration: number; readonly total: number; readonly complete: boolean; readonly order: 'topo' | 'date'; readonly commitGraph: 'present' | 'absent' }
export interface GraphRowsView { readonly from: number; readonly rows: readonly GraphRow[] }   // { oid, lane, color, edges, authorId, time, subject, isMerge, labels, synthetic? }
export class RefsService { list(session, o?): AsyncResult<RefsView>; enrichVisible(session, refs: readonly RefName[], o?): AsyncResult<void> }   // grouped local/remotes/tags/stashes, counts, lazy enrichment at 'background'
export class StatusService { get(session, o?): AsyncResult<WorkingTreeStatus> }   // single-flight, CAS-cached by index+worktree+head generations; untracked mode from governor
export class DiffService { summary(session, spec, opts, o?): AsyncResult<Diff>; file(session, spec, path, opts, o?): AsyncResult<FileDiff & { words?: IntralinePair[] }>; combinedSummary(session, oids, { includeWip }, o?): AsyncResult<Diff> }
export class CommitDetailsService { get(session, oid, o?): AsyncResult<CommitDetails> }   // commit, parents' summaries, refs, signature, files summary, trailers
export class FileHistoryService { page(session, path, cursor?, limit?, o?): AsyncResult<Page<FileHistoryEntry>> }
export class BlobService { read(session, rev, path, { maxBytes }, o?): AsyncResult<Blob & { text?: { encoding; eol; content } }> }
export class CommitSearchService { search(session, q: CommitQuery, cursor?, limit?, o?): AsyncResult<Page<CommitSummary>> }
export class AvatarService { constructor(providers: readonly AvatarProvider[], store, http?: HttpClientPort); resolve(identity: Identity, o?): AsyncResult<AvatarRef> }   // initials always; gravatar opt-in (hashed email); provider avatars later
export class PublishedStateService { isPublished(session, oids: readonly Oid[], o?): AsyncResult<ReadonlyMap<Oid, boolean>> }   // via containingRefs(remote)
export class DomainGraphLayout implements GraphLayoutPort;
```
Patterns: Facade, Read model, Specification, Single-flight, Strategy (`AvatarProvider`), Immutable handle. Tests: U with `InMemoryReadModel` (paging, filters incl. solo/hide/Focus HEAD, cache hits/misses by area generation, cancellation mid-stream, error propagation, handle replacement fast path vs rebuild, max two live handles, single-flight subscriber abort), I end-to-end on real repos through M-13 (graph+refs+status consistency after fixture edits; `graph.replaced` after a new commit keeps anchors), B (`open` on 100k: first 2000 rows < 300 ms with commit-graph; 1M rows resident ≤ 150 MB).

#### M-18 `command-pipeline` — `@gitaverse/application` · `packages/application/src/commands` · deps: M-12, M-04, M-09, M-16, M-14 (I tests), M-13, M-03 · **H / Opus**
Features: F-042 (backup), F-064, F-065 (`op.output`). Purpose: the command pipeline, snapshots, journal and undo/redo; the base every local, remote and rewrite command builds on.
```ts
export interface CommandSpec<K extends CommandKind = CommandKind> { readonly type: K; readonly params: CommandParams[K] }
export interface CommandHandler<K extends CommandKind, R> { readonly type: K; readonly kind: 'local' | 'rewrite' | 'network' | 'maintenance'; readonly undoable: boolean; readonly cancellable: 'queued-only' | 'cooperative' | 'kill'; readonly schema: ZodType<CommandParams[K]>; describe(p): Message; touches(p): readonly ChangeArea[]; refsTouched(p): readonly RefName[] | 'head' | 'all'; discardsWorktree(p): readonly Pathspec[] | false; preconditions(ctx: CommandContext, p): AsyncResult<readonly Warning[]>; execute(ctx, p): AsyncResult<R>; undo?(ctx, p, snap: RepoSnapshot, result: R): AsyncResult<void>; redo?(ctx, p, snap, result): AsyncResult<R> }
export interface CommandContext { readonly session: RepositorySession; readonly engine: WriteEngine & ReadEngine; readonly signal: AbortSignal; readonly output: (chunk: { stream: 'stdout' | 'stderr'; text: string }) => void; readonly progress: (p: Progress) => void; readonly logger: Logger }
export class CommandRegistry { register<K, R>(h: CommandHandler<K, R>): Release; get(type): CommandHandler | undefined; list(): readonly CommandDescriptor[] }
export class CommandExecutor { constructor(deps: { registry; journal: UndoJournal; snapshots: SnapshotStore; clock; logger; metrics }); run<K>(session, spec: CommandSpec<K>, o?): AsyncResult<CommandResult<ResultOf<K>>>; readonly events: EventBus<OpEvents> }
export type OpEvents = { 'op.started': { opId; repoId; type; description: Message }; 'op.output': { opId; stream; text }; 'op.progress': { opId; progress }; 'op.finished': { opId; result: 'ok' | 'error' | 'cancelled'; error?: AppError; warnings }; 'journal.changed': { repoId } };
export interface RepoSnapshot { readonly id: string; readonly worktree: RepoPath; readonly head: HeadState; readonly refs: Oid /* blob */; readonly indexTree?: Oid; readonly backup?: Oid; readonly at: number; readonly commit: Oid /* snapshot commit in the undo chain */ }
export class SnapshotStore { take(ctx, spec: { refs: 'all' | readonly RefName[]; index: boolean; backupPaths: readonly Pathspec[] | false }, o?): AsyncResult<RepoSnapshot>; read(ctx, id): AsyncResult<RepoSnapshot>; prune(ctx, keep: { count: number; days: number }, o?): AsyncResult<void> }   // chain under refs/gitaverse/undo
export class UndoBackupStrategy { capture(ctx, paths, { includeIgnored, maxBytes }): AsyncResult<Oid | null> }   // temp index + add -A + write-tree + commit-tree
export class UndoJournal { constructor(store: DocumentStorePort, clock); entries(session): readonly JournalEntry[]; append(session, e): AsyncResult<void>; undo(session, executor, o?): AsyncResult<CommandResult>; redo(session, executor, o?): AsyncResult<CommandResult>; prune(session, keep): AsyncResult<void> }   // JSONL per repo identity, per worktree; schema version + migrations
export const undoGuarantees: Readonly<Record<CommandKind, { refs: true; head: true; index: 'ifMergeable'; worktree: 'backupOnly' | 'none' }>>;
```
Pipeline order: validate → `lock.write({ touches })` → preconditions (op state, stale `index.lock`, published warnings) → snapshot → execute (output/progress forwarded) → `journal.append` + fsync → `refresh.forceRefresh(touches)` + fingerprint → events → `writeEnd`. Patterns: Command, Memento, Template method, Registry, Strategy (backup), Compare-and-swap. Tests: U with `application-testing` fakes (pipeline order recorded; precondition failure leaves no journal entry; refresh failure after execute still journals and emits `refresh.failed`; snapshot contents per `refsTouched`; `'all'` stored as one blob; journal migrations; `op.output` ordering; queued cancel never executes; cooperative cancel passes the signal), I (real repos through M-14: snapshot chain survives `gc --prune=now`; undo/redo of a sample command restores `observableState`; CAS refusal after `withExternalGit` commit → `UndoConflict`; journal survives process restart via a second `UndoJournal` instance; prune keeps the newest N), P (model-based random sequences of a sample command/undo/redo vs `observableState` per `undoGuarantees`). Mutation ≥ 75%.

### Wave 6

#### M-19 `api` — `@gitaverse/api` · `packages/api/src` · deps: M-17, M-15, M-12, M-09, M-16, M-13, M-03 · **H / Opus**
Features: F-149, F-150, F-019 (open flows), everything 0.1 exposed. Purpose: the boundary: schemas as the source of truth, redacting DTO mappers, server, client, two transports, method groups for read and app state.
```ts
export const schemas: { /* zod per method and event; `type ApiMethods = { [K in keyof typeof schemas.methods]: { params: z.infer<...>; result: z.infer<...> } }` */ };
export interface MethodGroup { readonly name: string; readonly methods: Readonly<Record<string, { params: ZodType; result: ZodType; handler: (ctx: RequestContext, params: unknown) => AsyncResult<unknown> }>>; readonly events?: Readonly<Record<string, ZodType>> }
export class ApiServer { constructor(deps: { groups: readonly MethodGroup[]; logger; clock; limits: { maxWindowRows: 1000; progressThrottleMs: 100; changedCoalesceMs: 50 } }); attach(transport: ServerTransport): Release; dispatch(req: Envelope, o?): Promise<Envelope>; emit(event: string, payload: unknown, scope?: { repoId? }): void }
export class ApiClient { constructor(transport: ClientTransport); call<M extends keyof ApiMethods>(method: M, params: ApiMethods[M]['params'], o?: { signal?: AbortSignal; timeoutMs?: number }): Promise<Result<ApiMethods[M]['result'], ErrorDto>>; on<E extends keyof ApiEvents>(event: E, fn: (e: ApiEvents[E]) => void): Release; cancel(requestId): void; dispose(): void }
export interface Transport { send(frame: Envelope): void; onMessage(fn: (frame: Envelope) => void): Release; close(): void }
export class InProcessTransport { static pair(): [ClientTransport, ServerTransport] }
export class MessagePortTransport implements Transport { constructor(port: MessagePortLike /* postMessage/on('message')/close; Node worker_threads and Electron MessagePortMain shapes */) }
export const dto: { commit: (c: Commit) => CommitDto; ref; status; diff; fileDiff; blob; error: (e: AppError) => ErrorDto /* redacted, no stderr beyond tail */; graphRows: (v: GraphRowsView) => GraphRowsDto /* typed arrays preserved on MessagePort, base64 on JSON */ };
export const readMethods: (deps) => MethodGroup;   // app.version, app.doctor, repos.open/close/list, graph.open/rows/loadMore/setFilters/close, refs.list/enrich, status.get, diff.summary/file/combinedSummary, commit.details, commits.search, history.file, blob.read/info, config.list, avatars.resolve
export const appStateMethods: (deps) => MethodGroup;   // appstate.get/set per key
```
Patterns: Facade, Registry (`MethodGroup`), Adapter (transports), DTO/Mapper, Throttle/Coalesce. Tests: U (schema validation errors → `InvalidArgument`; cancellation mapping; event fan-out and per-repo scoping; redaction never leaks `Secret`/stderr beyond the tail; window size enforcement; coalescing with `FakeClock`), P (envelope round-trip through both transports incl. `Uint8Array`/typed arrays, errors, unicode), T (every `ApiMethods` key has a schema and a handler; DTO types are `z.infer`), E (flows through each transport on a real repo: open → graph → rows → change file → `repo.changed` → status; offline suite asserting no `HttpClientPort` call).

#### M-20 `local-services` — `@gitaverse/application` · `packages/application/src/local` · deps: M-18, M-08, M-14, M-17, M-16, M-03 · **H / Opus**
Features: F-028, F-040–F-048, F-051, F-053, F-055–F-063, F-065–F-067, F-044 (published warning). Purpose: the 0.2 command handlers and services.
```ts
export class StagingService { stage(session, paths | 'all', o?); unstage(...); stageHunks(session, sel: HunkSelection, o?); unstageHunks(...); discard(session, paths | sel, { untracked? }, o?); discardHunks(...); revertHunkFromCommit(session, oid, sel, { toIndex? }, o?); restoreFromCommit(session, oid, paths, o?) }   // all via CommandExecutor
export class CommitService { commit(session, { message, amend, noVerify, sign, coAuthors, allowEmpty }, o?): AsyncResult<CommandResult<Oid>>; amendMessage(session, message, o?); template(session, o?): AsyncResult<{ text: string; source }>; previewTrailers(message, coAuthors): string }
export class BranchService; export class TagService /* create, delete, rename (= create at target + delete), move */; export class StashService /* push, apply, pop, drop, applyPaths, rename, bulk */; export class HistorySafetyService /* reset modes, revert */; export class WorktreeService; export class SubmoduleService; export class IgnoreService /* .gitignore (nested), .git/info/exclude, stop tracking */; export class InitService /* templates catalogue: gitignore sets, licences, README */; export class HooksService;
export const localHandlers: readonly CommandHandler[];   // one handler per command kind: stage, unstage, applyPatch, discard, clean, restore, commit, amend, branch.create/delete/rename/checkout/setUpstream, tag.create/delete/move, stash.*, reset, revert, worktree.*, submodule.*, ignore.*, init, hooks.setEnabled
export const initTemplates: { gitignore: ReadonlyMap<string, string>; licences: ReadonlyMap<string, string>; readme(name): string };
```
Patterns: Command handlers, Strategy (checkout-with-changes: refuse / autostash / force; reset modes), Facade services, Template method. Tests: U with `application-testing` (every handler's `describe/touches/refsTouched/discardsWorktree`; preconditions incl. published warning for amend/reset; `undoGuarantees` row per handler; checkout policy matrix), I (every command on real repos incl. undo/redo against `observableState`; discard of untracked and ignored files then undo; hooks declined → `HookRejected` with output; `index.lock`; CRLF and unicode; tag move; stash rename order; worktree lifecycle; submodule add/update/remove), P (model-based undo sequences over the full handler set), E through `api-local` (M-24).

_As built (Round 1):_ `localHandlers({ fs, published })` is a function, not a constant. Parameter and result types are the `LocalCommandParams` / `LocalCommandResults` maps, not declaration merging. `branch.checkout` takes a backup for every policy. `worktree.prune` and `submodule.update` are not undoable. Round 1 integration tests ran on a test-only git CLI engine because `application` may not import `git-cli-engine`; since Round 2 they run on the real engine through `openLocalStack` of `@gitaverse/application-testing` (testing.md §8.1). The full list is in `packages/application/src/local/index.ts`.

#### M-21 `signing-service` — `@gitaverse/application` · `packages/application/src/signing` · deps: M-04, M-18, M-09, M-16 · **M / Sonnet**
Features: F-049, F-050, F-054. Purpose: signing configuration, GPG and SSH key selection, allowed signers, verification badges.
```ts
export class SigningService { constructor(deps: { gpg: GpgPort; fs: FileSystemPort; env: EnvPort }); status(session, o?): AsyncResult<SigningStatus>; listGpgKeys(o?): AsyncResult<readonly GpgKey[]>; generateGpgKey(spec, o?): AsyncResult<GpgKey>; listSshKeys(o?): AsyncResult<readonly SshPublicKey[]>; configure(session, cfg: { format: 'openpgp' | 'ssh'; key: string; program?: string; signCommits: boolean; signTags: boolean; scope: 'local' | 'global' }, o?): AsyncResult<CommandResult<void>>; allowedSigners: { read(session); add(session, identity, key); remove(...) }; verify(session, oid, o?): AsyncResult<SignatureStatus> }
```
Patterns: Facade, Strategy (format). Tests: U (`FakeGpg`/`scriptedPort<GpgPort>`, `InMemoryFileSystem`: config presets written with the right keys and scope; allowed_signers edits preserve unknown lines), I (real `gpg` when available with a temporary `GNUPGHOME`: generate, sign a commit via M-14, `verify` → `good`; `skipUnlessTool('gpg')`), C (`GpgPort` contract bound to `adapter-gpg` and the fake).

#### M-22 `adapter-gpg` — `@gitaverse/adapter-gpg` · `packages/adapter-gpg/src` · deps: M-01, M-04, M-09 · **L / Sonnet**
Features: F-049. Purpose: `GpgPort` over `ProcessSpawnerPort` using `gpg --with-colons` output.
```ts
export class GpgCli implements GpgPort { constructor(spawner: ProcessSpawnerPort, env: EnvPort, opts?: { program?: string; homeDir?: string }) }
export function parseColons(stdout: string): Result<readonly GpgKey[]>;
```
Patterns: Adapter. Tests: U (`FakeProcessSpawner`: colon-format parsing incl. subkeys, expired, revoked; `--batch --gen-key` argv; missing gpg → `NotFound`), G (colon output corpus), I (real gpg when present).

### Wave 7

#### M-23 `host-node` — `@gitaverse/host-node` · `packages/host-node/src` · deps: M-19, M-10, M-11, M-13, M-14, M-12, M-17, M-15, M-03 · **M / Sonnet**
Features: F-149, F-150, F-019. Purpose: composition root and developer CLI.
```ts
export function createCore(options: { gitPath?: string; appDataDir?: string; logLevel?; sinks?: readonly LoggerSink[]; groups?: readonly ((deps: CoreDeps) => MethodGroup)[]; limits?: Partial<CoreLimits> }): AsyncResult<{ server: ApiServer; client: ApiClient /* in-process */; deps: CoreDeps; dispose(): Promise<void> }>;
// CLI `gitaverse-core`: doctor | open <path> graph|refs|status|diff|history|details [--json] | serve --message-port (worker_threads demo) ; graceful shutdown kills children and flushes sinks
```
Patterns: Composition root, Facade. Tests: U (option defaults; shutdown order; sink flush), I (CLI smoke on all OSes: `doctor`, `open . status --json`, `open . graph --json --limit 50`; exit codes and redacted errors), E (reuses M-19 flows through `createCore`). **0.1 core milestone** when green on the OS matrix.

#### M-24 `api-local` — `@gitaverse/api-local` · `packages/api-local/src` · deps: M-19, M-20, M-21, M-18, M-16, M-03 · **M / Sonnet**
Features: all 0.2 features exposed (F-028, F-040–F-067). Purpose: method group for commands, undo and signing.
```ts
export const localMethods: (deps: { executor: CommandExecutor; registry: CommandRegistry; journal: UndoJournal; services: LocalServices; signing: SigningService }) => MethodGroup;
// methods: commands.run/list/cancel, undo.entries/undo/redo/prune, staging.*, commit.*, branch.*, tag.*, stash.*, history.reset/revert, worktree.*, submodule.*, ignore.*, init.create/templates, hooks.list/setEnabled, signing.*; events: op.started/output/progress/finished, journal.changed
```
Patterns: Registry (method group), DTO/Mapper. Tests: U (schemas for every command kind reject bad params; `op.output` forwarding; cancel of queued command), T (every handler in `localHandlers` has a method and schema), E (through both transports on real repos: stage → commit → undo → state; discard untracked → undo; hooks reject → `HookRejected` DTO with output). Lead integration registers it in `createCore` → **0.2 core milestone**.

## 5. Undo guarantees (per command kind)

| Command kind | Refs/HEAD | Index | Worktree | Backup taken | Undo mechanism |
|---|---|---|---|---|---|
| stage / unstage / applyPatch | — | restored from `indexTree` (if mergeable) | — | no | `read-tree` snapshot tree into index |
| discard (files/hunks/lines), clean | — | restored | tracked files from backup; untracked/ignored from backup when captured (size cap) | yes, touched paths | `checkout` from backup commit |
| commit / amend | restored (CAS) | restored | — | no | `update-ref` CAS to pre-op OID |
| branch create/delete/rename/setUpstream | restored (CAS) | — | — | no | `update-ref` / config |
| checkout | HEAD restored | restored | tracked files only (checkout refuses when dirty unless policy says autostash) | only for `force` | `symbolic-ref`/`update-ref` + `read-tree` |
| tag create/delete/move | restored (CAS) | — | — | no | `update-ref` |
| stash push | HEAD unchanged | restored | restored by re-applying the stash | no (the stash is the backup) | `stash apply` + drop |
| stash apply/pop/drop | — | restored | restored from backup | yes | `read-tree` + `checkout` from backup; re-store dropped stash |
| reset soft/mixed | restored (CAS) | restored | — | no | `update-ref` + `read-tree` |
| reset hard/keep | restored (CAS) | restored | tracked files from backup | yes (dirty paths) | as above + `checkout` from backup |
| revert | restored (CAS) | restored | — | no | `update-ref` |
| worktree add/remove/lock/unlock | metadata restored; removed worktree directories are **not** recreated | — | — | no | inverse command |
| worktree prune | **not undoable** (drops the administrative data of missing worktrees) | — | — | no | none, not journaled |
| submodule add/init/remove | `.gitmodules` + index restored; submodule working directories are **not** restored | restored | — | no | inverse command; documented limitation |
| submodule update | **not undoable** (changes the submodules' own repositories) | — | — | no | none, not journaled |
| init, hooks.setEnabled, ignore edits | n/a; file edits reversed from captured content | — | — | file content | inverse write |
| fetch | the remote-tracking refs and tags the fetch moved, restored (CAS); the remote is untouched | — | — | no | the recorded ref changes replayed backwards; `FETCH_HEAD` and the downloaded objects stay |
| pull | HEAD's branch back with `reset --keep`; the remote-tracking refs it fetched restored (CAS) | the paths the pull changed (`reset --keep`); other staged changes stay | tracked files the pull changed; uncommitted changes kept, a conflicting one refuses | no | custom; a pull stopped on conflicts is undone after it was aborted (only the fetched refs move back); once concluded by hand, undo refuses |
| push, push tags, push delete | **not undoable**: the remote changed, and taking it back would need a force push; the remote-tracking ref the push moved stays | — | — | no | none, not journaled |
| remote add/remove/rename/setUrl | the remote's tracking refs restored (CAS); its config (URLs, refspecs, upstreams of local branches) rewritten as it was | — | — | no | inverse config write; a URL with credentials is never journaled, so its undo refuses |
| merge, fast-forward, rebase, cherry-pick, gitflow finish | restored (CAS): HEAD's branch with `reset --keep`, other refs (another branch, `--update-refs` stacks, tags) with `update-ref`, then HEAD checked out where it was | the staged index of the time before read back (if mergeable) | tracked files follow the restored commit; uncommitted changes kept, a conflicting one refuses | no | custom; a stopped operation is aborted first (`RewriteUndoService`), one concluded later is undone through its entry when `ORIG_HEAD` or the merge parents show the conclusion |
| squash merge, cherry-pick without commit | HEAD unchanged | the snapshot's index read back | the staged files restored or deleted; refused when one was edited since | no | `read-tree` + discard/clean of those paths |
| rewrite continue/skip/abort | **not undoable**: steps of the operation in progress; its own entry is what undo reverts | — | — | no | none, not journaled |
| conflict take side/resolve/mark resolved | **not undoable**: the unmerged index cannot be snapshotted; aborting the operation discards them | — | — | no | none, not journaled |
| gitflow init | the branches it created deleted (CAS); the `gitflow.*` keys rewritten as they were | — | — | no | inverse |
| gitflow start | the new branch deleted (CAS) and the old HEAD checked out again | carried by the checkout | tracked files back to the old branch; uncommitted changes carried, a conflicting one refuses | no | custom (checkout + delete); redo creates and checks out again |
| file write | — (HEAD must not have moved) | read back from the snapshot when the save staged | the file from the backup commit, deleted when the save created it | yes, the file | custom, idempotent |
| maintenance run | **not undoable**: `gc`, `commit-graph` and LFS pruning drop unreachable data and caches; no ref, HEAD, index or worktree change | — | — | no | none, not journaled |

Undo always verifies the current ref value equals the post-operation value (`expectedOld`); mismatch → `UndoConflict`, nothing forced. Undo never touches a remote. File modes and CRLF smudging may differ on Windows; the model-based test compares `observableState`, which hashes content as git sees it.

_As built (Rust):_ the table in code is `undo_guarantees` of `gitaverse-app-commands`, one row per registered kind (the 42 Round 1 kinds and the 25 of remote, rewrite, working files and maintenance). Its columns mirror `observable_state`: `undoable`, `refs` and `head` (true exactly when undoable), `index` (`ifMergeable`, `keepLocal` for `reset --keep` and checkouts, `none`) and `worktree` (`backupOnly`, `keepLocal`, `none`); configuration is described in this table only. `undo_guarantee_gaps(registry)` names a registered kind without a row, or whose row disagrees with its handler about being undoable; the tests of each module run it on their handlers, so a new kind cannot ship without its row.

## 6. Later waves (not detailed to Round 1 depth)

New ports for a wave are added by the lead to `packages/ports` in a port-extension step (with an ADR amendment) before the wave starts. _As built (Round 2):_ this step was not done; the Round 2 ports live with their first implementer and move into `packages/ports` before the UI phase (see the [Round 2 report](../archive/round-2-report.md), §5). Status of every row below: Done, except M-51, which is deferred.

| Wave | Version | Module | Package · directory | Tier | Purpose | Tests |
|---|---|---|---|---|---|---|
| 8 | 0.3 | M-25 git-cli-remote-engine | git-cli-engine · `src/remote` | Opus H | `RemotePort`: remotes CRUD, `ls-remote`, fetch (prune/tags/refspecs), push (`--force-with-lease`, `-u`, tags, delete), clone (depth/since/single-branch/blobless/sparse cone/recurse), LFS basics, `ProgressParser`, `AskpassBridge` + helper script, network watchdog, kill-class cancellation with `index.lock` cleanup policy | C, I against local bare remotes and `git daemon`; scripted askpass; progress goldens; kill-during-fetch leaves a valid repo |
| 8 | 0.3 | M-26 adapter-credentials | `packages/adapter-credentials/src` | Sonnet M | `CredentialStorePort` via `git credential fill/approve/reject` + `InMemorySessionStore` + remembered-hosts list (`forgetAll`); `SshKeyService` (list, `ssh-keygen`, agent detection incl. Pageant/OpenSSH on Windows; never overrides `GIT_SSH_COMMAND`) | C, I with a fake credential helper script |
| 8 | 0.3 | M-27 remote-services | application · `src/remote` | Opus H | `RemoteService`, `FetchService` + `AutoFetchScheduler` (interval, backoff, offline/write pause, background priority), `PullService` (ff-only/merge/rebase+autostash from config), `PushService` (upstream prompt, non-ff → lease suggestion), `CloneService`, `CredentialRequestFlow` (event + timed response), `ProxyService`, `LfsService`, `CompositeCommand` (commit-and-push F-052 with partial-failure semantics) | U (strategy matrix, scheduler timing), I with local remotes, E; bench p95 diff latency under 30 auto-fetches |
| 8 | 0.3 | M-28 api-remote | `packages/api-remote/src` | Sonnet M | Method group + `credential.request` event/response | U, T, E |
| 9 | 0.4 | M-29 git-cli-rewrite-engine | git-cli-engine · `src/rewrite` | Opus H | `MergePort` (ff/no-ff/squash, `merge-tree --write-tree` preview), `RebasePort` (onto, range, `--rebase-merges`, `--root`, autostash, interactive via `SequenceEditorBridge`/`EditorBridge`), `CherryPickPort`, `SequencerPort` (continue/skip/abort), `ConflictPort` (`ls-files -u -z`, stages via pool, `checkout --ours/--theirs`, mark resolved), external mergetool launch | C, I on every conflict type; interrupted rebase (process killed) → state detection |
| 9 | 0.4 | M-30 conflict-model | domain · `src/conflicts` | Opus H | Conflict-marker parser (merge/diff3/zdiff3), chunk model, quick-resolve ops, result assembly + validation, labels | U, P (`render∘parse` identity; resolve-all-ours == ours file), G |
| 9 | 0.4 | M-31 rewrite-services | application · `src/rewrite` | Opus H | `MergeService`, `RebaseService` + `RebasePlan` (pick/reword/squash/fixup/drop/edit/exec, reorder, CLI-compatible todo; non-interactive reword/drop F-095), `CherryPickService`, `ConflictService`, `OperationStateService`, `ConflictPreventionService`, `SquashMergeService`, undo extension, `GitflowService` | U, I (plan round-trips through real `rebase -i`; undo of rebase restores branch), P (plan serialisation), E |
| 9 | 0.4 | M-32 api-rewrite | `packages/api-rewrite/src` | Sonnet M | Method group + in-progress banner events | U, T, E |
| 10 | 0.5 | M-33 integration-core | application · `src/integrations` | Opus H | `HostingProviderPort`, `HttpClientPort` use, `LoopbackListenerPort`; `ProviderRegistry`, `AccountService` (multi-account by host/owner), `RemoteMatcher`, `OAuthService` (PKCE loopback + device flow), `PullRequestService` (list/create/checkout incl. worktree), `IssueService`, `BranchFromIssue`, `DefaultTrackerService`, PR/CI `DecorationProvider`, token storage via `CredentialStorePort`, circuit breaker | U with `FakeHostingProvider`, C (provider contract), E |
| 10 | 0.5 | M-34..M-39 adapter-hosting-{github, gitlab, bitbucket-cloud, bitbucket-dc, azure, gitea} | `packages/adapter-hosting-*/src` | Sonnet M each | REST/GraphQL clients, pagination, rate limits, self-hosted base URLs (GHES, GitLab self-managed, Bitbucket DC `/rest/api/1.0`), PAT + OAuth | C (shared contract vs recorded fixtures with undici `MockAgent`), U mappers |
| 10 | 0.5 | M-40 api-hosting | `packages/api-hosting/src` | Sonnet M | Method group + OAuth flow events | U, T, E |
| 11 | 0.6 | M-41 blame | git-cli-engine · `src/blame` | Sonnet M | `BlamePort`: `blame --porcelain` incremental parser, rename following, cache by (rev, path) | G, U, I |
| 11 | 0.6 | M-42 search-index | application · `src/search` | Sonnet M | Fuzzy index over branches, files (`ls-files`), commands, repos, settings (F-134); author/team filter (F-013) | U, B (100k paths) |
| 11 | 0.6 | M-43 settings-profiles | application · `src/settings` | Sonnet M | Settings domain (app/repo/profile/keybindings/themes schemas), profiles (identity, integrations, prefs, tabs; optional global gitconfig sync), external tools presets + `EditorDetector`, commit templates, `NotificationService` policy, locale prefs | U, I (gitconfig writes) |
| 11 | 0.6 | M-44 workspaces | application · `src/workspaces` | Sonnet M | Groups/workspaces (manual, synced folder, `.code-workspace`), favourites, relocate missing, bulk fetch/pull/open, local workspace inbox, WIP view | U, I |
| 11 | 0.6 | M-45 working-files | application · `src/files` | Sonnet M | `WorkingFileService`: read/write inside the worktree with encoding/EOL preservation, save-and-stage, path-escape protection (F-144 backend) | U, I |
| 11 | 0.6 | M-46 adapter-pty | `packages/adapter-pty/src` | Sonnet M | `PtyPort` over node-pty (native; built per host ABI) | I |
| 11 | 0.6 | M-47 terminal-service | application · `src/terminal` | Sonnet L | Per-worktree terminal session registry over `PtyPort` (F-145 backend) | U |
| 11 | 0.6 | M-48 api-productivity | `packages/api-productivity/src` | Sonnet M | Method group for blame, search, settings, profiles, workspaces, files, terminal, notifications | U, T, E |
| 12 | 1.0 | M-49 maintenance-diagnostics | application · `src/maintenance` | Sonnet L | `maintenance run`, `gc`, commit-graph, LFS prune with results (F-070); diagnostics export (F-148) | U, I |
| 12 | 1.0 | M-50 adapter-git-bundled | `packages/adapter-git-bundled/src` | Sonnet M | Bundled git locator strategy (dugite-style), system-git toggle (F-155) | I |
| 12 | 1.0 (conditional) | M-51 adapter-gix | `packages/adapter-gix` | Opus H | napi-rs `gix` addon implementing `GraphSourcePort`, `GraphLayoutPort`, `StatusPort`; ships only if benchmarks justify it (ADR) | C (same suites), P (same properties), B |
| UI phase | 1.0 | host-electron | `packages/host-electron` | — | `utilityProcess` host over `MessagePortTransport`, `gitaverse <path>` launcher and single instance (F-019), deep links (F-120), safeStorage; designed in the UI ADR | E |

Post-1.0 (not designed here): MCP server and companion CLI over a stdio transport (F-159, F-189), AI plugins through the provider registry shape, team/cloud features.

## 7. Traceability (feature → owner)

Test layer abbreviations as above. "UI-only" features need no core module beyond a data flag, listed where relevant.

| Feature | Version | Owner module(s) | Test layers | Note |
|---|---|---|---|---|
| F-001 | 0.1 | M-05, M-06, M-13, M-17 | G, P, C, I, B | |
| F-002 | 0.1 | M-06, M-17 | U, I | WIP rows per worktree |
| F-003 | 0.1 | M-15 | U, P | layout persisted per repo |
| F-004 | 0.1 | M-06 (`RefDecorator`, `DecorationProvider`) | U | PR/CI decorations from M-33 in 0.5 |
| F-005, F-006 | 0.1 | M-06 (filters), M-15 (persistence), M-17 | U, P | |
| F-007 | 0.1 | M-13, M-17 | U, I, B | `initialLimit`, `loadMore`, `'all'` |
| F-008 | 0.1 | M-17 (`AvatarService`), M-10 (HTTP) | U | initials offline; Gravatar opt-in |
| F-009, F-026, F-031, F-038, F-083, F-094, F-101, F-140 | various | UI-only | — | |
| F-010 | 0.1 | M-04 (`combinedSummary`), M-13, M-17 (`includeWip`) | C, I | |
| F-011 | 0.2 | M-06 (`SyntheticRows.stashes`), M-13 | U, C | |
| F-012 | 0.6 | M-06 (`focusHead`), M-17 | U | |
| F-013 | 0.6 | M-17 (author data), M-42 | U, B | |
| F-014, F-016 | 0.6 | M-06 (`LaneLayoutOptions`) | U, P | |
| F-015 | 0.6 | M-06 (`NearestBranchResolver`), M-04 (`containingRefs`) | U, C | |
| F-017 | 1.0 | M-17 (density data) | — | later |
| F-018 | 0.6 | M-06 (`isMerge`) | U | UI dims |
| F-019 | 0.1 | M-12, M-15, M-19, M-23; launcher in host-electron | I, E | |
| F-020, F-021 | 0.1 | M-15, M-12 (worktree grouping data) | U | |
| F-022, F-023, F-024 | 0.1 | M-05, M-13, M-17 (`RefsService`) | G, C, I | lazy enrichment |
| F-025 | 0.1 | M-13 (`search`), M-17 (`CommitSearchService`) | C, I | full history |
| F-027 | 0.1 | M-02 (trailers), M-13, M-17 (`CommitDetailsService`) | U, C | amend in M-20 |
| F-028 | 0.2 | M-14 (`init`), M-20 (`InitService`, templates) | I | |
| F-029, F-030 | 0.6 | M-44 | U, I | |
| F-032 | 0.1 | M-05 (`UnifiedDiffParser`), M-07 (word diff), M-17 | G, P, U | rendering is UI |
| F-033 | 0.1 | M-05, M-13, M-17 (`FileHistoryService`) | G, C | |
| F-034 | 0.6 | M-41 | G, U, I | |
| F-035 | 0.1 | M-04 (`DiffOptions`), M-07, M-13 | U, C | |
| F-036, F-097, F-137, F-143 | 0.6 | M-43 (`ExternalLauncherPort` presets, `EditorDetector`) | U | |
| F-037 | 0.6 | M-17 (`BlobService`), UI | U | |
| F-039 | 0.6 | M-07 (`sniffMime`), M-17 | U | |
| F-194 | 0.6 | `gitaverse-ui-imagination` (history, compare, fill, export, pen-only navigation, pressure curve, smoothing, dynamics, presets), `gitaverse-ui-model` (`imagination`, `ImaginationGit`, `DrawingRenderer`, `keyboard::imagination`, `AppStore::open_imagination`, `GitBridge::path_history`/`read_at`/`uncommitted_paths`/`file_versions`), `gitaverse-ui-repo` (`PortImaginationFs`, `service::history`), `gitaverse-ui-diff` (`pictures`), `gitaverse-ui-theme` (tool icons), `gitaverse-app-settings` (`ui.imagination`), `gitaverse-ui-panels` (toolbar button), `gitaverse-desktop` (the tab) | U, I, UI | Rust addition (Imagination) |
| F-190 | 0.6 | `gitaverse-change-map`, `gitaverse-ui-model` (`file_tree`, `composition`), `gitaverse-ui-repo` (`wip_stats`), `gitaverse-ui-panels` (`ChangedFiles`) | U, P, I, UI | Rust addition (change map, board A) |
| F-195 | 0.6 | `gitaverse-app-workspaces` (`folder_repos`), `gitaverse-api-productivity` (`folders.scan`, `folders.repos`), `gitaverse-ui-model` (`folder_repos`), `gitaverse-ui-repo`, `gitaverse-ui-panels` (`folder_repos`) | U, P, I, UI | Rust addition |
| F-196 | 0.6 | `gitaverse-arch-model` (the model, ids, facts, tones, canonical JSON, the saved document), `gitaverse-arch-manifests`, `gitaverse-arch-code`, `gitaverse-arch-detect` (`plan`, `assemble`, `discover`), `gitaverse-app-architecture` (`ArchitectureService`: trees, discovery, cache, save), `gitaverse-api-architecture` (`architecture.discover`, `architecture.saved.read`, `architecture.saved.write`, `architecture.excerpt`, the event `architecture.progress`), `gitaverse-application` (facade), `gitaverse-host` (serves the group after analysis) | U, P, G, I | Rust addition (Architecture, ADR-0009); wave 5 adds the detectors of `gitaverse-arch-manifests` (Python, Go, JVM, .NET, Kubernetes, Terraform, Helm, Pulumi, CloudFormation and SAM, GitLab CI) and `gitaverse-arch-code` (Python, Go, Java, Kotlin and C# sources, five ORM schema readers), the five fixtures of `gitaverse-arch-detect`, and the rule that nothing under `examples` is read (deployment files, then package manifests and every other file) |
| F-197 | 0.6 | `gitaverse-ui-model` (`architecture`: state, layout, texts), `gitaverse-ui-architecture` (the view), `gitaverse-ui-theme` (the ten kind colours), `gitaverse-ui-repo` (bridge), `gitaverse-ui-panels` (the toolbar button), `gitaverse-desktop` (the view of a repository or folder tab, the system's reduced motion), `gitaverse-xtask` (`check-a11y` rules for the view) | U, I, UI | Rust addition (Architecture, ADR-0009); the owner's view decisions of 2026-12-17 (D3 to D8: the outline closed at first, the four kind icons of the mock, what a list gained and lost, the Since tooltip, quieter links and readable names, the commit that removed a part, "Back to the changes", the canvas hint) are built in `gitaverse-arch-model`, `gitaverse-arch-export`, `gitaverse-app-architecture`, `gitaverse-api-architecture` (`architecture.removals`), `gitaverse-ui-theme`, `gitaverse-ui-model`, `gitaverse-ui-repo`, `gitaverse-ui-architecture` and `gitaverse-desktop`; the corrections of a part (rename, note, hide) are in `gitaverse-ui-model` and `gitaverse-ui-architecture` |
| F-198 | 0.6 | `gitaverse-arch-export` (diagrams, document, README splice, lint), `gitaverse-app-architecture` (export), `gitaverse-api-architecture` (`architecture.export.preview`, `architecture.export.write`), `gitaverse-ui-model` (the Export dialog's state and texts), `gitaverse-ui-overlays` (the Export dialog) | U, P, G, I, UI | Rust addition (Architecture, ADR-0009) |
| F-199 | 0.6 | `gitaverse-arch-model` (`diff`, `with_removed`), `gitaverse-ports`, `gitaverse-git-read`, `gitaverse-app-session`, `gitaverse-application-testing` (`BlobPort::ls_tree_recursive`), `gitaverse-arch-detect` (the quick budget), `gitaverse-app-architecture` (`discover_at`, the model cache, baselines, ages, summaries, the export's changes), `gitaverse-api-architecture` (`architecture.discoverAt`, `.baselines`, `.ages`, `.summary`, `.excerptAt`, `.cache.clear`, `changes` on the export methods), `gitaverse-arch-export` ("What changed" section), `gitaverse-ui-model` (`Since`, status, ages, pins, the transition, the folder home's services line), `gitaverse-ui-repo` (bridge), `gitaverse-ui-architecture` (badges, ages, Since menu, Changes card), `gitaverse-ui-panels` (services line, Architecture row action), `gitaverse-ui-overlays` ("What changed since …" in the Export dialog), `gitaverse-desktop` and `gitaverse-xtask` (`check-a11y`: the screen `architecture-changes` and the services line) | U, P, G, I, UI | Rust addition (Architecture, ADR-0009); built in wave 4 |
| F-200 | post-1.0 | `gitaverse-app-analysis` (`ModelGateway`, versioned consent, `consent_document`, `sha256_hex`), `gitaverse-app-architecture` (`flows`: windows, prompt, verification, cache; `prepare_flows`, `preview_flows`, `run_flows`, `cached_flows`), `gitaverse-api-architecture` (`architecture.flows.prepare`, `.preview`, `.run`, `.cached`, the event `architecture.flows.progress`), `gitaverse-host` (the gateway wired into the core), `gitaverse-ui-repo` (bridge), `gitaverse-ui-model` (`architecture::flows`, `sequence`, one consent for two purposes), `gitaverse-ui-overlays` (the consent dialog serves flows), `gitaverse-ui-architecture` (the Flows tab, the sequence diagram), `gitaverse-desktop` and `gitaverse-xtask` (`check-a11y`: the screens `architecture-flows` and `architecture-flows-consent`) | U, I, UI | Rust addition (Architecture, ADR-0009); decided by the owner on 2026-12-17 (J4, answer A) and built in wave 5; no test reaches a model |
| F-040 | 0.2 | M-14, M-20 (`StagingService`) | C, I, E | |
| F-041 | 0.2 | M-08, M-14 (`applyPatch`), M-20 | P, I | |
| F-042 | 0.2 | M-08, M-18 (`UndoBackupStrategy`), M-20 | I, P | undoable incl. untracked |
| F-043, F-047 | 0.2 | M-14, M-20 (`CommitService`) | C, I, E | |
| F-044 | 0.2 | M-17 (`PublishedStateService`), M-20 | U, I | force-push warning |
| F-045 | 0.2 | M-08 (`revert` mode), M-14, M-20 | P, I | |
| F-046 | 0.2 | M-14 (`restore`), M-20 | C, I | |
| F-048 | 0.2 | M-20 (`CommitService.template`) | U, I | |
| F-049, F-050, F-054 | 0.2 | M-21, M-22, M-13 (`%G?`), M-14 (`verify`) | U, I, C | |
| F-051 | 0.2 | M-20 (`IgnoreService`) | U, I | |
| F-052 | 0.3 | M-27 (`CompositeCommand`) | U, I | |
| F-053 | 0.2 | M-02, M-20 | U | |
| F-055, F-056 | 0.2 | M-14 (`BranchPort`), M-20, M-13 (`track`) | C, I | |
| F-057, F-061 | 0.2 | M-14 (`TagPort`), M-20 (`TagService`) | C, I | |
| F-058, F-059, F-060 | 0.2 | M-14 (`StashPort` incl. `applyPaths`, `rename`), M-20 | C, I | |
| F-062, F-063 | 0.2 | M-14, M-20 (`HistorySafetyService`) | C, I | |
| F-064 | 0.2 | M-18, M-14 (`RefUpdatePort`) | U, I, P | multi-level journal |
| F-065 | 0.2 | M-11 (output streaming), M-14 (`HooksPort`), M-18 (`op.output`), M-20 (`HooksService`) | I, E | |
| F-066 | 0.2 | M-14 (`WorktreePort`), M-12 (shared watcher), M-20 | C, I | |
| F-067 | 0.2 | M-14 (`SubmodulePort`), M-20 | C, I | |
| F-068 | 0.3 | M-25, M-27 (`LfsService`) | I | |
| F-069 | 0.4 | M-31 (`GitflowService`) | U, I | |
| F-070, F-148 | 1.0 | M-49 | U, I | re-targeted to the 1.0 wave |
| F-071–F-082, F-084 | 0.3 | M-25, M-26, M-27, M-28 | C, I, E | |
| F-085–F-093, F-095, F-096, F-098–F-100 | 0.4 | M-29, M-30, M-31, M-32 | C, U, P, I, E | |
| F-102–F-119, F-123–F-125 | 0.5 | M-33, M-34..M-40 | U, C, E | |
| F-126, F-127 | 0.6 | M-44 | U, I | |
| F-134, F-135, F-138 | 0.6 | M-42, M-43, M-18 (`CommandRegistry.list`) | U | keybindings are data |
| F-136, F-139, F-141, F-142 | 0.6 | M-43 | U | |
| F-144, F-145 | 0.6 | M-45, M-46, M-47 | U, I | |
| F-146 | 0.6 | M-43 (`NotificationService`) | U | |
| F-147 | 1.0 | M-43, host-electron | — | |
| F-149 | 0.1 | M-01, M-04, M-05, M-11, M-13, M-14 | all | |
| F-150 | 0.1 | M-19 (offline suite), M-23 | E | |
| F-151–F-158 | 1.0 | infrastructure, M-50, M-51 (conditional) | B | |
| F-159, F-189 | post-1.0 | stdio transport + MCP (not designed) | — | |
| F-120–F-122, F-128–F-133, F-160–F-188 | post-1.0 | not designed | — | |
| F-191–F-193 | post-1.0 | `gitaverse-app-analysis`, `gitaverse-api-analysis`, `gitaverse-ui-model` (`analysis`), `gitaverse-ui-repo` (`service::analysis`), `gitaverse-ui-diff` (`analysis`), `gitaverse-ui-overlays` (`modals::analysis`) | U, I, UI | Rust addition (boards B, C and D, ADR-0007) |

`cargo xtask check-traceability --strict` (part of `cargo xtask check`; originally `packages/tooling/scripts/check-traceability.ts` of the scaffold) parses `features.md` and this table and fails when a feature targeted at ≤ 0.6 has no owner row.

## 8. Resolved questions

| # | Question | Decision |
|---|---|---|
| 1 | Minimum git version | 2.39 with one lazy fallback (ADR-0002 §8); revisit when bundled git ships |
| 2 | Watcher library | `@parcel/watcher` for worktrees, shallow `fs.watch` for git dirs |
| 3 | Undo journal location | single ref chain `refs/gitaverse/undo` + JSONL journal in app data |
| 4 | Schema library | zod 3 at the boundary and for persisted documents |
| 5 | Logger | pino (async) in adapters/hosts only; kernel `Logger` is dependency-free |
| 6 | Non-UTF-8 paths | `pathLossy` limitation accepted and asserted in tests |
| 7 | Licence | still open; all chosen dependencies are MIT/Apache-2.0/ISC |
| 8 | Round 1 size | 24 modules in 8 waves; the extra modules are small Sonnet modules created by the package split, the testing split and the coverage gaps (app state, signing, text codecs) |

Rows 2, 4 and 5 are the TypeScript choices. In Rust they became `notify` with the same two-level design ([ADR-0005](decisions/0005-http-and-watcher.md)), serde types with `Validate` and explicit versions, and the `tracing` facade with the kernel's redacting subscriber ([ADR-0004](decisions/0004-rust-and-gpui.md)).

## 9. Module IDs and their crates

The crate each module of this plan was ported to. Crates that have no module ID, such as the facades, the UI crates and the crates added after the port, are named by their crate name where section 7 lists them.

| Module | Name in the plan | Crate |
|---|---|---|
| M-01 | kernel | `gitaverse-kernel` |
| M-02 | domain-model | `gitaverse-domain` |
| M-03 | git-fixtures | `gitaverse-git-fixtures` |
| M-04 | ports | `gitaverse-ports` |
| M-05 | git-cli-parsers | `gitaverse-git-parsers` |
| M-06 | graph-engine | `gitaverse-graph` |
| M-07 | text-codecs | `gitaverse-domain` |
| M-08 | patch-algebra | `gitaverse-patch` |
| M-09 | test-doubles | `gitaverse-testing` |
| M-10 | adapter-node | `gitaverse-adapter-os` |
| M-11 | git-cli-exec | `gitaverse-git-exec` |
| M-12 | repo-session | `gitaverse-app-session` |
| M-13 | git-cli-read-engine | `gitaverse-git-read` |
| M-14 | git-cli-write-engine | `gitaverse-git-write` |
| M-15 | app-state | `gitaverse-app-appstate` |
| M-16 | application-testing | `gitaverse-application-testing` |
| M-17 | query-services | `gitaverse-app-queries` |
| M-18 | command-pipeline | `gitaverse-app-commands` |
| M-19 | api | `gitaverse-api` |
| M-20 | local-services | `gitaverse-app-local` |
| M-21 | signing-service | `gitaverse-app-signing` |
| M-22 | adapter-gpg | `gitaverse-adapter-gpg` |
| M-23 | host-node | `gitaverse-host` |
| M-24 | api-local | `gitaverse-api-local` |
| M-25 | git-cli-remote-engine | `gitaverse-git-remote` |
| M-26 | adapter-credentials | `gitaverse-adapter-credentials` |
| M-27 | remote-services | `gitaverse-app-remote` |
| M-28 | api-remote | `gitaverse-api-remote` |
| M-29 | git-cli-rewrite-engine | `gitaverse-git-rewrite` |
| M-30 | conflict-model | `gitaverse-patch` |
| M-31 | rewrite-services | `gitaverse-app-rewrite` |
| M-32 | api-rewrite | `gitaverse-api-rewrite` |
| M-33 | integration-core | `gitaverse-app-integrations` |
| M-34 | adapter-hosting-github | `gitaverse-adapter-hosting-github` |
| M-35 | adapter-hosting-gitlab | `gitaverse-adapter-hosting-gitlab` |
| M-36 | adapter-hosting-bitbucket-cloud | `gitaverse-adapter-hosting-bitbucket-cloud` |
| M-37 | adapter-hosting-bitbucket-dc | `gitaverse-adapter-hosting-bitbucket-dc` |
| M-38 | adapter-hosting-azure | `gitaverse-adapter-hosting-azure` |
| M-39 | adapter-hosting-gitea | `gitaverse-adapter-hosting-gitea` |
| M-40 | api-hosting | `gitaverse-api-hosting` |
| M-41 | blame | `gitaverse-git-blame` |
| M-42 | search-index | `gitaverse-app-search` |
| M-43 | settings-profiles | `gitaverse-app-settings` |
| M-44 | workspaces | `gitaverse-app-workspaces` |
| M-45 | working-files | `gitaverse-app-files` |
| M-46 | adapter-pty | `gitaverse-adapter-pty` |
| M-47 | terminal-service | `gitaverse-app-terminal` |
| M-48 | api-productivity | `gitaverse-api-productivity` |
| M-49 | maintenance-diagnostics | `gitaverse-app-maintenance` |
| M-50 | adapter-git-bundled | `gitaverse-adapter-git-bundled` |
| M-51 | adapter-gix | none: deferred ([Round 2 report §8](../archive/round-2-report.md#8-deferred-m-51-adapter-gix)) |
