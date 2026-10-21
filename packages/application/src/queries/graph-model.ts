/**
 * The walk state behind graph handles: a commit store, its lane layout and how to load more.
 * Handles that show the same walk share one model (a handle replaced only because labels or
 * synthetic rows changed); `loadMore` on any of them grows the shared model (rows are only
 * appended, so rows already read stay valid).
 */
import {
  CommitGraphStore,
  oidToBytes,
  type ColumnarBatch,
  type LaneRows,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  abortReason,
  err,
  ok,
  onAbort,
  yieldEvery,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type {
  GraphLayoutPort,
  GraphQuery,
  GraphSourcePort,
  LaneLayoutOptions,
} from '@git-averse/ports';

import type { GraphLayoutFactory } from './domain-graph-layout.js';

/** How the next page is loaded: the walk's query and how many of its commits were streamed. */
export interface Paging {
  /** The query without `limit`/`skip` (tips pinned as object ids). */
  readonly query: GraphQuery;
  /** Commits of `query` streamed so far (the `skip` of the next page). */
  streamed: number;
}

/** Store, layout and paging of one walk. */
export class GraphModel {
  readonly store: CommitGraphStore;
  readonly layout: GraphLayoutPort;
  readonly layoutOptions: LaneLayoutOptions;
  readonly paging: Paging;
  readonly order: 'topo' | 'date';
  readonly commitGraph: 'present' | 'absent';
  lanes: LaneRows | undefined;
  laidOut = 0;
  /** The walk is exhausted (every commit of `paging.query` is in the store). */
  exhausted: boolean;
  #queue: Promise<unknown> = Promise.resolve();

  constructor(init: {
    readonly oidLen: 20 | 32;
    readonly layout: GraphLayoutFactory;
    readonly layoutOptions: LaneLayoutOptions;
    readonly paging: Paging;
    readonly order: 'topo' | 'date';
    readonly commitGraph: 'present' | 'absent';
    readonly exhausted: boolean;
    readonly initialCapacity?: number;
  }) {
    this.store = new CommitGraphStore({
      oidLen: init.oidLen,
      ...(init.initialCapacity === undefined ? {} : { initialCapacity: init.initialCapacity }),
    });
    this.layoutOptions = init.layoutOptions;
    this.layout = init.layout(this.store, init.layoutOptions);
    this.paging = init.paging;
    this.order = init.order;
    this.commitGraph = init.commitGraph;
    this.exhausted = init.exhausted;
  }

  /** Every loaded commit is laid out and the walk is exhausted. */
  get complete(): boolean {
    return this.exhausted && this.laidOut === this.store.length;
  }

  /**
   * Runs `fn` after every earlier `run` finished (the store must not change during a layout).
   * A caller whose signal aborts while queued gets its abort reason without running.
   */
  run<T>(fn: () => AsyncResult<T>, signal: AbortSignal | undefined): AsyncResult<T> {
    const previous = this.#queue;
    const task = (async (): AsyncResult<T> => {
      if (signal === undefined) {
        await previous;
        return fn();
      }
      let leave = { release: (): void => undefined };
      const aborted = new Promise<'aborted'>((resolve) => {
        leave = onAbort(signal, () => {
          resolve('aborted');
        });
      });
      const first = await Promise.race([previous.then(() => 'ready' as const), aborted]);
      leave.release();
      if (first === 'aborted') {
        // Keep the queue ordered: later tasks still wait for `previous`.
        await previous;
        return err(abortReason(signal));
      }
      return fn();
    })();
    this.#queue = task.then(
      () => undefined,
      () => undefined,
    );
    return task;
  }

  /**
   * Lays out every loaded row not laid out yet.
   *
   * @returns Err with `Cancelled`/`Timeout` (rows finished before stay laid out).
   */
  async layOut(o: CallOptions): AsyncResult<void> {
    const n = this.store.length;
    if (this.laidOut >= n) return ok(undefined);
    const r = await this.layout.extend(this.store, this.laidOut, n, this.layoutOptions, o);
    // On failure the layout keeps the rows it finished; the next extend continues from there.
    if (!r.ok) return r;
    this.lanes = r.value;
    this.laidOut = Math.min(r.value.lane.length, this.store.length);
    return ok(undefined);
  }

  /**
   * Streams up to `limit` more commits of the walk (all remaining when `undefined`), appending
   * and laying out every batch, and calls `progress` after each.
   *
   * @returns the number of commits streamed; Err from the source or the layout. Batches that
   *   arrived before a failure stay in the store (`paging.streamed` counts them).
   */
  async load(
    source: GraphSourcePort,
    repo: RepositoryInfo,
    limit: number | undefined,
    o: CallOptions,
    progress: () => void,
  ): AsyncResult<number> {
    const before = await this.layOut(o);
    if (!before.ok) return before;
    if (this.exhausted || this.paging.query.include.length === 0) {
      this.exhausted = true;
      return ok(0);
    }
    const query: GraphQuery = {
      ...this.paging.query,
      ...(this.paging.streamed > 0 ? { skip: this.paging.streamed } : {}),
      ...(limit === undefined ? {} : { limit }),
    };
    const stream = source.stream(repo, query, o);
    let count = 0;
    let failure: Result<never> | undefined;
    for await (const batch of stream) {
      this.store.append(batch);
      count += batch.count;
      this.paging.streamed += batch.count;
      const laid = await this.layOut(o);
      if (!laid.ok) {
        failure = laid;
        break;
      }
      progress();
    }
    if (failure !== undefined) {
      stream.cancel();
      return failure;
    }
    const done = await stream.completion;
    if (!done.ok) return done;
    if (limit === undefined || count < limit) this.exhausted = true;
    return ok(count);
  }
}

/** Rows per batch when copying a store into another one. */
const copyBatchRows = 4096;

/**
 * Columnar batches holding rows `[0, store.length)` of `store` (for the replacement fast path:
 * new commits first, then the old rows, without walking the history again). Yields to the event
 * loop between batches.
 */
export async function* storeBatches(
  store: CommitGraphStore,
  clock: TimerSource,
  signal: AbortSignal | undefined,
): AsyncGenerator<ColumnarBatch, Result<undefined>> {
  const slicer = yieldEvery(8, clock);
  const len = store.oidLen;
  for (let from = 0; from < store.length; from += copyBatchRows) {
    if (signal?.aborted === true) return err(abortReason(signal));
    const to = Math.min(store.length, from + copyBatchRows);
    const count = to - from;
    const oids = new Uint8Array(count * len);
    const parentOffsets = new Uint32Array(count + 1);
    const parentChunks: Uint8Array[] = [];
    const authorTimes = new Float64Array(count);
    const authorNames: string[] = [];
    const authorEmails: string[] = [];
    const subjects: string[] = [];
    const isMerge = new Uint8Array(count);
    let parents = 0;
    for (let k = 0; k < count; k++) {
      const row = from + k;
      oids.set(store.oidBytesAt(row), k * len);
      const ps = store.parentsOf(row);
      for (let slot = 0; slot < ps.length; slot++) {
        const p = ps[slot] ?? 0xffffffff;
        parentChunks.push(
          p === 0xffffffff ? oidToBytes(store.parentOidAt(row, slot)) : store.oidBytesAt(p),
        );
      }
      parents += ps.length;
      parentOffsets[k + 1] = parents;
      authorTimes[k] = store.timeAt(row);
      const who = store.authors.get(store.authorAt(row));
      authorNames.push(who.name);
      authorEmails.push(who.email);
      subjects.push(store.subjectAt(row));
      isMerge[k] = store.isMergeAt(row) ? 1 : 0;
    }
    const parentOids = new Uint8Array(parents * len);
    parentChunks.forEach((chunk, i) => {
      parentOids.set(chunk, i * len);
    });
    yield {
      count,
      oidLen: len,
      oids,
      parentOffsets,
      parentOids,
      authorTimes,
      authorNames,
      authorEmails,
      subjects,
      isMerge,
    };
    const pause = slicer.tick();
    if (pause !== undefined) await pause;
  }
  return ok(undefined);
}
