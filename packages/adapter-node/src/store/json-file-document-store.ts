/**
 * `DocumentStorePort` over JSON files: `<dir>/<name>.json` holds `{ "version": n, "doc": ... }`
 * and `<dir>/<name>.jsonl` holds a line log.
 */
import { join } from 'node:path';

import {
  AppError,
  err,
  invariant,
  ok,
  type AsyncResult,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type {
  DocumentStorePort,
  FileSystemPort,
  FileWatcherPort,
  VersionedDocument,
  WatchBatch,
} from '@git-averse/ports';

import { NodeFileSystem } from '../fs/node-file-system.js';
import { invalidArgument } from '../internal/node-errors.js';

const segmentPattern = /^[A-Za-z0-9._-]+$/;

/** True for a valid document or log name (see `DocumentStorePort`). */
export function isValidDocumentName(name: string): boolean {
  if (name === '' || name.startsWith('/') || name.endsWith('/')) return false;
  return name.split('/').every((s) => s !== '.' && s !== '..' && segmentPattern.test(s));
}

function invalidName(name: string): AppError {
  return invalidArgument(
    'error.store.invalidName',
    'Invalid document name "{name}": use letters, digits, ".", "_", "-" and "/" segments.',
    { name },
  );
}

function parseError(name: string, reason: string, cause?: unknown): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.store.corrupt',
      fallback: 'The stored document "{name}" is unreadable: {reason}',
      params: { name, reason },
    },
    details: { name },
    cause,
  });
}

function stale(name: string, expected: number | null, actual: number | null): AppError {
  return AppError.create({
    code: 'Stale',
    message: {
      key: 'error.store.stale',
      fallback: 'The document "{name}" was changed by another writer.',
      params: { name },
    },
    details: { name, expectedVersion: expected, actualVersion: actual },
  });
}

/** Parses the stored envelope. */
function decodeEnvelope(name: string, text: string): Result<VersionedDocument> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (e: unknown) {
    return err(parseError(name, 'not valid JSON', e));
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    return err(parseError(name, 'not a document envelope'));
  }
  const version: unknown = (parsed as Record<string, unknown>)['version']; // non-null object
  if (typeof version !== 'number' || !Number.isSafeInteger(version) || version < 1) {
    return err(parseError(name, 'missing or invalid version'));
  }
  if (!('doc' in parsed)) return err(parseError(name, 'missing doc'));
  const doc: unknown = (parsed as Record<string, unknown>)['doc']; // checked above
  return ok({ doc, version });
}

type Fingerprint = string;

/**
 * Versioned JSON documents and append-only line logs in `dir`.
 *
 * - Writes go through `fs.writeFileAtomic`, so a crash leaves the old or the new document.
 * - Optimistic concurrency: `write` compares `expectedVersion` with the stored version under a
 *   per-name lock (exact within this process; across processes the window is one read + rename).
 * - `appendLine` is durable when it resolves (fsynced append through `NodeFileSystem`; with
 *   another `FileSystemPort` the log is rewritten atomically). A torn last line left by a crash
 *   is dropped by `readLines` and cut off before the next append.
 * - `watch` notifies after writes through this store and, when a `FileWatcherPort` is given,
 *   after external changes (de-duplicated by version / size, so our own writes notify once).
 */
export class JsonFileDocumentStore implements DocumentStorePort {
  readonly #dir: string;
  readonly #fs: FileSystemPort;
  readonly #watcher: FileWatcherPort | undefined;
  readonly #locks = new Map<string, Promise<unknown>>();
  readonly #listeners = new Map<string, Set<() => void>>();
  readonly #fingerprints = new Map<string, Fingerprint>();
  readonly #cleanLogs = new Set<string>();
  #external: { release: Release | undefined; cancelled: boolean } | undefined;

  constructor(dir: string, fs: FileSystemPort, watcher?: FileWatcherPort) {
    this.#dir = dir;
    this.#fs = fs;
    this.#watcher = watcher;
  }

  /**
   * @returns `null` when missing; Err with `ParseError` for a corrupt file, `InvalidArgument`
   * for a bad name, `Io` on read failures.
   */
  async read(name: string, o?: CallOptions): AsyncResult<VersionedDocument | null> {
    if (!isValidDocumentName(name)) return err(invalidName(name));
    return this.#readDoc(name, o);
  }

  /**
   * @returns the new version; Err with `Stale` when the stored version is not
   * `expectedVersion`, `InvalidArgument` for a bad name or a value JSON cannot represent.
   */
  write(
    name: string,
    doc: unknown,
    expectedVersion: number | null,
    o?: CallOptions,
  ): AsyncResult<number> {
    if (!isValidDocumentName(name)) return Promise.resolve(err(invalidName(name)));
    const encoded = encodeDoc(doc);
    if (!encoded.ok) return Promise.resolve(encoded);
    return this.#serial(name, async () => {
      const current = await this.#readDoc(name, o);
      if (!current.ok) return current;
      const actual = current.value?.version ?? null;
      if (actual !== expectedVersion) return err(stale(name, expectedVersion, actual));
      const version = (actual ?? 0) + 1;
      const path = this.#docPath(name);
      const dir = await this.#fs.mkdirp(parentOf(path), o);
      if (!dir.ok) return dir;
      const written = await this.#fs.writeFileAtomic(
        path,
        `{"version":${String(version)},"doc":${encoded.value}}\n`,
        o,
      );
      if (!written.ok) return written;
      await this.#changed(name);
      return ok(version);
    });
  }

  /** Calls `cb` after `name` (document or line log) changed; release to stop. */
  watch(name: string, cb: () => void): Release {
    invariant(isValidDocumentName(name), `invalid document name "${name}"`);
    let set = this.#listeners.get(name);
    if (set === undefined) {
      set = new Set();
      this.#listeners.set(name, set);
      void this.#fingerprintOf(name).then((fp) => {
        if (!this.#fingerprints.has(name)) this.#fingerprints.set(name, fp);
      });
    }
    // A wrapper per registration, so the same callback can be registered twice.
    const entry = (): void => {
      cb();
    };
    set.add(entry);
    this.#ensureExternalWatch();
    let released = false;
    return {
      release: () => {
        if (released) return;
        released = true;
        const s = this.#listeners.get(name);
        s?.delete(entry);
        if (s?.size === 0) {
          this.#listeners.delete(name);
          this.#fingerprints.delete(name);
        }
        if (this.#listeners.size === 0) this.#stopExternalWatch();
      },
    };
  }

  /** @returns Err with `InvalidArgument` when `line` contains `\n` or `\r`, or for a bad name. */
  appendLine(name: string, line: string, o?: CallOptions): AsyncResult<void> {
    if (!isValidDocumentName(name)) return Promise.resolve(err(invalidName(name)));
    if (/[\r\n]/.test(line)) {
      return Promise.resolve(
        err(invalidArgument('error.store.lineBreak', 'A log line must not contain line breaks.')),
      );
    }
    return this.#serial(name, async () => {
      const path = this.#logPath(name);
      const dir = await this.#fs.mkdirp(parentOf(path), o);
      if (!dir.ok) return dir;
      const fs = this.#fs;
      if (fs instanceof NodeFileSystem) {
        if (!this.#cleanLogs.has(name)) {
          const repaired = await this.#repairTornTail(path, o);
          if (!repaired.ok) return repaired;
          this.#cleanLogs.add(name);
        }
        const appended = await fs.appendFile(path, `${line}\n`, o);
        if (!appended.ok) return appended;
      } else {
        const existing = await this.#readLogText(path, o);
        if (!existing.ok) return existing;
        const written = await fs.writeFileAtomic(
          path,
          `${completeLines(existing.value)}${line}\n`,
          o,
        );
        if (!written.ok) return written;
      }
      await this.#changed(name);
      return ok(undefined);
    });
  }

  /** Lines in append order; `[]` when the log does not exist; a torn last line is dropped. */
  async readLines(name: string, o?: CallOptions): AsyncResult<readonly string[]> {
    if (!isValidDocumentName(name)) return err(invalidName(name));
    const text = await this.#readLogText(this.#logPath(name), o);
    if (!text.ok) return text;
    const complete = completeLines(text.value);
    if (complete === '') return ok([]);
    return ok(complete.slice(0, -1).split('\n'));
  }

  #docPath(name: string): string {
    return join(this.#dir, ...name.split('/')) + '.json';
  }

  #logPath(name: string): string {
    return join(this.#dir, ...name.split('/')) + '.jsonl';
  }

  async #readDoc(name: string, o?: CallOptions): AsyncResult<VersionedDocument | null> {
    const text = await this.#fs.readText(this.#docPath(name), o);
    if (!text.ok) return text.error.code === 'NotFound' ? ok(null) : text;
    return decodeEnvelope(name, text.value);
  }

  async #readLogText(path: string, o?: CallOptions): AsyncResult<string> {
    const text = await this.#fs.readText(path, o);
    if (!text.ok) return text.error.code === 'NotFound' ? ok('') : text;
    return text;
  }

  /** Cuts a torn last line (no trailing LF) so the next append starts on a fresh line. */
  async #repairTornTail(path: string, o?: CallOptions): AsyncResult<void> {
    const text = await this.#readLogText(path, o);
    if (!text.ok) return text;
    if (text.value === '' || text.value.endsWith('\n')) return ok(undefined);
    return this.#fs.writeFileAtomic(path, completeLines(text.value), o);
  }

  /** Runs `fn` after every earlier operation on `key` settled. */
  #serial<T>(key: string, fn: () => Promise<T>): Promise<T> {
    const previous = this.#locks.get(key) ?? Promise.resolve();
    const run = previous.then(fn, fn);
    const tail = run.then(
      () => undefined,
      () => undefined,
    );
    this.#locks.set(key, tail);
    void tail.then(() => {
      if (this.#locks.get(key) === tail) this.#locks.delete(key);
    });
    return run;
  }

  async #fingerprintOf(name: string): Promise<Fingerprint> {
    const doc = await this.#readDoc(name);
    const docPart = doc.ok ? `v${String(doc.value?.version ?? 0)}` : 'v?';
    const log = await this.#fs.stat(this.#logPath(name));
    const logPart = log.ok ? `l${String(log.value?.size ?? 0)}` : 'l?';
    return `${docPart}:${logPart}`;
  }

  /** Records our own change (called under the name's lock) and notifies listeners once. */
  async #changed(name: string): Promise<void> {
    if (!this.#listeners.has(name)) return;
    this.#fingerprints.set(name, await this.#fingerprintOf(name));
    this.#notify(name);
  }

  #notify(name: string): void {
    for (const cb of [...(this.#listeners.get(name) ?? [])]) cb();
  }

  #ensureExternalWatch(): void {
    if (this.#watcher === undefined || this.#external !== undefined) return;
    const state: { release: Release | undefined; cancelled: boolean } = {
      release: undefined,
      cancelled: false,
    };
    this.#external = state;
    const watcher = this.#watcher;
    // A function read, so the check after each await is not narrowed away.
    const cancelled = (): boolean => state.cancelled;
    void (async () => {
      const dir = await this.#fs.mkdirp(this.#dir);
      if (!dir.ok || cancelled()) return;
      const real = await this.#fs.realpath(this.#dir);
      const roots = real.ok && real.value !== this.#dir ? [this.#dir, real.value] : [this.#dir];
      const r = await watcher.watchWorktree(this.#dir, { ignore: [] }, (batch) => {
        void this.#onExternal(batch, roots);
      });
      if (!r.ok) return;
      if (cancelled()) r.value.release();
      else state.release = r.value;
    })();
  }

  #stopExternalWatch(): void {
    const state = this.#external;
    this.#external = undefined;
    if (state === undefined) return;
    state.cancelled = true;
    state.release?.release();
  }

  async #onExternal(batch: WatchBatch, roots: readonly string[]): Promise<void> {
    const candidates = new Set<string>();
    if (batch.overflow) {
      for (const name of this.#listeners.keys()) candidates.add(name);
    } else {
      for (const p of batch.paths) {
        const name = nameFromPath(p, roots);
        if (name !== undefined && this.#listeners.has(name)) candidates.add(name);
      }
    }
    for (const name of candidates) {
      // Under the name's lock: an echo of our own write sees the fingerprint it already set.
      await this.#serial(name, async () => {
        const fp = await this.#fingerprintOf(name);
        if (!this.#listeners.has(name) || this.#fingerprints.get(name) === fp) return;
        this.#fingerprints.set(name, fp);
        this.#notify(name);
      });
    }
  }
}

function encodeDoc(doc: unknown): Result<string> {
  let text: unknown;
  try {
    text = JSON.stringify(doc);
  } catch (e: unknown) {
    return err(
      AppError.create({
        code: 'InvalidArgument',
        message: { key: 'error.store.notJson', fallback: 'The document is not JSON-serialisable.' },
        cause: e,
      }),
    );
  }
  // JSON.stringify returns undefined for undefined, functions and symbols at the top level.
  if (typeof text !== 'string') {
    return err(invalidArgument('error.store.notJson', 'The document is not JSON-serialisable.'));
  }
  return ok(text);
}

/** Text up to and including the last LF ('' when there is none). */
function completeLines(text: string): string {
  const end = text.lastIndexOf('\n');
  return end < 0 ? '' : text.slice(0, end + 1);
}

function parentOf(path: string): string {
  return join(path, '..');
}

/** The document name a changed file belongs to, or undefined (temporary files, other files). */
function nameFromPath(path: string, roots: readonly string[]): string | undefined {
  const p = path.replace(/\\/g, '/');
  for (const root of roots) {
    const r = root.replace(/\\/g, '/');
    const prefix = r.endsWith('/') ? r : `${r}/`;
    if (!p.startsWith(prefix)) continue;
    const m = /^(.*)\.jsonl?$/.exec(p.slice(prefix.length));
    const name = m?.[1];
    if (name !== undefined && isValidDocumentName(name)) return name;
  }
  return undefined;
}
