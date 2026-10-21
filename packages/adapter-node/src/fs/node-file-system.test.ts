import * as fsp from 'node:fs/promises';
import { join, win32 } from 'node:path';

import * as fc from 'fast-check';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { makeTempDir } from '../__fixtures__/helpers.js';

import { LONG_PATH_THRESHOLD, fromNativePath, toNativePath } from './long-path.js';
import { NodeFileSystem, type FsOps } from './node-file-system.js';

const isWindows = process.platform === 'win32';

function errno(code: string): Error & { code: string } {
  return Object.assign(new Error(`${code}: simulated`), { code });
}

let tmp: { readonly path: string; dispose(): Promise<void> };
beforeEach(async () => {
  tmp = await makeTempDir();
});
afterEach(async () => {
  await tmp.dispose();
});

async function listDir(dir: string): Promise<string[]> {
  return (await fsp.readdir(dir)).sort();
}

describe('long paths', () => {
  const longWin = `C:\\${'d'.repeat(120)}\\${'e'.repeat(120)}\\file.txt`;

  it('applies the \\\\?\\ prefix on win32 only, and only from the threshold', () => {
    expect(longWin.length).toBeGreaterThanOrEqual(LONG_PATH_THRESHOLD);
    expect(toNativePath(longWin, 'win32')).toBe(`\\\\?\\${longWin}`);
    expect(toNativePath(longWin, 'linux')).toBe(longWin);
    expect(toNativePath(longWin, 'darwin')).toBe(longWin);
    expect(toNativePath('C:\\short\\path.txt', 'win32')).toBe('C:\\short\\path.txt');
  });

  it('normalises forward slashes and dot segments before prefixing', () => {
    const mixed = `C:/${'a'.repeat(130)}/./${'b'.repeat(130)}/../c.txt`;
    expect(toNativePath(mixed, 'win32')).toBe(`\\\\?\\C:\\${'a'.repeat(130)}\\c.txt`);
  });

  it('uses the UNC form for network paths', () => {
    const unc = `\\\\server\\share\\${'x'.repeat(250)}`;
    expect(toNativePath(unc, 'win32')).toBe(`\\\\?\\UNC\\server\\share\\${'x'.repeat(250)}`);
    expect(fromNativePath(toNativePath(unc, 'win32'), 'win32')).toBe(unc);
  });

  it('leaves prefixed, device, relative and drive-relative paths alone', () => {
    const prefixed = `\\\\?\\C:\\${'p'.repeat(300)}`;
    expect(toNativePath(prefixed, 'win32')).toBe(prefixed);
    const device = `\\\\.\\pipe\\${'p'.repeat(300)}`;
    expect(toNativePath(device, 'win32')).toBe(device);
    const relative = `rel\\${'r'.repeat(300)}`;
    expect(toNativePath(relative, 'win32')).toBe(relative);
    const driveRelative = `\\${'r'.repeat(300)}`;
    expect(toNativePath(driveRelative, 'win32')).toBe(driveRelative);
  });

  it('fromNativePath strips the prefix on win32 only', () => {
    expect(fromNativePath('\\\\?\\C:\\x', 'win32')).toBe('C:\\x');
    expect(fromNativePath('C:\\x', 'win32')).toBe('C:\\x');
    expect(fromNativePath('\\\\?\\C:\\x', 'linux')).toBe('\\\\?\\C:\\x');
  });

  it('property: round-trips long absolute Windows paths to their normalised form', () => {
    const seg = fc.stringMatching(/^[A-Za-z0-9 ._()ü-]{1,40}$/).filter((s) => !/^\.+$/.test(s));
    fc.assert(
      fc.property(fc.array(seg, { minLength: 8, maxLength: 20 }), (segments) => {
        const p = `D:\\${segments.join('\\')}`;
        const native = toNativePath(p, 'win32');
        if (p.length < LONG_PATH_THRESHOLD) expect(native).toBe(p);
        else {
          expect(native.startsWith('\\\\?\\')).toBe(true);
          expect(fromNativePath(native, 'win32')).toBe(win32.normalize(p));
        }
        expect(toNativePath(p, 'linux')).toBe(p);
      }),
    );
  });

  it('NodeFileSystem hands prefixed paths to fs on win32 and plain ones elsewhere', async () => {
    const seen: string[] = [];
    const ops: Partial<FsOps> = {
      access: (p) => {
        seen.push(String(p));
        return Promise.resolve();
      },
      realpath: ((p: string) => Promise.resolve(p)) as FsOps['realpath'], // test stub signature
    };
    const win = new NodeFileSystem({ platform: 'win32', ops });
    await win.exists(longWin);
    await win.exists('C:\\short.txt');
    const real = await win.realpath(longWin);
    expect(real).toEqual({ ok: true, value: longWin });
    const lin = new NodeFileSystem({ platform: 'linux', ops });
    await lin.exists(longWin);
    expect(seen).toEqual([`\\\\?\\${longWin}`, 'C:\\short.txt', longWin]);
  });
});

describe('NodeFileSystem basics', () => {
  const fs = new NodeFileSystem();

  it('writes and reads bytes and text, with spaces and non-ASCII names', async () => {
    const p = join(tmp.path, 'dír with spaces', 'naïve – 文件.txt');
    expect((await fs.mkdirp(join(tmp.path, 'dír with spaces'))).ok).toBe(true);
    expect((await fs.writeFileAtomic(p, 'héllo\r\nwörld\n')).ok).toBe(true);
    expect(await fs.readText(p)).toEqual({ ok: true, value: 'héllo\r\nwörld\n' });
    const bytes = await fs.readFile(p);
    expect(bytes.ok && bytes.value).toEqual(new TextEncoder().encode('héllo\r\nwörld\n'));
    expect(bytes.ok && Buffer.isBuffer(bytes.value)).toBe(false);
  });

  it('writes binary data verbatim, including empty and large payloads', async () => {
    const p = join(tmp.path, 'bin');
    const data = new Uint8Array(3 * 1024 * 1024).map((_, i) => (i * 31) & 0xff);
    expect((await fs.writeFileAtomic(p, data)).ok).toBe(true);
    const r = await fs.readFile(p);
    expect(r.ok && Buffer.compare(r.value, data)).toBe(0);
    expect((await fs.writeFileAtomic(p, new Uint8Array(0))).ok).toBe(true);
    expect((await fs.readFile(p)).ok && (await fsp.stat(p)).size).toBe(0);
  });

  it('readText strips a BOM and replaces invalid UTF-8', async () => {
    const p = join(tmp.path, 'bom.txt');
    await fsp.writeFile(p, new Uint8Array([0xef, 0xbb, 0xbf, 0x61, 0xff, 0x62]));
    expect(await fs.readText(p)).toEqual({ ok: true, value: 'a\uFFFDb' });
  });

  it('reports NotFound for missing files and Io for directories', async () => {
    const missing = await fs.readFile(join(tmp.path, 'nope'));
    expect(!missing.ok && missing.error.code).toBe('NotFound');
    expect(!missing.ok && missing.error.details.path).toBe(join(tmp.path, 'nope'));
    const dir = await fs.readFile(tmp.path);
    expect(!dir.ok && dir.error.code).toBe('Io');
    const viaFile = await fs.readText(join(tmp.path, 'bin-missing', 'x'));
    expect(!viaFile.ok && viaFile.error.code).toBe('NotFound');
  });

  it('writeFileAtomic needs the parent directory', async () => {
    const r = await fs.writeFileAtomic(join(tmp.path, 'no', 'such', 'f'), 'x');
    expect(!r.ok && r.error.code).toBe('NotFound');
    expect(await listDir(tmp.path)).toEqual([]);
  });

  it('writeFileAtomic replaces content and keeps the permission bits', async () => {
    const p = join(tmp.path, 'script.sh');
    await fsp.writeFile(p, 'old');
    await fsp.chmod(p, 0o750);
    expect((await fs.writeFileAtomic(p, 'new')).ok).toBe(true);
    expect(await fsp.readFile(p, 'utf8')).toBe('new');
    if (!isWindows) expect((await fsp.stat(p)).mode & 0o777).toBe(0o750);
    expect(await listDir(tmp.path)).toEqual(['script.sh']);
  });

  it('stat follows links, reports kinds and returns null for missing and dangling', async () => {
    const f = join(tmp.path, 'f');
    await fsp.writeFile(f, 'abc');
    const s = await fs.stat(f);
    expect(s.ok && s.value?.kind).toBe('file');
    expect(s.ok && s.value?.size).toBe(3);
    expect(s.ok && (s.value?.mtimeMs ?? 0) > 0).toBe(true);
    expect((await fs.stat(tmp.path)).ok && (await fs.stat(tmp.path))).toMatchObject({
      value: { kind: 'directory' },
    });
    expect(await fs.stat(join(tmp.path, 'missing'))).toEqual({ ok: true, value: null });
    expect(await fs.stat(join(f, 'below-a-file'))).toEqual({ ok: true, value: null });
    if (!isWindows) {
      await fsp.symlink(join(tmp.path, 'gone'), join(tmp.path, 'dangling'));
      expect(await fs.stat(join(tmp.path, 'dangling'))).toEqual({ ok: true, value: null });
      await fsp.symlink(f, join(tmp.path, 'link'));
      const viaLink = await fs.stat(join(tmp.path, 'link'));
      expect(viaLink.ok && viaLink.value?.kind).toBe('file');
    }
  });

  it('readDir lists entries with kinds that do not follow links', async () => {
    await fsp.mkdir(join(tmp.path, 'sub'));
    await fsp.writeFile(join(tmp.path, 'a.txt'), '');
    if (!isWindows) await fsp.symlink('a.txt', join(tmp.path, 'ln'));
    const r = await fs.readDir(tmp.path);
    expect(r.ok).toBe(true);
    const entries = r.ok ? [...r.value].sort((a, b) => a.name.localeCompare(b.name)) : [];
    expect(entries).toEqual([
      { name: 'a.txt', kind: 'file' },
      ...(isWindows ? [] : [{ name: 'ln', kind: 'symlink' }]),
      { name: 'sub', kind: 'directory' },
    ]);
    const missing = await fs.readDir(join(tmp.path, 'none'));
    expect(!missing.ok && missing.error.code).toBe('NotFound');
  });

  it('mkdirp creates parents and tolerates existing directories; fails on a file', async () => {
    const deep = join(tmp.path, 'a', 'b', 'c');
    expect((await fs.mkdirp(deep)).ok).toBe(true);
    expect((await fs.mkdirp(deep)).ok).toBe(true);
    await fsp.writeFile(join(tmp.path, 'file'), '');
    const r = await fs.mkdirp(join(tmp.path, 'file'));
    expect(r.ok).toBe(false);
  });

  it('remove handles files, empty and non-empty directories and missing paths', async () => {
    await fsp.writeFile(join(tmp.path, 'f'), '');
    expect((await fs.remove(join(tmp.path, 'f'), { recursive: false })).ok).toBe(true);
    expect((await fs.remove(join(tmp.path, 'f'), { recursive: false })).ok).toBe(true);
    await fsp.mkdir(join(tmp.path, 'empty'));
    expect((await fs.remove(join(tmp.path, 'empty'), { recursive: false })).ok).toBe(true);
    await fsp.mkdir(join(tmp.path, 'full', 'x'), { recursive: true });
    await fsp.writeFile(join(tmp.path, 'full', 'x', 'y'), '');
    const refused = await fs.remove(join(tmp.path, 'full'), { recursive: false });
    expect(!refused.ok && refused.error.code).toBe('Io');
    expect((await fs.remove(join(tmp.path, 'full'), { recursive: true })).ok).toBe(true);
    expect(await listDir(tmp.path)).toEqual([]);
  });

  it('realpath resolves links; rename replaces; exists never throws', async () => {
    const f = join(tmp.path, 'f');
    await fsp.writeFile(f, '1');
    if (!isWindows) {
      await fsp.symlink(f, join(tmp.path, 'l'));
      expect(await fs.realpath(join(tmp.path, 'l'))).toEqual({ ok: true, value: f });
    }
    const missing = await fs.realpath(join(tmp.path, 'zz'));
    expect(!missing.ok && missing.error.code).toBe('NotFound');
    await fsp.writeFile(join(tmp.path, 'g'), '2');
    expect((await fs.rename(f, join(tmp.path, 'g'))).ok).toBe(true);
    expect(await fsp.readFile(join(tmp.path, 'g'), 'utf8')).toBe('1');
    const gone = await fs.rename(f, join(tmp.path, 'h'));
    expect(!gone.ok && gone.error.code).toBe('NotFound');
    expect(await fs.exists(join(tmp.path, 'g'))).toBe(true);
    expect(await fs.exists(join(tmp.path, 'nope'))).toBe(false);
    expect(await fs.exists(join(tmp.path, 'g'), { signal: AbortSignal.abort() })).toBe(false);
  });

  it('appendFile creates and appends', async () => {
    const p = join(tmp.path, 'log.jsonl');
    expect((await fs.appendFile(p, 'a\n')).ok).toBe(true);
    expect((await fs.appendFile(p, new TextEncoder().encode('b\n'))).ok).toBe(true);
    expect(await fsp.readFile(p, 'utf8')).toBe('a\nb\n');
    const bad = await fs.appendFile(join(tmp.path, 'none', 'x'), 'a');
    expect(!bad.ok && bad.error.code).toBe('NotFound');
  });
});

describe('atomic writes under failure', () => {
  it('leaves no partial or temporary file when rename is forced to fail', async () => {
    const p = join(tmp.path, 'settings.json');
    await fsp.writeFile(p, 'old content');
    const fs = new NodeFileSystem({ ops: { rename: () => Promise.reject(errno('EACCES')) } });
    const r = await fs.writeFileAtomic(p, 'new content that must not appear');
    expect(!r.ok && r.error.code).toBe('Io');
    expect(await fsp.readFile(p, 'utf8')).toBe('old content');
    expect(await listDir(tmp.path)).toEqual(['settings.json']);
  });

  it('leaves nothing behind when the target does not exist and the write fails', async () => {
    const p = join(tmp.path, 'new.json');
    const fs = new NodeFileSystem({ ops: { rename: () => Promise.reject(errno('EIO')) } });
    expect((await fs.writeFileAtomic(p, 'x')).ok).toBe(false);
    expect(await listDir(tmp.path)).toEqual([]);
  });

  it('removes the temporary file when writing the data fails', async () => {
    const p = join(tmp.path, 'f');
    const fs = new NodeFileSystem({
      ops: {
        open: (async (path: string, flags: string, mode?: number) => {
          const handle = await fsp.open(path, flags, mode);
          return Object.assign(Object.create(handle) as fsp.FileHandle, {
            writeFile: () => Promise.reject(errno('ENOSPC')),
            close: () => handle.close(),
          });
        }) as FsOps['open'], // test stub with the subset of the signature used
      },
    });
    const r = await fs.writeFileAtomic(p, 'x');
    expect(!r.ok && r.error.code).toBe('Io');
    expect(!r.ok && r.error.details['errno']).toBe('ENOSPC');
    expect(await listDir(tmp.path)).toEqual([]);
  });

  it('does not rename when cancelled after the data was written', async () => {
    const p = join(tmp.path, 'f');
    const c = new AbortController();
    const fs = new NodeFileSystem({
      ops: {
        open: (async (path: string, flags: string, mode?: number) => {
          const handle = await fsp.open(path, flags, mode);
          return Object.assign(Object.create(handle) as fsp.FileHandle, {
            writeFile: async (d: Uint8Array) => {
              await handle.writeFile(d);
              c.abort();
            },
            sync: () => handle.sync(),
            close: () => handle.close(),
          });
        }) as FsOps['open'], // test stub with the subset of the signature used
      },
    });
    const r = await fs.writeFileAtomic(p, 'x', { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(await listDir(tmp.path)).toEqual([]);
  });

  it('concurrent atomic writes never interleave content', async () => {
    const fs = new NodeFileSystem();
    const p = join(tmp.path, 'race');
    const payloads = Array.from({ length: 20 }, (_, i) => String(i).repeat(10_000));
    const results = await Promise.all(payloads.map((d) => fs.writeFileAtomic(p, d)));
    expect(results.every((r) => r.ok)).toBe(true);
    expect(payloads).toContain(await fsp.readFile(p, 'utf8'));
    expect(await listDir(tmp.path)).toEqual(['race']);
  });
});

describe('retry with back-off', () => {
  function flaky(failures: readonly string[]): {
    readonly ops: Partial<FsOps>;
    readonly calls: () => number;
  } {
    let calls = 0;
    const rename = (async (from: string, to: string) => {
      const code = failures[calls++];
      if (code !== undefined) throw errno(code);
      await fsp.rename(from, to);
    }) as FsOps['rename']; // test stub with the subset of the signature used
    return { ops: { rename }, calls: () => calls };
  }

  it('retries EBUSY with exponential back-off and then succeeds', async () => {
    const delays: number[] = [];
    const { ops, calls } = flaky(['EBUSY', 'EBUSY', 'EBUSY']);
    const fs = new NodeFileSystem({
      retry: { attempts: 5, baseMs: 10 },
      ops,
      delay: (ms) => {
        delays.push(ms);
        return Promise.resolve();
      },
    });
    await fsp.writeFile(join(tmp.path, 'a'), 'A');
    const r = await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'));
    expect(r.ok).toBe(true);
    expect(calls()).toBe(4);
    expect(delays).toEqual([10, 20, 40]);
  });

  it('gives up after `attempts` and reports a retryable Io error', async () => {
    const delays: number[] = [];
    const { ops, calls } = flaky(Array<string>(10).fill('EBUSY'));
    const fs = new NodeFileSystem({
      retry: { attempts: 3, baseMs: 5 },
      ops,
      delay: (ms) => {
        delays.push(ms);
        return Promise.resolve();
      },
    });
    const r = await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'));
    expect(calls()).toBe(3);
    expect(delays).toEqual([5, 10]);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(!r.ok && r.error.retryable).toBe(true);
  });

  it('caps the back-off at 2 s', async () => {
    const delays: number[] = [];
    const { ops } = flaky(Array<string>(10).fill('EBUSY'));
    const fs = new NodeFileSystem({
      retry: { attempts: 6, baseMs: 500 },
      ops,
      delay: (ms) => {
        delays.push(ms);
        return Promise.resolve();
      },
    });
    await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'));
    expect(delays).toEqual([500, 1000, 2000, 2000, 2000]);
  });

  it('retries EPERM on win32 only', async () => {
    const noDelay = (): Promise<void> => Promise.resolve();
    const win = flaky(['EPERM', 'EPERM']);
    await fsp.writeFile(join(tmp.path, 'a'), 'A');
    const winFs = new NodeFileSystem({
      platform: 'win32',
      retry: { attempts: 4, baseMs: 1 },
      ops: win.ops,
      delay: noDelay,
    });
    expect((await winFs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'))).ok).toBe(true);
    expect(win.calls()).toBe(3);

    const lin = flaky(['EPERM', 'EPERM']);
    const linFs = new NodeFileSystem({
      platform: 'linux',
      retry: { attempts: 4, baseMs: 1 },
      ops: lin.ops,
      delay: noDelay,
    });
    const r = await linFs.rename(join(tmp.path, 'b'), join(tmp.path, 'c'));
    expect(lin.calls()).toBe(1);
    expect(!r.ok && r.error.retryable).toBe(false);
  });

  it('does not retry permanent errors', async () => {
    const { ops, calls } = flaky(['ENOENT']);
    const fs = new NodeFileSystem({ retry: { attempts: 5, baseMs: 1 }, ops });
    const r = await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'));
    expect(calls()).toBe(1);
    expect(!r.ok && r.error.code).toBe('NotFound');
  });

  it('retries the rename step of writeFileAtomic', async () => {
    const { ops, calls } = flaky(['EBUSY']);
    const fs = new NodeFileSystem({
      retry: { attempts: 3, baseMs: 1 },
      ops,
      delay: () => Promise.resolve(),
    });
    const p = join(tmp.path, 'x');
    expect((await fs.writeFileAtomic(p, 'ok')).ok).toBe(true);
    expect(calls()).toBe(2);
    expect(await fsp.readFile(p, 'utf8')).toBe('ok');
  });

  it('stops retrying when cancelled during the back-off', async () => {
    const c = new AbortController();
    const { ops, calls } = flaky(Array<string>(10).fill('EBUSY'));
    const fs = new NodeFileSystem({
      retry: { attempts: 10, baseMs: 1 },
      ops,
      delay: () => {
        c.abort();
        return Promise.resolve();
      },
    });
    const r = await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'), { signal: c.signal });
    expect(calls()).toBe(1);
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('uses platform defaults and clamps a bad policy', async () => {
    const { ops, calls } = flaky(Array<string>(20).fill('EBUSY'));
    const fs = new NodeFileSystem({
      platform: 'win32',
      ops,
      delay: () => Promise.resolve(),
    });
    await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'));
    expect(calls()).toBe(6);
    const clamp = flaky(Array<string>(20).fill('EBUSY'));
    const one = new NodeFileSystem({ retry: { attempts: 0, baseMs: -1 }, ops: clamp.ops });
    await one.rename(join(tmp.path, 'a'), join(tmp.path, 'b'));
    expect(clamp.calls()).toBe(1);
  });

  it('retries with the real (unref) timer by default', async () => {
    const { ops, calls } = flaky(['EBUSY']);
    const fs = new NodeFileSystem({ retry: { attempts: 2, baseMs: 1 }, ops });
    await fsp.writeFile(join(tmp.path, 'a'), 'A');
    expect((await fs.rename(join(tmp.path, 'a'), join(tmp.path, 'b'))).ok).toBe(true);
    expect(calls()).toBe(2);
  });
});

describe('cancellation and timeouts', () => {
  const fs = new NodeFileSystem();

  it('returns Cancelled without touching the disk when already aborted', async () => {
    const signal = AbortSignal.abort();
    const p = join(tmp.path, 'f');
    for (const r of [
      await fs.writeFileAtomic(p, 'x', { signal }),
      await fs.readFile(p, { signal }),
      await fs.stat(p, { signal }),
      await fs.readDir(tmp.path, { signal }),
      await fs.mkdirp(join(tmp.path, 'd'), { signal }),
      await fs.remove(p, { recursive: true }, { signal }),
      await fs.realpath(tmp.path, { signal }),
      await fs.rename(p, `${p}2`, { signal }),
      await fs.appendFile(p, 'x', { signal }),
    ]) {
      expect(!r.ok && r.error.code).toBe('Cancelled');
    }
    expect(await listDir(tmp.path)).toEqual([]);
  });

  it('maps a deadline to Timeout', async () => {
    const r = await fs.readFile(join(tmp.path, 'x'), { timeoutMs: 0 });
    expect(!r.ok && r.error.code).toBe('Timeout');
  });

  it('aborts an in-flight read', async () => {
    const c = new AbortController();
    const slow = new NodeFileSystem({
      ops: {
        readFile: ((_p: string, o: { signal: AbortSignal }) =>
          new Promise((_resolve, reject) => {
            o.signal.addEventListener('abort', () => {
              reject(Object.assign(new Error('aborted'), { name: 'AbortError' }));
            });
          })) as unknown as FsOps['readFile'], // test stub: only the signal is used
      },
    });
    const pending = slow.readFile(join(tmp.path, 'x'), { signal: c.signal });
    c.abort();
    const r = await pending;
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });
});
