/**
 * Minimal real OS ports for the integration tests (adapter-node may not be imported by
 * git-cli-engine tests; see real-spawner.ts): a wall/monotonic clock, an `EnvPort` over a fixed
 * variable map and the read-only part of `FileSystemPort` (what discovery and the
 * operation-state reader use). Adapted from git-cli-exec's test fixture.
 */
import { readFile, stat } from 'node:fs/promises';
import { delimiter } from 'node:path';
import { performance } from 'node:perf_hooks';

import { AppError, err, ok, type AsyncResult, type Release } from '@git-averse/kernel';
import type { ClockPort, EnvPort, FileStat, FileSystemPort, Platform } from '@git-averse/ports';

export class RealClock implements ClockPort {
  now(): number {
    return Date.now();
  }
  monotonic(): number {
    return performance.now();
  }
  setTimeout(fn: () => void, ms: number): Release {
    const t = setTimeout(fn, ms);
    return {
      release: () => {
        clearTimeout(t);
      },
    };
  }
  setInterval(fn: () => void, ms: number): Release {
    const t = setInterval(fn, ms);
    return {
      release: () => {
        clearInterval(t);
      },
    };
  }
}

export function realEnv(vars: Readonly<Record<string, string>>): EnvPort {
  const platform: Platform =
    process.platform === 'win32' || process.platform === 'darwin' ? process.platform : 'linux';
  return {
    platform,
    cpuCount: 4,
    get: (name) => {
      if (platform !== 'win32') return vars[name];
      const k = Object.keys(vars).find((x) => x.toUpperCase() === name.toUpperCase());
      return k === undefined ? undefined : vars[k];
    },
    homeDir: vars['HOME'] ?? '',
    appDataDir: '',
    tmpDir: '',
    pathSeparator: delimiter === ';' ? ';' : ':',
    inherited: vars,
  };
}

function unsupported(): AsyncResult<never> {
  return Promise.resolve(
    err(
      AppError.create({
        code: 'Unsupported',
        message: { key: 'test.fs', fallback: 'not in test fs' },
      }),
    ),
  );
}

function fsError(e: unknown): AppError {
  const code = (e as { code?: string }).code;
  return AppError.create({
    code: code === 'ENOENT' ? 'NotFound' : 'Io',
    message: { key: 'test.fs.error', fallback: String(code) },
  });
}

/** Read-only real file system (enough for `GitLocator`, discovery and operation state). */
export const realFs: FileSystemPort = {
  async readFile(path) {
    try {
      return ok(new Uint8Array(await readFile(path)));
    } catch (e: unknown) {
      return err(fsError(e));
    }
  },
  async readText(path) {
    try {
      return ok(await readFile(path, 'utf8'));
    } catch (e: unknown) {
      return err(fsError(e));
    }
  },
  async stat(path) {
    try {
      const s = await stat(path);
      const st: FileStat = {
        kind: s.isFile() ? 'file' : s.isDirectory() ? 'directory' : 'other',
        size: s.size,
        mtimeMs: s.mtimeMs,
        mode: s.mode & 0o777,
      };
      return ok(st);
    } catch (e: unknown) {
      const code = (e as { code?: string }).code;
      return code === 'ENOENT' || code === 'ENOTDIR' ? ok(null) : err(fsError(e));
    }
  },
  async exists(path) {
    try {
      await stat(path);
      return true;
    } catch {
      return false;
    }
  },
  writeFileAtomic: unsupported,
  readDir: unsupported,
  mkdirp: unsupported,
  remove: unsupported,
  realpath: unsupported,
  rename: unsupported,
};
