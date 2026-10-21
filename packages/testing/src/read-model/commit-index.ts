/** Ancestry queries and revision walks over an in-memory commit list. */
import type { Commit, Oid } from '@git-averse/domain';

/** Walk orders: git's `--topo-order`, `--date-order`, and the default reverse-chronological log. */
export type WalkOrder = 'topo' | 'date';

/** Commits by id with ancestry helpers. Parents missing from the list (shallow) are ignored. */
export class CommitIndex {
  readonly #byOid = new Map<Oid, Commit>();
  /** Position in the scenario's list; breaks ties deterministically. */
  readonly #position = new Map<Oid, number>();

  constructor(commits: readonly Commit[]) {
    commits.forEach((c, i) => {
      this.#byOid.set(c.oid, c);
      this.#position.set(c.oid, i);
    });
  }

  get size(): number {
    return this.#byOid.size;
  }

  get(oid: Oid): Commit | undefined {
    return this.#byOid.get(oid);
  }

  has(oid: Oid): boolean {
    return this.#byOid.has(oid);
  }

  /** Every commit id, in scenario order. */
  oids(): readonly Oid[] {
    return [...this.#byOid.keys()];
  }

  /** Commits whose id starts with `prefix` (lower-case hex). */
  byPrefix(prefix: string): readonly Oid[] {
    return [...this.#byOid.keys()].filter((o) => o.startsWith(prefix));
  }

  /** Parents present in the index (all, or only the first with `firstParent`). */
  parents(oid: Oid, firstParent = false): readonly Oid[] {
    const c = this.#byOid.get(oid);
    if (c === undefined) return [];
    const ps = firstParent ? c.parents.slice(0, 1) : c.parents;
    return ps.filter((p) => this.#byOid.has(p));
  }

  /** `tips` and every commit reachable from them. */
  ancestors(tips: readonly Oid[], firstParent = false): Set<Oid> {
    const seen = new Set<Oid>();
    const stack = tips.filter((t) => this.#byOid.has(t));
    for (let t = stack.pop(); t !== undefined; t = stack.pop()) {
      if (seen.has(t)) continue;
      seen.add(t);
      for (const p of this.parents(t, firstParent)) if (!seen.has(p)) stack.push(p);
    }
    return seen;
  }

  /** True when `a` is `b` or an ancestor of `b`. */
  isAncestor(a: Oid, b: Oid): boolean {
    return this.ancestors([b]).has(a);
  }

  /**
   * A best common ancestor of `a` and `b` (one that is not an ancestor of another common
   * ancestor), preferring the newest committer time, then scenario order; `null` when the
   * histories are unrelated.
   */
  mergeBase(a: Oid, b: Oid): Oid | null {
    const pa = this.ancestors([a]);
    const common = new Set([...this.ancestors([b])].filter((x) => pa.has(x)));
    // The common set is closed under ancestry, so a common ancestor is dominated by another one
    // exactly when one of its direct children is common.
    const dominated = new Set<Oid>();
    for (const x of common) for (const p of this.parents(x)) if (common.has(p)) dominated.add(p);
    const best = [...common].filter((x) => !dominated.has(x));
    best.sort((x, y) => this.#compareNewest(x, y));
    return best[0] ?? null;
  }

  /** Ahead/behind counts of `a` relative to `b` (commits in a not in b, and vice versa). */
  aheadBehind(a: Oid, b: Oid): { readonly ahead: number; readonly behind: number } {
    const sa = this.ancestors([a]);
    const sb = this.ancestors([b]);
    let ahead = 0;
    let behind = 0;
    for (const x of sa) if (!sb.has(x)) ahead++;
    for (const x of sb) if (!sa.has(x)) behind++;
    return { ahead, behind };
  }

  /**
   * Commits reachable from `include` but not from `exclude`, children always before parents.
   * `date`: among ready commits the newest committer time first (`--date-order`, also git's
   * default log order for these purposes); `topo`: reverse post-order of a depth-first walk,
   * which keeps each line of history together (`--topo-order`).
   */
  walk(
    include: readonly Oid[],
    exclude: readonly Oid[],
    order: WalkOrder,
    firstParent = false,
  ): readonly Oid[] {
    const hidden = this.ancestors(exclude);
    const members = new Set(
      [...this.ancestors(include, firstParent)].filter((x) => !hidden.has(x)),
    );
    return order === 'topo'
      ? this.#topo(include, members, firstParent)
      : this.#dateOrder(members, firstParent);
  }

  #compareNewest(x: Oid, y: Oid): number {
    const tx = this.#byOid.get(x)?.committer.time ?? 0;
    const ty = this.#byOid.get(y)?.committer.time ?? 0;
    if (tx !== ty) return ty - tx;
    return (this.#position.get(x) ?? 0) - (this.#position.get(y) ?? 0);
  }

  #dateOrder(members: ReadonlySet<Oid>, firstParent: boolean): readonly Oid[] {
    const pendingChildren = new Map<Oid, number>();
    for (const m of members) pendingChildren.set(m, 0);
    for (const m of members) {
      for (const p of this.parents(m, firstParent)) {
        if (members.has(p)) pendingChildren.set(p, (pendingChildren.get(p) ?? 0) + 1);
      }
    }
    const ready = [...members].filter((m) => pendingChildren.get(m) === 0);
    const out: Oid[] = [];
    while (ready.length > 0) {
      ready.sort((x, y) => this.#compareNewest(x, y));
      const next = ready.shift();
      if (next === undefined) break;
      out.push(next);
      for (const p of this.parents(next, firstParent)) {
        if (!members.has(p)) continue;
        const left = (pendingChildren.get(p) ?? 0) - 1;
        pendingChildren.set(p, left);
        if (left === 0) ready.push(p);
      }
    }
    return out;
  }

  #topo(include: readonly Oid[], members: ReadonlySet<Oid>, firstParent: boolean): readonly Oid[] {
    const post: Oid[] = [];
    const visited = new Set<Oid>();
    // Iterative DFS; tips in reverse so the first tip ends up first after reversal.
    const tips = include.filter((t) => members.has(t)).reverse();
    for (const tip of tips) {
      if (visited.has(tip)) continue;
      const stack: { readonly oid: Oid; next: number }[] = [{ oid: tip, next: 0 }];
      visited.add(tip);
      while (stack.length > 0) {
        const top = stack[stack.length - 1];
        if (top === undefined) break;
        const ps = this.parents(top.oid, firstParent).filter((p) => members.has(p));
        // Visit later parents first so the first parent's line ends up nearest its child.
        const idx = ps.length - 1 - top.next;
        if (idx >= 0) {
          top.next++;
          const p = ps[idx];
          if (p !== undefined && !visited.has(p)) {
            visited.add(p);
            stack.push({ oid: p, next: 0 });
          }
        } else {
          post.push(top.oid);
          stack.pop();
        }
      }
    }
    return post.reverse();
  }
}
