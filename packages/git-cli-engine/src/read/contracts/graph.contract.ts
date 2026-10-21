/** Contract of `GraphSourcePort` (columnar revision walks). */
import { expect, it } from 'vitest';

import { oidFromBytes, unsafeRevspec, type Oid } from '@git-averse/domain';
import type { ColumnarBatch, GraphQuery, GraphSourcePort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  collect,
  drainOk,
  errCode,
  unbornScenarios,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const rev = unsafeRevspec;

interface Row {
  readonly oid: Oid;
  readonly parents: readonly Oid[];
  readonly subject: string;
  readonly author: string;
  readonly time: number;
  readonly merge: boolean;
}

/** Rows of batches, checking every documented batch invariant on the way. */
function rowsOf(batches: readonly ColumnarBatch[], oidLen: 20 | 32): Row[] {
  const rows: Row[] = [];
  for (const b of batches) {
    expect(b.oidLen).toBe(oidLen);
    expect(b.count).toBeGreaterThan(0);
    expect(b.oids.length).toBe(b.count * oidLen);
    expect(b.parentOffsets.length).toBe(b.count + 1);
    expect(b.parentOffsets[0]).toBe(0);
    expect(b.parentOids.length).toBe((b.parentOffsets[b.count] ?? 0) * oidLen);
    expect(b.authorTimes.length).toBe(b.count);
    expect(b.authorNames.length).toBe(b.count);
    expect(b.authorEmails.length).toBe(b.count);
    expect(b.subjects.length).toBe(b.count);
    expect(b.isMerge.length).toBe(b.count);
    for (let i = 0; i < b.count; i++) {
      const from = b.parentOffsets[i] ?? 0;
      const to = b.parentOffsets[i + 1] ?? 0;
      const parents: Oid[] = [];
      for (let p = from; p < to; p++) {
        parents.push(unwrapOk(oidFromBytes(b.parentOids.subarray(p * oidLen, (p + 1) * oidLen))));
      }
      rows.push({
        oid: unwrapOk(oidFromBytes(b.oids.subarray(i * oidLen, (i + 1) * oidLen))),
        parents,
        subject: b.subjects[i] ?? '',
        author: `${b.authorNames[i] ?? ''} <${b.authorEmails[i] ?? ''}>`,
        time: b.authorTimes[i] ?? 0,
        merge: b.isMerge[i] === 1,
      });
    }
  }
  return rows;
}

const q = (include: string[], extra: Partial<GraphQuery> = {}): GraphQuery => ({
  include: include.map(rev),
  exclude: [],
  order: 'topo',
  ...extra,
});

export const graphContract = defineContract<GraphSourcePort, ReadSubject<GraphSourcePort>>(
  'GraphSourcePort',
  (make) => {
    it.each(allScenarios)('walks HEAD of %s with consistent batches', async (scenario) => {
      const { port, info } = await make(scenario);
      const oidLen = info.objectFormat === 'sha256' ? 32 : 20;
      const stream = port.stream(info, q(['HEAD']));
      if (unbornScenarios.has(scenario)) {
        const { items, completion } = await collect(stream);
        expect(items).toEqual([]);
        expect(errCode(completion)).toBe('UnknownRevision');
        return;
      }
      const rows = rowsOf(await drainOk(stream), oidLen);
      expect(rows.length).toBeGreaterThan(0);
      // Topological order: a commit comes before every parent that is in the walk.
      const index = new Map(rows.map((r, i) => [r.oid, i]));
      rows.forEach((r, i) => {
        expect(r.merge).toBe(r.parents.length > 1);
        for (const p of r.parents) {
          const at = index.get(p);
          if (at !== undefined) expect(at).toBeGreaterThan(i);
        }
      });
      expect(new Set(rows.map((r) => r.oid)).size).toBe(rows.length);
    });

    it('basic: newest first with parents, author and subject', async () => {
      const s = await make('basic');
      const rows = rowsOf(await drainOk(s.port.stream(s.info, q(['HEAD']))), 20);
      expect(rows.map((r) => r.subject)).toEqual(['c', 'b', 'a']);
      expect(rows.map((r) => r.oid)).toEqual([s.oid('c'), s.oid('b'), s.oid('a')]);
      expect(rows.map((r) => r.parents)).toEqual([[s.oid('b')], [s.oid('a')], []]);
      expect(rows[0]?.author).toBe('Fixture User <fixture@example.com>');
      expect(rows.every((r) => Number.isInteger(r.time) && r.time > 0)).toBe(true);
    });

    it('excludes the ancestors of exclude tips, in both orders', async () => {
      const s = await make('basic');
      for (const order of ['topo', 'date'] as const) {
        const rows = rowsOf(
          await drainOk(
            s.port.stream(s.info, { include: [rev('main')], exclude: [rev('feature')], order }),
          ),
          20,
        );
        expect(rows.map((r) => r.subject)).toEqual(['c']);
      }
    });

    it('limit and skip page through the walk', async () => {
      const s = await make('basic');
      const page = async (limit: number, skip?: number): Promise<string[]> =>
        rowsOf(
          await drainOk(
            s.port.stream(s.info, q(['HEAD'], skip === undefined ? { limit } : { limit, skip })),
          ),
          20,
        ).map((r) => r.subject);
      expect(await page(2)).toEqual(['c', 'b']);
      expect(await page(1, 1)).toEqual(['b']);
      expect(await page(5, 2)).toEqual(['a']);
      expect(await page(0)).toEqual([]);
    });

    it('an empty include walks nothing', async () => {
      const s = await make('basic');
      expect(await drainOk(s.port.stream(s.info, q([])))).toEqual([]);
    });

    it('octopus: four parents in a merge row; first-parent keeps one', async () => {
      const s = await make('octopus');
      const all = rowsOf(await drainOk(s.port.stream(s.info, q(['HEAD']))), 20);
      expect(all).toHaveLength(6);
      const merge = all[0];
      expect(merge?.oid).toBe(s.oid('octopus'));
      expect(merge?.parents).toEqual([s.oid('m'), s.oid('b1'), s.oid('b2'), s.oid('b3')]);
      expect(merge?.merge).toBe(true);
      const first = rowsOf(
        await drainOk(s.port.stream(s.info, q(['HEAD'], { firstParent: true }))),
        20,
      );
      expect(first.map((r) => r.oid)).toEqual([s.oid('octopus'), s.oid('m'), s.oid('a')]);
      expect(first[0]?.parents).toEqual([s.oid('m')]);
      expect(first[0]?.merge).toBe(true);
    });

    it('orphan: two roots when both branches are walked', async () => {
      const s = await make('orphan');
      const rows = rowsOf(
        await drainOk(s.port.stream(s.info, q(['main', 'orphan-branch'], { order: 'date' }))),
        20,
      );
      expect(new Set(rows.map((r) => r.oid))).toEqual(new Set([s.oid('a'), s.oid('o1')]));
      expect(rows.every((r) => r.parents.length === 0)).toBe(true);
    });

    it('sha256 repositories use 32-byte object ids', async () => {
      const s = await make('sha256');
      const rows = rowsOf(await drainOk(s.port.stream(s.info, q(['HEAD']))), 32);
      expect(rows.map((r) => r.oid)).toEqual([s.oid('b'), s.oid('a')]);
    });

    it('shallow: the walk stops at the shallow boundary', async () => {
      const s = await make('shallow');
      const rows = rowsOf(await drainOk(s.port.stream(s.info, q(['HEAD']))), 20);
      expect(rows.map((r) => r.subject)).toEqual(['s5', 's4']);
    });

    it('paths limit the walk, also with spaces and non-ASCII names', async () => {
      const basic = await make('basic');
      const readme = rowsOf(
        await drainOk(
          basic.port.stream(basic.info, q(['HEAD'], { paths: [{ path: 'README.md' }] })),
        ),
        20,
      );
      expect(readme.map((r) => r.subject)).toEqual(['b', 'a']);
      const unicode = await make('unicode-paths');
      const cafe = rowsOf(
        await drainOk(
          unicode.port.stream(unicode.info, q(['HEAD'], { paths: [{ path: 'café.txt' }] })),
        ),
        20,
      );
      expect(cafe.map((r) => r.subject)).toEqual(['b', 'a']);
      const glob = rowsOf(
        await drainOk(
          unicode.port.stream(unicode.info, q(['HEAD'], { paths: [{ path: '[glob]{set}.txt' }] })),
        ),
        20,
      );
      expect(glob.map((r) => r.subject)).toEqual(['a']);
    });

    it('authors and dates filter the walk', async () => {
      const s = await make('basic');
      const all = rowsOf(await drainOk(s.port.stream(s.info, q(['HEAD']))), 20);
      const nobody = await drainOk(s.port.stream(s.info, q(['HEAD'], { authors: ['^Nobody'] })));
      expect(nobody).toEqual([]);
      const fixture = rowsOf(
        await drainOk(s.port.stream(s.info, q(['HEAD'], { authors: ['^Fixture User'] }))),
        20,
      );
      expect(fixture).toHaveLength(3);
      const b = all[1];
      if (b === undefined) throw new Error('missing commit b');
      const since = rowsOf(
        await drainOk(s.port.stream(s.info, q(['HEAD'], { since: b.time }))),
        20,
      );
      expect(since.map((r) => r.subject)).toEqual(['c', 'b']);
      const until = rowsOf(
        await drainOk(s.port.stream(s.info, q(['HEAD'], { until: b.time }))),
        20,
      );
      expect(until.map((r) => r.subject)).toEqual(['b', 'a']);
    });

    it('an unknown tip completes with UnknownRevision', async () => {
      const s = await make('basic');
      const { items, completion } = await collect(s.port.stream(s.info, q(['no-such-ref'])));
      expect(items).toEqual([]);
      expect(errCode(completion)).toBe('UnknownRevision');
    });

    it('invalid limits are InvalidArgument', async () => {
      const s = await make('basic');
      const { completion } = await collect(s.port.stream(s.info, q(['HEAD'], { limit: -1 })));
      expect(errCode(completion)).toBe('InvalidArgument');
    });

    it('cancellation: an aborted signal or cancel() completes with Cancelled', async () => {
      const s = await make('basic');
      const aborted = await collect(
        s.port.stream(s.info, q(['HEAD']), { signal: abortedSignal() }),
      );
      expect(errCode(aborted.completion)).toBe('Cancelled');
      const stream = s.port.stream(s.info, q(['HEAD']));
      stream.cancel();
      expect(errCode(await stream.completion)).toBe('Cancelled');
    });
  },
);
