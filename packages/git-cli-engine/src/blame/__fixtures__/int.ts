/** Real-git fixtures of the blame integration tests. */
import { afterAll, beforeAll } from 'vitest';

import { unsafeOid } from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
  type ScenarioName,
} from '@git-averse/git-fixtures';
import type { Contract } from '@git-averse/testing';

import { infoOf, intStack, type IntStack } from '../../read/__fixtures__/int-stack.js';
import type { BlameSubject } from '../contracts/blame.contract.js';
import { createGitCliBlame, type GitCliBlame, type GitCliBlameDeps } from '../engine.js';

/** Blame deps over the real executor of `stack`. */
export function blameDeps(stack: IntStack, o: Partial<GitCliBlameDeps> = {}): GitCliBlameDeps {
  return {
    installation: stack.installation,
    executor: stack.executor,
    fs: {} as GitCliBlameDeps['fs'],
    clock: stack.clock,
    logger: stack.logger,
    ...o,
  };
}

/** A blame port over real git for `stack`. */
export function realBlame(stack: IntStack, o: Partial<GitCliBlameDeps> = {}): GitCliBlame {
  return createGitCliBlame(blameDeps(stack, o));
}

export interface IntHarness {
  env(): IsolatedGitEnv;
  stack(): IntStack;
  /** Builds a repository from a recipe (disposed after the file's tests). */
  build(name: string, recipe: (b: RepoFixtureBuilder) => RepoFixtureBuilder): Promise<Repo>;
}

/** Registers the environment lifecycle of a test file (call at module top level). */
export function useIntHarness(): IntHarness {
  let env: IsolatedGitEnv | undefined;
  let stack: IntStack | undefined;
  const repos: Promise<Repo>[] = [];
  beforeAll(async () => {
    env = await makeIsolatedGitEnv();
    stack = await intStack(env);
  });
  afterAll(async () => {
    for (const r of repos) await (await r).dispose();
    await env?.dispose();
  });
  return {
    env: () => {
      if (env === undefined) throw new Error('environment not ready');
      return env;
    },
    stack: () => {
      if (stack === undefined) throw new Error('stack not ready');
      return stack;
    },
    build: (name, recipe) => {
      if (env === undefined) throw new Error('environment not ready');
      const r = recipe(RepoFixture.in(env, { name })).build();
      repos.push(r);
      return r;
    },
  };
}

/** Binds the blame contract to the CLI blame port over real git, with or without the cache. */
export function bindBlameContract(
  contract: Contract<BlameSubject>,
  label: string,
  o: Partial<GitCliBlameDeps>,
): void {
  const h = useIntHarness();
  const built = new Map<ScenarioName, Promise<Repo>>();
  const repoFor = (scenario: ScenarioName): Promise<Repo> => {
    let r = built.get(scenario);
    if (r === undefined) {
      r = h.build(scenario, (b) => scenarios[scenario](b));
      built.set(scenario, r);
    }
    return r;
  };
  contract.bind({
    label,
    make: async (scenario) => {
      const repo = await repoFor(scenario);
      return {
        port: realBlame(h.stack(), o),
        info: infoOf(repo),
        oid: (l) => unsafeOid(repo.oid(l)),
      };
    },
  });
}
