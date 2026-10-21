/**
 * Per-session caches versioned by area generations (architecture.md §9.3).
 */
import type {
  Blob,
  ChangeArea,
  Commit,
  Diff,
  FileDiff,
  Generations,
  Oid,
  Ref,
  RepositoryOperationState,
  WorkingTreeStatus,
} from '@git-averse/domain';
import {
  ByteBoundedLru,
  Lru,
  SingleValueCache,
  ok,
  type AsyncResult,
  type ByteBudgetSlice,
} from '@git-averse/kernel';

import type { GenerationClock } from './generation-clock.js';

/**
 * The lazily loaded commit tier next to the columnar graph. Domain has no separate
 * `CommitDetails` record; a fully loaded `Commit` is exactly that.
 */
export type CommitDetails = Commit;

/** Values of the generation-checked single-value caches of {@link SessionCaches}. */
export interface SessionCacheValues {
  readonly refs: readonly Ref[];
  readonly status: WorkingTreeStatus;
  readonly opState: RepositoryOperationState;
}

/** Name of a generation-checked cache of {@link SessionCaches}. */
export type SessionCacheName = keyof SessionCacheValues;

/**
 * Areas each single-value cache depends on. Status also reports upstream tracking, the stash
 * count and the in-progress operation, so refs, stash and config changes invalidate it too.
 */
export const sessionCacheAreas: Readonly<Record<SessionCacheName, readonly ChangeArea[]>> = {
  refs: ['refs'],
  status: ['head', 'index', 'worktree', 'opState', 'refs', 'stash', 'config'],
  opState: ['opState'],
};

/**
 * Key prefix of diff and blob entries that depend on the index or the working tree (e.g.
 * `live:worktree:src/a.ts`). Such entries are dropped when `head`, `index` or `worktree`
 * change; every other key must name immutable objects (commit or blob ids) and stays cached.
 */
export const liveCacheKeyPrefix = 'live:';

const liveAreas: ReadonlySet<ChangeArea> = new Set<ChangeArea>(['head', 'index', 'worktree']);

/** Options of {@link SessionCaches}. */
export interface SessionCachesOptions {
  /** Capacity of the commit details LRU (default 512). */
  readonly detailsMax?: number;
}

/** Statistics of {@link SessionCaches}. */
export interface SessionCachesStats {
  readonly hits: number;
  readonly loads: number;
  /** Loads whose result was discarded because an area changed while they ran. */
  readonly casRejected: number;
}

/**
 * Caches of one session. Single-value caches are compare-and-set by area generation
 * (`load`); `diffs` and `blobs` share the session's slice of the global byte budget
 * (`ResourceGovernor`); `details` is count-bounded and keyed by immutable commit id.
 */
export class SessionCaches {
  readonly refs = new SingleValueCache<readonly Ref[], Generations>({
    areas: sessionCacheAreas.refs,
  });
  readonly status = new SingleValueCache<WorkingTreeStatus, Generations>({
    areas: sessionCacheAreas.status,
  });
  readonly opState = new SingleValueCache<RepositoryOperationState, Generations>({
    areas: sessionCacheAreas.opState,
  });
  readonly details: Lru<Oid, CommitDetails>;
  readonly diffs: ByteBoundedLru<string, Diff | FileDiff>;
  readonly blobs: ByteBoundedLru<string, Blob>;
  readonly #generations: GenerationClock;
  readonly #diffs: LiveKeyLru<Diff | FileDiff>;
  readonly #blobs: LiveKeyLru<Blob>;
  #hits = 0;
  #loads = 0;
  #casRejected = 0;

  constructor(
    generations: GenerationClock,
    slice: ByteBudgetSlice,
    opts: SessionCachesOptions = {},
  ) {
    this.#generations = generations;
    this.details = new Lru<Oid, CommitDetails>(opts.detailsMax ?? 512);
    this.#diffs = new LiveKeyLru<Diff | FileDiff>(slice, diffBytes);
    this.#blobs = new LiveKeyLru<Blob>(slice, blobBytes);
    this.diffs = this.#diffs;
    this.blobs = this.#blobs;
  }

  /** Hit, load and compare-and-set counters. */
  get stats(): SessionCachesStats {
    return { hits: this.#hits, loads: this.#loads, casRejected: this.#casRejected };
  }

  /**
   * Returns the cached `name` when none of its areas changed since it was stored; otherwise
   * runs `loader` and stores its value only if those areas are still unchanged afterwards. A
   * read that raced with a change is discarded and retried once; the retry's value is returned
   * even when it raced again (it is then not stored).
   *
   * @returns the loader's `Err` unchanged (nothing is cached).
   */
  async load<K extends SessionCacheName>(
    name: K,
    loader: () => AsyncResult<SessionCacheValues[K]>,
  ): AsyncResult<SessionCacheValues[K]> {
    // Each name maps to the cache holding that value type (see the fields above).
    const cache = this[name] as SingleValueCache<SessionCacheValues[K], Generations>;
    const areas = sessionCacheAreas[name];
    const hit = cache.get();
    if (hit !== undefined && !this.#generations.changedSince(hit.generations, areas)) {
      this.#hits++;
      return ok(hit.value);
    }
    for (let attempt = 0; ; attempt++) {
      const seen = this.#generations.current();
      this.#loads++;
      const result = await loader();
      if (!result.ok) return result;
      if (cache.setIfUnchanged(result.value, seen, this.#generations.current())) return result;
      this.#casRejected++;
      if (attempt >= 1) return result;
    }
  }

  /** Drops what depends on `areas`; immutable entries (by object id) are kept. */
  invalidate(areas: readonly ChangeArea[]): void {
    if (areas.length === 0) return;
    const changed = new Set(areas);
    const hits = (deps: readonly ChangeArea[]): boolean => deps.some((a) => changed.has(a));
    if (hits(sessionCacheAreas.refs)) this.refs.invalidate();
    if (hits(sessionCacheAreas.status)) this.status.invalidate();
    if (hits(sessionCacheAreas.opState)) this.opState.invalidate();
    if (areas.some((a) => liveAreas.has(a))) {
      this.#diffs.dropLive();
      this.#blobs.dropLive();
    }
  }

  /** Empties every cache and detaches the byte-bounded ones from their slice. Idempotent. */
  dispose(): void {
    this.refs.invalidate();
    this.status.invalidate();
    this.opState.invalidate();
    this.details.clear();
    this.diffs.dispose();
    this.blobs.dispose();
  }
}

/**
 * A byte-bounded LRU that remembers which of its keys are `live:` so they can be dropped by area
 * without scanning (the kernel cache does not expose its keys).
 */
class LiveKeyLru<V> extends ByteBoundedLru<string, V> {
  readonly #live: Set<string>;

  constructor(slice: ByteBudgetSlice, sizeOf: (value: V) => number, live = new Set<string>()) {
    super(slice, sizeOf, {
      onEvict: (key) => {
        live.delete(key);
      },
    });
    this.#live = live;
  }

  override set(key: string, value: V): boolean {
    const stored = super.set(key, value);
    if (stored && key.startsWith(liveCacheKeyPrefix)) this.#live.add(key);
    return stored;
  }

  override delete(key: string): boolean {
    this.#live.delete(key);
    return super.delete(key);
  }

  override clear(): void {
    this.#live.clear();
    super.clear();
  }

  /** Removes every `live:` entry. */
  dropLive(): void {
    for (const key of [...this.#live]) this.delete(key);
  }
}

/** Approximate retained size of a diff or file diff (UTF-16 text plus per-record overhead). */
export function diffBytes(value: Diff | FileDiff): number {
  if (!('hunks' in value)) {
    let bytes = 64;
    for (const file of value.files)
      bytes += 160 + (file.path.length + (file.origPath?.length ?? 0)) * 2;
    return bytes;
  }
  let bytes = 256 + (value.path.length + (value.origPath?.length ?? 0)) * 2;
  for (const hunk of value.hunks) {
    bytes += 64 + (hunk.header.section?.length ?? 0) * 2;
    for (const line of hunk.lines) bytes += 48 + line.text.length * 2;
  }
  return bytes;
}

/** Approximate retained size of a blob (its bytes plus the record). */
export function blobBytes(value: Blob): number {
  return 256 + value.bytes.byteLength;
}
