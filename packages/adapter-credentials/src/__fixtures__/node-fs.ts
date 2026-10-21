/**
 * Minimal real {@link FileSystemPort} for integration tests (`adapter-credentials` may not depend
 * on `adapter-node`).
 */
import * as fsp from 'node:fs/promises';

import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { DirEntry, FileKind, FileStat, FileSystemPort } from '@git-averse/ports';

const kindOf = (e: {
  isFile(): boolean;
  isDirectory(): boolean;
  isSymbolicLink(): boolean;
}): FileKind =>
  e.isFile() ? 'file' : e.isDirectory() ? 'directory' : e.isSymbolicLink() ? 'symlink' : 'other';

function fail(e: unknown) {
  const code = (e as { code?: string }).code;
  return err(
    AppError.create({
      code: code === 'ENOENT' ? 'NotFound' : 'Io',
      message: { key: 'error.fs', fallback: 'File system error.' },
      cause: e,
    }),
  );
}

async function wrap<T>(f: () => Promise<T>): AsyncResult<T> {
  try {
    return ok(await f());
  } catch (e: unknown) {
    return fail(e);
  }
}

export class NodeFs implements FileSystemPort {
  readFile(path: string) {
    return wrap(async () => new Uint8Array(await fsp.readFile(path)));
  }
  readText(path: string) {
    return wrap(async () => (await fsp.readFile(path, 'utf8')).replace(/^\uFEFF/, ''));
  }
  writeFileAtomic(path: string, data: Uint8Array | string) {
    return wrap(async () => {
      const tmp = `${path}.tmp-${String(process.pid)}`;
      await fsp.writeFile(tmp, data);
      await fsp.rename(tmp, path);
    });
  }
  stat(path: string): AsyncResult<FileStat | null> {
    return wrap(async () => {
      try {
        const s = await fsp.stat(path);
        return { kind: kindOf(s), size: s.size, mtimeMs: s.mtimeMs, mode: s.mode & 0o7777 };
      } catch (e: unknown) {
        if ((e as { code?: string }).code === 'ENOENT') return null;
        throw e;
      }
    });
  }
  readDir(path: string): AsyncResult<readonly DirEntry[]> {
    return wrap(async () =>
      (await fsp.readdir(path, { withFileTypes: true })).map((d) => ({
        name: d.name,
        kind: kindOf(d),
      })),
    );
  }
  mkdirp(path: string) {
    return wrap(async () => {
      await fsp.mkdir(path, { recursive: true, mode: 0o700 });
    });
  }
  remove(path: string, opts: { readonly recursive: boolean }) {
    return wrap(() => fsp.rm(path, { recursive: opts.recursive, force: true }));
  }
  realpath(path: string) {
    return wrap(() => fsp.realpath(path));
  }
  rename(from: string, to: string) {
    return wrap(() => fsp.rename(from, to));
  }
  async exists(path: string): Promise<boolean> {
    try {
      await fsp.access(path);
      return true;
    } catch {
      return false;
    }
  }
}
