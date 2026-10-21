/**
 * Internal helpers of the rewrite module: history ordering and range reads, side names, ref
 * bookkeeping with compare-and-swap and rollback, port lookup, names and path conversion.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { CommitSummary } from '@git-averse/domain';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import { rangeCommits, rootsOf, topoOldestFirst } from './internal/history.js';
import { applyRefChanges, refChanges, storedOid, storedRef } from './internal/refs.js';
import { refNamer, sideNames } from './internal/sides.js';
import {
  branchRef,
  conflictSummary,
  shortRef,
  tagRef,
  toRepoRelative,
  toRepoRelativeList,
} from './internal/support.js';

import { enginePortsSource, rewritePortsOf } from './index.js';

const summary = (oid: string, parents: string[] = []): CommitSummary =>
  ({
    oid,
    parents,
    subject: oid,
    author: { name: 'a', email: 'e', time: 0, tz: '+0000' },
  }) as never;

describe('history', () => {
  it('orders parents before children, keeping git order among ready commits', () => {
    const newestFirst = [
      summary('d', ['c', 'x']),
      summary('c', ['b']),
      summary('x', ['a']),
      summary('b', ['a']),
    ];
    expect(topoOldestFirst(newestFirst).map((c) => c.oid)).toEqual(['b', 'x', 'c', 'd']);
    expect(rootsOf(newestFirst)).toEqual(['x', 'b']);
    expect(topoOldestFirst([])).toEqual([]);
  });

  it('takes the oldest ready commit first: same order as a sorted ready list (property)', () => {
    /** The plain reference: a ready list re-sorted by position after every change. */
    const reference = (newestFirst: readonly CommitSummary[]): string[] => {
      const pos = new Map<string, number>(newestFirst.map((c, i) => [c.oid, i]));
      const left = new Map<string, number>(
        newestFirst.map((c) => [c.oid, new Set(c.parents.filter((p) => pos.has(p))).size]),
      );
      const out: string[] = [];
      const ready: string[] = newestFirst.filter((c) => left.get(c.oid) === 0).map((c) => c.oid);
      while (ready.length > 0) {
        ready.sort((a, b) => (pos.get(b) ?? 0) - (pos.get(a) ?? 0));
        const oid = ready.shift() ?? '';
        out.push(oid);
        for (const c of newestFirst) {
          if (!c.parents.some((p) => p === oid)) continue;
          const n = (left.get(c.oid) ?? 0) - 1;
          left.set(c.oid, n);
          if (n === 0) ready.push(c.oid);
        }
      }
      return out;
    };
    const dag = fc
      .array(fc.array(fc.nat(), { maxLength: 3 }), { minLength: 1, maxLength: 40 })
      .map((picks) =>
        picks
          .map((pp, i) =>
            summary(`c${String(i)}`, [
              ...new Set(pp.filter((p) => p < i).map((p) => `c${String(p)}`)),
            ]),
          )
          .reverse(),
      );
    fc.assert(
      fc.property(dag, (newestFirst) => {
        expect(topoOldestFirst(newestFirst).map((c) => c.oid)).toEqual(reference(newestFirst));
      }),
    );
  });

  it('orders a wide history (20 000 siblings of one root) quickly', () => {
    const n = 20_000;
    const newestFirst = [
      ...Array.from({ length: n }, (_, i) => summary(`s${String(n - 1 - i)}`, ['root'])),
      summary('root', []),
    ];
    const t0 = performance.now();
    const out = topoOldestFirst(newestFirst).map((c) => c.oid);
    expect(performance.now() - t0).toBeLessThan(2_000);
    expect(out.slice(0, 3)).toEqual(['root', 's0', 's1']);
    expect(out).toHaveLength(n + 1);
  });

  it('topological order holds for any DAG (property)', () => {
    const dag = fc
      .integer({ min: 1, max: 30 })
      .chain((n) =>
        fc.tuple(
          fc.constant(n),
          fc.array(fc.array(fc.nat(), { maxLength: 3 }), { minLength: n, maxLength: n }),
        ),
      )
      .map(([n, parentPicks]) => {
        const commits: CommitSummary[] = [];
        for (let i = 0; i < n; i++) {
          const parents = [
            ...new Set((parentPicks[i] ?? []).filter((p) => p < i).map((p) => `c${String(p)}`)),
          ];
          commits.push(summary(`c${String(i)}`, parents));
        }
        return commits.reverse();
      });
    fc.assert(
      fc.property(dag, (newestFirst) => {
        const out = topoOldestFirst(newestFirst);
        expect(out).toHaveLength(newestFirst.length);
        const pos = new Map(out.map((c, i) => [c.oid, i]));
        for (const c of out)
          for (const p of c.parents) expect(pos.get(p) ?? -1).toBeLessThan(pos.get(c.oid) ?? 0);
      }),
    );
  });

  it('reads a range, reporting a cut and cancellation', async () => {
    const r = new FakeRepo();
    r.commit('a');
    r.commit('b', ['a']);
    r.commit('c', ['b']);
    r.moveHead(r.oid('c'));
    const e = r.engine();
    const all = expectOk(await rangeCommits(e.log, r.info, 'HEAD' as never, 10));
    expect(all.commits.map((c) => c.oid)).toEqual([r.oid('a'), r.oid('b'), r.oid('c')]);
    expect(all.truncated).toBe(false);
    const cut = expectOk(await rangeCommits(e.log, r.info, 'HEAD' as never, 2));
    expect(cut.truncated).toBe(true);
    expect(cut.commits).toHaveLength(2);
    const exact = expectOk(await rangeCommits(e.log, r.info, `${r.oid('a')}..HEAD` as never, 2));
    expect(exact.truncated).toBe(false);
    const c = new AbortController();
    c.abort();
    expectErr(
      await rangeCommits(e.log, r.info, 'HEAD' as never, 10, { signal: c.signal }),
      'Cancelled',
    );
    expectErr(await rangeCommits(e.log, r.info, 'nope' as never, 10), 'UnknownRevision');
  });
});

describe('side names', () => {
  it('names commits after local, then remote branches, then tags, else short ids', () => {
    const A = 'a'.repeat(40);
    const B = 'b'.repeat(40);
    const T = 'c'.repeat(40);
    const name = refNamer([
      { name: brand.ref('refs/tags/v1'), oid: brand.oid(T), peeled: brand.oid(B) },
      { name: brand.ref('refs/remotes/origin/main'), oid: brand.oid(A) },
      { name: brand.ref('refs/remotes/origin/HEAD'), oid: brand.oid(A) },
      { name: brand.ref('refs/heads/main'), oid: brand.oid(A) },
      { name: brand.ref('refs/heads/aaa'), oid: brand.oid(A) },
      { name: brand.ref('refs/notes/x'), oid: brand.oid(T) },
    ]);
    expect(name(brand.oid(A))).toBe('aaa');
    expect(name(brand.oid(B))).toBe('v1');
    expect(name(brand.oid(T))).toBe('ccccccc');
  });

  it('labels each operation (rebase inverts ours and theirs)', () => {
    const A = brand.oid('a'.repeat(40));
    const named = (oid: string) => `<${oid.slice(0, 2)}>`;
    const onMain = { kind: 'branch' as const, ref: brand.ref('refs/heads/main'), oid: A };
    expect(sideNames({ kind: 'merge', heads: [A] }, onMain, named)).toEqual({
      ours: 'main',
      theirs: '<aa>',
    });
    expect(sideNames({ kind: 'merge', heads: [] }, onMain, named)).toEqual({
      ours: 'main',
      theirs: '',
    });
    expect(
      sideNames(
        { kind: 'rebase', interactive: false, onto: A, headName: brand.ref('refs/heads/topic') },
        { kind: 'detached', oid: A },
        named,
      ),
    ).toEqual({ ours: '<aa>', theirs: 'topic' });
    expect(
      sideNames({ kind: 'rebase', interactive: false }, { kind: 'detached', oid: A }, named),
    ).toEqual({
      ours: '<aa>',
      theirs: '',
    });
    expect(sideNames({ kind: 'cherryPick', head: A }, onMain, named)).toEqual({
      ours: 'main',
      theirs: '<aa>',
    });
    expect(sideNames({ kind: 'revert', head: A }, onMain, named)).toEqual({
      ours: 'main',
      theirs: 'revert of aaaaaaa',
    });
    expect(sideNames({ kind: 'bisect' }, { kind: 'unborn' }, named)).toEqual({
      ours: 'HEAD',
      theirs: '',
    });
    expect(sideNames({ kind: 'none' }, onMain, named)).toEqual({ ours: 'main', theirs: '' });
  });
});

describe('ref bookkeeping', () => {
  it('lists created, moved and deleted refs in name order', () => {
    expect(
      refChanges(
        new Map([
          ['refs/heads/b', '1'],
          ['refs/heads/a', '1'],
          ['refs/tags/t', '1'],
        ]),
        new Map([
          ['refs/heads/a', '2'],
          ['refs/heads/c', '3'],
          ['refs/tags/t', '1'],
        ]),
      ),
    ).toEqual([
      { ref: 'refs/heads/a', before: '1', after: '2' },
      { ref: 'refs/heads/b', before: '1', after: null },
      { ref: 'refs/heads/c', before: null, after: '3' },
    ]);
  });

  function three(): FakeRepo {
    const r = new FakeRepo();
    r.commit('a');
    r.commit('b', ['a']);
    r.refs.set('refs/heads/x', r.oid('b'));
    r.refs.set('refs/heads/y', r.oid('b'));
    return r;
  }

  it('applies changes both ways with compare-and-swap', async () => {
    const r = three();
    const ctx = r.ctx();
    const changes = [
      { ref: 'refs/heads/x', before: r.oid('a'), after: r.oid('b') },
      { ref: 'refs/heads/new', before: null, after: r.oid('a') },
      { ref: 'refs/heads/gone', before: r.oid('a'), after: null },
    ];
    r.refs.set('refs/heads/new', r.oid('a'));
    expectOk(await applyRefChanges(ctx, changes, 'undo', 'test'));
    expect(r.refs.get('refs/heads/x')).toBe(r.oid('a'));
    expect(r.refs.has('refs/heads/new')).toBe(false);
    expect(r.refs.get('refs/heads/gone')).toBe(r.oid('a'));
    expectOk(await applyRefChanges(ctx, changes, 'redo', 'test'));
    expect(r.refs.get('refs/heads/x')).toBe(r.oid('b'));
    expect(r.refs.get('refs/heads/new')).toBe(r.oid('a'));
    expect(r.refs.has('refs/heads/gone')).toBe(false);
    expectOk(await applyRefChanges(ctx, [], 'redo', 'test'));
    expectOk(
      await applyRefChanges(
        ctx,
        [{ ref: 'refs/heads/none', before: null, after: null }],
        'undo',
        't',
      ),
    );
  });

  it('changes nothing on a mismatch, and rolls back what it moved on a failure', async () => {
    const r = three();
    const ctx = r.ctx();
    const changes = [
      { ref: 'refs/heads/x', before: r.oid('a'), after: r.oid('b') },
      { ref: 'refs/heads/y', before: r.oid('a'), after: r.oid('b') },
    ];
    r.refs.set('refs/heads/y', r.oid('a'));
    expectErr(await applyRefChanges(ctx, changes, 'undo', 't'), 'UndoConflict');
    expect(r.refs.get('refs/heads/x')).toBe(r.oid('b'));
    r.refs.set('refs/heads/y', r.oid('b'));
    r.calls.length = 0;
    r.failNext('update-ref', fakeError('Io'));
    // The first update fails: nothing moved.
    expectErr(await applyRefChanges(ctx, changes, 'undo', 't'), 'Io');
    expect(r.refs.get('refs/heads/x')).toBe(r.oid('b'));
    // The second fails: the first is moved back.
    const engine = ctx.engine as unknown as {
      refUpdate: { update: (...a: unknown[]) => Promise<unknown> };
    };
    const real = engine.refUpdate.update;
    let n = 0;
    engine.refUpdate.update = (...a: unknown[]) => {
      n++;
      if (n === 2) return Promise.resolve({ ok: false, error: fakeError('PreconditionFailed') });
      if (n === 3) return Promise.resolve({ ok: false, error: fakeError('Io') });
      return real(...a);
    };
    expectErr(await applyRefChanges(ctx, changes, 'undo', 't'), 'UndoConflict');
    expect(r.refs.get('refs/heads/x')).toBe(r.oid('a'));
    expect(r.logger.records.some((x) => x.msg === 'ref rollback failed')).toBe(true);
    r.failNext('refs.list', fakeError('Io'));
    expectErr(await applyRefChanges(ctx, changes, 'undo', 't'), 'Io');
  });

  it('refuses malformed stored names and ids', async () => {
    const r = three();
    const ctx = r.ctx();
    expectErr(
      await applyRefChanges(
        ctx,
        [{ ref: 'refs/heads/x', before: 'zz', after: r.oid('b') }],
        'undo',
        't',
      ),
      'InvalidArgument',
    );
    r.refs.set('bad name', r.oid('a'));
    expectErr(
      await applyRefChanges(
        ctx,
        [{ ref: 'bad name', before: null, after: r.oid('a') }],
        'undo',
        't',
      ),
    );
    expectErr(await storedOid(null, 'x'), 'PreconditionFailed');
    expectErr(await storedOid('zz', 'x'), 'PreconditionFailed');
    expect(expectOk(await storedOid('a'.repeat(40), 'x'))).toBe('a'.repeat(40));
    expect(storedRef('refs/heads/x')).toBe('refs/heads/x');
    expect(storedRef('a..b')).toBeUndefined();
  });
});

describe('ports and names', () => {
  it('finds rewrite ports given, by function, or on the engine', () => {
    const r = new FakeRepo();
    r.commit('a');
    const ports = fakePorts();
    const session = r.session();
    expect(expectOk(rewritePortsOf(session, ports))).toBe(ports);
    expect(expectOk(rewritePortsOf(session, () => ports))).toBe(ports);
    expectErr(
      rewritePortsOf(session, () => undefined),
      'Unsupported',
    );
    expectErr(rewritePortsOf(session, undefined), 'Unsupported');
    expectErr(rewritePortsOf(session, { ...ports, merge: undefined } as never), 'Unsupported');
    expect(enginePortsSource(session)).toBeUndefined();
    const withPorts = r.session({ engine: { ...r.engine(), ...ports } });
    expect(enginePortsSource(withPorts)).toBeDefined();
    expect(expectOk(rewritePortsOf(withPorts, undefined)).merge).toBe(ports.merge);
  });

  it('completes and shortens ref names, refusing option-like ones', () => {
    expect(expectOk(branchRef('x'))).toBe('refs/heads/x');
    expect(expectOk(branchRef('refs/heads/y'))).toBe('refs/heads/y');
    expectErr(branchRef('-x'), 'InvalidArgument');
    expectErr(branchRef('refs/tags/v'), 'InvalidArgument');
    expect(expectOk(tagRef('v1'))).toBe('refs/tags/v1');
    expectErr(tagRef('refs/heads/x'), 'InvalidArgument');
    expectErr(tagRef('-v'), 'InvalidArgument');
    expect(shortRef('refs/remotes/origin/x')).toBe('origin/x');
    expect(shortRef('refs/notes/x')).toBe('refs/notes/x');
    expect(
      conflictSummary({ path: 'p' as never, pathLossy: false, kind: 'bothAdded', type: 'symlink' }),
    ).toEqual({ path: 'p', kind: 'bothAdded', type: 'symlink' });
  });

  it('converts native and Windows paths to repository-relative ones', () => {
    const posix = { worktree: '/repo' as never };
    expect(expectOk(toRepoRelative(posix, '/repo/a/b.txt'))).toBe('a/b.txt');
    expect(expectOk(toRepoRelative(posix, './a.txt'))).toBe('a.txt');
    expectErr(toRepoRelative(posix, '/repository/a'), 'InvalidArgument');
    expectErr(toRepoRelative(posix, '/repo'), 'InvalidArgument');
    expectErr(toRepoRelative(posix, '../a'), 'InvalidArgument');
    expectErr(toRepoRelative({ worktree: null }, '/repo/a'), 'InvalidArgument');
    const win = { worktree: 'C:\\Work\\Repo' as never };
    expect(expectOk(toRepoRelative(win, 'c:\\work\\repo\\src\\a.ts'))).toBe('src/a.ts');
    expect(expectOk(toRepoRelative(win, 'src\\b.ts'))).toBe('src/b.ts');
    expectErr(toRepoRelative(win, 'D:\\other\\a'), 'InvalidArgument');
    expect(expectOk(toRepoRelativeList(posix, ['/repo/a', 'b']))).toEqual(['a', 'b']);
    expectErr(toRepoRelativeList(posix, ['a', '/x']), 'InvalidArgument');
  });
});
