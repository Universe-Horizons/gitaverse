import { describe, expect, it } from 'vitest';

import { isAbsoluteNative, joinNative, parentDir, resolveConfigured } from './paths.js';

describe('joinNative', () => {
  it('joins with the platform separator and strips trailing separators of the base', () => {
    expect(joinNative('linux', '/home/x/', '.ssh', 'id.pub')).toBe('/home/x/.ssh/id.pub');
    expect(joinNative('win32', 'C:\\Users\\x\\', '.ssh')).toBe('C:\\Users\\x\\.ssh');
    expect(joinNative('darwin', '/', 'tmp')).toBe('/tmp');
    expect(joinNative('linux', '/')).toBe('/');
  });
});

describe('isAbsoluteNative', () => {
  it.each(['/x', 'C:\\x', 'c:/x', '\\\\server\\share'])('accepts %s', (p) => {
    expect(isAbsoluteNative(p)).toBe(true);
  });
  it.each(['x', './x', '~/x', 'C:x', ''])('rejects %j', (p) => {
    expect(isAbsoluteNative(p)).toBe(false);
  });
});

describe('resolveConfigured', () => {
  it('expands ~ against home, keeps absolute paths and anchors relative ones at the base', () => {
    expect(resolveConfigured('linux', '~', '/home/u', '/repo')).toBe('/home/u');
    expect(resolveConfigured('linux', '~/s', '/home/u', '/repo')).toBe('/home/u/s');
    expect(resolveConfigured('win32', '~\\s', 'C:\\U', 'C:\\r')).toBe('C:\\U\\s');
    expect(resolveConfigured('linux', '/etc/s', '/home/u', '/repo')).toBe('/etc/s');
    expect(resolveConfigured('linux', 'rel/s', '/home/u', '/repo')).toBe('/repo/rel/s');
  });
});

describe('parentDir', () => {
  it.each([
    ['/a/b/c', '/a/b'],
    ['/x', '/'],
    ['C:\\Users\\x\\f', 'C:\\Users\\x'],
    ['C:\\f', 'C:\\'],
    ['C:/f', 'C:/'],
    ['name', ''],
  ])('%s has parent %j', (p, dir) => {
    expect(parentDir(p)).toBe(dir);
  });
});
