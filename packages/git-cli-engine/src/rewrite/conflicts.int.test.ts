/**
 * Every conflict type (content, add/add, delete/modify both ways, rename/rename, rename/delete,
 * binary, submodule, unicode path) through merge, cherry-pick and rebase on real git: listing,
 * stage contents, quick resolve to each side, marking resolved and finishing the operation.
 */
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type ConflictKind,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import {
  conflictScenarioNames,
  conflictScenarios,
  submoduleGitlinks,
  type ConflictScenarioName,
} from './__fixtures__/conflict-scenarios.js';
import {
  gitText,
  infoOf,
  rewriteIntStack,
  unwrap,
  type RewriteIntStack,
} from './__fixtures__/int-stack.js';
import type { ConflictEntry, ConflictEntryType, ConflictSide } from './types.js';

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

async function build(name: ConflictScenarioName): Promise<{ repo: Repo; info: RepositoryInfo }> {
  const repo = await conflictScenarios[name](RepoFixture.in(env)).build();
  repos.push(repo);
  return { repo, info: infoOf(repo, `${name}-${String(repos.length)}`) };
}

interface Expected {
  readonly path: string;
  readonly kind: ConflictKind;
  readonly type?: ConflictEntryType;
}

/** Conflicts of merging `theirs` into `main` (ours = main). */
const expected: Record<ConflictScenarioName, readonly Expected[]> = {
  content: [{ path: 'f.txt', kind: 'bothModified' }],
  'add-add': [{ path: 'new.txt', kind: 'bothAdded' }],
  'delete-modify': [{ path: 'f.txt', kind: 'deletedByUs' }],
  'modify-delete': [{ path: 'f.txt', kind: 'deletedByThem' }],
  'rename-rename': [
    { path: 'f.txt', kind: 'bothDeleted' },
    { path: 'ours.txt', kind: 'addedByUs' },
    { path: 'theirs.txt', kind: 'addedByThem' },
  ],
  'rename-delete': [{ path: 'moved.txt', kind: 'deletedByThem' }],
  binary: [{ path: 'img.bin', kind: 'bothModified' }],
  submodule: [{ path: 'sub', kind: 'bothModified', type: 'submodule' }],
  'unicode-path': [{ path: 'dír/ñame with space.txt', kind: 'bothModified' }],
};

function summary(entries: readonly ConflictEntry[]): Expected[] {
  return entries.map((e) => ({ path: e.path, kind: e.kind, type: e.type }));
}

function withType(list: readonly Expected[]): Expected[] {
  return list.map((e) => ({ ...e, type: e.type ?? 'file' }));
}

/** `git status --porcelain=v1` XY of every unmerged path. */
async function statusXY(repo: Repo): Promise<Record<string, string>> {
  const out = await repo.git(['-c', 'core.quotepath=false', 'status', '--porcelain', '-z']);
  const map: Record<string, string> = {};
  for (const rec of new TextDecoder().decode(out.stdout).split('\0')) {
    if (rec.length > 3) map[rec.slice(3)] = rec.slice(0, 2);
  }
  return map;
}

const xyOfKind: Record<ConflictKind, string> = {
  bothDeleted: 'DD',
  addedByUs: 'AU',
  deletedByThem: 'UD',
  addedByThem: 'UA',
  deletedByUs: 'DU',
  bothAdded: 'AA',
  bothModified: 'UU',
};

async function lsStage(repo: Repo, path: string): Promise<string> {
  return gitText(repo, ['-c', 'core.quotepath=false', 'ls-files', '-s', '--', path]);
}

describe.each(conflictScenarioNames)('conflict type %s', (name) => {
  it('merge stops with the conflicts git status reports', async () => {
    const { repo, info } = await build(name);
    const out = unwrap(
      await stack.engine.merge.merge(info, { source: unsafeRevspec('theirs'), ff: 'no' }),
    );
    if (out.status !== 'stopped') throw new Error(`expected stopped, got ${out.status}`);
    expect(out.reason).toBe('conflicts');
    expect(out.operation.kind).toBe('merge');
    expect(out.head).toBe(await gitText(repo, ['rev-parse', 'HEAD']));
    expect(summary(out.conflicts)).toEqual(withType(expected[name]));
    const listed = unwrap(await stack.engine.conflicts.list(info));
    expect(listed).toEqual(out.conflicts);
    const xy = await statusXY(repo);
    for (const e of listed) expect(xy[e.path]).toBe(xyOfKind[e.kind]);
    const state = unwrap(await stack.engine.sequencer.state(info));
    expect(state.operation.kind).toBe('merge');
    expect(state.conflicts).toEqual(listed);
  });

  it('reads every stage with the blob bytes git stores', async () => {
    const { repo, info } = await build(name);
    await repo.git(['merge', 'theirs'], { expectFail: true });
    for (const e of unwrap(await stack.engine.conflicts.list(info))) {
      const stages = unwrap(await stack.engine.conflicts.stages(info, e.path));
      expect(stages.kind).toBe(e.kind);
      expect(stages.type).toBe(e.type);
      for (const side of ['base', 'ours', 'theirs'] as const) {
        const info2 = e[side];
        const content = stages[side];
        if (info2 === undefined) {
          expect(content).toBeUndefined();
          continue;
        }
        expect(content?.oid).toBe(info2.oid);
        expect(content?.mode).toBe(info2.mode);
        if (e.type === 'submodule') {
          expect(content?.bytes.length).toBe(0);
          expect(content?.size).toBe(0);
        } else {
          const blob = await repo.git(['cat-file', 'blob', info2.oid]);
          expect(content?.bytes).toEqual(blob.stdout);
          expect(content?.size).toBe(blob.stdout.length);
          expect(content?.truncated).toBe(false);
        }
      }
    }
  });

  it.each(['ours', 'theirs'] as const)(
    'takeSide(%s) resolves index and worktree to that side',
    async (side: ConflictSide) => {
      const { repo, info } = await build(name);
      await repo.git(['merge', 'theirs'], { expectFail: true });
      const entries = unwrap(await stack.engine.conflicts.list(info));
      unwrap(
        await stack.engine.conflicts.takeSide(
          info,
          entries.map((e) => e.path),
          side,
        ),
      );
      expect(unwrap(await stack.engine.conflicts.list(info))).toEqual([]);
      for (const e of entries) {
        const stage = e[side];
        const file = join(repo.path, e.path);
        if (stage === undefined) {
          expect(await lsStage(repo, e.path)).toBe('');
          expect(existsSync(file)).toBe(false);
          continue;
        }
        expect(await lsStage(repo, e.path)).toBe(`${stage.mode} ${stage.oid} 0\t${e.path}`);
        if (e.type === 'file') {
          const blob = await repo.git(['cat-file', 'blob', stage.oid]);
          expect(new Uint8Array(await readFile(file))).toEqual(blob.stdout);
        }
      }
      const done = unwrap(await stack.engine.sequencer.continue(info));
      expect(done.status).toBe('completed');
      const parents = await gitText(repo, ['rev-list', '--parents', '-n', '1', 'HEAD']);
      expect(parents.split(' ')).toHaveLength(3);
      expect(unwrap(await stack.engine.sequencer.state(info)).operation).toEqual({
        kind: 'none',
      });
    },
  );

  it('markResolved stages hand-edited results and deletions', async () => {
    const { repo, info } = await build(name);
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const entries = unwrap(await stack.engine.conflicts.list(info));
    for (const e of entries) {
      if (e.type === 'submodule') {
        // Record ours' gitlink without a checkout (what `git add sub` would do for a checkout).
        const oid = e.ours?.oid ?? submoduleGitlinks.ours;
        await repo.git(['update-index', '--cacheinfo', `160000,${oid},${e.path}`]);
      } else if (e.ours === undefined) {
        await repo.deleteFile(e.path).catch(() => undefined);
      } else {
        await writeFile(join(repo.path, e.path), 'hand merged\n');
      }
    }
    const files = entries.filter((e) => e.type !== 'submodule').map((e) => e.path);
    if (files.length > 0) unwrap(await stack.engine.conflicts.markResolved(info, files));
    expect(unwrap(await stack.engine.conflicts.list(info))).toEqual([]);
    for (const e of entries) {
      if (e.type === 'submodule' || e.ours === undefined) continue;
      const blob = await gitText(repo, ['hash-object', '--', e.path]);
      expect(await lsStage(repo, e.path)).toContain(`${blob} 0\t`);
    }
    expect(unwrap(await stack.engine.sequencer.continue(info)).status).toBe('completed');
  });

  it('cherry-pick stops with the same conflicts and abort restores HEAD', async () => {
    const { repo, info } = await build(name);
    const head = await gitText(repo, ['rev-parse', 'HEAD']);
    const theirs = unsafeOid(await gitText(repo, ['rev-parse', 'theirs']));
    const out = unwrap(await stack.engine.cherryPick.pick(info, { oids: [theirs] }));
    if (out.status !== 'stopped') throw new Error(`expected stopped, got ${out.status}`);
    expect(out.reason).toBe('conflicts');
    expect(out.operation).toEqual({ kind: 'cherryPick', head: theirs });
    expect(summary(out.conflicts)).toEqual(withType(expected[name]));
    unwrap(await stack.engine.sequencer.abort(info));
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(head);
    expect(unwrap(await stack.engine.conflicts.list(info))).toEqual([]);
    expect(await gitText(repo, ['status', '--porcelain'])).toBe('');
  });

  it('rebase stops in rebase state, skip finishes, abort restores the branch', async () => {
    const { repo, info } = await build(name);
    await repo.git(['checkout', '-q', 'theirs']);
    const theirsHead = await gitText(repo, ['rev-parse', 'HEAD']);
    const out = unwrap(await stack.engine.rebase.start(info, { upstream: unsafeRevspec('main') }));
    if (out.status !== 'stopped') throw new Error(`expected stopped, got ${out.status}`);
    expect(out.reason).toBe('conflicts');
    expect(out.operation.kind).toBe('rebase');
    expect(out.conflicts.length).toBeGreaterThan(0);
    const state = unwrap(await stack.engine.sequencer.state(info));
    expect(state.operation.kind).toBe('rebase');
    expect(state.stoppedAt).toBe(theirsHead);
    unwrap(await stack.engine.sequencer.abort(info));
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(theirsHead);
    expect(await gitText(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/theirs');

    const again = unwrap(
      await stack.engine.rebase.start(info, { upstream: unsafeRevspec('main') }),
    );
    expect(again.status).toBe('stopped');
    const skipped = unwrap(await stack.engine.sequencer.skip(info));
    expect(skipped.status).toBe('completed');
    // The only theirs commit was skipped: theirs now equals main.
    expect(await gitText(repo, ['rev-parse', 'HEAD'])).toBe(
      await gitText(repo, ['rev-parse', 'main']),
    );
  });
});

describe('conflict port edge cases', () => {
  it('stages honours maxBytes and reports truncation', async () => {
    const { repo, info } = await build('content');
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const path = unsafeRepoRelativePath('f.txt');
    const s = unwrap(await stack.engine.conflicts.stages(info, path, { maxBytes: 4 }));
    expect(s.ours?.bytes.length).toBe(4);
    expect(s.ours?.truncated).toBe(true);
    expect(s.ours?.size).toBeGreaterThan(4);
    const zero = unwrap(await stack.engine.conflicts.stages(info, path, { maxBytes: 0 }));
    expect(zero.theirs?.bytes.length).toBe(0);
  });

  it('refuses paths that are not conflicted, changing nothing', async () => {
    const { repo, info } = await build('content');
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const before = await repo.state();
    const r = await stack.engine.conflicts.takeSide(
      info,
      [unsafeRepoRelativePath('f.txt'), unsafeRepoRelativePath('README.md')],
      'ours',
    );
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('NotFound');
      expect(r.error.message.params).toEqual({ path: 'README.md' });
    }
    expect(await repo.state()).toEqual(before);
    const s = await stack.engine.conflicts.stages(info, unsafeRepoRelativePath('README.md'));
    expect(s.ok ? 'ok' : s.error.code).toBe('NotFound');
    const t = await stack.engine.mergeTool.launch(info, unsafeRepoRelativePath('nope.txt'), {
      executable: 'true',
      args: [],
    });
    expect(t.ok ? 'ok' : t.error.code).toBe('NotFound');
  });

  it.skipIf(process.platform === 'win32')(
    'takeSide never deletes through a symlinked parent directory',
    async () => {
      const repo = await RepoFixture.in(env)
        .commit('root', { files: { 'README.md': 'readme\n' } })
        .commit('base', { files: { 'd/x.txt': 'base\n' } })
        .branch('theirs')
        .commit('ours', { remove: ['d/x.txt'] })
        .checkout('theirs')
        .commit('theirs', { files: { 'd/x.txt': 'theirs\n' } })
        .checkout('main')
        .build();
      repos.push(repo);
      const info = infoOf(repo, `symlink-${String(repos.length)}`);
      await repo.git(['merge', 'theirs'], { expectFail: true });
      // The worktree's `d` is replaced by a link to a directory outside the repository.
      const outside = await mkdtemp(join(tmpdir(), 'ga-outside-'));
      try {
        await writeFile(join(outside, 'x.txt'), 'precious\n');
        await rm(join(repo.path, 'd'), { recursive: true, force: true });
        await symlink(outside, join(repo.path, 'd'));
        unwrap(
          await stack.engine.conflicts.takeSide(info, [unsafeRepoRelativePath('d/x.txt')], 'ours'),
        );
        expect(await readFile(join(outside, 'x.txt'), 'utf8')).toBe('precious\n');
        expect(unwrap(await stack.engine.conflicts.list(info))).toEqual([]);
      } finally {
        await rm(outside, { recursive: true, force: true });
      }
    },
  );

  it('lists nothing in a clean repository', async () => {
    const { info } = await build('content');
    expect(unwrap(await stack.engine.conflicts.list(info))).toEqual([]);
    expect(unwrap(await stack.engine.sequencer.state(info))).toEqual({
      operation: { kind: 'none' },
      conflicts: [],
    });
  });

  it('handles many conflicted paths in one call (pathspecs through stdin)', async () => {
    const files: Record<string, string> = {};
    const ours: Record<string, string> = {};
    const theirs: Record<string, string> = {};
    for (let i = 0; i < 400; i++) {
      const p = `deep/directory-${String(i).padStart(4, '0')}/a fairly long file name, to exceed the argv budget ${String(i)}.txt`;
      files[p] = 'base\n';
      ours[p] = 'ours\n';
      theirs[p] = 'theirs\n';
    }
    const repo = await RepoFixture.in(env)
      .commit('base', { files })
      .branch('theirs')
      .commit('ours', { files: ours })
      .checkout('theirs')
      .commit('theirs', { files: theirs })
      .checkout('main')
      .build();
    repos.push(repo);
    const info = infoOf(repo, 'many');
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const entries = unwrap(await stack.engine.conflicts.list(info));
    expect(entries).toHaveLength(400);
    const half = entries.slice(0, 200).map((e) => e.path);
    const rest = entries.slice(200).map((e) => e.path);
    unwrap(await stack.engine.conflicts.takeSide(info, half, 'theirs'));
    for (const p of rest) await writeFile(join(repo.path, p), 'merged\n');
    unwrap(await stack.engine.conflicts.markResolved(info, rest));
    expect(unwrap(await stack.engine.conflicts.list(info))).toEqual([]);
    expect(await readFile(join(repo.path, half[0] ?? ''), 'utf8')).toBe('theirs\n');
  });
});
