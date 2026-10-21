import { describe, expect, it } from 'vitest';

import {
  DEFAULT_INITIAL_COMMIT_LIMIT,
  appStateSchemas,
  defaultGraphColumns,
  defaultPerRepoUiState,
  emptyDocs,
  graphFiltersSchema,
  openTabSchema,
  pathKey,
  perRepoUiStateSchema,
  recentRepoSchema,
  trimTrailingSeparators,
} from './model.js';

describe('pathKey', () => {
  it('trims trailing separators on POSIX paths and keeps case', () => {
    expect(pathKey('/home/me/Repo/')).toBe('/home/me/Repo');
    expect(pathKey('/home/me/Repo///')).toBe('/home/me/Repo');
    expect(pathKey('/home/me/repo')).not.toBe(pathKey('/home/me/Repo'));
  });
  it('compares Windows drive paths case-insensitively and with / for \\', () => {
    expect(pathKey('C:\\Users\\Me\\Repo\\')).toBe(pathKey('c:/users/me/repo'));
    expect(pathKey('\\\\server\\Share\\Repo')).toBe(pathKey('\\\\SERVER\\share\\repo\\'));
  });
  it('keeps roots intact', () => {
    expect(trimTrailingSeparators('/')).toBe('/');
    expect(trimTrailingSeparators('//')).toBe('/');
    expect(trimTrailingSeparators('C:\\')).toBe('C:\\');
    expect(trimTrailingSeparators('C:/')).toBe('C:/');
    expect(trimTrailingSeparators('C:\\\\')).toBe('C:\\');
  });
  it('handles paths with spaces and unicode', () => {
    expect(pathKey('/tmp/my repo/日本語/')).toBe('/tmp/my repo/日本語');
  });
});

describe('schemas', () => {
  it('rejects empty paths, negative order and unknown column ids', () => {
    expect(recentRepoSchema.safeParse({ path: '', lastOpenedAt: 1, missing: false }).success).toBe(
      false,
    );
    expect(openTabSchema.safeParse({ repoPath: '/a', order: -1 }).success).toBe(false);
    expect(
      perRepoUiStateSchema.safeParse({ graphColumns: [{ id: 'nope', visible: true }] }).success,
    ).toBe(false);
  });
  it('fills defaults for a partial per-repo state', () => {
    expect(perRepoUiStateSchema.parse({})).toEqual(defaultPerRepoUiState());
  });
  it('enforces the initial commit limit range', () => {
    expect(perRepoUiStateSchema.safeParse({ initialCommitLimit: 499 }).success).toBe(false);
    expect(perRepoUiStateSchema.safeParse({ initialCommitLimit: 500 }).success).toBe(true);
    expect(perRepoUiStateSchema.safeParse({ initialCommitLimit: 1.5 }).success).toBe(false);
    expect(perRepoUiStateSchema.safeParse({ initialCommitLimit: 1_000_001 }).success).toBe(false);
  });
  it('validates filter ref names and omits absent optional flags', () => {
    const ok = graphFiltersSchema.parse({ hidden: ['refs/heads/main'], soloed: [] });
    expect(Object.keys(ok).sort()).toEqual(['hidden', 'soloed']);
    expect(graphFiltersSchema.safeParse({ hidden: ['bad name'], soloed: [] }).success).toBe(false);
    const full = graphFiltersSchema.parse({
      hidden: [],
      soloed: [],
      hideRemotes: true,
      hideTags: false,
      hideStashes: true,
      smart: false,
      authors: ['Ana'],
      firstParent: true,
    });
    expect(full.authors).toEqual(['Ana']);
    expect(full.firstParent).toBe(true);
  });
  it('rejects a document with the wrong schemaVersion', () => {
    expect(appStateSchemas.recents.safeParse({ schemaVersion: 2, items: [] }).success).toBe(false);
    expect(appStateSchemas.tabs.safeParse({ items: [] }).success).toBe(false);
  });
  it('accepts a repo key such as __proto__ without polluting prototypes', () => {
    const doc = JSON.parse(
      '{"schemaVersion":1,"repos":[{"key":"__proto__","state":{}}]}',
    ) as unknown;
    const parsed = appStateSchemas.repoUi.parse(doc);
    expect(parsed.repos[0]?.key).toBe('__proto__');
    expect(({} as Record<string, unknown>)['graphColumns']).toBeUndefined();
  });
  it('ignores unknown properties (forward compatibility)', () => {
    const parsed = appStateSchemas.favourites.parse({
      schemaVersion: 1,
      items: [{ path: '/a', addedAt: 1, future: true }],
    });
    expect(parsed.items[0]).toEqual({ path: '/a', addedAt: 1 });
  });
  it('has default columns Branch/Tag, Graph, Message visible', () => {
    expect(defaultGraphColumns.filter((c) => c.visible).map((c) => c.id)).toEqual([
      'refs',
      'graph',
      'message',
    ]);
    expect(defaultPerRepoUiState().initialCommitLimit).toBe(DEFAULT_INITIAL_COMMIT_LIMIT);
    expect(emptyDocs().repoUi.repos).toEqual([]);
  });
});
