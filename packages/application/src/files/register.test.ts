/** Registration of the module's handlers with a `CommandRegistry`. */
import { describe, expect, it } from 'vitest';

import { InMemoryFileSystem } from '@git-averse/testing';

import { CommandRegistry } from '../commands/index.js';

import { registerWorkingFileHandlers, workingFileHandlers } from './register.js';

const fs = new InMemoryFileSystem();

describe('working file handlers', () => {
  it('provides exactly the file.write handler', () => {
    expect(workingFileHandlers({ fs }).map((h) => h.type)).toEqual(['file.write']);
  });

  it('registers and releases', () => {
    const registry = new CommandRegistry();
    const handle = registerWorkingFileHandlers(registry, { fs });
    expect(registry.list()).toEqual([
      { type: 'file.write', kind: 'local', undoable: true, cancellable: 'queued-only' },
    ]);
    expect(registry.get('file.write')).toBeDefined();
    handle.release();
    handle.release();
    expect(registry.get('file.write')).toBeUndefined();
  });

  it('registering twice on one registry is a defect', () => {
    const registry = new CommandRegistry();
    registerWorkingFileHandlers(registry, { fs });
    expect(() => registerWorkingFileHandlers(registry, { fs })).toThrow();
  });

  it('the registered handler validates stored parameters through its schema', () => {
    const registry = new CommandRegistry();
    registerWorkingFileHandlers(registry, { fs });
    const schema = registry.get('file.write')?.schema;
    expect(
      schema?.safeParse({ path: '../x', content: '', encoding: 'utf-8', eol: 'lf' }).success,
    ).toBe(false);
    expect(
      schema?.safeParse({ path: 'x', content: '', encoding: 'utf-8', eol: 'lf' }).success,
    ).toBe(true);
  });
});
