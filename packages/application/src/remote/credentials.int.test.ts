/**
 * The credential request flow end to end: git (fetch, clone, ls-remote) talks smart HTTP to a
 * local server that demands Basic authentication; prompts travel through the real askpass
 * bridge to `credential.requested` events and the test answers with `respond`. Only loopback,
 * obviously fake credentials.
 */
import { basename, dirname, join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { secret, type Result } from '@git-averse/kernel';

import { startHttpGitServer, type LocalHttpGitServer } from './__fixtures__/http-server.js';
import { openRemoteStack, otherClone, type RemoteStack } from './__fixtures__/real.js';
import type { CredentialRequestEvent, CredentialResponse } from './credential-flow.js';

const user = 'tester';
const password = 'fake-token-not-a-secret';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

function ok<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

interface Setup {
  readonly s: RemoteStack;
  readonly server: LocalHttpGitServer;
  readonly url: string;
  readonly prompts: CredentialRequestEvent[];
  /** Answers every prompt with `answer(event)` (`undefined`: leave it waiting). */
  answerWith(answer: (e: CredentialRequestEvent) => CredentialResponse | null | undefined): void;
}

async function setup(o: { credentialTimeoutMs?: number } = {}): Promise<Setup> {
  const s = await openRemoteStack(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .remote('origin'),
    o,
  );
  cleanups.push(() => s.dispose());
  const bare = s.repo.remotes['origin'] ?? '';
  const server = await startHttpGitServer({
    git: env.git,
    root: dirname(bare),
    env: env.env,
    user,
    password,
  });
  cleanups.push(() => server.close());
  const url = `${server.url}/${basename(bare)}`;
  await s.git(['remote', 'set-url', 'origin', url]);
  const prompts: CredentialRequestEvent[] = [];
  let answer: (e: CredentialRequestEvent) => CredentialResponse | null | undefined = () =>
    undefined;
  s.remote.credentials.events.on('credential.requested', (e) => {
    prompts.push(e);
    const a = answer(e);
    if (a !== undefined) s.remote.credentials.respond(e.requestId, a);
  });
  return {
    s,
    server,
    url,
    prompts,
    answerWith: (f) => {
      answer = f;
    },
  };
}

describe('credential request flow over real askpass', () => {
  it('asks once per host (user name + password in one answer) and the fetch succeeds', async () => {
    const t = await setup();
    const other = await otherClone(t.s, t.s.repo.remotes['origin'] ?? '');
    const theirs = await other.commitAndPush({ 'b.txt': 'b\n' });
    t.answerWith(() => ({ username: user, password: secret(password) }));
    const r = ok(await t.s.remote.fetch.fetch(t.s.session));
    expect(r.updates.map((u) => u.to)).toEqual([theirs]);
    expect(t.prompts).toHaveLength(1);
    expect(t.prompts[0]).toMatchObject({ kind: 'username', operation: 'fetch', host: '127.0.0.1' });
    expect(JSON.stringify(t.prompts)).not.toContain(password);
    expect(t.server.requests.some((x) => x.authenticated)).toBe(true);
    const logged = JSON.stringify(t.s.session.logger.records);
    expect(logged).not.toContain(password);
  });

  it('a wrong password fails with AuthFailed', async () => {
    const t = await setup();
    t.answerWith(() => ({ username: user, password: secret('fake-wrong-password') }));
    const r = await t.s.remote.fetch.fetch(t.s.session);
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('AuthFailed');
      expect(JSON.stringify(r.error)).not.toContain('fake-wrong-password');
    }
  });

  it('declining fails with AuthFailed', async () => {
    const t = await setup();
    t.answerWith(() => null);
    const r = await t.s.remote.fetch.fetch(t.s.session);
    expect(!r.ok && r.error.code).toBe('AuthFailed');
  });

  it('an unanswered prompt times out, is declined and the fetch fails', async () => {
    const t = await setup({ credentialTimeoutMs: 300 });
    const outcomes: string[] = [];
    t.s.remote.credentials.events.on('credential.resolved', (e) => outcomes.push(e.outcome));
    const r = await t.s.remote.fetch.fetch(t.s.session);
    expect(!r.ok && r.error.code).toBe('AuthFailed');
    expect(outcomes).toContain('timedOut');
  });

  it('remembered answers serve later operations without asking', async () => {
    const t = await setup();
    t.answerWith(() => ({ username: user, password: secret(password), remember: 'session' }));
    ok(await t.s.remote.fetch.fetch(t.s.session));
    const asked = t.prompts.length;
    ok(await t.s.remote.remotes.lsRemote(t.s.session, 'origin'));
    ok(await t.s.remote.fetch.fetch(t.s.session));
    expect(t.prompts.length).toBe(asked);
    expect(t.s.remote.credentials.remembered()).toEqual(['host:127.0.0.1']);
    ok(await t.s.remote.credentials.forgetAll());
    expect(t.s.remote.credentials.remembered()).toEqual([]);
  });

  it('clones over HTTP with prompted credentials', async () => {
    const t = await setup();
    t.answerWith(() => ({ username: user, password: secret(password) }));
    const dest = join(t.s.repo.path, '..', 'http-clone');
    const r = ok(await t.s.remote.clone.clone(t.url, dest));
    expect(r.kinds).toEqual(['full']);
    expect(t.prompts[0]?.operation).toBe('clone');
    expect(await t.s.git(['rev-parse', 'HEAD'], dest)).toBe(await t.s.git(['rev-parse', 'HEAD']));
  });

  it('pushes over HTTP with prompted credentials', async () => {
    const t = await setup();
    t.answerWith(() => ({ username: user, password: secret(password) }));
    await t.s.git(['commit', '-q', '--allow-empty', '-m', 'empty']);
    ok(await t.s.remote.push.push(t.s.session));
    expect(t.prompts[0]?.operation).toBe('push');
  });
});
