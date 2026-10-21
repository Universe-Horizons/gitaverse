/**
 * Graph engine (module M-06): columnar commit graph store, incremental lane layout, ref labels,
 * synthetic rows, filter resolution, nearest-branch lookup and an ASCII renderer.
 * Features F-001, F-002, F-004, F-005, F-006, F-007, F-011, F-012, F-014, F-015, F-016, F-018.
 *
 * Notes and deviations from the plan's interface sketch:
 *
 * 1. `ColumnarBatch` and `GraphQuery` are defined here, not in ports: the parsers (which may
 *    import only kernel and domain) produce `ColumnarBatch`, and `resolveGraphQuery` returns a
 *    `GraphQuery`. Ports should re-export these (or extend `GraphQuery` with `paths`, `skip`,
 *    `since`, `until`); this `GraphQuery` is assignable to the ports one. `ColumnarBatch`
 *    parents are CSR offsets in parent units, `count + 1` long (a `count`-long array is
 *    accepted).
 * 2. `LaneLayout` does not `implements GraphLayoutPort`: the port lives in `@git-averse/ports`
 *    (domain may not import it) and takes the store per call. The application's
 *    `DomainGraphLayout` adapts it. `LaneLayout` adds a `length` getter.
 * 3. `GraphStoreView` adds `parentOidAt(i, slot)`: an incremental layout must recognise two
 *    lines heading to the same not-yet-loaded parent so that laying out before and after a
 *    later `append` gives exactly the rows of a single pass. `CommitGraphStore` also has
 *    `oidBytesAt(i)`; `OidIndex` has `size`, `bytes`, `slotCount`, `offsetValues(delta)` and an
 *    optional borrowed-key source (`OidKeySource`) so the store's index does not copy OIDs.
 * 4. `LaneRows.edges` packs each `(fromLane, toLane, toRow, kind)` tuple in `EDGE_WORDS` (2)
 *    words to stay within the 40 MB budget for 100k rows; `readEdge` / `rowEdges` decode it.
 *    An edge of row r is the segment between rows r and r + 1; `toRow` is the target commit's
 *    row (`UNLOADED_ROW` until it loads).
 * 5. Author time is stored as `Uint32` seconds (git timestamps are unsigned; dates past 2106
 *    clamp). `authorAt` returns the `AuthorTable` id (a plain number).
 * 6. `RefDecorator.decorate` takes a `RefVisibility` specification (built by
 *    `RefVisibility.fromFilters` / `RefVisibility.all`), shared with `resolveGraphQuery`.
 *    Additive exports: `noGraphFilters`, `smartTargetCandidates`, `refTarget`, the row and
 *    label types (`SyntheticRow`, `WipRow`, `StashRow`, `WipCounts`, `RowLabel`,
 *    `RowLabelKind`, `Decoration`, `Edge`, `EdgeKind`, `edgeKinds`, `RowRange`,
 *    `CommitGraphStoreOptions`).
 * 7. `renderAscii` takes an optional fourth argument, the synthetic rows (WIP and stash), so
 *    their goldens can be rendered.
 * 8. Smart branch visibility uses the first existing of `main`, `master`, `trunk`, `develop`
 *    as the target branch (git has no target-branch setting).
 */
export { AuthorTable } from './author-table.js';
export { CommitGraphStore } from './commit-graph-store.js';
export type { CommitGraphStoreOptions, GraphStoreView, RowRange } from './commit-graph-store.js';
export {
  RefVisibility,
  noGraphFilters,
  refTarget,
  resolveGraphQuery,
  smartTargetCandidates,
} from './filters.js';
export type { GraphFilters } from './filters.js';
export {
  EDGE_WORDS,
  LaneLayout,
  UNLOADED_ROW,
  edgeKinds,
  readEdge,
  rowEdges,
} from './lane-layout.js';
export type { Edge, EdgeKind, LaneLayoutOptions, LaneRows } from './lane-layout.js';
export { NearestBranchResolver } from './nearest-branch.js';
export { OidIndex } from './oid-index.js';
export type { OidKeySource } from './oid-index.js';
export { RefDecorator } from './ref-decorator.js';
export type { Decoration, DecorationProvider, RowLabel, RowLabelKind } from './ref-decorator.js';
export { renderAscii } from './render-ascii.js';
export { SyntheticRows } from './synthetic-rows.js';
export type { StashRow, SyntheticRow, WipCounts, WipRow } from './synthetic-rows.js';
export type { ColumnarBatch, GraphQuery } from './types.js';
