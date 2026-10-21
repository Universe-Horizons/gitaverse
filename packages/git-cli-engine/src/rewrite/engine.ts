/** Composition of the rewrite ports into a {@link RewriteEngine} (Facade). */
import { CherryPickCli } from './cherry-pick.js';
import { ConflictCli } from './conflicts.js';
import { RewriteContext, type GitCliRewriteEngineDeps } from './internal/context.js';
import { MergeCli } from './merge.js';
import { MergeToolCli } from './mergetool.js';
import { RebaseCli } from './rebase.js';
import { SequencerCli } from './sequencer.js';
import type { RewriteEngine } from './types.js';

/**
 * Creates the git CLI rewrite engine: merge (and merge-tree preview), rebase (plain and
 * interactive through the sequence-editor bridge), cherry-pick, the sequencer
 * (continue/skip/abort/state), conflicts and external merge tools, sharing one installation,
 * executor, file system and set of object pools. Ports do not lock, retry or journal (the
 * command pipeline does). `dispose()` stops the object pools the engine created.
 */
export function createGitCliRewriteEngine(deps: GitCliRewriteEngineDeps): RewriteEngine {
  const ctx = new RewriteContext(deps);
  return Object.freeze({
    merge: new MergeCli(ctx),
    rebase: new RebaseCli(ctx),
    cherryPick: new CherryPickCli(ctx),
    sequencer: new SequencerCli(ctx),
    conflicts: new ConflictCli(ctx),
    mergeTool: new MergeToolCli(ctx),
    dispose: () => ctx.disposePools(),
  });
}
