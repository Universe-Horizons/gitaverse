/**
 * @git-averse/application-testing (module M-16): `createTestSession`, the `scenario()` DSL and
 * journal fixtures for tests of the application layer. Never imported by production code.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-16), kept minimal:
 *
 * 1. The command pipeline (M-18) does not exist yet, so `CommandSpec`/`CommandResult` are
 *    structural placeholders (`{ type, params }` and `object`) and `run/undo/redo` delegate to a
 *    `CommandRunner` bound with `scenario().withCommands(...)` / `createTestSession({ commands })`;
 *    without one they answer `Err(Unsupported)`. M-18 supplies the runner; no change is needed here.
 * 2. `TestSession` adds `spawner`, `fs`, `logger`, `metrics`, `registry`, `readModel`, `repo`,
 *    `commands` and `state()`. `ScenarioBuilder` adds `withCommands` and `configure`.
 *    `TestSessionOptions` adds `engineFactory`, `fs`, `commands` and `onDispose`.
 * 3. `createTestSession` rejects on setup defects (no way to locate the repository, discovery
 *    failure): it is a test helper, not a public boundary.
 * 4. The session is built by a real `RepositoryRegistry` (the brand of `RepositorySession` is
 *    private to the application package) and completed with the extra properties; `dispose()` also
 *    disposes the registry.
 * 5. `journalFixtures` follows a schema defined here (`journalSchemaVersion`, `parseJournalLines`)
 *    because `UndoJournal`'s own schema is M-18's; M-18 should keep them in step.
 * 6. `withFakes()` still builds a real fixture repository (real git) and serves its snapshot from
 *    an `InMemoryReadModel` (`readModelOfRepo`: snapshot plus the file contents of every commit);
 *    `state()` is then derived from the model, not from git. `scenario().repo()` accepts
 *    anything with `build(): Promise<Repo>` (a `RepoFixtureBuilder` fits).
 */
export { createTestSession, type TestSession, type TestSessionOptions } from './test-session.js';
export {
  scenario,
  type RepoSource,
  type ScenarioBuilder,
  type ScenarioHelpers,
  type ScenarioSessionOptions,
} from './scenario.js';
export { readModelOfRepo, maxCommitsWithBlobs } from './repo-model.js';
export {
  noCommandRunner,
  type CommandResult,
  type CommandRunner,
  type CommandSpec,
} from './commands.js';
export { RecordedEvents, type RecordedCall, type RecordedEvent } from './recorder.js';
export {
  journalFixtures,
  journalSchemaVersion,
  parseJournalLines,
  type JournalLine,
} from './journal-fixtures.js';
export { observableStateOfScenario } from './model-state.js';
export { nodeFileSystem } from './node-fs.js';
export {
  realGitEngineFactory,
  type GitEnvSource,
  type RealGitEngineFactory,
  type RealGitEngineOptions,
} from './git-engine.js';
export {
  realRemoteEngine,
  type RealRemoteEngine,
  type RealRemoteEngineOptions,
} from './remote-engine.js';
export {
  openLocalStack,
  realClock,
  visibleState,
  type LocalStack,
  type RepoBuilder,
} from './local-stack.js';
export { realBlame, realRewriteEngine, type RealRewriteEngineOptions } from './rewrite-engine.js';
