/** Binds the shared HostingProviderPort contract to the adapter over the imitation API. */
import { connect } from './__fixtures__/connect.js';
import { FakeBitbucket, ann, token } from './__fixtures__/fake-bitbucket.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

function world(): FakeBitbucket {
  const w = new FakeBitbucket();
  w.addRepo('acme', 'app');
  w.addPull('acme/app');
  w.addPull('acme/app', { state: 'DECLINED' });
  w.addIssue('acme/app');
  return w;
}

hostingProviderContract('bitbucket cloud (app password)', () => {
  const w = world();
  const limited = new FakeBitbucket();
  limited.rateLimit = 1000;
  const host = 'bitbucket.org';
  return Promise.resolve({
    provider: connect(w).provider,
    anonymous: connect(w, null).provider,
    badToken: connect(w, token({ ...ann, appPassword: 'wrong' }, 'app')).provider,
    rateLimited: connect(limited).provider,
    host,
    login: 'ann',
    repo: { host, owner: 'acme', name: 'app' },
    missingRepo: { host, owner: 'acme', name: 'missing' },
    openPr: 1,
    openIssue: 1,
    mutable: true,
  });
});

hostingProviderContract('bitbucket cloud (oauth bearer)', () => {
  const w = world();
  const host = 'bitbucket.org';
  return Promise.resolve({
    provider: connect(w, token(ann, 'oauth')).provider,
    host,
    login: 'ann',
    repo: { host, owner: 'acme', name: 'app' },
    missingRepo: { host, owner: 'acme', name: 'missing' },
    openPr: 1,
    openIssue: 1,
    mutable: false,
  });
});
