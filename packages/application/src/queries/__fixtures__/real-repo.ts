/**
 * Integration-test support: a real fixture repository opened in a session on the real git CLI
 * engine (`realGitEngineFactory` of `@git-averse/application-testing`), with every read and
 * write port, commit-graph maintenance included.
 */
import {
  createTestSession,
  realGitEngineFactory,
  type TestSession,
} from '@git-averse/application-testing';
import type { ChangeArea } from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';

import { changed } from './harness.js';

/** A session over `repo` on the real engine; `sync(areas)` reports a change made by the test. */
export async function realSession(repo: Repo): Promise<{
  s: TestSession;
  sync: (areas: readonly ChangeArea[]) => Promise<void>;
}> {
  const engines = await realGitEngineFactory(repo);
  const s = await createTestSession({
    engineFactory: engines,
    repo,
    onDispose: () => engines.dispose(),
  });
  const sync = (areas: readonly ChangeArea[]): Promise<void> => {
    changed(s, areas);
    return Promise.resolve();
  };
  return { s, sync };
}
