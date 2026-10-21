/**
 * @git-averse/api-rewrite (module M-32): the method group of the 0.4 functionality: merge
 * (fast-forward, squash, preview), rebase (plain, interactive plans, reword and drop from the
 * graph, ranges), cherry-pick (single, multi, through a plan), the in-progress banner with
 * Continue / Skip / Abort, and conflicts (list, stages, parsed file model, take a side, resolve,
 * mark resolved, external merge tool). Features F-085, F-087 to F-093.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-32), kept minimal:
 *
 * 1. `rewriteMethods(deps)` takes `{ services, sessions, logger? }`: `services` is the host's
 *    `createRewriteServices(...)` result (any object with the used members; see
 *    `RewriteApiServices`) and `sessions` is the host's `RepositoryRegistry` (it resolves a
 *    `repoId` and tells the banner bridge which repositories are open).
 * 2. Banner events. `operation.changed { repoId, banner }` is sent to the connections watching
 *    the repository whenever the banner changes (an operation starts, stops, advances, ends:
 *    `banner.kind` is then `none`). The group watches every repository the registry opens
 *    (`start(sink)`), through `OperationStateService.watch`; the first banner of a repository is
 *    sent only when an operation is already in progress. `operation.state` answers the banner on
 *    demand.
 * 3. Plans on the wire are `PlanEntry[]` (JSON). `rebase.plan` and `cherryPick.plan` answer
 *    `{ entries, todo, range?, plain }`; the client edits entries and sends them back to
 *    `rebase.run { plan }` / `cherryPick.runPlan`. `rebase.todo` validates entries and renders
 *    the git todo; `rebase.parseTodo` reads one (abbreviated ids cannot be expanded without a
 *    repository and are refused). A rebase without `plan` is a plain rebase of `range`.
 * 4. `conflicts.resolve` takes `{ kind: 'ours' | 'theirs' | 'delete' | 'text', ... }`. The
 *    3-pane editor assembles the merged text with the domain's conflict model (M-30) on the
 *    client side and sends it as `text`; the domain `ConflictFile` itself is not a wire type.
 *    `conflicts.parse` answers the parsed segments, marker style, EOL style and side labels
 *    named after the branches.
 * 5. `conflicts.launchTool` accepts a program name or an absolute path (never a relative path
 *    with separators or an option) and an argument list, never a shell string.
 * 6. Out of scope here: Gitflow (F-069) and conflict prevention (F-098) have services in M-31
 *    but are not listed for this group (features F-085, F-087 to F-093); they belong to the
 *    productivity group. Their command kinds map to `null` in `rewriteCommandKindMethods`.
 * 7. Results of commands are `{ opId, value, warnings, journalEntryId? }` like the local
 *    group, with a typed `value` per method.
 */
export {
  rewriteMethods,
  rewriteMethodNames,
  rewriteEventNames,
  bridgeBanner,
  type RewriteApiServices,
  type RewriteDeps,
} from './methods.js';
export { rewriteCommandKindMethods } from './method-names.js';
export { rewriteDto, redactedText } from './dto.js';
export {
  rewriteSchemas,
  hasControl,
  type AbortResultDto,
  type BannerDto,
  type CherryPickResultDto,
  type ConflictEntryDto,
  type ConflictFileViewDto,
  type ConflictStagesDto,
  type MergeAnalysisDto,
  type OperationStateDto,
  type PlanDto,
  type PlanEntryDto,
  type RebaseRangeDto,
  type ResolvedResultDto,
  type RewriteCoreEvents,
  type RewriteCoreMethods,
  type RewriteEventName,
  type RewriteEvents,
  type RewriteMethodName,
  type RewriteMethods,
  type RewriteOutcomeDto,
  type SequenceResultDto,
  type StageContentDto,
  type WarningDto,
} from './schemas.js';
