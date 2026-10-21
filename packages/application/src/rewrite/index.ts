/**
 * Rewrite services (module M-31, features F-069, F-085 to F-093, F-095, F-096, F-098 to F-100):
 * `MergeService` (merge, fast-forward, merge preview), `SquashMergeService`, `RebaseService`
 * with the `RebasePlan` builder (pick/reword/edit/squash/fixup/drop/exec/break, reorder,
 * `--rebase-merges` items, CLI-compatible todo; reword and drop from the graph),
 * `CherryPickService` (single, multi, and multi through a plan), `ConflictService` (list with
 * branch-named sides, stages, conflict model, resolve, mark resolved, merge tool),
 * `OperationStateService` (in-progress banner data, watch, continue/skip/abort),
 * `ConflictPreventionService` (`merge-tree` checks after fetches), `GitflowService`, the undo
 * extension (`RewriteUndoService` and the handlers' undo/redo) and the command handlers.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-31), kept minimal:
 *
 * 1. Rewrite ports. `@git-averse/ports` has no rewrite ports yet and `application` may not import
 *    `@git-averse/git-cli-engine`, where M-29 declares them. `ports.ts` declares the same shapes
 *    structurally (an M-29 `RewriteEngine` is a {@link RewritePorts}). Handlers and services
 *    take a {@link RewritePortsSource} (one engine, or a function of the session); without one
 *    they read `engine.merge`, `engine.rebase`, ... from the session's engine, the 0.4 members
 *    `GitEngine` announces. Until the lead adds those members (and `createCompositeEngine`
 *    passes them through), hosts pass the M-29 engine as `ports`.
 * 2. Command kinds. The pipeline's `CommandKind` is a closed list of the Round 1 kinds, so the
 *    rewrite kinds are `rewriteCommandKinds` with their own parameter and result maps
 *    (`RewriteCommandParams`, `RewriteCommandResults`) and `RewriteHandler<K>`, like M-20's
 *    local kinds. The registry keys handlers by string, so they register and run unchanged; the
 *    services cast their specs to `CommandSpec` (commented at the cast). The lead should append
 *    `rewriteCommandKinds` to `commandKinds` and add their rows to `undoGuarantees`.
 * 3. `rewriteHandlers` is the constant of the sketch (ports from the session's engine, no file
 *    system, so `conflict.resolve` answers `Unsupported`); `createRewriteHandlers({ ports, fs,
 *    published })` is what hosts register. `createRewriteServices` wires every service.
 * 4. `RebasePlan` is immutable with `entries`, `toTodo()` and `static fromTodo(text, o?)` as
 *    sketched, plus `range` and `original` (a plan made by `RebaseService.plan` remembers what
 *    it rebases and whether it is unchanged, `isPlain`), `of`, `fromCommits`, `validate` (the
 *    same rules as M-29's todo renderer) and editing methods (`move`, `setAction`, `reword`,
 *    `squash`, `fixup`, `drop`, `edit`, `insert`, `remove`) returning `Result<RebasePlan>`.
 *    `fromTodo` reads git's syntax (short commands, `fixup -C/-c`, `merge -C/-c`, `noop`,
 *    comments, CRLF); abbreviated ids need `o.expand`. Replacement messages, which a git todo
 *    cannot hold, are written as `# git-averse message: <JSON>` comments after their item (git
 *    ignores them), so `fromTodo(plan.toTodo())` round-trips; a bare `fixup -c` (edit in an
 *    editor) has no equivalent and reads as `fixup`.
 * 5. `RebaseService.run(session, plan, o?)` takes the range from `plan.range` or `o.range`
 *    (`RebaseRange`: `upstream`, `onto`, `from`, `to`, `root`). `ConflictService.resolve(session,
 *    path, resolution)` takes `ConflictResolution` (`ours`, `theirs`, `file` = a fully resolved
 *    M-30 `ConflictFile`, `text`, `delete`). Additive: `MergeService.analyze` (merge preview),
 *    `ConflictService.parse` / `stages` / `takeSide` / `launchTool`, continue/skip/abort on the
 *    services, `SquashMergeService.suggestedMessage`, `GitflowService.branches/defaults`.
 * 6. Undo extension (see `internal/undo.ts`): merge, rebase, cherry-pick and fast-forward undo
 *    with compare-and-swap on HEAD and the moved refs, then `reset --keep` (work in progress is
 *    kept); a stopped operation that was continued later is undone when there is evidence it is
 *    that conclusion (`ORIG_HEAD` for a rebase, the merge's first parent, the pick count);
 *    squash merges and `noCommit` cherry-picks put the index and the touched files back.
 *    `RewriteUndoService` aborts an operation in progress first (the pipeline refuses undo
 *    during one). Continue/skip/abort and the conflict commands are not journaled (the unmerged
 *    index cannot be snapshotted; abort is the undo of a stopped operation). A stopped
 *    operation cannot be redone (run it again).
 * 7. `gitflow.finish` is all-or-nothing: on conflicts or a failed step every ref and HEAD go back
 *    and `Conflict` (with the step and paths) is returned, instead of leaving a half-finished
 *    flow to continue by hand.
 * 8. Exported names are prefixed or specific (`RewriteOutcome`, `RewritePorts`,
 *    `ConflictTakeSide`, `PreventionReport`, ...) so the package barrel stays free of clashes
 *    (domain's `ConflictSide` is the M-30 side of a region).
 * 9. Integration tests need the real M-29 engine, which `application-testing` does not compose
 *    yet; `__fixtures__/rewrite-stack.ts` loads it at run time (see there) on top of
 *    `openLocalStack`. Moving that function into `application-testing` removes the workaround.
 * 10. Merge, rebase, cherry-pick, fast-forward and squash merge do not list `index` in
 *    `touches`: with it the pipeline captures the index in the snapshot and then records the
 *    index tree after the command (`write-tree`), which fails when the command stopped on
 *    unmerged paths, so nothing would be journaled and a stopped operation could not be undone.
 *    The handlers record the index tree before the command themselves (`indexBefore`) and
 *    request the `index` refresh separately. The lead may instead let the pipeline record no
 *    index tree when the index is unmerged after the command.
 */
export {
  rewriteCommandKinds,
  type AbortResult,
  type CherryPickParams,
  type CherryPickResult,
  type ConflictSummary,
  type FastForwardMode,
  type FastForwardParams,
  type GitflowConfig,
  type GitflowFinishParams,
  type GitflowFinishResult,
  type GitflowInitParams,
  type GitflowInitResult,
  type GitflowKind,
  type GitflowStartParams,
  type GitflowStartResult,
  type RewriteHead,
  type MarkResolvedParams,
  type MergeParams,
  type PlanEntry,
  type RebaseParams,
  type RebaseRange,
  type RewriteRefChange,
  type ResolveParams,
  type ResolvedContent,
  type ResolvedResult,
  type RewriteCommandKind,
  type RewriteCommandParams,
  type RewriteCommandResults,
  type RewriteHandler,
  type RewriteOutcome,
  type RewriteStatus,
  type SequenceResult,
  type SequencerParams,
  type SquashMergeParams,
  type TakeSideParams,
} from './types.js';
export {
  enginePortsSource,
  rewritePortsOf,
  type CherryPickOptions,
  type CherryPickPort,
  type ConflictEntry,
  type ConflictEntryType,
  type ConflictPort,
  type ConflictStages,
  type ConflictTakeSide,
  type MergeMessage,
  type MergeOptions,
  type MergeOutcome,
  type MergePort,
  type MergePreview,
  type MergeToolCommand,
  type MergeToolPort,
  type MergeToolResult,
  type RebaseCommitAction,
  type RebasePort,
  type RebaseStartOptions,
  type RebaseTodoItem,
  type RewritePorts,
  type RewritePortsSource,
  type SequenceOutcome,
  type SequencerPort,
  type SequencerState,
  type StageContent,
  type StageInfo,
  type StopReason,
  type StoppedOutcome,
} from './ports.js';
export {
  RebasePlan,
  planMessagePrefix,
  type FromTodoOptions,
  type PlanCommitEntry,
} from './plan.js';
export {
  createRewriteHandlers,
  rewriteHandlers,
  type RewriteHandlerDeps,
} from './handlers/index.js';
export { RewriteFacade, type RewriteServiceDeps } from './services/facade.js';
export {
  MergeService,
  SquashMergeService,
  type MergeAnalysis,
  type MergeAnalyzeOptions,
  type MergeRequest,
} from './services/merge.js';
export {
  CherryPickService,
  RebaseService,
  type CherryPickRequest,
  type RebasePlanOptions,
  type RebaseRunOptions,
} from './services/rebase.js';
export {
  ConflictService,
  conflictParseMaxBytes,
  type ConflictFileView,
  type ConflictList,
  type ConflictResolution,
} from './services/conflicts.js';
export {
  OperationStateService,
  bannerOf,
  sameBanner,
  type BannerActions,
  type OperationBanner,
} from './services/operation-state.js';
export {
  ConflictPreventionService,
  matchTargets,
  type ConflictPreventionDeps,
  type PreventionOptions,
  type PreventionReport,
  type PreventionStatus,
  type PreventionTarget,
  type PreventionWatchOptions,
} from './services/conflict-prevention.js';
export {
  GitflowService,
  type GitflowBranch,
  type GitflowFinishOptions,
} from './services/gitflow.js';
export {
  RewriteUndoService,
  decideRewriteUndo,
  type RewriteUndoDeps,
  type RewriteUndoResult,
  type RewriteUndoStep,
} from './services/undo.js';
export { type ConflictSides } from './internal/sides.js';
export {
  createRewriteServices,
  type RewriteServices,
  type RewriteServicesDeps,
} from './rewrite-services.js';
