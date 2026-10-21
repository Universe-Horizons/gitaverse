import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { InMemoryDocumentStore, arb } from '@git-averse/testing';

import { harness } from './__fixtures__/harness.js';
import {
  appStateSchemas,
  documentNames,
  graphColumnIds,
  perRepoUiStateSchema,
  type OpenTab,
} from './model.js';

const pathArb = fc
  .array(fc.stringMatching(/^[A-Za-z0-9 _.\u00e9\u65e5\u672c-]{1,12}$/), {
    minLength: 1,
    maxLength: 4,
  })
  .map((parts) => `/${parts.join('/')}`.replace(/\s+$/u, 'x'));

const refArb = fc.stringMatching(/^[a-z][a-z0-9-]{0,10}$/).map((s) => `refs/heads/${s}`);

/** Domain `GraphFilters`: optional flags are absent, never `undefined`. */
const filtersArb = fc.record(
  {
    hidden: fc.array(arb.refName, { maxLength: 3 }),
    soloed: fc.array(arb.refName, { maxLength: 3 }),
    hideRemotes: fc.boolean(),
    hideTags: fc.boolean(),
    hideStashes: fc.boolean(),
    smart: fc.boolean(),
    authors: fc.array(fc.string({ maxLength: 12 }), { maxLength: 3 }),
    firstParent: fc.boolean(),
  },
  { requiredKeys: ['hidden', 'soloed'] },
);

const uiPatchArb = fc.record({
  graphColumns: fc.array(
    fc.record({
      id: fc.constantFrom(...graphColumnIds),
      visible: fc.boolean(),
      width: fc.option(fc.integer({ min: 16, max: 4000 }), { nil: undefined }),
    }),
    { maxLength: 6 },
  ),
  hiddenRefs: fc.array(refArb, { maxLength: 5 }),
  soloedRefs: fc.array(refArb, { maxLength: 5 }),
  filters: filtersArb,
  initialCommitLimit: fc.integer({ min: 500, max: 100_000 }),
});

const aliasArb = fc.string({ minLength: 1, maxLength: 8 });

const recentArb = fc.record(
  { path: pathArb, alias: aliasArb, lastOpenedAt: fc.nat(), missing: fc.boolean() },
  { requiredKeys: ['path', 'lastOpenedAt', 'missing'] },
);

const tabArb = fc.record(
  { repoPath: pathArb, alias: aliasArb, worktreeGroup: pathArb, order: fc.nat({ max: 1000 }) },
  { requiredKeys: ['repoPath', 'order'] },
);

describe('property: any schema-valid state survives save/load', () => {
  it('recents, favourites, tabs and repo ui round-trip through the store', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.array(pathArb, { maxLength: 8 }),
        fc.array(pathArb, { maxLength: 8 }),
        fc.uniqueArray(pathArb, { maxLength: 6 }),
        fc.array(fc.tuple(fc.string({ minLength: 1, maxLength: 8 }), uiPatchArb), { maxLength: 4 }),
        async (recents, favs, tabPaths, ui) => {
          const a = harness(new InMemoryDocumentStore());
          for (const p of recents) expect((await a.service.recents.touch(p)).ok).toBe(true);
          for (const p of favs) expect((await a.service.favourites.add(p)).ok).toBe(true);
          const tabs: OpenTab[] = tabPaths.map((repoPath, order) => ({ repoPath, order }));
          const seenKeys = new Set<string>();
          expect((await a.service.tabs.set(tabs)).ok).toBe(true);
          for (const [key, patch] of ui) {
            seenKeys.add(key);
            expect((await a.service.repoUi.update(key, patch)).ok).toBe(true);
          }
          const b = harness(a.store, a.clock);
          expect((await b.service.load()).ok).toBe(true);
          expect(b.service.recents.list()).toEqual(a.service.recents.list());
          expect(b.service.favourites.list()).toEqual(a.service.favourites.list());
          expect(b.service.tabs.list()).toEqual(a.service.tabs.list());
          for (const key of seenKeys) {
            expect(b.service.repoUi.get(key)).toEqual(a.service.repoUi.get(key));
          }
          a.service.dispose();
          b.service.dispose();
        },
      ),
      { numRuns: 60 },
    );
  });

  it('any schema-valid document already in the store loads unchanged and is not rewritten', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.array(recentArb, { maxLength: 50 }),
        fc.array(tabArb, { maxLength: 20 }),
        fc.uniqueArray(fc.tuple(fc.string({ minLength: 1, maxLength: 8 }), uiPatchArb), {
          maxLength: 4,
          selector: ([key]) => key,
        }),
        async (recents, tabs, ui) => {
          const h = harness();
          const docs = {
            recents: { schemaVersion: 1, items: recents },
            tabs: { schemaVersion: 1, items: tabs },
            repoUi: { schemaVersion: 1, repos: ui.map(([key, state]) => ({ key, state })) },
          } as const;
          for (const key of ['recents', 'tabs', 'repoUi'] as const) {
            expect(appStateSchemas[key].safeParse(docs[key]).success).toBe(true);
            h.store.simulateExternalChange(documentNames[key], docs[key]);
          }
          expect((await h.service.load()).ok).toBe(true);
          expect(h.service.recents.list()).toEqual(recents);
          expect(h.service.tabs.list()).toEqual(tabs);
          for (const [key, state] of ui) {
            expect(h.service.repoUi.get(key)).toEqual(perRepoUiStateSchema.parse(state));
          }
          // A current-version document is never rewritten on load.
          expect(h.store.writes).toHaveLength(3);
          h.service.dispose();
        },
      ),
      { numRuns: 40 },
    );
  });

  it('every stored document validates against the current schema', async () => {
    await fc.assert(
      fc.asyncProperty(fc.array(pathArb, { maxLength: 60 }), async (paths) => {
        const h = harness();
        for (const p of paths) await h.service.recents.touch(p);
        const r = await h.store.read('appstate/recents');
        expect(r.ok).toBe(true);
        if (r.ok && r.value) {
          expect(appStateSchemas.recents.safeParse(r.value.doc).success).toBe(true);
        }
        expect(h.service.recents.list().length).toBeLessThanOrEqual(50);
      }),
      { numRuns: 30 },
    );
  });

  it('recents are unique by path and most recent first for any touch sequence', async () => {
    await fc.assert(
      fc.asyncProperty(fc.array(pathArb, { minLength: 1, maxLength: 30 }), async (paths) => {
        const h = harness();
        for (const p of paths) {
          await h.clock.advance(1);
          await h.service.recents.touch(p);
        }
        const list = h.service.recents.list();
        expect(new Set(list.map((r) => r.path)).size).toBe(list.length);
        expect(list[0]?.path).toBe(paths.at(-1));
        const times = list.map((r) => r.lastOpenedAt);
        expect([...times].sort((x, y) => y - x)).toEqual(times);
      }),
      { numRuns: 60 },
    );
  });
});
