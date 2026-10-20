import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { buildHookScript, hookFileMode } from './hooks.js';

describe('buildHookScript', () => {
  it('adds a shebang and the exit status', () => {
    expect(buildHookScript('echo hi')).toBe('#!/bin/sh\necho hi\nexit 0\n');
  });

  it('keeps an existing shebang', () => {
    expect(buildHookScript('#!/usr/bin/env bash\ntrue\n', { exit: 3 })).toBe(
      '#!/usr/bin/env bash\ntrue\nexit 3\n',
    );
  });

  it('is the Windows shim: LF-only line endings even for CRLF input', () => {
    const out = buildHookScript('echo a\r\necho b\r\n', { platform: 'win32' });
    expect(out).not.toContain('\r');
    expect(out).toBe('#!/bin/sh\necho a\necho b\nexit 0\n');
  });

  it('turns lone CR into LF', () => {
    expect(buildHookScript('a\rb')).toBe('#!/bin/sh\na\nb\nexit 0\n');
  });

  it('handles an empty script', () => {
    expect(buildHookScript('', { exit: 1 })).toBe('#!/bin/sh\nexit 1\n');
  });

  it.each([-1, 256, 1.5, Number.NaN])('rejects the exit status %s', (exit) => {
    expect(() => buildHookScript('true', { exit })).toThrow(RangeError);
  });

  it('property: always LF-only, starts with a shebang and ends with the exit line', () => {
    fc.assert(
      fc.property(fc.string(), fc.integer({ min: 0, max: 255 }), (script, exit) => {
        const out = buildHookScript(script, { exit });
        expect(out).not.toContain('\r');
        expect(out.startsWith('#!')).toBe(true);
        expect(out.endsWith(`\nexit ${String(exit)}\n`)).toBe(true);
      }),
    );
  });
});

describe('hookFileMode', () => {
  it('is executable on POSIX and plain on Windows', () => {
    expect(hookFileMode('linux')).toBe(0o755);
    expect(hookFileMode('darwin')).toBe(0o755);
    expect(hookFileMode('win32')).toBe(0o644);
  });
});
