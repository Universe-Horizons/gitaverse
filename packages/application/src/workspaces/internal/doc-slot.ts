/**
 * `DocumentSlot`: one versioned JSON document over `DocumentStorePort` with optimistic
 * concurrency, corrupt-document quarantine and external-change reload. It is the persistence
 * building block of every workspaces document (the same rules as `AppStateService`).
 */
import type { z } from 'zod';

import {
  type AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort } from '@git-averse/ports';

import { abortedError, fail, invalid, sameJson } from './errors.js';

/** Optimistic-concurrency retries before a write gives up with `Stale`. */
const MAX_WRITE_ATTEMPTS = 6;

/** Documents carry their schema version at the top level. */
export interface Versioned {
  readonly schemaVersion: number;
}

/** Construction options of {@link DocumentSlot}. */
export interface DocumentSlotOptions<T extends Versioned> {
  readonly store: DocumentStorePort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Store document name (see `DocumentStorePort` naming rules). */
  readonly name: string;
  /** Short label used in messages (`keybindings`, `profiles`). */
  readonly label: string;
  readonly schema: z.ZodType<T, z.ZodTypeDef, unknown>;
  /** The empty document (defaults), also used after a quarantine. */
  readonly empty: () => T;
  /** The `schemaVersion` this build writes; newer stored documents are left untouched. */
  readonly currentVersion: number;
}

/**
 * - Writes are serialised per slot; the in-memory copy is replaced only after a successful write.
 * - On `Stale` the document is re-read (another instance won) and the mutation re-applied.
 * - A document that fails validation is copied to `<name>.corrupt-<time>` and the slot falls back
 *   to defaults; the failure is reported once by {@link load} as `ParseError`.
 * - A document with a newer `schemaVersion`, or one the store cannot parse as JSON, blocks writes
 *   (`Unsupported` / `ParseError`) so it is never overwritten.
 */
export class DocumentSlot<T extends Versioned> {
  readonly #o: DocumentSlotOptions<T>;
  readonly #log: Logger;
  #value: T;
  #version: number | null = null;
  #blocked: AppError | undefined;
  #queue: Promise<unknown> = Promise.resolve();
  #watch: Release | undefined;
  #disposed = false;

  constructor(options: DocumentSlotOptions<T>) {
    this.#o = options;
    this.#log = options.logger.child({ module: 'workspaces', document: options.label });
    this.#value = options.empty();
  }

  /** The current in-memory document. */
  get value(): T {
    return this.#value;
  }

  /**
   * Reads the document from the store.
   *
   * @returns whether the in-memory value changed; Err `Io` on read failures, `ParseError` /
   * `Unsupported` when the stored document was unusable (the slot then holds defaults).
   */
  load(o?: CallOptions): AsyncResult<boolean> {
    return this.#enqueue(() => this.#read(o));
  }

  /**
   * Calls `onExternal(changed)` after the stored document changed (also by other processes) and
   * was re-read. `changed` is false when the re-read value equals the in-memory one.
   */
  watch(onExternal: (changed: boolean, error: AppError | undefined) => void): void {
    if (this.#watch !== undefined || this.#disposed) return;
    this.#watch = this.#o.store.watch(this.#o.name, () => {
      void this.#enqueue(async () => {
        const r = await this.#read();
        if (this.#disposed) return ok(false);
        if (r.ok) onExternal(r.value, undefined);
        else onExternal(true, r.error);
        return r;
      });
    });
  }

  /** Stops watching. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    this.#watch?.release();
    this.#watch = undefined;
  }

  /**
   * Applies `fn` to the current document and stores the result (validated with the schema).
   *
   * @returns whether anything changed; Err from `fn`, `InvalidArgument` when the result violates
   * the schema, `Stale` after repeated write conflicts, `Cancelled`, or the blocking error.
   */
  update(fn: (doc: T) => Result<T>, o?: CallOptions): AsyncResult<boolean> {
    return this.#enqueue(async () => {
      for (let attempt = 0; attempt < MAX_WRITE_ATTEMPTS; attempt++) {
        const cancelled = abortedError(o);
        if (cancelled !== undefined) return err(cancelled);
        if (this.#blocked !== undefined) return err(this.#blocked);
        const current = this.#value;
        const proposed = fn(current);
        if (!proposed.ok) return proposed;
        if (sameJson(current, proposed.value)) return ok(false);
        const validated = this.#o.schema.safeParse(proposed.value);
        if (!validated.success) {
          return err(
            invalid('invalid-document', 'The {label} document is not valid: {reason}', {
              label: this.#o.label,
              reason: validated.error.issues[0]?.message ?? 'unknown',
            }),
          );
        }
        const written = await this.#o.store.write(this.#o.name, validated.data, this.#version, o);
        if (written.ok) {
          this.#value = validated.data;
          this.#version = written.value;
          return ok(true);
        }
        if (written.error.code !== 'Stale') return written;
        this.#log.debug('workspaces write stale; reloading', { attempt });
        this.#version = -1; // force the re-read to take the stored document
        const reread = await this.#read(o);
        if (!reread.ok) return reread;
      }
      return err(
        fail('Stale', 'stale', 'The saved {label} keeps changing; try again.', {
          label: this.#o.label,
        }),
      );
    });
  }

  #enqueue<R>(fn: () => AsyncResult<R>): AsyncResult<R> {
    const run = this.#queue.then(fn);
    this.#queue = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  async #read(o?: CallOptions): AsyncResult<boolean> {
    const { store, name, label, schema, currentVersion } = this.#o;
    const read = await store.read(name, o);
    if (!read.ok) {
      if (read.error.code === 'ParseError') this.#blocked = read.error;
      return read;
    }
    const stored = read.value;
    if (stored === null) {
      const changed = this.#blocked !== undefined || !sameJson(this.#value, this.#o.empty());
      this.#blocked = undefined;
      this.#value = this.#o.empty();
      this.#version = null;
      return ok(changed);
    }
    if (stored.version === this.#version && this.#blocked === undefined) return ok(false);
    this.#blocked = undefined;

    const version = versionOf(stored.doc);
    if (version !== undefined && version > currentVersion) {
      this.#blocked = fail(
        'Unsupported',
        'newer-document',
        'The saved {label} was written by a newer version of the application.',
        { label },
      );
      return err(this.#blocked);
    }
    const parsed = schema.safeParse(stored.doc);
    if (!parsed.success) {
      const error = fail(
        'ParseError',
        'corrupt-document',
        'The saved {label} is invalid: {reason}',
        {
          label,
          reason: parsed.error.issues[0]?.message ?? 'unknown',
        },
      );
      const backup = `${name}.corrupt-${String(this.#o.clock.now())}`;
      const w = await store.write(backup, stored.doc, null, o);
      this.#log.warn('workspaces document corrupt; using defaults', {
        backup: w.ok ? backup : undefined,
        backupFailed: w.ok ? undefined : w.error.code,
      });
      this.#value = this.#o.empty();
      this.#version = stored.version;
      return err(error);
    }
    const changed = !sameJson(this.#value, parsed.data);
    this.#value = parsed.data;
    this.#version = stored.version;
    return ok(changed);
  }
}

function versionOf(doc: unknown): number | undefined {
  if (typeof doc !== 'object' || doc === null || Array.isArray(doc)) return undefined;
  const v: unknown = Reflect.get(doc, 'schemaVersion');
  return typeof v === 'number' ? v : undefined;
}
