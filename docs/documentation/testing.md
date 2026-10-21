# Testing guide

How to write and run tests for the headless core. The strategy is decided in [ADR-0003](../management/decisions/0003-testing-strategy.md); this page is the how-to.

## 1. Running

| Command | What it runs |
|---|---|
| `npm test` | Unit, type, property, golden and contract tests of every package (Vitest workspace, threads pool) |
| `npm run test:int` | Integration and end-to-end suites (`*.int.test.ts`, `*.e2e.test.ts`) with `--pool=forks --maxWorkers=4`; needs `git` ≥ 2.39 on `PATH` |
| `npm run test:all` | Both of the above |
| `npm run test -w packages/git-cli-parsers` | One package |
| `npx vitest run -t "status v2" --project parsers` | One test name in one project |
| `npm run golden:record -- --git /usr/bin/git` | Re-record golden corpora with a specific git binary (writes a `git-<version>/` folder; commit the diff) |
| `npm run bench` | Benchmarks (`*.bench.ts`); generated repositories are cached under `.cache/repos/` |
| `npm run mutation -w packages/git-cli-parsers` | Stryker on one of the scoped packages |
| `npm run coverage` | Coverage per package, merged report in `coverage/` |

Environment variables: `GIT_AVERSE_TEST_GIT` (path to the git binary for fixtures), `GIT_AVERSE_TEST_KEEP_TMP=1` (do not delete temporary repositories on failure), `FC_SEED` (fast-check seed to replay a failure), `GIT_AVERSE_TEST_LARGE=1` (enable 100k/1M repository tests locally).

## 2. Layers and where they live

| Layer | File pattern | Package used | Typical subject |
|---|---|---|---|
| Unit (U) | `*.test.ts` next to the unit | `@git-averse/testing` fakes | one class or function |
| Type (T) | `*.type.test.ts` | Vitest `expectTypeOf` | public API shapes, `Pick<GitEngine, …>` minimality, schema/handler key equality |
| Property (P) | `*.prop.test.ts` | fast-check + `@git-averse/testing/arb` | parsers, builders, layout, patch algebra, locks and caches |
| Golden (G) | `*.golden.test.ts` + `__golden__/git-<version>/` | `recordGolden`, `verifyGolden` | parser outputs, stderr classification |
| Contract (C) | `*.contract.ts` (suite) + `*.contract.test.ts` (binding) | `defineContract` | every port implementation |
| Integration (I) | `*.int.test.ts` | `@git-averse/git-fixtures` | real git, watchers, processes |
| End-to-end (E) | `*.e2e.test.ts` | `@git-averse/api` client + `git-fixtures` | API flows through each transport |
| Benchmark (B) | `*.bench.ts` | `vitest bench`, `LargeRepoGenerator` | timings and memory |

Tests import only the public barrel of other packages and the test packages. A test never reaches into another package's `src/`.

## 3. Fixture DSL for temporary git repositories

`@git-averse/git-fixtures` builds real repositories with real git, deterministically.

```ts
import { makeIsolatedGitEnv, RepoFixture } from '@git-averse/git-fixtures';

const env = await makeIsolatedGitEnv();            // temp HOME, pinned config, counter-based dates
afterAll(() => env.dispose());

const repo = await RepoFixture.in(env)
  .commit('a', { files: { 'README.md': 'hello\n' } })
  .branch('feature', { checkout: true })
  .commit('b', { files: { 'src/x.ts': 'export {};\n' }, author: { name: 'Bob', email: 'bob@example.com' } })
  .checkout('main')
  .commit('c', { files: { 'README.md': 'hello world\n' } })
  .merge('feature', { noFf: true, label: 'm' })
  .tag('v1.0.0', { at: 'm', message: 'release' })
  .stash({ message: 'wip', files: { 'README.md': 'dirty\n' } })
  .worktree('wt-1', { branch: 'feature' })
  .build();

repo.path;                  // worktree path (native, absolute)
repo.gitDir;                // .git directory
repo.oid('b');              // Oid of the labelled commit
await repo.git(['status', '--porcelain=v2']);  // run git in the fixture env
await repo.state();         // observableState: { head, refs, index, trackedHashes }
await repo.writeFile('src/x.ts', 'changed\n');  // mutate the worktree
await repo.dispose();       // removed with EBUSY retry
```

Builder steps: `commit`, `branch`, `checkout`, `merge`, `tag`, `stash`, `worktree`, `submodule`, `remote` (bare remote on disk), `config`, `hook` (writes an executable hook, Windows-safe), `lock` (creates `index.lock`), `conflict` (two branches touching the same lines), `detach`, `orphan`, `files` (bulk), `binary`, `crlf`, `largeFile`, `exec` (escape hatch; prefer a named step). Every commit gets the next counter date, so OIDs are stable across runs and OSes.

Deterministic OIDs are an asset: golden files and e2e assertions may hard-code them, but prefer `repo.oid('label')`.

`LargeRepoGenerator.generate({ commits: 100_000, branches: 200, files: 20_000, seed })` builds repositories through `git fast-import` and caches them by parameter hash; used by benchmarks and by `GIT_AVERSE_TEST_LARGE` suites.

## 4. Contract tests

A contract suite is the executable specification of a port. It is written once and bound to every implementation.

```ts
// packages/ports/src/git/refs.contract.ts  (shipped with the port's module)
export const refsPortContract = defineContract<RefsPort>('RefsPort', (make) => {
  it('lists local branches with upstream tracking', async () => {
    const { port, repo } = await make('tracked-branch');     // scenario name → fixture recipe
    const refs = await unwrap(port.list(repo.info));
    expect(refs.find((r) => r.name === 'refs/heads/main')?.upstream).toBe('refs/remotes/origin/main');
  });
  it('never returns refs/git-averse/*', async () => { /* ... */ });
});
```

```ts
// packages/git-cli-engine/src/read/refs.contract.test.ts
refsPortContract.bind({ make: (scenario) => makeCliRefsPort(scenario) });   // real git
// packages/testing/src/read-model/refs.contract.test.ts
refsPortContract.bind({ make: (scenario) => makeInMemoryRefsPort(scenario) });   // fake, from the same scenario recipes
```

Scenario recipes (`basic`, `tracked-branch`, `detached`, `bare`, `shallow`, `worktrees`, `submodules`, `sha256`, `unicode-paths`, `crlf`, `conflict`, …) are defined once in `git-fixtures` and reused by every contract. The real-git binding is written first; the fake binding must pass without changing the suite. The composite engine binds the same suites.

## 5. Golden files

```
packages/git-cli-parsers/src/status/__golden__/
  git-2.43.0/
    basic.input            # raw bytes exactly as git wrote them
    basic.expected.json    # parsed records
    unicode-paths.input
    ...
```

- `recordGolden(name, async () => bytesFromGit(...))` writes `.input` when `GOLDEN_RECORD=1`, otherwise reads it; `verifyGolden(name, parsed)` compares with `.expected.json` and prints a readable diff.
- Inputs are produced from fixture scenarios so they can be re-recorded with any git version (`npm run golden:record`). A new git version in the CI matrix adds a folder; differences between versions are reviewed in the PR.
- Every golden input is also fed through `chunkedVariants()` in the parser's property test.
- The stderr corpus (`git-cli-exec/src/errors/__golden__/stderr/*.txt` with `expected.json`) asserts `ErrorCode` per case and that unrelated stderr maps to `GitFailed`.

## 6. Property tests

Arbitraries from `@git-averse/testing/arb`: `arbOid({ format })`, `arbRefFragment`, `arbRefName`, `arbRepoRelativePath` (including LF, TAB, quotes, spaces, non-ASCII and invalid UTF-8 bytes), `arbPorcelainV2Entry`, `arbCommitDag({ maxCommits, octopus, crissCross })`, `arbUnifiedDiff`, `arbHunkSelection(fileDiff)`, `arbChunking(bytes)`, `arbCommandSequence` (model-based undo), `arbWatcherEvents`.

Mandatory properties:

| Area | Property |
|---|---|
| Every streaming parser | `parse(chunked(bytes)) == parse([bytes])` for any chunking |
| Status, for-each-ref, log formats | `parse(render(records)) == records` |
| `GitCommandBuilder` | no revision starts with `-` without `--end-of-options`; pathspecs always follow `--`; env contains only allowlisted keys; a `Secret` never appears in argv |
| `unquoteCPath` | `unquote(cquote(path)) == path` for all byte strings |
| `LaneLayout` | incremental == batch; a commit's lane is stable while its ancestors are unchanged; no two live lanes share a column at the same row; parent edges never cross a row they do not pass; pinned branch stays leftmost |
| `PatchAlgebra` | `git apply --check` accepts every generated patch (integration oracle); `reverse(reverse(p)) == p`; selecting all lines equals the original hunk; line counts match the body |
| `RepoLock` + `SessionCaches` + `RefreshScheduler` | after quiescence, cache contents equal a fresh read; a writer never waits for a snapshot read; a preempted worktree read is re-run |
| `UndoJournal` | random sequences of commands/undo/redo restore `observableState` per the guarantees table; CAS refusal when an external change intervenes |
| Transports | envelope encode/decode round-trip including typed arrays and errors |

Replay a failure with `FC_SEED=<seed> npx vitest run <file>`; the seed is printed in the failure output. Keep `numRuns` at the default (100) in gating tests and raise it in nightly runs through `FC_NUM_RUNS`.

## 7. Unit tests with fakes

`@git-averse/testing` provides:

- `FakeProcessSpawner` — scripted: `.on(['status', ...]).stdout(bytes).exit(0)`; records every spawn (`argv`, `env`, `stdin`); supports chunked stdout and delayed exit.
- `ControllableProcessSpawner` — each spawned process is a handle you drive manually (`emitStdout`, `emitStderr`, `exit`, `expectKilled`), for races and cancellation.
- `FakeClock` — `now()`, `advance(ms)`, timers that fire on `advance`; `timeoutSignal` is built on it.
- `InMemoryFileSystem`, `FakeFileWatcher` (`emit(path)`), `FakeEnv`, `InMemoryDocumentStore`, `RecordingLogger`, `FakeMetrics`.
- `InMemoryReadModel` — data-driven implementation of the read ports (`log`, `refs`, `status`, `diff`, `blob`, `history`, `config`, `graphSource`) built from a `ScenarioData` object or from `RepoFixture.snapshot()`.
- `scriptedPort<T>()` — recording stub for write ports: `expectCall('commit', matcher).returns(ok(oid))`, `.verifyNoUnexpectedCalls()`.
- `eventually(predicate, { timeoutMs = 5000, clock? })` and `interleave(fc, tasks)` built on `fc.scheduler()`.

`@git-averse/application-testing` adds `createTestSession({ readModel, spawner?, clock?, watcher?, store?, engineFactory? })`, the `scenario()` DSL used by command-pipeline and service tests, and the shared real engine of §8.1:

```ts
const s = await scenario().repo('basic').open();
await s.run({ type: 'commit', params: { message: 'x' } });
expect(s.events.ofType('repo.changed').map((e) => e.areas)).toEqual([['head', 'refs', 'index']]);
await s.undo();
expect(await s.state()).toEqual(s.stateBefore);
```

## 8. Integration and end-to-end tests

- Use `RepoFixture`; never the developer's repositories.
- Assert classification and ordering; wait with `eventually`. No sleeps, no latency assertions.
- Cross-platform cases that must exist for modules touching processes or paths: Windows path with drive letter and backslashes, path with spaces and non-ASCII, CRLF content, `EBUSY` on delete, process kill with a child tree, `index.lock` held by another process.
- Chaos: `withExternalGit(repo, async (git) => { ... })` runs commits, checkouts and `gc --prune=now` from a separate process while our session reads; the test asserts no stale cache and no crash.
- E2E flows live in `api/src/__e2e__/` and are parametrised over transports: open → graph.open → graph.rows → write file → `repo.changed` → status.get; commands.run(commit) → journal → undo → state restored.
- Skip, do not fail, when a capability is missing on the runner (`skipUnlessGit('>=2.45')`, `skipUnlessOs('win32')`); the matrix job treats an unexpected skip as a failure.

### 8.1 Shared real engine

There is one git engine for integration tests above the adapters: the production one. `@git-averse/application-testing` composes it, so packages that may not import `git-cli-engine` themselves (`application`, `api-local`, `api`) still test against real git through it. Hand-written test-only git engines are not allowed; extend the shared stack instead.

- `realGitEngineFactory(repo)` builds `GitLocator` → `GitExecutor` (with `ProcessScheduler`, `StderrClassifier`) → `createGitCliReadEngine` + `createGitCliWriteEngine` → `createCompositeEngine`, over `adapter-node`'s `NodeProcessSpawner`, `NodeFileSystem` and `SystemClock`, the way `host-node`'s `createCore` does. The installation's environment is always the fixture's (`repo.env`: temporary HOME, pinned global config, no system config), so git never sees the developer's configuration, credential helpers, keychain, agents or GnuPG home. The result is an `EngineFactory` for `createTestSession({ engineFactory, repo })`; `engine()` returns a standalone engine; `dispose()` closes every engine it made.
- `openLocalStack(builder)` wires a session on that engine with the full command pipeline (`CommandRegistry` with `localHandlers`, `SnapshotStore`, `UndoJournal`, `CommandExecutor`) and `createLocalServices`, plus `run`/`undo`/`redo`, `state()` (observable state without `refs/git-averse/*`), `openAt(path)` for a linked worktree and `dispose()`. `application/src/local` and `api-local` integration tests use it; `realClock` and `visibleState` are exported beside it.

```ts
const s = await openLocalStack(RepoFixture.in(env).commit('a', { files: { 'a.txt': 'a\n' } }));
expectOk(await s.services.branch.create(s.session, { name: 'feature' }));
expectOk(await s.undo());
await s.dispose();
```

Why the boundary allows it: `package-graph.json` lets the test package `application-testing` import `git-cli-exec`, `git-cli-engine` and `adapter-node`. Production code never imports a test package (`not-to-test-packages`), so the edge is test-only by construction, and there is no cycle (none of those packages depends on `application` or on `application-testing`).

What stays on fakes: unit tests (`*.test.ts`) keep `createTestSession({ readModel })`, `InMemoryReadModel`, `FakeGit` and `scriptedPort`; the session watcher integration tests and the `api` e2e flows still serve real repositories through the in-memory read model.

## 9. Benchmarks

Benchmarks live in `*.bench.ts`, run in the `bench` CI job and compare against `bench/baseline.json` with a tolerance band (10% time, 5% memory). Targets tracked: graph open first 2000 rows (< 300 ms with a commit-graph, < 1.5 s without), full 100k layout (< 1.5 s, < 40 MB), 1M rows resident (≤ 150 MB), status on 100k files, spawn cost per OS, event-loop lag p99 during open (< 50 ms), p95 diff latency while 30 auto-fetches run (0.3). Never assert these numbers in unit tests.

## 10. Coverage, mutation and the audit

- Thresholds per package group are in ADR-0003 and configured in each `vitest.config.ts`.
- Stryker runs only on `git-cli-parsers`, `domain/patch`, `domain/graph`, `kernel` and `application/commands`.
- The test auditor's per-wave report lists: coverage per package, mutation score where applicable, quarantined tests, retry rate, slowest suites, and missing cases from the module's plan row.

## 11. Checklist for a new test

- [ ] Right layer and file pattern; placed next to the unit or under `__e2e__`.
- [ ] Uses fakes or fixtures from the test packages, not hand-rolled mocks.
- [ ] Deterministic: no wall clock, no network, no real home directory, seeded randomness.
- [ ] Error path covered (at least one `Err` case).
- [ ] Cancellation covered for anything taking `CallOptions`.
- [ ] Golden input re-recordable; property has a stated invariant in its name.
- [ ] Cleans up (fixture `dispose`, `Release` handles) in `afterEach`/`afterAll`.
