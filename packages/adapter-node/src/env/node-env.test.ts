import { describe, expect, it } from 'vitest';

import { NodeEnv, toPlatform, type ProcessShim } from './node-env.js';

const shim = (over: Partial<ProcessShim>): ProcessShim => ({
  platform: 'linux',
  env: {},
  homedir: '/home/ana',
  tmpdir: '/tmp',
  cpuCount: 8,
  ...over,
});

describe('NodeEnv', () => {
  it('Linux: XDG_CONFIG_HOME when absolute, ~/.config otherwise', () => {
    expect(new NodeEnv('git-averse', shim({})).appDataDir).toBe('/home/ana/.config/git-averse');
    expect(
      new NodeEnv('git-averse', shim({ env: { XDG_CONFIG_HOME: '/xdg/cfg' } })).appDataDir,
    ).toBe('/xdg/cfg/git-averse');
    expect(
      new NodeEnv('git-averse', shim({ env: { XDG_CONFIG_HOME: 'relative/cfg' } })).appDataDir,
    ).toBe('/home/ana/.config/git-averse');
    expect(new NodeEnv('git-averse', shim({ env: { XDG_CONFIG_HOME: '' } })).appDataDir).toBe(
      '/home/ana/.config/git-averse',
    );
  });

  it('Windows: %APPDATA% (any case) or the roaming profile', () => {
    const win = { platform: 'win32', homedir: 'C:\\Users\\Ana Ñ', tmpdir: 'C:\\Temp' };
    expect(
      new NodeEnv('git-averse', shim({ ...win, env: { AppData: 'D:\\Roam' } })).appDataDir,
    ).toBe('D:\\Roam\\git-averse');
    expect(new NodeEnv('git-averse', shim({ ...win, env: {} })).appDataDir).toBe(
      'C:\\Users\\Ana Ñ\\AppData\\Roaming\\git-averse',
    );
    expect(new NodeEnv('git-averse', shim({ ...win, env: { APPDATA: 'rel' } })).appDataDir).toBe(
      'C:\\Users\\Ana Ñ\\AppData\\Roaming\\git-averse',
    );
  });

  it('macOS: ~/Library/Application Support', () => {
    expect(
      new NodeEnv('git-averse', shim({ platform: 'darwin', homedir: '/Users/ana' })).appDataDir,
    ).toBe('/Users/ana/Library/Application Support/git-averse');
  });

  it('maps other POSIX platforms to linux', () => {
    expect(toPlatform('freebsd')).toBe('linux');
    expect(toPlatform('darwin')).toBe('darwin');
    expect(toPlatform('win32')).toBe('win32');
  });

  it('get() is case-insensitive on Windows only', () => {
    const win = new NodeEnv('a', shim({ platform: 'win32', env: { Path: 'C:\\bin' } }));
    expect(win.get('PATH')).toBe('C:\\bin');
    expect(win.get('path')).toBe('C:\\bin');
    const lin = new NodeEnv('a', shim({ env: { Path: '/bin' } }));
    expect(lin.get('PATH')).toBeUndefined();
    expect(lin.get('Path')).toBe('/bin');
    expect(lin.get('toString')).toBeUndefined();
  });

  it('inherited drops undefined values and is frozen', () => {
    const env = new NodeEnv('a', shim({ env: { A: '1', B: undefined, C: '' } }));
    expect(env.inherited).toEqual({ A: '1', C: '' });
    expect(Object.isFrozen(env.inherited)).toBe(true);
  });

  it('path separator, tmp dir, home and cpu count', () => {
    const lin = new NodeEnv('a', shim({ cpuCount: 0 }));
    expect(lin.pathSeparator).toBe(':');
    expect(lin.cpuCount).toBe(1);
    expect(lin.tmpDir).toBe('/tmp');
    expect(lin.homeDir).toBe('/home/ana');
    const win = new NodeEnv('a', shim({ platform: 'win32', cpuCount: 3.7 }));
    expect(win.pathSeparator).toBe(';');
    expect(win.cpuCount).toBe(3);
  });

  it('rejects application names that are not a single safe segment', () => {
    for (const bad of ['', '../x', 'a/b', 'a\\b', '.hidden']) {
      expect(() => new NodeEnv(bad, shim({}))).toThrow();
    }
  });

  it('reads the live process by default', () => {
    const env = new NodeEnv('git-averse');
    expect(env.cpuCount).toBeGreaterThanOrEqual(1);
    expect(env.homeDir.length).toBeGreaterThan(0);
    expect(env.appDataDir.endsWith('git-averse')).toBe(true);
    expect(env.get('PATH') ?? env.get('Path')).toBeDefined();
  });
});
