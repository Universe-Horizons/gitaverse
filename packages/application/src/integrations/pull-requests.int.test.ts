/**
 * Integration and end-to-end tests of integration-core on real git: pull request checkout
 * (same repository, fork, deleted fork through the PR ref, new worktree) against local bare
 * repositories that stand in for the hosting service (`url.<path>.insteadOf` maps the hosted
 * HTTPS URLs to them), rollback of an added fork remote, branch from issue, and the full flow
 * account → PR list → checkout → decorations through `createIntegrationServices` with the real
 * remote and local services. No network: the provider is the in-memory fake.
 */
import { existsSync } from 'node:fs';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { realClock } from '@git-averse/application-testing';
import { RefDecorator } from '@git-averse/domain';
import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { secret, type Result } from '@git-averse/kernel';
import { FakeHttpClient, InMemoryDocumentStore } from '@git-averse/testing';

import { openRemoteStack, otherClone, type RemoteStack } from '../remote/__fixtures__/real.js';

import { FakeHostingWorld, fakeProviderFactory } from './__fixtures__/fake-hosting.js';
import { MemoryCredentialStore, SequenceRandom } from './__fixtures__/fakes.js';
import { createIntegrationServices, type IntegrationServices } from './integration-services.js';
import { remotePortRefFetcher } from './ref-fetcher.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const disposers: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const d of disposers.splice(0).reverse()) await d();
});

function ok<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

function code(r: Result<unknown>): string {
  if (r.ok) throw new Error('expected Err');
  return r.error.code;
}

const host = 'fake.example';
const baseId = { host, owner: 'acme', name: 'app' };
const forkId = { host, owner: 'bob', name: 'app' };
const originUrl = `https://${host}/acme/app.git`;
const forkUrl = `https://${host}/bob/app.git`;
const token = secret('fake-token-int-ann');

interface World {
  readonly s: RemoteStack;
  readonly world: FakeHostingWorld;
  readonly services: IntegrationServices;
  readonly shas: { feature: string; fix: string; gone: string };
  readonly forkPath: string;
  git(args: readonly string[], cwd?: string): Promise<string>;
}

/**
 * A repository whose `origin` is `https://fake.example/acme/app.git` (rewritten to a local bare
 * repository), with `feature` pushed there, a fork `bob/app` with `fix`, and `refs/pull/3/head`
 * on origin for a PR whose fork was deleted.
 */
async function open(): Promise<World> {
  const s = await openRemoteStack(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .remote('origin'),
  );
  disposers.push(() => s.dispose());
  const originPath = s.repo.remotes['origin'];
  if (originPath === undefined) throw new Error('no origin');
  forks++;
  const forkPath = join(s.repo.path, '..', `fork-bob-${String(forks)}.git`);
  await s.git(['clone', '-q', '--bare', originPath, forkPath]);
  await s.git(['config', `url.${originPath}.insteadOf`, originUrl]);
  await s.git(['config', `url.${forkPath}.insteadOf`, forkUrl]);
  await s.git(['remote', 'set-url', 'origin', originUrl]);

  const other = await otherClone(s, originPath);
  const feature = await other.commitAndPush({ 'feature.txt': 'f\n' }, 'refs/heads/feature');
  await other.git(['checkout', '-q', 'main']);
  const gone = await other.commitAndPush({ 'gone.txt': 'g\n' }, 'refs/pull/3/head');
  const forkClone = await otherClone(s, forkPath, 'bob');
  const fix = await forkClone.commitAndPush({ 'fix.txt': 'x\n' }, 'refs/heads/fix');

  const world = new FakeHostingWorld(host);
  world.addUser('ann', token);
  world.addRepo('acme', 'app', { httpsCloneUrl: originUrl });
  world.addRepo('bob', 'app', { fork: true, parent: baseId, httpsCloneUrl: forkUrl });
  world.addPull(baseId, {
    number: 1,
    title: 'Same repo',
    author: { login: 'ann' },
    head: { ref: 'feature', sha: feature, repo: baseId, cloneUrl: originUrl },
  });
  world.addPull(baseId, {
    number: 2,
    title: 'From fork',
    author: { login: 'bob' },
    head: { ref: 'fix', sha: fix, repo: forkId, cloneUrl: forkUrl },
  });
  world.addPull(baseId, {
    number: 3,
    title: 'Deleted fork',
    author: { login: 'carol' },
    head: { ref: 'old', sha: gone, repo: null, cloneUrl: null },
  });
  world.addIssue(baseId, { number: 42, title: 'Crash on start', labels: ['bug'] });
  world.ci.set(feature, {
    sha: feature,
    state: 'success',
    checks: [],
    url: 'https://ci.example/1',
  });

  const services = createIntegrationServices({
    http: new FakeHttpClient(),
    clock: realClock,
    logger: s.session.logger,
    store: new InMemoryDocumentStore(),
    tokens: new MemoryCredentialStore(),
    random: new SequenceRandom(),
    remotes: s.remote.remotes,
    fetch: s.remote.fetch,
    branches: s.services.branch,
    worktrees: s.services.worktree,
    refFetcher: remotePortRefFetcher(s.port),
    providers: [fakeProviderFactory(world)],
  });
  disposers.push(() => {
    services.dispose();
    return Promise.resolve();
  });
  return {
    s,
    world,
    services,
    shas: { feature, fix, gone },
    forkPath,
    git: (args, cwd) => s.git(args, cwd),
  };
}

let forks = 0;

const head = (w: World) => w.git(['rev-parse', 'HEAD']);
const upstreamOf = (w: World, b: string) =>
  w.git(['rev-parse', '--abbrev-ref', `${b}@{upstream}`]).catch(() => '');
const remotesOf = async (w: World) =>
  (await w.git(['remote'])).split('\n').filter((x) => x.length > 0);

describe('PR checkout on real git (F-106)', () => {
  it('same repository: fetches origin, creates the head branch tracking it; undo restores', async () => {
    const w = await open();
    const before = await head(w);
    const r = ok(await w.services.pullRequests.checkout(w.s.session, 1));
    expect(r).toMatchObject({
      branch: 'feature',
      remote: 'origin',
      addedRemote: false,
      startPoint: 'origin/feature',
    });
    expect(await head(w)).toBe(w.shas.feature);
    expect(await w.git(['symbolic-ref', '--short', 'HEAD'])).toBe('feature');
    expect(await upstreamOf(w, 'feature')).toBe('origin/feature');
    expect(r.journalEntryIds).toHaveLength(3);
    // Undo walks back the upstream setting, then the checkout.
    ok(await w.s.undo());
    expect(await upstreamOf(w, 'feature')).toBe('');
    ok(await w.s.undo());
    expect(await head(w)).toBe(before);
    expect(await w.git(['symbolic-ref', '--short', 'HEAD'])).toBe('main');
  });

  it('checking out the same PR again reuses the tracking branch', async () => {
    const w = await open();
    ok(await w.services.pullRequests.checkout(w.s.session, 1));
    ok(await w.s.services.branch.checkout(w.s.session, 'main', { policy: 'refuse' }));
    const again = ok(await w.services.pullRequests.checkout(w.s.session, 1));
    expect(again.reusedBranch).toBe(true);
    expect(await w.git(['symbolic-ref', '--short', 'HEAD'])).toBe('feature');
  });

  it('fork: adds the fork remote with its hosted URL, fetches, and tracks bob/fix', async () => {
    const w = await open();
    const r = ok(await w.services.pullRequests.checkout(w.s.session, 2));
    expect(r).toMatchObject({
      branch: 'bob-fix',
      remote: 'bob',
      addedRemote: true,
      tracking: true,
    });
    expect(await remotesOf(w)).toEqual(['bob', 'origin']);
    expect(await w.git(['config', 'remote.bob.url'])).toBe(forkUrl);
    expect(await head(w)).toBe(w.shas.fix);
    expect(await upstreamOf(w, 'bob-fix')).toBe('bob/fix');
  });

  it('deleted fork: fetches refs/pull/3/head from origin into origin/pr/3', async () => {
    const w = await open();
    const r = ok(await w.services.pullRequests.checkout(w.s.session, 3));
    expect(r).toMatchObject({ branch: 'old', startPoint: 'origin/pr/3', addedRemote: false });
    expect(await w.git(['rev-parse', 'refs/remotes/origin/pr/3'])).toBe(w.shas.gone);
    expect(await head(w)).toBe(w.shas.gone);
  });

  it('worktree mode: a new linked worktree on the PR branch; the main worktree is untouched', async () => {
    const w = await open();
    const before = await head(w);
    const path = join(w.s.repo.path, '..', 'wt-pr-2');
    const r = ok(
      await w.services.pullRequests.checkout(w.s.session, 2, {
        mode: 'worktree',
        worktreePath: path,
      }),
    );
    expect(r.worktreePath).toBe(path);
    expect(existsSync(join(path, 'fix.txt'))).toBe(true);
    expect(await w.git(['rev-parse', 'HEAD'], path)).toBe(w.shas.fix);
    expect(await head(w)).toBe(before);
    const list = await w.git(['worktree', 'list', '--porcelain']);
    expect(list).toContain('branch refs/heads/bob-fix');
  });

  it('rollback: when the fork cannot be fetched, the added remote is removed again', async () => {
    const w = await open();
    await w.git(['config', `url.${join(w.forkPath, 'missing')}.insteadOf`, forkUrl]);
    await w.git(['config', '--unset', `url.${w.forkPath}.insteadOf`]);
    const r = await w.services.pullRequests.checkout(w.s.session, 2);
    expect(r.ok).toBe(false);
    expect(await remotesOf(w)).toEqual(['origin']);
  });

  it('rollback: local changes refuse the switch (UnstagedChanges) and the fork remote goes away', async () => {
    const w = await open();
    await writeFile(join(w.s.repo.path, 'a.txt'), 'local edit\n');
    const r = await w.services.pullRequests.checkout(w.s.session, 2);
    expect(['UnstagedChanges', 'WouldOverwrite', 'PreconditionFailed']).toContain(code(r));
    expect(await remotesOf(w)).toEqual(['origin']);
    expect(await w.git(['for-each-ref', '--format=%(refname)', 'refs/remotes/bob/'])).toBe('');
    const autostash = ok(
      await w.services.pullRequests.checkout(w.s.session, 2, { policy: 'autostash' }),
    );
    expect(autostash.branch).toBe('bob-fix');
  });
});

describe('end to end: account → PR list → checkout → decorations; branch from issue', () => {
  it('runs the whole flow against the fake provider and real git', async () => {
    const w = await open();
    const account = ok(await w.services.accounts.connect({ providerId: 'fake', token }));
    expect(account.login).toBe('ann');
    const mine = ok(await w.services.pullRequests.list(w.s.session, { filter: 'mine' }));
    expect(mine.items.map((p) => p.number)).toEqual([1]);
    const all = ok(await w.services.pullRequests.list(w.s.session));
    expect(all.items.map((p) => p.title)).toEqual(['Same repo', 'From fork', 'Deleted fork']);
    const first = all.items[0];
    if (first === undefined) throw new Error('no PR');
    ok(await w.services.pullRequests.checkout(w.s.session, first));
    expect(await w.git(['symbolic-ref', '--short', 'HEAD'])).toBe('feature');

    await w.services.refreshDecorations(w.s.session);
    const provider = w.services.decorationsFor(w.s.session);
    const refs = ok(await w.s.session.engine.refs.list(w.s.session.info));
    const decorator = new RefDecorator([provider]);
    const headState = {
      kind: 'branch' as const,
      ref: refs.find((r) => r.name === 'refs/heads/feature')?.name,
      oid: refs.find((r) => r.name === 'refs/heads/feature')?.oid,
    };
    const labels = decorator.decorate(refs, headState as never, {
      isVisible: () => true,
      includeHead: true,
    });
    const featureLabels = [...labels.values()].flat().find((l) => l.name === 'feature');
    expect(featureLabels?.decorations.map((d) => d.kind)).toEqual(['pr', 'ci']);
    expect(featureLabels?.decorations[0]?.text).toBe('#1');
  });

  it('branch from issue creates the branch through the journal and records the link', async () => {
    const w = await open();
    ok(await w.services.accounts.connect({ providerId: 'fake', token }));
    const issue = ok(await w.services.issues.get(w.s.session, 42));
    const r = ok(
      await w.services.branchFromIssue.create(w.s.session, {
        issue,
        repo: baseId,
        providerId: 'fake',
        checkout: 'refuse',
      }),
    );
    expect(r.branch).toBe('fix/42-crash-on-start');
    expect(await w.git(['symbolic-ref', '--short', 'HEAD'])).toBe('fix/42-crash-on-start');
    expect(
      ok(await w.services.trackers.links(w.s.session.id))['fix/42-crash-on-start']?.number,
    ).toBe(42);
    ok(await w.s.undo());
    expect(await w.git(['symbolic-ref', '--short', 'HEAD'])).toBe('main');
    const plain = ok(
      await w.services.branchFromIssue.create(w.s.session, {
        issue,
        repo: baseId,
        providerId: 'fake',
        template: '{key}-{title}',
        startPoint: 'main',
      }),
    );
    expect(plain.branch).toBe('42-crash-on-start');
    expect(await w.git(['rev-parse', 'refs/heads/42-crash-on-start'])).toBe(await head(w));
  });
});
