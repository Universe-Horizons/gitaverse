import { describe, expect, it, vi } from 'vitest';

import { FakeEnv } from '@git-averse/testing';

import { NodePty, type PtyBackend, type PtyBackendProcess } from './node-pty.js';

class FakeProc implements PtyBackendProcess {
  pid = 4242;
  data: ((d: string) => void)[] = [];
  exits: ((e: { exitCode: number; signal?: number }) => void)[] = [];
  written: string[] = [];
  sizes: [number, number][] = [];
  killed: (string | undefined)[] = [];
  throwOn: 'write' | 'resize' | 'kill' | undefined;
  onData(l: (d: string) => void) {
    this.data.push(l);
    return { dispose: () => undefined };
  }
  onExit(l: (e: { exitCode: number; signal?: number }) => void) {
    this.exits.push(l);
    return { dispose: () => undefined };
  }
  resize(c: number, r: number) {
    if (this.throwOn === 'resize') throw new Error('boom');
    this.sizes.push([c, r]);
  }
  write(d: string) {
    if (this.throwOn === 'write') throw new Error('boom');
    this.written.push(d);
  }
  kill(s?: string) {
    this.killed.push(s);
    if (this.throwOn === 'kill') throw new Error('boom');
  }
  emit(d: string) {
    this.data.forEach((l) => {
      l(d);
    });
  }
  end(exitCode = 0, signal?: number) {
    this.exits.forEach((l) => {
      l(signal === undefined ? { exitCode } : { exitCode, signal });
    });
  }
}

type SpawnArgs = Parameters<PtyBackend['spawn']>;

function setup(over: { spawnThrows?: unknown } = {}) {
  const proc = new FakeProc();
  const calls: SpawnArgs[] = [];
  const backend: PtyBackend = {
    spawn: (...a) => {
      calls.push(a);
      if (over.spawnThrows !== undefined) throw over.spawnThrows as Error; // test double: callers pass Error values
      return proc;
    },
  };
  const env = new FakeEnv({
    platform: 'linux',
    vars: { PATH: '/bin', HOME: '/h', GITHUB_TOKEN: 'ghp_fake' },
  });
  const pty = new NodePty(env, {
    backend,
    isDirectory: (p) => p !== '/missing',
    isExecutable: (p) => p !== '/bin/nope' && p !== '/bin/sh-missing',
  });
  return { proc, calls, pty };
}

const sh = { executable: '/bin/sh', args: ['-i'] };

describe('NodePty.spawn', () => {
  it('passes shell, args, size, cwd and an allowlisted environment', () => {
    const { pty, calls } = setup();
    const r = pty.spawn(sh, { cwd: '/work', env: { FOO: '1' }, cols: 100, rows: 30 });
    expect(r.ok).toBe(true);
    const [file, args, opts] = calls[0]!;
    expect(file).toBe('/bin/sh');
    expect(args).toEqual(['-i']);
    expect(opts).toMatchObject({ cols: 100, rows: 30, cwd: '/work', encoding: 'utf8' });
    expect(opts.env).toEqual({ PATH: '/bin', HOME: '/h', TERM: 'xterm-256color', FOO: '1' });
  });

  it('defaults to 80x24', () => {
    const { pty } = setup();
    const r = pty.spawn(sh, { cwd: '/w' });
    expect(r.ok && [r.value.cols, r.value.rows]).toEqual([80, 24]);
  });

  it.each([
    [{ cols: 0 }],
    [{ rows: 0 }],
    [{ cols: 1.5 }],
    [{ rows: -3 }],
    [{ cols: 1001 }],
    [{ cols: Number.NaN }],
    [{ rows: Number.POSITIVE_INFINITY }],
  ])('rejects the size %j', (size) => {
    const { pty, calls } = setup();
    const r = pty.spawn(sh, { cwd: '/w', ...size });
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(calls).toHaveLength(0);
  });

  it('rejects invalid executable, args, cwd and env without spawning', () => {
    const { pty, calls } = setup();
    const codes = [
      pty.spawn({ executable: '' }, { cwd: '/w' }),
      pty.spawn({ executable: 'a\0b' }, { cwd: '/w' }),
      pty.spawn({ executable: 'sh', args: ['a\0'] }, { cwd: '/w' }),
      pty.spawn(sh, { cwd: '' }),
      pty.spawn(sh, { cwd: '/w\0' }),
      pty.spawn(sh, { cwd: '/w', env: { 'A=B': 'x' } }),
    ].map((r) => (r.ok ? 'ok' : r.error.code));
    expect(codes).toEqual(Array<string>(6).fill('InvalidArgument'));
    expect(calls).toHaveLength(0);
  });

  it('NotFound for a missing cwd, carrying the path', () => {
    const { pty } = setup();
    const r = pty.spawn(sh, { cwd: '/missing' });
    expect(!r.ok && [r.error.code, r.error.details.path]).toEqual(['NotFound', '/missing']);
  });

  it('maps ENOENT and message-based not-found to NotFound, others to Io', () => {
    const enoent = Object.assign(new Error('x'), { code: 'ENOENT' });
    const a = setup({ spawnThrows: enoent }).pty.spawn(sh, { cwd: '/w' });
    const b = setup({ spawnThrows: new Error('File not found: /bin/zz') }).pty.spawn(sh, {
      cwd: '/w',
    });
    const c = setup({ spawnThrows: new Error('forkpty(3) failed.') }).pty.spawn(sh, { cwd: '/w' });
    expect([a, b, c].map((r) => (r.ok ? 'ok' : r.error.code))).toEqual([
      'NotFound',
      'NotFound',
      'Io',
    ]);
  });

  it('NotFound before spawning when the program is missing (absolute and bare names)', () => {
    const { pty, calls } = setup();
    const a = pty.spawn({ executable: '/bin/nope' }, { cwd: '/w' });
    const b = pty.spawn({ executable: 'nope' }, { cwd: '/w' });
    expect([a, b].map((r) => (r.ok ? 'ok' : r.error.code))).toEqual(['NotFound', 'NotFound']);
    expect(calls).toHaveLength(0);
    expect(pty.spawn({ executable: 'sh' }, { cwd: '/w' }).ok).toBe(true);
  });

  it('resolves relative programs and relative PATH entries against the spawn cwd', () => {
    const checked: string[] = [];
    const proc = new FakeProc();
    const pty = new NodePty(new FakeEnv({ platform: 'linux', vars: { PATH: 'bin:/usr/bin' } }), {
      backend: { spawn: () => proc },
      isDirectory: () => true,
      isExecutable: (p) => {
        checked.push(p);
        return false;
      },
    });
    const a = pty.spawn({ executable: './tool' }, { cwd: '/work/repo' });
    const b = pty.spawn({ executable: 'tool' }, { cwd: '/work/repo' });
    expect([a, b].map((r) => (r.ok ? 'ok' : r.error.code))).toEqual(['NotFound', 'NotFound']);
    expect(checked).toEqual(['/work/repo/tool', '/work/repo/bin/tool', '/usr/bin/tool']);
  });

  it('win32: skips the POSIX lookup and kills without a signal (ConPTY has none)', () => {
    const proc = new FakeProc();
    const calls: string[] = [];
    const pty = new NodePty(new FakeEnv({ platform: 'win32' }), {
      backend: {
        spawn: (file) => {
          calls.push(file);
          return proc;
        },
      },
      isDirectory: () => true,
      isExecutable: () => false,
    });
    const ac = new AbortController();
    const r = pty.spawn({ executable: 'cmd.exe' }, { cwd: 'C:\\w' }, { signal: ac.signal });
    expect(r.ok).toBe(true);
    expect(calls).toEqual(['cmd.exe']);
    if (r.ok) r.value.kill('SIGTERM');
    ac.abort();
    expect(proc.killed).toEqual([undefined, undefined]);
  });

  it('Unsupported when the native module cannot load, and retries the load next time', () => {
    let n = 0;
    const proc = new FakeProc();
    const pty = new NodePty(new FakeEnv({}), {
      isDirectory: () => true,
      backend: () => {
        if (n++ === 0) throw new Error('Cannot find module pty.node');
        return { spawn: () => proc };
      },
    });
    const first = pty.spawn(sh, { cwd: '/w' });
    expect(!first.ok && first.error.code).toBe('Unsupported');
    expect(pty.spawn(sh, { cwd: '/w' }).ok).toBe(true);
  });

  it('Cancelled when the signal is already aborted', () => {
    const { pty, calls } = setup();
    const r = pty.spawn(sh, { cwd: '/w' }, { signal: AbortSignal.abort() });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(calls).toHaveLength(0);
  });

  it('kills the process when the signal aborts later, and detaches after exit', () => {
    const { pty, proc } = setup();
    const ac = new AbortController();
    const r = pty.spawn(sh, { cwd: '/w' }, { signal: ac.signal });
    expect(r.ok).toBe(true);
    ac.abort();
    expect(proc.killed).toEqual(['SIGKILL']);
  });

  it('does not leave the abort listener after the process exited', async () => {
    const { pty, proc } = setup();
    const ac = new AbortController();
    const r = pty.spawn(sh, { cwd: '/w' }, { signal: ac.signal });
    proc.end(0);
    if (r.ok) await r.value.exit;
    await Promise.resolve();
    ac.abort();
    expect(proc.killed).toEqual([]);
  });

  it('does not leak secrets from the host environment into errors', () => {
    const { pty } = setup({
      spawnThrows: new Error('failed with ghp_abcdefghijklmnopqrstuvwxyz0123456789'),
    });
    const r = pty.spawn(sh, { cwd: '/w' });
    expect(JSON.stringify(r)).not.toContain('ghp_abcdefghijklmnopqrstuvwxyz0123456789');
  });
});

describe('PtyHandle', () => {
  function started() {
    const s = setup();
    const r = s.pty.spawn(sh, { cwd: '/w' });
    if (!r.ok) throw new Error('spawn');
    return { ...s, h: r.value };
  }

  it('delivers data to every listener, in order, until released', () => {
    const { h, proc } = started();
    const a: string[] = [];
    const b: string[] = [];
    h.onData((c) => a.push(c));
    const rel = h.onData((c) => b.push(c));
    proc.emit('hé');
    proc.emit('llo 👍\r\n');
    rel.release();
    rel.release();
    proc.emit('!');
    expect(a).toEqual(['hé', 'llo 👍\r\n', '!']);
    expect(b).toEqual(['hé', 'llo 👍\r\n']);
  });

  it('a throwing listener does not affect the others', () => {
    const { h, proc } = started();
    const got: string[] = [];
    h.onData(() => {
      throw new Error('bad');
    });
    h.onData((c) => got.push(c));
    proc.emit('x');
    expect(got).toEqual(['x']);
  });

  it('write forwards verbatim, including control characters', () => {
    const { h, proc } = started();
    expect(h.write('ls\r').ok).toBe(true);
    expect(h.write('\u0003').ok).toBe(true);
    expect(proc.written).toEqual(['ls\r', '\u0003']);
  });

  it('write and resize map backend failures to Io', () => {
    const { h, proc } = started();
    proc.throwOn = 'write';
    const w = h.write('x');
    expect(!w.ok && w.error.code).toBe('Io');
    proc.throwOn = 'resize';
    const r = h.resize(10, 10);
    expect(!r.ok && r.error.code).toBe('Io');
    expect([h.cols, h.rows]).toEqual([80, 24]);
  });

  it('resize updates the size and validates', () => {
    const { h, proc } = started();
    expect(h.resize(120, 40).ok).toBe(true);
    expect([h.cols, h.rows, proc.sizes]).toEqual([120, 40, [[120, 40]]]);
    const bad = h.resize(0, 5);
    expect(!bad.ok && bad.error.code).toBe('InvalidArgument');
    expect(proc.sizes).toHaveLength(1);
  });

  it('exit resolves with code and signal, notifies listeners once, then rejects writes', async () => {
    const { h, proc } = started();
    const seen: unknown[] = [];
    h.onExit((e) => seen.push(e));
    proc.end(137, 9);
    proc.end(0);
    await expect(h.exit).resolves.toEqual({ exitCode: 137, signal: 9 });
    expect(seen).toEqual([{ exitCode: 137, signal: 9 }]);
    const w = h.write('x');
    expect(!w.ok && w.error.code).toBe('PreconditionFailed');
    const rs = h.resize(5, 5);
    expect(!rs.ok && rs.error.code).toBe('PreconditionFailed');
    h.kill();
    expect(proc.killed).toEqual([]);
  });

  it('signal 0 is not reported as a signal', async () => {
    const { h, proc } = started();
    proc.end(0, 0);
    await expect(h.exit).resolves.toEqual({ exitCode: 0 });
  });

  it('a late onExit listener is called asynchronously exactly once', async () => {
    const { h, proc } = started();
    proc.end(3);
    await h.exit;
    const fn = vi.fn();
    h.onExit(fn);
    expect(fn).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(fn).toHaveBeenCalledWith({ exitCode: 3 });
  });

  it('a late onExit listener released before delivery is not called', async () => {
    const { h, proc } = started();
    proc.end(1);
    await h.exit;
    const fn = vi.fn();
    h.onExit(fn).release();
    await Promise.resolve();
    expect(fn).not.toHaveBeenCalled();
  });

  it('data after exit reaches nobody', () => {
    const { h, proc } = started();
    const got: string[] = [];
    h.onData((c) => got.push(c));
    proc.end(0);
    proc.emit('late');
    expect(got).toEqual([]);
  });

  it('kill forwards the signal, is best effort and never throws', () => {
    const { h, proc } = started();
    h.kill('SIGHUP');
    proc.throwOn = 'kill';
    expect(() => {
      h.kill();
    }).not.toThrow();
    expect(proc.killed).toEqual(['SIGHUP', undefined]);
  });
});
