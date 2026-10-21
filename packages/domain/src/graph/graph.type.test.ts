import { describe, expectTypeOf, it } from 'vitest';

import type { AsyncResult } from '@git-averse/kernel';

import type { Identity, Oid, RefName, Revspec } from '../model/index.js';

import {
  CommitGraphStore,
  type LaneLayout,
  type NearestBranchResolver,
  resolveGraphQuery,
  type ColumnarBatch,
  type GraphQuery,
  type GraphStoreView,
  type LaneRows,
  type RowRange,
  type SyntheticRow,
} from './index.js';

describe('graph public types', () => {
  it('GraphStoreView is read-only', () => {
    expectTypeOf<GraphStoreView>().not.toHaveProperty('append');
    expectTypeOf<GraphStoreView>().not.toHaveProperty('prepend');
    expectTypeOf<GraphStoreView>().not.toHaveProperty('pendingParents');
    const view: GraphStoreView = new CommitGraphStore({ oidLen: 20 });
    // Compile-time only: never called, the assignments must not type-check.
    const writes = (v: GraphStoreView): void => {
      // @ts-expect-error length is readonly
      v.length = 3;
      // @ts-expect-error bytes is readonly
      v.bytes = 3;
      // @ts-expect-error oidLen is readonly
      v.oidLen = 32;
      // @ts-expect-error authors is readonly
      v.authors = new CommitGraphStore({ oidLen: 20 }).authors;
    };
    expectTypeOf(writes).toBeFunction();
    expectTypeOf(view.oidAt).returns.toEqualTypeOf<Oid>();
    expectTypeOf(view.parentsOf).returns.toEqualTypeOf<Uint32Array>();
    expectTypeOf(view.authors.get).returns.toEqualTypeOf<Identity>();
  });

  it('CommitGraphStore is a GraphStoreView with mutators', () => {
    expectTypeOf<CommitGraphStore>().toExtend<GraphStoreView>();
    expectTypeOf<CommitGraphStore['append']>().toEqualTypeOf<(b: ColumnarBatch) => RowRange>();
    expectTypeOf<CommitGraphStore['pendingParents']>().returns.toEqualTypeOf<readonly Oid[]>();
  });

  it('LaneLayout.extend is an AsyncResult of LaneRows', () => {
    expectTypeOf<LaneLayout['extend']>().returns.toEqualTypeOf<AsyncResult<LaneRows>>();
    expectTypeOf<LaneRows['lane']>().toEqualTypeOf<Uint16Array>();
    expectTypeOf<LaneRows['edges']>().toEqualTypeOf<Uint32Array>();
  });

  it('resolveGraphQuery returns a plain GraphQuery with Revspec tips', () => {
    expectTypeOf(resolveGraphQuery).returns.toEqualTypeOf<GraphQuery>();
    expectTypeOf<GraphQuery['include']>().toEqualTypeOf<readonly Revspec[]>();
    expectTypeOf<NearestBranchResolver['nearest']>().returns.toEqualTypeOf<RefName | undefined>();
  });

  it('SyntheticRow is a discriminated union', () => {
    expectTypeOf<SyntheticRow['kind']>().toEqualTypeOf<'wip' | 'stash'>();
  });
});
