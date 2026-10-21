import {
  AppError,
  abortReason,
  err,
  linkSignals,
  ok,
  timeoutSignal,
  yieldEvery,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

import type { Oid } from '../model/index.js';

import type { GraphStoreView } from './commit-graph-store.js';
import { NO_ROW, grownU16, grownU32, u32 } from './typed.js';

/**
 * Layout strategy options (Strategy pattern): how lanes are assigned to columns.
 *
 * - `compact: false`: a line keeps its column for its whole life; a new line takes the leftmost
 *   free column.
 * - `compact: true`: additionally, gaps left by finished lines are closed after every row, so
 *   the graph is exactly as wide as the number of live lines (narrower, more diagonals).
 * - `pinnedBranchTip`: column 0 is reserved for the first-parent chain of this commit (the
 *   pinned branch); no other line ever uses it.
 * - `maxLanes`: columns at or beyond `maxLanes - 1` are reported as `maxLanes - 1` (an overflow
 *   column the UI draws as a bundle). Lane bookkeeping is unaffected. At most 65 535.
 */
export interface LaneLayoutOptions {
  readonly compact: boolean;
  readonly pinnedBranchTip?: Oid;
  readonly maxLanes?: number;
}

/** Edge kinds: a first-parent line, or a line from a merge to one of its other parents. */
export const edgeKinds = ['parent', 'merge'] as const;
export type EdgeKind = (typeof edgeKinds)[number];

/** Number of `Uint32` words per packed edge in {@link LaneRows.edges}. */
export const EDGE_WORDS = 2;

/** `toRow` of an edge whose target commit is not loaded. */
export const UNLOADED_ROW = NO_ROW;

/**
 * The laid-out rows, columnar.
 *
 * - `lane[r]`, `color[r]`: column and colour id of the commit at row `r`. Colour ids are small
 *   integers stable along a line; the UI maps them to a palette.
 * - `edgeOffsets`: CSR offsets in edges; the edges of row `r` are `edgeOffsets[r] ..
 *   edgeOffsets[r + 1]`.
 * - `edges`: {@link EDGE_WORDS} words per edge, the tuple `(fromLane, toLane, toRow, kind)`
 *   packed as `fromLane | toLane << 16` and `toRow | kindBit << 31` (an unloaded `toRow` is
 *   `0x7FFFFFFF`); decode with {@link readEdge} / {@link rowEdges}.
 *
 * An edge of row `r` is the segment of one line between row `r` and row `r + 1`: it leaves
 * column `fromLane` at row `r` and reaches column `toLane` at row `r + 1`. `toRow` is the row of
 * the commit the line leads to (the parent), {@link UNLOADED_ROW} while it is not loaded. A line
 * from a commit to a parent at row `q` is the chain of edges of rows `r .. q - 1` with the same
 * `toRow`; it ends in the parent's column. All arrays are views sized to the laid-out rows.
 */
export interface LaneRows {
  readonly lane: Uint16Array;
  readonly color: Uint16Array;
  readonly edgeOffsets: Uint32Array;
  readonly edges: Uint32Array;
}

/** One decoded edge. */
export interface Edge {
  readonly fromLane: number;
  readonly toLane: number;
  readonly toRow: number;
  readonly kind: EdgeKind;
}

const ROW_MASK = 0x7fffffff;
const KIND_BIT = 0x80000000;
const MAX_COLUMN = 0xffff;
const CHECKPOINT_INTERVAL = 256;
const SLICE_MS = 8;

/** Decodes edge number `e` (an index in edges, not in words). */
export function readEdge(edges: Uint32Array, e: number): Edge {
  const w0 = u32(edges, e * EDGE_WORDS);
  const w1 = u32(edges, e * EDGE_WORDS + 1);
  const row = w1 & ROW_MASK;
  return {
    fromLane: w0 & 0xffff,
    toLane: w0 >>> 16,
    toRow: row === ROW_MASK ? UNLOADED_ROW : row,
    kind: (w1 & KIND_BIT) === 0 ? 'parent' : 'merge',
  };
}

/** The decoded edges of row `r`. */
export function rowEdges(rows: LaneRows, r: number): Edge[] {
  const out: Edge[] = [];
  for (let e = u32(rows.edgeOffsets, r); e < u32(rows.edgeOffsets, r + 1); e += 1) {
    out.push(readEdge(rows.edges, e));
  }
  return out;
}

/** What a live line waits for: a loaded row, or the hex OID of a parent not loaded yet. */
type LineKey = number | string;

interface Line {
  /** Column at the next row (after this row's compaction). */
  col: number;
  /** Column where this line leaves the current row (its column, or the commit's if new). */
  fromCol: number;
  color: number;
  key: LineKey;
  kind: 0 | 1;
  pinned: boolean;
}

interface Join {
  readonly fromCol: number;
  readonly target: Line;
}

interface Checkpoint {
  readonly row: number;
  readonly lines: readonly Line[];
}

function cloneLines(lines: readonly Line[]): Line[] {
  return lines.map((l) => ({ ...l }));
}

/** Reads `signal.aborted` afresh (a call keeps TypeScript from narrowing it across awaits). */
function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

function badRange(from: number, to: number, length: number): Result<never> {
  return err(
    AppError.create({
      code: 'InvalidArgument',
      message: {
        key: 'error.graph.layoutRange',
        fallback: 'Invalid layout range {from}..{to} for {length} rows.',
        params: { from, to, length },
      },
    }),
  );
}

/**
 * Incremental, time-sliced lane layout over a {@link GraphStoreView}.
 *
 * Rows are laid out top to bottom once and kept: `extend(from, to)` lays out whatever part of
 * `[0, to)` is not done yet, yielding to the event loop every ~8 ms of `clock` time, and checks
 * the caller's signal at every yield. Laying out `[0, n)` in any number of `extend` calls gives
 * exactly the rows of one call, also when the store grows by `append` in between (lines to
 * parents that were not loaded are re-targeted when they load).
 *
 * The layout detects a `prepend` (row 0 changed) and starts over; callers that change the store
 * in other ways call {@link invalidateFrom}. The store must not change while an `extend` is
 * running; concurrent `extend` calls are queued.
 *
 * Not `implements GraphLayoutPort`: that port lives in `@git-averse/ports`, which domain may
 * not import, and takes the store per call; the application adapts this class to it.
 */
export class LaneLayout {
  readonly #store: GraphStoreView;
  readonly #clock: TimerSource;
  readonly #compact: boolean;
  readonly #pinnedTip: Oid | undefined;
  readonly #maxColumn: number;
  readonly #base: number;

  #laidOut = 0;
  #lane: Uint16Array = new Uint16Array(256);
  #color: Uint16Array = new Uint16Array(256);
  #edgeOffsets: Uint32Array = new Uint32Array(257);
  #edges: Uint32Array = new Uint32Array(1024);

  #lines: Line[] = [];
  #byKey = new Map<LineKey, Line[]>();
  /** Edge word indices whose `toRow` waits for a pending OID. */
  #pendingEdges = new Map<string, number[]>();
  #checkpoints: Checkpoint[] = [];
  #pinnedRow = -1;
  #firstOid: Oid | undefined;
  /** The last laid-out row was the store's last row, so its edges did not see the next one. */
  #openFrontier = false;
  #queue: Promise<unknown> = Promise.resolve();

  constructor(store: GraphStoreView, opts: LaneLayoutOptions, clock: TimerSource) {
    this.#store = store;
    this.#clock = clock;
    this.#compact = opts.compact;
    this.#pinnedTip = opts.pinnedBranchTip;
    const max = opts.maxLanes === undefined ? MAX_COLUMN + 1 : Math.floor(opts.maxLanes);
    this.#maxColumn = Math.min(Math.max(max, 1), MAX_COLUMN + 1) - 1;
    this.#base = opts.pinnedBranchTip === undefined ? 0 : 1;
  }

  /** Number of rows laid out so far. */
  get length(): number {
    return this.#laidOut;
  }

  /** Views of every row laid out so far. */
  get rows(): LaneRows {
    const n = this.#laidOut;
    return {
      lane: this.#lane.subarray(0, n),
      color: this.#color.subarray(0, n),
      edgeOffsets: this.#edgeOffsets.subarray(0, n + 1),
      edges: this.#edges.subarray(0, u32(this.#edgeOffsets, n) * EDGE_WORDS),
    };
  }

  /**
   * Lays out rows up to `to` (rows before `from` are laid out too if they are not yet; the
   * layout is sequential).
   *
   * @returns all laid-out rows (at least `[0, to)`).
   * @returns Err with InvalidArgument unless `0 <= from <= to <= store.length`.
   * @returns Err with Cancelled (or Timeout, from the signal's reason) when `o.signal` aborts,
   *   and Err with Timeout when `o.timeoutMs` of `clock` time passes first; rows finished before
   *   that stay laid out.
   */
  extend(from: number, to: number, o?: CallOptions): AsyncResult<LaneRows> {
    const run = this.#queue.then(() => this.#extend(from, to, o));
    // A defect in one run must not wedge the queue for later callers.
    this.#queue = run.catch(() => undefined);
    return run;
  }

  /** Forgets rows `row ..` so the next `extend` recomputes them (after a store change). */
  invalidateFrom(row: number): void {
    if (row >= this.#laidOut) return;
    const target = Math.max(0, Math.floor(row));
    while (this.#checkpoints.length > 0) {
      const last = this.#checkpoints[this.#checkpoints.length - 1];
      if (last !== undefined && last.row <= target) break;
      this.#checkpoints.pop();
    }
    const cp = this.#checkpoints[this.#checkpoints.length - 1];
    const restoreRow = cp?.row ?? 0;
    this.#lines = cp === undefined ? [] : cloneLines(cp.lines);
    this.#byKey = new Map();
    for (const line of this.#lines) this.#register(line);
    this.#laidOut = restoreRow;
    const cut = u32(this.#edgeOffsets, restoreRow) * EDGE_WORDS;
    for (const [key, words] of this.#pendingEdges) {
      while (words.length > 0 && (words[words.length - 1] ?? 0) >= cut) words.pop();
      if (words.length === 0) this.#pendingEdges.delete(key);
    }
    this.#openFrontier = false;
    if (restoreRow === 0) this.#firstOid = undefined;
  }

  async #extend(from: number, to: number, o?: CallOptions): AsyncResult<LaneRows> {
    const store = this.#store;
    if (
      !Number.isInteger(from) ||
      !Number.isInteger(to) ||
      from < 0 ||
      from > to ||
      to > store.length
    ) {
      return badRange(from, to, store.length);
    }
    // `timeoutMs` runs on the injected clock and is linked with the caller's signal (coding
    // standards §6); the timer and the link are released whatever way the call ends.
    const timeout =
      o?.timeoutMs === undefined ? undefined : timeoutSignal(this.#clock, o.timeoutMs);
    const link = timeout === undefined ? undefined : linkSignals(o?.signal, timeout.signal);
    const signal = link?.signal ?? o?.signal;
    try {
      if (signal !== undefined && isAborted(signal)) return err(abortReason(signal));
      this.#sync();
      const slicer = yieldEvery(SLICE_MS, this.#clock);
      while (this.#laidOut < to) {
        const r = this.#laidOut;
        if (r % CHECKPOINT_INTERVAL === 0) this.#checkpoint(r);
        this.#layoutRow(r);
        this.#laidOut = r + 1;
        this.#openFrontier = r + 1 === store.length;
        const pause = slicer.tick();
        if (pause !== undefined) {
          await pause;
          if (signal !== undefined && isAborted(signal)) return err(abortReason(signal));
        }
      }
      return ok(this.rows);
    } finally {
      link?.release();
      timeout?.release();
    }
  }

  /** Reconciles the layout with store changes made since the last `extend`. */
  #sync(): void {
    const store = this.#store;
    if (this.#laidOut > 0) {
      const firstChanged = store.length === 0 || store.oidAt(0) !== this.#firstOid;
      if (firstChanged || store.length < this.#laidOut) this.invalidateFrom(0);
    }
    const pinnedRow = this.#pinnedTip === undefined ? -1 : store.indexOf(this.#pinnedTip);
    if (pinnedRow !== this.#pinnedRow) {
      const affected = Math.min(
        pinnedRow < 0 ? Infinity : pinnedRow,
        this.#pinnedRow < 0 ? Infinity : this.#pinnedRow,
      );
      this.#pinnedRow = pinnedRow;
      if (affected < this.#laidOut) this.invalidateFrom(affected);
    }
    if (this.#openFrontier && store.length > this.#laidOut) {
      this.invalidateFrom(this.#laidOut - 1);
    }
    this.#retargetPending();
  }

  /** Lines waiting for a parent OID that has loaded since now wait for its row. */
  #retargetPending(): void {
    for (const line of this.#lines) {
      if (typeof line.key !== 'string') continue;
      const key = line.key;
      // Pending keys are hex OIDs produced by store.parentOidAt.
      const row = this.#store.indexOf(key as Oid);
      if (row < 0) continue;
      if (row < this.#laidOut) {
        // Only a non-append change can load a parent above laid-out rows: start over.
        this.invalidateFrom(0);
        this.#retargetPending();
        return;
      }
      this.#unregister(line);
      line.key = row;
      this.#register(line);
      const words = this.#pendingEdges.get(key);
      if (words !== undefined) {
        for (const w of words) this.#edges[w] = (u32(this.#edges, w) & KIND_BIT) | row;
        this.#pendingEdges.delete(key);
      }
    }
  }

  #checkpoint(row: number): void {
    const last = this.#checkpoints[this.#checkpoints.length - 1];
    if (last !== undefined && last.row >= row) return;
    this.#checkpoints.push({ row, lines: cloneLines(this.#lines) });
  }

  #register(line: Line): void {
    const list = this.#byKey.get(line.key);
    if (list === undefined) this.#byKey.set(line.key, [line]);
    else list.push(line);
  }

  #unregister(line: Line): void {
    const list = this.#byKey.get(line.key);
    if (list === undefined) return;
    const i = list.indexOf(line);
    if (i >= 0) list.splice(i, 1);
    if (list.length === 0) this.#byKey.delete(line.key);
  }

  #removeLine(line: Line): void {
    const i = this.#lines.indexOf(line);
    if (i >= 0) this.#lines.splice(i, 1);
  }

  /** Leftmost column at or after the base that no live line uses. */
  #freeColumn(): number {
    const used = new Set<number>();
    for (const l of this.#lines) used.add(l.col);
    let c = this.#base;
    while (used.has(c)) c += 1;
    return c;
  }

  /** Lowest colour id no live line uses. */
  #freeColor(): number {
    const used = new Set<number>();
    for (const l of this.#lines) used.add(l.color);
    let c = 0;
    while (used.has(c)) c += 1;
    return c;
  }

  /** Column the commit at `row` takes, given the lines waiting for it. */
  #placement(row: number, waiting: readonly Line[] | undefined): number {
    if (row === this.#pinnedRow) return 0;
    let col = Infinity;
    for (const l of waiting ?? []) col = Math.min(col, l.col);
    return col;
  }

  /** The key of parent `slot` of `row`, or undefined when it gets no line. */
  #parentKey(row: number, parents: Uint32Array, slot: number): LineKey | undefined {
    const p = u32(parents, slot);
    if (p === NO_ROW) return this.#store.parentOidAt(row, slot);
    // A parent at or above its child violates the walk order (never with topo/date order).
    return p > row ? p : undefined;
  }

  #layoutRow(r: number): void {
    if (r === 0) this.#firstOid = this.#store.oidAt(0);
    const waiting = this.#byKey.get(r);
    this.#byKey.delete(r);
    let col = this.#placement(r, waiting);
    let own: Line | undefined;
    for (const l of waiting ?? []) {
      if (own === undefined && l.col === col) own = l;
      else this.#removeLine(l);
    }
    if (own === undefined) {
      if (col === Infinity) col = this.#freeColumn();
      own = {
        col,
        fromCol: col,
        color: this.#freeColor(),
        key: r,
        kind: 0,
        pinned: r === this.#pinnedRow,
      };
      this.#lines.push(own);
    }
    this.#ensureRows(r + 1);
    this.#lane[r] = Math.min(col, this.#maxColumn);
    this.#color[r] = own.color;

    const parents = this.#store.parentsOf(r);
    const joins: Join[] = [];
    const firstKey = parents.length > 0 ? this.#parentKey(r, parents, 0) : undefined;
    if (firstKey === undefined) {
      this.#removeLine(own);
    } else {
      own.key = firstKey;
      own.kind = 0;
      own.fromCol = col;
      this.#register(own);
    }
    for (let slot = 1; slot < parents.length; slot += 1) {
      const key = this.#parentKey(r, parents, slot);
      if (key === undefined) continue;
      let target: Line | undefined;
      for (const l of this.#byKey.get(key) ?? []) {
        if (target === undefined || l.col < target.col) target = l;
      }
      if (target !== undefined) {
        joins.push({ fromCol: col, target });
        continue;
      }
      const line: Line = {
        col: this.#freeColumn(),
        fromCol: col,
        color: this.#freeColor(),
        key,
        kind: 1,
        pinned: false,
      };
      this.#lines.push(line);
      this.#register(line);
    }
    if (this.#compact) this.#compactColumns();
    this.#emitEdges(r, joins);
  }

  /** Closes gaps: live lines take consecutive columns in their current order. */
  #compactColumns(): void {
    const sorted = this.#lines.filter((l) => !l.pinned).sort((a, b) => a.col - b.col);
    let c = this.#base;
    for (const l of sorted) {
      l.col = c;
      c += 1;
    }
  }

  #emitEdges(r: number, joins: readonly Join[]): void {
    const next = this.#byKey.get(r + 1);
    const nextCol = next === undefined ? 0 : this.#placement(r + 1, next);
    const words: number[] = [];
    const pendingKeys: (string | undefined)[] = [];
    const push = (fromCol: number, target: Line, kind: number): void => {
      const toCol = target.key === r + 1 ? nextCol : target.col;
      const toRow = typeof target.key === 'number' ? target.key : ROW_MASK;
      const from = Math.min(fromCol, this.#maxColumn);
      const to = Math.min(toCol, this.#maxColumn);
      words.push((from | (to << 16)) >>> 0, ((kind === 1 ? KIND_BIT : 0) | toRow) >>> 0);
      pendingKeys.push(typeof target.key === 'string' ? target.key : undefined);
    };
    for (const l of this.#lines) push(l.fromCol, l, l.kind);
    for (const j of joins) push(j.fromCol, j.target, 1);
    // Canonical order: by fromLane, toLane, then kind and target.
    const order = pendingKeys.map((_, i) => i);
    const w = (i: number, k: number): number => words[i * EDGE_WORDS + k] ?? 0;
    order.sort(
      (a, b) =>
        (w(a, 0) & 0xffff) - (w(b, 0) & 0xffff) ||
        (w(a, 0) >>> 16) - (w(b, 0) >>> 16) ||
        w(a, 1) - w(b, 1),
    );
    const start = u32(this.#edgeOffsets, r);
    const count = order.length;
    this.#ensureEdges((start + count) * EDGE_WORDS);
    let at = start * EDGE_WORDS;
    for (const i of order) {
      this.#edges[at] = w(i, 0);
      this.#edges[at + 1] = w(i, 1);
      const key = pendingKeys[i];
      if (key !== undefined) {
        const list = this.#pendingEdges.get(key);
        if (list === undefined) this.#pendingEdges.set(key, [at + 1]);
        else list.push(at + 1);
      }
      at += EDGE_WORDS;
    }
    this.#edgeOffsets[r + 1] = start + count;
    for (const l of this.#lines) l.fromCol = l.col;
  }

  #ensureRows(n: number): void {
    if (n <= this.#lane.length) return;
    const cap = Math.max(n, this.#lane.length * 2);
    this.#lane = grownU16(this.#lane, cap);
    this.#color = grownU16(this.#color, cap);
    this.#edgeOffsets = grownU32(this.#edgeOffsets, cap + 1);
  }

  #ensureEdges(words: number): void {
    if (words <= this.#edges.length) return;
    this.#edges = grownU32(this.#edges, Math.max(words, this.#edges.length * 2));
  }
}
