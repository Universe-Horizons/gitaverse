import { describe, expect, it } from 'vitest';

import { CommitGraphStore, unsafeRevspec } from '@git-averse/domain';
import { AppError, createResultStream, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { ColumnarBatch, GraphSourcePort } from '@git-averse/ports';
import { FakeClock } from '@git-averse/testing';
import { dagToCommits } from '@git-averse/testing/arb';

import { batchOf, chain } from './__fixtures__/harness.js';
import { DomainGraphLayout } from './domain-graph-layout.js';
import { GraphModel, storeBatches } from './graph-model.js';

const clock = new FakeClock();

function model(exhausted = false): GraphModel {
  return new GraphModel({
    oidLen: 20,
    layout: DomainGraphLayout.factory(clock),
    layoutOptions: { compact: false },
    paging: {
      query: { include: [unsafeRevspec('HEAD')], exclude: [], order: 'topo' },
      streamed: 0,
    },
    order: 'topo',
    commitGraph: 'present',
    exhausted,
  });
}

/** A source yielding `batches`, then completing with `end`. */
function source(batches: readonly ColumnarBatch[], end?: AppError): GraphSourcePort {
  return {
    stream: (_repo, _q, o) =>
      createResultStream<ColumnarBatch>(
        async (push, signal) => {
          let count = 0;
          for (const b of batches) {
            if (signal.aborted) break;
            await push(b);
            count += b.count;
          }
          return end === undefined ? ok({ count, partial: false }) : err(end);
        },
        o?.signal === undefined ? {} : { signal: o.signal },
      ),
  };
}

const repo = {} as never;

describe('GraphModel', () => {
  it('runs tasks one after another and skips a queued task whose signal aborts', async () => {
    const m = model();
    const order: string[] = [];
    let release: () => void = () => undefined;
    const gate = new Promise<void>((r) => {
      release = r;
    });
    const first = m.run(async (): AsyncResult<number> => {
      order.push('first:start');
      await gate;
      order.push('first:end');
      return ok(1);
    }, undefined);
    const c = new AbortController();
    const second = m.run((): AsyncResult<number> => {
      order.push('second');
      return Promise.resolve(ok(2));
    }, c.signal);
    const third = m.run((): AsyncResult<number> => {
      order.push('third');
      return Promise.resolve(ok(3));
    }, new AbortController().signal);
    c.abort();
    release();
    expect(await first).toEqual(ok(1));
    expect(await second).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(await third).toEqual(ok(3));
    expect(order).toEqual(['first:start', 'first:end', 'third']);
  });

  it('a task that throws does not wedge the queue', async () => {
    const m = model();
    const bad = m.run((): AsyncResult<never> => Promise.reject(new Error('defect')), undefined);
    await expect(bad).rejects.toThrow('defect');
    expect(await m.run(() => Promise.resolve(ok('next')), undefined)).toEqual(ok('next'));
  });

  it('loads batches, lays them out and counts streamed commits; limit decides exhaustion', async () => {
    const commits = dagToCommits({ parents: [[], [0], [1], [2], [3]] });
    const m = model();
    let progress = 0;
    const r = await m.load(
      source([batchOf(commits.slice(0, 2)), batchOf(commits.slice(2))]),
      repo,
      5,
      {},
      () => progress++,
    );
    expect(r).toEqual(ok(5));
    expect(progress).toBe(2);
    expect(m.laidOut).toBe(5);
    expect(m.exhausted).toBe(false);
    expect(m.paging.streamed).toBe(5);
    expect(await m.load(source([]), repo, 5, {}, () => undefined)).toEqual(ok(0));
    expect(m.exhausted).toBe(true);
    expect(m.complete).toBe(true);
    // Once exhausted nothing is streamed again.
    expect(await m.load(source([batchOf(commits)]), repo, 5, {}, () => undefined)).toEqual(ok(0));
  });

  it('keeps batches loaded before a source failure', async () => {
    const commits = dagToCommits({ parents: [[], [0], [1]] });
    const m = model();
    const failure = AppError.create({ code: 'ParseError', message: { key: 'k', fallback: 'x' } });
    const r = await m.load(
      source([batchOf(commits.slice(0, 2))], failure),
      repo,
      undefined,
      {},
      () => undefined,
    );
    expect(r).toMatchObject({ ok: false, error: { code: 'ParseError' } });
    expect(m.store.length).toBe(2);
    expect(m.paging.streamed).toBe(2);
    expect(m.exhausted).toBe(false);
  });

  it('an empty walk is exhausted without streaming', async () => {
    const m = new GraphModel({
      oidLen: 32,
      layout: DomainGraphLayout.factory(clock),
      layoutOptions: { compact: true },
      paging: { query: { include: [], exclude: [], order: 'date' }, streamed: 0 },
      order: 'date',
      commitGraph: 'absent',
      exhausted: false,
      initialCapacity: 10,
    });
    let called = false;
    const r = await m.load(
      {
        stream: () => (
          (called = true),
          source([]).stream(repo, { include: [], exclude: [], order: 'date' })
        ),
      },
      repo,
      10,
      {},
      () => undefined,
    );
    expect(r).toEqual(ok(0));
    expect(called).toBe(false);
    expect(m.complete).toBe(true);
  });
});

describe('storeBatches', () => {
  it('copies every row, including parents that are not loaded, across several batches', async () => {
    // 5000 commits in a chain; only the newest 4500 are loaded, so the last one's parent is pending.
    const all = chain(5000);
    const loaded = all.slice(0, 4500);
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append(batchOf(loaded));
    const copy = new CommitGraphStore({ oidLen: 20 });
    const gen = storeBatches(store, new FakeClock(), undefined);
    let batches = 0;
    for (;;) {
      const next = await gen.next();
      if (next.done === true) {
        expect(next.value).toEqual(ok(undefined));
        break;
      }
      batches++;
      copy.append(next.value);
    }
    expect(batches).toBe(2);
    expect(copy.length).toBe(store.length);
    for (const row of [0, 1, 4095, 4096, 4499]) {
      expect(copy.oidAt(row)).toBe(store.oidAt(row));
      expect(copy.subjectAt(row)).toBe(store.subjectAt(row));
      expect(copy.timeAt(row)).toBe(store.timeAt(row));
      expect(copy.authors.get(copy.authorAt(row))).toEqual(store.authors.get(store.authorAt(row)));
      expect(copy.parentOidAt(row, 0)).toBe(store.parentOidAt(row, 0));
    }
    expect(copy.pendingParents()).toEqual(store.pendingParents());
  });

  it('stops with the abort reason', async () => {
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append(batchOf(dagToCommits({ parents: [[], [0]] })));
    const c = new AbortController();
    c.abort();
    const gen = storeBatches(store, new FakeClock(), c.signal);
    const next = await gen.next();
    expect(next.done).toBe(true);
    expect(next.value).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
  });
});
