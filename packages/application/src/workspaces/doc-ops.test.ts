import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  addWorkspace,
  collectGarbage,
  ensureRepo,
  reconcileSynced,
  uniqueName,
  viewOf,
} from './doc-ops.js';
import { emptyDocument, uniqueId, workspacesDocumentSchema } from './model.js';

const src = { kind: 'folder' as const, source: '/src', name: 'src' };

describe('doc-ops', () => {
  it('ensureRepo reuses records by path and makes unique ids', () => {
    let doc = emptyDocument();
    const a = ensureRepo(doc, '/x/app', 1);
    doc = a.doc;
    const b = ensureRepo(doc, '/y/app', 2);
    doc = b.doc;
    expect([a.record.id, b.record.id]).toEqual(['app', 'app-2']);
    expect(ensureRepo(doc, '/x/app', 3).created).toBe(false);
    expect(ensureRepo(doc, 'C:\\Z\\App', 3).record.id).toBe('app-3');
  });
  it('uniqueName and uniqueId', () => {
    const { doc } = addWorkspace(emptyDocument(), { name: 'Work', kind: 'manual' }, 1);
    expect(uniqueName(doc, 'work')).toBe('work (2)');
    expect(uniqueName(doc, 'Other')).toBe('Other');
    expect(uniqueId('Ünïcode Ñame!', 'x', new Set())).toBe('unicode-name');
    expect(uniqueId('***', 'fallback', new Set(['fallback']))).toBe('fallback-2');
  });
  it('reconcile adds, removes, keeps favourites and honours exclusions', () => {
    let o = reconcileSynced(emptyDocument(), src, [{ path: '/src/a' }, { path: '/src/b' }], 1);
    expect(o.created).toBe(true);
    expect(o.added).toHaveLength(2);
    const favId = o.doc.repos[0]?.id ?? '';
    let doc = {
      ...o.doc,
      repos: o.doc.repos.map((r) => (r.id === favId ? { ...r, favourite: true } : r)),
    };
    doc = {
      ...doc,
      workspaces: doc.workspaces.map((w) => ({ ...w, excluded: ['/src/b'] })),
    };
    o = reconcileSynced(doc, src, [{ path: '/src/a' }, { path: '/src/b' }, { path: '/src/c' }], 2);
    expect(o.created).toBe(false);
    expect(o.removed).toHaveLength(1);
    expect(o.doc.repos.map((r) => r.path)).toEqual(['/src/a', '/src/c']);
    // The favourite record survives even when no workspace lists it any more.
    o = reconcileSynced(o.doc, src, [], 3);
    expect(o.doc.repos.map((r) => r.id)).toEqual([favId]);
  });
  it('reconcile scales linearly with thousands of entries and records', () => {
    const many = Array.from({ length: 5000 }, (_, i) => ({ path: `/src/r${String(i)}` }));
    const first = reconcileSynced(emptyDocument(), src, many, 1);
    expect(first.added).toHaveLength(5000);
    expect(new Set(first.doc.repos.map((r) => r.id)).size).toBe(5000);
    const t0 = performance.now();
    const again = reconcileSynced(first.doc, src, [...many].reverse(), 2);
    expect(performance.now() - t0).toBeLessThan(1500);
    expect(again.added).toEqual([]);
    expect(again.doc.repos).toHaveLength(5000);
    expect(again.doc.workspaces[0]?.repoIds[0]).toBe(first.doc.workspaces[0]?.repoIds[4999]);
    expect(workspacesDocumentSchema.safeParse(again.doc).success).toBe(true);
  });
  it('reconcile gives colliding names a suffix and dedupes entries', () => {
    let doc = addWorkspace(emptyDocument(), { name: 'src', kind: 'manual' }, 1).doc;
    const o = reconcileSynced(doc, src, [{ path: '/src/a' }, { path: '/src/a/' }], 1);
    doc = o.doc;
    expect(doc.workspaces.map((w) => w.name)).toEqual(['src', 'src (2)']);
    expect(doc.workspaces[1]?.repoIds).toHaveLength(1);
  });
  it('collectGarbage keeps unchanged documents identical', () => {
    const d = emptyDocument();
    expect(collectGarbage(d)).toBe(d);
  });
  it('viewOf names repos by alias or folder and marks missing', () => {
    const o = reconcileSynced(
      emptyDocument(),
      src,
      [{ path: '/src/a', alias: 'Alpha' }, { path: '/src/b' }],
      1,
    );
    const ws = o.doc.workspaces[0];
    if (ws === undefined) throw new Error('no workspace');
    const v = viewOf(o.doc, ws, new Map([['b', true]]));
    expect(v.repos.map((r) => r.name)).toEqual(['Alpha', 'b']);
    expect(v.repos.map((r) => r.missing)).toEqual([undefined, true]);
  });
});

describe('doc-ops (properties)', () => {
  const pathArb = fc.constantFrom('/s/a', '/s/b', '/s/c', '/s/d', '/s/A', '/t/a');
  it('reconcile keeps the document valid and the workspace equal to the entries', () => {
    fc.assert(
      fc.property(
        fc.array(fc.array(pathArb, { maxLength: 6 }), { minLength: 1, maxLength: 5 }),
        (rounds) => {
          let doc = emptyDocument();
          let t = 0;
          for (const paths of rounds) {
            const o = reconcileSynced(
              doc,
              src,
              paths.map((path) => ({ path })),
              ++t,
            );
            doc = o.doc;
            expect(workspacesDocumentSchema.safeParse(doc).success).toBe(true);
            const ws = doc.workspaces[0];
            const listed = (ws?.repoIds ?? []).map(
              (id) => doc.repos.find((r) => r.id === id)?.path,
            );
            expect(new Set(listed)).toEqual(new Set(paths));
          }
        },
      ),
    );
  });
});
