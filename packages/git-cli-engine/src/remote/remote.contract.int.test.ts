/** Binds the RemotePort contract to the git CLI remote engine and real git (layers C + I). */
import { afterAll, beforeAll } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';

import { infoOf, intStack, type IntStack } from './__fixtures__/int-stack.js';
import { remoteContract } from './contracts/remote.contract.js';

let env: IsolatedGitEnv;
let stack: IntStack;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
});

afterAll(async () => {
  await env.dispose();
});

remoteContract.bind({
  label: 'git-cli',
  make: async (scenario) => {
    const repo = await scenarios[scenario](RepoFixture.in(env)).build();
    return {
      port: stack.remote,
      info: infoOf(repo, `${scenario}-${repo.path}`),
      repo,
      env,
      dispose: () => repo.dispose(),
    };
  },
});
