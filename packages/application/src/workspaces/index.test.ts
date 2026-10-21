import { describe, expect, it } from 'vitest';

import * as barrel from '../index.js';

import * as workspaces from './index.js';

describe('module barrel', () => {
  it('exports the services of the plan', () => {
    for (const name of [
      'WorkspaceService',
      'LaunchpadService',
      'WipService',
      'createWorkspaceServices',
    ]) {
      expect(typeof (workspaces as Record<string, unknown>)[name]).toBe('function');
    }
  });
  it('is re-exported by the package barrel without name clashes', () => {
    for (const name of Object.keys(workspaces)) {
      expect((barrel as Record<string, unknown>)[name], name).toBe(
        (workspaces as Record<string, unknown>)[name],
      );
    }
  });
});
