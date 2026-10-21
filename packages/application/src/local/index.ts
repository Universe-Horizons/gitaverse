/**
 * Local services (module M-20): the 0.2 command handlers and their facade services — staging
 * (files, hunks, lines, discard incl. untracked/ignored, revert hunk from commit, restore from
 * commit), commit (templates, co-author trailers, amend with published warning), branches
 * (checkout policies), tags (incl. rename/move), stashes (push/apply/pop/drop/applyPaths/rename,
 * bulk drop), history safety (reset modes, revert), worktrees, submodules, ignore management,
 * init with a template catalogue and hooks management. Features F-028, F-040–F-048, F-051,
 * F-053, F-055–F-063, F-065–F-067, F-044.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-20), kept minimal:
 *
 * 1. `localHandlers` is a function `localHandlers(deps: { fs; published? })`, not a constant:
 *    `ignore.add` reads and writes ignore files (no engine port can) and amend/reset check
 *    published commits through `PublishedStateService`. `localCommandKinds` lists the kinds it
 *    covers (every Round 1 kind but `signing.configure`). `createLocalServices` wires every
 *    facade to one executor (`LocalServices`, what `api-local` takes).
 * 2. Services take `{ executor }` (`CommitService` also an optional `fs`/`env` for templates;
 *    `InitService` `{ discovery, fs, clock }`). Mutations return the executor's
 *    `CommandResult`; services convert native/absolute (also Windows) paths first and return
 *    `InvalidArgument` for paths outside the worktree without running anything.
 * 3. Additive service members: `StagingService.applyPatch/clean/discardHunks` (the plan's kind
 *    list has `applyPatch` and `clean`), `discard` options `ignored`/`staged`;
 *    `StashService.list`, `WorktreeService.list`, `SubmoduleService.list`, `HooksService.list`
 *    (returns a `HooksView`). `CommitService.template` reads `commit.template` and strips
 *    `core.commentChar` lines. Bulk stash deletion is `StashService.drop(indices)`.
 * 4. `InitService.init` returns `InitResult` (`info`, files `created`/`skipped`; existing files
 *    are never overwritten); `licence` is an SPDX id or `{ id, holder?, year? }`. The catalogue
 *    ships the short permissive licences (MIT, ISC, BSD-2/3-Clause, 0BSD, Unlicense) verbatim.
 * 5. Undo, per the guarantees table, with these refinements: commands that rewrite worktree
 *    files (checkout, reset hard/keep, revert, stash apply/pop/applyPaths, restore/revert
 *    hunk from commit) back up dirty files of their scope (`discardsWorktree`), and their undo
 *    restores HEAD, index and every file in scope (backed-up files from the backup, others from
 *    the index; files the command created are deleted), refusing when the backup was skipped.
 *    `branch.checkout` backs up for every policy (not only `force`) so redo can re-run it.
 *    Stash undo rewrites the stash list (`drop` + `store`), so entries return with their object
 *    ids at their positions. `worktree.prune` and `submodule.update` are not undoable.
 *    Re-done `stash.push` and `revert` keep the originally recorded stash entry / commits.
 * 6. Parameter and result types are the exported maps `LocalCommandParams` and
 *    `LocalCommandResults` (`LocalCommandKind`), and handlers are `LocalHandler<K>`, rather than
 *    declaration merging into the pipeline's `CommandParams`/`CommandResults`: narrowing every
 *    kind there turns `ResultOf<K>` into a closed union and breaks the pipeline's generic code
 *    and tests (M-18). Services return typed `CommandResult`s. Result values are plain JSON.
 * 7. The undo/redo helpers import the pipeline's public types only. Integration tests run on the
 *    real git CLI engine through `openLocalStack` of `@git-averse/application-testing` (the
 *    application package itself still may not import `@git-averse/git-cli-engine`).
 */
export * from './types.js';
export { localHandlers, localCommandKinds, type LocalHandlerDeps } from './handlers/index.js';
export type { LocalHandler } from './handlers/handler.js';
export {
  StagingService,
  CommitService,
  BranchService,
  TagService,
  StashService,
  HistorySafetyService,
  WorktreeService,
  SubmoduleService,
  IgnoreService,
  HooksService,
  type CommitRequest,
  type CommitServiceDeps,
  type CommitTemplateSource,
  type HooksView,
  type LocalServiceDeps,
  type SelectionOptions,
} from './services.js';
export {
  InitService,
  type InitOptions,
  type InitResult,
  type InitServiceDeps,
  type LicenceChoice,
} from './init-service.js';
export { initTemplates } from './init-templates.js';
export { previewTrailers, stripTemplateComments } from './trailers.js';
export {
  createLocalServices,
  type LocalServices,
  type LocalServicesDeps,
} from './local-services.js';
