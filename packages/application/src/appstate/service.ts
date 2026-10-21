import type { z } from 'zod';

import {
  AppError,
  EventBus,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort } from '@git-averse/ports';

import { migrateDocument } from './migrations.js';
import {
  FAVOURITES_CAP,
  RECENTS_CAP,
  REPO_UI_CAP,
  TABS_CAP,
  appStateKeys,
  appStateSchemas,
  defaultPerRepoUiState,
  documentNames,
  emptyDocs,
  pathKey,
  perRepoUiStateSchema,
  trimTrailingSeparators,
  type AppStateDocs,
  type AppStateKey,
  type FavouriteRepo,
  type OpenTab,
  type PerRepoUiState,
  type RecentRepo,
} from './model.js';

/** Events of {@link AppStateService}. */
export interface AppStateEvents {
  'appstate.changed': { readonly keys: readonly AppStateKey[] };
}

/** Optimistic-concurrency retries before a write gives up with `Stale`. */
const MAX_WRITE_ATTEMPTS = 6;

type Docs = { -readonly [K in AppStateKey]: AppStateDocs[K] };

const invalid = (fallback: string, params?: Record<string, string | number>): AppError =>
  AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.appstate.invalid',
      fallback,
      ...(params === undefined ? {} : { params }),
    },
  });

/** The document schema of `key`, typed by the key's document type. */
function schemaFor<K extends AppStateKey>(key: K): z.ZodType<Docs[K], z.ZodTypeDef, unknown> {
  // appStateSchemas[key] parses exactly Docs[K]; TypeScript cannot correlate the two lookups.
  return appStateSchemas[key] as unknown as z.ZodType<Docs[K], z.ZodTypeDef, unknown>;
}

function sameJson(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

function aborted(o: CallOptions | undefined): AppError | undefined {
  return o?.signal?.aborted === true ? AppError.cancelled() : undefined;
}

function validPath(path: string): Result<string> {
  if (path.trim() === '') return err(invalid('A repository path must not be empty.'));
  return ok(trimTrailingSeparators(path));
}

/**
 * Persisted application state over a {@link DocumentStorePort}: recent and favourite repositories,
 * open tabs and per-repository UI state (Repository + Memento patterns).
 *
 * - Each key is its own versioned document (`documentNames`). The in-memory copy is replaced
 *   only after a successful write, so a failed write leaves state unchanged.
 * - Writes are serialised per service and use the store's optimistic concurrency: on `Stale`
 *   the key is re-read (picking up another instance's change) and the mutation is re-applied.
 * - Other instances' changes (store `watch`) reload the key and emit `appstate.changed`.
 * - Documents are validated with zod and upgraded through numbered migrations. A document that
 *   fails validation is copied to `<name>.corrupt-<time>`, the key falls back to defaults and
 *   {@link load} reports `ParseError` (the service remains usable). A document written by a newer
 *   build is left untouched (`Unsupported`) and writes to that key are refused.
 *   A document the store cannot even parse as JSON is reported as `ParseError` and also blocks
 *   writes to that key: `DocumentStorePort` offers no way to replace a document whose version
 *   is unknown.
 *
 * Mutations made before {@link load} work on defaults and reconcile through the retry on `Stale`.
 * Call {@link dispose} to stop watching the store.
 */
export class AppStateService {
  /** `appstate.changed` fires after every state change, local or external. */
  readonly events = new EventBus<AppStateEvents>();

  readonly #store: DocumentStorePort;
  readonly #clock: ClockPort;
  readonly #log: Logger;
  #docs: Docs = emptyDocs();
  readonly #versions: Record<AppStateKey, number | null> = {
    recents: null,
    favourites: null,
    tabs: null,
    repoUi: null,
  };
  /** Keys whose stored document must not be overwritten, with the reason. */
  readonly #blocked = new Map<AppStateKey, AppError>();
  #queue: Promise<unknown> = Promise.resolve();
  #watchers: Release[] = [];
  #disposed = false;

  constructor(store: DocumentStorePort, clock: ClockPort, logger: Logger) {
    this.#store = store;
    this.#clock = clock;
    this.#log = logger.child({ module: 'appstate' });
  }

  /**
   * Reads every document (migrating and validating it) and starts watching the store.
   *
   * @returns Err `Cancelled` when aborted, `Io` on read failures, `ParseError` / `Unsupported`
   * when some documents were unusable (the other keys are loaded and the service works).
   */
  load(o?: CallOptions): AsyncResult<void> {
    return this.#enqueue(async () => {
      const changed: AppStateKey[] = [];
      let firstProblem: AppError | undefined;
      for (const key of appStateKeys) {
        const cancelled = aborted(o);
        if (cancelled !== undefined) return err(cancelled);
        const r = await this.#readKey(key, o);
        if (r.ok) {
          if (r.value) changed.push(key);
        } else if (r.error.code === 'ParseError' || r.error.code === 'Unsupported') {
          firstProblem ??= r.error;
          changed.push(key);
        } else {
          return err(r.error);
        }
      }
      this.#startWatching();
      this.#emit(changed);
      return firstProblem === undefined ? ok(undefined) : err(firstProblem);
    });
  }

  /** Stops watching the store and drops listeners. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    for (const w of this.#watchers) w.release();
    this.#watchers = [];
    this.events.clear();
  }

  /** Recently opened repositories, most recent first (F-019, F-021). */
  readonly recents = {
    list: (): readonly RecentRepo[] => this.#docs.recents.items,
    /**
     * Moves (or adds) `path` to the front and stamps the time; clears `missing`. The previous
     * alias is kept unless `alias` is given (an empty string clears it). Capped at
     * {@link RECENTS_CAP}.
     */
    touch: (path: string, alias?: string, o?: CallOptions): AsyncResult<void> => {
      const p = validPath(path);
      if (!p.ok) return Promise.resolve(p);
      const key = pathKey(p.value);
      return this.#mutate(
        'recents',
        (doc) => {
          const existing = doc.items.find((r) => pathKey(r.path) === key);
          const nextAlias = alias ?? existing?.alias;
          const entry: RecentRepo = {
            path: p.value,
            ...(nextAlias === undefined || nextAlias === '' ? {} : { alias: nextAlias }),
            lastOpenedAt: this.#clock.now(),
            missing: false,
          };
          const rest = doc.items.filter((r) => pathKey(r.path) !== key);
          return ok({ ...doc, items: [entry, ...rest].slice(0, RECENTS_CAP) });
        },
        o,
      );
    },
    remove: (path: string, o?: CallOptions): AsyncResult<void> => {
      const key = pathKey(path);
      return this.#mutate(
        'recents',
        (doc) => ok({ ...doc, items: doc.items.filter((r) => pathKey(r.path) !== key) }),
        o,
      );
    },
    /** Flags `path` as not found on disk; unknown paths are ignored. */
    markMissing: (path: string, o?: CallOptions): AsyncResult<void> => {
      const key = pathKey(path);
      return this.#mutate(
        'recents',
        (doc) =>
          ok({
            ...doc,
            items: doc.items.map((r) => (pathKey(r.path) === key ? { ...r, missing: true } : r)),
          }),
        o,
      );
    },
  };

  /** Favourite repositories in the order they were added (F-021). */
  readonly favourites = {
    list: (): readonly FavouriteRepo[] => this.#docs.favourites.items,
    /** Adds `path`; adding an existing favourite keeps its position. */
    add: (path: string, o?: CallOptions): AsyncResult<void> => {
      const p = validPath(path);
      if (!p.ok) return Promise.resolve(p);
      const key = pathKey(p.value);
      return this.#mutate(
        'favourites',
        (doc) => {
          if (doc.items.some((f) => pathKey(f.path) === key)) return ok(doc);
          if (doc.items.length >= FAVOURITES_CAP) {
            return err(invalid('At most {max} favourites are supported.', { max: FAVOURITES_CAP }));
          }
          return ok({
            ...doc,
            items: [...doc.items, { path: p.value, addedAt: this.#clock.now() }],
          });
        },
        o,
      );
    },
    remove: (path: string, o?: CallOptions): AsyncResult<void> => {
      const key = pathKey(path);
      return this.#mutate(
        'favourites',
        (doc) => ok({ ...doc, items: doc.items.filter((f) => pathKey(f.path) !== key) }),
        o,
      );
    },
  };

  /** Open repository tabs in display order (F-020). */
  readonly tabs = {
    list: (): readonly OpenTab[] => this.#docs.tabs.items,
    /**
     * Replaces all tabs. They are sorted by `order` (stable) and renumbered `0..n-1`; two tabs
     * for the same path, an empty path or more than {@link TABS_CAP} tabs are `InvalidArgument`.
     */
    set: (tabs: readonly OpenTab[], o?: CallOptions): AsyncResult<void> => {
      if (tabs.length > TABS_CAP) {
        return Promise.resolve(
          err(invalid('At most {max} tabs are supported.', { max: TABS_CAP })),
        );
      }
      const seen = new Set<string>();
      const normalised: OpenTab[] = [];
      for (const t of tabs) {
        const p = validPath(t.repoPath);
        if (!p.ok) return Promise.resolve(p);
        const key = pathKey(p.value);
        if (seen.has(key)) {
          return Promise.resolve(
            err(invalid('The tab for {path} appears twice.', { path: p.value })),
          );
        }
        seen.add(key);
        // Built explicitly so an `alias: undefined` from a caller does not linger in memory
        // (JSON drops it on disk; the two copies must stay identical).
        normalised.push({
          repoPath: p.value,
          ...(t.alias === undefined ? {} : { alias: t.alias }),
          ...(t.worktreeGroup === undefined ? {} : { worktreeGroup: t.worktreeGroup }),
          order: t.order,
        });
      }
      const sorted = normalised
        .map((t, index) => ({ t, index }))
        .sort((a, b) => a.t.order - b.t.order || a.index - b.index)
        .map(({ t }, order) => ({ ...t, order }));
      return this.#mutate('tabs', (doc) => ok({ ...doc, items: sorted }), o);
    },
  };

  /** Per-repository UI state keyed by `repoKey` (repository id or path) (F-003/5/6/7). */
  readonly repoUi = {
    /** The saved state, or the defaults for an unknown repository. */
    get: (repoKey: string): PerRepoUiState =>
      this.#docs.repoUi.repos.find((r) => r.key === repoKey)?.state ?? defaultPerRepoUiState(),
    /** Merges `patch` (properties that are `undefined` are ignored) into the saved state. */
    update: (
      repoKey: string,
      patch: Partial<PerRepoUiState>,
      o?: CallOptions,
    ): AsyncResult<void> => {
      if (repoKey === '') {
        return Promise.resolve(err(invalid('A repository key must not be empty.')));
      }
      return this.#mutate(
        'repoUi',
        (doc) => {
          const current =
            doc.repos.find((r) => r.key === repoKey)?.state ?? defaultPerRepoUiState();
          // Untyped callers may pass undefined values; those entries are dropped.
          const defined = Object.fromEntries(
            Object.entries<unknown>(patch).filter(([, v]) => v !== undefined),
          );
          const merged = perRepoUiStateSchema.safeParse({ ...current, ...defined });
          if (!merged.success) {
            return err(
              invalid('The value is not valid: {reason}', {
                reason: merged.error.issues[0]?.message ?? 'unknown',
              }),
            );
          }
          const state = merged.data;
          const index = doc.repos.findIndex((r) => r.key === repoKey);
          const repos =
            index === -1
              ? [...doc.repos, { key: repoKey, state }]
              : doc.repos.map((r, i) => (i === index ? { key: repoKey, state } : r));
          return ok({ ...doc, repos: repos.slice(-REPO_UI_CAP) });
        },
        o,
      );
    },
  };

  #enqueue<T>(fn: () => AsyncResult<T>): AsyncResult<T> {
    const run = this.#queue.then(fn);
    this.#queue = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  #emit(keys: readonly AppStateKey[]): void {
    if (keys.length === 0 || this.#disposed) return;
    try {
      this.events.emit('appstate.changed', { keys });
    } catch (e: unknown) {
      // A throwing listener is a defect in the listener; it must not break persistence.
      this.#log.error('appstate listener threw', { error: String(e) });
    }
  }

  #startWatching(): void {
    if (this.#watchers.length > 0 || this.#disposed) return;
    for (const key of appStateKeys) {
      this.#watchers.push(
        this.#store.watch(documentNames[key], () => {
          void this.#enqueue(async () => {
            const r = await this.#readKey(key);
            if (r.ok) {
              if (r.value) this.#emit([key]);
            } else {
              this.#log.warn('appstate reload failed', { key, code: r.error.code });
              this.#emit([key]);
            }
            return ok(undefined);
          });
        }),
      );
    }
  }

  #setDoc<K extends AppStateKey>(key: K, doc: Docs[K]): void {
    this.#docs = { ...this.#docs, [key]: doc };
  }

  /**
   * Reads `key` from the store into memory.
   *
   * @returns whether the in-memory state changed; Err for read failures and unusable documents.
   */
  async #readKey(key: AppStateKey, o?: CallOptions): AsyncResult<boolean> {
    const name = documentNames[key];
    const read = await this.#store.read(name, o);
    if (!read.ok) {
      if (read.error.code === 'ParseError') this.#blocked.set(key, read.error);
      return read;
    }
    const stored = read.value;
    if (stored === null) {
      const wasBlocked = this.#blocked.delete(key);
      const changed = wasBlocked || !sameJson(this.#docs[key], emptyDocs()[key]);
      this.#setDoc(key, emptyDocs()[key]);
      this.#versions[key] = null;
      return ok(changed);
    }
    if (stored.version === this.#versions[key] && !this.#blocked.has(key)) return ok(false);
    this.#blocked.delete(key);

    const migrated = migrateDocument(key, stored.doc);
    if (!migrated.ok) {
      if (migrated.error.code === 'Unsupported') this.#blocked.set(key, migrated.error);
      else await this.#quarantine(key, stored.doc, stored.version, migrated.error, o);
      return migrated;
    }
    const parsed = schemaFor(key).safeParse(migrated.value.doc);
    if (!parsed.success) {
      const error = AppError.create({
        code: 'ParseError',
        message: {
          key: 'error.appstate.invalid-document',
          fallback: 'The saved {key} is invalid: {reason}',
          params: { key, reason: parsed.error.issues[0]?.message ?? 'unknown' },
        },
        details: { key },
      });
      await this.#quarantine(key, stored.doc, stored.version, error, o);
      return err(error);
    }
    this.#setDoc(key, parsed.data);
    this.#versions[key] = stored.version;
    if (migrated.value.migrated) {
      await this.#persistUpgrade(key, name, stored.doc, migrated.value.fromVersion, o);
    }
    return ok(true);
  }

  /** Copies an unusable document aside and resets the key to defaults (writes then replace it). */
  async #quarantine(
    key: AppStateKey,
    raw: unknown,
    version: number,
    reason: AppError,
    o?: CallOptions,
  ): Promise<void> {
    const backup = `${documentNames[key]}.corrupt-${String(this.#clock.now())}`;
    const w = await this.#store.write(backup, raw, null, o);
    this.#log.warn('appstate document corrupt; using defaults', {
      key,
      backup: w.ok ? backup : undefined,
      backupFailed: w.ok ? undefined : w.error.code,
      code: reason.code,
      reason: reason.message.params?.['reason'] ?? reason.message.fallback,
    });
    this.#setDoc(key, emptyDocs()[key]);
    this.#versions[key] = version;
  }

  /** Keeps the pre-migration document as a backup, then stores the upgraded one. Best effort. */
  async #persistUpgrade(
    key: AppStateKey,
    name: string,
    original: unknown,
    fromVersion: number,
    o?: CallOptions,
  ): Promise<void> {
    const backup = `${name}.v${String(fromVersion)}.bak`;
    const b = await this.#store.write(backup, original, null, o);
    if (!b.ok && b.error.code !== 'Stale') {
      this.#log.warn('appstate pre-migration backup failed', { key, code: b.error.code });
    }
    const w = await this.#store.write(name, this.#docs[key], this.#versions[key], o);
    if (w.ok) this.#versions[key] = w.value;
    else this.#log.warn('appstate migration not persisted', { key, code: w.error.code });
  }

  #mutate<K extends AppStateKey>(
    key: K,
    fn: (doc: Docs[K]) => Result<Docs[K]>,
    o?: CallOptions,
  ): AsyncResult<void> {
    return this.#enqueue(async () => {
      const name = documentNames[key];
      for (let attempt = 0; attempt < MAX_WRITE_ATTEMPTS; attempt++) {
        const cancelled = aborted(o);
        if (cancelled !== undefined) return err(cancelled);
        const blocked = this.#blocked.get(key);
        if (blocked !== undefined) return err(blocked);
        const current = this.#docs[key];
        const proposed = fn(current);
        if (!proposed.ok) return proposed;
        if (sameJson(current, proposed.value)) return ok(undefined);
        const validated = schemaFor(key).safeParse(proposed.value);
        if (!validated.success) {
          return err(
            invalid('The value is not valid: {reason}', {
              reason: validated.error.issues[0]?.message ?? 'unknown',
            }),
          );
        }
        const written = await this.#store.write(name, validated.data, this.#versions[key], o);
        if (written.ok) {
          this.#setDoc(key, validated.data);
          this.#versions[key] = written.value;
          this.#emit([key]);
          return ok(undefined);
        }
        if (written.error.code !== 'Stale') return written;
        this.#log.debug('appstate write stale; reloading', { key, attempt });
        // Force a re-read even when the version we hold looks current.
        this.#versions[key] = -1;
        const reread = await this.#readKey(key, o);
        if (!reread.ok) return reread;
        if (reread.value) this.#emit([key]);
      }
      return err(
        AppError.create({
          code: 'Stale',
          message: {
            key: 'error.appstate.stale',
            fallback: 'The saved {key} keeps changing; try again.',
            params: { key },
          },
          details: { key },
        }),
      );
    });
  }
}
