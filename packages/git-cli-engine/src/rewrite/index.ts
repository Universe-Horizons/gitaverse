/**
 * Rewrite engine (module M-29): the git CLI implementation of `MergePort` (ff / no-ff / squash,
 * `merge-tree --write-tree` preview), `RebasePort` (onto, range, `--rebase-merges`, `--root`,
 * autostash, interactive through `SequenceEditorBridge` / `EditorBridge`), `CherryPickPort`,
 * `SequencerPort` (continue / skip / abort), `ConflictPort` (`ls-files -u -z`, stages through
 * the cat-file pool, take ours/theirs, mark resolved) and external merge tool launch
 * (architecture.md §5, implementation-plan.md M-29).
 *
 * Notes and deviations from the plan's interface sketch, kept minimal:
 *
 * 1. The port interfaces are defined here (`types.ts`), not in `@git-averse/ports`, because this
 *    module may only edit its own directory. They use only domain and kernel types; the lead
 *    can move them to `ports/src/git/` and add `merge?`, `rebase?`, `cherryPick?`, `sequencer?`,
 *    `conflicts?` (and `mergeTool?`) to `GitEngine` without changing them.
 * 2. Outcomes instead of errors: a command that stops part-way (conflicts, `edit`, `break`,
 *    failed `exec`, an emptied pick, a `pre-merge-commit` hook refusal) returns Ok with
 *    `{ status: 'stopped', reason, operation, conflicts, head }`; `RevertPort` (M-14) still
 *    returns Err(`Conflict`). Refusals that change nothing stay errors. The state is read after
 *    git exits, without the caller's signal. When git rejects a rendered todo it keeps the
 *    rebase open for `--edit-todo`; the engine aborts that rebase and returns `InvalidArgument`.
 *    A merge message cannot go through stdin (`git merge -F -` reads a file named `-` in git
 *    2.43): it is written to a temporary file under `<gitDir>/git-averse/` (removed afterwards)
 *    and passed with `--cleanup=whitespace`, so it never appears in argv.
 * 3. Option shapes the sketch leaves open: `MergeOptions` adds `allowUnrelatedHistories` and
 *    `noVerify`; `RebaseStartOptions.range` is `{ from, to? }` (replays `from..to` onto
 *    `onto ?? upstream`; `to` is a full `refs/heads/` name, passed to git as its short name)
 *    and adds `updateRefs`; `CherryPickPort.pick(repo, { oids, mainline?, noCommit?,
 *    recordOrigin?, allowEmpty?, keepRedundant? })`; `MergePort.preview` takes `base: Revspec |
 *    null` (`--merge-base` needs git 2.40, else `Unsupported`). `SequencerPort` adds `state()`
 *    (operation, conflicts, stopped-at commit, remaining todo count) for the banner and for
 *    rebases interrupted by a killed process.
 * 4. `ConflictPort.takeSide` also resolves the paths (index stage 0 from the chosen side via
 *    `update-index --index-info`, worktree from the index, deletions removed): a deleted side
 *    cannot be expressed in the worktree alone. Submodule checkouts are not touched.
 * 5. External merge tools: `git mergetool` is deliberately absent from the git-cli-exec
 *    subcommand allowlist (it runs configured shell strings), so `MergeToolPort.launch` (exposed
 *    as `engine.mergeTool`) writes the stages itself and runs a `MergeToolCommand` (executable +
 *    argument template with `$BASE $LOCAL $REMOTE $MERGED`, no shell) through the optional
 *    `deps.spawner` with the installation's filtered environment. Reading `merge.tool` and the
 *    presets belongs to M-43 (`EditorDetector`).
 * 6. Editor bridges: no editor ever opens. `GIT_EDITOR`/`GIT_SEQUENCE_EDITOR` are explicit
 *    extras (`:` when nothing must be supplied). For an interactive rebase, a generated POSIX sh
 *    script under `<gitDir>/git-averse/rebase-bridge/` copies the rendered todo and supplies
 *    `reword`/squash/`merge -c` messages keyed by the commit on the last line of
 *    `rebase-merge/done`, so later `--continue` calls (other processes) still get them; the
 *    files are removed when the rebase ends or aborts. Messages are protected from git's
 *    comment stripping by choosing a `core.commentChar` that starts none of their lines (the
 *    choice is stored with the bridge and passed again on continue).
 * 7. Deps: `createGitCliRewriteEngine({ installation, executor, fs, clock, logger, pool,
 *    spawner? })`; `pool(repo)` creates a `CatFileBatchPool` (as in the read engine), owned and
 *    disposed by `engine.dispose()`.
 * 8. Long-running commands (merge, rebase, cherry-pick, continue/skip/abort) have no execution
 *    timeout (hooks and `exec` items may run long); like every write they are cancellable only
 *    while queued. A process killed mid-way leaves git's state files, which `state()`,
 *    `continue()` and `abort()` read like any other in-progress operation.
 * 9. Shared helpers are imported from `../write/internal/context.js` (M-14) rather than
 *    duplicated; the test-only real OS ports come from `../write/__fixtures__/real-os.js` and the
 *    scripted pool from `../read/__fixtures__/scripted-pool.js`.
 */
export { createGitCliRewriteEngine } from './engine.js';
export type { GitCliRewriteEngineDeps } from './internal/context.js';
export { EditorBridge, SequenceEditorBridge, type BridgeSession } from './bridge.js';
export { renderTodo as renderRebaseTodo, type RenderedTodo as RenderedRebaseTodo } from './todo.js';
export {
  parseMergeTree as parseMergeTreeOutput,
  parseUnmerged as parseUnmergedEntries,
  type MergeTreeOutput,
} from './parse.js';
export type {
  CherryPickOptions,
  CherryPickPort,
  ConflictEntry,
  ConflictEntryType,
  ConflictPort,
  ConflictSide,
  ConflictStages,
  MergeMessage,
  MergeOptions,
  MergeOutcome,
  MergePort,
  MergePreview,
  MergeToolCommand,
  MergeToolPort,
  MergeToolResult,
  RebaseCommitAction,
  RebasePort,
  RebaseStartOptions,
  RebaseTodo,
  RebaseTodoItem,
  RewriteEngine,
  SequenceOutcome,
  SequencerPort,
  SequencerState,
  StageContent,
  StageInfo,
  StageReadOptions,
  StopReason,
  StoppedOutcome,
} from './types.js';
