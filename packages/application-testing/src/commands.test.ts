import { describe, expect, it } from 'vitest';

import { noCommandRunner } from './commands.js';

describe('noCommandRunner', () => {
  it('answers every call with Err(Unsupported) and names the command', async () => {
    const run = await noCommandRunner.run({ type: 'commit', params: {} });
    const undo = await noCommandRunner.undo();
    const redo = await noCommandRunner.redo();
    for (const r of [run, undo, redo]) {
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('Unsupported');
    }
    expect(!run.ok && run.error.message.fallback).toContain('commit');
  });
});
