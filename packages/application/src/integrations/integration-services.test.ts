import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';
import {
  FakeClock,
  FakeHttpClient,
  InMemoryDocumentStore,
  RecordingLogger,
} from '@git-averse/testing';

import { FakeHostingWorld, fakeProviderFactory } from './__fixtures__/fake-hosting.js';
import { FakeRepo } from './__fixtures__/fake-repo.js';
import { FakeLoopback, MemoryCredentialStore, SequenceRandom, must } from './__fixtures__/fakes.js';
import { createIntegrationServices } from './integration-services.js';

const base = { host: 'fake.example', owner: 'acme', name: 'app' };
const token = secret('fake-token-svc-1');

function setup(o: { oauth?: boolean } = {}) {
  const world = new FakeHostingWorld();
  world.addUser('ann', token);
  world.addRepo('acme', 'app');
  world.addPull(base, {
    number: 1,
    head: {
      ref: 'feature',
      sha: 'b'.repeat(40),
      repo: base,
      cloneUrl: 'https://fake.example/acme/app.git',
    },
  });
  world.addIssue(base, { number: 5, title: 'Login fails', labels: ['bug'] });
  const repo = new FakeRepo().addRemote('origin', 'https://fake.example/acme/app.git');
  repo.serverBranches.set('https://fake.example/acme/app.git', { feature: 'b' });
  const http = new FakeHttpClient();
  const clock = new FakeClock();
  const created: string[] = [];
  const services = createIntegrationServices({
    http,
    clock,
    logger: new RecordingLogger(),
    store: new InMemoryDocumentStore(),
    tokens: new MemoryCredentialStore(),
    random: new SequenceRandom(),
    loopback: new FakeLoopback(),
    ...(o.oauth === true ? { oauthClients: () => ({ clientId: 'fake-client' }) } : {}),
    remotes: { ...repo.deps.remotes, list: repo.deps.remoteList.list } as never,
    fetch: repo.deps.fetch,
    branches: {
      create: (_s: unknown, name: string) => {
        created.push(name);
        return Promise.resolve({
          ok: true,
          value: {
            opId: 'o',
            value: { ref: `refs/heads/${name}`, oid: '1'.repeat(40) },
            warnings: [],
          },
        });
      },
      checkout: repo.deps.branches.checkout,
      setUpstream: repo.deps.branches.setUpstream,
    } as never,
    worktrees: repo.deps.worktrees,
    providers: [
      fakeProviderFactory(world, {
        oauth: {
          authorizeUrl: 'https://fake.example/authorize',
          tokenUrl: 'https://fake.example/token',
          scopes: ['repo'],
        },
      }),
    ],
    breaker: { failureThreshold: 2 },
    oauthTimeoutMs: 1000,
  });
  return { world, repo, http, clock, services, created, s: repo.session };
}

describe('createIntegrationServices', () => {
  it('wires accounts, matching, PRs, issues, branch-from-issue and decorations end to end', async () => {
    const t = setup();
    const account = must(await t.services.accounts.connect({ providerId: 'fake', token }));
    expect(must(await t.services.matcher.primary(t.s)).account?.id).toBe(account.id);
    expect(
      must(await t.services.pullRequests.list(t.s, { filter: 'all' })).items.map((p) => p.number),
    ).toEqual([1]);
    const checkout = must(await t.services.pullRequests.checkout(t.s, 1));
    expect(checkout.branch).toBe('feature');
    const issue = must(await t.services.issues.get(t.s, 5));
    const tracker = must(await t.services.issues.tracker(t.s));
    if (tracker === null) throw new Error('tracker');
    const b = must(
      await t.services.branchFromIssue.create(t.s, {
        issue,
        repo: tracker.repo,
        providerId: tracker.providerId,
      }),
    );
    expect(b.branch).toBe('fix/5-login-fails');
    expect(t.created).toEqual(['fix/5-login-fails']);
    const deco = t.services.decorationsFor(t.s);
    expect(t.services.decorationsFor(t.s)).toBe(deco);
    await t.services.refreshDecorations(t.s);
    expect(deco.snapshot.entries.map((e) => e.pullRequest.number)).toEqual([1]);
    expect(Object.keys(deco.snapshot.issueLinks)).toEqual(['fix/5-login-fails']);
    t.services.forgetDecorations(t.s);
    expect(t.services.decorationsFor(t.s)).not.toBe(deco);
  });

  it('a failed refresh keeps the previous snapshot; dispose is idempotent and stops updates', async () => {
    const t = setup();
    const deco = t.services.decorationsFor(t.s);
    t.repo.remotes.splice(0);
    await t.services.refreshDecorations(t.s);
    expect(deco.snapshot.entries).toEqual([]);
    t.repo.addRemote('origin', 'https://fake.example/acme/app.git');
    t.services.dispose();
    t.services.dispose();
    await t.services.refreshDecorations(t.s);
    expect(t.services.decorationsFor(t.s).snapshot.entries).toEqual([]);
  });

  it('OAuth flows run through the wired services and dispose cancels them', async () => {
    const t = setup({ oauth: true });
    const flow = must(await t.services.oauth.start({ providerId: 'fake' }));
    t.services.dispose();
    const r = await flow.result;
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    const u = setup();
    expect((await u.services.oauth.start({ providerId: 'fake' })).ok).toBe(false);
  });

  it('expired OAuth tokens are refreshed through the OAuth service', async () => {
    const t = setup({ oauth: true });
    const fresh = 'fake-token-svc-fresh';
    t.world.addUser('ann2', secret(fresh));
    t.http.route(
      { method: 'POST', url: 'https://fake.example/token' },
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ access_token: fresh, expires_in: 3600 }),
      },
    );
    const account = must(
      await t.services.accounts.connect({
        providerId: 'fake',
        token,
        refreshToken: secret('fake-refresh-svc'),
        expiresAt: t.clock.now() + 1000,
      }),
    );
    expect(must(await t.services.accounts.token(account))).toBe(fresh);
  });
});
