/**
 * @git-averse/git-fixtures — deterministic real-git repositories for integration, contract and
 * end-to-end tests (module M-03). Tests only: it uses `node:child_process` directly.
 *
 * Deviations from and additions to the plan's interface sketch (kept minimal):
 *
 * 1. `Repo.git(args, { expectFail })`: `expectFail: true` returns the result whatever the exit
 *    status (it does not assert failure). Without it a non-zero exit throws `GitFixtureError`.
 * 2. Additive `Repo` members: `objectFormat`, `bare`, `remotes` (remote name to bare directory
 *    created by `remote()`), `gitExecutable` and `nextDate()` (the repository's own counter,
 *    used by `withExternalGit`).
 * 3. Additive builder steps: `init({ bare, objectFormat })` (so scenarios such as `sha256` and
 *    `bare` are plain recipes), `sibling(opts)` (a builder in the same environment, used as the
 *    `from` of `submodule`), `deleteFiles(...paths)` (worktree-only deletion), `shallow(depth)`
 *    (writes `.git/shallow`; no network needed). `merge` also accepts an array of sources
 *    (octopus); `conflict` takes an optional spec. Names and revisions given to steps must not
 *    start with `-` (refused before git is spawned).
 * 4. Builds are deterministic per recipe, not per environment: every build starts its own date
 *    counter, so two builds in one environment give identical OIDs. `IsolatedGitEnv.nextDate()`
 *    is a separate, environment-wide counter for ad-hoc use. Submodules record a placeholder URL
 *    in `.gitmodules` (the real location is in the local config, as after `submodule init`),
 *    otherwise temporary paths would leak into object ids.
 * 5. Bare repositories are staged in a work repository and cloned bare at `build()`, so only
 *    branches and tags survive (no stash, worktrees or hooks).
 * 6. `ScenarioName`, `ScenarioData` and `observableState` are defined here (the plan names but
 *    does not define them). `skipUnlessTool(name)` is included from the module's interface list;
 *    the skip helpers need a running test (`getCurrentTest`) and otherwise throw; predicates
 *    (`gitSatisfies`, `isOs`, `hasTool`) are exported for `describe.skipIf`.
 * 7. `LargeRepoGenerator.generate` returns a writable clone of the cached bare repository;
 *    `generateWithInfo` also reports `cacheHit`.
 * 8. Also exported for consumers: `GitFixtureError` (what fixture git calls throw),
 *    `removeWithRetry` (EBUSY-safe removal for a test's own temporary directories) and
 *    `scenarioNames`. Everything else (date formatting, env assembly, hook scripts, byte
 *    generators, version parsing) is internal.
 */
export {
  RepoFixture,
  type CommitOptions,
  type ConflictSpec,
  type FileContent,
  type RepoFixtureBuilder,
  type RepoFixtureOptions,
} from './builder.js';
export { makeIsolatedGitEnv, type IsolatedGitEnv, type IsolatedGitEnvOptions } from './env.js';
export { withExternalGit } from './external.js';
export { removeWithRetry, type RemoveOptions } from './fs-utils.js';
export { GitFixtureError } from './git-runner.js';
export { LargeRepoGenerator, type LargeRepoOptions, type LargeRepoResult } from './large-repo.js';
export { scenarioNames, scenarios, type ScenarioName } from './scenarios.js';
export {
  gitSatisfies,
  hasTool,
  isOs,
  skipUnlessGit,
  skipUnlessOs,
  skipUnlessTool,
} from './skip.js';
export { observableState } from './state.js';
export type {
  GitCallOptions,
  GitCallResult,
  ObservableState,
  Person,
  Repo,
  ScenarioCommit,
  ScenarioData,
  ScenarioStash,
  ScenarioTag,
  ScenarioTreeEntry,
  ScenarioWorktree,
} from './types.js';
