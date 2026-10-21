/**
 * git-cli-engine/read (module M-13): the read ports implemented over the git CLI, composed from
 * `GitExecutor`, `CatFileBatchPool` and the parsers of `@git-averse/git-cli-parsers`.
 *
 * Public API: {@link createGitCliReadEngine} and its dependency/result types. The port adapters
 * (`DiscoveryCli`, `GraphSourceCli`, `CommitLogCli`, `RefsCli`, `StatusCli`, `DiffCli`,
 * `BlobCli`, `FileHistoryCli`, `ConfigCli`) are internal.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-13), kept
 * minimal:
 *
 * 1. `deps.executor` is typed `GitRunner` (the interface `GitExecutor` implements) so decorated
 *    executors (`TimingGitExecutor`, `LoggingGitExecutor`) can be passed; any `GitExecutor` is
 *    accepted unchanged. Additive optional `deps.graphBatchSize`.
 * 2. `deps.pool(repo)` is called at most once per worktree (repository id plus git directory,
 *    because the pool resolves `HEAD` in its own working directory and linked worktrees have
 *    their own `HEAD`); the engine owns those pools and `dispose()` stops them.
 * 3. Commit details (`log.commit`/`commits`) use one `git log --no-walk=unsorted --stdin`
 *    (the `show -s` form, any number of ids, no argv limit); the pool only identifies the first
 *    missing id. Search uses `git log` rather than `rev-list` (the parsers read `log` records);
 *    `containingRefs` uses `for-each-ref --contains` (full ref names) rather than
 *    `branch --contains`. Text matched in author/committer fields and `shaPrefix` are applied
 *    client-side (git cannot OR a header pattern with the message), with limit/skip then
 *    applied client-side too. Patterns are extended regular expressions; fixed text is
 *    escaped.
 * 4. Combined diffs: the parsers reject `--cc` output, so `DiffSpec { kind: 'commit', parent:
 *    'all' }` runs one diff per parent and keeps the files that differ from every parent (hunks
 *    against the first parent); `combinedSummary(oids)` is the union of each commit's
 *    first-parent changes, sorted by path (the in-memory model's semantics). The worktree diff
 *    uses `-2` so unmerged paths are two-sided patches against "ours".
 * 5. The read contract suites are authored in this directory (`contracts/*.contract.ts`,
 *    port-generic: they only use `@git-averse/ports`, `domain`, `kernel`, `testing` and vitest)
 *    instead of `ports/src/contracts/`, because this module may only edit its own directory;
 *    the lead can move them verbatim.
 * 6. `ConfigPort.list` drops entries of scope `command` (the engine's own pinned `-c` options);
 *    `list(null)` reads `--system` and `--global` separately. Credential-like keys
 *    (`*password`, `*token`, `*secret`, `credential.*.helper|username`) are refused by
 *    `set`/`unset`. A locked config file is reported as `Io` (the port contract).
 * 7. `RefsPort.enrich` leaves `aheadBehindHead` absent while HEAD is unborn (nothing to compare
 *    with); refs that do not peel to a commit have none either.
 */
export {
  createGitCliReadEngine,
  type GitCliReadEngine,
  type GitCliReadEngineDeps,
} from './engine.js';
