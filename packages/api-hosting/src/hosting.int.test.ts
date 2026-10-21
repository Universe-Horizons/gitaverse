/**
 * End to end through the API, over both transports, against real git and local bare
 * repositories that stand in for the hosting service (an in-memory fake world speaks the
 * provider port): accounts and OAuth events, pull request listing, checkout of same-repository,
 * fork and deleted-fork pull requests and into a new worktree, rollback and undo, branch from
 * issue, decorations, cancellation, and the guarantee that no token crosses the wire.
 */
/* eslint-disable @typescript-eslint/no-explicit-any, @typescript-eslint/no-unsafe-assignment, @typescript-eslint/no-unsafe-member-access, @typescript-eslint/no-unsafe-call --
   Wire replies are inspected structurally here; the typed contract is the schemas, which
   schemas.test.ts, schemas.prop.test.ts and api-hosting.type.test.ts cover. */
import { existsSync } from 'node:fs';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import {
  bootHosting,
  codeOf,
  must,
  transportKinds,
  type HostingRig,
  type TransportKind,
} from './__fixtures__/rig.js';
import { annToken, host, oauthEndpoints } from './__fixtures__/unit-rig.js';
import type { HostingMethodName } from './schemas.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const rigs: HostingRig[] = [];
afterEach(async () => {
  for (const r of rigs.splice(0)) await r.dispose();
});

async function open(kind: TransportKind = 'in-process'): Promise<HostingRig> {
  const rig = await bootHosting(env, kind);
  rigs.push(rig);
  return rig;
}

type Reply =
  | { ok: true; value: Record<string, any> }
  | { ok: false; error: { code: string; message: { fallback: string }; details?: any } };

/** Calls a repository method. */
function call(rig: HostingRig, method: HostingMethodName, params: Record<string, unknown> = {}) {
  return rig.client.call(
    method as never,
    { repoId: rig.repoId, ...params } as never,
  ) as Promise<Reply>;
}

/** Calls a method without a repository. */
function callApp(rig: HostingRig, method: HostingMethodName, params: Record<string, unknown> = {}) {
  return rig.client.call(method as never, params as never) as Promise<Reply>;
}

const connect = async (rig: HostingRig) =>
  must(await callApp(rig, 'hosting.account.connect', { providerId: 'fake', token: annToken }));

/** Undoes the last `n` journal entries. */
async function undo(rig: HostingRig, n: number): Promise<void> {
  for (let i = 0; i < n; i++) must(await rig.stack.undo());
}

const head = (r: HostingRig) => r.git(['rev-parse', 'HEAD']);
const branchOf = (r: HostingRig) => r.git(['symbolic-ref', '--short', 'HEAD']);
const upstreamOf = (r: HostingRig, b: string) =>
  r.git(['rev-parse', '--abbrev-ref', `${b}@{upstream}`]).catch(() => '');
const remotesOf = async (r: HostingRig) =>
  (await r.git(['remote'])).split('\n').filter((x) => x.length > 0);

describe.each(Object.keys(transportKinds) as TransportKind[])('hosting flows over %s', (kind) => {
  it('connects an account, lists pull requests and answers hosted remotes', async () => {
    const rig = await open(kind);
    const connected = await connect(rig);
    expect(connected['account']).toMatchObject({ login: 'ann', host });
    await eventually(() => rig.events.some((e) => e.name === 'account.connected'));

    const remotes = must(await call(rig, 'hosting.remote.list'));
    expect(remotes['remotes']).toEqual([
      expect.objectContaining({
        remote: 'origin',
        providerId: 'fake',
        accountId: connected['account'].id,
      }),
    ]);
    const all = must(await call(rig, 'hosting.pull.list'));
    expect(all['items'].map((p: { title: string }) => p.title)).toEqual([
      'Same repo',
      'From fork',
      'Deleted fork',
    ]);
    const mine = must(await call(rig, 'hosting.pull.list', { filter: 'mine' }));
    expect(mine['items'].map((p: { number: number }) => p.number)).toEqual([1]);
    const paged = must(await call(rig, 'hosting.pull.list', { perPage: 2 }));
    expect(paged['items']).toHaveLength(2);
    expect(paged['nextCursor']).toBe('2');
  });

  it('checks out a same-repository pull request; each journal entry undoes it', async () => {
    const rig = await open(kind);
    await connect(rig);
    const before = await rig.stack.state();
    const r = must(await call(rig, 'hosting.pull.checkout', { number: 1 }));
    expect(r['checkout']).toMatchObject({
      branch: 'feature',
      remote: 'origin',
      addedRemote: false,
      startPoint: 'origin/feature',
      tracking: true,
    });
    expect(r['opId']).toMatch(/^c\d+:|.+/);
    expect(await head(rig)).toBe(rig.shas.feature);
    expect(await branchOf(rig)).toBe('feature');
    expect(await upstreamOf(rig, 'feature')).toBe('origin/feature');
    const ids = r['journalEntryIds'] as string[];
    expect(ids.length).toBeGreaterThanOrEqual(2);
    await undo(rig, ids.length);
    expect(await branchOf(rig)).toBe('main');
    expect(await rig.stack.state()).toEqual(before);
  });

  it('checks out a fork pull request: adds the fork remote and tracks it; undo removes both', async () => {
    const rig = await open(kind);
    await connect(rig);
    const before = await rig.stack.state();
    const r = must(await call(rig, 'hosting.pull.checkout', { number: 2 }));
    expect(r['checkout']).toMatchObject({
      branch: 'bob-fix',
      remote: 'bob',
      addedRemote: true,
      tracking: true,
    });
    expect(await remotesOf(rig)).toEqual(['bob', 'origin']);
    expect(await head(rig)).toBe(rig.shas.fix);
    expect(await upstreamOf(rig, 'bob-fix')).toBe('bob/fix');
    await undo(rig, (r['journalEntryIds'] as string[]).length);
    expect(await remotesOf(rig)).toEqual(['origin']);
    expect(await rig.stack.state()).toEqual(before);
  });

  it('checks out a pull request whose fork was deleted through its PR ref', async () => {
    const rig = await open(kind);
    await connect(rig);
    const r = must(await call(rig, 'hosting.pull.checkout', { number: 3 }));
    expect(r['checkout']).toMatchObject({ branch: 'old', startPoint: 'origin/pr/3' });
    expect(await head(rig)).toBe(rig.shas.gone);
  });

  it('checks out into a new worktree and leaves the main worktree alone', async () => {
    const rig = await open(kind);
    await connect(rig);
    const before = await head(rig);
    const path = join(rig.stack.repo.path, '..', `wt-pr-2-${kind}`);
    const r = must(
      await call(rig, 'hosting.pull.checkout', { number: 2, mode: 'worktree', worktreePath: path }),
    );
    expect(r['checkout'].worktreePath).toBe(path);
    expect(existsSync(join(path, 'fix.txt'))).toBe(true);
    expect(await head(rig)).toBe(before);
    expect(await rig.git(['worktree', 'list', '--porcelain'])).toContain(
      'branch refs/heads/bob-fix',
    );
  });

  it('a refused switch (local changes) rolls the fork remote back; autostash then succeeds', async () => {
    const rig = await open(kind);
    await connect(rig);
    await writeFile(join(rig.stack.repo.path, 'a.txt'), 'local edit\n');
    const refused = await call(rig, 'hosting.pull.checkout', { number: 2 });
    expect(['UnstagedChanges', 'WouldOverwrite', 'PreconditionFailed']).toContain(codeOf(refused));
    expect(await remotesOf(rig)).toEqual(['origin']);
    const ok = must(await call(rig, 'hosting.pull.checkout', { number: 2, policy: 'autostash' }));
    expect(ok['checkout'].branch).toBe('bob-fix');
  });

  it('a name taken by an unrelated branch is refused and nothing stays behind', async () => {
    const rig = await open(kind);
    await connect(rig);
    await rig.git(['branch', 'bob-fix', 'main']);
    await rig.git(['branch', 'pr/2', 'main']);
    const r = await call(rig, 'hosting.pull.checkout', { number: 2 });
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details).toMatchObject({ reason: 'branchExists' });
    expect(await remotesOf(rig)).toEqual(['origin']);
    expect(await branchOf(rig)).toBe('main');
    // An explicit name is the way out.
    const ok = must(
      await call(rig, 'hosting.pull.checkout', { number: 2, branchName: 'review-2' }),
    );
    expect(ok['checkout'].branch).toBe('review-2');
  });

  it('refuses an invalid explicit branch name before anything happens', async () => {
    const rig = await open(kind);
    await connect(rig);
    const r = await call(rig, 'hosting.pull.checkout', { number: 2, branchName: 'a..b' });
    expect(codeOf(r)).toBe('InvalidArgument');
    expect(await remotesOf(rig)).toEqual(['origin']);
  });

  it('creates a branch from an issue (journaled, linked) and switches to it', async () => {
    const rig = await open(kind);
    await connect(rig);
    const before = await rig.stack.state();
    const name = must(await call(rig, 'hosting.issue.branchName', { number: 42 }));
    expect(name['name']).toBe('fix/42-crash-on-start');
    const r = must(
      await call(rig, 'hosting.issue.createBranch', { number: 42, checkout: 'refuse' }),
    );
    expect(r).toMatchObject({ branch: 'fix/42-crash-on-start', linked: true });
    expect(typeof r['journalEntryId']).toBe('string');
    expect(await branchOf(rig)).toBe('fix/42-crash-on-start');
    const deco = must(await call(rig, 'hosting.decorations.refresh'));
    expect(deco['issueLinks']['fix/42-crash-on-start']).toMatchObject({ number: 42, key: '#42' });
    must(await rig.stack.undo());
    expect(await rig.stack.state()).toEqual(before);
    // Same name again after the undo works; creating it twice does not.
    must(await call(rig, 'hosting.issue.createBranch', { number: 42 }));
    expect(codeOf(await call(rig, 'hosting.issue.createBranch', { number: 42 }))).toBe(
      'PreconditionFailed',
    );
  });

  it('decorations and CI status reflect the hosting service', async () => {
    const rig = await open(kind);
    await connect(rig);
    const ci = must(await call(rig, 'hosting.ci.status', { ref: rig.shas.feature }));
    expect(ci['status']).toMatchObject({ state: 'success', checks: [{ name: 'build' }] });
    const deco = must(await call(rig, 'hosting.decorations.refresh'));
    // Only pull requests whose head lives in the base repository decorate local branches.
    expect(deco['entries'].map((e: { branch: string }) => e.branch)).toEqual(['feature']);
    expect(deco['ci'][rig.shas.feature]).toMatchObject({ state: 'success' });
  });

  it('issues round trip: create, update, list and the tracker setting', async () => {
    const rig = await open(kind);
    await connect(rig);
    const created = must(
      await call(rig, 'hosting.issue.create', { title: 'Ünïcode 🚀', body: 'a\r\nb' }),
    )['issue'];
    expect(created).toMatchObject({
      title: 'Ünïcode 🚀',
      body: 'a\r\nb',
      author: { login: 'ann' },
    });
    must(await call(rig, 'hosting.issue.update', { number: created.number, state: 'closed' }));
    const open1 = must(await call(rig, 'hosting.issue.list'));
    expect(open1['items'].map((i: { number: number }) => i.number)).toEqual([42]);
    const all = must(await call(rig, 'hosting.issue.list', { state: 'all' }));
    expect(all['items']).toHaveLength(2);
    must(await call(rig, 'hosting.tracker.set', { config: { kind: 'none' } }));
    expect(codeOf(await call(rig, 'hosting.issue.list'))).toBe('PreconditionFailed');
    must(await call(rig, 'hosting.tracker.clear'));
    expect(must(await call(rig, 'hosting.issue.list'))).toBeTruthy();
  });

  it('merges a pull request through the API (server side only: the repository is untouched)', async () => {
    const rig = await open(kind);
    await connect(rig);
    const before = await rig.stack.state();
    const r = must(
      await call(rig, 'hosting.pull.merge', {
        number: 1,
        method: 'squash',
        expectedHeadSha: rig.shas.feature,
      }),
    );
    expect(r['merged']).toBe(true);
    expect(await rig.stack.state()).toEqual(before);
    expect(codeOf(await call(rig, 'hosting.pull.merge', { number: 1, method: 'squash' }))).toBe(
      'PreconditionFailed',
    );
  });

  it('OAuth: PKCE flow events cross the transport and no secret does', async () => {
    const rig = await open(kind);
    rig.http.route(
      { method: 'POST', url: oauthEndpoints.tokenUrl },
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          access_token: annToken,
          refresh_token: 'fake-refresh-0007',
          scope: 'repo',
        }),
      },
    );
    const started = must(
      await callApp(rig, 'hosting.oauth.start', { providerId: 'fake', owners: ['acme'] }),
    );
    const state = new URL(started['flow'].authorizeUrl as string).searchParams.get('state') ?? '';
    await rig.loopback.last.deliver({ state, code: 'fake-code-0042' });
    await eventually(() => rig.events.some((e) => e.name === 'oauth.completed'));
    const names = rig.events.map((e) => e.name);
    expect(names.indexOf('oauth.started')).toBeLessThan(names.indexOf('oauth.completed'));
    const accounts = must(await callApp(rig, 'hosting.account.list'));
    expect(accounts['accounts'][0]).toMatchObject({
      login: 'ann',
      auth: 'oauth',
      owners: ['acme'],
    });
    const wire = JSON.stringify([rig.events, started, accounts]);
    for (const secret of [annToken, 'fake-refresh-0007', 'fake-code-0042']) {
      expect(wire).not.toContain(secret);
    }
  });

  it('cancelling a long provider call answers Cancelled and the group stays usable', async () => {
    const rig = await open(kind);
    await connect(rig);
    let release!: () => void;
    rig.world.gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const pending = rig.client.call('hosting.pull.list' as never, { repoId: rig.repoId } as never, {
      requestId: 'slow-1',
    }) as Promise<Reply>;
    await eventually(() => rig.world.callsOf('pullRequests.list').length === 1);
    rig.client.cancel('slow-1');
    expect(codeOf(await pending)).toBe('Cancelled');
    release();
    rig.world.gate = undefined;
    expect(must(await call(rig, 'hosting.pull.list'))).toBeTruthy();
  });

  it('errors keep their codes and details across the transport', async () => {
    const rig = await open(kind);
    await connect(rig);
    expect(codeOf(await call(rig, 'hosting.pull.get', { number: 404 }))).toBe('NotFound');
    expect(codeOf(await call(rig, 'hosting.pull.get', { number: 0 }))).toBe('InvalidArgument');
    rig.world.rateLimit(12_000);
    const r = await call(rig, 'hosting.pull.list');
    expect(codeOf(r)).toBe('Io');
    expect(!r.ok && r.error).toMatchObject({
      retryable: true,
      details: { reason: 'rateLimited', retryAfterMs: 12_000 },
    });
    // The rate limit opened the circuit: the next call fails fast without reaching the service.
    const calls = rig.world.calls.length;
    expect(codeOf(await call(rig, 'hosting.pull.list'))).toBe('Io');
    expect(rig.world.calls.length).toBe(calls);
    await eventually(() => rig.events.some((e) => e.name === 'circuit.opened'));
  });
});
