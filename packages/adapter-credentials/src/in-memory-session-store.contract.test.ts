import { credentialStoreContract } from './credential-store.contract.js';

import { InMemorySessionStore } from './index.js';

credentialStoreContract('InMemorySessionStore', () =>
  Promise.resolve({ store: new InMemorySessionStore() }),
);
