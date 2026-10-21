import { describe, expect, it } from 'vitest';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';

import { defineContract, type ContractSubject } from './define-contract.js';
import { contractScenarioNames, type ContractScenarioName } from './scenario-names.js';

interface CounterPort {
  next(): number;
}

const info: RepositoryInfo = {
  id: unsafeRepoId('r'),
  worktree: unsafeRepoPath('/r'),
  gitDir: unsafeRepoPath('/r/.git'),
  commonDir: unsafeRepoPath('/r/.git'),
  isBare: false,
  isShallow: false,
  objectFormat: 'sha1',
};

const counterContract = defineContract<CounterPort>('CounterPort', (make) => {
  it('counts up from the scenario start', async () => {
    const { port } = await make('basic');
    expect(port.next()).toBe(1);
    expect(port.next()).toBe(2);
  });
  it('makes independent subjects per call', async () => {
    const a = await make('basic');
    const b = await make('empty');
    a.port.next();
    expect(b.port.next()).toBe(1);
  });
});

const made: ContractScenarioName[] = [];
const disposed: ContractScenarioName[] = [];

function makeCounter(
  scenario: ContractScenarioName,
  withDispose: boolean,
): ContractSubject<CounterPort> {
  made.push(scenario);
  let n = 0;
  return {
    port: { next: () => ++n },
    info,
    repo: { scenario },
    ...(withDispose
      ? {
          dispose: () => {
            disposed.push(scenario);
            return Promise.resolve();
          },
        }
      : {}),
  };
}

counterContract.bind({ make: (s) => Promise.resolve(makeCounter(s, true)), label: 'disposable' });
counterContract.bind({ make: (s) => Promise.resolve(makeCounter(s, false)) });

describe('defineContract', () => {
  it('ran both bindings and disposed every disposable subject after its test', () => {
    expect(counterContract.name).toBe('CounterPort');
    // Two bindings x (1 + 2) subjects.
    expect(made).toEqual(['basic', 'basic', 'empty', 'basic', 'basic', 'empty']);
    // Within one test, subjects are disposed in reverse creation order.
    expect(disposed).toEqual(['basic', 'empty', 'basic']);
  });

  it('scenario names are the git-fixtures catalogue, unique', () => {
    expect(new Set(contractScenarioNames).size).toBe(contractScenarioNames.length);
    expect(contractScenarioNames).toContain('basic');
  });
});

/** A suite may narrow the subject (e.g. to require `repo` of a given shape). */
interface TruthSubject {
  readonly port: CounterPort;
  readonly repo: { readonly expectedFirst: number };
  dispose?(): Promise<void>;
}

const narrowed = defineContract<CounterPort, TruthSubject>('Narrowed', (make) => {
  it('uses the ground truth from the subject', async () => {
    const { port, repo } = await make('detached');
    expect(port.next()).toBe(repo.expectedFirst);
  });
});
narrowed.bind({
  make: () => {
    let n = 41;
    return Promise.resolve({ port: { next: () => ++n }, repo: { expectedFirst: 42 } });
  },
  label: 'narrowed',
});
