/**
 * Benchmark (B): the graph source streaming a large history from real git. Targets (tracked by
 * the bench job, never asserted here): the first batch in < 100 ms and flat memory while 1M
 * records stream through (batches are dropped, as the graph service does after appending them
 * to the store), on a repository with a commit-graph (as the graph service arranges). 100k
 * commits by default; `GIT_AVERSE_TEST_LARGE=1` uses 1M. Generated repositories are cached
 * under `.cache/repos/`.
 */
import { dirname, join } from 'node:path';
import { performance } from 'node:perf_hooks';
import { fileURLToPath } from 'node:url';

import { afterAll, bench, describe } from 'vitest';

import { unsafeRevspec } from '@git-averse/domain';
import { LargeRepoGenerator, makeIsolatedGitEnv } from '@git-averse/git-fixtures';

import { intStack } from './__fixtures__/int-stack.js';

const commits = process.env['GIT_AVERSE_TEST_LARGE'] === '1' ? 1_000_000 : 100_000;
const cacheDir = join(dirname(fileURLToPath(import.meta.url)), '../../../../.cache/repos');

const ready = (async () => {
  const env = await makeIsolatedGitEnv();
  const stack = await intStack(env);
  const repo = await LargeRepoGenerator.generate(
    { commits, branches: 4, files: 200, seed: 1, cacheDir },
    env,
  );
  // With a commit-graph (generation numbers) git emits a topological walk incrementally;
  // without one it must walk the whole history before the first record.
  await repo.git(['commit-graph', 'write', '--reachable']);
  const engine = stack.engine();
  const info = await engine.discovery.discover(repo.path);
  if (!info.ok) throw new Error(info.error.message.fallback);
  return { env, repo, engine, info: info.value };
})();

afterAll(async () => {
  const { env, repo, engine } = await ready;
  await engine.dispose();
  await repo.dispose();
  await env.dispose();
});

describe('GraphSourceCli', () => {
  bench(
    `stream ${String(commits)} commits (first batch latency, heap growth)`,
    async () => {
      const { engine, info } = await ready;
      const heapBefore = process.memoryUsage().heapUsed;
      let peak = heapBefore;
      const started = performance.now();
      let first = -1;
      let count = 0;
      const stream = engine.graph.stream(info, {
        include: [unsafeRevspec('main')],
        exclude: [],
        order: 'topo',
      });
      for await (const batch of stream) {
        if (first < 0) first = performance.now() - started;
        count += batch.count;
        peak = Math.max(peak, process.memoryUsage().heapUsed);
      }
      const done = await stream.completion;
      if (!done.ok || count !== commits) throw new Error(`streamed ${String(count)} commits`);
      console.info(
        `graph source: first batch ${first.toFixed(1)} ms, total ${(performance.now() - started).toFixed(0)} ms, peak heap +${((peak - heapBefore) / 2 ** 20).toFixed(1)} MiB`,
      );
    },
    { iterations: 3, warmupIterations: 1, time: 0 },
  );
});
