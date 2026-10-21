/**
 * Network calls made from inside a command handler: serialised per repository through the
 * gate, with the handler's kill-class signal, askpass and progress forwarded as `op.progress`
 * and `op.output` events.
 */
import type { AsyncResult } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import { runNetwork } from '../internal/network.js';
import { internalRefPrefix } from '../internal/support.js';
import type { NetworkOperation, NetworkOptions, ProgressEvent, RefChange } from '../ports.js';

import type { RemoteHandlerDeps } from './handler.js';

/** Forwards git progress to the command's events. */
export function progressForwarder(ctx: CommandContext): (e: ProgressEvent) => void {
  return (e) => {
    if (e.kind === 'progress') {
      ctx.progress({
        phase: e.title,
        done: e.current,
        ...(e.total === null ? {} : { total: e.total }),
      });
    } else {
      ctx.output({ stream: 'stderr', text: e.text });
    }
  };
}

/** Runs one network command of `operation` for the handler's repository. */
export function networkStep<R>(
  deps: RemoteHandlerDeps,
  ctx: CommandContext,
  operation: string,
  start: (o: NetworkOptions) => NetworkOperation<R>,
): AsyncResult<R> {
  const repoId = ctx.session.id;
  return deps.network.gate.run(repoId, ctx.signal, () =>
    runNetwork(
      deps.network,
      { operation, repoId, signal: ctx.signal, onProgress: progressForwarder(ctx) },
      start,
    ),
  );
}

/** Drops changes of our own refs (a fetch never touches them; a concurrent command might). */
export function publicChanges(updates: readonly RefChange[]): readonly RefChange[] {
  return updates.filter((u) => !u.ref.startsWith(internalRefPrefix));
}
