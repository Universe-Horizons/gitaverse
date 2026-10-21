/** `MergePort` on real git: fast-forward modes, squash, messages, refusals and merge-tree previews. */
import { existsSync, readdirSync } from 'node:fs';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { unsafeRevspec, type RepositoryInfo } from '@git-averse/domain';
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
  return { repo, info: infoOf(repo, `merge-${String(repos.length)}`) };
}

/** main: base; feature: base + f1 (fast-forwardable). */
const linear = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('base', { files: { 'a.txt': 'a\n' } })
    .branch('feature', { checkout: true })
    .commit('f1', { files: { 'b.txt': 'b\n' } })
    .checkout('main');

/** main and feature both moved on, without conflicts. */
const diverged = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  linear(b).commit('m1', { files: { 'c.txt': 'c\n' } });

const rev = unsafeRevspec;

describe('merge', () => {
  it('fast-forwards with ff auto', async () => {
    const { repo, info } = await build(linear);
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'auto' }),
    );
    expect(out).toEqual({ status: 'fastForward', head: repo.oid('f1') });
    expect(await gitText(repo, ['rev-parse', 'main'])).toBe(repo.oid('f1'));
  });

  it('fast-forwards with ff only and accepts a full ref name', async () => {
    const { repo, info } = await build(linear);
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('refs/heads/feature'), ff: 'only' }),
    );
    expect(out.status).toBe('fastForward');
    expect(out.head).toBe(repo.oid('f1'));
  });

  it('creates a merge commit with ff no and the given message (never in argv)', async () => {
    const { repo, info } = await build(linear);
    const message = 'Merge feature --into main\n\n#42 body with "quotes" and $(echo no)\n';
    const before = stack.spawner.spawned.length;
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'no', message }),
    );
    expect(out.status).toBe('merged');
    const parents = await gitText(repo, ['rev-list', '--parents', '-n', '1', 'HEAD']);
    expect(parents.split(' ')).toEqual([out.head, repo.oid('base'), repo.oid('f1')]);
    expect(await gitText(repo, ['log', '-1', '--format=%B'])).toBe(message.trim());
    const argv = stack.spawner.spawned.slice(before).flatMap((args) => [...args]);
    expect(argv.some((a) => a.includes('quotes'))).toBe(false);
    const leftovers = existsSync(join(repo.gitDir, 'git-averse'))
      ? readdirSync(join(repo.gitDir, 'git-averse'))
      : [];
    expect(leftovers).toEqual([]);
  });

  it('merges diverged branches with git default message and no editor', async () => {
    const { repo, info } = await build(diverged);
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'auto' }),
    );
    expect(out.status).toBe('merged');
    expect(await gitText(repo, ['log', '-1', '--format=%s'])).toBe("Merge branch 'feature'");
  });

  it('reports up to date', async () => {
    const { repo, info } = await build((b) => linear(b).checkout('feature'));
    const out = unwrap(await stack.engine.merge.merge(info, { source: rev('main'), ff: 'auto' }));
    expect(out).toEqual({ status: 'upToDate', head: repo.oid('f1') });
  });

  it('refuses ff only on diverged branches with NonFastForward, changing nothing', async () => {
    const { repo, info } = await build(diverged);
    const before = await repo.state();
    const r = await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'only' });
    expect(r.ok ? 'ok' : r.error.code).toBe('NonFastForward');
    expect(await repo.state()).toEqual(before);
  });

  it('squashes: stages the changes, commits nothing, leaves no merge state', async () => {
    const { repo, info } = await build(diverged);
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'auto', squash: true }),
    );
    expect(out).toEqual({ status: 'squashed', head: repo.oid('m1') });
    expect(await gitText(repo, ['diff', '--cached', '--name-only'])).toBe('b.txt');
    expect(unwrap(await stack.engine.sequencer.state(info)).operation).toEqual({ kind: 'none' });
  });

  it('a conflicted squash stops with conflicts but no operation', async () => {
    const { info } = await build(conflictScenarios.content);
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('theirs'), ff: 'auto', squash: true }),
    );
    if (out.status !== 'stopped') throw new Error(out.status);
    expect(out.operation).toEqual({ kind: 'none' });
    expect(out.reason).toBe('conflicts');
    expect(out.conflicts.map((c) => c.path)).toEqual(['f.txt']);
  });

  it('refuses local changes that would be overwritten, changing nothing', async () => {
    const { repo, info } = await build(linear);
    await writeFile(join(repo.path, 'b.txt'), 'untracked in the way\n');
    const r = await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'auto' });
    expect(r.ok ? 'ok' : r.error.code).toBe('WouldOverwrite');
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('base'));
  });

  it('refuses unrelated histories unless allowed', async () => {
    const { repo, info } = await build((b) =>
      b
        .commit('base', { files: { 'a.txt': 'a\n' } })
        .orphan('other')
        .commit('o1', { files: { 'o.txt': 'o\n' } })
        .checkout('main'),
    );
    const r = await stack.engine.merge.merge(info, { source: rev('other'), ff: 'auto' });
    expect(r.ok ? 'ok' : r.error.code).toBe('UnrelatedHistories');
    const ok2 = unwrap(
      await stack.engine.merge.merge(info, {
        source: rev('other'),
        ff: 'auto',
        allowUnrelatedHistories: true,
      }),
    );
    expect(ok2.status).toBe('merged');
    expect(await gitText(repo, ['ls-files'])).toBe('a.txt\no.txt');
  });

  it('reports an unknown source as UnknownRevision', async () => {
    const { info } = await build(linear);
    const r = await stack.engine.merge.merge(info, { source: rev('no-such-branch'), ff: 'auto' });
    expect(r.ok ? 'ok' : r.error.code).toBe('UnknownRevision');
  });

  it('refuses to start while conflicts are unresolved (nothing changes)', async () => {
    const { repo, info } = await build((b) => conflictScenarios.content(b).branch('other'));
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const r = await stack.engine.merge.merge(info, { source: rev('other'), ff: 'no' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(['OperationInProgress', 'Conflict']).toContain(r.error.code);
    expect(unwrap(await stack.engine.sequencer.state(info)).operation.kind).toBe('merge');
  });

  it('noVerify skips the pre-merge-commit hook', async () => {
    const { repo, info } = await build((b) =>
      linear(b).hook('pre-merge-commit', 'echo refused >&2', { exit: 1 }),
    );
    const refused = unwrap(
      await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'no' }),
    );
    expect(refused).toMatchObject({ status: 'stopped', reason: 'hook', conflicts: [] });
    unwrap(await stack.engine.sequencer.abort(info));
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('base'));
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: rev('feature'), ff: 'no', noVerify: true }),
    );
    expect(out.status).toBe('merged');
  });
});

describe('merge-tree preview', () => {
  it('previews a clean merge without touching refs, index or worktree', async () => {
    const { repo, info } = await build(diverged);
    const before = await repo.state();
    const p = unwrap(await stack.engine.merge.preview(info, null, rev('main'), rev('feature')));
    expect(p.clean).toBe(true);
    expect(p.conflicts).toEqual([]);
    expect(await gitText(repo, ['ls-tree', '--name-only', p.tree])).toBe('a.txt\nb.txt\nc.txt');
    expect(await repo.state()).toEqual(before);
  });

  it('previews conflicts with stages and messages', async () => {
    const { repo, info } = await build(conflictScenarios['rename-rename']);
    const before = await repo.state();
    const p = unwrap(await stack.engine.merge.preview(info, null, rev('main'), rev('theirs')));
    expect(p.clean).toBe(false);
    expect(p.conflicts.map((c) => [c.path, c.kind])).toEqual([
      ['f.txt', 'bothDeleted'],
      ['ours.txt', 'addedByUs'],
      ['theirs.txt', 'addedByThem'],
    ]);
    expect(p.messages.some((m) => m.type.startsWith('CONFLICT (rename/rename)'))).toBe(true);
    expect(await repo.state()).toEqual(before);
  });

  it('agrees with a real merge on every conflict path', async () => {
    const { repo, info } = await build(conflictScenarios.content);
    const p = unwrap(await stack.engine.merge.preview(info, null, rev('main'), rev('theirs')));
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const real = unwrap(await stack.engine.conflicts.list(info));
    expect(p.conflicts).toEqual(real);
  });

  it('honours an explicit merge base', async () => {
    const { repo, info } = await build(conflictScenarios.content);
    // With theirs as the base, merging main and theirs is just main's change: clean.
    const p = unwrap(
      await stack.engine.merge.preview(info, rev('theirs'), rev('main'), rev('theirs')),
    );
    expect(p.clean).toBe(true);
    expect(await gitText(repo, ['rev-parse', `${p.tree}:f.txt`])).toBe(
      await gitText(repo, ['rev-parse', 'main:f.txt']),
    );
  });

  it('reports unrelated histories and unknown revisions', async () => {
    const { info } = await build((b) =>
      b
        .commit('base', { files: { 'a.txt': 'a\n' } })
        .orphan('other')
        .commit('o1', { files: { 'o.txt': 'o\n' } })
        .checkout('main'),
    );
    const u = await stack.engine.merge.preview(info, null, rev('main'), rev('other'));
    expect(u.ok ? 'ok' : u.error.code).toBe('UnrelatedHistories');
    const n = await stack.engine.merge.preview(info, null, rev('main'), rev('nope'));
    expect(n.ok ? 'ok' : n.error.code).not.toBe('ok');
  });

  it('works in a bare repository (conflict prevention after fetch)', async () => {
    const { repo } = await build(conflictScenarios.content);
    const bare = await RepoFixture.in(env).init({ bare: true }).build();
    repos.push(bare);
    await repo.git(['push', '-q', bare.path, 'main', 'theirs']);
    const p = unwrap(
      await stack.engine.merge.preview(infoOf(bare, 'bare'), null, rev('main'), rev('theirs')),
    );
    expect(p.clean).toBe(false);
    expect(p.conflicts.map((c) => c.path)).toEqual(['f.txt']);
  });

  it('is cancelled by an aborted signal', async () => {
    const { info } = await build(diverged);
    const ac = new AbortController();
    ac.abort();
    const r = await stack.engine.merge.preview(info, null, rev('main'), rev('feature'), {
      signal: ac.signal,
    });
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
  });
});
