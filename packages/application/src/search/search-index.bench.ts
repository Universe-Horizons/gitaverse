/**
 * Benchmarks of `SearchIndex` on 100 000 repository paths (testing.md §9; never asserted in unit
 * tests): building the index and typical palette queries. Target: a query below 50 ms.
 */
import { bench, describe } from 'vitest';

import { FakeProvider, entry } from './__fixtures__/fakes.js';
import { SearchIndex } from './search-index.js';

const total = 100_000;
const dirs = ['src', 'lib', 'packages/core', 'packages/ui', 'docs/guide', 'test/unit', 'test/e2e'];
const paths: string[] = [];
for (let i = 0; paths.length < total; i++) {
  const d = dirs[i % dirs.length] ?? 'src';
  paths.push(`${d}/module-${String(i % 997)}/component${String(i)}.${i % 3 === 0 ? 'ts' : 'tsx'}`);
}

const index = new SearchIndex();
index.register(
  new FakeProvider({ name: 'files', kind: 'file', entries: paths.map((p) => entry('file', p)) }),
);
await index.whenIdle();

describe('SearchIndex over 100k paths', () => {
  bench('build (list + store)', async () => {
    const i = new SearchIndex();
    i.register(
      new FakeProvider({
        name: 'files',
        kind: 'file',
        entries: paths.map((p) => entry('file', p)),
      }),
    );
    await i.whenIdle();
    i.dispose();
  });
  for (const q of ['a', 'src', 'comp1234', 'pkgui', 'e2e c99', 'zzzz']) {
    bench(`query "${q}"`, () => {
      index.query(q, { limit: 50 });
    });
  }
});
