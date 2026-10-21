import { describe, expect, it } from 'vitest';

import { FakeEnv } from './fake-env.js';

describe('FakeEnv', () => {
  it('has Linux defaults', () => {
    const e = new FakeEnv();
    expect(e.platform).toBe('linux');
    expect(e.pathSeparator).toBe(':');
    expect(e.cpuCount).toBe(4);
    expect(e.homeDir).toBe('/home/test');
    expect(e.appDataDir).toBe('/home/test/.config/git-averse');
    expect(e.tmpDir).toBe('/tmp');
    expect(e.inherited).toEqual({});
  });

  it('has platform-specific defaults for Windows and macOS', () => {
    const w = new FakeEnv({ platform: 'win32' });
    expect(w.pathSeparator).toBe(';');
    expect(w.homeDir).toBe('C:\\Users\\test');
    expect(w.appDataDir).toMatch(/^C:\\Users\\test\\AppData\\Roaming/);
    const m = new FakeEnv({ platform: 'darwin' });
    expect(m.pathSeparator).toBe(':');
    expect(m.appDataDir).toContain('Library/Application Support');
  });

  it('accepts overrides and clamps the CPU count to at least 1', () => {
    const e = new FakeEnv({ cpuCount: 0, homeDir: '/h', appDataDir: '/a', tmpDir: '/t' });
    expect(e.cpuCount).toBe(1);
    expect(new FakeEnv({ cpuCount: 7.9 }).cpuCount).toBe(7);
    expect([e.homeDir, e.appDataDir, e.tmpDir]).toEqual(['/h', '/a', '/t']);
  });

  it('drops undefined variables and exposes the rest as inherited', () => {
    const e = new FakeEnv({ vars: { PATH: '/usr/bin', EMPTY: '', GONE: undefined } });
    expect(e.inherited).toEqual({ PATH: '/usr/bin', EMPTY: '' });
    expect(e.get('EMPTY')).toBe('');
    expect(e.get('GONE')).toBeUndefined();
  });

  it('is case-sensitive on POSIX and case-insensitive on Windows', () => {
    const posix = new FakeEnv({ vars: { Path: 'x' } });
    expect(posix.get('PATH')).toBeUndefined();
    const win = new FakeEnv({ platform: 'win32', vars: { Path: 'C:\\Windows' } });
    expect(win.get('PATH')).toBe('C:\\Windows');
    expect(win.get('path')).toBe('C:\\Windows');
    expect(win.get('missing')).toBeUndefined();
  });

  it('set replaces (all case variants on Windows) and undefined removes', () => {
    const win = new FakeEnv({ platform: 'win32', vars: { Path: 'a', PATH: 'b' } });
    win.set('path', 'c');
    expect(win.inherited).toEqual({ path: 'c' });
    win.set('PATH', undefined);
    expect(win.inherited).toEqual({});
    const posix = new FakeEnv({ vars: { A: '1', a: '2' } });
    posix.set('A', undefined);
    expect(posix.inherited).toEqual({ a: '2' });
    posix.set('HOME', '/home/x y');
    expect(posix.get('HOME')).toBe('/home/x y');
  });

  it('inherited is a snapshot', () => {
    const e = new FakeEnv({ vars: { A: '1' } });
    const snap = e.inherited;
    e.set('B', '2');
    expect(snap).toEqual({ A: '1' });
  });
});
