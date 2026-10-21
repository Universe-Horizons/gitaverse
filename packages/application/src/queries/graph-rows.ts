/**
 * Graph rows as the UI reads them: the laid-out commits of a store with the synthetic rows (WIP
 * per worktree, stashes) inserted directly above the commit they hang off.
 *
 * View rows vs store rows: synthetic row `i` is inserted before store row `at[i]`, so its view
 * row is `at[i] + i` and store row `s` is at view row `s + #{i : at[i] <= s}`. Edges of store
 * rows are re-targeted to view rows; synthetic rows get their own edges:
 *
 * - every line passing between store rows `s - 1` and `s` continues straight through the
 *   synthetic rows inserted there (same column, same target);
 * - each synthetic row of a group above store row `s` draws a line straight down its own column
 *   and joins the commit's column on the group's last row. The row right above the commit uses
 *   the commit's own column when no line already arrives there (the usual WIP-above-HEAD look);
 *   the others take columns right of every column in use there.
 */
import {
  UNLOADED_ROW,
  readEdge,
  type Edge,
  type GraphStoreView,
  type Identity,
  type LaneRows,
  type Oid,
  type RowLabel,
  type SyntheticRow,
} from '@git-averse/domain';
import { invariant } from '@git-averse/kernel';

/** One row of the graph view. */
export interface GraphRow {
  /**
   * The commit id. A synthetic row carries its stash commit, or for a WIP row the commit it
   * hangs off (the all-zero id on an unborn branch).
   */
  readonly oid: Oid;
  /** Column of the node. */
  readonly lane: number;
  /** Colour id, stable along a line. */
  readonly color: number;
  /** Segments between this row and the next one; `toRow` is a view row or `UNLOADED_ROW`. */
  readonly edges: readonly Edge[];
  /** Author id in {@link GraphRowsView.authors}; -1 for synthetic rows. */
  readonly authorId: number;
  /** Author time, Unix seconds (stash time for a stash row, 0 for a WIP row). */
  readonly time: number;
  readonly subject: string;
  readonly isMerge: boolean;
  readonly labels: readonly RowLabel[];
  readonly synthetic?: SyntheticRow;
}

/** A window of rows. */
export interface GraphRowsView {
  /** View row of `rows[0]`. */
  readonly from: number;
  readonly rows: readonly GraphRow[];
  /** The identities of the author ids used by `rows` (additive to the plan's sketch). */
  readonly authors: ReadonlyMap<number, Identity>;
}

/** Where the synthetic rows of a view go. */
export interface Placement {
  /** Synthetic rows in view order. */
  readonly rows: readonly SyntheticRow[];
  /** Store row each synthetic row is inserted before (non-decreasing). */
  readonly at: readonly number[];
  /** Whether the row's parent commit is laid out (it then has a line to it). */
  readonly anchored: readonly boolean[];
}

/** No synthetic rows. */
export const emptyPlacement: Placement = Object.freeze({ rows: [], at: [], anchored: [] });

/**
 * Places `synthetic` (in display order: WIP rows, then stashes newest first) directly above
 * their parent commits among the first `laidOut` store rows. A WIP row without a parent (unborn
 * branch) goes on top; rows whose parent is not laid out (filtered out or not loaded yet) are
 * left out.
 */
export function placeSynthetic(
  synthetic: readonly SyntheticRow[],
  indexOf: (oid: Oid) => number,
  laidOut: number,
): Placement {
  const placed: { row: SyntheticRow; at: number; anchored: boolean; order: number }[] = [];
  synthetic.forEach((row, order) => {
    if (row.parent === undefined) {
      // Above everything, before rows anchored at row 0 (it has no line to cross them).
      if (row.kind === 'wip')
        placed.push({ row, at: 0, anchored: false, order: order - synthetic.length });
      return;
    }
    const at = indexOf(row.parent);
    if (at < 0 || at >= laidOut) return;
    placed.push({ row, at, anchored: true, order });
  });
  placed.sort((a, b) => a.at - b.at || a.order - b.order);
  if (placed.length === 0) return emptyPlacement;
  return {
    rows: placed.map((p) => p.row),
    at: placed.map((p) => p.at),
    anchored: placed.map((p) => p.anchored),
  };
}

/** Number of synthetic rows inserted at or before store row `s` (`at[i] <= s`). */
function insertedThrough(p: Placement, s: number): number {
  let lo = 0;
  let hi = p.at.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if ((p.at[mid] ?? 0) <= s) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** The view row of store row `s` (`UNLOADED_ROW` stays as is). */
export function viewOfStore(p: Placement, s: number): number {
  if (s === UNLOADED_ROW) return UNLOADED_ROW;
  return s + insertedThrough(p, s);
}

/** Number of synthetic rows whose view row is below `v` (first synthetic at or after `v`). */
function syntheticBefore(p: Placement, v: number): number {
  let lo = 0;
  let hi = p.at.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if ((p.at[mid] ?? 0) + mid < v) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** What view row `v` shows. */
export type LocatedRow =
  | { readonly kind: 'store'; readonly row: number }
  | { readonly kind: 'synthetic'; readonly index: number };

/** Maps view row `v` (`0 <= v < laidOut + p.rows.length`) to a store or synthetic row. */
export function locate(p: Placement, v: number): LocatedRow {
  const j = syntheticBefore(p, v);
  if (j < p.at.length && (p.at[j] ?? 0) + j === v) return { kind: 'synthetic', index: j };
  return { kind: 'store', row: v - j };
}

/** What {@link buildRows} reads. */
export interface RowSource {
  readonly store: GraphStoreView;
  readonly lanes: LaneRows | undefined;
  readonly laidOut: number;
  readonly labels: ReadonlyMap<Oid, readonly RowLabel[]>;
  readonly placement: Placement;
  /** The all-zero object id of the repository's format (WIP rows on an unborn branch). */
  readonly nullOid: Oid;
}

const noLabels: readonly RowLabel[] = Object.freeze([]);

/** Total view rows of `src`. */
export function viewLength(src: Pick<RowSource, 'laidOut' | 'placement'>): number {
  return src.laidOut + src.placement.rows.length;
}

function edgesOf(lanes: LaneRows, r: number): Edge[] {
  const out: Edge[] = [];
  const end = lanes.edgeOffsets[r + 1] ?? 0;
  for (let e = lanes.edgeOffsets[r] ?? 0; e < end; e++) out.push(readEdge(lanes.edges, e));
  return out;
}

/**
 * Group of synthetic rows inserted above one store row: `[first, last]` synthetic indices.
 * Rows without a parent line (unborn WIP) form their own group, placed first.
 */
function groupOf(p: Placement, index: number): { first: number; last: number } {
  const at = p.at[index] ?? 0;
  const anchored = p.anchored[index] === true;
  const same = (i: number): boolean => p.at[i] === at && (p.anchored[i] === true) === anchored;
  let first = index;
  while (first > 0 && same(first - 1)) first--;
  let last = index;
  while (last + 1 < p.at.length && same(last + 1)) last++;
  return { first, last };
}

/**
 * The view rows `[from, to)` of `src` (callers clamp the window to {@link viewLength}).
 */
export function buildRows(
  src: RowSource,
  from: number,
  to: number,
): { rows: GraphRow[]; authors: Map<number, Identity> } {
  const rows: GraphRow[] = [];
  const authors = new Map<number, Identity>();
  const { store, lanes, placement: p } = src;
  for (let v = from; v < to; v++) {
    const at = locate(p, v);
    if (at.kind === 'store') {
      const s = at.row;
      const oid = store.oidAt(s);
      const authorId = store.authorAt(s);
      if (!authors.has(authorId)) authors.set(authorId, store.authors.get(authorId));
      rows.push({
        oid,
        lane: lanes?.lane[s] ?? 0,
        color: lanes?.color[s] ?? 0,
        edges:
          lanes === undefined
            ? []
            : edgesOf(lanes, s).map((e) => ({ ...e, toRow: viewOfStore(p, e.toRow) })),
        authorId,
        time: store.timeAt(s),
        subject: store.subjectAt(s),
        isMerge: store.isMergeAt(s),
        labels: src.labels.get(oid) ?? noLabels,
      });
    } else {
      rows.push(syntheticRow(src, at.index));
    }
  }
  return { rows, authors };
}

function syntheticRow(src: RowSource, index: number): GraphRow {
  const { placement: p, lanes } = src;
  const row = p.rows[index];
  invariant(row !== undefined, 'synthetic row index out of range');
  const s = p.at[index] ?? 0;
  const anchored = p.anchored[index] === true && lanes !== undefined;
  const { first, last } = groupOf(p, index);
  const through: Edge[] = [];
  if (lanes !== undefined && s > 0) {
    const seen = new Set<string>();
    for (const e of edgesOf(lanes, s - 1)) {
      const key = `${String(e.toLane)}:${String(e.toRow)}:${e.kind}`;
      if (seen.has(key)) continue;
      seen.add(key);
      through.push({
        fromLane: e.toLane,
        toLane: e.toLane,
        toRow: viewOfStore(p, e.toRow),
        kind: e.kind,
      });
    }
  }
  const commitLane = anchored ? (lanes.lane[s] ?? 0) : 0;
  const busy = new Set(through.map((e) => e.fromLane));
  let maxLane = anchored ? commitLane : -1;
  for (const lane of busy) maxLane = Math.max(maxLane, lane);
  const lastUsesCommitLane = anchored && !busy.has(commitLane);
  const laneOf = (i: number): number => {
    if (!anchored) return Math.max(maxLane + 1, 0) + (i - first);
    if (i === last && lastUsesCommitLane) return commitLane;
    return maxLane + 1 + (i - first);
  };
  const lane = laneOf(index);
  const edges: Edge[] = [...through];
  if (anchored) {
    const target = viewOfStore(p, s);
    for (let i = first; i <= index; i++) {
      const own = laneOf(i);
      edges.push({
        fromLane: own,
        toLane: index === last ? commitLane : own,
        toRow: target,
        kind: 'parent',
      });
    }
  }
  const color = anchored ? (lanes.color[s] ?? 0) : 0;
  const base = {
    lane,
    color,
    edges,
    authorId: -1,
    isMerge: false,
    labels: noLabels,
    synthetic: row,
  };
  if (row.kind === 'stash') return { ...base, oid: row.oid, time: row.time, subject: row.message };
  return { ...base, oid: row.parent ?? src.nullOid, time: 0, subject: '' };
}
