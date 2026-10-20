/**
 * A global byte budget shared by weight (`ByteBudget`), its per-owner slices and the
 * byte-bounded LRU caches that live in a slice (architecture.md §9.3, §9.7).
 */
import { invariant } from './assert.js';
import type { Release } from './call-options.js';

/** Something holding bytes in a slice that can give them back on demand (a cache). */
export interface ByteConsumer {
  /** Bytes currently held. */
  readonly bytes: number;
  /**
   * Evicts entries, least valuable first, until at least one byte has been returned to the slice
   * through `slice.free`. A consumer whose `bytes` is positive must therefore free something:
   * zero-sized entries alone never satisfy a call.
   * @returns false when nothing could be freed.
   */
  evict(): boolean;
}

/**
 * One owner's share of a {@link ByteBudget}. `limit` is recomputed whenever any slice of the
 * budget is reserved, released or re-weighted, and the slice evicts from its consumers whenever
 * `used` would exceed `limit`. Invariant after every public call: `used <= limit`.
 */
export interface ByteBudgetSlice {
  readonly owner: string;
  readonly weight: number;
  /** Bytes currently allotted: ⌊total × weight / Σ weights⌋. */
  readonly limit: number;
  /** Bytes currently held by the slice's consumers. */
  readonly used: number;
  readonly released: boolean;
  /** Changes the weight; every slice of the budget is re-sized. */
  setWeight(weight: number): void;
  /** Registers a consumer that is asked to evict when bytes are needed. */
  attach(consumer: ByteConsumer): Release;
  /**
   * Reserves `bytes`, evicting from `requester` first and then from the largest other consumer.
   * @returns false (and reserves nothing) when `bytes` exceeds `limit` or eviction cannot free
   *   enough.
   */
  acquire(bytes: number, requester?: ByteConsumer): boolean;
  /** Returns `bytes` previously acquired. */
  free(bytes: number): void;
  /** Gives the slice back: its limit becomes 0 (consumers are emptied) and others grow. */
  release(): void;
}

function assertBytes(n: number, what: string): void {
  invariant(Number.isFinite(n) && n >= 0, `${what} must be a finite non-negative number`);
}

class Slice implements ByteBudgetSlice {
  readonly owner: string;
  #weight: number;
  #limit = 0;
  #used = 0;
  #released = false;
  readonly #consumers = new Set<ByteConsumer>();
  readonly #onWeightChange: () => void;

  constructor(owner: string, weight: number, onWeightChange: () => void) {
    this.owner = owner;
    this.#weight = weight;
    this.#onWeightChange = onWeightChange;
  }

  get weight(): number {
    return this.#released ? 0 : this.#weight;
  }

  get limit(): number {
    return this.#limit;
  }

  get used(): number {
    return this.#used;
  }

  get released(): boolean {
    return this.#released;
  }

  setWeight(weight: number): void {
    assertBytes(weight, 'ByteBudget weight');
    if (this.#released || weight === this.#weight) return;
    this.#weight = weight;
    this.#onWeightChange();
  }

  attach(consumer: ByteConsumer): Release {
    this.#consumers.add(consumer);
    return { release: () => this.#consumers.delete(consumer) };
  }

  acquire(bytes: number, requester?: ByteConsumer): boolean {
    assertBytes(bytes, 'Acquired bytes');
    if (bytes > this.#limit) return false;
    if (!this.#reclaim(this.#limit - bytes, requester)) return false;
    this.#used += bytes;
    return true;
  }

  free(bytes: number): void {
    assertBytes(bytes, 'Freed bytes');
    this.#used = Math.max(0, this.#used - bytes);
  }

  release(): void {
    if (this.#released) return;
    this.#released = true;
    this.#onWeightChange();
  }

  /** Called by the budget with the recomputed allotment. */
  setLimit(limit: number): void {
    this.#limit = limit;
    this.#reclaim(limit, undefined);
  }

  /** Evicts until `used <= target`; returns whether that was reached. */
  #reclaim(target: number, requester: ByteConsumer | undefined): boolean {
    while (this.#used > target) {
      const victim = this.#pickVictim(requester);
      if (victim === undefined) return false;
      const before = this.#used;
      // A consumer that reports an eviction without freeing bytes would loop forever.
      if (!victim.evict() || this.#used >= before) {
        if (victim === requester) requester = undefined;
        else return false;
      }
    }
    return true;
  }

  #pickVictim(requester: ByteConsumer | undefined): ByteConsumer | undefined {
    if (requester !== undefined && requester.bytes > 0 && this.#consumers.has(requester)) {
      return requester;
    }
    let best: ByteConsumer | undefined;
    for (const c of this.#consumers) {
      if (c.bytes > 0 && (best === undefined || c.bytes > best.bytes)) best = c;
    }
    return best;
  }
}

/**
 * A fixed number of bytes shared among owners by weight. A process normally has one, held by
 * the `ResourceGovernor`, with one slice per session weighted by recency and visibility.
 */
export class ByteBudget {
  #total: number;
  readonly #slices = new Set<Slice>();

  /** @param totalBytes a finite non-negative number (a defect otherwise). */
  constructor(totalBytes: number) {
    assertBytes(totalBytes, 'ByteBudget totalBytes');
    this.#total = Math.floor(totalBytes);
  }

  /** Total bytes shared by all slices. */
  get totalBytes(): number {
    return this.#total;
  }

  /** Bytes in use across all live slices. */
  get used(): number {
    let sum = 0;
    for (const s of this.#slices) sum += s.used;
    return sum;
  }

  /** Live (unreleased) slices, in reservation order. */
  get slices(): readonly ByteBudgetSlice[] {
    return [...this.#slices];
  }

  /** Changes the total; every slice is re-sized (shrinking slices evict). */
  resize(totalBytes: number): void {
    assertBytes(totalBytes, 'ByteBudget totalBytes');
    this.#total = Math.floor(totalBytes);
    this.#redistribute();
  }

  /**
   * Creates a slice for `owner` with relative `weight` (finite, ≥ 0) and re-sizes all slices.
   * Owners are labels for diagnostics; they need not be unique.
   */
  reserve(owner: string, weight: number): ByteBudgetSlice {
    assertBytes(weight, 'ByteBudget weight');
    const slice: Slice = new Slice(owner, weight, () => {
      if (slice.released) {
        // Empty the released slice before the others grow into its bytes.
        this.#slices.delete(slice);
        slice.setLimit(0);
      }
      this.#redistribute();
    });
    this.#slices.add(slice);
    this.#redistribute();
    return slice;
  }

  #redistribute(): void {
    let sum = 0;
    for (const s of this.#slices) sum += s.weight;
    const next = new Map<Slice, number>();
    for (const s of this.#slices) {
      next.set(s, sum === 0 ? 0 : Math.floor((this.#total * s.weight) / sum));
    }
    // Shrink first so the sum of limits never exceeds the total, even transiently.
    const ordered = [...next].sort((a, b) => a[1] - a[0].limit - (b[1] - b[0].limit));
    for (const [s, limit] of ordered) s.setLimit(limit);
  }
}

/** Options of {@link ByteBoundedLru}. */
export interface ByteBoundedLruOptions<K, V> {
  /** Called for entries evicted to make room (not for `delete`, `clear` or overwrite). */
  readonly onEvict?: (key: K, value: V) => void;
}

/**
 * An LRU cache bounded by the bytes of its {@link ByteBudgetSlice} (shared with any other
 * consumers of the slice). Its bytes are always accounted in the slice, so it never holds more
 * than the slice's limit; when the slice shrinks, least recently used entries are evicted.
 */
export class ByteBoundedLru<K, V> implements ByteConsumer {
  readonly #slice: ByteBudgetSlice;
  readonly #sizeOf: (value: V) => number;
  readonly #map = new Map<K, { readonly value: V; readonly size: number }>();
  readonly #onEvict: ((key: K, value: V) => void) | undefined;
  readonly #attachment: Release;
  #bytes = 0;
  #disposed = false;

  /** @param sizeOf the value's weight in bytes; must return a finite number ≥ 0. */
  constructor(
    slice: ByteBudgetSlice,
    sizeOf: (value: V) => number,
    options: ByteBoundedLruOptions<K, V> = {},
  ) {
    this.#slice = slice;
    this.#sizeOf = sizeOf;
    this.#onEvict = options.onEvict;
    this.#attachment = slice.attach(this);
  }

  /** Bytes held. */
  get bytes(): number {
    return this.#bytes;
  }

  /** Number of entries. */
  get size(): number {
    return this.#map.size;
  }

  /** The value for `key`, marking it most recently used. */
  get(key: K): V | undefined {
    const entry = this.#map.get(key);
    if (entry === undefined) return undefined;
    this.#map.delete(key);
    this.#map.set(key, entry);
    return entry.value;
  }

  /** The value for `key` without changing recency. */
  peek(key: K): V | undefined {
    return this.#map.get(key)?.value;
  }

  /** Whether `key` is present. */
  has(key: K): boolean {
    return this.#map.has(key);
  }

  /**
   * Stores `value`, evicting least recently used entries (this cache first, then the slice's
   * largest other consumer) to make room. A previous value for `key` is always removed.
   *
   * @returns false when the value does not fit in the slice or the cache is disposed; nothing is
   *   stored then.
   */
  set(key: K, value: V): boolean {
    // A disposed cache is detached: bytes it acquired could never be reclaimed by the slice.
    if (this.#disposed) return false;
    const size = this.#sizeOf(value);
    assertBytes(size, 'ByteBoundedLru sizeOf()');
    this.delete(key);
    if (!this.#slice.acquire(size, this)) return false;
    this.#map.set(key, { value, size });
    this.#bytes += size;
    return true;
  }

  /** Removes `key`; returns whether it was present. */
  delete(key: K): boolean {
    const entry = this.#map.get(key);
    if (entry === undefined) return false;
    this.#map.delete(key);
    this.#bytes -= entry.size;
    this.#slice.free(entry.size);
    return true;
  }

  /** Removes every entry and returns their bytes to the slice. */
  clear(): void {
    const bytes = this.#bytes;
    this.#map.clear();
    this.#bytes = 0;
    this.#slice.free(bytes);
  }

  /**
   * Evicts least recently used entries until bytes have been freed (called by the slice).
   * Zero-sized entries at the head are evicted on the way; they free nothing on their own.
   *
   * @returns false when no bytes could be freed (the cache is empty afterwards).
   */
  evict(): boolean {
    for (;;) {
      const oldest = this.#map.entries().next();
      if (oldest.done === true) return false;
      const [key, entry] = oldest.value;
      this.#map.delete(key);
      this.#bytes -= entry.size;
      this.#slice.free(entry.size);
      this.#onEvict?.(key, entry.value);
      if (entry.size > 0) return true;
    }
  }

  /** Clears the cache and detaches it from its slice; later `set` calls store nothing. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    this.clear();
    this.#attachment.release();
  }
}
