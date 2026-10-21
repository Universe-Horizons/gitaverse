/**
 * @git-averse/testing — test doubles, contract harness, arbitraries and golden helpers
 * (module M-09). Used by unit, property, golden and contract tests; never by production code.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-09):
 *
 * 1. `defineContract<P, S = ContractSubject<P>>`: the subject is `{ port, info, repo, env?,
 *    dispose? }`. `info: RepositoryInfo` is added because every port method needs one and
 *    neither a git-fixtures `Repo` nor `ScenarioData` is one; `repo` is typed `unknown` by default
 *    (this package may not import git-fixtures) and suites narrow it through `S`. Scenario
 *    names are `ContractScenarioName`, a copy of git-fixtures' `ScenarioName` kept equal by a
 *    type test. `bind` also takes an optional `label`. Subjects are disposed when their test
 *    finishes.
 * 2. `ScenarioData` adds optional `index`, `worktreeFiles` and `modes` so worktree/index diffs
 *    have content; `blobs` is keyed `"<commitOid>:<path>"`. Additive: `scenarioBuilder()` (a
 *    Builder computing real git object ids) and `scenarioFromSnapshot()` (git-fixtures
 *    `RepoFixture.snapshot()` → `ScenarioData`, structurally typed).
 * 3. `InMemoryReadModel` adds `failNext(method, error)`, `calls`, `callCount(method)` and
 *    `data`, plus a third constructor argument `{ batchSize }`; `discovery.init` is
 *    `Unsupported`. Simplifications are listed on the class.
 * 4. `scriptedPort<T>(name, { clock? })`: `expectCall(...)` returns an `Expectation` with
 *    `returns`/`delays`/`throws`/`times`/`persist`; unexpected calls resolve with
 *    `Err(Internal)` (they do not throw) and fail `verifyNoUnexpectedCalls()`; additive
 *    `callsTo(method)` and `verifyAllExpectationsMet()`. Every stubbed method returns a promise
 *    (all write ports are async).
 * 5. `FakeProcessSpawner`: `ArgvMatcher` is a token array matched as a contiguous run of
 *    `args`, an `ArgvMatcherSpec`, or a predicate. Responses are used once by default
 *    (`times(n)`, `persist()`); the first registered unused match wins. Additive response
 *    methods `signal`, `hang`, `awaitStdinClose`, `spawnError`; constructor `{ clock? }`.
 * 6. `ControllableProcess` adds `pid`, `endOutput()`, `exitWithSignal()`, `killMode`,
 *    `stdinClosed`, `exited` and `handle`; the spawner adds `running`, `failNextSpawn()` and an
 *    `{ exitOnKill }` option.
 * 7. Fakes add `failNext(...)` where the port can fail (`InMemoryFileSystem`,
 *    `FakeFileWatcher`, `InMemoryDocumentStore`, `InMemoryReadModel`) and assertion helpers
 *    (`peek`, `list`, `watches`, `writes`, `messages`, `counterValue`, ...). `FakeClock` adds
 *    `runNext`, `reset`, `elapsed`, `firedTimers`, `nextTimerAt` and constructor start times.
 * 8. `arb.*` entries that take options are functions (`arb.unifiedDiff()`, `arb.commitDag()`,
 *    `arb.statusV2Output()`, ...); `arb.refName` and the other option-free ones are arbitraries.
 *    Generators return values with their expectations (`statusV2Output` → `{ bytes,
 *    expected, records }`, `forEachRefOutput` → `{ bytes, refs, spec }`, `unifiedDiff` →
 *    `{ text, file }`); `repoRelativePath({ allowInvalidUtf8: true })` yields raw bytes.
 *    `arb.hunkSelection` yields domain's `HunkSelection` (for `PatchAlgebra`); `ModelCommand`
 *    is defined here. Additive:
 *    `cquotePath`, `renderPorcelainV2Entry`, `renderForEachRef`, `dagToCommits`.
 * 9. `interleave(scheduler, tasks)` takes the `fc.Scheduler` instance (from `fc.scheduler()`).
 *    `recordGolden`/`verifyGolden` take optional `{ dir, gitVersion }`; `verifyGolden`
 *    normalises values with `toGoldenJson`. `eventually` adds `intervalMs` and `message`.
 */
export {
  FakeProcessSpawner,
  type FakeProcessSpawnerOptions,
  type RecordedSpawn,
  type ScriptedResponse,
} from './process/fake-process-spawner.js';
export type { ArgvMatcher, ArgvMatcherSpec, ArgvToken } from './process/argv-matcher.js';
export {
  ControllableProcessSpawner,
  type ControllableProcess,
  type ControllableProcessSpawnerOptions,
} from './process/controllable-process-spawner.js';
export { FAKE_CLOCK_EPOCH_MS, FakeClock, type FakeClockOptions } from './clock/fake-clock.js';
export {
  InMemoryFileSystem,
  type FileSystemOp,
  type InMemoryFileSystemOptions,
} from './fs/in-memory-file-system.js';
export {
  FakeFileWatcher,
  type FakeFileWatcherOptions,
  type FakeWatch,
} from './watcher/fake-file-watcher.js';
export { FakeEnv, type FakeEnvOptions } from './env/fake-env.js';
export { InMemoryDocumentStore, type DocumentStoreOp } from './store/in-memory-document-store.js';
export {
  FakeHttpClient,
  type FakeHttpResponse,
  type HttpMatcher,
  type HttpRouteAnswer,
} from './http/fake-http-client.js';
export { RecordingLogger, type RecordingLoggerOptions } from './observability/recording-logger.js';
export { FakeMetrics } from './observability/fake-metrics.js';
export { blobKey, type ScenarioData } from './read-model/scenario-data.js';
export {
  InMemoryReadModel,
  defaultCapabilities,
  type InMemoryReadModelOptions,
  type ReadModelMethod,
} from './read-model/in-memory-read-model.js';
export {
  scenarioBuilder,
  type ScenarioBuilder,
  type ScenarioBuilderOptions,
  type ScenarioCommitOptions,
  type ScenarioFileContent,
} from './read-model/scenario-builder.js';
export {
  scenarioFromSnapshot,
  type FixtureSnapshot,
  type FromSnapshotOptions,
  type SnapshotLocation,
} from './read-model/from-snapshot.js';
export {
  scriptedPort,
  type ArgsMatcher,
  type Expectation,
  type MethodKeys,
  type ScriptedCall,
  type ScriptedControls,
  type ScriptedPort,
  type ScriptedPortOptions,
} from './scripted/scripted-port.js';
export {
  defineContract,
  type Contract,
  type ContractBindOptions,
  type ContractMake,
  type ContractSubject,
} from './contract/define-contract.js';
export { contractScenarioNames, type ContractScenarioName } from './contract/scenario-names.js';
export {
  goldenPaths,
  isRecordingGolden,
  recordGolden,
  toGoldenJson,
  verifyGolden,
  type GoldenOptions,
} from './golden/golden.js';
export { DEFAULT_CHUNK_SEED, chunkedVariants } from './golden/chunked-variants.js';
export { eventually, type EventuallyOptions } from './async/eventually.js';
export { interleave } from './async/interleave.js';
export { arb } from './arb/index.js';
