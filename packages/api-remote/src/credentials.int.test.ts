/**
 * The credential request flow through the API: git talks smart HTTP to a local server (127.0.0.1,
 * ephemeral port) that demands Basic authentication with one obviously fake user/password pair;
 * prompts travel through the real askpass bridge to `credential.requested` events and the test
 * answers with the `credential.respond` method, over both transports. Nothing leaves loopback.
 */
import { basename, dirname, join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { startHttpGitServer, type LocalHttpGitServer } from './__fixtures__/http-server.js';
import {
  bootRemote,
  codeOf,
  must,
  transportKinds,
  type RemoteRig,
  type TransportKind,
} from './__fixtures__/rig.js';
import type { CredentialRequestDto } from './schemas.js';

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

type Answer =
  | { username?: string; password?: string; remember?: 'session' | 'never' }
  | { accept: boolean }
  | null;

interface Setup {
  readonly r: RemoteRig;
  readonly server: LocalHttpGitServer;
  readonly url: string;
  readonly prompts: CredentialRequestDto[];
  /** Answers every prompt through `credential.respond` (`undefined`: leave it waiting). */
  answerWith(f: (e: CredentialRequestDto) => Answer | undefined): void;
}

async function setup(
  kind: TransportKind,
  o: { credentialTimeoutMs?: number } = {},
): Promise<Setup> {
  const r = await bootRemote(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .remote('origin'),
    kind,
    o,
  );
  cleanups.push(() => r.dispose());
  const bare = r.bare();
  const server = await startHttpGitServer({
    git: env.git,
    root: dirname(bare),
    env: env.env,
    user,
    password,
  });
  cleanups.push(() => server.close());
  const url = `${server.url}/${basename(bare)}`;
  await r.git(['remote', 'set-url', 'origin', url]);
  const prompts: CredentialRequestDto[] = [];
  let answer: (e: CredentialRequestDto) => Answer | undefined = () => undefined;
  r.client.on('credential.requested', (e) => {
    prompts.push(e);
    const a = answer(e);
    if (a !== undefined) {
      void r.client.call('credential.respond', { requestId: e.requestId, answer: a });
    }
  });
  return {
    r,
    server,
    url,
    prompts,
    answerWith: (f) => {
      answer = f;
    },
  };
}

describe.each(Object.keys(transportKinds) as TransportKind[])('credentials over %s', (kind) => {
  it('asks once per host (user name and password in one answer) and the fetch succeeds', async () => {
    const t = await setup(kind);
    t.answerWith(() => ({ username: user, password }));
    const res = must(await t.r.client.call('fetch.run', { repoId: t.r.repoId }));
    expect(res.value.updates).toEqual([]);
    expect(t.prompts).toHaveLength(1);
    expect(t.prompts[0]).toMatchObject({
      kind: 'username',
      operation: 'fetch',
      host: '127.0.0.1',
      repoId: t.r.repoId,
    });
    expect(t.server.requests.some((x) => x.authenticated)).toBe(true);
    // The secret never appears in what clients saw, nor in the logs.
    expect(JSON.stringify(t.r.events)).not.toContain(password);
    expect(JSON.stringify(t.r.stack.session.logger.records)).not.toContain(password);
  });

  it('a wrong password fails with AuthFailed and the error does not echo it', async () => {
    const t = await setup(kind);
    t.answerWith(() => ({ username: user, password: 'fake-wrong-password' }));
    const res = await t.r.client.call('fetch.run', { repoId: t.r.repoId });
    expect(codeOf(res)).toBe('AuthFailed');
    expect(JSON.stringify(res)).not.toContain('fake-wrong-password');
    expect(JSON.stringify(t.r.stack.session.logger.records)).not.toContain('fake-wrong-password');
  });

  it('declining fails with AuthFailed and resolves the prompt as declined', async () => {
    const t = await setup(kind);
    t.answerWith(() => null);
    expect(codeOf(await t.r.client.call('fetch.run', { repoId: t.r.repoId }))).toBe('AuthFailed');
    expect(t.r.events.find((e) => e.name === 'credential.resolved')?.payload).toMatchObject({
      outcome: 'declined',
    });
  });

  it('an unanswered prompt times out, is declined and the fetch fails', async () => {
    const t = await setup(kind, { credentialTimeoutMs: 300 });
    expect(codeOf(await t.r.client.call('fetch.run', { repoId: t.r.repoId }))).toBe('AuthFailed');
    expect(
      t.r.events.some(
        (e) =>
          e.name === 'credential.resolved' &&
          (e.payload as { outcome: string }).outcome === 'timedOut',
      ),
    ).toBe(true);
    // A late answer to the expired request is NotFound.
    const id = t.prompts[0]?.requestId ?? '';
    expect(
      codeOf(await t.r.client.call('credential.respond', { requestId: id, answer: null })),
    ).toBe('NotFound');
  });

  it('cancelling the fetch while the prompt is open declines the prompt', async () => {
    const t = await setup(kind);
    const pending = t.r.client.call(
      'fetch.run',
      { repoId: t.r.repoId },
      { requestId: 'cancel-while-asking' },
    );
    await expect.poll(() => t.prompts.length, { timeout: 10_000 }).toBe(1);
    t.r.client.cancel('cancel-while-asking');
    expect(codeOf(await pending)).toBe('Cancelled');
    await expect
      .poll(
        () =>
          t.r.events.some(
            (e) =>
              e.name === 'credential.resolved' &&
              (e.payload as { outcome: string }).outcome === 'cancelled',
          ),
        { timeout: 10_000 },
      )
      .toBe(true);
    expect(must(await t.r.client.call('credential.pending', {})).requests).toEqual([]);
  });

  it('remember: session serves later operations without asking; forgetAll clears it', async () => {
    const t = await setup(kind);
    t.answerWith(() => ({ username: user, password, remember: 'session' }));
    must(await t.r.client.call('fetch.run', { repoId: t.r.repoId }));
    const asked = t.prompts.length;
    must(await t.r.client.call('remote.refs', { repoId: t.r.repoId, remote: 'origin' }));
    must(await t.r.client.call('fetch.run', { repoId: t.r.repoId }));
    expect(t.prompts.length).toBe(asked);
    expect(must(await t.r.client.call('credential.remembered', {})).keys).toEqual([
      'host:127.0.0.1',
    ]);
    must(await t.r.client.call('credential.forgetAll', {}));
    expect(must(await t.r.client.call('credential.remembered', {})).keys).toEqual([]);
  });

  it('clones over HTTP with prompted credentials (the prompt has no repository, every connection sees it)', async () => {
    const t = await setup(kind);
    t.answerWith(() => ({ username: user, password }));
    const dest = join(t.r.stack.repo.path, '..', `http-clone-${kind}`);
    const res = must(await t.r.client.call('clone.run', { url: t.url, dest }));
    expect(res.kinds).toEqual(['full']);
    expect(t.prompts[0]).toMatchObject({ operation: 'clone' });
    expect(t.prompts[0]?.repoId).toBeUndefined();
    expect(await t.r.git(['rev-parse', 'HEAD'], dest)).toBe(await t.r.git(['rev-parse', 'HEAD']));
  });

  it('pushes over HTTP with prompted credentials', async () => {
    const t = await setup(kind);
    t.answerWith(() => ({ username: user, password }));
    await t.r.git(['commit', '-q', '--allow-empty', '-m', 'empty']);
    must(await t.r.client.call('push.run', { repoId: t.r.repoId }));
    expect(t.prompts[0]?.operation).toBe('push');
  });

  it('remote.refs by URL asks for credentials too', async () => {
    const t = await setup(kind);
    t.answerWith(() => ({ username: user, password }));
    const res = must(await t.r.client.call('remote.refs', { remote: t.url, heads: true }));
    expect(res.refs.map((x) => x.name)).toContain('refs/heads/main');
    expect(t.prompts[0]).toMatchObject({ operation: 'lsRemote' });
  });
});
