import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { PassThrough } from 'node:stream';

import { describe, expect, it } from 'vitest';

import { collect, makeTempDir, nodeScript, text } from '../__fixtures__/helpers.js';

import { NodeProcessSpawner } from './node-process-spawner.js';
import { PipeIterable } from './pipe-iterable.js';
import { envLookup, resolveExecutable, type ExecutableProbe } from './resolve-executable.js';

const enc = new TextEncoder();

function probeOf(files: readonly string[]): ExecutableProbe & { readonly probed: string[] } {
  const set = new Set(files);
  const probed: string[] = [];
  return {
    probed,
    isExecutableFile: (p) => {
      probed.push(p);
      return set.has(p);
    },
  };
}

describe('resolveExecutable', () => {
  it('POSIX: searches the PATH of the child env in order', () => {
    const probe = probeOf(['/usr/bin/git', '/opt/git/bin/git']);
    const env = { PATH: '/opt/git/bin:/usr/bin' };
    expect(resolveExecutable('git', env, '/work', 'linux', probe)).toBe('/opt/git/bin/git');
    expect(resolveExecutable('git', { PATH: '/usr/bin' }, '/w', 'linux', probe)).toBe(
      '/usr/bin/git',
    );
  });

  it('POSIX: never searches empty or relative PATH entries (no current-directory lookup)', () => {
    const probe = probeOf(['/work/git', '/work/bin/git']);
    expect(resolveExecutable('git', { PATH: ':bin:.' }, '/work', 'linux', probe)).toBeUndefined();
    expect(probe.probed).toEqual([]);
  });

  it('POSIX: missing PATH means not found; PATH lookup is case-sensitive', () => {
    const probe = probeOf(['/usr/bin/git']);
    expect(resolveExecutable('git', {}, '/w', 'linux', probe)).toBeUndefined();
    expect(resolveExecutable('git', { Path: '/usr/bin' }, '/w', 'linux', probe)).toBeUndefined();
    expect(resolveExecutable('', { PATH: '/usr/bin' }, '/w', 'linux', probe)).toBeUndefined();
  });

  it('POSIX: names with a slash resolve against cwd', () => {
    const probe = probeOf(['/work/tools/run', '/abs/x']);
    expect(resolveExecutable('./tools/run', {}, '/work', 'linux', probe)).toBe('/work/tools/run');
    expect(resolveExecutable('/abs/x', {}, '/work', 'linux', probe)).toBe('/abs/x');
    expect(resolveExecutable('/abs/missing', {}, '/work', 'linux', probe)).toBeUndefined();
  });

  it('Windows: case-insensitive Path, quoted entries and .exe/.com from PATHEXT', () => {
    const probe = probeOf(['C:\\Program Files\\Git\\cmd\\git.exe']);
    const env = {
      Path: 'C:\\Windows;"C:\\Program Files\\Git\\cmd"',
      PATHEXT: '.COM;.EXE;.BAT;.CMD',
    };
    expect(resolveExecutable('git', env, 'C:\\w', 'win32', probe)).toBe(
      'C:\\Program Files\\Git\\cmd\\git.exe',
    );
    expect(probe.probed.some((p) => p.endsWith('.bat') || p.endsWith('.cmd'))).toBe(false);
  });

  it('Windows: an explicit extension is used as is; default extensions without PATHEXT', () => {
    const probe = probeOf(['C:\\bin\\tool.exe', 'C:\\bin\\other.com']);
    expect(resolveExecutable('tool.exe', { PATH: 'C:\\bin' }, 'C:\\', 'win32', probe)).toBe(
      'C:\\bin\\tool.exe',
    );
    expect(resolveExecutable('other', { PATH: 'C:\\bin' }, 'C:\\', 'win32', probe)).toBe(
      'C:\\bin\\other.com',
    );
    expect(
      resolveExecutable('other', { PATH: 'C:\\bin', PATHEXT: '.BAT' }, 'C:\\', 'win32', probe),
    ).toBe('C:\\bin\\other.com');
  });

  it('Windows: drive-letter and backslash paths resolve against cwd', () => {
    const probe = probeOf(['D:\\repo\\tools\\x.exe', 'C:\\Git\\bin\\git.exe']);
    expect(resolveExecutable('tools\\x', {}, 'D:\\repo', 'win32', probe)).toBe(
      'D:\\repo\\tools\\x.exe',
    );
    expect(resolveExecutable('C:/Git/bin/git.exe', {}, 'D:\\repo', 'win32', probe)).toBe(
      'C:\\Git\\bin\\git.exe',
    );
  });

  it('envLookup honours the platform rules', () => {
    expect(envLookup({ Path: 'x' }, 'PATH', 'win32')).toBe('x');
    expect(envLookup({ Path: 'x' }, 'PATH', 'linux')).toBeUndefined();
    expect(envLookup({}, 'constructor', 'linux')).toBeUndefined();
    expect(envLookup({}, 'PATH', 'win32')).toBeUndefined();
  });

  it('uses the real file system by default', async () => {
    const tmp = await makeTempDir();
    try {
      const exe = join(tmp.path, 'tool');
      await writeFile(exe, '#!/bin/sh\n', { mode: 0o755 });
      await writeFile(join(tmp.path, 'plain'), '', { mode: 0o644 });
      await mkdir(join(tmp.path, 'dir'));
      expect(resolveExecutable('tool', { PATH: tmp.path }, '/', 'linux')).toBe(exe);
      expect(resolveExecutable('dir', { PATH: tmp.path }, '/', 'linux')).toBeUndefined();
      if (process.platform !== 'win32') {
        expect(resolveExecutable('plain', { PATH: tmp.path }, '/', 'linux')).toBeUndefined();
      }
    } finally {
      await tmp.dispose();
    }
  });
});

describe('PipeIterable', () => {
  it('yields chunks in order and ends with the stream', async () => {
    const s = new PassThrough();
    const it = new PipeIterable(s, 1024);
    s.write(enc.encode('ab'));
    s.write('cd');
    s.end(enc.encode('ef'));
    expect(text(await collect(it))).toBe('abcdef');
  });

  it('keeps data written before iteration starts', async () => {
    const s = new PassThrough();
    const it = new PipeIterable(s, 1 << 20);
    s.end(enc.encode('early'));
    await new Promise((r) => setImmediate(r));
    expect(text(await collect(it))).toBe('early');
  });

  it('pauses the pipe at the high-water mark and resumes when drained', async () => {
    const s = new PassThrough();
    const it = new PipeIterable(s, 10);
    s.write(new Uint8Array(6));
    s.write(new Uint8Array(6));
    await new Promise((r) => setImmediate(r));
    expect(s.isPaused()).toBe(true);
    expect(it.bufferedBytes).toBe(12);
    const iter = it[Symbol.asyncIterator]();
    await iter.next();
    expect(it.bufferedBytes).toBe(6);
    expect(s.isPaused()).toBe(false);
    expect(it.peakBufferedBytes).toBe(12);
    s.end();
    await iter.next();
    expect((await iter.next()).done).toBe(true);
  });

  it('has a single consumer', () => {
    const it = new PipeIterable(new PassThrough(), 10);
    it[Symbol.asyncIterator]();
    expect(() => it[Symbol.asyncIterator]()).toThrow(/single consumer/);
  });

  it('discards the rest after an early break so the writer never blocks', async () => {
    const s = new PassThrough({ highWaterMark: 4 });
    const it = new PipeIterable(s, 4);
    s.write(enc.encode('first'));
    for await (const chunk of it) {
      expect(text(chunk)).toBe('first');
      break;
    }
    expect(it.bufferedBytes).toBe(0);
    for (let i = 0; i < 100; i++) s.write(new Uint8Array(1000));
    await new Promise((r) => setImmediate(r));
    expect(it.bufferedBytes).toBe(0);
    expect(s.isPaused()).toBe(false);
    s.end();
  });

  it('ends quietly on a stream error', async () => {
    const s = new PassThrough();
    const it = new PipeIterable(s, 1024);
    s.write(enc.encode('x'));
    s.destroy(new Error('EPIPE'));
    expect(text(await collect(it))).toBe('x');
  });
});

describe('NodeProcessSpawner (unit)', () => {
  const spawner = new NodeProcessSpawner();

  it('passes env verbatim: nothing is inherited from the parent', async () => {
    process.env['GA_ADAPTER_SHOULD_NOT_LEAK'] = 'leak';
    try {
      const r = spawner.spawn(
        nodeScript('process.stdout.write(JSON.stringify(process.env))', { ONLY: 'this' }),
      );
      expect(r.ok).toBe(true);
      if (!r.ok) return;
      const out = JSON.parse(text(await collect(r.value.stdout))) as Record<string, string>; // child JSON
      await r.value.exit;
      expect(out['ONLY']).toBe('this');
      expect(out['GA_ADAPTER_SHOULD_NOT_LEAK']).toBeUndefined();
      expect(out['HOME']).toBeUndefined();
      // Only what we passed (the platform may add a few, e.g. SYSTEMROOT on Windows).
      if (process.platform !== 'win32') expect(Object.keys(out).sort()).toEqual(['ONLY', 'PATH']);
    } finally {
      delete process.env['GA_ADAPTER_SHOULD_NOT_LEAK'];
    }
  });

  it('passes arguments verbatim (no shell, no quoting)', async () => {
    const args = ['a b', '"q"', "'s'", '$HOME', '`x`', '*', 'ü ñ 文', '--x=1', ''];
    const r = spawner.spawn({
      ...nodeScript('process.stdout.write(JSON.stringify(process.argv.slice(1)))'),
      args: ['-e', 'process.stdout.write(JSON.stringify(process.argv.slice(1)))', '--', ...args],
    });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(JSON.parse(text(await collect(r.value.stdout)))).toEqual(args);
    expect(await r.value.exit).toEqual({ code: 0, signal: null });
  });

  it('returns Cancelled when the signal already aborted', () => {
    const r = spawner.spawn(nodeScript(''), { signal: AbortSignal.abort() });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('returns NotFound for a missing executable or cwd', () => {
    const missing = spawner.spawn({
      executable: 'definitely-not-a-program-ga',
      args: [],
      env: { PATH: '/usr/bin:/bin' },
    });
    expect(!missing.ok && missing.error.code).toBe('NotFound');
    const abs = spawner.spawn({ executable: '/nonexistent/ga/bin', args: [], env: {} });
    expect(!abs.ok && abs.error.code).toBe('NotFound');
    const cwd = spawner.spawn({ ...nodeScript(''), cwd: '/nonexistent/ga/dir' });
    expect(!cwd.ok && cwd.error.code).toBe('NotFound');
    expect(!cwd.ok && cwd.error.message.key).toBe('error.process.cwdNotFound');
  });

  it('a bare name is not found when the child env has no PATH', () => {
    const r = spawner.spawn({ executable: 'node', args: ['-e', ''], env: {} });
    expect(!r.ok && r.error.code).toBe('NotFound');
  });

  it('resolves a bare name on the child PATH', async () => {
    const r = spawner.spawn({ ...nodeScript('process.exit(3)'), executable: 'node' });
    expect(r.ok).toBe(true);
    if (r.ok) expect((await r.value.exit).code).toBe(3);
  });

  it('rejects NUL bytes and "=" in env names with InvalidArgument', () => {
    for (const spec of [
      { ...nodeScript(''), args: ['-e', 'a\0b'] },
      { ...nodeScript(''), env: { 'A=B': '1' } },
      { ...nodeScript(''), env: { A: 'x\0' } },
      { ...nodeScript(''), cwd: '/tmp\0x' },
      { ...nodeScript(''), executable: 'no\0de' },
    ]) {
      const r = spawner.spawn(spec);
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
  });

  it('reports Io when the OS refuses to start the file', async () => {
    const tmp = await makeTempDir();
    try {
      const notExe = join(tmp.path, 'not-a-binary');
      await writeFile(notExe, 'garbage', { mode: 0o755 });
      const r = spawner.spawn({ executable: notExe, args: [], env: {} });
      // execve fails with ENOEXEC (no shebang). Depending on the Node version this is a
      // synchronous spawn failure (Io) or a child that never ran and exits with 127.
      if (!r.ok) expect(r.error.code).toBe('Io');
      else expect((await r.value.exit).code).not.toBe(0);
    } finally {
      await tmp.dispose();
    }
  });
});
