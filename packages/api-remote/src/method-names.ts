import type { RemoteCommandKind } from '@git-averse/application';

import type { RemoteMethodName } from './schemas.js';

/**
 * The dedicated method that runs each remote command kind. Exhaustive over
 * `RemoteCommandKind`: adding a kind to the application module without a method is a type
 * error here.
 */
export const remoteCommandKindMethods = {
  'remote.add': 'remote.add',
  'remote.remove': 'remote.remove',
  'remote.rename': 'remote.rename',
  'remote.setUrl': 'remote.setUrl',
  fetch: 'fetch.run',
  pull: 'pull.run',
  push: 'push.run',
  'push.tags': 'push.tags',
  'push.delete': 'push.deleteRefs',
} as const satisfies Record<RemoteCommandKind, RemoteMethodName>;
