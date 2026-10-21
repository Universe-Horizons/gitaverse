/** The remote command handlers, ready for a `CommandRegistry`. */
import type { Release } from '@git-averse/kernel';

import type { CommandHandler, CommandRegistry } from '../../commands/index.js';

import { fetchRecordHandler } from './fetch.js';
import { asCommandHandler, type RemoteHandlerDeps } from './handler.js';
import { pullHandler } from './pull.js';
import { pushDeleteHandler, pushHandler, pushTagsHandler } from './push.js';
import {
  remoteAddHandler,
  remoteRemoveHandler,
  remoteRenameHandler,
  remoteSetUrlHandler,
} from './remote-config.js';

/**
 * Every remote handler (`remote.add`, `remote.remove`, `remote.rename`, `remote.setUrl`,
 * `fetch`, `pull`, `push`, `push.tags`, `push.delete`), bound to `deps`.
 */
export function remoteHandlers(deps: RemoteHandlerDeps): readonly CommandHandler[] {
  return [
    asCommandHandler(remoteAddHandler(deps)),
    asCommandHandler(remoteRemoveHandler(deps)),
    asCommandHandler(remoteRenameHandler(deps)),
    asCommandHandler(remoteSetUrlHandler(deps)),
    asCommandHandler(fetchRecordHandler()),
    asCommandHandler(pullHandler(deps)),
    asCommandHandler(pushHandler(deps)),
    asCommandHandler(pushTagsHandler(deps)),
    asCommandHandler(pushDeleteHandler(deps)),
  ];
}

/** Registers {@link remoteHandlers}; the returned `Release` unregisters them. */
export function registerRemoteHandlers(
  registry: CommandRegistry,
  deps: RemoteHandlerDeps,
): Release {
  const releases = remoteHandlers(deps).map((h) => registry.register(h));
  return {
    release: () => {
      for (const r of releases) r.release();
    },
  };
}

export type { RemoteHandler, RemoteHandlerDeps } from './handler.js';
export { trackingRefOf, withLeaseSuggestion } from './push.js';
