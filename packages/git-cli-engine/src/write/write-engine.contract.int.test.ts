/**
 * Binds the write contract suites to the git CLI write engine and real git, over the
 * git-fixtures scenario catalogue (ADR-0003 layers C + I).
 */
import { afterAll, beforeAll } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';
import type { WriteEngine } from '@git-averse/ports';
import type { ContractScenarioName } from '@git-averse/testing';

import type { WriteSubject } from './__fixtures__/contract-support.js';
import { infoOf, intStack, type IntStack } from './__fixtures__/int-stack.js';
import { branchContract } from './contracts/branch.contract.js';
import { commitContract } from './contracts/commit.contract.js';
import { hooksContract, maintenanceContract } from './contracts/hooks-maintenance.contract.js';
import { refUpdateContract } from './contracts/ref-update.contract.js';
import { resetContract, revertContract } from './contracts/reset-revert.contract.js';
import { stashContract } from './contracts/stash.contract.js';
import { submoduleContract } from './contracts/submodule.contract.js';
import { tagContract } from './contracts/tag.contract.js';
import { workingTreeContract } from './contracts/working-tree.contract.js';
import { worktreeContract } from './contracts/worktree.contract.js';

let env: IsolatedGitEnv;
let stack: IntStack;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
});

afterAll(async () => {
  await env.dispose();
});

function maker<K extends keyof WriteEngine>(
  key: K,
): (scenario: ContractScenarioName) => Promise<WriteSubject<WriteEngine[K]>> {
  return async (scenario) => {
    const repo = await scenarios[scenario](RepoFixture.in(env)).build();
    return {
      port: stack.engine[key],
      info: infoOf(repo, `${scenario}-${repo.path}`),
      repo,
      env,
      dispose: () => repo.dispose(),
    };
  };
}

const label = 'git-cli';
workingTreeContract.bind({ make: maker('workingTree'), label });
commitContract.bind({ make: maker('commit'), label });
branchContract.bind({ make: maker('branch'), label });
tagContract.bind({ make: maker('tag'), label });
stashContract.bind({ make: maker('stash'), label });
resetContract.bind({ make: maker('reset'), label });
revertContract.bind({ make: maker('revert'), label });
refUpdateContract.bind({ make: maker('refUpdate'), label });
worktreeContract.bind({ make: maker('worktree'), label });
submoduleContract.bind({ make: maker('submodule'), label });
hooksContract.bind({ make: maker('hooks'), label });
maintenanceContract.bind({ make: maker('maintenance'), label });
