/**
 * Facade services: each method builds the right command spec (defaults filled, native paths
 * converted, bad paths refused before anything runs), plus the read helpers (lists, hooks view,
 * commit template).
 */
import { afterEach, describe, expect, it } from 'vitest';

import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { unsafeOid, unsafeRepoPath, unsafeRepoRelativePath } from '@git-averse/domain';
import { ok } from '@git-averse/kernel';
import { FakeEnv, InMemoryFileSystem, scenarioBuilder } from '@git-averse/testing';

import type { CommandExecutor, CommandSpec } from '../commands/index.js';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { scriptedWrite } from './__fixtures__/unit.js';
import { toRepoRelative, toRepoRelativeList } from './internal/paths.js';
import { createLocalServices } from './local-services.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

function fakeExecutor() {
  const specs: CommandSpec[] = [];
  const executor = {
    run: (_session: unknown, spec: CommandSpec) => {
      specs.push(spec);
      return Promise.resolve(ok({ opId: 'op-1', value: undefined, warnings: [] }));
    },
  };
  // The services only call `run`; the rest of the executor is not needed here.
  return { specs, executor: executor as unknown as CommandExecutor };
}

async function setup(
  data = scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .build(),
) {
  const write = scriptedWrite();
  const session = await createTestSession({ readModel: data, write });
  sessions.push(session);
  const fs = new InMemoryFileSystem();
  const { specs, executor } = fakeExecutor();
  const services = createLocalServices({
    executor,
    fs,
    env: new FakeEnv({ homeDir: '/home/me' }),
    init: { discovery: session.engine.discovery, clock: { now: () => 0 } },
  });
  return { session, services, specs, fs, write };
}

const sel = {
  path: unsafeRepoRelativePath('a.txt'),
  hunks: [{ index: 0, lines: [1] }, { index: 2 }],
};

describe('command specs', () => {
  it('staging', async () => {
    const { session, services: s, specs } = await setup();
    await s.staging.stage(session, ['/repo/a.txt', './b.txt']);
    await s.staging.unstage(session, 'all');
    await s.staging.stageHunks(session, sel);
    await s.staging.unstageHunks(session, sel, { context: 1 });
    await s.staging.applyPatch(session, 'P');
    await s.staging.discard(session, ['a.txt'], { untracked: true });
    await s.staging.discardHunks(session, sel);
    await s.staging.clean(session, { paths: ['tmp'], ignored: true });
    await s.staging.clean(session);
    await s.staging.revertHunkFromCommit(session, unsafeOid('a'.repeat(40)), sel, {
      toIndex: true,
    });
    await s.staging.restoreFromCommit(session, unsafeOid('a'.repeat(40)), ['a.txt']);
    expect(specs).toEqual([
      { type: 'stage', params: { paths: ['a.txt', 'b.txt'] } },
      { type: 'unstage', params: { paths: 'all' } },
      {
        type: 'stageHunks',
        params: {
          selection: { path: 'a.txt', hunks: [{ index: 0, lines: [1] }, { index: 2 }] },
          context: 3,
        },
      },
      {
        type: 'unstageHunks',
        params: {
          selection: { path: 'a.txt', hunks: [{ index: 0, lines: [1] }, { index: 2 }] },
          context: 1,
        },
      },
      { type: 'applyPatch', params: { patch: 'P', index: true, worktree: false, reverse: false } },
      {
        type: 'discard',
        params: {
          target: { kind: 'paths', paths: ['a.txt'] },
          staged: false,
          untracked: true,
          ignored: false,
        },
      },
      {
        type: 'discard',
        params: {
          target: {
            kind: 'hunks',
            selection: { path: 'a.txt', hunks: [{ index: 0, lines: [1] }, { index: 2 }] },
            context: 3,
          },
          staged: false,
          untracked: false,
          ignored: false,
        },
      },
      { type: 'clean', params: { paths: ['tmp'], directories: true, ignored: true } },
      { type: 'clean', params: { directories: true, ignored: false } },
      {
        type: 'revertHunkFromCommit',
        params: {
          oid: 'a'.repeat(40),
          selection: { path: 'a.txt', hunks: [{ index: 0, lines: [1] }, { index: 2 }] },
          context: 3,
          toIndex: true,
        },
      },
      {
        type: 'restoreFromCommit',
        params: { oid: 'a'.repeat(40), paths: ['a.txt'], staged: true },
      },
    ]);
  });

  it('refuses paths outside the worktree without running anything', async () => {
    const { session, services: s, specs } = await setup();
    expectErr(await s.staging.stage(session, ['/elsewhere/a.txt']), 'InvalidArgument');
    expectErr(await s.staging.discard(session, ['../up']), 'InvalidArgument');
    expectErr(await s.stash.push(session, { paths: ['/repo'] }), 'InvalidArgument');
    expectErr(await s.submodule.add(session, { url: 'u', path: '/x' }), 'InvalidArgument');
    expectErr(await s.ignore.stopTracking(session, ['a\0b']), 'InvalidArgument');
    expect(specs).toEqual([]);
  });

  it('commit, branch, tag, history', async () => {
    const { session, services: s, specs } = await setup();
    await s.commit.commit(session, { message: 'm' });
    await s.commit.commit(session, {
      message: 'm',
      amend: true,
      noVerify: true,
      sign: true,
      coAuthors: [{ name: 'A', email: 'a@x' }],
      allowEmpty: true,
    });
    await s.commit.amendMessage(session, 'reworded');
    await s.branch.create(session, 'x');
    await s.branch.create(session, 'y', { startPoint: 'main', force: true, track: true });
    await s.branch.delete(session, ['x', 'y'], { force: true });
    await s.branch.rename(session, 'x', 'z');
    await s.branch.checkout(session, 'main', { policy: 'autostash' });
    await s.branch.checkout(session, 'HEAD~1', {
      policy: 'force',
      createBranch: 'n',
      detach: false,
    });
    await s.branch.setUpstream(session, 'main', null);
    await s.tag.create(session, 'v1');
    await s.tag.create(session, 'v2', { target: 'HEAD', message: 'm', sign: false, force: true });
    await s.tag.delete(session, 'v1');
    await s.tag.delete(session, ['v1', 'v2']);
    await s.tag.rename(session, 'v1', 'v3');
    await s.tag.move(session, 'v3', 'HEAD~1');
    await s.history.reset(session, 'HEAD~1', 'keep');
    await s.history.revert(session, [unsafeOid('b'.repeat(40))]);
    await s.history.revert(session, [unsafeOid('b'.repeat(40))], { noCommit: true, mainline: 1 });
    expect(specs.map((x) => [x.type, x.params])).toEqual([
      ['commit', { message: 'm', amend: false, noVerify: false, coAuthors: [], allowEmpty: false }],
      [
        'commit',
        {
          message: 'm',
          amend: true,
          noVerify: true,
          sign: true,
          coAuthors: [{ name: 'A', email: 'a@x' }],
          allowEmpty: true,
        },
      ],
      ['commit.amendMessage', { message: 'reworded', noVerify: false }],
      ['branch.create', { name: 'x', force: false, track: false }],
      ['branch.create', { name: 'y', startPoint: 'main', force: true, track: true }],
      ['branch.delete', { names: ['x', 'y'], force: true, remote: false }],
      ['branch.rename', { from: 'x', to: 'z', force: false }],
      ['branch.checkout', { target: 'main', policy: 'autostash', detach: false }],
      ['branch.checkout', { target: 'HEAD~1', policy: 'force', createBranch: 'n', detach: false }],
      ['branch.setUpstream', { branch: 'main', upstream: null }],
      ['tag.create', { name: 'v1', force: false }],
      ['tag.create', { name: 'v2', target: 'HEAD', message: 'm', sign: false, force: true }],
      ['tag.delete', { names: ['v1'] }],
      ['tag.delete', { names: ['v1', 'v2'] }],
      ['tag.rename', { from: 'v1', to: 'v3' }],
      ['tag.move', { name: 'v3', target: 'HEAD~1' }],
      ['reset', { target: 'HEAD~1', mode: 'keep' }],
      ['revert', { oids: ['b'.repeat(40)], noCommit: false }],
      ['revert', { oids: ['b'.repeat(40)], noCommit: true, mainline: 1 }],
    ]);
  });

  it('stash, worktree, submodule, ignore, hooks', async () => {
    const { session, services: s, specs } = await setup();
    await s.stash.push(session);
    await s.stash.push(session, { message: 'm', paths: ['a.txt'], includeUntracked: true });
    await s.stash.apply(session, 1);
    await s.stash.pop(session, 0, { reinstateIndex: true });
    await s.stash.drop(session, [0, 1]);
    await s.stash.applyPaths(session, 0, ['/repo/a.txt'], { staged: true });
    await s.stash.rename(session, 0, 'n');
    await s.worktree.add(session, { path: '/wt', newBranch: 'b' });
    await s.worktree.remove(session, '/wt', { force: true });
    await s.worktree.lock(session, '/wt');
    await s.worktree.lock(session, '/wt', 'why');
    await s.worktree.unlock(session, '/wt');
    await s.worktree.prune(session);
    await s.submodule.add(session, { url: 'u', path: 'lib', name: 'n', branch: 'b' });
    await s.submodule.init(session);
    await s.submodule.init(session, ['lib']);
    await s.submodule.update(session);
    await s.submodule.update(session, { paths: ['lib'], init: false, recursive: true });
    await s.submodule.remove(session, '/repo/lib');
    await s.ignore.ignore(session, { pattern: '*.log', file: 'exclude' });
    await s.ignore.stopTracking(session, ['a.txt']);
    await s.hooks.setHooksPath(session, '.githooks');
    await s.hooks.setEnabled(session, 'pre-push', true);
    expect(specs.map((x) => [x.type, x.params])).toEqual([
      ['stash.push', { includeUntracked: false, keepIndex: false, staged: false }],
      [
        'stash.push',
        { message: 'm', paths: ['a.txt'], includeUntracked: true, keepIndex: false, staged: false },
      ],
      ['stash.apply', { index: 1, reinstateIndex: false }],
      ['stash.pop', { index: 0, reinstateIndex: true }],
      ['stash.drop', { indices: [0, 1] }],
      ['stash.applyPaths', { index: 0, paths: ['a.txt'], staged: true }],
      ['stash.rename', { index: 0, message: 'n' }],
      ['worktree.add', { path: '/wt', newBranch: 'b', detach: false, force: false }],
      ['worktree.remove', { path: '/wt', force: true, deleteBranch: false }],
      ['worktree.lock', { path: '/wt' }],
      ['worktree.lock', { path: '/wt', reason: 'why' }],
      ['worktree.unlock', { path: '/wt' }],
      ['worktree.prune', {}],
      ['submodule.add', { url: 'u', path: 'lib', name: 'n', branch: 'b' }],
      ['submodule.init', {}],
      ['submodule.init', { paths: ['lib'] }],
      ['submodule.update', { init: true, recursive: false }],
      ['submodule.update', { paths: ['lib'], init: false, recursive: true }],
      ['submodule.remove', { path: 'lib' }],
      ['ignore.add', { pattern: '*.log', file: 'exclude' }],
      ['ignore.stopTracking', { paths: ['a.txt'] }],
      ['hooks.setHooksPath', { path: '.githooks' }],
      ['hooks.setEnabled', { name: 'pre-push', enabled: true }],
    ]);
  });
});

describe('read helpers', () => {
  it('lists stashes, worktrees, submodules and hooks', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .stash({ message: 's', files: { 'a.txt': 'x\n' } })
      .config('core.hooksPath', '.h', 'local')
      .build();
    const { session, services: s, write } = await setup(data);
    expect(expectOk(await s.stash.list(session)).map((x) => x.index)).toEqual([0]);
    write.worktree.expectCall('list').returns(ok([]));
    expect(expectOk(await s.worktree.list(session))).toEqual([]);
    write.submodule.expectCall('list').returns(ok([]));
    expect(expectOk(await s.submodule.list(session))).toEqual([]);
    write.hooks.expectCall('hooksPath').returns(ok('/repo/.h'));
    write.hooks
      .expectCall('list')
      .returns(ok([{ name: 'pre-commit', path: '/repo/.h/pre-commit', enabled: true }]));
    expect(expectOk(await s.hooks.list(session))).toEqual({
      path: '/repo/.h',
      configured: '.h',
      hooks: [{ name: 'pre-commit', path: '/repo/.h/pre-commit', enabled: true }],
    });
  });

  it('answers Unsupported for engines without the write ports', async () => {
    const { session, services: s } = await setup();
    const engine = { ...session.engine };
    delete engine.worktree;
    delete engine.submodule;
    delete engine.hooks;
    const readOnly = { info: session.info, engine };
    expectErr(await s.worktree.list(readOnly), 'Unsupported');
    expectErr(await s.submodule.list(readOnly), 'Unsupported');
    expectErr(await s.hooks.list(readOnly), 'Unsupported');
  });

  it('reads the commit template from the repository, global (~) or none', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .config('commit.template', '~/.gitmessage', 'global')
      .build();
    const { session, services: s, fs } = await setup(data);
    fs.seed({ '/home/me/.gitmessage': '# comment\r\nTitle\r\n\r\n' });
    expect(expectOk(await s.commit.template(session))).toEqual({ text: 'Title', source: 'global' });
    const local = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .config('commit.template', 'tpl/msg.txt', 'local')
      .config('core.commentChar', 'auto')
      .build();
    const second = await setup(local);
    second.fs.seed({ '/repo/tpl/msg.txt': 'Body\n#x\n' });
    expect(expectOk(await second.services.commit.template(second.session))).toEqual({
      text: 'Body',
      source: 'repo',
    });
    const abs = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .config('commit.template', '/etc/tpl')
      .build();
    const third = await setup(abs);
    expectErr(await third.services.commit.template(third.session), 'NotFound');
    expect(third.services.commit.previewTrailers('m', [{ name: 'A', email: 'a@x' }])).toBe(
      'm\n\nCo-authored-by: A <a@x>',
    );
  });

  it('template needs a home directory for ~ and a file system at all', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .config('commit.template', '~/t')
      .build();
    const { session, services } = await setup(data);
    const { CommitService } = await import('./services.js');
    const { executor } = fakeExecutor();
    expect(expectOk(await new CommitService({ executor }).template(session))).toEqual({
      text: '',
      source: 'none',
    });
    const noHome = new CommitService({ executor, fs: new InMemoryFileSystem() });
    expectErr(await noHome.template(session), 'NotFound');
    expect(services.init.templates().gitignore.length).toBeGreaterThan(10);
  });
});

describe('toRepoRelative', () => {
  const posix = { worktree: unsafeRepoPath('/repo') };
  const windows = { worktree: unsafeRepoPath('C:\\Work\\Repo') };

  it('keeps relative paths and relativises absolute ones (POSIX)', () => {
    expect(expectOk(toRepoRelative(posix, 'a/b.txt'))).toBe('a/b.txt');
    expect(expectOk(toRepoRelative(posix, './a b/ü.txt'))).toBe('a b/ü.txt');
    expect(expectOk(toRepoRelative(posix, '/repo/dir/'))).toBe('dir/');
    expect(expectOk(toRepoRelative(posix, 'back\\slash'))).toBe('back\\slash');
    for (const bad of ['/repository/x', '/repo', '/repo/', '/other', '../x', 'a/../../x', '']) {
      expectErr(toRepoRelative(posix, bad), 'InvalidArgument');
    }
    expectErr(toRepoRelative({ worktree: null }, '/x'), 'InvalidArgument');
  });

  it('understands drive letters, backslashes and case on Windows', () => {
    expect(expectOk(toRepoRelative(windows, 'src\\main.ts'))).toBe('src/main.ts');
    expect(expectOk(toRepoRelative(windows, 'c:\\work\\repo\\src\\main.ts'))).toBe('src/main.ts');
    expect(expectOk(toRepoRelative(windows, 'C:/Work/Repo/a b.txt'))).toBe('a b.txt');
    expectErr(toRepoRelative(windows, 'D:\\Work\\Repo\\x'), 'InvalidArgument');
    expectErr(toRepoRelative(windows, 'C:\\Work\\Repository\\x'), 'InvalidArgument');
    expect(expectOk(toRepoRelativeList(windows, ['a\\b', 'C:\\Work\\Repo\\c']))).toEqual([
      'a/b',
      'c',
    ]);
    expect(expectOk(toRepoRelativeList(windows, 'all'))).toBe('all');
    expectErr(toRepoRelativeList(windows, ['ok', '..\\up']), 'InvalidArgument');
  });
});
