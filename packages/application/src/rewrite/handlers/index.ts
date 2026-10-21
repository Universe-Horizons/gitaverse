/** Every 0.4 rewrite command handler (one per kind of `rewriteCommandKinds`). */
import type { CommandHandler } from '../../commands/index.js';

import { cherryPickHandler } from './cherry-pick.js';
import type { RewriteHandlerDeps } from './common.js';
import { markResolvedHandler, resolveHandler, takeSideHandler } from './conflicts.js';
import { gitflowFinishHandler, gitflowInitHandler, gitflowStartHandler } from './gitflow.js';
import { fastForwardHandler, mergeHandler, squashMergeHandler } from './merge.js';
import { rebaseHandler } from './rebase.js';
import { abortHandler, continueHandler, skipHandler } from './sequencer.js';

export type { RewriteHandlerDeps } from './common.js';

/**
 * The handlers of every rewrite command kind, to register in a `CommandRegistry` next to the
 * local ones. `deps.ports` says where the rewrite ports come from (default: the session's
 * engine); `deps.fs` enables `conflict.resolve` and the leftover-marker warning.
 */
export function createRewriteHandlers(deps: RewriteHandlerDeps = {}): readonly CommandHandler[] {
  const handlers = [
    mergeHandler(deps),
    fastForwardHandler(deps),
    squashMergeHandler(deps),
    rebaseHandler(deps),
    cherryPickHandler(deps),
    continueHandler(deps),
    skipHandler(deps),
    abortHandler(deps),
    takeSideHandler(deps),
    resolveHandler(deps),
    markResolvedHandler(deps),
    gitflowInitHandler(),
    gitflowStartHandler(),
    gitflowFinishHandler(deps),
  ];
  // The registry keys handlers by their `type` string; the rewrite kinds are not (yet) part of
  // the pipeline's closed `CommandKind` union (see the deviation notes in `rewrite/index.ts`),
  // and handler methods are bivariant, so each one is a `CommandHandler` at run time.
  return handlers as unknown as readonly CommandHandler[];
}

/**
 * The rewrite handlers with the default collaborators: ports from the session's engine, no file
 * system (so `conflict.resolve` answers `Unsupported`). Hosts with a file system use
 * {@link createRewriteHandlers}.
 */
export const rewriteHandlers: readonly CommandHandler[] = createRewriteHandlers();
