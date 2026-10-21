/**
 * Binds a read contract suite to the CLI read engine over real git. Every scenario of the
 * git-fixtures catalogue is built at most once per test file and shared read-only by the tests
 * of that file (suites that write restore what they change).
 */
import { afterAll, beforeAll } from 'vitest';

import { unsafeOid } from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
  type ScenarioName,
} from '@git-averse/git-fixtures';
import type { ReadEngine } from '@git-averse/ports';
import type { Contract } from '@git-averse/testing';

import type { ReadSubject } from '../contracts/__fixtures__/support.js';

import { unwrap } from './helpers.js';
import { intStack, type IntStack } from './int-stack.js';

/** Registers `contract` against the engine's `key` port (call at module top level). */
export function bindToGitCli<K extends keyof ReadEngine>(
  contract: Contract<ReadSubject<ReadEngine[K]>>,
  key: K,
): void {
  let env: IsolatedGitEnv | undefined;
  let stack: IntStack | undefined;
  const built = new Map<ScenarioName, Promise<Repo>>();

  beforeAll(async () => {
    env = await makeIsolatedGitEnv();
    stack = await intStack(env);
  });

  afterAll(async () => {
    for (const r of built.values()) await (await r).dispose();
    await env?.dispose();
  });

  const repoFor = (scenario: ScenarioName): Promise<Repo> => {
    let r = built.get(scenario);
    if (r === undefined) {
      if (env === undefined) throw new Error('fixture environment not ready');
      r = scenarios[scenario](RepoFixture.in(env, { name: scenario })).build();
      built.set(scenario, r);
    }
    return r;
  };

  contract.bind({
    label: 'git-cli',
    make: async (scenario) => {
      const repo = await repoFor(scenario);
      if (stack === undefined) throw new Error('stack not ready');
      const engine = stack.engine();
      const info = unwrap(await engine.discovery.discover(repo.path));
      return {
        port: engine[key],
        info,
        repo,
        oid: (label) => unsafeOid(repo.oid(label)),
        dispose: () => engine.dispose(),
      };
    },
  });
}
