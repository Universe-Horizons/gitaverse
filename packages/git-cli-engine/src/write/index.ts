/**
 * Write engine (module M-14): the git CLI implementation of the write ports and
 * `MaintenancePort` (architecture.md §5, implementation-plan.md M-14).
 *
 * Notes and deviations from the plan's interface sketch, kept minimal:
 *
 * 1. `PoolRegistry` is not defined by any dependency, so it is defined here:
 *    `{ disposeFor(repo): Promise<void> }` (never rejects). `deps.executor` is typed as
 *    git-cli-exec's `GitRunner` (implemented by `GitExecutor` and its decorators) rather than the
 *    concrete class, so a `LoggingGitExecutor`/`TimingGitExecutor` can be passed.
 * 2. The write contract suites (`*.contract.ts`) live in `write/contracts/` rather than
 *    `ports/src/contracts/`: this module may only edit its own directory. They depend only on
 *    `@git-averse/ports`, `@git-averse/testing` and `@git-averse/git-fixtures`, so the lead can
 *    move them unchanged. Their real-git binding is `write-engine.contract.int.test.ts`.
 * 3. Error refinement: besides the shared `StderrClassifier`, each port maps the git messages
 *    the classifier leaves as `GitFailed` (e.g. `reset --keep` → `WouldOverwrite`, dirty
 *    `worktree remove` → `UnstagedChanges`, revert conflicts → `Conflict`). `git commit` prints
 *    nothing of its own when a hook refuses, so a commit failure that git leaves unexplained
 *    while a `pre-commit`/`prepare-commit-msg`/`commit-msg` hook is enabled becomes
 *    `HookRejected` with `details.hookOutput` and `details.hooks`. A signing failure
 *    (classified `PreconditionFailed`/`signingFailed`) becomes `AuthFailed` as the port says.
 * 4. `HooksPort.setEnabled` renames only: `FileSystemPort` cannot change permission bits, so a
 *    hook whose file is not executable stays reported as disabled after enabling.
 * 5. `StashPort.create(repo, paths)` with paths has no git porcelain equivalent (`stash create`
 *    takes no pathspec); it builds git's stash commit shape with a temporary index under the
 *    git directory (removed afterwards). `rename` honours cancellation only before its first
 *    `drop`; once started it completes, restoring entries on failure.
 * 6. `MaintenancePort.hasCommitGraph` reads the (tip) commit-graph file whole to find Bloom
 *    chunks (`FileSystemPort` has no partial read); files above 256 MiB report
 *    `changedPaths: false`.
 * 7. Workarounds for git-cli-exec's always-on `--literal-pathspecs` (reported upstream): a
 *    `stash push --include-untracked` or `--keep-index` without paths hands `:/` to its helper
 *    commands, which then fails (`--keep-index`) or silently keeps the stashed untracked files
 *    (`-u`). Those two pushes pass the equivalent magic pathspec `:(top)*`, which keeps the
 *    builder in magic mode; plain and `--staged` pushes take git's native path. `git stash`
 *    also fails without any message while `index.lock` exists; that case is `IndexLocked`.
 * 8. F-028 (init) is implemented by `RepositoryDiscoveryPort.init` (read engine, M-13): the
 *    `WriteEngine` projection has no init port.
 */
export { createGitCliWriteEngine } from './engine.js';
export type { GitCliWriteEngineDeps, PoolRegistry } from './internal/context.js';
