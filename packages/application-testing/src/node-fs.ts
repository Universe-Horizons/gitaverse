/**
 * A small `FileSystemPort` over `node:fs/promises` for sessions on real temporary repositories.
 * (`adapter-node` is not an allowed dependency of this package.)
 */
import {
  mkdir,
  readdir,
  readFile,
  realpath,
  rename,
  rm,
  rmdir,
  stat,
  writeFile,
} from 'node:fs/promises';

import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { DirEntry, FileStat, FileSystemPort } from '@git-averse/ports';

function fsError(e: unknown, path: string): AppError {
  const code = typeof e === 'object' && e !== null && 'code' in e ? String(e.code) : 'EIO';
  return AppError.create({
    code: code === 'ENOENT' ? 'NotFound' : 'Io',
    message: { key: 'testing.fs', fallback: 'file system failure' },
    details: { path, osCode: code },
  });
}

async function attempt<T>(path: string, fn: () => Promise<T>): AsyncResult<T> {
  try {
    return ok(await fn());
  } catch (e: unknown) {
    return err(fsError(e, path));
  }
}

/** Real file system access; errors are `NotFound` (ENOENT) or `Io`, never thrown. */
export const nodeFileSystem: FileSystemPort = {
  readFile: (p) => attempt(p, async () => new Uint8Array(await readFile(p))),
  readText: (p) => attempt(p, () => readFile(p, 'utf8')),
  writeFileAtomic: (p, data) =>
    attempt(p, async () => {
      await writeFile(`${p}.tmp`, data);
      await rename(`${p}.tmp`, p);
    }),
  stat: (p) =>
    attempt(p, async (): Promise<FileStat | null> => {
      try {
        const s = await stat(p);
        return {
          kind: s.isDirectory() ? 'directory' : s.isFile() ? 'file' : 'other',
          size: s.size,
          mtimeMs: s.mtimeMs,
          mode: s.mode & 0o777,
        };
      } catch (e: unknown) {
        if (typeof e === 'object' && e !== null && 'code' in e && e.code === 'ENOENT') return null;
        throw e;
      }
    }),
  readDir: (p) =>
    attempt(p, async (): Promise<readonly DirEntry[]> =>
      (await readdir(p, { withFileTypes: true })).map((d) => ({
        name: d.name,
        kind: d.isDirectory()
          ? 'directory'
          : d.isFile()
            ? 'file'
            : d.isSymbolicLink()
              ? 'symlink'
              : 'other',
      })),
    ),
  mkdirp: (p) =>
    attempt(p, async () => {
      await mkdir(p, { recursive: true });
    }),
  remove: (p, o) =>
    attempt(p, async () => {
      if (o.recursive) {
        await rm(p, { recursive: true, force: true });
        return;
      }
      // `rm` refuses a directory without `recursive`, even an empty one; `rmdir` removes an
      // empty directory and fails with ENOTEMPTY otherwise, as the port requires.
      const s = await stat(p).catch(() => null);
      if (s === null) return;
      if (s.isDirectory()) await rmdir(p);
      else await rm(p, { force: true });
    }),
  realpath: (p) => attempt(p, () => realpath(p)),
  rename: (from, to) => attempt(from, () => rename(from, to)),
  exists: async (p) => {
    try {
      await stat(p);
      return true;
    } catch {
      return false;
    }
  },
};
