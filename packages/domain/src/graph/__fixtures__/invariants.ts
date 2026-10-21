/**
 * Executable layout invariants (testing.md §6, LaneLayout row) shared by the property tests.
 * Each checker returns a list of violations (empty when the rows are valid).
 */
import type { GraphStoreView } from '../commit-graph-store.js';
import { UNLOADED_ROW, type LaneRows } from '../lane-layout.js';

import { edgesAt } from './dag.js';

/**
 * No two live lines share a column at the same row:
 * - lines passing through row r (segments leaving a column other than the commit's) leave
 *   distinct columns;
 * - every segment leaves either the commit's column or a column some line of the band above
 *   arrived in (lines are continuous);
 * - a line that does not end at row r + 1 never arrives in the column of the commit at r + 1;
 * - a line that ends at row r + 1 arrives in that commit's column.
 */
export function laneUniquenessViolations(rows: LaneRows): string[] {
  const bad: string[] = [];
  const n = rows.lane.length;
  for (let r = 0; r < n; r += 1) {
    const commitCol = rows.lane[r] ?? -1;
    const edges = edgesAt(rows, r);
    const above = r > 0 ? edgesAt(rows, r - 1) : [];
    const arrived = new Set(above.filter((e) => e.toRow !== r).map((e) => e.toLane));
    const passing = edges.filter((e) => e.fromLane !== commitCol).map((e) => e.fromLane);
    if (new Set(passing).size !== passing.length) bad.push(`row ${r}: two lines leave one column`);
    for (const c of passing) {
      if (!arrived.has(c)) bad.push(`row ${r}: line leaves column ${c} where no line arrived`);
    }
    for (const c of arrived) {
      if (c === commitCol) bad.push(`row ${r}: passing line in the commit's column ${c}`);
      if (!edges.some((e) => e.fromLane === c)) bad.push(`row ${r}: line in column ${c} stops`);
    }
    if (r + 1 < n) {
      const nextCol = rows.lane[r + 1] ?? -1;
      for (const e of edges) {
        if (e.toRow === r + 1 && e.toLane !== nextCol) {
          bad.push(`row ${r}: line to row ${r + 1} misses its column`);
        }
        if (e.toRow !== r + 1 && e.toLane === nextCol) {
          bad.push(`row ${r}: line to ${e.toRow} runs into commit ${r + 1}`);
        }
      }
    }
  }
  return bad;
}

/**
 * Every parent edge is continuous: from the child's column, through one segment per row band
 * with the parent's row as `toRow`, into the parent's column. Lines to parents that are not
 * loaded run to the last laid-out row with `toRow` UNLOADED.
 */
export function edgeContinuityViolations(store: GraphStoreView, rows: LaneRows): string[] {
  const bad: string[] = [];
  const n = rows.lane.length;
  for (let r = 0; r < n; r += 1) {
    const parents = store.parentsOf(r);
    for (let slot = 0; slot < parents.length; slot += 1) {
      const q = parents[slot] ?? UNLOADED_ROW;
      if (q !== UNLOADED_ROW && q <= r) continue;
      const kind = slot === 0 ? 'parent' : 'merge';
      const first = edgesAt(rows, r).find(
        (e) => e.fromLane === rows.lane[r] && e.toRow === q && e.kind === kind,
      );
      if (first === undefined) {
        if (r + 1 < n || q !== UNLOADED_ROW) bad.push(`row ${r}: no ${kind} edge to ${q}`);
        continue;
      }
      let col = first.toLane;
      const end = q === UNLOADED_ROW ? n : q;
      for (let b = r + 1; b < end; b += 1) {
        const seg = edgesAt(rows, b).find((e) => e.fromLane === col && e.toRow === q);
        if (seg === undefined) {
          bad.push(`row ${r}: line to ${q} broken at row ${b}`);
          break;
        }
        col = seg.toLane;
      }
      if (q !== UNLOADED_ROW && q < n && col !== rows.lane[q]) {
        bad.push(`row ${r}: line to ${q} ends in column ${col}, commit is in ${rows.lane[q]}`);
      }
    }
  }
  return bad;
}

/** Rows of the first-parent chain starting at `tip`. */
export function firstParentChain(store: GraphStoreView, tip: number): Set<number> {
  const chain = new Set<number>();
  let row = tip;
  while (row >= 0 && row < store.length && !chain.has(row)) {
    chain.add(row);
    const p = store.parentsOf(row)[0];
    if (p === undefined || p === UNLOADED_ROW || p <= row) break;
    row = p;
  }
  return chain;
}
