import { describe, expectTypeOf, it } from 'vitest';

import type { DiffLine } from '../model/index.js';

import { intralineDiff, type IntralinePair, type WordDiffSegment } from './index.js';

describe('intralineDiff types', () => {
  it('takes the domain DiffLine records directly and returns read-only pairs', () => {
    expectTypeOf(intralineDiff).parameter(0).toEqualTypeOf<readonly DiffLine[]>();
    expectTypeOf(intralineDiff).returns.toEqualTypeOf<readonly IntralinePair[]>();
  });
  it('exposes read-only pairs with word-diff segments', () => {
    expectTypeOf<IntralinePair['segments']>().toEqualTypeOf<readonly WordDiffSegment[]>();
    expectTypeOf<IntralinePair['delIndex']>().toBeNumber();
    expectTypeOf<IntralinePair['addIndex']>().toBeNumber();
    expectTypeOf<IntralinePair['similarity']>().toBeNumber();
  });
});
