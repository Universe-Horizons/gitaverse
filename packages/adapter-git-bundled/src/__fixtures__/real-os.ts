/** Minimal real OS ports for the integration tests (copied pattern from git-cli-exec). */
import { stat } from 'node:fs/promises';
import { delimiter } from 'node:path';

import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { EnvPort, FileSystemPort, Platform } from '@git-averse/ports';

export function realEnv(vars: Readonly<Record<string, string>>): EnvPort {
  const platform: Platform =
    process.platform === 'win32' || process.platform === 'darwin' ? process.platform : 'linux';
  return {
    platform,
    cpuCount: 4,
    get: (name) => vars[name],
    homeDir: vars['HOME'] ?? '',
    appDataDir: '',
    tmpDir: '',
    pathSeparator: delimiter === ';' ? ';' : ':',
    inherited: vars,
  };
}

function unsupported(): AsyncResult<never> {
  return Promise.resolve(
    err(AppError.create({ code: 'Unsupported', message: { key: 'test.fs', fallback: 'no' } })),
  );
}

/** Read-only real file system (enough for the locator). */
export const realFs: FileSystemPort = {
  readFile: unsupported,
  readText: unsupported,
  async stat(path) {
    try {
      const s = await stat(path);
      return ok({
        kind: s.isFile() ? 'file' : s.isDirectory() ? 'directory' : 'other',
        size: s.size,
        mtimeMs: s.mtimeMs,
        mode: s.mode & 0o777,
      } as const);
    } catch {
      return ok(null);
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
