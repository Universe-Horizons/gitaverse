/**
 * Conflict prevention on real repositories (F-098): `merge-tree` checks of HEAD against target
 * branches (local and remote-tracking, patterns, the upstream by default), nothing written but
 * objects, and the re-check after a fetch through a local bare remote.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import { expectOk } from './__fixtures__/checks.js';
import { openRewriteStack, type RewriteStack } from './__fixtures__/rewrite-stack.js';

import type { PreventionReport } from './index.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: RewriteStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

async function open(build: (b: RepoFixtureBuilder) => RepoFixtureBuilder): Promise<RewriteStack> {
  const s = await openRewriteStack(build(RepoFixture.in(env)));
  stacks.push(s);
  return s;
}

/** work (HEAD) changes a.txt; clash changes it too; clean changes b.txt; ahead is ahead of work. */
const targets = (b: RepoFixtureBuilder) =>
  b
    .commit('base', { files: { 'a.txt': 'a\n', 'b.txt': 'b\n' } })
    .branch('clash', { checkout: true })
    .commit('c', { files: { 'a.txt': 'clash\n' } })
    .branch('clean', { at: 'base', checkout: true })
    .commit('k', { files: { 'b.txt': 'clean\n' } })
    .branch('work', { at: 'base', checkout: true })
    .commit('w', { files: { 'a.txt': 'work\n' } })
    .branch('ahead', { checkout: true })
    .commit('h', { files: { 'h.txt': 'h\n' } })
    .checkout('work');

describe('conflict prevention', () => {
  it('classifies every target and writes nothing but objects', async () => {
    const s = await open(targets);
    const before = await s.state();
    const r = expectOk(
      await s.rw.conflictPrevention.check(s.session, {
        targets: ['clash', 'clean', 'ahead', 'main', 'work'],
      }),
    );
    expect(r.source).toBe(s.repo.oid('w'));
    expect(r.conflicted).toBe(true);
    const byName = Object.fromEntries(r.targets.map((t) => [t.name, t]));
    expect(byName['clash']?.status).toBe('conflicts');
    expect(byName['clash']?.conflicts).toEqual(['a.txt']);
    expect(byName['clean']?.status).toBe('clean');
    expect(byName['ahead']?.status).toBe('fastForward');
    expect(byName['main']?.status).toBe('upToDate');
    expect(byName['work']).toBeUndefined();
    expect(await s.state()).toEqual(before);
  });

  it('checks the upstream by default, also after a fetch from a local bare remote', async () => {
    const s = await open((b) => targets(b).remote('origin', { from: 'bare' }));
    await s.repo.git(['push', '-q', 'origin', 'clean:shared']);
    await s.repo.git(['fetch', '-q', 'origin']);
    await s.repo.git(['branch', '-q', '--set-upstream-to=origin/shared', 'work']);
    const r = expectOk(await s.rw.conflictPrevention.check(s.session));
    expect(r.targets.map((t) => [t.name, t.status])).toEqual([['origin/shared', 'clean']]);

    const reports: PreventionReport[] = [];
    const watch = s.rw.conflictPrevention.attach(s.session, {
      onReport: (rep) => reports.push(rep),
      debounceMs: 0,
    });
    await expect.poll(() => reports.length).toBeGreaterThan(0);
    // Someone pushes a clashing change to the upstream; our fetch brings it in.
    await s.repo.git(['push', '-q', '-f', 'origin', 'clash:shared']);
    await s.repo.git(['fetch', '-q', 'origin']);
    await s.session.refresh.forceRefresh(['refs'], 'manual');
    await expect.poll(() => reports.at(-1)?.conflicted, { timeout: 5000 }).toBe(true);
    watch.release();
  });

  it('reports nothing for no matching targets', async () => {
    const s = await open(targets);
    const r = expectOk(await s.rw.conflictPrevention.check(s.session, { targets: ['nope/*'] }));
    expect(r.targets).toEqual([]);
    expect(r.conflicted).toBe(false);
    const none = expectOk(await s.rw.conflictPrevention.check(s.session));
    expect(none.targets).toEqual([]);
  });
});
