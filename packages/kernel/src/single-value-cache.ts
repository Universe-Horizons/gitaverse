/**
 * Compare-and-set cache for one value versioned by per-area generations
 * (architecture.md §9.3).
 */

/**
 * Per-area generation counters, e.g. `{ refs: 3, head: 7 }`. Domain's `Generations`
 * (`Readonly<Record<ChangeArea, number>>`) is assignable to it.
 */
export type GenerationVector = Readonly<Record<string, number>>;

/** Options of {@link SingleValueCache}. */
export interface SingleValueCacheOptions {
  /**
   * Areas the cached value depends on. Only these are compared; changes in other areas never
   * reject a write. When omitted, every area present in either vector is compared.
   */
  readonly areas?: readonly string[];
}

/**
 * Holds at most one value together with the generations it was read at.
 *
 * Reads record the generations at start (`seen`) and store their result with
 * `setIfUnchanged(value, seen, current)` at the end, so a read that raced with a change, or
 * that is older than the cached value, never overwrites fresher data.
 */
export class SingleValueCache<T, G extends GenerationVector = GenerationVector> {
  readonly #areas: readonly string[] | undefined;
  #entry: { readonly value: T; readonly generations: G } | undefined;

  constructor(options: SingleValueCacheOptions = {}) {
    this.#areas = options.areas?.slice();
  }

  /** The cached value and the generations it was read at, or `undefined` when empty. */
  get(): { readonly value: T; readonly generations: G } | undefined {
    return this.#entry;
  }

  /**
   * Stores `value` read at `seen` if the compared areas are unchanged in `current` and the
   * cached entry (if any) is not newer than `seen`.
   *
   * @returns true when stored; false when the read was stale and the value was discarded.
   */
  setIfUnchanged(value: T, seen: G, current: G): boolean {
    const areas = this.#areas ?? unionKeys(seen, current);
    for (const area of areas) {
      if (seen[area] !== current[area]) return false;
    }
    const existing = this.#entry;
    if (existing !== undefined) {
      for (const area of areas) {
        const had = existing.generations[area];
        const now = seen[area];
        if (had !== undefined && now !== undefined && had > now) return false;
      }
    }
    this.#entry = { value, generations: seen };
    return true;
  }

  /** Drops the cached value. */
  invalidate(): void {
    this.#entry = undefined;
  }
}

function unionKeys(a: GenerationVector, b: GenerationVector): readonly string[] {
  const keys = new Set(Object.keys(a));
  for (const k of Object.keys(b)) keys.add(k);
  return [...keys];
}
