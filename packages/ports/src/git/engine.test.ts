import { describe, expect, it } from 'vitest';

import { engineHas, type GitEngine, type WriteEngine } from '../index.js';

import {
  capabilities,
  makeEngine,
  portStub,
  readKeys,
  writeKeys,
} from './__fixtures__/engine-stub.js';

describe('engineHas', () => {
  it('is false for every write port of a read-only engine', () => {
    const engine = makeEngine();
    for (const key of writeKeys) expect(engineHas(engine, key)).toBe(false);
  });

  it('is true for every read port, capabilities and dispose', () => {
    const engine = makeEngine();
    for (const key of readKeys) expect(engineHas(engine, key)).toBe(true);
    expect(engineHas(engine, 'dispose')).toBe(true);
  });

  it('is true for a provided write port and false for the others', () => {
    const engine = makeEngine(['stash']);
    expect(engineHas(engine, 'stash')).toBe(true);
    expect(engineHas(engine, 'commit')).toBe(false);
    expect(engineHas(engine, 'refUpdate')).toBe(false);
  });

  it('is true for every port of a full engine', () => {
    const engine = makeEngine(writeKeys);
    for (const key of [...readKeys, ...writeKeys]) expect(engineHas(engine, key)).toBe(true);
  });

  it('narrows so the port can be used without a check', () => {
    const engine = makeEngine(['tag']);
    if (!engineHas(engine, 'tag')) throw new Error('expected tag port');
    const tag = engine.tag;
    expect(tag).toBeTypeOf('object');
  });

  it('treats a member explicitly set to undefined as absent', () => {
    // Test input: an engine assembled by spreading a partial record may carry undefined values.
    const engine = { ...makeEngine(), stash: undefined } as unknown as GitEngine;
    expect(engineHas(engine, 'stash')).toBe(false);
  });

  it('sees ports that a class engine provides through getters on its prototype', () => {
    class ClassEngine {
      readonly capabilities = capabilities;
      readonly discovery = portStub;
      readonly graph = portStub;
      readonly log = portStub;
      readonly refs = portStub;
      readonly status = portStub;
      readonly diff = portStub;
      readonly blob = portStub;
      readonly history = portStub;
      readonly config = portStub;
      #commit = portStub;
      get commit(): WriteEngine['commit'] {
        return this.#commit;
      }
      dispose(): Promise<void> {
        return Promise.resolve();
      }
    }
    const engine: GitEngine = new ClassEngine();
    expect(engineHas(engine, 'commit')).toBe(true);
    expect(engineHas(engine, 'stash')).toBe(false);
    expect(engineHas(engine, 'dispose')).toBe(true);
    expect(engineHas(engine, 'tag')).toBe(false);
  });

  it('treats a null member (from untyped composition) as absent', () => {
    // Test input: a JavaScript caller may null out a port; it must not narrow to a port.
    const engine = { ...makeEngine(), hooks: null } as unknown as GitEngine;
    expect(engineHas(engine, 'hooks')).toBe(false);
  });

  it('does not invoke port methods or dispose', () => {
    let calls = 0;
    const engine: GitEngine = {
      ...makeEngine(),
      dispose: () => {
        calls += 1;
        return Promise.resolve();
      },
    };
    expect(engineHas(engine, 'dispose')).toBe(true);
    expect(calls).toBe(0);
  });
});
