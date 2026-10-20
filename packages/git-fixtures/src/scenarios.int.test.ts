import { readFile, stat } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture } from './builder.js';
import { makeIsolatedGitEnv, type IsolatedGitEnv } from './env.js';
import { scenarioNames, scenarios, type ScenarioName } from './scenarios.js';
import type { Repo } from './types.js';

let env: IsolatedGitEnv;
const created: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  for (const r of created) await r.dispose();
  await env.dispose();
});

async function make(name: ScenarioName, e: IsolatedGitEnv = env): Promise<Repo> {
  const repo = await scenarios[name](RepoFixture.in(e)).build();
  created.push(repo);
  return repo;
}

const out = async (repo: Repo, args: string[]): Promise<string> =>
  Buffer.from((await repo.git(args)).stdout)
    .toString('utf8')
    .trimEnd();

describe('every scenario', () => {
  it.each(scenarioNames)('%s builds, snapshots and reports a consistent state', async (name) => {
    const repo = await make(name);
    const snap = await repo.snapshot();
    expect(snap.objectFormat).toBe(name === 'sha256' ? 'sha256' : 'sha1');
    expect(snap.bare).toBe(name === 'bare');
    // Every ref points at an object that exists and every commit parent is in the snapshot or shallow.
    const known = new Set(snap.commits.map((c) => c.oid));
    for (const c of snap.commits) {
      if (!snap.shallow)
        for (const p of c.parents) expect(known.has(p), `${name}: parent ${p}`).toBe(true);
    }
    for (const [label, oid] of Object.entries(snap.labels)) {
      expect((await repo.git(['cat-file', '-e', oid], { expectFail: true })).code, label).toBe(0);
    }
    expect((await repo.git(['fsck', '--no-dangling'], { expectFail: true })).code).toBe(0);
  });

  it.each(scenarioNames)(
    '%s is deterministic: a second build gives identical OIDs',
    async (name) => {
      const a = await make(name);
      const b = await make(name);
      const [sa, sb] = [await a.snapshot(), await b.snapshot()];
      expect(sb.labels).toEqual(sa.labels);
      expect(sb.state.refs).toEqual(sa.state.refs);
      expect(sb.state.head).toEqual(sa.state.head);
      expect(sb.commits.map((c) => c.oid)).toEqual(sa.commits.map((c) => c.oid));
      expect(sb.state.index).toEqual(sa.state.index);
      expect(sb.state.trackedHashes).toEqual(sa.state.trackedHashes);
    },
  );

  it('builds are identical across separate environments', async () => {
    const other = await makeIsolatedGitEnv();
    try {
      for (const name of ['basic', 'conflict', 'submodules', 'sha256', 'unicode-paths'] as const) {
        const a = await make(name);
        const b = await make(name, other);
        expect((await b.snapshot()).state.refs, name).toEqual((await a.snapshot()).state.refs);
      }
    } finally {
      await other.dispose();
    }
  });

  it('an explicit autocrlf=false environment stores the same crlf blobs', async () => {
    const crlfEnv = await makeIsolatedGitEnv({ autocrlf: false });
    try {
      const a = await make('crlf');
      const b = await make('crlf', crlfEnv);
      expect((await b.snapshot()).labels).toEqual((await a.snapshot()).labels);
    } finally {
      await crlfEnv.dispose();
    }
  });
});

describe('scenario contents', () => {
  it('basic: three commits on main and a branch at b', async () => {
    const repo = await make('basic');
    const s = await repo.snapshot();
    expect(s.commits).toHaveLength(3);
    expect(s.state.refs).toEqual({
      'refs/heads/main': repo.oid('c'),
      'refs/heads/feature': repo.oid('b'),
    });
    expect(Object.keys(s.headTree).sort()).toEqual(['README.md', 'docs/guide.md', 'src/index.ts']);
    expect(s.state.head).toEqual({ kind: 'branch', ref: 'refs/heads/main', oid: repo.oid('c') });
  });

  it('tracked-branch: main tracks origin/main and is one commit ahead', async () => {
    const repo = await make('tracked-branch');
    expect(await out(repo, ['rev-parse', '--abbrev-ref', 'main@{u}'])).toBe('origin/main');
    expect(await out(repo, ['rev-list', '--left-right', '--count', 'origin/main...main'])).toBe(
      '0\t1',
    );
    expect(await out(repo, ['for-each-ref', '--format=%(refname)', 'refs/heads'])).toBe(
      'refs/heads/feature\nrefs/heads/main',
    );
    expect(Object.keys(repo.remotes)).toEqual(['origin']);
  });

  it('detached: HEAD is detached at b', async () => {
    const repo = await make('detached');
    expect((await repo.state()).head).toEqual({ kind: 'detached', oid: repo.oid('b') });
  });

  it('bare: bare repository with a branch and an annotated tag', async () => {
    const repo = await make('bare');
    const s = await repo.snapshot();
    expect(s.bare).toBe(true);
    expect(s.tags).toHaveLength(1);
    expect(s.tags[0]).toMatchObject({ name: 'v1.0.0', target: repo.oid('b'), annotated: true });
    expect(Object.keys(s.state.refs).sort()).toEqual([
      'refs/heads/feature',
      'refs/heads/main',
      'refs/tags/v1.0.0',
    ]);
    expect(s.state.index).toEqual([]);
  });

  it('shallow: only two commits are reachable and the repository says so', async () => {
    const repo = await make('shallow');
    const s = await repo.snapshot();
    expect(s.shallow).toBe(true);
    expect(s.commits).toHaveLength(2);
    expect(s.commits[s.commits.length - 1]?.parents).toEqual([]);
    expect(await readFile(join(repo.commonDir, 'shallow'), 'utf8')).toBe(`${repo.oid('s4')}\n`);
  });

  it('worktrees: main worktree plus a branch worktree and a detached one', async () => {
    const repo = await make('worktrees');
    const wts = (await repo.snapshot()).worktrees;
    expect(wts).toHaveLength(3);
    expect(wts[0]?.branch).toBe('refs/heads/main');
    expect(wts.filter((w) => w.detached)).toHaveLength(1);
    expect(wts.find((w) => w.branch === 'refs/heads/feature')).toBeDefined();
  });

  it('submodules: a clean initialised submodule at vendor/lib', async () => {
    const repo = await make('submodules');
    expect(await out(repo, ['submodule', 'status'])).toMatch(/^ [0-9a-f]{40} vendor\/lib/);
    expect((await repo.snapshot()).submodules).toHaveLength(1);
    expect(await out(repo, ['status', '--porcelain'])).toBe('');
    expect(await readFile(join(repo.path, 'vendor/lib/lib.txt'), 'utf8')).toBe('library\n');
  });

  it('sha256: every id has 64 hex digits', async () => {
    const repo = await make('sha256');
    const s = await repo.snapshot();
    for (const oid of [
      ...Object.values(s.labels),
      ...Object.values(s.state.refs),
      ...s.commits.flatMap((c) => [c.oid, c.tree, ...c.parents]),
    ]) {
      expect(oid).toMatch(/^[0-9a-f]{64}$/);
    }
    expect(await out(repo, ['rev-parse', '--show-object-format'])).toBe('sha256');
  });

  it('unicode-paths: unusual file names round trip', async () => {
    const repo = await make('unicode-paths');
    const s = await repo.snapshot();
    expect(Object.keys(s.headTree).sort()).toEqual(
      [
        '[glob]{set}.txt',
        "apostrophe'and#hash.txt",
        'café.txt',
        'emoji-😀.txt',
        'with space/file name.txt',
        '日本語/ファイル.md',
      ].sort(),
    );
    for (const p of Object.keys(s.state.trackedHashes))
      expect((await stat(join(repo.path, ...p.split('/')))).isFile()).toBe(true);
    expect(Object.keys(s.state.trackedHashes)).toHaveLength(6);
    // Non-ASCII names come back C-quoted from porcelain, which is what parsers must handle.
    expect(await out(repo, ['ls-files', '--', 'café.txt'])).toBe('"caf\\303\\251.txt"');
    // Every name of the scenario is a valid Windows file name (no reserved or control characters).
    for (const p of Object.keys(s.headTree)) {
      expect(p).not.toMatch(/[<>:"|?*\\]/);
      for (let i = 0; i < p.length; i++) expect(p.charCodeAt(i), p).toBeGreaterThanOrEqual(0x20);
    }
  });

  it('crlf: line endings are stored byte for byte', async () => {
    const repo = await make('crlf');
    const blob = async (p: string): Promise<string> =>
      Buffer.from((await repo.git(['cat-file', 'blob', `HEAD:${p}`])).stdout).toString('latin1');
    expect(await blob('windows.txt')).toBe('one\r\ntwo\r\nthree\r\n');
    expect(await blob('unix.txt')).toBe('one\ntwo\nthree\n');
    expect(await blob('mixed.txt')).toBe('one\r\ntwo\nthree\r\n');
    expect(await out(repo, ['status', '--porcelain'])).toBe('');
  });

  it('conflict: merge in progress with an unmerged path', async () => {
    const repo = await make('conflict');
    expect(await out(repo, ['status', '--porcelain'])).toBe('UU conflict.txt');
    expect((await repo.state()).index.filter((l) => !l.includes(' 0\t'))).toHaveLength(3);
  });

  it('octopus: the merge commit has three merged parents plus the first parent', async () => {
    const repo = await make('octopus');
    const parents = (await out(repo, ['rev-list', '--parents', '-n1', 'HEAD'])).split(' ').slice(1);
    expect(parents).toHaveLength(4);
    expect(parents[0]).toBe(repo.oid('m'));
    expect(repo.oid('octopus')).toBe(await out(repo, ['rev-parse', 'HEAD']));
  });

  it('orphan: a second root commit on an unrelated branch', async () => {
    const repo = await make('orphan');
    const s = await repo.snapshot();
    expect(s.commits.filter((c) => c.parents.length === 0)).toHaveLength(2);
    expect(s.state.head.ref).toBe('refs/heads/orphan-branch');
    expect(Object.keys(s.headTree)).toEqual(['ORPHAN.md']);
  });

  it('large-tags: 120 tags, half annotated', async () => {
    const repo = await make('large-tags');
    const s = await repo.snapshot();
    expect(s.tags).toHaveLength(120);
    expect(s.tags.filter((t) => t.annotated)).toHaveLength(60);
    expect(s.tags.every((t) => t.target === repo.oid('c'))).toBe(true);
  });

  it('hooks-reject: commits and pushes are rejected by hooks', async () => {
    const repo = await make('hooks-reject');
    await repo.writeFile('README.md', 'changed\n');
    const r = await repo.git(['commit', '-am', 'x'], { expectFail: true });
    expect(r.code).toBe(1);
    expect(r.stderr).toContain('rejected by hook');
    const bypass = await repo.git(['commit', '-am', 'x', '--no-verify'], { expectFail: true });
    expect(bypass.code).toBe(0);
    for (const hook of ['pre-commit', 'commit-msg', 'pre-push']) {
      await expect(stat(join(repo.commonDir, 'hooks', hook))).resolves.toBeDefined();
    }
    expect(await readFile(join(repo.commonDir, 'hooks', 'commit-msg'), 'utf8')).toContain('exit 1');
  });

  it('index-locked: index.lock exists', async () => {
    const repo = await make('index-locked');
    await expect(stat(join(repo.gitDir, 'index.lock'))).resolves.toBeDefined();
    expect((await repo.git(['status'], { expectFail: true })).code).toBe(0); // read-only status still works
  });

  it('dirty-tree: staged, unstaged, untracked, deleted and ignored states', async () => {
    const repo = await make('dirty-tree');
    const lines = (await out(repo, ['status', '--porcelain', '--ignored'])).split('\n').sort();
    expect(lines).toEqual(
      [
        '!! ignored.log',
        ' D deleted.txt',
        ' M tracked.txt',
        '?? .gitignore',
        '?? untracked.txt',
        'A  added.txt',
        'D  gone.txt',
        'M  staged.txt',
      ].sort(),
    );
  });

  it('binary: git treats the file as binary and keeps the bytes', async () => {
    const repo = await make('binary');
    expect(await out(repo, ['diff', '--numstat', repo.oid('a'), repo.oid('b')])).toBe(
      '-\t-\timage.png',
    );
    const bytes = (await repo.git(['cat-file', 'blob', 'HEAD:image.png'])).stdout;
    expect(bytes[0]).toBe(0x89);
    expect(bytes[bytes.length - 1]).toBe(3);
  });

  it('renames: git detects the file and directory renames', async () => {
    const repo = await make('renames');
    expect(await out(repo, ['diff', '-M', '--name-status', repo.oid('a'), repo.oid('b')])).toBe(
      'R100\told-name.txt\tnew-name.txt',
    );
    expect(
      (await out(repo, ['diff', '-M', '--name-status', repo.oid('b'), repo.oid('c')]))
        .split('\n')
        .sort(),
    ).toEqual(['R100\tdir/one.txt\trenamed-dir/one.txt', 'R100\tdir/two.txt\trenamed-dir/two.txt']);
  });

  it('empty: an unborn repository', async () => {
    const repo = await make('empty');
    const s = await repo.snapshot();
    expect(s.state.head).toEqual({ kind: 'unborn', ref: 'refs/heads/main' });
    expect(s.state.refs).toEqual({});
    expect(s.commits).toEqual([]);
    expect(s.headTree).toEqual({});
    expect(s.labels).toEqual({});
  });
});
