/** Every 0.2 local command handler (one per command kind). */
import type { CommandHandler, CommandKind } from '../../commands/index.js';

import { branchHandlers } from './branch.js';
import { amendMessageHandler, commitHandler } from './commit.js';
import type { LocalHandlerDeps } from './deps.js';
import { revertHandler, resetHandler } from './history.js';
import { hooksHandlers } from './hooks.js';
import { ignoreAddHandler, stopTrackingHandler } from './ignore.js';
import { stagingHandlers } from './staging.js';
import { stashHandlers } from './stash.js';
import { submoduleHandlers } from './submodule.js';
import { tagHandlers } from './tag.js';
import { worktreeHandlers } from './worktree.js';

export type { LocalHandlerDeps } from './deps.js';

/** The command kinds {@link localHandlers} covers: every Round 1 kind except signing. */
export const localCommandKinds: readonly CommandKind[] = [
  'stage',
  'unstage',
  'stageHunks',
  'unstageHunks',
  'applyPatch',
  'discard',
  'clean',
  'revertHunkFromCommit',
  'restoreFromCommit',
  'commit',
  'commit.amendMessage',
  'branch.create',
  'branch.delete',
  'branch.rename',
  'branch.checkout',
  'branch.setUpstream',
  'tag.create',
  'tag.delete',
  'tag.rename',
  'tag.move',
  'stash.push',
  'stash.apply',
  'stash.pop',
  'stash.drop',
  'stash.applyPaths',
  'stash.rename',
  'reset',
  'revert',
  'worktree.add',
  'worktree.remove',
  'worktree.lock',
  'worktree.unlock',
  'worktree.prune',
  'submodule.add',
  'submodule.init',
  'submodule.update',
  'submodule.remove',
  'ignore.add',
  'ignore.stopTracking',
  'hooks.setHooksPath',
  'hooks.setEnabled',
];

/**
 * The handlers of every local command kind, to register in a `CommandRegistry`. A function of
 * its collaborators (the ignore handlers write files, amend/reset check published commits).
 */
export function localHandlers(deps: LocalHandlerDeps): readonly CommandHandler[] {
  return [
    ...stagingHandlers,
    commitHandler(deps),
    amendMessageHandler(deps),
    ...branchHandlers,
    ...tagHandlers,
    ...stashHandlers,
    resetHandler(deps),
    revertHandler,
    ...worktreeHandlers,
    ...submoduleHandlers,
    ignoreAddHandler(deps),
    stopTrackingHandler,
    ...hooksHandlers,
  ];
}
