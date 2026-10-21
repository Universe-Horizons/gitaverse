/**
 * `@git-averse/testing/arb`: fast-check arbitraries for property tests (testing.md §6). Each
 * arbitrary is exported by name (`arbOid`, `arbRefName`, ...) and grouped in {@link arb}.
 */
import { arbCommitDag } from './dag.js';
import { arbHunkSelection, arbUnifiedDiff } from './diff.js';
import { arbForEachRefOutput } from './for-each-ref.js';
import { arbChunking, arbCommandSequence, arbWatcherEvents } from './misc.js';
import { arbRepoRelativePath } from './paths.js';
import { arbBranchName, arbGenerations, arbOid, arbRefFragment, arbRefName } from './primitives.js';
import { arbPorcelainV2Entry, arbStatusV2Output } from './status.js';

export { arbBranchName, arbGenerations, arbOid, arbRefFragment, arbRefName } from './primitives.js';
export {
  arbRepoRelativePath,
  arbSimplePath,
  cquotePath,
  needsCQuote,
  type RepoRelativePathArbOptions,
} from './paths.js';
export {
  arbPorcelainV2Entry,
  arbStatusV2Output,
  renderPorcelainV2Entry,
  type PorcelainV2Kind,
  type PorcelainV2Record,
  type StatusArbOptions,
  type StatusV2Expectation,
  type StatusV2Output,
  type StatusV2OutputOptions,
} from './status.js';
export {
  arbForEachRefOutput,
  defaultForEachRefSpec,
  forEachRefFields,
  renderForEachRef,
  type ForEachRefField,
  type ForEachRefOutput,
  type ForEachRefSpec,
} from './for-each-ref.js';
export {
  arbCommitDag,
  dagOid,
  dagToCommits,
  type CommitDag,
  type CommitDagOptions,
} from './dag.js';
export {
  arbHunkSelection,
  arbUnifiedDiff,
  type UnifiedDiffCase,
  type UnifiedDiffOptions,
} from './diff.js';
export type { HunkSelection } from '@git-averse/domain';
export {
  arbChunking,
  arbCommandSequence,
  arbModelCommand,
  arbWatcherEvents,
  type ModelCommand,
  type WatcherEvent,
  type WatcherEventsOptions,
} from './misc.js';

/** Every arbitrary under its short name (the plan's `arb.*` surface). */
export const arb = {
  oid: arbOid,
  refFragment: arbRefFragment,
  refName: arbRefName,
  branchName: arbBranchName,
  repoRelativePath: arbRepoRelativePath,
  porcelainV2Entry: arbPorcelainV2Entry,
  statusV2Output: arbStatusV2Output,
  forEachRefOutput: arbForEachRefOutput,
  commitDag: arbCommitDag,
  unifiedDiff: arbUnifiedDiff,
  hunkSelection: arbHunkSelection,
  chunking: arbChunking,
  commandSequence: arbCommandSequence,
  watcherEvents: arbWatcherEvents,
  generations: arbGenerations,
} as const;
