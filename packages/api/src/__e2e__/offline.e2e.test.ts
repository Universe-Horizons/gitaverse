/**
 * Offline suite (architecture.md §12): nothing in the 0.1 flows calls `HttpClientPort` unless
 * avatars are enabled. Every read and app-state method runs against a real repository while a
 * `FakeHttpClient` records requests.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import type { ApiClient } from '../client.js';
import { readMethodNames } from '../groups/read-methods.js';

import { bootCore, must, type Core } from './support.js';

let env: IsolatedGitEnv;
let repo: Repo;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  repo = await scenarios.basic(RepoFixture.in(env)).build();
});

afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});

afterAll(async () => {
  await repo.dispose();
  await env.dispose();
});

async function boot(gravatar: boolean): Promise<Core> {
  const core = await bootCore(repo, 'in-process', { gravatar });
  cleanup.push(() => core.dispose());
  return core;
}

/** Calls every 0.1 method once; returns the names of the methods it called. */
async function everyFlow(client: ApiClient): Promise<string[]> {
  const called: string[] = [];
  const call: ApiClient['call'] = (method, params, o) => {
    called.push(method);
    return client.call(method, params, o);
  };
  must(await call('app.version', {}));
  must(await call('app.doctor', {}));
  const { repoId } = must(await call('repos.open', { path: repo.path }));
  must(await call('repos.list', {}));
  const handle = must(await call('graph.open', { repoId, initialLimit: 1 }));
  must(await call('graph.rows', { handle: handle.id, from: 0, to: 10 }));
  must(await call('graph.loadMore', { handle: handle.id, count: 'all' }));
  const next = must(
    await call('graph.setFilters', { handle: handle.id, filters: { hideTags: true } }),
  );
  must(await call('graph.close', { handle: next.id }));
  const refs = must(await call('refs.list', { repoId }));
  must(await call('refs.enrich', { repoId, refs: refs.local.map((r) => r.name) }));
  must(await call('status.get', { repoId }));
  const c = repo.oid('c');
  must(await call('diff.summary', { repoId, spec: { kind: 'commit', oid: c } }));
  must(
    await call('diff.file', { repoId, spec: { kind: 'commit', oid: c }, path: 'docs/guide.md' }),
  );
  must(await call('diff.combinedSummary', { repoId, oids: [c], includeWip: true }));
  const details = must(await call('commit.details', { repoId, oid: c }));
  must(await call('commits.search', { repoId, query: { text: 'c' } }));
  must(await call('history.file', { repoId, path: 'README.md' }));
  must(await call('blob.read', { repoId, rev: 'HEAD', path: 'README.md' }));
  must(await call('blob.info', { repoId, rev: 'HEAD', path: 'README.md' }));
  must(await call('config.list', { repoId }));
  must(
    await call('avatars.resolve', {
      identities: [
        { name: details.commit.author.name, email: details.commit.author.email },
        { name: 'Someone', email: 'someone@example.com' },
      ],
    }),
  );
  must(await call('appstate.set', { key: 'recents', op: 'touch', path: repo.path }));
  must(await call('appstate.get', { key: 'recents' }));
  must(await call('repos.close', { repoId }));
  return called;
}

describe('offline', () => {
  it('no HTTP request during the 0.1 flows (avatars disabled)', async () => {
    const core = await boot(false);
    const called = await everyFlow(core.client);
    expect(new Set(called)).toEqual(new Set([...readMethodNames, 'appstate.set', 'appstate.get']));
    expect(core.http.requests).toEqual([]);
  });

  it('control: enabling Gravatar does reach the HTTP client', async () => {
    const core = await boot(true);
    const { repoId } = must(await core.client.call('repos.open', { path: repo.path }));
    const avatars = must(
      await core.client.call('avatars.resolve', {
        identities: [{ name: 'Someone', email: 'someone@example.com' }],
      }),
    );
    // The fake answers unknown routes with a connection error: initials remain.
    expect(avatars.avatars[0]?.kind).toBe('initials');
    expect(core.http.requests.length).toBeGreaterThan(0);
    must(await core.client.call('repos.close', { repoId }));
  });
});
