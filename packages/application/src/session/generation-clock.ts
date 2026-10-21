/**
 * Per-area change counters of one session (architecture.md §9.3).
 */
import { changeAreas, type ChangeArea, type Generations } from '@git-averse/domain';

/**
 * Monotonic counters, one per {@link ChangeArea}. Every refresh bumps the areas it saw change;
 * cached reads remember the generations they started at and are stored only when those areas
 * are unchanged at the end (compare-and-set, see `SessionCaches`).
 *
 * Invariant: counters never decrease; `current()` returns a frozen snapshot that later bumps do
 * not modify.
 */
export class GenerationClock {
  readonly #counters: Record<ChangeArea, number> = {
    refs: 0,
    head: 0,
    index: 0,
    worktree: 0,
    stash: 0,
    config: 0,
    opState: 0,
    objects: 0,
  };
  #snapshot: Generations = Object.freeze({ ...this.#counters });

  /** The current counters (a frozen snapshot). */
  current(): Generations {
    return this.#snapshot;
  }

  /**
   * Increments each distinct area in `areas` by one (duplicates count once).
   *
   * @returns the new counters; the same snapshot as before when `areas` is empty.
   */
  bump(areas: readonly ChangeArea[]): Generations {
    if (areas.length === 0) return this.#snapshot;
    for (const area of new Set(areas)) this.#counters[area]++;
    this.#snapshot = Object.freeze({ ...this.#counters });
    return this.#snapshot;
  }

  /**
   * Whether any of `areas` (every area when absent) moved since `seen` was taken.
   */
  changedSince(seen: Generations, areas: readonly ChangeArea[] = changeAreas): boolean {
    for (const area of areas) {
      if (seen[area] !== this.#counters[area]) return true;
    }
    return false;
  }
}
