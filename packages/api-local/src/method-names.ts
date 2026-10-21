import type { CommandKind } from '@git-averse/application';

import type { LocalMethodName } from './schemas.js';

/**
 * The dedicated method that runs each command kind (every kind can also run through
 * `commands.run`). Exhaustive over `CommandKind`: adding a kind without a method is a type error.
 */
export const commandKindMethods = {
  stage: 'staging.stage',
  unstage: 'staging.unstage',
  stageHunks: 'staging.stageHunks',
  unstageHunks: 'staging.unstageHunks',
  applyPatch: 'staging.applyPatch',
  discard: 'staging.discard',
  clean: 'staging.clean',
  revertHunkFromCommit: 'staging.revertHunk',
  restoreFromCommit: 'staging.restore',
  commit: 'commit.create',
  'commit.amendMessage': 'commit.amendMessage',
  'branch.create': 'branch.create',
  'branch.delete': 'branch.delete',
  'branch.rename': 'branch.rename',
  'branch.checkout': 'branch.checkout',
  'branch.setUpstream': 'branch.setUpstream',
  'tag.create': 'tag.create',
  'tag.delete': 'tag.delete',
  'tag.rename': 'tag.rename',
  'tag.move': 'tag.move',
  'stash.push': 'stash.push',
  'stash.apply': 'stash.apply',
  'stash.pop': 'stash.pop',
  'stash.drop': 'stash.drop',
  'stash.applyPaths': 'stash.applyPaths',
  'stash.rename': 'stash.rename',
  reset: 'history.reset',
  revert: 'history.revert',
  'worktree.add': 'worktree.add',
  'worktree.remove': 'worktree.remove',
  'worktree.lock': 'worktree.lock',
  'worktree.unlock': 'worktree.unlock',
  'worktree.prune': 'worktree.prune',
  'submodule.add': 'submodule.add',
  'submodule.init': 'submodule.init',
  'submodule.update': 'submodule.update',
  'submodule.remove': 'submodule.remove',
  'ignore.add': 'ignore.add',
  'ignore.stopTracking': 'ignore.stopTracking',
  'hooks.setHooksPath': 'hooks.setPath',
  'hooks.setEnabled': 'hooks.setEnabled',
  'signing.configure': 'signing.configure',
} as const satisfies Record<CommandKind, LocalMethodName>;
