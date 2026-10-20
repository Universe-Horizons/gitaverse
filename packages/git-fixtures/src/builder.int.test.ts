import { chmod, readFile, stat } from 'node:fs/promises';
import { join, sep } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture } from './builder.js';
import { makeIsolatedGitEnv, type IsolatedGitEnv } from './env.js';
import { GitFixtureError } from './git-runner.js';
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

async function build(
  f: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
  o?: Parameters<typeof RepoFixture.in>[1],
): Promise<Repo> {
  const repo = await f(RepoFixture.in(env, o)).build();
  created.push(repo);
  return repo;
}

const out = async (repo: Repo, args: string[], cwd?: string): Promise<string> => {
  const r = await repo.git(args, cwd === undefined ? {} : { cwd });
  return Buffer.from(r.stdout).toString('utf8').trimEnd();
};

describe('commit', () => {
  it('writes nested files, commits them and labels the commit', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { 'README.md': 'hello\n', 'deep/er/x.ts': 'x\n' } }),
    );
    expect(await out(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('a'));
    expect(await out(repo, ['ls-tree', '-r', '--name-only', 'HEAD'])).toBe(
      'README.md\ndeep/er/x.ts',
    );
    expect(await out(repo, ['log', '-1', '--format=%s'])).toBe('a');
  });

  it('uses a custom message and author, keeping the pinned committer', async () => {
    const repo = await build((b) =>
      b.commit('a', {
        files: { f: '1' },
        message: 'custom subject\n\nbody',
        author: { name: 'Bob', email: 'bob@example.com' },
      }),
    );
    expect(await out(repo, ['log', '-1', '--format=%an <%ae> | %cn <%ce> | %s'])).toBe(
      'Bob <bob@example.com> | Fixture User <fixture@example.com> | custom subject',
    );
    expect(await out(repo, ['log', '-1', '--format=%b'])).toBe('body');
  });

  it('removes files', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { a: '1', b: '2' } }).commit('b', { remove: ['a'] }),
    );
    expect(await out(repo, ['ls-files'])).toBe('b');
  });

  it('removes whole directories', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { 'd/a': '1', 'd/b': '2', k: '3' } }).commit('b', { remove: ['d'] }),
    );
    expect(await out(repo, ['ls-files'])).toBe('k');
  });

  it('supports empty commits only when asked', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).commit('e', { allowEmpty: true }),
    );
    expect(await out(repo, ['rev-list', '--count', 'HEAD'])).toBe('2');
    await expect(
      build((b) => b.commit('a', { files: { f: '1' } }).commit('nothing')),
    ).rejects.toThrow(GitFixtureError);
  });

  it('amends the last commit and moves the label', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('a', { files: { f: '2' }, amend: true, message: 'amended' }),
    );
    expect(await out(repo, ['rev-list', '--count', 'HEAD'])).toBe('1');
    expect(repo.oid('a')).toBe(await out(repo, ['rev-parse', 'HEAD']));
    expect(await out(repo, ['log', '-1', '--format=%s'])).toBe('amended');
  });

  it('rejects duplicate and empty labels', async () => {
    await expect(
      build((b) => b.commit('a', { files: { f: '1' } }).commit('a', { files: { f: '2' } })),
    ).rejects.toThrow(/duplicate label/);
    await expect(build((b) => b.commit('', { files: { f: '1' } }))).rejects.toThrow(/label/);
  });

  it('stores binary and empty content exactly', async () => {
    const bytes = new Uint8Array([0, 255, 10, 13, 0, 1]);
    const repo = await build((b) =>
      b.commit('a', { files: { 'bin.dat': bytes, 'empty.txt': '' } }),
    );
    expect(new Uint8Array(await readFile(join(repo.path, 'bin.dat')))).toEqual(bytes);
    const blob = (await repo.git(['cat-file', 'blob', 'HEAD:bin.dat'])).stdout;
    expect(blob).toEqual(bytes);
    expect(await out(repo, ['ls-files'])).toBe('bin.dat\nempty.txt');
  });

  it('treats glob characters and unicode in paths literally', async () => {
    // `[x]+.txt` as a glob pathspec would only match a file named `x+.txt`; the name is valid
    // on Windows too (unlike `*`).
    const repo = await build((b) =>
      b.commit('a', {
        files: { '[x]+.txt': '1', 'plain.txt': '2', 'dir with space/ünï.txt': '3' },
      }),
    );
    expect(await out(repo, ['ls-files', '-z'])).toBe(
      '[x]+.txt\0dir with space/ünï.txt\0plain.txt\0',
    );
  });

  it('timestamps commits from the counter', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).commit('b', { files: { f: '2' } }),
    );
    const dates = (await out(repo, ['log', '--format=%aI|%cI', '--reverse'])).split('\n');
    expect(dates).toEqual([
      '2024-01-01T00:00:00+00:00|2024-01-01T00:00:00+00:00',
      '2024-01-01T00:01:00+00:00|2024-01-01T00:01:00+00:00',
    ]);
  });

  it('refuses paths that escape the repository', async () => {
    await expect(build((b) => b.commit('a', { files: { '../evil': 'x' } }))).rejects.toThrow(
      /escapes/,
    );
    await expect(build((b) => b.commit('a', { files: { '/abs': 'x' } }))).rejects.toThrow(
      /relative/,
    );
  });
});

describe('branch, checkout, detach, orphan', () => {
  it('creates a branch at a label and optionally checks it out', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('b', { files: { f: '2' } })
        .branch('old', { at: 'a' })
        .branch('new', { checkout: true }),
    );
    expect(await out(repo, ['rev-parse', 'old'])).toBe(repo.oid('a'));
    expect(await out(repo, ['branch', '--show-current'])).toBe('new');
    expect(await out(repo, ['rev-parse', 'new'])).toBe(repo.oid('b'));
  });

  it('checks out branches, labels (detached) and explicit --detach', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('b', { files: { f: '2' } })
        .checkout('a'),
    );
    expect((await repo.state()).head).toEqual({ kind: 'detached', oid: repo.oid('a') });
    const r2 = await build((b) =>
      b.commit('a', { files: { f: '1' } }).checkout('main', { detach: true }),
    );
    expect((await r2.state()).head.kind).toBe('detached');
  });

  it('detach() defaults to HEAD and accepts a label', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('b', { files: { f: '2' } })
        .detach(),
    );
    expect((await repo.state()).head.oid).toBe(repo.oid('b'));
    const r2 = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('b', { files: { f: '2' } })
        .detach('a'),
    );
    expect((await r2.state()).head.oid).toBe(r2.oid('a'));
  });

  it('orphan() starts an unborn branch with an empty index and worktree', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }).orphan('free'));
    const s = await repo.state();
    expect(s.head).toEqual({ kind: 'unborn', ref: 'refs/heads/free' });
    expect(s.index).toEqual([]);
    await expect(stat(join(repo.path, 'f'))).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('fails clearly when the branch already exists', async () => {
    await expect(build((b) => b.commit('a', { files: { f: '1' } }).branch('main'))).rejects.toThrow(
      GitFixtureError,
    );
  });

  it('refuses names and revisions that would be parsed as git options', async () => {
    const b = RepoFixture.in(env).commit('a', { files: { f: '1' } });
    expect(() => b.branch('--delete')).toThrow(RangeError);
    expect(() => b.tag('-f')).toThrow(/tag name/);
    expect(() => b.orphan('-x')).toThrow(/branch name/);
    expect(() => b.remote('-v')).toThrow(/remote name/);
    expect(() => b.remote('o', { url: '--upload-pack=evil' })).toThrow(/remote url/);
    expect(() => b.config('--global', 'x')).toThrow(/config key/);
    expect(() => b.worktree('-w')).toThrow(/worktree name/);
    expect(() => b.worktree('w', { branch: '-b' })).toThrow(/branch name/);
    expect(() => b.worktree('..')).toThrow(/worktree name/);
    // Revisions are checked when the step runs, after label resolution.
    await expect(
      build((x) => x.commit('a', { files: { f: '1' } }).checkout('--orphan')),
    ).rejects.toThrow(/revision/);
    await expect(build((x) => x.commit('a', { files: { f: '1' } }).detach('-q'))).rejects.toThrow(
      /revision/,
    );
    await expect(
      build((x) => x.commit('a', { files: { f: '1' } }).conflict({ theirsBranch: '-t' })),
    ).rejects.toThrow(/branch name/);
  });
});

describe('merge', () => {
  const diverged = (b: ReturnType<typeof RepoFixture.in>): ReturnType<typeof RepoFixture.in> =>
    b
      .commit('a', { files: { a: '1' } })
      .branch('side', { checkout: true })
      .commit('s', { files: { s: '1' } })
      .checkout('main')
      .commit('m', { files: { m: '1' } });

  it('creates a merge commit with two parents and a label', async () => {
    const repo = await build((b) => diverged(b).merge('side', { label: 'mm' }));
    expect(await out(repo, ['rev-list', '--parents', '-n1', 'HEAD'])).toBe(
      `${repo.oid('mm')} ${repo.oid('m')} ${repo.oid('s')}`,
    );
    expect(await out(repo, ['log', '-1', '--format=%s'])).toBe('Merge side');
  });

  it('fast-forwards by default and creates a commit with noFf', async () => {
    const ff = (b: ReturnType<typeof RepoFixture.in>) =>
      b
        .commit('a', { files: { a: '1' } })
        .branch('side', { checkout: true })
        .commit('s', { files: { s: '1' } })
        .checkout('main');
    const r1 = await build((b) => ff(b).merge('side', { label: 'x' }));
    expect(r1.oid('x')).toBe(r1.oid('s'));
    const r2 = await build((b) => ff(b).merge('side', { noFf: true, label: 'x' }));
    expect(r2.oid('x')).not.toBe(r2.oid('s'));
    expect(await out(r2, ['rev-list', '--parents', '-n1', 'HEAD'])).toContain(r2.oid('s'));
  });

  it('squashes into a single parent commit', async () => {
    const repo = await build((b) => diverged(b).merge('side', { squash: true, label: 'sq' }));
    expect(await out(repo, ['rev-list', '--parents', '-n1', 'HEAD'])).toBe(
      `${repo.oid('sq')} ${repo.oid('m')}`,
    );
    expect(await out(repo, ['ls-files'])).toContain('s');
  });

  it('merges several branches at once (octopus)', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { a: '1' } })
        .branch('x', { checkout: true })
        .commit('x', { files: { x: '1' } })
        .checkout('main')
        .branch('y', { checkout: true })
        .commit('y', { files: { y: '1' } })
        .checkout('main')
        .commit('m', { files: { m: '1' } })
        .merge(['x', 'y'], { label: 'o' }),
    );
    expect(
      (await out(repo, ['rev-list', '--parents', '-n1', repo.oid('o')])).split(' '),
    ).toHaveLength(4);
  });

  it('resolves labels as merge sources', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { a: '1' } })
        .branch('side', { checkout: true })
        .commit('s', { files: { s: '1' } })
        .checkout('main')
        .commit('m', { files: { m: '1' } })
        .merge('s', { noFf: true, label: 'mm' }),
    );
    expect(await out(repo, ['rev-list', '--count', 'HEAD'])).toBe('4');
  });
});

describe('tag', () => {
  it('creates lightweight and annotated tags at HEAD or a label', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('b', { files: { f: '2' } })
        .tag('light')
        .tag('ann', { at: 'a', message: 'release notes' }),
    );
    expect(await out(repo, ['cat-file', '-t', 'light'])).toBe('commit');
    expect(await out(repo, ['cat-file', '-t', 'ann'])).toBe('tag');
    expect(await out(repo, ['rev-parse', 'ann^{commit}'])).toBe(repo.oid('a'));
    expect(await out(repo, ['rev-parse', 'light'])).toBe(repo.oid('b'));
    expect(await out(repo, ['tag', '-n1', '-l', 'ann'])).toContain('release notes');
  });

  it('annotated tags use the counter date as the tagger date', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).tag('t', { message: 'm' }),
    );
    expect(
      await out(repo, ['for-each-ref', '--format=%(taggerdate:iso-strict)', 'refs/tags/t']),
    ).toBe('2024-01-01T00:01:00+00:00');
  });

  it('signing without a usable key fails with a git error rather than silently succeeding', async () => {
    await expect(
      build((b) => b.commit('a', { files: { f: '1' } }).tag('s', { sign: true })),
    ).rejects.toThrow(GitFixtureError);
  });
});

describe('stash', () => {
  it('stashes tracked modifications with a message', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: 'clean\n' } }).stash({ message: 'wip', files: { f: 'dirty\n' } }),
    );
    expect(await out(repo, ['stash', 'list'])).toMatch(/^stash@\{0\}: On main: wip$/);
    expect(await readFile(join(repo.path, 'f'), 'utf8')).toBe('clean\n');
  });

  it('includes untracked files only when asked', async () => {
    const withU = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .stash({ files: { 'new.txt': 'n' }, includeUntracked: true }),
    );
    expect(await out(withU, ['stash', 'list'])).toContain('stash@{0}');
    await expect(stat(join(withU.path, 'new.txt'))).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(
      build((b) => b.commit('a', { files: { f: '1' } }).stash({ files: { 'new.txt': 'n' } })),
    ).rejects.toThrow(/nothing was stashed/);
  });

  it('stacks several stashes, newest first', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .stash({ message: 'one', files: { f: '2' } })
        .stash({ message: 'two', files: { f: '3' } }),
    );
    const lines = (await out(repo, ['stash', 'list'])).split('\n');
    expect(lines[0]).toContain('two');
    expect(lines[1]).toContain('one');
    const snap = await repo.snapshot();
    expect(snap.stashes.map((s) => s.ref)).toEqual(['stash@{0}', 'stash@{1}']);
  });

  it('default message and no stash without changes', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).stash({ files: { f: '2' } }),
    );
    expect(await out(repo, ['stash', 'list'])).toContain(': stash');
    await expect(build((b) => b.commit('a', { files: { f: '1' } }).stash())).rejects.toThrow(
      /No local changes|stash/i,
    );
  });
});

describe('worktree', () => {
  it('adds worktrees for new branches, existing branches and detached HEADs', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .branch('existing')
        .worktree('wt-new')
        .worktree('wt-existing', { branch: 'existing' })
        .worktree('wt-detached', { detach: true }),
    );
    const list = await out(repo, ['worktree', 'list', '--porcelain']);
    expect(list).toContain('branch refs/heads/wt-new');
    expect(list).toContain('branch refs/heads/existing');
    expect(list).toContain('detached');
    expect((await repo.snapshot()).worktrees).toHaveLength(4);
  });

  it('lives outside the main worktree and is removed on dispose', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .worktree('wt')
      .build();
    const wt = (await repo.snapshot()).worktrees.find((w) => w.path !== repo.path);
    expect(wt).toBeDefined();
    const wtPath = wt?.path ?? '';
    expect(wtPath.startsWith(repo.path + sep)).toBe(false);
    expect(await readFile(join(wtPath, 'f'), 'utf8')).toBe('1');
    await repo.dispose();
    await expect(stat(wtPath)).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('rejects names with path separators', async () => {
    await expect(
      build((b) => b.commit('a', { files: { f: '1' } }).worktree('a/b')),
    ).rejects.toThrow(/invalid worktree name/);
  });
});

describe('submodule', () => {
  it('adds an initialised submodule with a stable .gitmodules', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { r: '1' } }).submodule('lib', {
        from: b.sibling().commit('l', { files: { 'lib.txt': 'x\n' } }),
        path: 'vendor/lib',
      }),
    );
    const status = await out(repo, ['submodule', 'status']);
    expect(status).toMatch(/^ [0-9a-f]{40} vendor\/lib \(/);
    expect(await readFile(join(repo.path, 'vendor/lib/lib.txt'), 'utf8')).toBe('x\n');
    const gm = await readFile(join(repo.path, '.gitmodules'), 'utf8');
    expect(gm).toContain('path = vendor/lib');
    expect(gm).toContain('https://example.invalid/lib.git');
    expect(gm).not.toContain(repo.path);
    expect(repo.oid('submodule:lib')).toBe(await out(repo, ['rev-parse', 'HEAD']));
    expect((await repo.snapshot()).submodules.map((s) => s.path)).toEqual(['vendor/lib']);
  });

  it('accepts an existing repository path and defaults the path to the name', async () => {
    const source = await build((b) => b.commit('l', { files: { 'lib.txt': 'x\n' } }));
    const repo = await build((b) =>
      b.commit('a', { files: { r: '1' } }).submodule('mod', { from: source.path }),
    );
    expect(await out(repo, ['submodule', 'status'])).toContain(' mod ');
    expect(await out(repo, ['config', 'submodule.mod.url'])).toBe(source.path);
  });

  it('the superproject can update the submodule after a fresh clone', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { r: '1' } })
        .submodule('lib', { from: b.sibling().commit('l', { files: { 'lib.txt': 'x\n' } }) }),
    );
    const sub = await out(repo, ['submodule', 'foreach', '--quiet', 'git rev-parse HEAD']);
    expect(sub).toMatch(/^[0-9a-f]{40}$/);
  });

  it('rejects invalid names, option-like sources and escaping paths', async () => {
    for (const name of ['bad name', '..', '-dash', '.hidden']) {
      await expect(
        build((b) => b.commit('a', { files: { r: '1' } }).submodule(name, { from: '/nowhere' })),
      ).rejects.toThrow(/invalid submodule name/);
    }
    await expect(
      build((b) =>
        b
          .commit('a', { files: { r: '1' } })
          .submodule('ok', { from: '/nowhere', path: '../escape' }),
      ),
    ).rejects.toThrow(/escapes/);
    await expect(
      build((b) => b.commit('a', { files: { r: '1' } }).submodule('ok', { from: '--mirror' })),
    ).rejects.toThrow(/submodule source/);
  });

  it('disposing the superproject disposes the submodule source', async () => {
    const parent = await RepoFixture.in(env)
      .commit('a', { files: { r: '1' } })
      .submodule('lib', { from: RepoFixture.in(env).commit('l', { files: { x: '1' } }) })
      .build();
    const source = await out(parent, ['config', 'submodule.lib.url']);
    await parent.dispose();
    await expect(stat(source)).rejects.toMatchObject({ code: 'ENOENT' });
  });
});

describe('remote', () => {
  it('creates a bare remote, pushes everything and tracks the current branch', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .branch('feature')
        .tag('v1')
        .remote('origin'),
    );
    const remotePath = repo.remotes['origin'] ?? '';
    expect(await out(repo, ['--git-dir', remotePath, 'rev-parse', '--is-bare-repository'])).toBe(
      'true',
    );
    expect(await out(repo, ['--git-dir', remotePath, 'for-each-ref', '--format=%(refname)'])).toBe(
      'refs/heads/feature\nrefs/heads/main\nrefs/tags/v1',
    );
    expect(await out(repo, ['rev-parse', '@{u}'])).toBe(repo.oid('a'));
    expect(await out(repo, ['rev-parse', 'origin/main'])).toBe(repo.oid('a'));
    expect(await out(repo, ['status', '-sb'])).toContain('## main...origin/main');
  });

  it('later commits leave the branch ahead', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .remote('origin')
        .commit('b', { files: { f: '2' } }),
    );
    expect(await out(repo, ['rev-list', '--count', 'origin/main..main'])).toBe('1');
  });

  it('supports an explicit url and an unborn repository', async () => {
    const repo = await build((b) => b.remote('origin', { url: 'https://example.invalid/x.git' }));
    expect(await out(repo, ['remote', 'get-url', 'origin'])).toBe('https://example.invalid/x.git');
    const empty = await build((b) => b.remote('origin'));
    expect(await out(empty, ['remote'])).toBe('origin');
    expect((await empty.state()).refs).toEqual({});
  });

  it('can have several remotes and removes them on dispose', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .remote('origin')
      .remote('backup')
      .build();
    expect(Object.keys(repo.remotes).sort()).toEqual(['backup', 'origin']);
    const paths = Object.values(repo.remotes);
    await repo.dispose();
    for (const p of paths) await expect(stat(p)).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('a detached HEAD pushes branches without setting an upstream', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .detach()
        .remote('origin'),
    );
    expect(await out(repo, ['rev-parse', 'origin/main'])).toBe(repo.oid('a'));
  });
});

describe('config', () => {
  it('sets repository-local configuration', async () => {
    const repo = await build((b) =>
      b.config('core.ignorecase', 'false').config('custom.key', 'a value with spaces'),
    );
    expect(await out(repo, ['config', '--local', 'custom.key'])).toBe('a value with spaces');
  });
});

describe('hook', () => {
  it('writes an executable hook that rejects commits with its exit status', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).hook('pre-commit', 'echo "no way" >&2', { exit: 1 }),
    );
    const file = join(repo.commonDir, 'hooks', 'pre-commit');
    if (process.platform !== 'win32') expect((await stat(file)).mode & 0o111).not.toBe(0);
    await repo.writeFile('f', '2');
    await repo.git(['add', 'f']);
    const r = await repo.git(['commit', '-m', 'x'], { expectFail: true });
    expect(r.code).toBe(1);
    expect(r.stderr).toContain('no way');
  });

  it('a hook with exit 0 lets the commit through and sees the environment', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).hook('post-commit', 'echo ran > .git/hook-ran'),
    );
    await repo.writeFile('f', '2');
    await repo.git(['commit', '-aqm', 'x']);
    expect(await readFile(join(repo.gitDir, 'hook-ran'), 'utf8')).toBe('ran\n');
  });

  it('converts CRLF scripts so sh can run them', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).hook('pre-commit', 'echo crlf >&2\r\n', { exit: 2 }),
    );
    await repo.writeFile('f', '2');
    const r = await repo.git(['commit', '-aqm', 'x'], { expectFail: true });
    expect(r.code).toBe(1); // git commit reports 1 whatever the hook's status
    expect(r.stderr).toContain('crlf');
  });

  it('rejects invalid hook names and exit codes', async () => {
    await expect(build((b) => b.hook('../evil', 'true'))).rejects.toThrow(/invalid hook name/);
    await expect(build((b) => b.hook('pre-commit', 'true', { exit: 300 }))).rejects.toThrow(
      RangeError,
    );
  });

  it('can be removed again (not executable hooks are ignored by git)', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).hook('pre-commit', 'exit 1'),
    );
    if (process.platform !== 'win32') {
      await chmod(join(repo.commonDir, 'hooks', 'pre-commit'), 0o644);
      await repo.writeFile('f', '2');
      const r = await repo.git(['commit', '-aqm', 'x'], { expectFail: true });
      expect(r.code).toBe(0);
    }
  });
});

describe('lock and unlock', () => {
  it('creates index.lock which blocks index writes', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }).lock());
    await expect(stat(join(repo.gitDir, 'index.lock'))).resolves.toBeDefined();
    await repo.writeFile('g', '1');
    const r = await repo.git(['add', 'g'], { expectFail: true });
    expect(r.code).not.toBe(0);
    expect(r.stderr).toContain('index.lock');
  });

  it('unlock removes it and is idempotent', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .lock()
        .unlock()
        .unlock(),
    );
    await expect(stat(join(repo.gitDir, 'index.lock'))).rejects.toMatchObject({ code: 'ENOENT' });
    await repo.writeFile('g', '1');
    await repo.git(['add', 'g']);
  });
});

describe('conflict', () => {
  it('leaves a merge in progress with three index stages and labels', async () => {
    const repo = await build((b) => b.commit('a', { files: { other: '1' } }).conflict());
    expect(await out(repo, ['ls-files', '-u'])).toMatch(
      / 1\tconflict.txt\n.* 2\tconflict.txt\n.* 3\tconflict.txt$/,
    );
    await expect(stat(join(repo.gitDir, 'MERGE_HEAD'))).resolves.toBeDefined();
    expect(await out(repo, ['status', '--porcelain'])).toBe('UU conflict.txt');
    expect(repo.oid('conflict-theirs')).toBe(await out(repo, ['rev-parse', 'MERGE_HEAD']));
    expect(repo.oid('conflict-ours')).toBe(await out(repo, ['rev-parse', 'HEAD']));
    const body = await readFile(join(repo.path, 'conflict.txt'), 'utf8');
    expect(body).toContain('<<<<<<<');
    expect(body).toContain('>>>>>>> conflict-theirs');
  });

  it('honours custom spec values', async () => {
    const repo = await build((b) =>
      b.conflict({
        path: 'sub/x.txt',
        base: 'b\n',
        ours: 'o\n',
        theirs: 't\n',
        theirsBranch: 'other',
        label: 'c',
      }),
    );
    expect(await out(repo, ['status', '--porcelain'])).toBe('UU sub/x.txt');
    expect(repo.oid('c-theirs')).toBeDefined();
    expect(await out(repo, ['branch', '--show-current'])).toBe('main');
  });

  it('works from a detached HEAD', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .detach()
        .conflict(),
    );
    expect((await repo.state()).head.kind).toBe('detached');
    expect(await out(repo, ['status', '--porcelain'])).toBe('UU conflict.txt');
  });

  it('fails when the sides do not conflict', async () => {
    await expect(build((b) => b.conflict({ ours: 'same\n', theirs: 'same\n' }))).rejects.toThrow(
      /expected a merge conflict/,
    );
  });
});

describe('file helpers', () => {
  it('files() writes without staging, binary() keeps bytes, crlf() converts, largeFile() is deterministic', async () => {
    const bytes = new Uint8Array([1, 2, 0, 3]);
    const mk = (b: ReturnType<typeof RepoFixture.in>) =>
      b
        .commit('a', { files: { keep: '1' } })
        .files({ 'f.txt': 'x\n' })
        .binary('b.bin', bytes)
        .crlf('c.txt', 'one\ntwo\r\nthree\n')
        .largeFile('big.dat', 100_000);
    const repo = await build(mk);
    expect(await out(repo, ['status', '--porcelain'])).toBe(
      '?? b.bin\n?? big.dat\n?? c.txt\n?? f.txt',
    );
    expect(new Uint8Array(await readFile(join(repo.path, 'b.bin')))).toEqual(bytes);
    expect(await readFile(join(repo.path, 'c.txt'), 'utf8')).toBe('one\r\ntwo\r\nthree\r\n');
    const big = await readFile(join(repo.path, 'big.dat'));
    expect(big.byteLength).toBe(100_000);
    const again = await build(mk);
    expect((await readFile(join(again.path, 'big.dat'))).equals(big)).toBe(true);
  });

  it('largeFile supports multi-megabyte files', async () => {
    const repo = await build((b) =>
      b
        .largeFile('huge.bin', 5 * 1024 * 1024)
        .exec(['add', 'huge.bin'])
        .commit('h'),
    );
    expect(Number(await out(repo, ['cat-file', '-s', 'HEAD:huge.bin']))).toBe(5 * 1024 * 1024);
  });

  it('deleteFiles removes from the worktree only', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }).deleteFiles('f'));
    expect(await out(repo, ['status', '--porcelain'])).toBe(' D f');
  });

  it('exec runs arbitrary git with the counter date', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).exec(['commit', '--allow-empty', '-qm', 'via exec']),
    );
    expect(await out(repo, ['log', '-1', '--format=%s|%cI'])).toBe(
      'via exec|2024-01-01T00:01:00+00:00',
    );
    await expect(build((b) => b.exec(['definitely-not-a-command']))).rejects.toThrow(
      GitFixtureError,
    );
  });
});

describe('repo handle', () => {
  it('git() returns bytes, supports stdin and cwd, and throws on failure unless expectFail', async () => {
    const repo = await build((b) => b.commit('a', { files: { 'sub/f': '1' } }));
    const h = await repo.git(['hash-object', '--stdin'], { stdin: 'hello\n' });
    expect(Buffer.from(h.stdout).toString().trim()).toBe(
      'ce013625030ba8dba906f756967f9e9ca394464a',
    );
    expect(
      Buffer.from(
        (await repo.git(['rev-parse', '--show-prefix'], { cwd: join(repo.path, 'sub') })).stdout,
      ).toString(),
    ).toBe('sub/\n');
    await expect(repo.git(['rev-parse', '--verify', 'nope'])).rejects.toBeInstanceOf(
      GitFixtureError,
    );
    const r = await repo.git(['rev-parse', '--verify', 'nope'], { expectFail: true });
    expect(r.code).not.toBe(0);
    expect(r.stderr).not.toBe('');
  });

  it('git() returns binary stdout untouched', async () => {
    const bytes = new Uint8Array([0xff, 0xfe, 0, 1, 2]);
    const repo = await build((b) => b.commit('a', { files: { 'x.bin': bytes } }));
    expect((await repo.git(['cat-file', 'blob', 'HEAD:x.bin'])).stdout).toEqual(bytes);
  });

  it('GitFixtureError carries args, exit code and stderr', async () => {
    const repo = await build((b) => b);
    const e = await repo.git(['frobnicate']).catch((x: unknown) => x);
    expect(e).toBeInstanceOf(GitFixtureError);
    expect((e as GitFixtureError).code).toBe(1);
    expect((e as GitFixtureError).args).toEqual(['frobnicate']);
    expect((e as GitFixtureError).stderr).toContain('frobnicate');
  });

  it('exposes native absolute paths for path, gitDir and commonDir', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }).worktree('wt'));
    expect(repo.gitDir).toBe(join(repo.path, '.git'));
    expect(repo.commonDir).toBe(repo.gitDir);
    expect(repo.env).toBe(env.env);
  });

  it('writeFile and deleteFile mutate the worktree', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }));
    await repo.writeFile('new/dir/file.txt', 'content');
    await repo.writeFile('bin', new Uint8Array([9, 9]));
    expect(await readFile(join(repo.path, 'new/dir/file.txt'), 'utf8')).toBe('content');
    await repo.deleteFile('new');
    await repo.deleteFile('does-not-exist');
    await expect(stat(join(repo.path, 'new'))).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(repo.writeFile('../x', 'x')).rejects.toThrow(RangeError);
    await expect(repo.deleteFile('')).rejects.toThrow(RangeError);
  });

  it('oid() names the known labels when a label is unknown', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }));
    expect(() => repo.oid('zzz')).toThrow(/unknown label "zzz" \(known: a\)/);
    const empty = await build((b) => b);
    expect(() => empty.oid('a')).toThrow(/known: none/);
  });

  it('nextDate continues the build counter', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }));
    expect(repo.nextDate()).toBe('2024-01-01T00:01:00+0000');
  });
});

describe('repository options', () => {
  it('names the directory, including spaces and unicode', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }), {
      name: 'my répo with spaces',
    });
    expect(repo.path.endsWith('my répo with spaces')).toBe(true);
    expect(await out(repo, ['rev-parse', '--show-toplevel'])).toBe(repo.path);
  });

  it('rejects invalid and duplicate names', async () => {
    await expect(RepoFixture.in(env, { name: 'a/b' }).build()).rejects.toThrow(
      /invalid repository name/,
    );
    await expect(RepoFixture.in(env, { name: '..' }).build()).rejects.toThrow(
      /invalid repository name/,
    );
    const first = await build((b) => b, { name: 'dup' });
    expect(first.path).toContain('dup');
    await expect(RepoFixture.in(env, { name: 'dup' }).build()).rejects.toThrow();
  });

  it('bare: true builds a bare repository with branches and tags', async () => {
    const repo = await build(
      (b) =>
        b
          .commit('a', { files: { f: '1' } })
          .branch('x')
          .tag('t', { message: 'm' }),
      { bare: true },
    );
    expect(repo.bare).toBe(true);
    expect(repo.gitDir).toBe(repo.path);
    expect(await out(repo, ['rev-parse', '--is-bare-repository'])).toBe('true');
    const s = await repo.state();
    expect(Object.keys(s.refs).sort()).toEqual(['refs/heads/main', 'refs/heads/x', 'refs/tags/t']);
    expect(s.index).toEqual([]);
    expect(s.trackedHashes).toEqual({});
    expect(repo.oid('a')).toBe(s.refs['refs/heads/main']);
  });

  it('bare disposal removes the staging work repository too', async () => {
    const repo = await RepoFixture.in(env, { name: 'bare-one', bare: true })
      .commit('a', { files: { f: '1' } })
      .build();
    const work = `${repo.path.replace(/bare-one$/, '')}bare-one.work`;
    await expect(stat(work)).resolves.toBeDefined();
    await repo.dispose();
    await expect(stat(work)).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(stat(repo.path)).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('objectFormat sha256 yields 64 hex digit ids', async () => {
    const repo = await build((b) => b.commit('a', { files: { f: '1' } }), {
      objectFormat: 'sha256',
    });
    expect(repo.objectFormat).toBe('sha256');
    expect(repo.oid('a')).toMatch(/^[0-9a-f]{64}$/);
    const s = await repo.state();
    expect(Object.values(s.trackedHashes)[0]).toMatch(/^[0-9a-f]{64}$/);
    expect(s.index[0]).toMatch(/^100644 [0-9a-f]{64} 0\tf$/);
  });

  it('init() sets creation options after the fact', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { f: '1' } }).init({ objectFormat: 'sha256' }),
    );
    expect(repo.oid('a')).toHaveLength(64);
    const bare = await build((b) => b.init({ bare: true }).commit('a', { files: { f: '1' } }));
    expect(bare.bare).toBe(true);
  });

  it('shallow(n) makes the repository shallow with n commits of history', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { f: '1' } })
        .commit('b', { files: { f: '2' } })
        .commit('c', { files: { f: '3' } })
        .shallow(2),
    );
    expect(await out(repo, ['rev-parse', '--is-shallow-repository'])).toBe('true');
    expect(await out(repo, ['rev-list', '--count', 'HEAD'])).toBe('2');
    await expect(build((b) => b.commit('a', { files: { f: '1' } }).shallow(0))).rejects.toThrow(
      RangeError,
    );
    await expect(build((b) => b.shallow(1))).rejects.toThrow();
  });

  it('a failing build leaves nothing behind', async () => {
    const before = await RepoFixture.in(env, { name: 'failing' })
      .commit('a', { files: { f: '1' } })
      .build()
      .catch(() => undefined);
    expect(before).toBeDefined();
    await before?.dispose();
    await expect(
      RepoFixture.in(env, { name: 'failing2' })
        .commit('a', { files: { f: '1' } })
        .commit('a', { files: { f: '2' } })
        .build(),
    ).rejects.toThrow();
    await expect(stat(join(env.home, '..', 'repos', 'failing2'))).rejects.toMatchObject({
      code: 'ENOENT',
    });
  });

  it('dispose is idempotent', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .build();
    await repo.dispose();
    await expect(repo.dispose()).resolves.toBeUndefined();
  });

  it('a failing bare build leaves neither the staging nor the final directory', async () => {
    await expect(
      RepoFixture.in(env, { name: 'bare-fail', bare: true })
        .commit('a', { files: { f: '1' } })
        .exec(['definitely-not-a-command'])
        .build(),
    ).rejects.toThrow(GitFixtureError);
    const repos = join(env.home, '..', 'repos');
    await expect(stat(join(repos, 'bare-fail'))).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(stat(join(repos, 'bare-fail.work'))).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('dispose removes every directory even when a child fails, then reports the failure', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .remote('origin')
      .build();
    const remotePath = repo.remotes['origin'] ?? '';
    const failing = { dispose: () => Promise.reject(new Error('child failed')) };
    // Only `dispose` of a child is used; the cast keeps the test free of a full Repo stub.
    (repo as unknown as { children: unknown[] }).children.push(failing);
    await expect(repo.dispose()).rejects.toThrow('child failed');
    await expect(stat(repo.path)).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(stat(remotePath)).rejects.toMatchObject({ code: 'ENOENT' });
  });
});
