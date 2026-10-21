import { describe, expect, it } from 'vitest';

import {
  unsafeRefName,
  unsafeRepoPath,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type RepoPath,
} from '@git-averse/domain';

import { OID_A, OID_B, fakeStack, type FakeStack } from './__fixtures__/fake-stack.js';
import { gitHookNames, isSafeHookName } from './hooks.js';
import { maxCommitGraphReadBytes } from './maintenance.js';

const ref = unsafeRefName;
const rel = unsafeRepoRelativePath;

async function code(p: Promise<{ ok: boolean; error?: { code: string } }>): Promise<string> {
  const r = await p;
  return r.ok ? 'ok' : (r.error?.code ?? '?');
}

function worktreeList(
  entries: readonly { path: string; head?: string; branch?: string; extra?: string[] }[],
): string {
  return entries
    .map((e) =>
      [
        `worktree ${e.path}`,
        `HEAD ${e.head ?? OID_A}`,
        e.branch === undefined ? 'detached' : `branch ${e.branch}`,
        ...(e.extra ?? []),
        '',
      ].join('\0'),
    )
    .join('\0')
    .concat('\0');
}

describe('WorktreeCli', () => {
  it('lists with --porcelain -z', async () => {
    const s = fakeStack();
    s.spawner.on(['worktree', 'list']).stdout(
      worktreeList([
        { path: '/work/my repo', branch: 'refs/heads/main' },
        { path: '/w/x', extra: ['locked why'] },
      ]),
    );
    const r = await s.engine.worktree.list(s.repo);
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'worktree', 'list', '--porcelain', '-z']);
    expect(r.ok && r.value.map((w) => [w.path, w.isMain, w.locked])).toEqual([
      ['/work/my repo', true, undefined],
      ['/w/x', false, { reason: 'why' }],
    ]);
  });

  it('adds with each option and returns the listed worktree (matched by real path)', async () => {
    const s = fakeStack();
    s.fs.seedDir('/w/new wt');
    s.spawner.on(['worktree', 'add']).exit(0).times(3);
    s.spawner
      .on(['worktree', 'list'])
      .stdout(
        worktreeList([
          { path: '/work/my repo', branch: 'refs/heads/main' },
          { path: '/w/new wt', branch: 'refs/heads/n', head: OID_B },
        ]),
      )
      .times(3);
    const wt = s.engine.worktree;
    const a = await wt.add(s.repo, {
      path: unsafeRepoPath('/w/new wt'),
      newBranch: ref('refs/heads/n'),
      commitish: unsafeRevspec('v1'),
      force: true,
    });
    expect(a.ok && a.value).toMatchObject({
      path: '/w/new wt',
      branch: 'refs/heads/n',
      head: OID_B,
    });
    await wt.add(s.repo, { path: unsafeRepoPath('/w/new wt'), branch: ref('refs/heads/feature') });
    await wt.add(s.repo, { path: unsafeRepoPath('/w/new wt'), detach: true });
    expect(s.argvs().filter((x) => x[2] === 'add')).toEqual([
      [
        '--literal-pathspecs',
        'worktree',
        'add',
        '-q',
        '-f',
        '-b',
        'n',
        '--end-of-options',
        '/w/new wt',
        'v1',
      ],
      ['--literal-pathspecs', 'worktree', 'add', '-q', '--end-of-options', '/w/new wt', 'feature'],
      ['--literal-pathspecs', 'worktree', 'add', '-q', '--detach', '--end-of-options', '/w/new wt'],
    ]);
  });

  it('compares paths case-insensitively on Windows and reports NotFound when missing', async () => {
    const s = fakeStack({ platform: 'win32' });
    s.spawner.on(['worktree', 'add']).exit(0).times(2);
    s.spawner
      .on(['worktree', 'list'])
      .stdout(worktreeList([{ path: 'C:/work/my repo' }, { path: 'C:/W/Linked' }]))
      .times(2);
    const a = await s.engine.worktree.add(s.repo, {
      path: unsafeRepoPath('c:\\w\\linked'),
      detach: true,
    });
    expect(a.ok && a.value.path).toBe('C:/W/Linked');
    const b = await s.engine.worktree.add(s.repo, {
      path: unsafeRepoPath('C:\\elsewhere'),
      detach: true,
    });
    expect(b.ok ? '' : b.error.code).toBe('NotFound');
  });

  it('refuses relative paths and contradictory options before spawning', async () => {
    const s = fakeStack();
    const wt = s.engine.worktree;
    // Relative paths reach the port only from untyped callers.
    const relPath = 'x/y' as RepoPath;
    expect(await code(wt.add(s.repo, { path: relPath }))).toBe('InvalidArgument');
    expect(await code(wt.remove(s.repo, relPath, { force: false }))).toBe('InvalidArgument');
    expect(await code(wt.lock(s.repo, relPath))).toBe('InvalidArgument');
    expect(await code(wt.unlock(s.repo, relPath))).toBe('InvalidArgument');
    const p = unsafeRepoPath('/w/a');
    expect(
      await code(
        wt.add(s.repo, { path: p, branch: ref('refs/heads/a'), newBranch: ref('refs/heads/b') }),
      ),
    ).toBe('InvalidArgument');
    expect(
      await code(wt.add(s.repo, { path: p, newBranch: ref('refs/heads/b'), detach: true })),
    ).toBe('InvalidArgument');
    expect(await code(wt.add(s.repo, { path: p, newBranch: ref('refs/tags/b') }))).toBe(
      'InvalidArgument',
    );
    expect(await code(wt.add(s.repo, { path: p, branch: ref('refs/tags/b') }))).toBe(
      'InvalidArgument',
    );
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('removes, locks, unlocks and prunes', async () => {
    const s = fakeStack();
    s.spawner.on(['worktree']).exit(0).persist();
    const wt = s.engine.worktree;
    const p = unsafeRepoPath('/w/a b');
    await wt.remove(s.repo, p, { force: true });
    await wt.remove(s.repo, p, { force: false });
    await wt.lock(s.repo, p, 'usb ✓');
    await wt.lock(s.repo, p, '');
    await wt.unlock(s.repo, p);
    await wt.prune(s.repo);
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'worktree', 'remove', '--force', '--end-of-options', '/w/a b'],
      ['--literal-pathspecs', 'worktree', 'remove', '--end-of-options', '/w/a b'],
      ['--literal-pathspecs', 'worktree', 'lock', '--reason=usb ✓', '--end-of-options', '/w/a b'],
      ['--literal-pathspecs', 'worktree', 'lock', '--end-of-options', '/w/a b'],
      ['--literal-pathspecs', 'worktree', 'unlock', '--end-of-options', '/w/a b'],
      ['--literal-pathspecs', 'worktree', 'prune'],
    ]);
  });

  it('maps worktree failures', async () => {
    const s = fakeStack();
    const fail = (msg: string): void => {
      s.spawner.on(['worktree']).stderr(msg).exit(128);
    };
    fail("fatal: '/w/a' contains modified or untracked files, use --force to delete it\n");
    fail(
      "fatal: cannot remove a locked working tree;\nuse 'remove -f -f' to override or unlock first\n",
    );
    fail("fatal: '/w/a' is already locked, reason: x\n");
    fail("fatal: '/w/a' is not locked\n");
    fail("fatal: '/w' is a main working tree\n");
    fail("fatal: '/w/a' is not a working tree\n");
    fail("fatal: 'main' is already used by worktree at '/w'\n");
    fail("fatal: '/w/a' already exists\n");
    const p = unsafeRepoPath('/w/a');
    const wt = s.engine.worktree;
    const results = [
      await wt.remove(s.repo, p, { force: false }),
      await wt.remove(s.repo, p, { force: false }),
      await wt.lock(s.repo, p),
      await wt.unlock(s.repo, p),
      await wt.remove(s.repo, p, { force: false }),
      await wt.remove(s.repo, p, { force: false }),
      await wt.add(s.repo, { path: p, branch: ref('refs/heads/main') }),
      await wt.add(s.repo, { path: p, detach: true }),
    ];
    expect(
      results.map((r) => (r.ok ? 'ok' : `${r.error.code}:${reasonOf(r.error.details['reason'])}`)),
    ).toEqual([
      'UnstagedChanges:',
      'PreconditionFailed:locked',
      'PreconditionFailed:alreadyLocked',
      'PreconditionFailed:notLocked',
      'PreconditionFailed:mainWorktree',
      'NotFound:',
      'PreconditionFailed:branchCheckedOut',
      'PreconditionFailed:alreadyExists',
    ]);
  });
});

describe('SubmoduleCli', () => {
  const gitmodules = '/work/my repo/.gitmodules';
  const status = ` ${OID_A} vendor/lib (heads/main)\n-${OID_B} other\n`;
  const config =
    'submodule.lib.path\nvendor/lib\0submodule.lib.url\nhttps://example.invalid/lib.git\0submodule.other.path\nother\0';

  function seed(s: FakeStack): void {
    s.fs.seed({ [gitmodules]: '[submodule "lib"]\n' });
  }

  it('lists from submodule status and .gitmodules', async () => {
    const s = fakeStack();
    seed(s);
    s.spawner.on(['submodule', 'status']).stdout(status);
    s.spawner.on(['config', '-z']).stdout(config);
    const r = await s.engine.submodule.list(s.repo);
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'submodule', 'status'],
      ['--literal-pathspecs', 'config', '-z', '--file=.gitmodules', '--list'],
    ]);
    expect(r.ok && r.value).toEqual([
      {
        name: 'lib',
        path: 'vendor/lib',
        url: 'https://example.invalid/lib.git',
        head: OID_A,
        state: 'initialized',
      },
      { name: 'other', path: 'other', head: OID_B, state: 'uninitialized' },
    ]);
  });

  it('lists nothing in a bare repository and without .gitmodules', async () => {
    const bare = fakeStack({ bare: true });
    expect(await bare.engine.submodule.list(bare.repo)).toEqual({ ok: true, value: [] });
    expect(bare.spawner.calls).toHaveLength(0);
    const s = fakeStack();
    s.spawner.on(['submodule', 'status']).stdout('');
    expect(await s.engine.submodule.list(s.repo)).toEqual({ ok: true, value: [] });
    expect(s.spawner.calls).toHaveLength(1);
  });

  it('treats an empty .gitmodules (config exit 1) as no declarations', async () => {
    const s = fakeStack();
    seed(s);
    s.spawner.on(['submodule', 'status']).stdout('');
    s.spawner.on(['config', '-z']).exit(1);
    expect(await s.engine.submodule.list(s.repo)).toEqual({ ok: true, value: [] });
  });

  it('adds with the URL after --, then reads the submodule back', async () => {
    const s = fakeStack();
    seed(s);
    s.spawner.on(['submodule', 'add']).exit(0);
    s.spawner.on(['submodule', 'status']).stdout(` ${OID_A} deps/x y\n`);
    s.spawner
      .on(['config', '-z'])
      .stdout('submodule.dep.path\ndeps/x y\0submodule.dep.url\n../x.git\0');
    const r = await s.engine.submodule.add(s.repo, {
      url: '../x.git',
      path: rel('deps/x y'),
      name: 'dep',
      branch: 'stable',
    });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'submodule',
      'add',
      '--quiet',
      '-b',
      'stable',
      '--name',
      'dep',
      '--',
      '../x.git',
      'deps/x y',
    ]);
    expect(r.ok && r.value).toMatchObject({ name: 'dep', path: 'deps/x y', state: 'initialized' });
  });

  it('refuses dangerous URLs, names and branches before spawning', async () => {
    const s = fakeStack();
    const sm = s.engine.submodule;
    for (const url of ['', '-u', '--upload-pack=x']) {
      expect(await code(sm.add(s.repo, { url, path: rel('x') }))).toBe('InvalidArgument');
    }
    expect(await code(sm.add(s.repo, { url: 'u', path: rel('x'), name: 'a\nb' }))).toBe(
      'InvalidArgument',
    );
    expect(await code(sm.add(s.repo, { url: 'u', path: rel('x'), name: '' }))).toBe(
      'InvalidArgument',
    );
    expect(await code(sm.add(s.repo, { url: 'u', path: rel('x'), branch: '-x' }))).toBe(
      'InvalidArgument',
    );
    expect(await code(sm.add(s.repo, { url: 'u', path: rel('x'), name: '-x' }))).toBe(
      'InvalidArgument',
    );
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('maps add failures', async () => {
    const s = fakeStack();
    s.spawner.on(['submodule', 'add']).stderr("fatal: 'x' already exists in the index\n").exit(128);
    s.spawner
      .on(['submodule', 'add'])
      .stderr("fatal: clone of 'u' into submodule path '/w/x' failed\n")
      .exit(128);
    expect(await code(s.engine.submodule.add(s.repo, { url: 'u', path: rel('x') }))).toBe(
      'PreconditionFailed',
    );
    expect(await code(s.engine.submodule.add(s.repo, { url: 'u', path: rel('x') }))).toBe('Io');
  });

  it('inits, updates and deinits', async () => {
    const s = fakeStack();
    s.spawner.on(['submodule']).exit(0).persist();
    const sm = s.engine.submodule;
    await sm.init(s.repo);
    await sm.init(s.repo, [rel('a b')]);
    await sm.update(s.repo, {});
    await sm.update(s.repo, { paths: [rel('a')], init: true, recursive: true });
    await sm.deinit(s.repo, rel('a'), { force: true });
    await sm.deinit(s.repo, rel('a'), { force: false });
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'submodule', 'init', '--quiet'],
      ['--literal-pathspecs', 'submodule', 'init', '--quiet', '--', 'a b'],
      ['--literal-pathspecs', 'submodule', 'update', '--quiet'],
      ['--literal-pathspecs', 'submodule', 'update', '--quiet', '--init', '--recursive', '--', 'a'],
      ['--literal-pathspecs', 'submodule', 'deinit', '--quiet', '-f', '--', 'a'],
      ['--literal-pathspecs', 'submodule', 'deinit', '--quiet', '--', 'a'],
    ]);
  });

  it('removes: deinit, rm, config section, modules directory', async () => {
    const s = fakeStack();
    seed(s);
    s.fs.seed({
      '/work/my repo/.git/modules/lib/HEAD': 'x',
      '/work/my repo/.git/modules/libx/HEAD': 'keep',
    });
    s.spawner.on(['submodule', 'status']).stdout(status);
    s.spawner.on(['config', '-z']).stdout(config);
    s.spawner.on(['submodule', 'deinit']).exit(0);
    s.spawner.on(['rm']).exit(0);
    s.spawner.on(['config', '--local']).stderr('fatal: no such section: submodule.lib\n').exit(128);
    expect(await code(s.engine.submodule.remove(s.repo, rel('vendor/lib')))).toBe('ok');
    expect(s.argvs().slice(2)).toEqual([
      ['--literal-pathspecs', 'submodule', 'deinit', '--quiet', '-f', '--', 'vendor/lib'],
      ['--literal-pathspecs', 'rm', '-f', '-q', '--ignore-unmatch', '--', 'vendor/lib'],
      [
        '--literal-pathspecs',
        'config',
        '--local',
        '--remove-section',
        '--end-of-options',
        'submodule.lib',
      ],
    ]);
    expect(await s.fs.exists('/work/my repo/.git/modules/lib')).toBe(false);
    expect(await s.fs.exists('/work/my repo/.git/modules/libx/HEAD')).toBe(true);
  });

  it('skips deinit for an uninitialised submodule and fails on config errors', async () => {
    const s = fakeStack();
    seed(s);
    s.spawner.on(['submodule', 'status']).stdout(status);
    s.spawner.on(['config', '-z']).stdout(config);
    s.spawner.on(['rm']).exit(0);
    s.spawner
      .on(['config', '--local'])
      .stderr('fatal: could not lock config file .git/config: File exists\n')
      .exit(255);
    expect(await code(s.engine.submodule.remove(s.repo, rel('other')))).toBe('IndexLocked');
    expect(s.argvs().some((a) => a.includes('deinit'))).toBe(false);
  });

  it('reports NotFound for an unknown path', async () => {
    const s = fakeStack();
    s.spawner.on(['submodule', 'status']).stdout('');
    expect(await code(s.engine.submodule.remove(s.repo, rel('x')))).toBe('NotFound');
  });

  it('never deletes outside <common dir>/modules for odd names', async () => {
    const s = fakeStack();
    seed(s);
    s.fs.seed({ '/work/my repo/.git/config': 'keep' });
    s.spawner.on(['submodule', 'status']).exit(0).stdout(`-${OID_A} odd\n`);
    s.spawner.on(['config', '-z']).stdout('submodule.../...path\nodd\0');
    s.spawner.on(['rm']).exit(0);
    s.spawner.on(['config', '--local']).exit(0);
    expect(await code(s.engine.submodule.remove(s.repo, rel('odd')))).toBe('ok');
    expect(await s.fs.exists('/work/my repo/.git/config')).toBe(true);
    expect(s.logger.records.some((r) => r.msg === 'submodule.remove.unsafeModuleDir')).toBe(true);
  });
});

describe('HooksCli', () => {
  const dir = '/work/my repo/.git/hooks';

  it('resolves core.hooksPath (absolute, relative, unset)', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).exit(1);
    s.spawner.on(['config']).stdout('.husky/_\n');
    s.spawner.on(['config']).stdout('/etc/hooks/\n');
    const h = s.engine.hooks;
    expect(await h.hooksPath(s.repo)).toEqual({ ok: true, value: dir });
    expect(await h.hooksPath(s.repo)).toEqual({ ok: true, value: '/work/my repo/.husky/_' });
    expect(await h.hooksPath(s.repo)).toEqual({ ok: true, value: '/etc/hooks/' });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'config',
      '--type=path',
      '--get',
      '--end-of-options',
      'core.hooksPath',
    ]);
  });

  it('resolves against the git directory of a bare repository and Windows paths', async () => {
    const bare = fakeStack({ bare: true });
    bare.spawner.on(['config']).stdout('hooks2\n');
    expect(await bare.engine.hooks.hooksPath(bare.repo)).toEqual({
      ok: true,
      value: '/work/my repo/hooks2',
    });
    const win = fakeStack({ platform: 'win32' });
    win.spawner.on(['config']).exit(1);
    win.spawner.on(['config']).stdout('hooks\r\n');
    expect(await win.engine.hooks.hooksPath(win.repo)).toEqual({
      ok: true,
      value: 'C:\\work\\my repo\\.git\\hooks',
    });
    expect(await win.engine.hooks.hooksPath(win.repo)).toEqual({
      ok: true,
      value: 'C:\\work\\my repo\\hooks',
    });
  });

  it('lists known hooks: active wins over sample, executability decides enabled', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).exit(1).persist();
    s.fs.seed({
      [`${dir}/pre-commit`]: 'x',
      [`${dir}/pre-commit.sample`]: 'x',
      [`${dir}/commit-msg`]: 'x',
      [`${dir}/pre-push.sample`]: 'x',
      [`${dir}/not-a-hook`]: 'x',
      [`${dir}/post-checkout/inner`]: 'x',
    });
    s.fs.chmod(`${dir}/pre-commit`, 0o755);
    s.fs.chmod(`${dir}/commit-msg`, 0o644);
    s.fs.symlink(`${dir}/post-merge`, '/nowhere');
    const r = await s.engine.hooks.list(s.repo);
    expect(r.ok && r.value).toEqual([
      { name: 'commit-msg', path: `${dir}/commit-msg`, enabled: false },
      { name: 'pre-commit', path: `${dir}/pre-commit`, enabled: true },
      { name: 'pre-push', path: `${dir}/pre-push.sample`, enabled: false },
    ]);
  });

  it('treats every hook file as executable on Windows, whatever mode is reported', async () => {
    const s = fakeStack({ platform: 'win32' });
    s.spawner.on(['config']).exit(1);
    const dir = 'C:\\work\\my repo\\.git\\hooks';
    s.fs.seed({ [`${dir}\\pre-commit`]: 'x', [`${dir}\\commit-msg`]: 'x' });
    s.fs.chmod(`${dir}\\pre-commit`, 0);
    s.fs.chmod(`${dir}\\commit-msg`, 0o666);
    const r = await s.engine.hooks.list(s.repo);
    expect(r.ok && r.value.map((h) => [h.name, h.enabled])).toEqual([
      ['commit-msg', true],
      ['pre-commit', true],
    ]);
  });

  it('returns [] for a missing directory and propagates other read errors', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).exit(1).persist();
    expect(await s.engine.hooks.list(s.repo)).toEqual({ ok: true, value: [] });
    s.fs.seedDir(dir);
    s.fs.failNext('readDir', 'Io');
    expect(await code(s.engine.hooks.list(s.repo))).toBe('Io');
    s.fs.seed({ [`${dir}/pre-commit`]: 'x' });
    s.fs.failNext('stat', 'Io');
    expect(await code(s.engine.hooks.list(s.repo))).toBe('Io');
  });

  it('enables and disables by renaming, idempotently', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).exit(1).persist();
    s.fs.seed({ [`${dir}/pre-push.sample`]: 'sample', [`${dir}/pre-commit`]: 'active' });
    const h = s.engine.hooks;
    expect(await code(h.setEnabled(s.repo, 'pre-push', true))).toBe('ok');
    expect(s.fs.peekText(`${dir}/pre-push`)).toBe('sample');
    expect(await s.fs.exists(`${dir}/pre-push.sample`)).toBe(false);
    expect(await code(h.setEnabled(s.repo, 'pre-push', true))).toBe('ok');
    expect(await code(h.setEnabled(s.repo, 'pre-commit', false))).toBe('ok');
    expect(s.fs.peekText(`${dir}/pre-commit.sample`)).toBe('active');
    expect(await code(h.setEnabled(s.repo, 'pre-commit', false))).toBe('ok');
    expect(await code(h.setEnabled(s.repo, 'post-merge', true))).toBe('NotFound');
  });

  it('refuses unsafe names', async () => {
    const s = fakeStack();
    for (const bad of ['', '.x', '..', '../x', 'a/b', 'a\\b', 'a\0b', 'a\nb', 'a..b']) {
      expect(isSafeHookName(bad)).toBe(false);
      expect(await code(s.engine.hooks.setEnabled(s.repo, bad, true))).toBe('InvalidArgument');
    }
    expect(gitHookNames.every(isSafeHookName)).toBe(true);
    expect(s.spawner.calls).toHaveLength(0);
  });
});

/** A commit-graph file with the given chunk ids (CGPH v1). */
function commitGraph(ids: readonly string[]): Uint8Array {
  const n = ids.length;
  const bytes = new Uint8Array(8 + (n + 1) * 12 + 4);
  bytes.set([0x43, 0x47, 0x50, 0x48, 1, 1, n, 0]);
  ids.forEach((id, i) => {
    const at = 8 + i * 12;
    for (let k = 0; k < 4; k++) bytes[at + k] = id.charCodeAt(k);
    bytes[at + 11] = 8 + (n + 1) * 12;
  });
  bytes[8 + n * 12 + 11] = 8 + (n + 1) * 12 + 4;
  return bytes;
}

describe('MaintenanceCli', () => {
  const info = '/work/my repo/.git/objects/info';

  it('disposes pools before writing the commit-graph and gc', async () => {
    const s = fakeStack();
    const log = s.pools.log;
    s.spawner
      .on((spec) => {
        log.push(`spawn:${spec.args.filter((a) => !a.startsWith('-')).join(' ')}`);
        return true;
      })
      .exit(0)
      .persist();
    const m = s.engine.maintenance;
    await m.writeCommitGraph(s.repo, { changedPaths: true });
    await m.writeCommitGraph(s.repo, { changedPaths: false });
    await m.gc(s.repo, { prune: 'now', auto: true });
    await m.gc(s.repo, {});
    expect(log.map((l) => l.replace(/^spawn:.*?(commit-graph|gc).*$/, 'spawn:$1'))).toEqual([
      'dispose:repo-1',
      'spawn:commit-graph',
      'dispose:repo-1',
      'spawn:commit-graph',
      'dispose:repo-1',
      'spawn:gc',
      'dispose:repo-1',
      'spawn:gc',
    ]);
    expect(s.argvs()).toEqual([
      [
        '--literal-pathspecs',
        'commit-graph',
        'write',
        '--reachable',
        '--no-progress',
        '--changed-paths',
      ],
      ['--literal-pathspecs', 'commit-graph', 'write', '--reachable', '--no-progress'],
      ['--literal-pathspecs', 'gc', '--quiet', '--prune=now', '--auto'],
      ['--literal-pathspecs', 'gc', '--quiet'],
    ]);
  });

  it('does not dispose or spawn when cancelled, nor for an invalid prune', async () => {
    const s = fakeStack();
    const ac = new AbortController();
    ac.abort();
    expect(await code(s.engine.maintenance.gc(s.repo, {}, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
    expect(
      await code(
        s.engine.maintenance.writeCommitGraph(
          s.repo,
          { changedPaths: true },
          { signal: ac.signal },
        ),
      ),
    ).toBe('Cancelled');
    expect(await code(s.engine.maintenance.gc(s.repo, { prune: 'a\nb' }))).toBe('InvalidArgument');
    expect(s.pools.disposed).toEqual([]);
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('goes on with gc when pool disposal rejects, logging a warning', async () => {
    const s = fakeStack();
    s.pools.disposeFor = () => Promise.reject(new Error('boom'));
    s.spawner.on(['gc']).exit(0);
    expect(await code(s.engine.maintenance.gc(s.repo, {}))).toBe('ok');
    expect(s.logger.records.some((r) => r.msg === 'maintenance.pools.disposeFailed')).toBe(true);
    expect(s.spawner.calls).toHaveLength(1);
  });

  it('reports Cancelled when aborted while the pools are being disposed', async () => {
    const s = fakeStack();
    const ac = new AbortController();
    const original = s.pools.disposeFor.bind(s.pools);
    s.pools.disposeFor = async (repo) => {
      ac.abort();
      await original(repo);
    };
    expect(await code(s.engine.maintenance.gc(s.repo, {}, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('detects single files and chains, with and without Bloom chunks', async () => {
    const s = fakeStack();
    const m = s.engine.maintenance;
    expect(await m.hasCommitGraph(s.repo)).toEqual({
      ok: true,
      value: { present: false, changedPaths: false },
    });
    s.fs.seed({ [`${info}/commit-graph`]: commitGraph(['OIDF', 'OIDL', 'CDAT']) });
    expect(await m.hasCommitGraph(s.repo)).toEqual({
      ok: true,
      value: { present: true, changedPaths: false },
    });
    const tip = 'f'.repeat(40);
    s.fs.seed({
      [`${info}/commit-graphs/commit-graph-chain`]: `${'e'.repeat(40)}\r\n${tip}\n`,
      [`${info}/commit-graphs/graph-${tip}.graph`]: commitGraph(['OIDF', 'BIDX', 'BDAT']),
    });
    expect(await m.hasCommitGraph(s.repo)).toEqual({
      ok: true,
      value: { present: true, changedPaths: true },
    });
  });

  it('treats a malformed or empty chain as absent and propagates read errors', async () => {
    const s = fakeStack();
    const m = s.engine.maintenance;
    s.fs.seed({ [`${info}/commit-graphs/commit-graph-chain`]: 'garbage\n' });
    expect(await m.hasCommitGraph(s.repo)).toEqual({
      ok: true,
      value: { present: false, changedPaths: false },
    });
    s.fs.seed({ [`${info}/commit-graph`]: new Uint8Array([1, 2, 3]) });
    expect(await m.hasCommitGraph(s.repo)).toEqual({
      ok: true,
      value: { present: false, changedPaths: false },
    });
    s.fs.failNext('readText', 'Io');
    expect(await code(m.hasCommitGraph(s.repo))).toBe('Io');
    s.fs.failNext('stat', 'Io');
    expect(await code(m.hasCommitGraph(s.repo))).toBe('Io');
    s.fs.failNext('readFile', 'Io');
    expect(await code(m.hasCommitGraph(s.repo))).toBe('Io');
  });

  it('does not read huge commit-graph files', async () => {
    const s = fakeStack();
    s.fs.seed({ [`${info}/commit-graph`]: commitGraph(['BIDX', 'BDAT']) });
    const realStat = s.fs.stat.bind(s.fs);
    s.fs.stat = async (path, o) => {
      const r = await realStat(path, o);
      return r.ok && r.value !== null
        ? { ok: true, value: { ...r.value, size: maxCommitGraphReadBytes + 1 } }
        : r;
    };
    expect(await s.engine.maintenance.hasCommitGraph(s.repo)).toEqual({
      ok: true,
      value: { present: true, changedPaths: false },
    });
  });
});

describe('engine composition', () => {
  it('exposes every write port, frozen', () => {
    const s: FakeStack = fakeStack();
    expect(Object.keys(s.engine).sort()).toEqual(
      [
        'branch',
        'commit',
        'hooks',
        'maintenance',
        'refUpdate',
        'reset',
        'revert',
        'stash',
        'submodule',
        'tag',
        'workingTree',
        'worktree',
      ].sort(),
    );
    expect(Object.isFrozen(s.engine)).toBe(true);
  });

  it('reads HEAD for every state', async () => {
    const s = fakeStack();
    s.spawner.on(['checkout']).exit(0);
    s.spawner.on(['symbolic-ref']).stderr('fatal: bad\n').exit(128);
    expect(await code(s.engine.branch.checkout(s.repo, { target: unsafeRevspec('x') }))).toBe(
      'GitFailed',
    );
    s.spawner.on(['checkout']).exit(0);
    s.spawner.on(['symbolic-ref']).exit(1);
    s.spawner.on(['rev-parse']).stdout('zz\n');
    expect(await code(s.engine.branch.checkout(s.repo, { target: unsafeRevspec('x') }))).toBe(
      'ParseError',
    );
    s.spawner.on(['checkout']).exit(0);
    s.spawner.on(['symbolic-ref']).exit(1);
    s.spawner.on(['rev-parse']).exit(1);
    const unborn = await s.engine.branch.checkout(s.repo, { target: unsafeRevspec('x') });
    expect(unborn.ok && unborn.value).toEqual({ kind: 'unborn' });
  });
});

function reasonOf(x: unknown): string {
  return typeof x === 'string' ? x : '';
}
