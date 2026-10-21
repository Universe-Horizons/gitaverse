/** In-memory {@link DocumentStorePort} with versioned writes and simulated external changes. */
import {
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type { DocumentStorePort, VersionedDocument } from '@git-averse/ports';

import { abortedErr, fakeErr, toAppError, type ErrorLike } from '../internal/errors.js';

/** The methods of {@link DocumentStorePort} that `failNext` can target. */
export type DocumentStoreOp = 'read' | 'write' | 'appendLine' | 'readLines';

interface Stored {
  /** Serialised JSON, so readers never share objects with writers. */
  readonly json: string;
  readonly version: number;
}

const validName = /^[A-Za-z0-9._/-]+$/;

/**
 * Documents are stored as JSON text: `read` returns a fresh copy, and a value that does not
 * survive `JSON.stringify` (functions, `undefined`, `BigInt`, cycles) is `InvalidArgument`.
 * Watchers are notified in a microtask after a change, like a file watcher would.
 */
export class InMemoryDocumentStore implements DocumentStorePort {
  readonly #docs = new Map<string, Stored>();
  readonly #logs = new Map<string, string[]>();
  /** Partial (torn) last line per log, dropped by `readLines`. */
  readonly #torn = new Map<string, string>();
  readonly #watchers = new Map<string, Set<() => void>>();
  readonly #failures = new Map<DocumentStoreOp, AppError[]>();
  readonly #writes: { readonly name: string; readonly version: number }[] = [];

  /** Successful writes (`write` and external changes), in order. */
  get writes(): readonly { readonly name: string; readonly version: number }[] {
    return this.#writes;
  }

  /** Makes the next call of `op` fail with `error`. */
  failNext(op: DocumentStoreOp, error: ErrorLike): void {
    const list = this.#failures.get(op) ?? [];
    list.push(toAppError(error, `store.${op}`));
    this.#failures.set(op, list);
  }

  /** Current version of `name`, or `null` when it does not exist. */
  version(name: string): number | null {
    return this.#docs.get(name)?.version ?? null;
  }

  /** Stores raw text as a document (e.g. invalid JSON, to exercise `ParseError`). */
  seedRaw(name: string, text: string, version = 1): void {
    this.#docs.set(name, { json: text, version });
  }

  /**
   * Another process changed (or with `null`, deleted) the document: the version is bumped
   * and watchers are notified.
   */
  simulateExternalChange(name: string, doc: unknown): void {
    if (doc === null) {
      this.#docs.delete(name);
    } else {
      const json = JSON.stringify(doc);
      const version = (this.#docs.get(name)?.version ?? 0) + 1;
      this.#docs.set(name, { json, version });
      this.#writes.push({ name, version });
    }
    this.#notify(name);
  }

  /** Appends an unterminated fragment, as a crash during `appendLine` would leave it. */
  simulateTornLine(name: string, fragment: string): void {
    this.#torn.set(name, fragment);
  }

  async read(name: string, o?: CallOptions): AsyncResult<VersionedDocument | null> {
    const pre = this.#begin('read', name, o);
    if (pre !== undefined) return pre;
    const stored = this.#docs.get(name);
    if (stored === undefined) return ok(null);
    try {
      const doc: unknown = JSON.parse(stored.json);
      return ok({ doc, version: stored.version });
    } catch (e: unknown) {
      if (!(e instanceof SyntaxError)) throw e;
      return fakeErr('ParseError', 'store.parse', 'The stored document is not valid JSON.', {
        name,
      });
    }
  }

  async write(
    name: string,
    doc: unknown,
    expectedVersion: number | null,
    o?: CallOptions,
  ): AsyncResult<number> {
    const pre = this.#begin('write', name, o);
    if (pre !== undefined) return pre;
    const current = this.#docs.get(name)?.version ?? null;
    if (current !== expectedVersion) {
      return fakeErr('Stale', 'store.stale', 'The document was changed by another writer.', {
        name,
        expectedVersion,
        currentVersion: current,
      });
    }
    const json = serialise(doc);
    if (json === undefined) {
      return fakeErr('InvalidArgument', 'store.notJson', 'The document is not JSON-serialisable.', {
        name,
      });
    }
    const version = (current ?? 0) + 1;
    this.#docs.set(name, { json, version });
    this.#writes.push({ name, version });
    this.#notify(name);
    return ok(version);
  }

  watch(name: string, cb: () => void): Release {
    const set = this.#watchers.get(name) ?? new Set<() => void>();
    this.#watchers.set(name, set);
    // A wrapper per registration so the same callback can be registered twice.
    const entry = (): void => {
      cb();
    };
    set.add(entry);
    return {
      release: () => {
        set.delete(entry);
      },
    };
  }

  async appendLine(name: string, line: string, o?: CallOptions): AsyncResult<void> {
    const pre = this.#begin('appendLine', name, o);
    if (pre !== undefined) return pre;
    if (line.includes('\n') || line.includes('\r')) {
      return fakeErr(
        'InvalidArgument',
        'store.lineBreak',
        'A log line must not contain line breaks.',
        {
          name,
        },
      );
    }
    // The next complete append supersedes a torn fragment (the real store truncates it first).
    this.#torn.delete(name);
    const lines = this.#logs.get(name) ?? [];
    lines.push(line);
    this.#logs.set(name, lines);
    return ok(undefined);
  }

  async readLines(name: string, o?: CallOptions): AsyncResult<readonly string[]> {
    const pre = this.#begin('readLines', name, o);
    if (pre !== undefined) return pre;
    return ok((this.#logs.get(name) ?? []).slice());
  }

  #begin(op: DocumentStoreOp, name: string, o: CallOptions | undefined): Result<never> | undefined {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    if (!isValidName(name)) {
      return fakeErr('InvalidArgument', 'store.name', 'Invalid document name.', { name });
    }
    const injected = this.#failures.get(op)?.shift();
    return injected === undefined ? undefined : { ok: false, error: injected };
  }

  #notify(name: string): void {
    const set = this.#watchers.get(name);
    if (set === undefined || set.size === 0) return;
    queueMicrotask(() => {
      for (const cb of [...set]) cb();
    });
  }
}

function isValidName(name: string): boolean {
  if (!validName.test(name) || name.startsWith('/')) return false;
  return !name.split('/').some((seg) => seg === '..' || seg === '');
}

function serialise(doc: unknown): string | undefined {
  try {
    // JSON.stringify returns undefined for undefined, functions and symbols.
    const json: string | undefined = JSON.stringify(doc);
    return json;
  } catch (e: unknown) {
    // Cycles and BigInt make JSON.stringify throw a TypeError.
    if (e instanceof TypeError) return undefined;
    throw e;
  }
}
