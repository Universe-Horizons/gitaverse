/**
 * Versioned document storage for settings, journals and caches (architecture.md §7). Documents
 * are JSON values addressed by a flat name (`settings`, `undo-journal/<repoId>`).
 */
import type { AsyncResult, CallOptions, Release } from '@git-averse/kernel';

/** A stored document and its version (incremented on every successful write, starting at 1). */
export interface VersionedDocument {
  /** Untrusted JSON data: callers validate it (zod) before use. */
  readonly doc: unknown;
  readonly version: number;
}

/**
 * Persists JSON documents with optimistic concurrency and append-only line logs.
 *
 * Names contain only `[A-Za-z0-9._/-]`, no `..` segments and no leading `/`; anything else is
 * `InvalidArgument`.
 */
export interface DocumentStorePort {
  /**
   * @returns `null` when the document does not exist; Err with `ParseError` when it is not valid
   * JSON, `Io` on read failures.
   */
  read(name: string, o?: CallOptions): AsyncResult<VersionedDocument | null>;
  /**
   * Writes `doc` atomically when the stored version equals `expectedVersion` (`null`: the
   * document must not exist yet).
   *
   * @returns the new version; Err with `Stale` when the stored version differs (another writer
   * won), `InvalidArgument` when `doc` is not JSON-serialisable.
   */
  write(
    name: string,
    doc: unknown,
    expectedVersion: number | null,
    o?: CallOptions,
  ): AsyncResult<number>;
  /** Calls `cb` after the document changed, including changes by other processes. */
  watch(name: string, cb: () => void): Release;
  /**
   * Appends one line to a line log, creating it when needed; the write is durable (fsynced)
   * when it resolves.
   *
   * @returns Err with `InvalidArgument` when `line` contains `\n` or `\r`.
   */
  appendLine(name: string, line: string, o?: CallOptions): AsyncResult<void>;
  /**
   * Lines of a line log in append order; empty when it does not exist. A torn last line (crash
   * during append) is dropped.
   */
  readLines(name: string, o?: CallOptions): AsyncResult<readonly string[]>;
}
