/** `CherryPickPort` and `SequencerPort` on real git (cherry-pick, revert and merge sequences). */
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRepoRelativePath,
  type Oid,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import { conflictScenarios } from './__fixtures__/conflict-scenarios.js';
import {
  gitText,
  infoOf,
  rewriteIntStack,
  unwrap,
  type RewriteIntStack,
} from './__fixtures__/int-stack.js';
import { cherryPickArgvLimit } from './cherry-pick.js';

let env: IsolatedGitEnv;
let stack: RewriteIntStack;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await rewriteIntStack(env);
});

afterAll(async () => {
  await stack.engine.dispose();
  for (const r of repos) await r.dispose();
  await env.dispose();
});

async function build(
  recipe: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
): Promise<{ repo: Repo; info: RepositoryInfo }> {
  const repo = await recipe(RepoFixture.in(env)).build();
  repos.push(repo);
  return { repo, info: infoOf(repo, `seq-${String(repos.length)}`) };
}

/** main: base; topic: base, t1, t2, t3 (t2 conflicts with main's m1). */
const picks = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('base', { files: { 'shared.txt': 'shared\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 't1.txt': '1\n' }, message: 't1' })
    .commit('t2', { files: { 'shared.txt': 'topic\n' }, message: 't2' })
    .commit('t3', { files: { 't3.txt': '3\n' }, message: 't3' })
    .checkout('main')
    .commit('m1', { files: { 'shared.txt': 'main\n' }, message: 'm1' });

const oidOf = (repo: Repo, label: string): Oid => unsafeOid(repo.oid(label));

describe('cherry-pick', () => {
  it('picks several commits in order', async () => {
    const { repo, info } = await build(picks);
    const out = unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 't3'), oidOf(repo, 't1')] }),
    );
    expect(out.status).toBe('completed');
    expect(out.head).toBe(await gitText(repo, ['rev-parse', 'HEAD']));
    expect(await gitText(repo, ['log', '--format=%s', '-2'])).toBe('t1\nt3');
  });

  it('picks more commits than fit in argv (ids on stdin), in the given order', async () => {
    const count = cherryPickArgvLimit + 2;
    const { repo, info } = await build((b) => {
      let x = b
        .commit('root', { files: { 'r.txt': 'r\n' }, message: 'root' })
        .branch('topic', { checkout: true });
      for (let i = 0; i < count; i++) {
        x = x.commit(`t${String(i)}`, {
          files: { [`n${String(i)}.txt`]: `${String(i)}\n` },
          message: `t${String(i)}`,
        });
      }
      return x.checkout('main');
    });
    // Reverse order: proves git takes the stdin order, not the history order.
    const oids = Array.from({ length: count }, (_, i) => oidOf(repo, `t${String(count - 1 - i)}`));
    const out = unwrap(await stack.engine.cherryPick.pick(info, { oids }));
    expect(out.status).toBe('completed');
    const subjects = (await gitText(repo, ['log', '--format=%s', `-${String(count)}`])).split('\n');
    expect(subjects).toEqual(Array.from({ length: count }, (_, i) => `t${String(i)}`));
  });

  it('recordOrigin appends the origin line; noCommit stages without committing', async () => {
    const { repo, info } = await build(picks);
    unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 't1')], recordOrigin: true }),
    );
    expect(await gitText(repo, ['log', '-1', '--format=%B'])).toContain(
      `(cherry picked from commit ${repo.oid('t1')})`,
    );
    const head = await gitText(repo, ['rev-parse', 'HEAD']);
    const out = unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 't3')], noCommit: true }),
    );
    expect(out).toEqual({ status: 'completed', head });
    expect(await gitText(repo, ['diff', '--cached', '--name-only'])).toBe('t3.txt');
  });

  it('stops at a conflicting commit; continue picks the rest', async () => {
    const { repo, info } = await build(picks);
    const out = unwrap(
      await stack.engine.cherryPick.pick(info, {
        oids: [oidOf(repo, 't1'), oidOf(repo, 't2'), oidOf(repo, 't3')],
      }),
    );
    expect(out).toMatchObject({
      status: 'stopped',
      reason: 'conflicts',
      operation: { kind: 'cherryPick', head: repo.oid('t2') },
    });
    if (out.status === 'stopped') expect(out.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    await writeFile(join(repo.path, 'shared.txt'), 'resolved\n');
    unwrap(await stack.engine.conflicts.markResolved(info, [unsafeRepoRelativePath('shared.txt')]));
    const done = unwrap(await stack.engine.sequencer.continue(info));
    expect(done.status).toBe('completed');
    expect(await gitText(repo, ['log', '--format=%s', '-4'])).toBe('t3\nt2\nt1\nm1');
  });

  it('a pick that became empty stops as empty; skip drops it; keepRedundant keeps it', async () => {
    const { repo, info } = await build((b) =>
      picks(b).commit('dup', { files: { 't1.txt': '1\n' }, message: 'same change as t1' }),
    );
    const out = unwrap(await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 't1')] }));
    expect(out).toMatchObject({ status: 'stopped', reason: 'empty', conflicts: [] });
    const skipped = unwrap(await stack.engine.sequencer.skip(info));
    expect(skipped.status).toBe('completed');
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('dup'));
    const kept = unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 't1')], keepRedundant: true }),
    );
    expect(kept.status).toBe('completed');
    expect(await gitText(repo, ['log', '-1', '--format=%s'])).toBe('t1');
  });

  it('allowEmpty picks a commit that was empty to begin with', async () => {
    const { repo, info } = await build((b) =>
      picks(b)
        .checkout('topic')
        .commit('empty', { allowEmpty: true, message: 'empty marker' })
        .checkout('main'),
    );
    const out = unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 'empty')], allowEmpty: true }),
    );
    expect(out.status).toBe('completed');
    expect(await gitText(repo, ['log', '-1', '--format=%s'])).toBe('empty marker');
  });

  it('picks a merge with mainline and refuses merges without it', async () => {
    const { repo, info } = await build((b) =>
      picks(b)
        .branch('m', { at: 'base', checkout: true })
        .commit('x1', { files: { 'x.txt': 'x\n' } })
        .merge('topic', { noFf: true, label: 'merge' })
        .checkout('main'),
    );
    const missing = await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 'merge')] });
    expect(missing.ok ? 'ok' : missing.error.code).toBe('InvalidArgument');
    expect(unwrap(await stack.engine.sequencer.state(info)).operation).toEqual({ kind: 'none' });
    // git ≥ 2.21 accepts -m 1 on an ordinary commit.
    const notMerge = unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 't1')], mainline: 1 }),
    );
    expect(notMerge.status).toBe('completed');
    const out = unwrap(
      await stack.engine.cherryPick.pick(info, { oids: [oidOf(repo, 'merge')], mainline: 1 }),
    );
    // Mainline 1: the change brought in by topic, which conflicts with m1 on shared.txt.
    expect(['completed', 'stopped']).toContain(out.status);
  });

  it('refuses invalid input before running git', async () => {
    const { repo, info } = await build(picks);
    const before = stack.spawner.spawned.length;
    for (const opts of [
      { oids: [] },
      { oids: ['abc' as Oid] },
      { oids: [oidOf(repo, 't1')], mainline: 0 },
      { oids: [oidOf(repo, 't1')], mainline: 1.5 },
    ]) {
      const r = await stack.engine.cherryPick.pick(info, opts);
      expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    }
    expect(stack.spawner.spawned.length).toBe(before);
  });

  it('a pre-aborted signal cancels without running git', async () => {
    const { repo, info } = await build(picks);
    const ac = new AbortController();
    ac.abort();
    const r = await stack.engine.cherryPick.pick(
      info,
      { oids: [oidOf(repo, 't1')] },
      { signal: ac.signal },
    );
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('m1'));
  });
});

describe('sequencer', () => {
  it('reports noOperation when nothing is in progress', async () => {
    const { info } = await build(picks);
    for (const r of [
      await stack.engine.sequencer.continue(info),
      await stack.engine.sequencer.skip(info),
      await stack.engine.sequencer.abort(info),
    ]) {
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.code).toBe('PreconditionFailed');
        expect(r.error.details['reason']).toBe('noOperation');
      }
    }
  });

  it('refuses to continue while conflicts remain and cannot skip a merge', async () => {
    const { repo, info } = await build(conflictScenarios.content);
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const c = await stack.engine.sequencer.continue(info);
    expect(c.ok).toBe(false);
    if (!c.ok) {
      expect(c.error.code).toBe('Conflict');
      expect(c.error.details['paths']).toEqual(['f.txt']);
    }
    const s = await stack.engine.sequencer.skip(info);
    expect(s.ok ? 'ok' : s.error.details['reason']).toBe('skipUnsupported');
    unwrap(await stack.engine.sequencer.abort(info));
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(
      await gitText(repo, ['rev-parse', 'main']),
    );
    expect(await gitText(repo, ['status', '--porcelain'])).toBe('');
  });

  it('continues and skips a revert started outside the engine', async () => {
    const { repo, info } = await build((b) =>
      b
        .commit('base', { files: { 'f.txt': '1\n' } })
        .commit('two', { files: { 'f.txt': '2\n' } })
        .commit('three', { files: { 'f.txt': '3\n' } })
        .commit('other', { files: { 'g.txt': 'g\n' } }),
    );
    await repo.git(['revert', '--no-edit', repo.oid('other'), repo.oid('two')], {
      expectFail: true,
    });
    const state = unwrap(await stack.engine.sequencer.state(info));
    expect(state.operation).toEqual({ kind: 'revert', head: repo.oid('two') });
    expect(state.conflicts.map((c) => c.kind)).toEqual(['bothModified']);
    unwrap(
      await stack.engine.conflicts.takeSide(info, [unsafeRepoRelativePath('f.txt')], 'theirs'),
    );
    const done = unwrap(await stack.engine.sequencer.continue(info));
    expect(done.status).toBe('completed');
    expect(await gitText(repo, ['log', '-1', '--format=%s'])).toBe('Revert "two"');

    await repo.git(['reset', '-q', '--hard', repo.oid('other')]);
    await repo.git(['revert', '--no-edit', repo.oid('two')], { expectFail: true });
    expect(unwrap(await stack.engine.sequencer.state(info)).operation.kind).toBe('revert');
    const skipped = unwrap(await stack.engine.sequencer.skip(info));
    expect(skipped.status).toBe('completed');
    expect(unwrap(await stack.engine.sequencer.state(info)).operation).toEqual({ kind: 'none' });
  });

  it('continues a merge whose conflicts were resolved with git default message', async () => {
    const { repo, info } = await build(conflictScenarios['add-add']);
    await repo.git(['merge', 'theirs'], { expectFail: true });
    unwrap(
      await stack.engine.conflicts.takeSide(info, [unsafeRepoRelativePath('new.txt')], 'ours'),
    );
    const out = unwrap(await stack.engine.sequencer.continue(info));
    expect(out.status).toBe('completed');
    expect(await gitText(repo, ['log', '-1', '--format=%s'])).toBe("Merge branch 'theirs'");
  });
});
