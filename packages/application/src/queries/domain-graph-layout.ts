/**
 * `DomainGraphLayout`: the TypeScript lane layout of `domain/graph` behind `GraphLayoutPort`.
 */
import {
  LaneLayout,
  type GraphStoreView as DomainGraphStoreView,
  type LaneLayoutOptions,
  type LaneRows,
} from '@git-averse/domain';
import { type AsyncResult, type CallOptions, type TimerSource } from '@git-averse/kernel';
import type { GraphLayoutPort, GraphStoreView } from '@git-averse/ports';

import { invalidArgument } from './internal/call.js';

/** Builds the layout of one store (the `layout` dependency of `CommitGraphService`). */
export type GraphLayoutFactory = (
  store: DomainGraphStoreView,
  opts: LaneLayoutOptions,
) => GraphLayoutPort;

/**
 * Adapts domain's incremental, time-sliced {@link LaneLayout} to {@link GraphLayoutPort}
 * (Adapter, Strategy: a worker-thread or native layout can replace it).
 *
 * One instance lays out one store with fixed options, given at construction: `extend` refuses
 * another store with `InvalidArgument` and ignores its `opts` argument (a layout cannot change
 * strategy half-way; build a new one instead). Laying out `[0, n)` in any number of `extend`
 * calls equals one call, also when the store grew by `append` in between.
 */
export class DomainGraphLayout implements GraphLayoutPort {
  readonly #store: DomainGraphStoreView;
  readonly #layout: LaneLayout;

  constructor(store: DomainGraphStoreView, opts: LaneLayoutOptions, clock: TimerSource) {
    this.#store = store;
    this.#layout = new LaneLayout(store, opts, clock);
  }

  /** A {@link GraphLayoutFactory} creating `DomainGraphLayout`s on `clock`. */
  static factory(clock: TimerSource): GraphLayoutFactory {
    return (store, opts) => new DomainGraphLayout(store, opts, clock);
  }

  /** Rows laid out so far. */
  get length(): number {
    return this.#layout.length;
  }

  /**
   * Lays out rows up to `to` and returns every row laid out so far.
   *
   * @returns Err with `InvalidArgument` for another store or an out-of-range window,
   *   `Cancelled`/`Timeout` from `o` (rows finished before stay laid out).
   */
  extend(
    store: GraphStoreView,
    from: number,
    to: number,
    _opts: LaneLayoutOptions,
    o?: CallOptions,
  ): AsyncResult<LaneRows> {
    if (store !== this.#store) {
      return Promise.resolve(
        invalidArgument(
          'error.graph.layoutStore',
          'This layout belongs to another commit graph store.',
        ),
      );
    }
    return this.#layout.extend(from, to, o);
  }
}
