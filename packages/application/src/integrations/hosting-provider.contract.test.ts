/** Binds the HostingProviderPort contract to the in-memory fake (its reference implementation). */
import { ok, secret } from '@git-averse/kernel';
import { FakeClock, FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { FakeHostingWorld, fakeConnection } from './__fixtures__/fake-hosting.js';
import { hostingProviderContract } from './hosting-provider.contract.js';
import type { ProviderContext } from './ports.js';

const host = 'contract.example';

function ctx(token: string | null): ProviderContext {
  return {
    http: new FakeHttpClient(),
    clock: new FakeClock(),
    logger: new RecordingLogger(),
    host,
    token: () => Promise.resolve(ok(token === null ? null : secret(token))),
  };
}

hostingProviderContract('fake', () => {
  const world = new FakeHostingWorld(host);
  world.addUser('ann', 'fake-contract-token');
  const repo = world.addRepo('acme', 'app').id;
  world.addPull(repo, {
    number: 1,
    head: { ref: 'feature', sha: 'b'.repeat(40), repo, cloneUrl: null },
  });
  world.addPull(repo, {
    number: 2,
    state: 'closed',
    head: { ref: 'old', sha: 'c'.repeat(40), repo, cloneUrl: null },
  });
  world.addIssue(repo, { number: 3 });
  const limited = new FakeHostingWorld(host);
  limited.rateLimit(60_000);
  return Promise.resolve({
    provider: fakeConnection(world, 'fake', ctx('fake-contract-token')),
    anonymous: fakeConnection(world, 'fake', ctx(null)),
    badToken: fakeConnection(world, 'fake', ctx('fake-wrong')),
    rateLimited: fakeConnection(limited, 'fake', ctx(null)),
    host,
    login: 'ann',
    repo,
    missingRepo: { host, owner: 'acme', name: 'missing' },
    openPr: 1,
    openIssue: 3,
    mutable: true,
  });
});

hostingProviderContract('read-only binding with dispose', () => {
  const world = new FakeHostingWorld(host);
  world.addUser('ann', 'fake-contract-token');
  const repo = world.addRepo('acme', 'app').id;
  world.addPull(repo, {
    number: 1,
    head: { ref: 'feature', sha: 'b'.repeat(40), repo, cloneUrl: null },
  });
  world.addIssue(repo, { number: 3 });
  return Promise.resolve({
    provider: fakeConnection(world, 'fake', ctx('fake-contract-token')),
    host,
    login: 'ann',
    repo,
    missingRepo: { host, owner: 'x', name: 'y' },
    openPr: 1,
    openIssue: 3,
    dispose: () => Promise.resolve(),
  });
});
