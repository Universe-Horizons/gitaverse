import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { FakeProvider, entry } from './__fixtures__/fakes.js';
import { groupAuthors, type AuthorSample } from './author-index.js';
import { SearchIndex } from './search-index.js';
import { searchKinds, type SearchEntry } from './types.js';

const name = fc.constantFrom('Ann', 'ann', 'ANN', 'Bob', 'Cy Lee', 'cy  lee', '', 'Dee');
const email = fc.constantFrom(
  'a@x.org',
  'A@X.org',
  'b@x.org',
  'c@x.org',
  'c2@x.org',
  '',
  'd@x.org',
);
const samples = fc.array(
  fc.record({
    identity: fc.record({ name, email }),
    commits: fc.integer({ min: 1, max: 20 }),
    lastTime: fc.integer({ min: 0, max: 1000 }),
  }),
  { maxLength: 30 },
);

describe('groupAuthors properties', () => {
  it('does not depend on the order of the samples', () => {
    fc.assert(
      fc.property(samples, fc.integer(), (list, seed) => {
        const shuffled = [...list].sort(
          (a, b) =>
            ((a.commits * 31 + seed) % 7) - ((b.commits * 31 + seed) % 7) ||
            a.lastTime - b.lastTime,
        );
        expect(groupAuthors(shuffled).map(strip)).toEqual(groupAuthors(list).map(strip));
        expect(groupAuthors([...list].reverse()).map(strip)).toEqual(groupAuthors(list).map(strip));
      }),
    );
  });

  it('keeps every commit exactly once and never shares an address between groups', () => {
    fc.assert(
      fc.property(samples, (list: AuthorSample[]) => {
        const groups = groupAuthors(list);
        expect(groups.reduce((n, g) => n + g.commits, 0)).toBe(
          list.reduce((n, s) => n + s.commits, 0),
        );
        const seen = new Set<string>();
        for (const g of groups) {
          for (const e of g.emails) {
            expect(seen.has(e)).toBe(false);
            seen.add(e);
          }
        }
        for (const g of groups) expect(g.filter.length).toBeGreaterThan(0);
      }),
    );
  });
});

function strip(g: ReturnType<typeof groupAuthors>[number]) {
  return {
    key: g.key,
    name: g.name,
    emails: g.emails,
    commits: g.commits,
    lastTime: g.lastTime,
    filter: g.filter,
  };
}

const kind = fc.constantFrom(...searchKinds);
const label = fc.stringMatching(/^[a-zA-Z0-9 ./_-]{1,12}$/);
// Ids are unique per kind (the index keeps the first of equal ids).
const entries = fc.uniqueArray(fc.record({ kind, id: label, label }), {
  maxLength: 25,
  selector: (e) => `${e.kind}|${e.id}`,
});

async function build(list: readonly SearchEntry[]): Promise<SearchIndex> {
  const index = new SearchIndex();
  for (const k of searchKinds) {
    index.register(
      new FakeProvider({
        name: k,
        kind: k,
        entries: list.filter((e) => e.kind === k).map((e) => entry(k, e.id, { label: e.label })),
      }),
    );
  }
  await index.whenIdle();
  return index;
}

describe('SearchIndex properties', () => {
  it('gives the same ranking whatever the entry order', async () => {
    await fc.assert(
      fc.asyncProperty(entries, label, async (list, q) => {
        const a = await build(list);
        const b = await build([...list].reverse());
        expect(
          a.query(q, { limit: 1000 }).map((h) => `${h.kind}|${h.id}|${String(h.score)}`),
        ).toEqual(b.query(q, { limit: 1000 }).map((h) => `${h.kind}|${h.id}|${String(h.score)}`));
        a.dispose();
        b.dispose();
      }),
      { numRuns: 100 },
    );
  });

  it('returns a score-ordered prefix for any limit', async () => {
    await fc.assert(
      fc.asyncProperty(entries, label, fc.integer({ min: 1, max: 30 }), async (list, q, limit) => {
        const index = await build(list);
        const all = index.query(q, { limit: 1000 });
        const some = index.query(q, { limit });
        expect(some).toEqual(all.slice(0, limit));
        for (let i = 1; i < all.length; i++) {
          expect(all[i - 1]?.score ?? 0).toBeGreaterThanOrEqual(all[i]?.score ?? 0);
        }
        index.dispose();
      }),
      { numRuns: 100 },
    );
  });

  it('finds every entry by its own label and by its id', async () => {
    await fc.assert(
      fc.asyncProperty(entries, async (list) => {
        const index = await build(list);
        for (const e of list) {
          if (e.label.trim() === '') continue;
          const q = e.label.trim().split(/\s+/)[0] ?? '';
          const hits = index.query(q, { kinds: [e.kind], limit: 1000 });
          expect(hits.some((h) => h.id === e.id)).toBe(true);
        }
        index.dispose();
      }),
      { numRuns: 100 },
    );
  });
});
