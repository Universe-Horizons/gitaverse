import { describe, expect, expectTypeOf, it } from 'vitest';

import type { ScenarioName } from '@git-averse/git-fixtures';
import { scenarioNames } from '@git-averse/git-fixtures';

import type { ContractScenarioName } from './scenario-names.js';
import { contractScenarioNames } from './scenario-names.js';

describe('ContractScenarioName', () => {
  it('equals git-fixtures ScenarioName', () => {
    expectTypeOf<ContractScenarioName>().toEqualTypeOf<ScenarioName>();
  });

  it('lists the same scenarios in the same order as git-fixtures', () => {
    expect([...contractScenarioNames]).toEqual([...scenarioNames]);
  });
});
