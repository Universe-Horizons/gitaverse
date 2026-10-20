/**
 * File system port. Paths are native absolute paths (plain strings: the port is used for
 * repository files, application data and temporary files alike).
 */
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

/** Kind of a file system entry. */
export type FileKind = 'file' | 'directory' | 'symlink' | 'other';

/**
 * Metadata of a path. `stat` follows symbolic links, so `kind` is never `'symlink'` there; a
 * dangling link is reported as missing.
 */
export interface FileStat {
  readonly kind: FileKind;
  /** Size in bytes. */
  readonly size: number;
  /** Last modification, milliseconds since the Unix epoch. */
  readonly mtimeMs: number;
  /** POSIX permission bits (`0o755`); 0 where the platform has none. */
  readonly mode: number;
}

/** One entry of a directory listing; `kind` does not follow symbolic links. */
export interface DirEntry {
  readonly name: string;
  readonly kind: FileKind;
}

/**
 * Asynchronous file system access.
 *
 * Every method converts OS errors: `ENOENT` → `NotFound`, `EACCES`/`EPERM`/`EBUSY` and other
 * failures → `Io` (`retryable` for transient ones). `o.signal` aborts pending operations with
 * `Cancelled` where the OS allows it.
 */
export interface FileSystemPort {
  /** @returns Err with `NotFound` when the file does not exist. */
  readFile(path: string, o?: CallOptions): AsyncResult<Uint8Array>;
  /** Reads a UTF-8 file (a BOM is stripped; invalid sequences become U+FFFD). */
  readText(path: string, o?: CallOptions): AsyncResult<string>;
  /**
   * Writes via a temporary sibling file and rename, so readers see the old or the new content,
   * never a partial one. A `string` is written as UTF-8 without a BOM. Parent directories must
   * exist.
   */
  writeFileAtomic(path: string, data: Uint8Array | string, o?: CallOptions): AsyncResult<void>;
  /** @returns `null` when the path does not exist (not an error). */
  stat(path: string, o?: CallOptions): AsyncResult<FileStat | null>;
  /** Entries of a directory, excluding `.` and `..`, in no particular order. */
  readDir(path: string, o?: CallOptions): AsyncResult<readonly DirEntry[]>;
  /** Creates a directory and its missing parents; succeeds when it already exists. */
  mkdirp(path: string, o?: CallOptions): AsyncResult<void>;
  /** Removes a file or directory; succeeds when the path is already gone. */
  remove(path: string, opts: { readonly recursive: boolean }, o?: CallOptions): AsyncResult<void>;
  /** Canonical absolute path with symbolic links resolved. */
  realpath(path: string, o?: CallOptions): AsyncResult<string>;
  /** Renames `from` to `to`, replacing a file at `to`. */
  rename(from: string, to: string, o?: CallOptions): AsyncResult<void>;
  /** True when the path exists; every failure (including permission errors) reads as `false`. */
  exists(path: string, o?: CallOptions): Promise<boolean>;
}
