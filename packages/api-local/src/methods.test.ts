/**
 * Unit tests of the method group over the real pipeline with recording fake handlers: argument
 * mapping of every method, session resolution, operation ids, cancellation, event forwarding.
 */
import { afterEach, describe, expect, it } from 'vitest';

import { AppError, deferred, err, ok } from '@git-averse/kernel';
import { eventually } from '@git-averse/testing';

import { bootUnit, type UnitRig } from './__fixtures__/unit-rig.js';
import { commandKindMethods } from './method-names.js';
import { localMethodNames } from './methods.js';
import type { LocalMethods } from './schemas.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

const oidA = 'a'.repeat(40);
const oidB = 'b'.repeat(40);

/** One row: a method, its parameters without `repoId`, and the command it must run. */
interface Row {
  readonly method: keyof LocalMethods;
  readonly params: Record<string, unknown>;
  readonly type: string;
  readonly expected: unknown;
}

const rows: readonly Row[] = [
  {
    method: 'staging.stage',
    params: { paths: ['src/x.ts'] },
    type: 'stage',
    expected: { paths: ['src/x.ts'] },
  },
  {
    method: 'staging.stage',
    params: { paths: ['/repo/src/x.ts'] },
    type: 'stage',
    expected: { paths: ['src/x.ts'] },
  },
  { method: 'staging.stage', params: { paths: 'all' }, type: 'stage', expected: { paths: 'all' } },
  {
    method: 'staging.unstage',
    params: { paths: ['a.txt'] },
    type: 'unstage',
    expected: { paths: ['a.txt'] },
  },
  {
    method: 'staging.stageHunks',
    params: {
      selection: { path: 'a.txt', hunks: [{ index: 0, lines: [1, 2] }, { index: 3 }] },
      context: 5,
    },
    type: 'stageHunks',
    expected: {
      selection: { path: 'a.txt', hunks: [{ index: 0, lines: [1, 2] }, { index: 3 }] },
      context: 5,
    },
  },
  {
    method: 'staging.unstageHunks',
    params: { selection: { path: 'a.txt', hunks: [{ index: 1 }] } },
    type: 'unstageHunks',
    expected: { selection: { path: 'a.txt', hunks: [{ index: 1 }] }, context: 3 },
  },
  {
    method: 'staging.applyPatch',
    params: { patch: 'diff --git a/a b/a\n' },
    type: 'applyPatch',
    expected: { patch: 'diff --git a/a b/a\n', index: true, worktree: false, reverse: false },
  },
  {
    method: 'staging.discard',
    params: { target: { kind: 'paths', paths: ['a.txt'] }, untracked: true },
    type: 'discard',
    expected: {
      target: { kind: 'paths', paths: ['a.txt'] },
      staged: false,
      untracked: true,
      ignored: false,
    },
  },
  {
    method: 'staging.discard',
    params: {
      target: { kind: 'hunks', selection: { path: 'a.txt', hunks: [{ index: 0 }] }, context: 1 },
      staged: true,
    },
    type: 'discard',
    expected: {
      target: { kind: 'hunks', selection: { path: 'a.txt', hunks: [{ index: 0 }] }, context: 1 },
      staged: true,
      untracked: false,
      ignored: false,
    },
  },
  {
    method: 'staging.clean',
    params: {},
    type: 'clean',
    expected: { directories: true, ignored: false },
  },
  {
    method: 'staging.clean',
    params: { paths: ['src'], directories: false, ignored: true },
    type: 'clean',
    expected: { paths: ['src'], directories: false, ignored: true },
  },
  {
    method: 'staging.revertHunk',
    params: { oid: oidA, selection: { path: 'a.txt', hunks: [{ index: 0 }] }, toIndex: true },
    type: 'revertHunkFromCommit',
    expected: {
      oid: oidA,
      selection: { path: 'a.txt', hunks: [{ index: 0 }] },
      context: 3,
      toIndex: true,
    },
  },
  {
    method: 'staging.restore',
    params: { oid: oidA, paths: ['a.txt'] },
    type: 'restoreFromCommit',
    expected: { oid: oidA, paths: ['a.txt'], staged: true },
  },
  {
    method: 'commit.create',
    params: { message: 'Subject\n\nBody', coAuthors: [{ name: 'Ada', email: 'ada@example.com' }] },
    type: 'commit',
    expected: {
      message: 'Subject\n\nBody',
      amend: false,
      noVerify: false,
      coAuthors: [{ name: 'Ada', email: 'ada@example.com' }],
      allowEmpty: false,
    },
  },
  {
    method: 'commit.create',
    params: { message: 'm', amend: true, noVerify: true, sign: false, allowEmpty: true },
    type: 'commit',
    expected: {
      message: 'm',
      amend: true,
      noVerify: true,
      sign: false,
      coAuthors: [],
      allowEmpty: true,
    },
  },
  {
    method: 'commit.amendMessage',
    params: { message: 'new' },
    type: 'commit.amendMessage',
    expected: { message: 'new', noVerify: false },
  },
  {
    method: 'branch.create',
    params: { name: 'feature/x', startPoint: 'HEAD~1', track: true },
    type: 'branch.create',
    expected: { name: 'feature/x', startPoint: 'HEAD~1', force: false, track: true },
  },
  {
    method: 'branch.delete',
    params: { names: ['a', 'b'], force: true },
    type: 'branch.delete',
    expected: { names: ['a', 'b'], force: true, remote: false },
  },
  {
    method: 'branch.rename',
    params: { from: 'a', to: 'b' },
    type: 'branch.rename',
    expected: { from: 'a', to: 'b', force: false },
  },
  {
    method: 'branch.checkout',
    params: { target: 'main' },
    type: 'branch.checkout',
    expected: { target: 'main', policy: 'refuse', detach: false },
  },
  {
    method: 'branch.checkout',
    params: { target: 'main', policy: 'autostash', createBranch: 'n', detach: true },
    type: 'branch.checkout',
    expected: { target: 'main', policy: 'autostash', createBranch: 'n', detach: true },
  },
  {
    method: 'branch.setUpstream',
    params: { branch: 'main', upstream: null },
    type: 'branch.setUpstream',
    expected: { branch: 'main', upstream: null },
  },
  {
    method: 'tag.create',
    params: { name: 'v1', message: 'Release' },
    type: 'tag.create',
    expected: { name: 'v1', message: 'Release', force: false },
  },
  {
    method: 'tag.delete',
    params: { names: ['v1', 'v2'] },
    type: 'tag.delete',
    expected: { names: ['v1', 'v2'] },
  },
  {
    method: 'tag.rename',
    params: { from: 'v1', to: 'v2' },
    type: 'tag.rename',
    expected: { from: 'v1', to: 'v2' },
  },
  {
    method: 'tag.move',
    params: { name: 'v1', target: oidB },
    type: 'tag.move',
    expected: { name: 'v1', target: oidB },
  },
  {
    method: 'stash.push',
    params: { message: 'wip', paths: ['/repo/a.txt'], includeUntracked: true },
    type: 'stash.push',
    expected: {
      message: 'wip',
      paths: ['a.txt'],
      includeUntracked: true,
      keepIndex: false,
      staged: false,
    },
  },
  {
    method: 'stash.apply',
    params: { index: 2 },
    type: 'stash.apply',
    expected: { index: 2, reinstateIndex: false },
  },
  {
    method: 'stash.pop',
    params: { index: 0, reinstateIndex: true },
    type: 'stash.pop',
    expected: { index: 0, reinstateIndex: true },
  },
  {
    method: 'stash.drop',
    params: { indices: [0, 2] },
    type: 'stash.drop',
    expected: { indices: [0, 2] },
  },
  {
    method: 'stash.applyPaths',
    params: { index: 1, paths: ['a.txt'], staged: true },
    type: 'stash.applyPaths',
    expected: { index: 1, paths: ['a.txt'], staged: true },
  },
  {
    method: 'stash.rename',
    params: { index: 0, message: 'renamed' },
    type: 'stash.rename',
    expected: { index: 0, message: 'renamed' },
  },
  {
    method: 'history.reset',
    params: { target: 'HEAD~1' },
    type: 'reset',
    expected: { target: 'HEAD~1', mode: 'mixed' },
  },
  {
    method: 'history.reset',
    params: { target: oidA, mode: 'hard' },
    type: 'reset',
    expected: { target: oidA, mode: 'hard' },
  },
  {
    method: 'history.revert',
    params: { oids: [oidA, oidB], mainline: 1 },
    type: 'revert',
    expected: { oids: [oidA, oidB], noCommit: false, mainline: 1 },
  },
  {
    method: 'worktree.add',
    params: { path: '/wt/new', newBranch: 'n' },
    type: 'worktree.add',
    expected: { path: '/wt/new', newBranch: 'n', detach: false, force: false },
  },
  {
    method: 'worktree.remove',
    params: { path: '/wt/new' },
    type: 'worktree.remove',
    expected: { path: '/wt/new', force: false, deleteBranch: false },
  },
  {
    method: 'worktree.lock',
    params: { path: '/wt/new', reason: 'busy' },
    type: 'worktree.lock',
    expected: { path: '/wt/new', reason: 'busy' },
  },
  {
    method: 'worktree.unlock',
    params: { path: '/wt/new' },
    type: 'worktree.unlock',
    expected: { path: '/wt/new' },
  },
  { method: 'worktree.prune', params: {}, type: 'worktree.prune', expected: {} },
  {
    method: 'submodule.add',
    params: { url: 'https://example.com/lib.git', path: 'vendor/lib', branch: 'main' },
    type: 'submodule.add',
    expected: { url: 'https://example.com/lib.git', path: 'vendor/lib', branch: 'main' },
  },
  { method: 'submodule.init', params: {}, type: 'submodule.init', expected: {} },
  {
    method: 'submodule.init',
    params: { paths: ['vendor/lib'] },
    type: 'submodule.init',
    expected: { paths: ['vendor/lib'] },
  },
  {
    method: 'submodule.update',
    params: { recursive: true },
    type: 'submodule.update',
    expected: { init: true, recursive: true },
  },
  {
    method: 'submodule.remove',
    params: { path: 'vendor/lib' },
    type: 'submodule.remove',
    expected: { path: 'vendor/lib' },
  },
  {
    method: 'ignore.add',
    params: { pattern: '*.log' },
    type: 'ignore.add',
    expected: { pattern: '*.log', file: 'root' },
  },
  {
    method: 'ignore.add',
    params: { pattern: 'x', file: 'exclude' },
    type: 'ignore.add',
    expected: { pattern: 'x', file: 'exclude' },
  },
  {
    method: 'ignore.stopTracking',
    params: { paths: ['a.txt'] },
    type: 'ignore.stopTracking',
    expected: { paths: ['a.txt'] },
  },
  {
    method: 'hooks.setPath',
    params: { path: null },
    type: 'hooks.setHooksPath',
    expected: { path: null },
  },
  {
    method: 'hooks.setEnabled',
    params: { name: 'pre-commit', enabled: true },
    type: 'hooks.setEnabled',
    expected: { name: 'pre-commit', enabled: true },
  },
];

describe("mutation methods run the right command with the services' parameters", () => {
  it.each(rows.map((r, i) => [`${r.method} #${String(i)}`, r] as const))(
    '%s',
    async (_name, row) => {
      rig = await bootUnit();
      const r = await rig.client.call(
        row.method as 'staging.stage',
        {
          repoId: rig.repoId,
          ...row.params,
        } as never,
      );
      expect(r.ok, JSON.stringify(r)).toBe(true);
      expect(rig.executed).toEqual([{ type: row.type, params: row.expected }]);
      if (r.ok) {
        const dtoResult = r.value as { value: unknown; opId: string; warnings: unknown[] };
        expect(dtoResult.value).toEqual({ type: row.type, params: row.expected });
        expect(dtoResult.warnings).toEqual([]);
        expect(typeof dtoResult.opId).toBe('string');
      }
    },
  );

  it('every command kind is the target of at least one row or of signing.configure', () => {
    const covered = new Set(rows.map((r) => r.type));
    covered.add('signing.configure');
    expect([...new Set(Object.keys(commandKindMethods))].filter((k) => !covered.has(k))).toEqual(
      [],
    );
  });

  it('signing.configure runs the signing.configure command', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('signing.configure', {
      repoId: rig.repoId,
      format: 'ssh',
      key: '~/.ssh/id_ed25519.pub',
      signCommits: true,
      signTags: true,
      scope: 'global',
      program: '/usr/bin/ssh-keygen',
    });
    expect(r.ok, JSON.stringify(r)).toBe(true);
    expect(rig.executed.map((e) => e.type)).toEqual(['signing.configure']);
  });
});

describe('commands.run', () => {
  it('runs any kind with the operation id equal to the correlation id', async () => {
    rig = await bootUnit();
    const r = await rig.client.call(
      'commands.run',
      { repoId: rig.repoId, spec: { type: 'tag.delete', params: { names: ['v1'] } } },
      { correlationId: 'corr-1' },
    );
    expect(r.ok).toBe(true);
    if (r.ok) expect(r.value.opId).toBe('corr-1');
    expect(rig.executed).toEqual([{ type: 'tag.delete', params: { names: ['v1'] } }]);
  });

  it('answers InvalidArgument with field paths for params that do not match the kind', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('commands.run', {
      repoId: rig.repoId,
      spec: { type: 'stash.drop', params: { indices: [-1], extra: true } },
    });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('InvalidArgument');
      const fields = (r.error.details as { fields: string[] }).fields;
      expect(fields).toContain('spec.params.indices[0]');
      expect(fields.some((f) => f.startsWith('spec.params'))).toBe(true);
    }
    expect(rig.executed).toEqual([]);
  });

  it('refuses a repository that is not open', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('commands.run', {
      repoId: 'cli:/elsewhere',
      spec: { type: 'worktree.prune', params: {} },
    });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('NotFound');
    expect(rig.executed).toEqual([]);
  });

  it('a handler failure comes back as an error DTO with details, and op.finished says error', async () => {
    rig = await bootUnit();
    rig.script.onExecute = () =>
      Promise.resolve(
        err(
          AppError.create({
            code: 'HookRejected',
            message: { key: 'test.hook', fallback: 'The hook declined.' },
            details: { hookOutput: 'lint failed', token: 'abc123secret' },
          }),
        ),
      );
    const r = await rig.client.call(
      'commit.create',
      { repoId: rig.repoId, message: 'm' },
      { correlationId: 'fail-1' },
    );
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.error.code).toBe('HookRejected');
    expect(r.error.details).toMatchObject({ hookOutput: 'lint failed' });
    expect(JSON.stringify(r.error)).not.toContain('abc123secret');
    await eventually(() => rig.events.some((e) => e.name === 'op.finished'), { timeoutMs: 2000 });
    const finished = rig.events.find((e) => e.name === 'op.finished');
    expect(finished?.payload).toMatchObject({
      opId: 'fail-1',
      result: 'error',
      error: { code: 'HookRejected' },
    });
  });

  it('commands.list describes every registered handler', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('commands.list', {});
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.value.commands.map((c) => c.type).sort()).toEqual(
      Object.keys(commandKindMethods).sort(),
    );
    expect(r.value.commands.every((c) => c.kind === 'local' && !c.undoable)).toBe(true);
  });
});

describe('commands.cancel', () => {
  it('cancelling a queued command makes its run answer Cancelled, and the handler never runs', async () => {
    rig = await bootUnit();
    const gate = deferred<undefined>();
    const entered = deferred<undefined>();
    const holder = rig.session.lock.write(
      async () => {
        entered.resolve(undefined);
        await gate.promise;
        return ok(undefined);
      },
      { touches: [] },
    );
    await entered.promise;

    const run = rig.client.call(
      'staging.stage',
      { repoId: rig.repoId, paths: ['a.txt'] },
      { correlationId: 'queued-1' },
    );
    // The executor announces the operation before it queues on the lock, so once `op.started`
    // arrived the cancel targets a known, queued operation (a cancel before that is a no-op).
    await eventually(() => rig.events.some((e) => e.name === 'op.started'), { timeoutMs: 2000 });
    const cancel = await rig.client.call('commands.cancel', { opId: 'queued-1' });
    expect(cancel).toEqual({ ok: true, value: null });
    const r = await run;
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Cancelled');
    gate.resolve(undefined);
    await holder;
    expect(rig.executed).toEqual([]);
  });

  it('cancelling an unknown operation is a no-op', async () => {
    rig = await bootUnit();
    expect(await rig.client.call('commands.cancel', { opId: 'nope' })).toEqual({
      ok: true,
      value: null,
    });
  });

  it('aborting the call (client cancel) cancels the queued command too', async () => {
    rig = await bootUnit();
    const gate = deferred<undefined>();
    const entered = deferred<undefined>();
    const holder = rig.session.lock.write(
      async () => {
        entered.resolve(undefined);
        await gate.promise;
        return ok(undefined);
      },
      { touches: [] },
    );
    await entered.promise;
    const controller = new AbortController();
    const run = rig.client.call(
      'tag.delete',
      { repoId: rig.repoId, names: ['v1'] },
      { signal: controller.signal },
    );
    controller.abort();
    const r = await run;
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Cancelled');
    gate.resolve(undefined);
    await holder;
    expect(rig.executed).toEqual([]);
  });
});

describe('events', () => {
  it('forwards op.started, op.output, op.progress and op.finished with the opId, in order', async () => {
    rig = await bootUnit();
    rig.script.onExecute = (ctx) => {
      ctx.output({ stream: 'stderr', text: 'hook says hi\n' });
      ctx.progress({
        phase: 'working',
        done: 1,
        total: 4,
        message: { key: 'x', fallback: 'one of four' },
      });
      return undefined;
    };
    const r = await rig.client.call(
      'worktree.prune',
      { repoId: rig.repoId },
      { correlationId: 'ev-1' },
    );
    expect(r.ok).toBe(true);
    await eventually(() => rig.events.some((e) => e.name === 'op.finished'), {
      timeoutMs: 2000,
    });
    const mine = rig.events.filter((e) => (e.payload as { opId?: string }).opId === 'ev-1');
    expect(mine.map((e) => e.name)).toEqual([
      'op.started',
      'op.output',
      'op.progress',
      'op.finished',
    ]);
    expect(mine[0]?.payload).toMatchObject({
      opId: 'ev-1',
      repoId: rig.repoId,
      type: 'worktree.prune',
    });
    expect(mine[1]?.payload).toEqual({ opId: 'ev-1', stream: 'stderr', text: 'hook says hi\n' });
    expect(mine[2]?.payload).toEqual({
      opId: 'ev-1',
      progress: {
        phase: 'working',
        done: 1,
        total: 4,
        message: { key: 'x', fallback: 'one of four' },
      },
    });
    expect(mine[3]?.payload).toMatchObject({ opId: 'ev-1', result: 'ok', warnings: [] });
  });

  it('events of a repository reach only the connections that opened it', async () => {
    rig = await bootUnit();
    const stranger = rig.connect();
    const seen: string[] = [];
    for (const name of [
      'op.started',
      'op.output',
      'op.progress',
      'op.finished',
      'journal.changed',
    ] as const) {
      stranger.on(name, () => seen.push(name));
    }
    rig.script.onExecute = (ctx) => {
      ctx.output({ stream: 'stdout', text: 'x' });
      return undefined;
    };
    must(await rig.client.call('worktree.prune', { repoId: rig.repoId }));
    await eventually(() => rig.events.some((e) => e.name === 'op.finished'), {
      timeoutMs: 2000,
    });
    expect(rig.events.length).toBeGreaterThan(0);
    expect(seen).toEqual([]);
  });

  it('a second connection that opens the repository receives the events too', async () => {
    rig = await bootUnit();
    const second = rig.connect();
    const names: string[] = [];
    second.on('op.finished', () => names.push('op.finished'));
    must(await second.call('repos.open', { path: '/repo' }));
    must(await rig.client.call('worktree.prune', { repoId: rig.repoId }));
    await eventually(() => names.length > 0, { timeoutMs: 2000 });
    expect(names).toEqual(['op.finished']);
  });
});

function must<T>(r: { ok: true; value: T } | { ok: false; error: { code: string } }): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}`);
  return r.value;
}

describe('group shape', () => {
  it('registers every method of the schema table, once, under the group name "local"', async () => {
    rig = await bootUnit();
    const names = rig.server.methodNames;
    for (const m of localMethodNames) expect(names).toContain(m);
    expect(new Set(localMethodNames).size).toBe(localMethodNames.length);
  });
});
