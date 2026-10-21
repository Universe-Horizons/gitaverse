/** Wires the provider to a `FakeDcServer` through undici, with a fake clock and recording logger. */
import { ok, secret, type AsyncResult, type Secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import type { RetryOptions } from '../client.js';
import { createBitbucketDcProvider } from '../factory.js';
import type { HostingProviderPort, ProviderContext } from '../ports.js';

import { FakeDcServer, sha } from './fake-dc-server.js';
import { undiciHttpClient } from './undici-http.js';

export const host = 'bitbucket.example.test';
export const token = 'fake-dc-token-0123';

export interface Harness {
  readonly server: FakeDcServer;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly ctx: (tok: string | null, over?: Partial<ProviderContext>) => ProviderContext;
  readonly provider: (
    tok: string | null,
    retry?: Partial<RetryOptions>,
    over?: Partial<ProviderContext>,
  ) => HostingProviderPort;
}

export function harness(): Harness {
  const server = new FakeDcServer();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const ctx = (tok: string | null, over: Partial<ProviderContext> = {}): ProviderContext => ({
    http: undiciHttpClient(server.agent),
    clock,
    logger,
    host,
    baseUrl: server.root,
    token: (): AsyncResult<Secret | null> => Promise.resolve(ok(tok === null ? null : secret(tok))),
    ...over,
  });
  return {
    server,
    clock,
    logger,
    ctx,
    provider: (tok, retry = {}, over = {}) =>
      createBitbucketDcProvider(retry).create(ctx(tok, over)),
  };
}

/** The standard world: user ann, project PRJ with repo app (open, declined and merged PR). */
export function seed(server: FakeDcServer): {
  repo: { host: string; owner: string; name: string };
} {
  server.addUser('ann', token, 'Ann Example');
  server.addUser('bob', 'fake-bob-token', 'Bob');
  server.addRepo('PRJ', 'app', {
    description: 'The app',
    files: { 'pull_request_template.md': '## Summary\r\n\r\nWhy?\r\n' },
  });
  server.addPr('PRJ', 'app', {
    id: 1,
    title: 'Add ü feature',
    author: 'ann',
    from: { repo: 'PRJ/app', branch: 'feature', sha: sha('b') },
    conflicted: false,
  });
  server.addPr('PRJ', 'app', {
    id: 2,
    state: 'DECLINED',
    from: { repo: 'PRJ/app', branch: 'old', sha: sha('c') },
    closed: 1_700_000_100_000,
  });
  server.addPr('PRJ', 'app', {
    id: 3,
    state: 'MERGED',
    from: { repo: 'PRJ/app', branch: 'done', sha: sha('f') },
    closed: 1_700_000_200_000,
    mergeCommit: sha('9'),
  });
  server.builds.set(sha('b'), [
    { state: 'SUCCESSFUL', key: 'build', name: 'Build', url: 'https://ci.example.test/1' },
    { state: 'INPROGRESS', key: 'lint', name: 'Lint', url: 'https://ci.example.test/2' },
  ]);
  return { repo: { host, owner: 'PRJ', name: 'app' } };
}
