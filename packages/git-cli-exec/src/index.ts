/**
 * @git-averse/git-cli-exec — everything about invoking git safely (module M-11): locating git,
 * hardened command construction, execution with scheduling, timeouts and cancellation, stderr
 * classification and the `cat-file --batch-command` pool.
 *
 * Deviations from and additions to the plan's interface sketch (implementation-plan.md, M-11),
 * kept minimal:
 *
 * 1. `GitInstallation` additionally carries `env` (the inherited environment already filtered
 *    through the allowlist) and `platform`: `GitCommandBuilder.for(repo, inst)` has no other way
 *    to learn the base environment or the Windows case-insensitivity of variable names.
 * 2. `GitCommand` adds `subcommand`, `repoId`, `cancellable` (`'kill' | 'cooperative' |
 *    'queued-only'`, architecture §12), `interactiveStdin`, `progress`, `extraEnvKeys`,
 *    `gitVersion` and `rejected`. The builder never throws: invalid input is recorded and
 *    `build()` returns a command whose `rejected` error the executor reports as
 *    `Err(InvalidArgument)` without spawning (additive `tryBuild()` returns it directly). The
 *    executor re-validates every command at run time, since `GitCommand` is a plain interface.
 * 3. Additive builder methods: `arg(value)` (positional arguments that are neither revisions nor
 *    pathspecs, e.g. a config key or a worktree path; placed after `--end-of-options`),
 *    `cancellable(mode)` and `interactiveStdin()`. `pathspecs([])` emits a bare `--`. Large
 *    pathspec lists move to stdin (`--pathspec-from-file=- --pathspec-file-nul`) for the
 *    subcommands that support it. `GitSubcommand` includes `<family> <action>` entries
 *    (`'stash push'`, `'worktree add'`, ...).
 * 4. `--end-of-options` is emitted only for subcommands that understand it; git 2.43's
 *    `archive`, `blame`, `check-attr`, `check-ref-format`, `checkout`, `reset`, `restore`,
 *    `stash push`, `update-index`, `var` and the `submodule` family reject or misread it
 *    (verified against real git). For those, positional values starting with `-` are refused
 *    instead (revisions and ref names can never start with `-`). Short aliases of the refused
 *    program-running options are refused per subcommand (`clone -c`/`-u`, `rebase -x`), and
 *    `submodule foreach` is not an allowed subcommand.
 * 5. Secret detection at run time uses the kernel's `redact()`: a value is refused when
 *    redaction would change it, i.e. it contains a registered `Secret` *or* a credential
 *    pattern (URL userinfo, `Authorization:` header, credential query parameter). Extra env
 *    values are checked; inherited ones (e.g. a proxy URL with credentials) are the user's own.
 * 6. `GitExecutor` implements the additive `GitRunner` interface (`run`, `stream`), which the
 *    decorators `TimingGitExecutor` / `LoggingGitExecutor` and `CatFileBatchPool` accept, so a
 *    decorated executor can be passed anywhere. `run` takes `RunOptions` (`maxStdoutBytes`);
 *    `stream` additionally returns `stdin` (for `interactiveStdin()` commands). Deps take
 *    optional `indexLockRetryDelayMs` and `exitGraceMs`. A read-only command failing with
 *    `IndexLocked` is retried once.
 * 7. `ProcessScheduler.acquire` rejects with the kernel's `AbortedError` (carrying `Cancelled`
 *    or `Timeout`) when aborted while queued — the signature returns `Promise<Release>`, not a
 *    `Result`; `GitExecutor` converts it back to `Err`. Options add `agingMs` and `classMax`.
 * 8. `CatFileBatchPool` takes a `GitRunner`, and its options add the required `installation`
 *    and `clock` (needed to build commands and to schedule idle kills) and `maxBodyBytes`;
 *    `read` takes `ObjectReadOptions` (`maxBytes`); additive `stats`.
 * 9. `StderrClassifier.classify` takes an optional fifth argument, the stdout tail: porcelain
 *    commands report some failures there (`nothing to commit`, merge `CONFLICT` lines). Matchers
 *    that read stdout are restricted to the relevant subcommands.
 * 10. `RepoCapabilities` (not defined by the plan) is `{ objectFormat, hasCommitGraph,
 *    changedPathsBloom, refFormat, isShallow }`. Bloom detection reads the commit-graph header
 *    through `FileSystemPort.readFile`, which has no partial read; files above 64 MiB are
 *    reported as `changedPathsBloom: false`.
 * 11. Additive exports: `parseGitVersion`, `capabilitiesFor`, `minimumGitVersion`,
 *    `filterInheritedEnv`, `isGitSubcommand`, `isAllowedConfigKey`, `allowedConfigKeys`,
 *    `gitSubcommands`, `defaultStderrMatchers`, `validateCommand`, `wellKnownGitPaths`,
 *    `commitGraphChunkIds`, `priorities` and the option/result types named in signatures.
 * 12. Environment allowlist per the ADR-0002 amendment of 2026-10-21 (Round 1 issue #4): the
 *    inherited allowlist adds signing (`GNUPGHOME`), SSH (`GIT_SSH`, `GIT_SSH_COMMAND`,
 *    `GIT_SSH_VARIANT`, `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE`), `GIT_ASKPASS`, display/keyring
 *    (`DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`)
 *    and TLS trust (`GIT_SSL_CAINFO`, `GIT_SSL_CAPATH`, `SSL_CERT_FILE`, `SSL_CERT_DIR`)
 *    variables. `GIT_TRACE*` is inherited only with the additive opt-in
 *    `GitLocatorDeps.envPolicy = { inheritTrace: true }`, which pins `GIT_TRACE_REDACT=1`; the
 *    installation records it (`GitInstallation.envPolicy`) and commands carry `inheritTrace`.
 *
 * Test notes:
 *
 * - Integration tests use a test-only `RealProcessSpawner` (src/__fixtures__/real-spawner.ts)
 *   because packages/tooling/package-graph.json does not let git-cli-exec tests import
 *   `@git-averse/adapter-node`; it mirrors `NodeProcessSpawner` (no shell, process-group kill).
 * - With `GIT_OPTIONAL_LOCKS=0`, git 2.43's `status` succeeds while `index.lock` is held, so the
 *   "IndexLocked after one retry" case is exercised with a read that does need the lock
 *   (`update-index --refresh`); the optional-lock `status` is asserted to succeed.
 * - Mutation testing of `command/` and `errors/` uses src/__fixtures__/vitest.mutation.config.ts
 *   (the package is outside the root stryker.config.json scope).
 */
export { GitCommandBuilder, defaultGitTimeoutMs } from './command/builder.js';
export {
  validateCommand,
  type CancelMode,
  type GitCommand,
  type NonSecret,
} from './command/git-command.js';
export {
  gitSubcommands,
  isGitSubcommand,
  type GitSubcommand,
  type GitSubcommandRoot,
} from './command/subcommands.js';
export {
  allowedConfigKeys,
  isAllowedConfigKey,
  type AllowedConfigKey,
} from './command/config-keys.js';
export {
  filterInheritedEnv,
  inheritedEnvAllowlist,
  traceEnv,
  type EnvPolicy,
} from './command/env.js';
export {
  StderrClassifier,
  defaultStderrMatchers,
  type StderrInput,
  type StderrMatcher,
} from './errors/stderr-classifier.js';
export {
  ProcessScheduler,
  defaultMaxConcurrent,
  priorities,
  type ProcessSchedulerOptions,
  type SchedulerKey,
  type SchedulerStats,
} from './exec/scheduler.js';
export {
  GitExecutor,
  type GitExecutorDeps,
  type GitOutput,
  type GitOutputMeta,
  type GitRunner,
  type GitStdin,
  type GitStream,
  type RunOptions,
} from './exec/executor.js';
export { LoggingGitExecutor, TimingGitExecutor } from './exec/decorators.js';
export {
  GitLocator,
  commitGraphChunkIds,
  wellKnownGitPaths,
  type GitLocatorDeps,
} from './locate/git-locator.js';
export {
  capabilitiesFor,
  minimumGitVersion,
  parseGitVersion,
  type GitInstallation,
  type RepoCapabilities,
} from './locate/installation.js';
export {
  CatFileBatchPool,
  type CatFileBatchPoolOptions,
  type CatFilePoolStats,
  type ObjectContent,
  type ObjectInfo,
  type ObjectReadOptions,
} from './pool/cat-file-pool.js';
