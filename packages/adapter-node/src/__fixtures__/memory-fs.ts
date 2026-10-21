/**
 * A minimal in-memory `FileSystemPort` (POSIX-style paths) for the document-store tests of the
 * non-Node fallback path. `@git-averse/testing`'s `InMemoryFileSystem` replaces it once M-09 lands.
 */
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { DirEntry, FileStat, FileSystemPort } from '@git-averse/ports';

const enc = new TextEncoder();
const dec = new TextDecoder();

function notFound(path: string): AppError {
  return AppError.create({
    code: 'NotFound',
    message: { key: 'error.fs.notFound', fallback: 'Path not found: {path}', params: { path } },
    details: { path },
  });
}

function norm(p: string): string {
  const parts: string[] = [];
  for (const s of p.split('/')) {
    if (s === '' || s === '.') continue;
    if (s === '..') parts.pop();
    else parts.push(s);
  }
  return `/${parts.join('/')}`;
}

export class MemoryFileSystem implements FileSystemPort {
  readonly files = new Map<string, Uint8Array>();
  readonly dirs = new Set<string>(['/']);
  writes = 0;
  failNextWrite: AppError | undefined;

  readFile(path: string): AsyncResult<Uint8Array> {
    const f = this.files.get(norm(path));
    return Promise.resolve(f === undefined ? err(notFound(path)) : ok(f));
  }

  async readText(path: string): AsyncResult<string> {
    const r = await this.readFile(path);
    return r.ok ? ok(dec.decode(r.value)) : r;
  }

  writeFileAtomic(path: string, data: Uint8Array | string): AsyncResult<void> {
    const p = norm(path);
    if (this.failNextWrite !== undefined) {
      const e = this.failNextWrite;
      this.failNextWrite = undefined;
      return Promise.resolve(err(e));
    }
    if (!this.dirs.has(norm(`${p}/..`))) return Promise.resolve(err(notFound(path)));
    this.writes++;
    this.files.set(p, typeof data === 'string' ? enc.encode(data) : data);
    return Promise.resolve(ok(undefined));
  }

  stat(path: string): AsyncResult<FileStat | null> {
    const p = norm(path);
    const f = this.files.get(p);
    if (f !== undefined)
      return Promise.resolve(ok({ kind: 'file', size: f.byteLength, mtimeMs: 0, mode: 0o644 }));
    if (this.dirs.has(p))
      return Promise.resolve(ok({ kind: 'directory', size: 0, mtimeMs: 0, mode: 0o755 }));
    return Promise.resolve(ok(null));
  }

  readDir(path: string): AsyncResult<readonly DirEntry[]> {
    const p = norm(path);
    const prefix = p === '/' ? '/' : `${p}/`;
    const out: DirEntry[] = [];
    for (const f of this.files.keys())
      if (f.startsWith(prefix) && !f.slice(prefix.length).includes('/'))
        out.push({ name: f.slice(prefix.length), kind: 'file' });
    return Promise.resolve(ok(out));
  }

  mkdirp(path: string): AsyncResult<void> {
    let p = norm(path);
    while (p !== '/') {
      this.dirs.add(p);
      p = norm(`${p}/..`);
    }
    return Promise.resolve(ok(undefined));
  }

  remove(path: string): AsyncResult<void> {
    this.files.delete(norm(path));
    return Promise.resolve(ok(undefined));
  }

  realpath(path: string): AsyncResult<string> {
    return Promise.resolve(ok(norm(path)));
  }

  rename(from: string, to: string): AsyncResult<void> {
    const f = this.files.get(norm(from));
    if (f === undefined) return Promise.resolve(err(notFound(from)));
    this.files.delete(norm(from));
    this.files.set(norm(to), f);
    return Promise.resolve(ok(undefined));
  }

  exists(path: string): Promise<boolean> {
    return Promise.resolve(this.files.has(norm(path)) || this.dirs.has(norm(path)));
  }
}
