/**
 * Handlers against scripted write ports over an in-memory scenario: argument mapping to the
 * ports, result values, precondition and failure paths, and the compare-and-swap refusals of the
 * custom undo/redo steps.
 */
import { afterEach, describe, expect, it } from 'vitest';

import { unsafeOid, unsafeRefName, unsafeRepoPath, type Ref } from '@git-averse/domain';
import { AppError, err, ok } from '@git-averse/kernel';
import { InMemoryFileSystem, scenarioBuilder } from '@git-averse/testing';

import type { RepoSnapshot } from '../commands/index.js';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { done, unitContext, type UnitContext } from './__fixtures__/unit.js';
import type { LocalHandler } from './handlers/handler.js';
import { localHandlers } from './handlers/index.js';
import type { LocalCommandKind } from './types.js';

const fs = new InMemoryFileSystem();
const handlers = new Map(localHandlers({ fs }).map((h) => [h.type, h]));
const h = <K extends LocalCommandKind>(k: K): LocalHandler<K> => {
  const x = handlers.get(k);
  if (x === undefined) throw new Error(k);
  return x as unknown as LocalHandler<K>;
};

const contexts: UnitContext[] = [];
afterEach(async () => {
  for (const c of contexts.splice(0)) await c.dispose();
});

async function context(...args: Parameters<typeof unitContext>): Promise<UnitContext> {
  const c = await unitContext(...args);
  contexts.push(c);
  return c;
}

const failure = (code: AppError['code']) =>
  err(AppError.create({ code, message: { key: `test.${code}`, fallback: code } }));

const ref = (name: string, oid: string, extra: Partial<Ref> = {}): Ref => ({
  name: unsafeRefName(name),
  oid: unsafeOid(oid),
  objectType: 'commit',
  isHead: false,
  ...extra,
});

function snapshot(over: Partial<RepoSnapshot> = {}): RepoSnapshot {
  return {
    id: 'snap',
    worktree: unsafeRepoPath('/repo'),
    head: { kind: 'branch', ref: unsafeRefName('refs/heads/main'), oid: unsafeOid('b'.repeat(40)) },
    refs: unsafeOid('c'.repeat(40)),
    refsMode: 'list',
    indexCaptured: false,
    backupPaths: [],
    at: 0,
    commit: unsafeOid('d'.repeat(40)),
    warnings: [],
    ...over,
  };
}

async function run<K extends LocalCommandKind>(c: UnitContext, kind: K, params: unknown) {
  const handler = h(kind);
  const p = handler.schema.parse(params);
  const pre = await handler.preconditions(c.ctx, p);
  if (!pre.ok) return { pre, exec: undefined };
  return { pre, exec: await handler.execute(c.ctx, p) };
}

describe('commit', () => {
  it('maps message (with co-author trailers) and flags to CommitPort.commit', async () => {
    const c = await context();
    const oid = unsafeOid('e'.repeat(40));
    c.write.commit.expectCall('commit').returns(ok(oid));
    const { exec } = await run(c, 'commit', {
      message: 'Subject',
      noVerify: true,
      sign: false,
      allowEmpty: true,
      coAuthors: [{ name: 'Ada', email: 'ada@example.com' }],
    });
    expect(expectOk(exec ?? failure('Internal'))).toBe(oid);
    expect(c.write.commit.callsTo('commit')[0]?.[1]).toEqual({
      message: 'Subject\n\nCo-authored-by: Ada <ada@example.com>',
      amend: false,
      noVerify: true,
      allowEmpty: true,
      sign: false,
    });
  });

  it('forwards hook output of a rejection as op output', async () => {
    const c = await context();
    c.write.commit.expectCall('commit').returns(
      err(
        AppError.create({
          code: 'HookRejected',
          message: { key: 'k', fallback: 'f' },
          details: { hookOutput: 'nope\n' },
        }),
      ),
    );
    const { exec } = await run(c, 'commit', { message: 'x' });
    expectErr(exec ?? ok(undefined), 'HookRejected');
    expect(c.outputs).toEqual([{ stream: 'stderr', text: 'nope\n' }]);
  });

  it('warns when amending a commit reachable from a remote-tracking branch', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .remoteBranch('origin', 'main')
      .build();
    const c = await context(data);
    const pre = expectOk(
      await h('commit').preconditions(
        c.ctx,
        h('commit').schema.parse({ message: 'x', amend: true }),
      ),
    );
    expect(pre.map((w) => w.code)).toEqual(['commit.amendPublished']);
    const reword = expectOk(
      await h('commit.amendMessage').preconditions(c.ctx, { message: 'x', noVerify: false }),
    );
    expect(reword).toHaveLength(1);
  });

  it('a failing published check does not block the amend', async () => {
    const c = await context(undefined, {
      read: {},
    });
    const session = c.ctx.session;
    const original = session.engine.log.containingRefs.bind(session.engine.log);
    session.engine.log.containingRefs = () => Promise.resolve(failure('GitFailed'));
    const pre = expectOk(
      await h('commit').preconditions(
        c.ctx,
        h('commit').schema.parse({ message: 'x', amend: true }),
      ),
    );
    expect(pre).toEqual([]);
    session.engine.log.containingRefs = () => Promise.resolve(failure('Cancelled'));
    expectErr(
      await h('commit').preconditions(
        c.ctx,
        h('commit').schema.parse({ message: 'x', amend: true }),
      ),
      'Cancelled',
    );
    session.engine.log.containingRefs = original;
  });

  it('amend needs a commit to amend', async () => {
    const c = await context(scenarioBuilder({ path: '/repo' }).build());
    expectErr(
      await h('commit').preconditions(
        c.ctx,
        h('commit').schema.parse({ message: 'x', amend: true }),
      ),
      'PreconditionFailed',
    );
  });

  it('rewords by swapping the index around the amend and restoring it afterwards', async () => {
    const c = await context();
    const saved = unsafeOid('1'.repeat(40));
    c.write.refUpdate.expectCall('writeTree').returns(ok(saved));
    c.write.refUpdate.expectCall('readTree').returns(done).times(2);
    c.write.refUpdate.expectCall('updateIndexRefresh').returns(done);
    c.write.commit.expectCall('commit').returns(failure('HookRejected'));
    const exec = await h('commit.amendMessage').execute(c.ctx, {
      message: 'Better',
      noVerify: true,
    });
    expectErr(exec, 'HookRejected');
    const reads = c.write.refUpdate.callsTo('readTree');
    expect(reads[1]?.[1]).toBe(saved);
    expect(c.write.commit.callsTo('commit')[0]?.[1]).toEqual({
      message: 'Better',
      amend: true,
      noVerify: true,
      allowEmpty: true,
    });
  });

  it('rewording refuses an unmerged index', async () => {
    const c = await context();
    c.write.refUpdate.expectCall('writeTree').returns(failure('Conflict'));
    expectErr(
      await h('commit.amendMessage').execute(c.ctx, { message: 'x', noVerify: false }),
      'PreconditionFailed',
    );
  });
});

describe('staging', () => {
  it('maps huge path lists without dropping entries', async () => {
    const c = await context();
    const paths = Array.from(
      { length: 20_000 },
      (_, i) => `dir ${String(i % 7)}/file ${String(i)}.txt`,
    );
    c.write.workingTree.expectCall('stage').returns(done);
    const parsed = h('stage').schema.parse({ paths });
    expectOk(await h('stage').execute(c.ctx, parsed));
    expect(c.write.workingTree.callsTo('stage')[0]?.[1]).toHaveLength(20_000);
  });

  it('maps stage/unstage selections', async () => {
    const c = await context();
    c.write.workingTree.expectCall('stage').returns(done);
    c.write.workingTree.expectCall('unstage').returns(done);
    expectOk(await h('stage').execute(c.ctx, { paths: ['a.txt'] }));
    expectOk(await h('unstage').execute(c.ctx, { paths: 'all' }));
    expect(c.write.workingTree.callsTo('stage')[0]?.[1]).toEqual([{ path: 'a.txt' }]);
    expect(c.write.workingTree.callsTo('unstage')[0]?.[1]).toBe('all');
  });

  it('builds the hunk patch from the worktree diff and applies it to the index', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'one\ntwo\nthree\n' } })
      .worktree({ 'a.txt': 'one\nTWO\nthree\n' })
      .build();
    const c = await context(data);
    c.write.workingTree.expectCall('applyPatch').returns(done);
    expectOk(
      await h('stageHunks').execute(c.ctx, {
        selection: { path: 'a.txt', hunks: [{ index: 0 }] },
        context: 3,
      }),
    );
    const [, patch, options] = c.write.workingTree.callsTo('applyPatch')[0] ?? [];
    expect(patch).toContain('+TWO');
    expect(options).toEqual({ index: true, worktree: false, reverse: false });
  });

  it('reports a stale selection when the file has no change', async () => {
    const c = await context();
    expectErr(
      await h('stageHunks').execute(c.ctx, {
        selection: { path: 'a.txt', hunks: [{ index: 0 }] },
        context: 3,
      }),
      'PreconditionFailed',
    );
    const missing = await h('unstageHunks').execute(c.ctx, {
      selection: { path: 'nope.txt', hunks: [{ index: 0 }] },
      context: 3,
    });
    expect(missing.ok).toBe(false);
  });

  it('applyPatch undo/redo check the patch first and report a conflict', async () => {
    const c = await context();
    const p = { patch: 'P', index: true, worktree: false, reverse: false };
    c.write.workingTree
      .expectCall('applyPatch', (_r, _p, o) => o.check === true)
      .returns(failure('Conflict'));
    expectErr(
      await (h('applyPatch').undo?.(c.ctx, p, snapshot(), undefined) ?? ok(undefined)),
      'UndoConflict',
    );
    c.write.workingTree
      .expectCall('applyPatch', (_r, _p, o) => o.check === true)
      .returns(failure('Io'));
    expectErr(
      await (h('applyPatch').redo?.(c.ctx, p, snapshot(), undefined) ?? ok(undefined)),
      'Io',
    );
    c.write.workingTree.expectCall('applyPatch').returns(done).times(2);
    expectOk(
      await (h('applyPatch').redo?.(c.ctx, p, snapshot(), undefined) ?? failure('Internal')),
    );
    const calls = c.write.workingTree.callsTo('applyPatch');
    expect(calls.map((x) => x[2])).toEqual([
      { index: true, worktree: false, reverse: true, check: true },
      { index: true, worktree: false, reverse: false, check: true },
      { index: true, worktree: false, reverse: false, check: true },
      { index: true, worktree: false, reverse: false },
    ]);
  });

  it('discard sorts paths into restore, unstage-then-delete and delete', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n', 'b.txt': 'b\n' } })
      .index({ 'new.txt': 'staged new\n', 'b.txt': 'b staged\n' })
      .worktree({ 'a.txt': 'a edited\n', 'u.txt': 'untracked\n' })
      .build();
    const c = await context(data);
    c.write.workingTree.expectCall('unstage').returns(done);
    c.write.workingTree.expectCall('discard').returns(done);
    c.write.workingTree.expectCall('clean').returns(ok([]));
    expectOk(
      await h('discard').execute(
        c.ctx,
        h('discard').schema.parse({
          target: { kind: 'paths', paths: 'all' },
          staged: true,
          untracked: true,
        }),
      ),
    );
    expect(c.write.workingTree.callsTo('unstage')[0]?.[1]).toEqual([{ path: 'new.txt' }]);
    expect(c.write.workingTree.callsTo('discard')[0]?.[1]).toEqual([
      { path: 'a.txt' },
      { path: 'b.txt' },
    ]);
    expect(c.write.workingTree.callsTo('discard')[0]?.[2]).toEqual({
      staged: true,
      worktree: true,
    });
    expect(c.write.workingTree.callsTo('clean')[0]?.[1]).toEqual([
      { path: 'u.txt' },
      { path: 'new.txt' },
    ]);
  });

  it('discard of unchanged paths changes nothing', async () => {
    const c = await context();
    expectOk(
      await h('discard').execute(
        c.ctx,
        h('discard').schema.parse({ target: { kind: 'paths', paths: ['a.txt'] } }),
      ),
    );
    expect(c.write.workingTree.calls).toEqual([]);
  });

  it('clean, restore and stop tracking map their options', async () => {
    const c = await context();
    c.write.workingTree.expectCall('clean').returns(ok([unsafeOid('a'.repeat(40)) as never]));
    c.write.workingTree.expectCall('restore').returns(done);
    c.write.workingTree.expectCall('removeFromIndex').returns(done);
    expectOk(
      await h('clean').execute(c.ctx, { directories: false, ignored: true, paths: ['tmp'] }),
    );
    expect(c.write.workingTree.callsTo('clean')[0]?.slice(1, 3)).toEqual([
      [{ path: 'tmp' }],
      { directories: false, ignored: true },
    ]);
    expectOk(
      await h('restoreFromCommit').execute(c.ctx, {
        oid: 'a'.repeat(40),
        paths: ['x'],
        staged: false,
      }),
    );
    expect(c.write.workingTree.callsTo('restore')[0]?.slice(1, 4)).toEqual([
      'a'.repeat(40),
      [{ path: 'x' }],
      { staged: false, worktree: true },
    ]);
    expectOk(await h('ignore.stopTracking').execute(c.ctx, { paths: ['a.txt'] }));
    expect(c.write.workingTree.callsTo('removeFromIndex')[0]?.[2]).toEqual({ cached: true });
  });

  it('a bare repository has nothing to discard', async () => {
    const c = await context(
      scenarioBuilder({ path: '/repo.git', bare: true })
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .build(),
    );
    expectErr(
      await h('discard').execute(
        c.ctx,
        h('discard').schema.parse({ target: { kind: 'paths', paths: 'all' } }),
      ),
      'PreconditionFailed',
    );
  });
});

describe('branches', () => {
  it('create maps start point, force and track; refuses an existing name', async () => {
    const c = await context();
    c.write.branch.expectCall('create').returns(ok(ref('refs/heads/new', 'a'.repeat(40))));
    const { exec } = await run(c, 'branch.create', {
      name: 'new',
      startPoint: 'feature',
      track: false,
    });
    expect(expectOk(exec ?? failure('Internal'))).toEqual({
      ref: 'refs/heads/new',
      oid: 'a'.repeat(40),
    });
    expect(c.write.branch.callsTo('create')[0]?.[1]).toEqual({
      name: 'refs/heads/new',
      startPoint: 'feature',
      force: false,
      track: false,
    });
    const exists = await run(c, 'branch.create', { name: 'feature' });
    expectErr(exists.pre, 'PreconditionFailed');
  });

  it('create undo/redo refuse when the branch moved', async () => {
    const c = await context();
    const r = { ref: 'refs/heads/feature', oid: 'f'.repeat(40) };
    expectErr(
      await (h('branch.create').undo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('branch.create').redo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('delete checks existence and the checked-out branch', async () => {
    const c = await context();
    expectErr((await run(c, 'branch.delete', { names: ['nope'] })).pre, 'NotFound');
    expectErr((await run(c, 'branch.delete', { names: ['main'] })).pre, 'PreconditionFailed');
    c.write.branch.expectCall('delete').returns(done);
    const { exec } = await run(c, 'branch.delete', { names: ['feature'], force: true });
    expect(expectOk(exec ?? failure('Internal')).deleted.map((d) => d.ref)).toEqual([
      'refs/heads/feature',
    ]);
    expect(c.write.branch.callsTo('delete')[0]?.[1]).toEqual({
      name: 'refs/heads/feature',
      force: true,
    });
  });

  it('remote delete uses compare-and-swap on the remote-tracking ref', async () => {
    const c = await context();
    c.write.refUpdate.expectCall('delete').returns(done);
    const { exec } = await run(c, 'branch.delete', { names: ['origin/main'], remote: true });
    expectOk(exec ?? failure('Internal'));
    const [, name, expected] = c.write.refUpdate.callsTo('delete')[0] ?? [];
    expect(name).toBe('refs/remotes/origin/main');
    expect(expected).toMatch(/^[0-9a-f]{40}$/);
  });

  it('delete undo refuses when a deleted branch reappeared; redo when it moved', async () => {
    const c = await context();
    const r = { deleted: [{ ref: 'refs/heads/feature', oid: '0'.repeat(40) }] };
    expectErr(
      await (h('branch.delete').undo?.(
        c.ctx,
        { names: ['feature'], force: false, remote: false },
        snapshot(),
        r,
      ) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('branch.delete').redo?.(
        c.ctx,
        { names: ['feature'], force: false, remote: false },
        snapshot(),
        r,
      ) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('rename preconditions: same name, missing source, existing target', async () => {
    const c = await context();
    expectErr((await run(c, 'branch.rename', { from: 'main', to: 'main' })).pre, 'InvalidArgument');
    expectErr((await run(c, 'branch.rename', { from: 'nope', to: 'x' })).pre, 'NotFound');
    expectErr(
      (await run(c, 'branch.rename', { from: 'main', to: 'feature' })).pre,
      'PreconditionFailed',
    );
  });

  it('checkout refuses local changes under `refuse` and a taken branch name', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .branch('x')
      .worktree({ 'a.txt': 'dirty\n' })
      .build();
    const c = await context(data);
    expectErr(
      (await run(c, 'branch.checkout', { target: 'x', policy: 'refuse' })).pre,
      'UnstagedChanges',
    );
    expectErr(
      (await run(c, 'branch.checkout', { target: 'x', policy: 'force', createBranch: 'x' })).pre,
      'PreconditionFailed',
    );
    expectErr(
      (await run(c, 'branch.checkout', { target: 'nope', policy: 'force' })).pre,
      'UnknownRevision',
    );
  });

  it('checkout policies map to the port (force flag, detach for commits)', async () => {
    const c = await context();
    const head = { kind: 'detached' as const, oid: unsafeOid('a'.repeat(40)) };
    c.write.branch.expectCall('checkout').returns(ok(head)).times(2);
    const forced = await run(c, 'branch.checkout', { target: 'feature', policy: 'force' });
    expect(expectOk(forced.exec ?? failure('Internal')).head).toEqual({
      kind: 'detached',
      oid: 'a'.repeat(40),
    });
    await run(c, 'branch.checkout', { target: 'v1', policy: 'force' });
    const calls = c.write.branch.callsTo('checkout');
    expect(calls[0]?.[1]).toEqual({ target: 'refs/heads/feature', force: true });
    expect(calls[1]?.[1]).toMatchObject({ detach: true, force: true });
  });

  it('autostash: stash, switch, pop; a failed switch pops back', async () => {
    const c = await context();
    const stashRef = {
      index: 0,
      oid: unsafeOid('5'.repeat(40)),
      baseOid: unsafeOid('a'.repeat(40)),
      indexOid: unsafeOid('b'.repeat(40)),
      message: 'm',
      time: 0,
    };
    c.write.stash.expectCall('push').returns(ok(stashRef)).times(2);
    c.write.branch.expectCall('checkout').returns(failure('WouldOverwrite'));
    c.write.stash.expectCall('pop').returns(done).times(2);
    expectErr(
      (await run(c, 'branch.checkout', { target: 'feature', policy: 'autostash' })).exec ??
        ok(undefined),
      'WouldOverwrite',
    );
    expect(c.write.stash.callsTo('pop')).toHaveLength(1);
    c.write.branch.expectCall('checkout').returns(
      ok({
        kind: 'branch',
        ref: unsafeRefName('refs/heads/feature'),
        oid: unsafeOid('a'.repeat(40)),
      }),
    );
    const okRun = expectOk(
      (await run(c, 'branch.checkout', { target: 'feature', policy: 'autostash' })).exec ??
        failure('Internal'),
    );
    expect(okRun).toEqual({
      head: { kind: 'branch', ref: 'refs/heads/feature', oid: 'a'.repeat(40) },
    });
  });

  it('autostash keeps the stash on a conflicting re-apply (and retries without the index)', async () => {
    const c = await context();
    const stashRef = {
      index: 0,
      oid: unsafeOid('5'.repeat(40)),
      baseOid: unsafeOid('a'.repeat(40)),
      indexOid: unsafeOid('b'.repeat(40)),
      message: 'm',
      time: 0,
    };
    c.write.stash.expectCall('push').returns(ok(stashRef));
    c.write.branch.expectCall('checkout').returns(
      ok({
        kind: 'branch',
        ref: unsafeRefName('refs/heads/feature'),
        oid: unsafeOid('a'.repeat(40)),
      }),
    );
    c.write.stash
      .expectCall('pop', (_r, _i, o) => o.reinstateIndex === true)
      .returns(failure('GitFailed'));
    c.write.stash
      .expectCall('pop', (_r, _i, o) => o.reinstateIndex === false)
      .returns(failure('Conflict'));
    const r = expectOk(
      (await run(c, 'branch.checkout', { target: 'feature', policy: 'autostash' })).exec ??
        failure('Internal'),
    );
    expect(r.stashLeft).toBe('5'.repeat(40));
    expect(c.outputs.map((o) => o.stream)).toEqual(['stderr']);
  });

  it('checkout undo refuses from an unborn branch, with a left stash or a moved HEAD', async () => {
    const c = await context();
    const result = {
      head: { kind: 'branch' as const, ref: 'refs/heads/feature', oid: 'a'.repeat(40) },
    };
    const p = { target: 'feature', policy: 'refuse' as const, detach: false };
    expectErr(
      await (h('branch.checkout').undo?.(
        c.ctx,
        p,
        snapshot({ head: { kind: 'unborn', ref: unsafeRefName('refs/heads/main') } }),
        result,
      ) ?? ok(undefined)),
      'Unsupported',
    );
    expectErr(
      await (h('branch.checkout').undo?.(c.ctx, p, snapshot(), { ...result, stashLeft: 'x' }) ??
        ok(undefined)),
      'PreconditionFailed',
    );
    expectErr(
      await (h('branch.checkout').undo?.(c.ctx, p, snapshot(), result) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('branch.checkout').undo?.(
        c.ctx,
        p,
        snapshot({
          warnings: [{ code: 'undo.backupTooLarge', message: { key: 'k', fallback: 'f' } }],
        }),
        result,
      ) ?? ok(undefined)),
      'PreconditionFailed',
    );
  });

  it('setUpstream: missing branch or upstream; undo refuses a changed upstream', async () => {
    const c = await context();
    expectErr(
      (await run(c, 'branch.setUpstream', { branch: 'nope', upstream: null })).pre,
      'NotFound',
    );
    expectErr(
      (await run(c, 'branch.setUpstream', { branch: 'main', upstream: 'origin/nope' })).pre,
      'NotFound',
    );
    c.write.branch.expectCall('setUpstream').returns(done);
    const r = expectOk(
      (await run(c, 'branch.setUpstream', { branch: 'main', upstream: 'origin/main' })).exec ??
        failure('Internal'),
    );
    expect(r).toEqual({
      branch: 'refs/heads/main',
      previous: null,
      upstream: 'refs/remotes/origin/main',
    });
    expect(c.write.branch.callsTo('setUpstream')[0]?.[1]).toEqual({
      branch: 'refs/heads/main',
      upstream: 'refs/remotes/origin/main',
    });
    expectErr(
      await (h('branch.setUpstream').undo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('branch.setUpstream').redo?.(c.ctx, {} as never, snapshot(), {
        ...r,
        previous: 'refs/remotes/origin/x',
      }) ?? ok(undefined)),
      'UndoConflict',
    );
    // Unchanged upstream: no port call.
    expectOk(
      (await run(c, 'branch.setUpstream', { branch: 'main', upstream: null })).exec ??
        failure('Internal'),
    );
    expect(c.write.branch.callsTo('setUpstream')).toHaveLength(1);
  });
});

describe('tags', () => {
  it('create maps options; refuses an existing name unless forced', async () => {
    const c = await context();
    c.write.tag.expectCall('create').returns(ok(ref('refs/tags/v9', '9'.repeat(40))));
    const r = expectOk(
      (await run(c, 'tag.create', { name: 'v9', target: 'HEAD', message: 'm', sign: true })).exec ??
        failure('Internal'),
    );
    expect(r).toEqual({ ref: 'refs/tags/v9', oid: '9'.repeat(40) });
    expect(c.write.tag.callsTo('create')[0]?.[1]).toEqual({
      name: 'refs/tags/v9',
      target: 'HEAD',
      message: 'm',
      sign: true,
      force: false,
    });
    expectErr((await run(c, 'tag.create', { name: 'v1' })).pre, 'PreconditionFailed');
    expect((await run(c, 'tag.create', { name: 'v1', force: true })).pre.ok).toBe(true);
  });

  it('rename is one command: create under the new name, then delete the old one (CAS)', async () => {
    const c = await context();
    c.write.refUpdate.expectCall('update').returns(done);
    c.write.refUpdate.expectCall('delete').returns(done);
    const r = expectOk(
      (await run(c, 'tag.rename', { from: 'v1', to: 'v1-renamed' })).exec ?? failure('Internal'),
    );
    expect(r.ref).toBe('refs/tags/v1-renamed');
    const [, name, target, expected] = c.write.refUpdate.callsTo('update')[0] ?? [];
    expect([name, expected]).toEqual(['refs/tags/v1-renamed', null]);
    expect(c.write.refUpdate.callsTo('delete')[0]?.slice(1, 3)).toEqual(['refs/tags/v1', target]);
  });

  it('a rename whose delete fails removes the copy again (not journaled, no second tag)', async () => {
    const c = await context();
    c.write.refUpdate.expectCall('update').returns(done);
    c.write.refUpdate.expectCall('delete').returns(failure('Io'));
    c.write.refUpdate.expectCall('delete').returns(done);
    expectErr(
      (await run(c, 'tag.rename', { from: 'v1', to: 'v1-renamed' })).exec ?? failure('Internal'),
      'Io',
    );
    const [, , target] = c.write.refUpdate.callsTo('update')[0] ?? [];
    expect(c.write.refUpdate.callsTo('delete')[1]?.slice(1, 3)).toEqual([
      'refs/tags/v1-renamed',
      target,
    ]);
  });

  it('a bulk delete that fails part-way re-creates the tags it already deleted', async () => {
    const c = await context();
    const tags = expectOk(
      await c.ctx.engine.refs.list(c.ctx.session.info, { patterns: ['refs/tags/'] }),
    );
    const v1 = tags.find((t) => t.name === 'refs/tags/v1');
    if (v1 === undefined) throw new Error('scenario has tag v1');
    c.write.tag.expectCall('delete').returns(done);
    c.write.tag.expectCall('delete').returns(failure('Io'));
    c.write.refUpdate.expectCall('update').returns(done);
    expectErr(
      (await run(c, 'tag.delete', { names: ['v1', 'v2'] })).exec ?? failure('Internal'),
      'Io',
    );
    const [, name, oid, expected] = c.write.refUpdate.callsTo('update')[0] ?? [];
    expect([name, oid, expected]).toEqual(['refs/tags/v1', v1.oid, null]);
  });

  it('renaming an annotated tag re-creates the annotation', async () => {
    const c = await context();
    c.write.tag
      .expectCall('create')
      .returns(ok(ref('refs/tags/v3', '3'.repeat(40), { objectType: 'tag' })));
    c.write.refUpdate.expectCall('delete').returns(done);
    expectOk((await run(c, 'tag.rename', { from: 'v2', to: 'v3' })).exec ?? failure('Internal'));
    expect(c.write.tag.callsTo('create')[0]?.[1]).toMatchObject({
      name: 'refs/tags/v3',
      message: 'Release 2\n\nNotes.',
      force: false,
    });
  });

  it('rename and move preconditions', async () => {
    const c = await context();
    expectErr((await run(c, 'tag.rename', { from: 'v1', to: 'v1' })).pre, 'InvalidArgument');
    expectErr((await run(c, 'tag.rename', { from: 'nope', to: 'x' })).pre, 'NotFound');
    expectErr((await run(c, 'tag.rename', { from: 'v1', to: 'v2' })).pre, 'PreconditionFailed');
    expectErr((await run(c, 'tag.move', { name: 'nope', target: 'HEAD' })).pre, 'NotFound');
    expectErr((await run(c, 'tag.move', { name: 'v1', target: 'nope' })).pre, 'UnknownRevision');
    expectErr((await run(c, 'tag.delete', { names: ['v1', 'nope'] })).pre, 'NotFound');
  });

  it('move points lightweight tags with compare-and-swap and annotated tags with force', async () => {
    const c = await context();
    c.write.refUpdate.expectCall('update').returns(done);
    const light = expectOk(
      (await run(c, 'tag.move', { name: 'v1', target: 'HEAD' })).exec ?? failure('Internal'),
    );
    expect(c.write.refUpdate.callsTo('update')[0]?.[3]).toBe(light.previous);
    c.write.tag
      .expectCall('create')
      .returns(ok(ref('refs/tags/v2', '4'.repeat(40), { objectType: 'tag' })));
    const heavy = expectOk(
      (await run(c, 'tag.move', { name: 'v2', target: 'feature' })).exec ?? failure('Internal'),
    );
    expect(heavy.oid).toBe('4'.repeat(40));
    expect(c.write.tag.callsTo('create')[0]?.[1]).toMatchObject({ force: true });
  });
});

describe('stash', () => {
  it('push maps options and reports an empty push as null', async () => {
    const c = await context();
    c.write.stash.expectCall('push').returns(ok(null));
    const r = expectOk(
      await h('stash.push').execute(
        c.ctx,
        h('stash.push').schema.parse({ message: 'm', paths: ['a.txt'], keepIndex: true }),
      ),
    );
    expect(r).toEqual({ oid: null });
    expect(c.write.stash.callsTo('push')[0]?.[1]).toEqual({
      message: 'm',
      paths: [{ path: 'a.txt' }],
      includeUntracked: false,
      keepIndex: true,
      staged: false,
    });
    expectOk(
      await (h('stash.push').undo?.(c.ctx, {} as never, snapshot(), r) ?? failure('Internal')),
    );
    expectOk(
      await (h('stash.push').redo?.(c.ctx, {} as never, snapshot(), r) ?? failure('Internal')),
    );
  });

  it('push undo refuses when the top entry is not ours; redo when it is already there', async () => {
    const c = await context();
    const p = h('stash.push').schema.parse({});
    expectErr(
      await (h('stash.push').undo?.(c.ctx, p, snapshot(), { oid: '0'.repeat(40) }) ??
        ok(undefined)),
      'UndoConflict',
    );
    const top = expectOk(await c.ctx.engine.refs.stashes(c.ctx.session.info)).find(
      (s) => s.index === 0,
    );
    expectErr(
      await (h('stash.push').redo?.(c.ctx, p, snapshot(), { oid: top?.oid ?? '' }) ??
        ok(undefined)),
      'UndoConflict',
    );
  });

  it('apply/pop/applyPaths/rename check the index; drop rejects unknown indices', async () => {
    const c = await context();
    for (const k of ['stash.apply', 'stash.pop', 'stash.rename'] as const) {
      const params = k === 'stash.rename' ? { index: 9, message: 'x' } : { index: 9 };
      expectErr((await run(c, k, params)).pre, 'NotFound');
    }
    expectErr((await run(c, 'stash.applyPaths', { index: 9, paths: ['a'] })).pre, 'NotFound');
    expectErr((await run(c, 'stash.drop', { indices: [0, 9] })).pre, 'NotFound');
  });

  it('drop removes the highest index first and records the entries in index order', async () => {
    const c = await context();
    c.write.stash.expectCall('drop').returns(done).times(2);
    const r = expectOk(
      (await run(c, 'stash.drop', { indices: [0, 1, 1] })).exec ?? failure('Internal'),
    );
    expect(c.write.stash.callsTo('drop').map((x) => x[1])).toEqual([1, 0]);
    expect(r.dropped.map((d) => d.index)).toEqual([0, 1]);
  });

  it('a failing bulk drop stores back the entries it already dropped', async () => {
    const probe = await context();
    const all = expectOk(await probe.ctx.engine.refs.stashes(probe.ctx.session.info));
    const [top, second] = all;
    if (top === undefined || second === undefined) throw new Error('scenario has two stashes');
    // The listing before the run, then (once stash@{1} is gone) only the top entry.
    let calls = 0;
    const refs = {
      ...probe.ctx.engine.refs,
      stashes: () => Promise.resolve(ok(calls++ < 2 ? all : [top])),
    };
    const c = await context(undefined, { read: { refs } });
    c.write.stash.expectCall('drop').returns(done);
    c.write.stash.expectCall('drop').returns(failure('Io'));
    // The rollback rewrites the list: drop the top entry, store both back bottom-up.
    c.write.stash.expectCall('drop').returns(done);
    c.write.stash.expectCall('store').returns(done).times(2);
    expectErr((await run(c, 'stash.drop', { indices: [0, 1] })).exec ?? failure('Internal'), 'Io');
    expect(c.write.stash.callsTo('drop').map((x) => x[1])).toEqual([1, 0, 0]);
    expect(c.write.stash.callsTo('store').map((x) => [x[1], x[2]])).toEqual([
      [second.oid, second.message],
      [top.oid, top.message],
    ]);
  });

  it('pop undo refuses when the entry is still listed; redo when it is gone', async () => {
    const c = await context();
    const list = expectOk(await c.ctx.engine.refs.stashes(c.ctx.session.info));
    const entry = list[0];
    if (entry === undefined) throw new Error('scenario has stashes');
    const r = { entry: { index: 0, oid: entry.oid, message: entry.message } };
    expectErr(
      await (h('stash.pop').undo?.(c.ctx, { index: 0, reinstateIndex: false }, snapshot(), r) ??
        ok(undefined)),
      'UndoConflict',
    );
    const gone = { entry: { index: 0, oid: '0'.repeat(40), message: 'm' } };
    expectErr(
      await (h('stash.pop').redo?.(c.ctx, { index: 0, reinstateIndex: false }, snapshot(), gone) ??
        ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('stash.drop').undo?.(c.ctx, { indices: [0] }, snapshot(), { dropped: [r.entry] }) ??
        ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('stash.drop').redo?.(c.ctx, { indices: [0] }, snapshot(), {
        dropped: [gone.entry],
      }) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('stash.rename').undo?.(c.ctx, { index: 0, message: 'x' }, snapshot(), {
        previous: r.entry,
        renamed: gone.entry,
      }) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('rename records the previous and the renamed entry', async () => {
    const c = await context();
    const renamed = {
      index: 0,
      oid: unsafeOid('7'.repeat(40)),
      baseOid: unsafeOid('a'.repeat(40)),
      indexOid: unsafeOid('b'.repeat(40)),
      message: 'new',
      time: 0,
    };
    c.write.stash.expectCall('rename').returns(ok(renamed));
    const r = expectOk(
      (await run(c, 'stash.rename', { index: 0, message: 'new' })).exec ?? failure('Internal'),
    );
    expect(r.renamed).toEqual({ index: 0, oid: '7'.repeat(40), message: 'new' });
    expect(r.previous.index).toBe(0);
  });
});

describe('history', () => {
  it('reset resolves the target and maps the mode', async () => {
    const c = await context();
    c.write.reset.expectCall('reset').returns(done);
    const r = expectOk(
      (await run(c, 'reset', { target: 'feature', mode: 'keep' })).exec ?? failure('Internal'),
    );
    expect(c.write.reset.callsTo('reset')[0]?.[1]).toEqual({ target: r.to, mode: 'keep' });
  });

  it('reset warns before dropping a published commit; not for a no-op reset', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .commit('b', { files: { 'a.txt': 'b\n' } })
      .remoteBranch('origin', 'main')
      .build();
    const c = await context(data);
    const back = expectOk(
      await h('reset').preconditions(c.ctx, { target: 'HEAD~1', mode: 'hard' }),
    );
    expect(back.map((w) => w.code)).toEqual(['reset.dropsPublished']);
    expect(
      expectOk(await h('reset').preconditions(c.ctx, { target: 'HEAD', mode: 'hard' })),
    ).toEqual([]);
    expectErr(
      await h('reset').preconditions(c.ctx, { target: 'nope', mode: 'hard' }),
      'UnknownRevision',
    );
  });

  it('reset undo refuses a moved HEAD and a skipped backup', async () => {
    const c = await context();
    const p = { target: 'HEAD~1', mode: 'hard' as const };
    expectErr(
      await (h('reset').undo?.(c.ctx, p, snapshot(), {
        from: 'b'.repeat(40),
        to: '0'.repeat(40),
      }) ?? ok(undefined)),
      'UndoConflict',
    );
    const noBackup = snapshot({
      warnings: [{ code: 'undo.backupUnavailable', message: { key: 'k', fallback: 'f' } }],
    });
    expectErr(
      await (h('reset').undo?.(c.ctx, p, noBackup, { from: 'b'.repeat(40), to: '0'.repeat(40) }) ??
        ok(undefined)),
      'PreconditionFailed',
    );
    expectErr(
      await (h('reset').undo?.(c.ctx, p, snapshot({ head: { kind: 'unborn' } }), {
        from: 'b'.repeat(40),
        to: '0'.repeat(40),
      }) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('revert maps oids and mainline and returns the new HEAD', async () => {
    const c = await context();
    c.write.revert.expectCall('revert').returns(done);
    const r = expectOk(
      await h('revert').execute(c.ctx, { oids: ['a'.repeat(40)], noCommit: false, mainline: 2 }),
    );
    expect(c.write.revert.callsTo('revert')[0]?.[1]).toEqual({
      oids: ['a'.repeat(40)],
      noCommit: false,
      mainline: 2,
    });
    expect(r.head).toMatch(/^[0-9a-f]{40}$/);
    c.write.revert.expectCall('revert').returns(failure('Conflict'));
    expectErr(
      await h('revert').execute(c.ctx, { oids: ['a'.repeat(40)], noCommit: false }),
      'Conflict',
    );
  });

  it('revert redo refuses when HEAD is not where the snapshot left it', async () => {
    const c = await context();
    const snap = snapshot({
      head: {
        kind: 'branch',
        ref: unsafeRefName('refs/heads/main'),
        oid: unsafeOid('0'.repeat(40)),
      },
    });
    expectErr(
      await (h('revert').redo?.(c.ctx, { oids: ['a'.repeat(40)], noCommit: true }, snap, {
        head: 'x',
      }) ?? ok(undefined)),
      'UndoConflict',
    );
  });
});

const wt = (path: string, extra: Record<string, unknown> = {}) => ({
  path: unsafeRepoPath(path),
  head: unsafeOid('a'.repeat(40)),
  isBare: false,
  isDetached: true,
  isMain: path === '/repo',
  ...extra,
});

describe('worktrees', () => {
  it('add maps the options and records the created branch', async () => {
    const c = await context();
    c.write.worktree.expectCall('add').returns(
      ok({
        path: unsafeRepoPath('/wt/new'),
        head: unsafeOid('a'.repeat(40)),
        branch: unsafeRefName('refs/heads/n'),
        isBare: false,
        isDetached: false,
        isMain: false,
      }),
    );
    const r = expectOk(
      await h('worktree.add').execute(
        c.ctx,
        h('worktree.add').schema.parse({ path: '/wt/new', newBranch: 'n', commitish: 'HEAD' }),
      ),
    );
    expect(r).toEqual({
      path: '/wt/new',
      head: 'a'.repeat(40),
      branch: 'refs/heads/n',
      createdBranch: 'refs/heads/n',
    });
    expect(c.write.worktree.callsTo('add')[0]?.[1]).toEqual({
      path: '/wt/new',
      newBranch: 'refs/heads/n',
      commitish: 'HEAD',
      detach: false,
      force: false,
    });
  });

  it('add undo refuses a missing worktree or a moved branch, and a dirty one', async () => {
    const c = await context();
    c.write.worktree
      .expectCall('list')
      .returns(ok([wt('/repo'), wt('/wt/one')]))
      .persist();
    expectErr(
      await (h('worktree.add').undo?.(c.ctx, {} as never, snapshot(), { path: '/wt/none' }) ??
        ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('worktree.add').undo?.(c.ctx, {} as never, snapshot(), {
        path: '/wt/one',
        createdBranch: 'refs/heads/feature',
        head: '0'.repeat(40),
      }) ?? ok(undefined)),
      'UndoConflict',
    );
    c.write.worktree.expectCall('remove').returns(failure('UnstagedChanges'));
    expectErr(
      await (h('worktree.add').undo?.(c.ctx, {} as never, snapshot(), { path: '/wt/one' }) ??
        ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('worktree.add').redo?.(c.ctx, {} as never, snapshot(), {
        path: '/wt/x',
        createdBranch: 'refs/heads/feature',
      }) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('remove refuses the main worktree, unknown paths and locked worktrees without force', async () => {
    const c = await context();
    c.write.worktree
      .expectCall('list')
      .returns(ok([wt('/repo'), wt('/wt/locked', { locked: { reason: 'usb' } })]))
      .persist();
    expectErr((await run(c, 'worktree.remove', { path: '/repo' })).pre, 'PreconditionFailed');
    expectErr((await run(c, 'worktree.remove', { path: '/nope' })).pre, 'NotFound');
    expectErr((await run(c, 'worktree.remove', { path: '/wt/locked' })).pre, 'PreconditionFailed');
    c.write.worktree.expectCall('unlock').returns(done);
    c.write.worktree.expectCall('remove').returns(done);
    const r = expectOk(
      (await run(c, 'worktree.remove', { path: '/wt/locked/', force: true })).exec ??
        failure('Internal'),
    );
    expect(r.locked).toEqual({ reason: 'usb' });
    expectErr(
      await (h('worktree.remove').undo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('lock/unlock preconditions and undo checks', async () => {
    const c = await context();
    c.write.worktree
      .expectCall('list')
      .returns(ok([wt('/repo'), wt('/wt/l', { locked: { reason: 'why' } }), wt('/wt/u')]))
      .persist();
    expectErr((await run(c, 'worktree.lock', { path: '/wt/l' })).pre, 'PreconditionFailed');
    expectErr((await run(c, 'worktree.unlock', { path: '/wt/u' })).pre, 'PreconditionFailed');
    c.write.worktree.expectCall('lock').returns(done);
    const locked = expectOk(
      (await run(c, 'worktree.lock', { path: '/wt/u', reason: 'r' })).exec ?? failure('Internal'),
    );
    expect(locked).toEqual({ path: '/wt/u', wasLocked: false });
    expectErr(
      await (h('worktree.lock').undo?.(c.ctx, {} as never, snapshot(), locked) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('worktree.unlock').redo?.(c.ctx, {} as never, snapshot(), {
        path: '/wt/u',
        wasLocked: true,
      }) ?? ok(undefined)),
      'UndoConflict',
    );
    c.write.worktree.expectCall('unlock').returns(done);
    const unlocked = expectOk(
      (await run(c, 'worktree.unlock', { path: '/wt/l' })).exec ?? failure('Internal'),
    );
    expect(unlocked).toEqual({ path: '/wt/l', wasLocked: true, previousReason: 'why' });
  });

  it('prune is a plain port call', async () => {
    const c = await context();
    c.write.worktree.expectCall('prune').returns(done);
    expectOk(await h('worktree.prune').execute(c.ctx, {}));
  });
});

describe('submodules', () => {
  const sub = {
    name: 'lib',
    path: 'vendor/lib' as never,
    url: 'https://example.invalid/lib.git',
    state: 'initialized' as const,
  };

  it('add maps the options; undo refuses when the submodule is gone', async () => {
    const c = await context();
    c.write.submodule.expectCall('add').returns(ok(sub));
    const r = expectOk(
      await h('submodule.add').execute(
        c.ctx,
        h('submodule.add').schema.parse({
          url: 'u',
          path: 'vendor/lib',
          name: 'lib',
          branch: 'main',
        }),
      ),
    );
    expect(r).toEqual({ name: 'lib', path: 'vendor/lib', url: 'u' });
    expect(c.write.submodule.callsTo('add')[0]?.[1]).toEqual({
      url: 'u',
      path: 'vendor/lib',
      name: 'lib',
      branch: 'main',
    });
    c.write.submodule.expectCall('list').returns(ok([])).persist();
    expectErr(
      await (h('submodule.add').undo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('submodule.remove').redo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr((await run(c, 'submodule.remove', { path: 'vendor/lib' })).pre, 'NotFound');
  });

  it('remove records the configured URL; undo without a URL is unsupported', async () => {
    const c = await context();
    c.write.submodule
      .expectCall('list')
      .returns(ok([{ ...sub, url: 'placeholder' }]))
      .persist();
    c.write.submodule.expectCall('remove').returns(done);
    const r = expectOk(
      (await run(c, 'submodule.remove', { path: 'vendor/lib' })).exec ?? failure('Internal'),
    );
    expect(r.url).toBe('placeholder');
    expectErr(
      await (h('submodule.remove').undo?.(c.ctx, {} as never, snapshot(), {
        name: 'lib',
        path: 'vendor/lib',
      }) ?? ok(undefined)),
      'Unsupported',
    );
    expectErr(
      await (h('submodule.remove').undo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('submodule.add').redo?.(c.ctx, {} as never, snapshot(), r) ?? ok(undefined)),
      'UndoConflict',
    );
  });

  it('init records only submodules that were not initialised; update maps its options', async () => {
    const c = await context();
    c.write.submodule.expectCall('list').returns(
      ok([
        { ...sub, state: 'uninitialized' },
        { ...sub, name: 'b', path: 'b' as never },
      ]),
    );
    c.write.submodule.expectCall('init').returns(done).times(2);
    const r = expectOk(await h('submodule.init').execute(c.ctx, {}));
    expect(r.initialized).toEqual([{ name: 'lib', path: 'vendor/lib' }]);
    expectOk(await (h('submodule.init').redo?.(c.ctx, {}, snapshot(), r) ?? failure('Internal')));
    expectOk(
      await (h('submodule.init').redo?.(c.ctx, {}, snapshot(), { initialized: [] }) ??
        failure('Internal')),
    );
    expect(c.write.submodule.callsTo('init')).toHaveLength(2);
    c.write.submodule.expectCall('update').returns(done);
    expectOk(
      await h('submodule.update').execute(c.ctx, {
        paths: ['vendor/lib/'],
        init: false,
        recursive: true,
      }),
    );
    expect(c.write.submodule.callsTo('update')[0]?.[1]).toEqual({
      paths: ['vendor/lib'],
      init: false,
      recursive: true,
    });
  });
});

describe('hooks', () => {
  it('setEnabled toggles only when the state differs; undo/redo check the current state', async () => {
    const c = await context();
    c.write.hooks
      .expectCall('list')
      .returns(ok([{ name: 'pre-commit', path: '/repo/.git/hooks/pre-commit', enabled: true }]))
      .persist();
    const same = expectOk(
      (await run(c, 'hooks.setEnabled', { name: 'pre-commit', enabled: true })).exec ??
        failure('Internal'),
    );
    expect(same).toEqual({ name: 'pre-commit', wasEnabled: true, enabled: true });
    expectOk(
      await (h('hooks.setEnabled').undo?.(c.ctx, {} as never, snapshot(), same) ??
        failure('Internal')),
    );
    c.write.hooks.expectCall('setEnabled').returns(done);
    const off = expectOk(
      (await run(c, 'hooks.setEnabled', { name: 'pre-commit', enabled: false })).exec ??
        failure('Internal'),
    );
    expect(c.write.hooks.callsTo('setEnabled')[0]?.slice(1)).toEqual([
      'pre-commit',
      false,
      expect.anything(),
    ]);
    expectErr(
      await (h('hooks.setEnabled').undo?.(c.ctx, {} as never, snapshot(), off) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      (await run(c, 'hooks.setEnabled', { name: 'post-commit', enabled: true })).pre,
      'NotFound',
    );
  });

  it('setHooksPath writes the local config; undo refuses when it changed', async () => {
    const data = scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .config('core.hooksPath', '.husky', 'local')
      .build();
    const c = await context(data);
    const r = expectOk(await h('hooks.setHooksPath').execute(c.ctx, { path: '.husky' }));
    expect(r).toEqual({ previous: '.husky', path: '.husky' });
    expectErr(
      await (h('hooks.setHooksPath').undo?.(c.ctx, {} as never, snapshot(), {
        previous: null,
        path: '.githooks',
      }) ?? ok(undefined)),
      'UndoConflict',
    );
    expectErr(
      await (h('hooks.setHooksPath').redo?.(c.ctx, {} as never, snapshot(), {
        previous: null,
        path: '.githooks',
      }) ?? ok(undefined)),
      'UndoConflict',
    );
  });
});

describe('cancellation', () => {
  it('handlers pass the context signal to every port call', async () => {
    const controller = new AbortController();
    const c = await context(undefined, { signal: controller.signal });
    c.write.workingTree.expectCall('stage').returns(done);
    expectOk(await h('stage').execute(c.ctx, { paths: ['a.txt'] }));
    expect(c.write.workingTree.callsTo('stage')[0]?.[2]).toEqual({ signal: controller.signal });
  });

  it('reads answer Cancelled once the signal aborted', async () => {
    const controller = new AbortController();
    controller.abort();
    const c = await context(undefined, { signal: controller.signal });
    expectErr(
      await h('branch.delete').preconditions(
        c.ctx,
        h('branch.delete').schema.parse({ names: ['feature'] }),
      ),
      'Cancelled',
    );
  });
});
