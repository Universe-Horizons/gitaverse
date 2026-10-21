import type { RefName } from '../model/index.js';

import type { GraphStoreView } from './commit-graph-store.js';
import { u32 } from './typed.js';

const UNSET = 0xffffffff;

/**
 * Finds the nearest branch containing a commit (F-015 "ghost branch").
 *
 * A branch contains a commit when the commit is reachable from the branch tip. Among those,
 * the nearest is the one reached with the fewest merge hops (stepping to a non-first parent),
 * then the fewest commits, then the smallest ref name; so a commit on `main`'s first-parent
 * line resolves to `main` even when a feature branch that merged it is closer.
 *
 * Computed lazily in one pass over the rows in display order (children before parents, which
 * topo and date order guarantee): each row's best answer is final once every row above it has
 * been processed. Build a new resolver after the store changes.
 */
export class NearestBranchResolver {
  readonly #store: GraphStoreView;
  readonly #names: RefName[] = [];
  /** Per row: merge hops, hops and the name index of the best tip so far. */
  #merges: Uint32Array;
  #hops: Uint32Array;
  #name: Uint32Array;
  #done = 0;

  /**
   * @param tips branch names by tip row (the caller picks local and/or remote branches).
   */
  constructor(store: GraphStoreView, tips: ReadonlyMap<number, readonly RefName[]>) {
    this.#store = store;
    const n = store.length;
    this.#merges = new Uint32Array(n).fill(UNSET);
    this.#hops = new Uint32Array(n).fill(UNSET);
    this.#name = new Uint32Array(n).fill(UNSET);
    const sortedNames = [...new Set([...tips.values()].flat())].sort();
    const nameIndex = new Map<string, number>();
    for (const name of sortedNames) {
      nameIndex.set(name, this.#names.length);
      this.#names.push(name);
    }
    for (const [row, names] of tips) {
      if (!Number.isInteger(row) || row < 0 || row >= n) continue;
      for (const name of names) this.#offer(row, 0, 0, nameIndex.get(name) ?? UNSET);
    }
  }

  /** The nearest branch containing `row`, or undefined when no tip reaches it (or out of range). */
  nearest(row: number): RefName | undefined {
    if (!Number.isInteger(row) || row < 0 || row >= this.#merges.length) return undefined;
    while (this.#done <= row) this.#propagate(this.#done++);
    const name = u32(this.#name, row);
    return name === UNSET ? undefined : this.#names[name];
  }

  #offer(row: number, merges: number, hops: number, name: number): void {
    const m = u32(this.#merges, row);
    const h = u32(this.#hops, row);
    const better =
      merges < m || (merges === m && (hops < h || (hops === h && name < u32(this.#name, row))));
    if (!better) return;
    this.#merges[row] = merges;
    this.#hops[row] = hops;
    this.#name[row] = name;
  }

  #propagate(row: number): void {
    const name = u32(this.#name, row);
    if (name === UNSET) return;
    const merges = u32(this.#merges, row);
    const hops = u32(this.#hops, row) + 1;
    const parents = this.#store.parentsOf(row);
    for (let slot = 0; slot < parents.length; slot += 1) {
      const p = u32(parents, slot);
      // Unloaded parents (NO_ROW, which is >= any length) and order violations (parent above
      // child) cannot be propagated to.
      if (p <= row || p >= this.#merges.length) continue;
      this.#offer(p, merges + (slot === 0 ? 0 : 1), hops, name);
    }
  }
}
