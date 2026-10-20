import { describe, expect, it } from 'vitest';

import { scenarioNames, scenarios } from './scenarios.js';

describe('scenario catalogue', () => {
  it('names are unique', () => {
    expect(new Set(scenarioNames).size).toBe(scenarioNames.length);
  });

  it('every name is registered and every registered scenario is named', () => {
    expect(Object.keys(scenarios).sort()).toEqual([...scenarioNames].sort());
    for (const name of scenarioNames) expect(typeof scenarios[name], name).toBe('function');
  });

  it('contains the twenty scenarios of the spec', () => {
    expect([...scenarioNames].sort()).toEqual(
      [
        'basic',
        'tracked-branch',
        'detached',
        'bare',
        'shallow',
        'worktrees',
        'submodules',
        'sha256',
        'unicode-paths',
        'crlf',
        'conflict',
        'octopus',
        'orphan',
        'large-tags',
        'hooks-reject',
        'index-locked',
        'dirty-tree',
        'binary',
        'renames',
        'empty',
      ].sort(),
    );
  });

  it('names are kebab-case', () => {
    for (const name of scenarioNames) expect(name).toMatch(/^[a-z0-9]+(-[a-z0-9]+)*$/);
  });
});
