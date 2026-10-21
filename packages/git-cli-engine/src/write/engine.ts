/** Composition of the write ports into a {@link WriteEngine}. */
import type { WriteEngine } from '@git-averse/ports';

import { BranchCli } from './branch.js';
import { CommitCli } from './commit.js';
import { HooksCli } from './hooks.js';
import { WriteContext, type GitCliWriteEngineDeps } from './internal/context.js';
import { MaintenanceCli } from './maintenance.js';
import { RefUpdateCli } from './ref-update.js';
import { ResetCli } from './reset.js';
import { RevertCli } from './revert.js';
import { StashCli } from './stash.js';
import { SubmoduleCli } from './submodule.js';
import { TagCli } from './tag.js';
import { WorkingTreeCli } from './working-tree.js';
import { WorktreeCli } from './worktree.js';

/**
 * Creates the git CLI write engine: every write port of {@link WriteEngine}, sharing one
 * installation, executor and file system. Ports do not lock, retry or journal (the command
 * pipeline does); maintenance disposes the repository's cat-file pools through `deps.pools`
 * before rewriting packs.
 */
export function createGitCliWriteEngine(deps: GitCliWriteEngineDeps): WriteEngine {
  const ctx = new WriteContext(deps);
  const hooks = new HooksCli(ctx);
  const refUpdate = new RefUpdateCli(ctx);
  return Object.freeze({
    workingTree: new WorkingTreeCli(ctx),
    commit: new CommitCli(ctx, hooks),
    branch: new BranchCli(ctx),
    tag: new TagCli(ctx),
    stash: new StashCli(ctx, refUpdate),
    reset: new ResetCli(ctx),
    revert: new RevertCli(ctx),
    refUpdate,
    worktree: new WorktreeCli(ctx),
    submodule: new SubmoduleCli(ctx),
    hooks,
    maintenance: new MaintenanceCli(ctx),
  });
}
