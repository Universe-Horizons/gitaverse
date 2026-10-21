/**
 * Benchmarks of `CommitGraphService` (testing.md §9; never asserted in unit tests):
 * - open on a 100k-commit history, first 2000 rows (target < 300 ms with a commit-graph);
 * - loading and laying out all 100k rows.
 * The graph source is synthetic (columnar batches of a linear history with real-looking ids), so
 * the numbers measure the service, the store and the layout, not git.
 */
import { afterAll, bench, describe } from 'vitest';

import { createTestSession, type TestSession } from '@git-averse/application-testing';
import type { ColumnarBatch } from '@git-averse/domain';
import { createResultStream, ok } from '@git-averse/kernel';
import type { GraphSourcePort } from '@git-averse/ports';
import { InMemoryReadModel, RecordingLogger } from '@git-averse/testing';

import { FakeMaintenance, batchOf, chain, linear, openOpts } from './__fixtures__/harness.js';
import { CommitGraphService } from './commit-graph-service.js';
import { DomainGraphLayout } from './domain-graph-layout.js';

const total = 100_000;
const batchRows = 2048;
const history = chain(total);

/** Streams the synthetic history honouring `skip` and `limit`. */
const source: GraphSourcePort = {
  stream: (_repo, q, o) =>
    createResultStream<ColumnarBatch>(
      async (push, signal) => {
        const from = q.skip ?? 0;
        const to = Math.min(total, q.limit === undefined ? total : from + q.limit);
        let count = 0;
        for (let i = from; i < to && !signal.aborted; i += batchRows) {
          const b = batchOf(history.slice(i, Math.min(to, i + batchRows)));
          await push(b);
          count += b.count;
        }
        return ok({ count, partial: false });
      },
      o?.signal === undefined ? {} : { signal: o.signal },
    ),
};

let session: TestSession | undefined;

async function sessionOnce(): Promise<TestSession> {
  if (session !== undefined) return session;
  const model = new InMemoryReadModel(linear(1).build());
  (model as { graph: GraphSourcePort }).graph = source;
  session = await createTestSession({ readModel: model });
  return session;
}

function service(s: TestSession): CommitGraphService {
  return new CommitGraphService({
    layout: DomainGraphLayout.factory(s.clock),
    maintenance: new FakeMaintenance(),
    clock: s.clock,
    logger: new RecordingLogger(),
  });
}

afterAll(async () => {
  await session?.dispose();
});

describe('CommitGraphService on 100k commits', () => {
  bench('open, first 2000 rows', async () => {
    const s = await sessionOnce();
    const graph = service(s);
    const h = await graph.open(s, openOpts({ initialLimit: 2000 }));
    if (!h.ok) throw new Error(h.error.code);
    graph.rows(h.value.id, 0, 1000);
    graph.dispose();
  });

  bench(
    'open and load all',
    async () => {
      const s = await sessionOnce();
      const graph = service(s);
      const h = await graph.open(s, openOpts({ initialLimit: 2000 }));
      if (!h.ok) throw new Error(h.error.code);
      await graph.loadMore(h.value.id, 'all');
      graph.dispose();
    },
    { iterations: 3 },
  );
});
