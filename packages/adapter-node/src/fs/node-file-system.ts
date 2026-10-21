/** `FileSystemPort` on `node:fs/promises`. */
import * as fsp from 'node:fs/promises';
import { basename, dirname, join } from 'node:path';

import { err, ok, type AppError, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { DirEntry, FileKind, FileStat, FileSystemPort, Platform } from '@git-averse/ports';

import { callScope, sleep } from '../internal/call-scope.js';
import { errnoCode, fsError, isAbortError, type FsOp } from '../internal/node-errors.js';

import { fromNativePath, toNativePath } from './long-path.js';

/** The subset of `node:fs/promises` the adapter uses; replaceable in tests to inject failures. */
export interface FsOps {
  readonly readFile: typeof fsp.readFile;
  readonly open: typeof fsp.open;
  readonly rename: typeof fsp.rename;
  readonly unlink: typeof fsp.unlink;
  readonly stat: typeof fsp.stat;
  readonly lstat: typeof fsp.lstat;
  readonly readdir: typeof fsp.readdir;
  readonly mkdir: typeof fsp.mkdir;
  readonly rm: typeof fsp.rm;
  readonly rmdir: typeof fsp.rmdir;
  readonly realpath: typeof fsp.realpath;
  readonly access: typeof fsp.access;
}

const liveOps: FsOps = {
  readFile: fsp.readFile,
  open: fsp.open,
  rename: fsp.rename,
  unlink: fsp.unlink,
  stat: fsp.stat,
  lstat: fsp.lstat,
  readdir: fsp.readdir,
  mkdir: fsp.mkdir,
  rm: fsp.rm,
  rmdir: fsp.rmdir,
  realpath: fsp.realpath,
  access: fsp.access,
};

/** Retry policy for transient errors: `attempts` in total, waiting `baseMs × 2^(n-1)` (≤ 2 s). */
export interface RetryPolicy {
  readonly attempts: number;
  readonly baseMs: number;
}

/** Options of {@link NodeFileSystem}. */
export interface NodeFileSystemOptions {
  /** Defaults: 6 attempts / 20 ms on Windows, 3 attempts / 10 ms elsewhere. */
  readonly retry?: RetryPolicy;
  /** Test seam: the platform whose rules apply (long paths, retryable codes). */
  readonly platform?: Platform;
  /** Test seam: replaces individual `fs/promises` functions. */
  readonly ops?: Partial<FsOps>;
  /** Test seam: the back-off wait. */
  readonly delay?: (ms: number, signal: AbortSignal) => Promise<void>;
}

/** Retried everywhere: the resource is temporarily unavailable. */
const transientEverywhere: ReadonlySet<string> = new Set(['EBUSY', 'EAGAIN', 'EMFILE', 'ENFILE']);
/**
 * Retried on Windows only: virus scanners, the search indexer and pending deletes make
 * `EPERM`/`EACCES`/`ENOTEMPTY` transient there (they are permanent on POSIX).
 */
const transientWin32: ReadonlySet<string> = new Set(['EPERM', 'EACCES', 'ENOTEMPTY']);

const maxBackoffMs = 2000;
const utf8 = new TextDecoder('utf-8');
const utf8Encoder = new TextEncoder();

function toKind(s: {
  isFile(): boolean;
  isDirectory(): boolean;
  isSymbolicLink(): boolean;
}): FileKind {
  if (s.isFile()) return 'file';
  if (s.isDirectory()) return 'directory';
  if (s.isSymbolicLink()) return 'symlink';
  return 'other';
}

function bytesView(b: Uint8Array): Uint8Array {
  return new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
}

let tmpCounter = 0;

/**
 * Asynchronous file system with atomic writes and Windows hardening.
 *
 * - `writeFileAtomic` writes a hidden sibling temporary file, fsyncs it, renames it over the
 *   target (keeping the target's permission bits) and fsyncs the directory on POSIX; on any
 *   failure the temporary file is removed, so no partial file remains.
 * - Transient errors (`EBUSY`, and on Windows `EPERM`/`EACCES`/`ENOTEMPTY`) are retried with
 *   exponential back-off; the final error is `Io` with `retryable: true` when still transient.
 * - On Windows, absolute paths of 248 characters or more get the `\\?\` prefix.
 *
 * Cancellation: `o.signal` / `o.timeoutMs` are checked before each step and between retries
 * (`Cancelled` / `Timeout`); `readFile` aborts the read itself. A rename that has started is
 * never interrupted.
 */
export class NodeFileSystem implements FileSystemPort {
  readonly #platform: Platform;
  readonly #ops: FsOps;
  readonly #retry: RetryPolicy;
  readonly #delay: (ms: number, signal: AbortSignal) => Promise<void>;

  constructor(opts: NodeFileSystemOptions = {}) {
    const p = opts.platform ?? process.platform;
    this.#platform = p === 'win32' || p === 'darwin' ? p : 'linux';
    this.#ops = { ...liveOps, ...opts.ops };
    const fallback =
      this.#platform === 'win32' ? { attempts: 6, baseMs: 20 } : { attempts: 3, baseMs: 10 };
    const retry = opts.retry ?? fallback;
    this.#retry = {
      attempts: Math.max(1, Math.floor(retry.attempts)),
      baseMs: Math.max(0, retry.baseMs),
    };
    this.#delay = opts.delay ?? sleep;
  }

  /** @returns Err with `NotFound` when the file does not exist, `Io` otherwise. */
  readFile(path: string, o?: CallOptions): AsyncResult<Uint8Array> {
    return this.#run('read', path, o, async (signal) =>
      bytesView(await this.#ops.readFile(this.#native(path), { signal })),
    );
  }

  /** UTF-8 text; a BOM is stripped and invalid sequences become U+FFFD. */
  async readText(path: string, o?: CallOptions): AsyncResult<string> {
    const r = await this.readFile(path, o);
    return r.ok ? ok(utf8.decode(r.value)) : r;
  }

  /** Atomic replace via temporary sibling + rename; parent directories must exist. */
  writeFileAtomic(path: string, data: Uint8Array | string, o?: CallOptions): AsyncResult<void> {
    const bytes = typeof data === 'string' ? utf8Encoder.encode(data) : data;
    const target = this.#native(path);
    const tmp = join(dirname(target), `.${basename(target)}.${process.pid}.${++tmpCounter}.tmp`);
    return this.#run('write', path, o, async (signal) => {
      const mode = await this.#existingMode(target);
      const handle = await this.#withRetry(signal, () => this.#ops.open(tmp, 'wx', mode));
      try {
        try {
          await handle.writeFile(bytes);
          await handle.sync();
        } finally {
          await handle.close();
        }
        throwIfSignalled(signal);
        await this.#withRetry(signal, () => this.#ops.rename(tmp, target));
      } catch (e: unknown) {
        await this.#ops.unlink(tmp).catch(() => undefined);
        throw e;
      }
      await this.#syncDir(dirname(target));
    });
  }

  /** Metadata following symbolic links; `null` when the path (or a link's target) is missing. */
  stat(path: string, o?: CallOptions): AsyncResult<FileStat | null> {
    return this.#run('stat', path, o, async () => {
      try {
        const s = await this.#ops.stat(this.#native(path));
        return {
          kind: toKind(s),
          size: s.size,
          mtimeMs: s.mtimeMs,
          mode: this.#platform === 'win32' ? 0 : s.mode & 0o7777,
        };
      } catch (e: unknown) {
        const code = errnoCode(e);
        if (code === 'ENOENT' || code === 'ENOTDIR') return null;
        throw e;
      }
    });
  }

  /** Directory entries (kinds do not follow links). */
  readDir(path: string, o?: CallOptions): AsyncResult<readonly DirEntry[]> {
    return this.#run('readDir', path, o, async () => {
      const entries = await this.#ops.readdir(this.#native(path), { withFileTypes: true });
      return entries.map((d): DirEntry => ({ name: d.name, kind: toKind(d) }));
    });
  }

  /** Creates `path` and missing parents; succeeds when it exists as a directory. */
  mkdirp(path: string, o?: CallOptions): AsyncResult<void> {
    return this.#run('mkdir', path, o, async () => {
      await this.#ops.mkdir(this.#native(path), { recursive: true });
    });
  }

  /** Removes a file or directory (a non-empty directory needs `recursive`); missing is success. */
  remove(path: string, opts: { readonly recursive: boolean }, o?: CallOptions): AsyncResult<void> {
    const target = this.#native(path);
    return this.#run('remove', path, o, async () => {
      let isDir: boolean;
      try {
        isDir = (await this.#ops.lstat(target)).isDirectory();
      } catch (e: unknown) {
        if (errnoCode(e) === 'ENOENT') return;
        throw e;
      }
      if (opts.recursive) await this.#ops.rm(target, { recursive: true, force: true });
      else if (isDir) await this.#ops.rmdir(target);
      else await this.#ops.unlink(target);
    });
  }

  /** Canonical absolute path with links resolved. */
  realpath(path: string, o?: CallOptions): AsyncResult<string> {
    const native = this.#native(path);
    return this.#run('realpath', path, o, async () => {
      const resolved = await this.#ops.realpath(native);
      // Only strip a prefix this adapter added; a caller-supplied `\\?\` path stays verbatim.
      return native === path ? resolved : fromNativePath(resolved, this.#platform);
    });
  }

  /** Renames `from` to `to`, replacing a file at `to`. */
  rename(from: string, to: string, o?: CallOptions): AsyncResult<void> {
    return this.#run('rename', from, o, async () => {
      await this.#ops.rename(this.#native(from), this.#native(to));
    });
  }

  /** True when the path exists; any failure reads as `false`. */
  async exists(path: string, o?: CallOptions): Promise<boolean> {
    if (o?.signal?.aborted === true) return false;
    try {
      await this.#ops.access(this.#native(path));
      return true;
    } catch {
      return false;
    }
  }

  /**
   * Appends `data` to a file (created when missing) and fsyncs it before resolving. Not part
   * of `FileSystemPort`: `JsonFileDocumentStore` uses it for durable line logs.
   */
  appendFile(path: string, data: Uint8Array | string, o?: CallOptions): AsyncResult<void> {
    const bytes = typeof data === 'string' ? utf8Encoder.encode(data) : data;
    return this.#run('append', path, o, async (signal) => {
      const handle = await this.#withRetry(signal, () => this.#ops.open(this.#native(path), 'a'));
      try {
        await handle.writeFile(bytes);
        await handle.datasync();
      } finally {
        await handle.close();
      }
    });
  }

  #native(path: string): string {
    return toNativePath(path, this.#platform);
  }

  async #existingMode(target: string): Promise<number> {
    if (this.#platform === 'win32') return 0o666;
    try {
      return (await this.#ops.stat(target)).mode & 0o7777;
    } catch {
      return 0o666;
    }
  }

  /** fsync of the directory makes the rename durable on POSIX; unsupported on Windows. */
  async #syncDir(dir: string): Promise<void> {
    if (this.#platform === 'win32') return;
    try {
      const handle = await this.#ops.open(dir, 'r');
      try {
        await handle.sync();
      } finally {
        await handle.close();
      }
    } catch {
      // Durability of the directory entry is best effort (some file systems refuse fsync on
      // directories); the data itself was already synced.
    }
  }

  #isTransient(e: unknown): boolean {
    const code = errnoCode(e);
    if (code === undefined) return false;
    return (
      transientEverywhere.has(code) || (this.#platform === 'win32' && transientWin32.has(code))
    );
  }

  async #withRetry<T>(signal: AbortSignal, fn: () => Promise<T>): Promise<T> {
    for (let attempt = 1; ; attempt++) {
      throwIfSignalled(signal);
      try {
        return await fn();
      } catch (e: unknown) {
        if (attempt >= this.#retry.attempts || !this.#isTransient(e)) throw e;
        const wait = Math.min(maxBackoffMs, this.#retry.baseMs * 2 ** (attempt - 1));
        await this.#delay(wait, signal);
      }
    }
  }

  /** Runs one operation with retries, mapping exceptions and aborts to `Err`. */
  async #run<T>(
    op: FsOp,
    path: string,
    o: CallOptions | undefined,
    fn: (signal: AbortSignal) => Promise<T>,
  ): AsyncResult<T> {
    const scope = callScope(o);
    try {
      const early = scope.aborted();
      if (early !== undefined) return err(early);
      // writeFileAtomic and appendFile retry their individual steps; everything else as a whole.
      const value =
        op === 'write' || op === 'append'
          ? await fn(scope.signal)
          : await this.#withRetry(scope.signal, () => fn(scope.signal));
      return ok(value);
    } catch (e: unknown) {
      const aborted = scope.aborted();
      if (aborted !== undefined && (isAbortError(e) || e instanceof SignalledError)) {
        return err(aborted);
      }
      return err(this.#convert(e, op, path));
    } finally {
      scope.release();
    }
  }

  #convert(e: unknown, op: FsOp, path: string): AppError {
    return fsError(e, op, path, this.#isTransient(e) || undefined);
  }
}

/** Internal marker thrown between steps when the call's signal has aborted. */
class SignalledError extends Error {}

function throwIfSignalled(signal: AbortSignal): void {
  if (signal.aborted) throw new SignalledError('aborted');
}
