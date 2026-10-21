/**
 * Graph ports: the columnar commit stream (`GraphSourcePort`) and the replaceable lane layout
 * (`GraphLayoutPort`), ADR-0002 decision 5.
 *
 * `ColumnarBatch`, `GraphStoreView`, `LaneLayoutOptions` and `LaneRows` are structural: the
 * TypeScript implementations live in `domain/graph` and `git-cli-parsers`, which cannot import
 * this package, and satisfy these shapes structurally.
 */
import type { Identity, Oid, RepositoryInfo } from '@git-averse/domain';
import type { AsyncResult, CallOptions, ResultStream } from '@git-averse/kernel';

import type { GraphQuery } from './queries.js';

/**
 * A batch of graph commits in columnar form (one entry per commit, in walk order).
 *
 * Invariants: `oids.length === count * oidLen`; `parentOffsets.length === count + 1`, with the
 * parents of commit `i` at `parentOids[parentOffsets[i] * oidLen .. parentOffsets[i + 1] * oidLen]`;
 * `authorTimes` (Unix seconds), `authorNames`, `authorEmails`, `subjects` and `isMerge`
 * (0 or 1) have `count` entries. A batch is immutable once yielded.
 */
export interface ColumnarBatch {
  readonly count: number;
  /** Bytes per object id: 20 for SHA-1, 32 for SHA-256. */
  readonly oidLen: 20 | 32;
  readonly oids: Uint8Array;
  readonly parentOffsets: Uint32Array;
  readonly parentOids: Uint8Array;
  readonly authorTimes: Float64Array;
  readonly authorNames: readonly string[];
  readonly authorEmails: readonly string[];
  readonly subjects: readonly string[];
  readonly isMerge: Uint8Array;
}

/** Streams the commits of a revision walk. */
export interface GraphSourcePort {
  /**
   * Streams `q` in batches. The stream is back-pressured and cancellable (`cancel()`,
   * `o.signal`); `completion` is Err with `UnknownRevision` for a bad tip, `Cancelled`,
   * `Timeout` or `ParseError` (with `partial` when batches were already yielded).
   */
  stream(repo: RepositoryInfo, q: GraphQuery, o?: CallOptions): ResultStream<ColumnarBatch>;
}

/** Interned author lookup of a graph store. */
export interface AuthorLookup {
  get(id: number): Identity;
  readonly size: number;
}

/**
 * Read-only view of the loaded commit graph (row = commit index in walk order).
 *
 * `parentsOf(i)` returns row indices, `0xFFFFFFFF` for a parent that is not loaded yet;
 * `indexOf` returns -1 for an unknown commit.
 */
export interface GraphStoreView {
  readonly length: number;
  readonly oidLen: 20 | 32;
  indexOf(oid: Oid | Uint8Array): number;
  oidAt(row: number): Oid;
  parentsOf(row: number): Uint32Array;
  /**
   * Object id of parent `slot` (0-based, first parent first) of `row`, also when that parent
   * is not loaded. An incremental layout needs it to join lines heading to the same unloaded
   * parent, so that laying out before and after a later batch gives the rows of a single pass.
   */
  parentOidAt(row: number, slot: number): Oid;
  /** Author id in {@link GraphStoreView.authors}. */
  authorAt(row: number): number;
  /** Author time, Unix seconds. */
  timeAt(row: number): number;
  subjectAt(row: number): string;
  isMergeAt(row: number): boolean;
  /** Approximate memory held by the store. */
  readonly bytes: number;
  readonly authors: AuthorLookup;
}

/** Layout strategy options. */
export interface LaneLayoutOptions {
  /** Reuse freed lanes eagerly for a narrower graph. */
  readonly compact: boolean;
  /** Keep this branch tip's first-parent chain in lane 0. */
  readonly pinnedBranchTip?: Oid;
  readonly maxLanes?: number;
}

/**
 * Lane assignment for rows `0..n`: `lane[row]` and `color[row]`; the edges leaving row `r`
 * (the segments between rows `r` and `r + 1`) are entries `edgeOffsets[r] .. edgeOffsets[r + 1]`
 * of `edges`, each a `(fromLane, toLane, toRow, kind)` tuple packed in a fixed number of words.
 * The packing is defined once, by `domain/graph` (`EDGE_WORDS`, `readEdge`, `rowEdges`), and
 * every layout implementation produces it so consumers decode rows the same way.
 */
export interface LaneRows {
  readonly lane: Uint16Array;
  readonly color: Uint16Array;
  readonly edgeOffsets: Uint32Array;
  readonly edges: Uint32Array;
}

/**
 * Computes lanes incrementally (TypeScript default in `domain/graph`; a worker or native
 * implementation may replace it).
 */
export interface GraphLayoutPort {
  /**
   * Lays out rows `[from, to)` of `store` and returns the rows laid out so far (at least `to`).
   * Time-sliced; Err with `Cancelled` on abort, `InvalidArgument` for an out-of-range window.
   */
  extend(
    store: GraphStoreView,
    from: number,
    to: number,
    opts: LaneLayoutOptions,
    o?: CallOptions,
  ): AsyncResult<LaneRows>;
}
