import { describe, expect, it } from 'vitest';

import { unsafeRevspec, type Oid } from '@git-averse/domain';
import {
  AppError,
  createResultStream,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type ResultStream,
} from '@git-averse/kernel';
import type {
  ColumnarBatch,
  CommitLogPort,
  GitEngine,
  GraphSourcePort,
  MaintenancePort,
} from '@git-averse/ports';
import { defaultCapabilities, InMemoryReadModel, scenarioBuilder } from '@git-averse/testing';

import { engineOf } from './__fixtures__/harness.js';
import { createCompositeEngine, enginePortKeys } from './composite-engine.js';

const unsupported = () =>
  AppError.create({ code: 'Unsupported', message: { key: 'u', fallback: 'unsupported' } });

function model() {
  const b = scenarioBuilder()
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .commit('b');
  const data = b.build();
  return { model: new InMemoryReadModel(data), data, oid: (l: string) => b.oid(l) };
}

function unsupportedStream<T>(): ResultStream<T> {
  return createResultStream<T>(async () => err(unsupported()));
}

async function drain<T>(
  s: ResultStream<T>,
): Promise<{ items: T[]; completion: Awaited<ResultStream<T>['completion']> }> {
  const items: T[] = [];
  for await (const x of s) items.push(x);
  return { items, completion: await s.completion };
}

describe('createCompositeEngine', () => {
  it('routes each port to the first delegate that provides it', async () => {
    const { model: m } = model();
    const base = engineOf(m);
    const calls: string[] = [];
    const maintenance: MaintenancePort = {
      writeCommitGraph: async () => {
        calls.push('write');
        return ok(undefined);
      },
      hasCommitGraph: async () => ok({ present: true, changedPaths: false }),
      gc: async () => ok(undefined),
    };
    const engine = createCompositeEngine([{ maintenance }, base], defaultCapabilities);
    expect(engine.maintenance).toBe(maintenance);
    expect(engine.refs).toBe(m.refs);
    expect(engine.capabilities).toBe(defaultCapabilities);
    expect(engine.commit).toBeUndefined();
    expect('commit' in engine).toBe(false);
    await engine.maintenance?.writeCommitGraph(m.data.repo, { changedPaths: true });
    expect(calls).toEqual(['write']);
  });

  it('falls back to the next delegate on Unsupported (AsyncResult methods)', async () => {
    const { model: m, data, oid } = model();
    let accelerated = 0;
    const accelerator: Partial<GitEngine> = {
      log: {
        commit: async () => {
          accelerated++;
          return err(unsupported());
        },
        revParse: async (): AsyncResult<Oid> => ok(oid('a')),
      } as unknown as CommitLogPort,
    };
    const engine = createCompositeEngine([accelerator, engineOf(m)], defaultCapabilities);
    const c = await engine.log.commit(data.repo, oid('b'));
    expect(c.ok).toBe(true);
    if (c.ok) expect(c.value.oid).toBe(oid('b'));
    expect(accelerated).toBe(1);
    // A supported answer is final, even when the next delegate would answer differently.
    expect(await engine.log.revParse(data.repo, unsafeRevspec('HEAD'))).toEqual(ok(oid('a')));
    // A method only the second delegate has is routed there directly.
    const base = await engine.log.mergeBase(
      data.repo,
      unsafeRevspec('HEAD'),
      unsafeRevspec('HEAD'),
    );
    expect(base).toEqual(ok(oid('b')));
  });

  it('other errors are final', async () => {
    const { model: m, data, oid } = model();
    const failure = AppError.create({ code: 'NotFound', message: { key: 'n', fallback: 'nf' } });
    const engine = createCompositeEngine(
      [{ log: { commit: async () => err(failure) } as unknown as CommitLogPort }, engineOf(m)],
      defaultCapabilities,
    );
    expect(await engine.log.commit(data.repo, oid('a'))).toEqual(err(failure));
  });

  it('the last Unsupported answer is returned when nobody supports the call', async () => {
    const { model: m, data, oid } = model();
    const port = { commit: async () => err(unsupported()) } as unknown as CommitLogPort;
    const engine = createCompositeEngine(
      [{ log: port }, { log: port }, engineOf(m)],
      defaultCapabilities,
    );
    const lone = createCompositeEngine(
      [{ log: port }, { log: port }, { ...engineOf(m), log: port }],
      defaultCapabilities,
    );
    expect((await engine.log.commit(data.repo, oid('a'))).ok).toBe(true);
    const r = await lone.log.commit(data.repo, oid('a'));
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Unsupported');
  });

  it('routes each GraphSource call, falling back when the stream is Unsupported before yielding', async () => {
    const { model: m, data, oid } = model();
    let first = 0;
    const accelerator: Partial<GitEngine> = {
      graph: {
        stream: () => {
          first++;
          return unsupportedStream<ColumnarBatch>();
        },
      },
    };
    const engine = createCompositeEngine([accelerator, engineOf(m)], defaultCapabilities);
    const { items, completion } = await drain(
      engine.graph.stream(data.repo, {
        include: [unsafeRevspec(oid('b'))],
        exclude: [],
        order: 'topo',
      }),
    );
    expect(first).toBe(1);
    expect(items.reduce((n, b) => n + b.count, 0)).toBe(2);
    expect(completion).toEqual(ok({ count: items.length, partial: false }));
  });

  it('does not fall back once the first stream yielded records', async () => {
    const { model: m, data, oid } = model();
    const partialGraph: GraphSourcePort = {
      stream: (repo, q, o) => {
        const inner = m.graph.stream(repo, q, o);
        return createResultStream<ColumnarBatch>(async (push) => {
          for await (const b of inner) await push(b);
          return err(unsupported());
        });
      },
    };
    const engine = createCompositeEngine(
      [{ graph: partialGraph }, engineOf(m)],
      defaultCapabilities,
    );
    const { items, completion } = await drain(
      engine.graph.stream(data.repo, {
        include: [unsafeRevspec(oid('b'))],
        exclude: [],
        order: 'date',
      }),
    );
    expect(items.length).toBeGreaterThan(0);
    expect(completion.ok).toBe(false);
    if (!completion.ok) expect(completion.error.code).toBe('Unsupported');
  });

  it('streams other completions unchanged and supports cancellation', async () => {
    const { model: m, data, oid } = model();
    const slow: GraphSourcePort = {
      stream: (_repo, _q, o?: CallOptions) =>
        createResultStream<ColumnarBatch>(
          async (_push, signal) => {
            await new Promise<void>((resolve) => {
              signal.addEventListener('abort', () => {
                resolve();
              });
            });
            return err(unsupported());
          },
          o?.signal === undefined ? {} : { signal: o.signal },
        ),
    };
    const engine = createCompositeEngine([{ graph: slow }, engineOf(m)], defaultCapabilities);
    const s = engine.graph.stream(data.repo, {
      include: [unsafeRevspec(oid('a'))],
      exclude: [],
      order: 'topo',
    });
    const it = s[Symbol.asyncIterator]();
    const next = it.next();
    s.cancel();
    expect((await next).done).toBe(true);
    const c = await s.completion;
    expect(c.ok).toBe(false);
    if (!c.ok) expect(c.error.code).toBe('Cancelled');
  });

  it('falls back for other stream methods too (history, search)', async () => {
    const { model: m, data } = model();
    const engine = createCompositeEngine(
      [{ log: { search: () => unsupportedStream() } as unknown as CommitLogPort }, engineOf(m)],
      defaultCapabilities,
    );
    const { items, completion } = await drain(engine.log.search(data.repo, { refs: 'all' }));
    expect(items).toHaveLength(2);
    expect(completion.ok).toBe(true);
  });

  it('routes methods defined on a class prototype', async () => {
    const { model: m, data, oid } = model();
    class LogAccelerator {
      calls = 0;
      async revParse(): AsyncResult<Oid> {
        this.calls++;
        return err(unsupported());
      }
    }
    const acc = new LogAccelerator();
    const engine = createCompositeEngine(
      [{ log: acc as unknown as CommitLogPort }, engineOf(m)],
      defaultCapabilities,
    );
    expect(await engine.log.revParse(data.repo, unsafeRevspec('HEAD'))).toEqual(ok(oid('b')));
    expect(acc.calls).toBe(1);
  });

  it('passes synchronous non-promise results through', () => {
    const { model: m } = model();
    const odd = { weird: () => 42 } as unknown as CommitLogPort;
    const engine = createCompositeEngine([{ log: odd }, engineOf(m)], defaultCapabilities);
    expect((engine.log as unknown as { weird: () => number }).weird()).toBe(42);
  });

  it('treats null ports as absent', () => {
    const { model: m } = model();
    const engine = createCompositeEngine(
      [{ commit: null } as unknown as Partial<GitEngine>, engineOf(m)],
      defaultCapabilities,
    );
    expect(engine.commit).toBeUndefined();
  });

  it('disposes every distinct delegate once and never rejects', async () => {
    const { model: m } = model();
    const a = engineOf(m);
    let rejected = 0;
    const b: Partial<GitEngine> = {
      dispose: () => {
        rejected++;
        return Promise.reject(new Error('dispose defect'));
      },
    };
    const engine = createCompositeEngine([a, b, a, {}], defaultCapabilities);
    await engine.dispose();
    await engine.dispose();
    expect(a.disposed()).toBe(1);
    expect(rejected).toBe(1);
  });

  it('requires every read port (a configuration defect)', () => {
    expect(() => createCompositeEngine([{}], defaultCapabilities)).toThrow(
      /no delegate provides discovery/,
    );
  });

  it('lists every engine port key', () => {
    expect(enginePortKeys).toHaveLength(21);
  });
});
