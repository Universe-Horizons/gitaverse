/**
 * Count-bounded least-recently-used cache.
 */
import { invariant } from './assert.js';

/** Options of {@link Lru}. */
export interface LruOptions<K, V> {
  /** Called for entries evicted because of capacity (not for `delete`, `clear` or overwrite). */
  readonly onEvict?: (key: K, value: V) => void;
}

/**
 * A map holding at most `max` entries; `get` and `set` mark an entry as most recently used and
 * inserting beyond `max` evicts the least recently used one. All operations are O(1).
 */
export class Lru<K, V> {
  readonly #max: number;
  readonly #map = new Map<K, V>();
  readonly #onEvict: ((key: K, value: V) => void) | undefined;

  /** @param max capacity; a positive integer (a defect otherwise). */
  constructor(max: number, options: LruOptions<K, V> = {}) {
    invariant(Number.isSafeInteger(max) && max > 0, 'Lru max must be a positive integer');
    this.#max = max;
    this.#onEvict = options.onEvict;
  }

  /** Number of entries. */
  get size(): number {
    return this.#map.size;
  }

  /** Capacity. */
  get max(): number {
    return this.#max;
  }

  /** The value for `key`, marking it most recently used. */
  get(key: K): V | undefined {
    if (!this.#map.has(key)) return undefined;
    // has() just returned true, so the entry exists (V itself may include undefined).
    const value = this.#map.get(key) as V;
    this.#map.delete(key);
    this.#map.set(key, value);
    return value;
  }

  /** The value for `key` without changing recency. */
  peek(key: K): V | undefined {
    return this.#map.get(key);
  }

  /** Whether `key` is present (does not change recency). */
  has(key: K): boolean {
    return this.#map.has(key);
  }

  /** Stores `value` as the most recently used entry, evicting the oldest beyond capacity. */
  set(key: K, value: V): this {
    this.#map.delete(key);
    this.#map.set(key, value);
    while (this.#map.size > this.#max) {
      const oldest = this.#map.entries().next();
      if (oldest.done === true) break;
      const [k, v] = oldest.value;
      this.#map.delete(k);
      this.#onEvict?.(k, v);
    }
    return this;
  }

  /** Removes `key`; returns whether it was present. */
  delete(key: K): boolean {
    return this.#map.delete(key);
  }

  /** Removes every entry. */
  clear(): void {
    this.#map.clear();
  }

  /** Keys from least to most recently used. */
  keys(): IterableIterator<K> {
    return this.#map.keys();
  }
}
