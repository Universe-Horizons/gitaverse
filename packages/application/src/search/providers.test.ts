import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { AppError, err, ok, type Release } from '@git-averse/kernel';
import { scenarioBuilder } from '@git-averse/testing';

import type { CommandDescriptor } from '../commands/index.js';
import { branchy, sessionOf } from '../queries/__fixtures__/harness.js';
import { RefsService } from '../queries/index.js';
import type { RepoSummary } from '../session/index.js';

import {
  baseName,
  branchProvider,
  commandProvider,
  fileProvider,
  listProvider,
  repoProvider,
  tagProvider,
  worktreeProvider,
  type RegistryView,
} from './providers.js';
import type { SearchEntry, SearchSession } from './types.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function open(b = branchy()): Promise<TestSession> {
  const { s } = await sessionOf(b.build());
  sessions.push(s);
  return s;
}

async function entriesOf(
  p: { list(s: SearchSession | undefined, o?: { signal?: AbortSignal }): Promise<unknown> },
  s?: SearchSession,
): Promise<SearchEntry[]> {
  const r = (await p.list(s)) as { ok: boolean; value: SearchEntry[] };
  if (!r.ok) throw new Error('list failed');
  return r.value;
}

describe('baseName', () => {
  it('handles both separators, trailing separators and roots', () => {
    expect(baseName('/home/me/project')).toBe('project');
    expect(baseName('C:\\Users\\me\\project\\')).toBe('project');
    expect(baseName('project')).toBe('project');
    expect(baseName('/')).toBe('/');
    expect(baseName('')).toBe('');
    expect(baseName('/a//b//')).toBe('b');
  });
});

describe('branchProvider and tagProvider', () => {
  it('lists local and remote branches, marking the current one', async () => {
    const s = await open();
    const entries = await entriesOf(branchProvider(new RefsService()), s);
    const byId = new Map(entries.map((e) => [e.id, e]));
    expect(byId.get('refs/heads/main')).toMatchObject({
      kind: 'branch',
      label: 'main',
      detail: 'current',
    });
    expect(byId.get('refs/heads/feature')).toMatchObject({ label: 'feature', detail: 'local' });
    expect(byId.get('refs/remotes/origin/main')).toMatchObject({
      label: 'origin/main',
      detail: 'remote',
    });
    expect(entries.every((e) => e.kind === 'branch')).toBe(true);
    expect(entries.some((e) => e.id.startsWith('refs/tags/'))).toBe(false);
  });

  it('lists tags', async () => {
    const s = await open();
    const entries = await entriesOf(tagProvider(new RefsService()), s);
    expect(entries).toEqual([{ kind: 'tag', id: 'refs/tags/v1', label: 'v1', detail: 'tag' }]);
  });

  it('refreshes on the refs areas (and HEAD for branches)', () => {
    const refs = new RefsService();
    expect(branchProvider(refs).areas).toEqual(['refs', 'head']);
    expect(tagProvider(refs).areas).toEqual(['refs']);
    expect(branchProvider(refs).scope).toBe('repo');
  });

  it('lists nothing without a session', async () => {
    expect(await entriesOf(branchProvider(new RefsService()))).toEqual([]);
    expect(await entriesOf(tagProvider(new RefsService()))).toEqual([]);
  });

  it('passes engine failures through', async () => {
    const s = await open();
    const failing = { list: () => Promise.resolve(err(AppError.cancelled())) };
    const r = await branchProvider(failing).list(s);
    expect(!r.ok && r.error.code).toBe('Cancelled');
    const t = await tagProvider(failing).list(s);
    expect(t.ok).toBe(false);
  });
});

describe('fileProvider', () => {
  async function nested(): Promise<TestSession> {
    const b = scenarioBuilder({ path: '/repo' });
    b.commit('c', {
      files: {
        'README.md': 'x\n',
        'src/app/main.ts': 'x\n',
        'src/app/util.ts': 'x\n',
        'src/index.ts': 'x\n',
        'docs/a/b/c/deep.md': 'x\n',
        'Ünï/日本語.txt': 'x\n',
      },
    });
    return open(b);
  }

  it('walks the tree at HEAD into sorted repository paths', async () => {
    const s = await nested();
    const entries = await entriesOf(fileProvider(), s);
    expect(entries.map((e) => e.id)).toEqual([
      'README.md',
      'docs/a/b/c/deep.md',
      'src/app/main.ts',
      'src/app/util.ts',
      'src/index.ts',
      // Sorted by code unit.
      'Ünï/日本語.txt',
    ]);
    expect(entries.every((e) => e.kind === 'file' && e.label === e.id)).toBe(true);
  });

  it('is independent of the concurrency setting', async () => {
    const s = await nested();
    const one = await entriesOf(fileProvider({ concurrency: 1 }), s);
    const many = await entriesOf(fileProvider({ concurrency: 16 }), s);
    expect(many).toEqual(one);
  });

  it('stops at maxFiles', async () => {
    const s = await nested();
    const entries = await entriesOf(fileProvider({ maxFiles: 2 }), s);
    expect(entries).toHaveLength(2);
  });

  it('has no files on an unborn branch', async () => {
    const b = scenarioBuilder({ path: '/repo' });
    const s = await open(b);
    expect(await entriesOf(fileProvider(), s)).toEqual([]);
  });

  it('refreshes when HEAD changes', () => {
    expect(fileProvider().areas).toEqual(['head']);
  });

  it('lists nothing without a session', async () => {
    expect(await entriesOf(fileProvider())).toEqual([]);
  });

  it('uses an injected listing and still applies maxFiles', async () => {
    const s = await nested();
    const p = fileProvider({
      list: () => Promise.resolve(ok(['x', 'y', 'z'])),
      maxFiles: 2,
    });
    expect((await entriesOf(p, s)).map((e) => e.id)).toEqual(['x', 'y']);
    const failing = fileProvider({ list: () => Promise.resolve(err(AppError.cancelled())) });
    expect((await failing.list(s)).ok).toBe(false);
  });

  it('fails with Cancelled when the signal is aborted', async () => {
    const s = await nested();
    const c = new AbortController();
    c.abort();
    const r = await fileProvider().list(s, { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('fails when the tree cannot be read', async () => {
    const s = await nested();
    const broken = Object.create(s, {
      engine: {
        value: {
          ...s.engine,
          discovery: s.engine.discovery,
          blob: {
            ...s.engine.blob,
            lsTree: () =>
              Promise.resolve(
                err(AppError.create({ code: 'GitFailed', message: { key: 'x', fallback: 'x' } })),
              ),
          },
        },
      },
    }) as TestSession;
    const r = await fileProvider().list(broken);
    expect(!r.ok && r.error.code).toBe('GitFailed');
  });

  it('fails when HEAD cannot be read', async () => {
    const s = await nested();
    const broken = Object.create(s, {
      engine: {
        value: {
          ...s.engine,
          discovery: {
            ...s.engine.discovery,
            head: () =>
              Promise.resolve(
                err(
                  AppError.create({ code: 'NotARepository', message: { key: 'x', fallback: 'x' } }),
                ),
              ),
          },
        },
      },
    }) as TestSession;
    const r = await fileProvider().list(broken);
    expect(!r.ok && r.error.code).toBe('NotARepository');
  });

  it('stops walking when cancelled midway', async () => {
    const s = await nested();
    const c = new AbortController();
    let calls = 0;
    const slow = Object.create(s, {
      engine: {
        value: {
          ...s.engine,
          blob: {
            ...s.engine.blob,
            lsTree: async (...a: Parameters<TestSession['engine']['blob']['lsTree']>) => {
              calls++;
              const r = await s.engine.blob.lsTree(...a);
              c.abort();
              return r;
            },
          },
        },
      },
    }) as TestSession;
    const r = await fileProvider({ concurrency: 1 }).list(slow, { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(calls).toBe(1);
  });
});

describe('commandProvider', () => {
  const descriptors: CommandDescriptor[] = [
    { type: 'branch.create', kind: 'ref', undoable: true, cancellable: 'safe' },
    { type: 'sync-all_now', kind: 'remote', undoable: false, cancellable: 'none' },
  ] as unknown as CommandDescriptor[];

  it('lists the registry with category detail and words from the type', async () => {
    const p = commandProvider({ list: () => descriptors });
    expect(p.scope).toBe('global');
    expect(await entriesOf(p)).toEqual([
      {
        kind: 'command',
        id: 'branch.create',
        label: 'branch.create',
        detail: 'ref',
        keywords: ['branch', 'create'],
      },
      {
        kind: 'command',
        id: 'sync-all_now',
        label: 'sync-all_now',
        detail: 'remote',
        keywords: ['sync', 'all', 'now'],
      },
    ]);
  });

  it('reads the registry on every listing and applies titleOf', async () => {
    let list: CommandDescriptor[] = [];
    const p = commandProvider({ list: () => list }, { titleOf: (t) => t.toUpperCase() });
    expect(await entriesOf(p)).toEqual([]);
    list = descriptors;
    expect((await entriesOf(p)).map((e) => e.label)).toEqual(['BRANCH.CREATE', 'SYNC-ALL_NOW']);
  });
});

describe('repoProvider and worktreeProvider', () => {
  function summary(path: string, linked: boolean): RepoSummary {
    return {
      id: path,
      path,
      gitDir: `${path}/.git`,
      commonDir: '/common',
      worktreeGroup: '/common',
      isBare: false,
      isLinkedWorktree: linked,
      visibility: 'visible',
      watching: true,
    } as unknown as RepoSummary;
  }

  function registry(): RegistryView & {
    open: () => void;
    close: () => void;
    items: RepoSummary[];
  } {
    const listeners = new Map<string, Set<() => void>>();
    const reg = {
      items: [] as RepoSummary[],
      list: () => reg.items,
      events: {
        on(k: 'repo.opened' | 'repo.closed', fn: () => void): Release {
          const set = listeners.get(k) ?? new Set();
          set.add(fn);
          listeners.set(k, set);
          return { release: () => set.delete(fn) };
        },
      },
      open: () =>
        listeners.get('repo.opened')?.forEach((f) => {
          f();
        }),
      close: () =>
        listeners.get('repo.closed')?.forEach((f) => {
          f();
        }),
    };
    return reg;
  }

  it('separates repositories from linked worktrees', async () => {
    const reg = registry();
    reg.items = [
      summary('/work/app', false),
      summary('/work/app-fix', true),
      summary('C:\\w\\lib\\', false),
    ];
    expect(await entriesOf(repoProvider(reg))).toEqual([
      { kind: 'repo', id: '/work/app', label: 'app', detail: '/work/app' },
      { kind: 'repo', id: 'C:\\w\\lib\\', label: 'lib', detail: 'C:\\w\\lib\\' },
    ]);
    expect(await entriesOf(worktreeProvider(reg))).toEqual([
      { kind: 'worktree', id: '/work/app-fix', label: 'app-fix', detail: '/work/app-fix' },
    ]);
  });

  it('subscribes to opened and closed events and releases both', () => {
    const reg = registry();
    let n = 0;
    const r = repoProvider(reg).subscribe?.(() => n++);
    reg.open();
    reg.close();
    expect(n).toBe(2);
    r?.release();
    reg.open();
    expect(n).toBe(2);
    const w = worktreeProvider(reg).subscribe?.(() => n++);
    reg.close();
    expect(n).toBe(3);
    w?.release();
  });
});

describe('listProvider', () => {
  it('lists the entries of a function (sync or async) as a global provider', async () => {
    const sync = listProvider({
      name: 'settings',
      kind: 'setting',
      entries: () => [{ kind: 'setting', id: 'ui.theme', label: 'Theme' }],
    });
    expect(sync.scope).toBe('global');
    expect(sync.kind).toBe('setting');
    expect((await entriesOf(sync)).map((e) => e.id)).toEqual(['ui.theme']);
    const asyncP = listProvider({
      name: 'profiles',
      kind: 'profile',
      entries: () => Promise.resolve([{ kind: 'profile', id: 'work', label: 'Work' }]),
    });
    expect((await entriesOf(asyncP)).map((e) => e.id)).toEqual(['work']);
  });

  it('honours cancellation and forwards subscribe', async () => {
    let subscribed = false;
    const p = listProvider({
      name: 'x',
      kind: 'setting',
      entries: () => [],
      subscribe: () => {
        subscribed = true;
        return { release: () => undefined };
      },
    });
    const c = new AbortController();
    c.abort();
    const r = await p.list(undefined, { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    p.subscribe?.(() => undefined);
    expect(subscribed).toBe(true);
    expect(
      listProvider({ name: 'y', kind: 'setting', entries: () => [] }).subscribe,
    ).toBeUndefined();
  });
});
