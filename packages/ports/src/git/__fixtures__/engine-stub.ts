/** Test fixtures: minimal `GitEngine` stand-ins for `engineHas` tests. */
import type { GitCapabilities, GitEngine, WriteEngine } from '../../index.js';

/**
 * A port stand-in: engineHas only checks presence, so one empty object is enough. Typed `never`
 * so it fits every port slot; no method is ever called in these tests.
 */
// Test stub: engineHas never calls port methods.
export const portStub = {} as never;

export const capabilities: GitCapabilities = {
  version: { major: 2, minor: 43, patch: 0, raw: '2.43.0' },
  aheadBehindFormat: true,
  reftable: false,
  fsmonitorBuiltin: false,
  sparseCone: true,
  executable: '/usr/bin/git',
};

export const writeKeys = [
  'workingTree',
  'commit',
  'branch',
  'tag',
  'stash',
  'reset',
  'revert',
  'refUpdate',
  'worktree',
  'submodule',
  'hooks',
  'maintenance',
] as const satisfies readonly (keyof WriteEngine)[];

export const readKeys = [
  'discovery',
  'graph',
  'log',
  'refs',
  'status',
  'diff',
  'blob',
  'history',
  'config',
  'capabilities',
] as const satisfies readonly (keyof GitEngine)[];

/** A read-only engine with the given write ports added. */
export function makeEngine(withPorts: readonly (keyof WriteEngine)[] = []): GitEngine {
  const write: Partial<Record<keyof WriteEngine, object>> = {};
  for (const key of withPorts) write[key] = portStub;
  // Test stub: write holds an object for each listed write port and nothing else.
  const writePorts = write as Partial<WriteEngine>;
  return {
    capabilities,
    discovery: portStub,
    graph: portStub,
    log: portStub,
    refs: portStub,
    status: portStub,
    diff: portStub,
    blob: portStub,
    history: portStub,
    config: portStub,
    ...writePorts,
    dispose: () => Promise.resolve(),
  };
}
