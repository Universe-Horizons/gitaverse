/**
 * Benchmark (testing.md §9, implementation-plan M-27): latency of an interactive working-tree
 * read (status, as a diff view does) while 30 background auto-fetches run against a local bare
 * remote. Fetches run outside the repository write lock, so the read's p95 should stay close to
 * an idle repository's. Never asserted here; the bench job compares against the baseline.
 */
import { afterAll, bench, describe } from 'vitest';

import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { openRemoteStack, type RemoteStack } from './__fixtures__/real.js';

let env: IsolatedGitEnv | undefined;
let stack: RemoteStack | undefined;
let fetching: Promise<void> | undefined;

async function stackOnce(): Promise<RemoteStack> {
  if (stack !== undefined) return stack;
  env = await makeIsolatedGitEnv();
  stack = await openRemoteStack(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n', 'b.txt': 'b\n' } })
      .remote('origin'),
  );
  // Each fetch holds the remote for a moment, like a slow network.
  await stack.git(['config', 'remote.origin.uploadpack', 'sleep 0.2; git upload-pack']);
  const s = stack;
  fetching = (async () => {
    for (let i = 0; i < 30; i++) {
      await s.remote.fetch.fetch(s.session, {}, { record: false, priority: 'background' });
    }
  })();
  return stack;
}

afterAll(async () => {
  await fetching;
  await stack?.dispose();
  await env?.dispose();
});

describe('interactive reads during 30 auto-fetches', () => {
  bench(
    'working-tree status read',
    async () => {
      const s = await stackOnce();
      const r = await s.session.lock.worktreeRead((signal) =>
        s.session.engine.status.status(
          s.session.info,
          { untracked: 'normal' },
          {
            signal,
            priority: 'interactive',
          },
        ),
      );
      if (!r.ok) throw new Error(r.error.code);
    },
    { iterations: 60, time: 0 },
  );
});
