/**
 * The undo building blocks: stash list rewriting (minimal drops, bottom-up stores, failure
 * report), worktree restoration (which files come from the backup, the index or are deleted),
 * backup checks and HEAD compare-and-swap.
 */
import { afterEach, describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoPath,
  type StashRef,
  type StatusEntry,
} from '@git-averse/domain';
import { AppError, err, ok } from '@git-averse/kernel';
import type { RefsPort, StatusPort } from '@git-averse/ports';

import type { RepoSnapshot } from '../commands/index.js';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { done, unitContext, type UnitContext } from './__fixtures__/unit.js';
import {
  checkBackup,
  expectHead,
  expectRef,
  expectSnapshotHead,
  moveHeadCommit,
  restoreIndex,
  restoreWorktree,
  rewriteStashList,
} from './internal/undo.js';

const contexts: UnitContext[] = [];
afterEach(async () => {
  for (const c of contexts.splice(0)) await c.dispose();
});

const o = (c: string) => unsafeOid(c.repeat(40));
const entry = (index: number, c: string): StashRef => ({
  index,
  oid: o(c),
  baseOid: o('0'),
  indexOid: o('0'),
  message: `m${c}`,
  time: 0,
});

function snap(over: Partial<RepoSnapshot> = {}): RepoSnapshot {
  return {
    id: 's',
    worktree: unsafeRepoPath('/repo'),
    head: { kind: 'branch', ref: unsafeRefName('refs/heads/main'), oid: o('b') },
    refs: o('c'),
    refsMode: 'list',
    indexCaptured: false,
    backupPaths: [],
    at: 0,
    commit: o('d'),
    warnings: [],
    ...over,
  };
}

async function withStashes(list: readonly StashRef[]) {
  const c = await unitContext();
  contexts.push(c);
  const refs: RefsPort = { ...c.ctx.engine.refs, stashes: () => Promise.resolve(ok(list)) };
  // The test context's engine is a plain object built for this test.
  Object.assign(c.ctx.engine, { refs });
  return c;
}

describe('rewriteStashList', () => {
  it('drops only above the common tail and stores the missing entries bottom-up', async () => {
    const c = await withStashes([entry(0, '3'), entry(1, '2'), entry(2, '1')]);
    c.write.stash.expectCall('drop').returns(done).persist();
    c.write.stash.expectCall('store').returns(done).persist();
    expectOk(
      await rewriteStashList(c.ctx, [
        { oid: o('3'), message: 'm3' },
        { oid: o('9'), message: 'm9' },
        { oid: o('2'), message: 'm2' },
        { oid: o('1'), message: 'm1' },
      ]),
    );
    expect(c.write.stash.callsTo('drop').map((x) => x[1])).toEqual([0]);
    expect(c.write.stash.callsTo('store').map((x) => [x[1], x[2]])).toEqual([
      [o('9'), 'm9'],
      [o('3'), 'm3'],
    ]);
  });

  it('treats an entry with the same commit but another message as different (rename undo)', async () => {
    const c = await withStashes([entry(0, '3'), entry(1, '2'), entry(2, '1')]);
    c.write.stash.expectCall('drop').returns(done).persist();
    c.write.stash.expectCall('store').returns(done).persist();
    expectOk(
      await rewriteStashList(c.ctx, [
        { oid: o('3'), message: 'm3' },
        { oid: o('2'), message: 'renamed' },
        { oid: o('1'), message: 'm1' },
      ]),
    );
    expect(c.write.stash.callsTo('drop').map((x) => x[1])).toEqual([0, 0]);
    expect(c.write.stash.callsTo('store').map((x) => [x[1], x[2]])).toEqual([
      [o('2'), 'renamed'],
      [o('3'), 'm3'],
    ]);
  });

  it('does nothing when the list already matches', async () => {
    const c = await withStashes([entry(0, '1')]);
    expectOk(await rewriteStashList(c.ctx, [{ oid: o('1'), message: 'm1' }]));
    expect(c.write.stash.calls).toEqual([]);
  });

  it('reports the entries still to store when a store fails', async () => {
    const c = await withStashes([]);
    c.write.stash.expectCall('store').returns(done);
    c.write.stash
      .expectCall('store')
      .returns(err(AppError.create({ code: 'GitFailed', message: { key: 'k', fallback: 'f' } })));
    const e = expectErr(
      await rewriteStashList(c.ctx, [
        { oid: o('1'), message: 'a' },
        { oid: o('2'), message: 'b' },
        { oid: o('3'), message: 'c' },
      ]),
      'Io',
    );
    expect(e.details['missing']).toEqual([o('1'), o('2')]);
  });

  it('propagates a failing drop and a malformed object id', async () => {
    const c = await withStashes([entry(0, '1')]);
    c.write.stash
      .expectCall('drop')
      .returns(err(AppError.create({ code: 'NotFound', message: { key: 'k', fallback: 'f' } })));
    expectErr(await rewriteStashList(c.ctx, []), 'NotFound');
    const d = await withStashes([]);
    expectErr(
      await rewriteStashList(d.ctx, [{ oid: 'not-an-oid', message: 'x' }]),
      'InvalidArgument',
    );
  });
});

describe('restoreWorktree', () => {
  const st = (
    path: string,
    index: StatusEntry['index'],
    worktree: StatusEntry['worktree'],
    extra: Partial<StatusEntry> = {},
  ): StatusEntry => ({
    path: path as never,
    index,
    worktree,
    modes: { head: '100644', index: '100644', worktree: '100644' },
    pathLossy: false,
    ...extra,
  });

  async function withStatus(entries: readonly StatusEntry[]) {
    const status: StatusPort = {
      status: () =>
        Promise.resolve(
          ok({
            head: { kind: 'unborn' },
            entries,
            operation: { kind: 'none' },
            untrackedMode: 'all',
            truncated: false,
          }),
        ),
    };
    const c = await unitContext(undefined, { read: { status } });
    contexts.push(c);
    return c;
  }

  it('restores backed-up files from the backup, others from the index, and deletes new untracked files', async () => {
    const c = await withStatus([
      st('backed.txt', '.', 'M'),
      st('changed.txt', '.', 'M'),
      st('deleted.txt', '.', 'D'),
      st('new.txt', '?', '?'),
      st('sub', '.', 'M', { modes: { head: '160000', index: '160000', worktree: '160000' } }),
      st('conflicted.txt', 'U', 'U', { conflict: 'bothModified' }),
    ]);
    c.write.workingTree.expectCall('discard').returns(done);
    c.write.workingTree.expectCall('clean').returns(ok([]));
    c.write.workingTree.expectCall('restore').returns(done);
    expectOk(
      await restoreWorktree(
        c.ctx,
        snap({ backup: o('e'), backupPaths: ['backed.txt', 'gone.txt'] }),
        [{ path: '.' }],
      ),
    );
    expect(c.write.workingTree.callsTo('discard')[0]?.slice(1, 3)).toEqual([
      [{ path: 'changed.txt' }, { path: 'deleted.txt' }],
      { staged: false, worktree: true },
    ]);
    expect(c.write.workingTree.callsTo('clean')[0]?.[1]).toEqual([{ path: 'new.txt' }]);
    expect(c.write.workingTree.callsTo('restore')[0]?.slice(1, 4)).toEqual([
      o('e'),
      [{ path: 'backed.txt' }, { path: 'gone.txt' }],
      { staged: false, worktree: true },
    ]);
  });

  it('does nothing for a clean scope, an empty scope or a bare repository', async () => {
    const c = await withStatus([]);
    expectOk(await restoreWorktree(c.ctx, snap(), [{ path: '.' }]));
    expectOk(await restoreWorktree(c.ctx, snap(), []));
    expect(c.write.workingTree.calls).toEqual([]);
  });

  it('propagates port failures', async () => {
    const fail = err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } }));
    const c = await withStatus([st('a', '.', 'M'), st('n', '?', '?')]);
    c.write.workingTree.expectCall('discard').returns(fail);
    expectErr(await restoreWorktree(c.ctx, snap(), [{ path: '.' }]), 'Io');
    c.write.workingTree.expectCall('discard').returns(done);
    c.write.workingTree.expectCall('clean').returns(fail);
    expectErr(await restoreWorktree(c.ctx, snap(), [{ path: '.' }]), 'Io');
    c.write.workingTree.expectCall('discard').returns(done);
    c.write.workingTree.expectCall('clean').returns(ok([]));
    c.write.workingTree.expectCall('restore').returns(fail);
    expectErr(
      await restoreWorktree(c.ctx, snap({ backup: o('e'), backupPaths: ['x'] }), [{ path: '.' }]),
      'Io',
    );
  });
});

describe('checks', () => {
  it('checkBackup refuses snapshots whose backup was skipped', async () => {
    expectOk(await checkBackup(snap()));
    expectErr(
      await checkBackup(
        snap({ warnings: [{ code: 'undo.backupTooLarge', message: { key: 'k', fallback: 'f' } }] }),
      ),
      'PreconditionFailed',
    );
  });

  it('expectHead / expectSnapshotHead / expectRef compare-and-swap against the scenario', async () => {
    const c = await unitContext();
    contexts.push(c);
    const head = expectOk(await c.ctx.engine.discovery.head(c.ctx.session.info));
    expectOk(await expectHead(c.ctx, { ref: head.ref, oid: head.oid ?? '' }));
    expectErr(await expectHead(c.ctx, { oid: head.oid ?? '' }), 'UndoConflict');
    expectErr(await expectHead(c.ctx, { ref: head.ref, oid: o('0') }), 'UndoConflict');
    expectOk(await expectSnapshotHead(c.ctx, snap({ head })));
    expectErr(
      await expectSnapshotHead(
        c.ctx,
        snap({ head: { kind: 'detached', oid: head.oid ?? o('0') } }),
      ),
      'UndoConflict',
    );
    expectOk(await expectRef(c.ctx, 'refs/heads/nope', null));
    expectErr(await expectRef(c.ctx, 'refs/heads/main', null), 'UndoConflict');
    expectErr(await expectRef(c.ctx, 'bad name', null), 'InvalidArgument');
  });

  it('moveHeadCommit updates the branch (or HEAD) with compare-and-swap', async () => {
    const c = await unitContext();
    contexts.push(c);
    c.write.refUpdate.expectCall('update').returns(done);
    c.write.refUpdate
      .expectCall('update')
      .returns(
        err(AppError.create({ code: 'PreconditionFailed', message: { key: 'k', fallback: 'f' } })),
      );
    expectOk(
      await moveHeadCommit(
        c.ctx,
        { kind: 'branch', ref: unsafeRefName('refs/heads/main') },
        o('1'),
        o('2'),
        'r',
      ),
    );
    expectErr(
      await moveHeadCommit(c.ctx, { kind: 'detached', oid: o('1') }, o('1'), o('2'), 'r'),
      'UndoConflict',
    );
    expect(c.write.refUpdate.callsTo('update').map((x) => [x[1], x[2], x[3]])).toEqual([
      ['refs/heads/main', o('2'), o('1')],
      ['HEAD', o('2'), o('1')],
    ]);
  });

  it('restoreIndex reads the captured tree only', async () => {
    const c = await unitContext();
    contexts.push(c);
    expectOk(await restoreIndex(c.ctx, snap()));
    c.write.refUpdate.expectCall('readTree').returns(done);
    expectOk(await restoreIndex(c.ctx, snap({ indexCaptured: true, indexTree: o('7') })));
    expect(c.write.refUpdate.callsTo('readTree')[0]?.slice(1, 3)).toEqual([
      o('7'),
      { reset: true },
    ]);
  });
});
