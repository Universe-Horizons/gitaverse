/** Binds the shared HostingProviderPort contract to the adapter over the in-memory Gitea. */
import { ok, secret } from '@git-averse/kernel';
import { FakeClock, FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { contractWorld } from './__fixtures__/contract-world.js';
import type { FakeGitea } from './__fixtures__/fake-gitea.js';
import { goodToken, host } from './__fixtures__/harness.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

import { giteaProvider } from './index.js';

function http(world: FakeGitea): FakeHttpClient {
  const client = new FakeHttpClient();
  client.route(
    () => true,
    (req) => {
      const r = world.handle(req);
      return { status: r.status, headers: r.headers ?? {}, body: r.body ?? '' };
    },
  );
  return client;
}

hostingProviderContract('gitea (in-memory server, FakeHttpClient)', () => {
  const w = contractWorld();
  const connect = (world: FakeGitea, token: string | null) =>
    giteaProvider.create({
      http: http(world),
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      host,
      token: () => Promise.resolve(ok(token === null ? null : secret(token))),
    });
  return Promise.resolve({
    provider: connect(w.world, goodToken),
    anonymous: connect(w.world, null),
    badToken: connect(w.world, 'fake-wrong-token'),
    rateLimited: connect(w.limited, goodToken),
    host,
    login: 'ann',
    repo: w.repo,
    missingRepo: w.missingRepo,
    openPr: w.openPr,
    openIssue: w.openIssue,
    mutable: true,
  });
});
