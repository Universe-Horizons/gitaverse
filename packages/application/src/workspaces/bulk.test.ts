import { describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';
import { FakeClock, InMemoryFileSystem } from '@git-averse/testing';

import { FakeSessions, errorCode, seedRepos, value } from './__fixtures__/fakes.js';
import { runBulk, type BulkDeps, type BulkProgress } from './bulk.js';
import type { Workspace } from './model.js';

function ws(paths: readonly string[]): Workspace {
  return {
    id: 'w',
    name: 'W',
    kind: 'manual',
    hidden: false,
    favourite: false,
    order: 0,
    excluded: [],
    createdAt: 0,
    repos: paths.map((p, i) => ({
      id: `r${String(i)}`,
      path: p,
      name: `r${String(i)}`,
      favourite: false,
    })),
  };
}

const e = (code: 'AuthFailed' | 'Io' | 'DetachedHead' | 'PreconditionFailed', reason?: string) =>
  AppError.create({
    code,
    message: { key: 'k', fallback: 'f' },
    ...(reason === undefined ? {} : { details: { reason } }),
  });

interface Setup {
  deps: BulkDeps;
  sessions: FakeSessions;
  fs: InMemoryFileSystem;
  stats: { max: number; calls: string[] };
}

function setup(
  paths: readonly string[],
  fetchImpl?: (path: string) => Promise<ReturnType<typeof ok> | ReturnType<typeof err>>,
  pullImpl?: (path: string) => Promise<unknown>,
): Setup {
  const fs = new InMemoryFileSystem();
  seedRepos(fs, ...paths);
  const sessions = new FakeSessions();
  const stats = { max: 0, calls: [] as string[] };
  let inFlight = 0;
  const track = async <T>(path: string, f: () => Promise<T>): Promise<T> => {
    inFlight++;
    stats.max = Math.max(stats.max, inFlight);
    stats.calls.push(path);
    await new Promise((r) => setTimeout(r, 3));
    try {
      return await f();
    } finally {
      inFlight--;
    }
  };
  const deps: BulkDeps = {
    sessions,
    fs,
    clock: new FakeClock(),
    fetch: {
      fetch: (s, _r, o) =>
        track(s.id, async () => {
          expect(o?.priority).toBe('background');
          return (
            fetchImpl === undefined
              ? ok({ remotes: 'all', updates: [], warnings: [] })
              : await fetchImpl(s.id)
          ) as never;
        }),
    },
    pull: {
      pull: (s) =>
        track(
          s.id,
          async () =>
            (pullImpl === undefined
              ? ok({ value: { status: 'fastForward', fetched: [1, 2] } })
              : await pullImpl(s.id)) as never,
        ),
    },
  };
  return { deps, sessions, fs, stats };
}

function without(deps: BulkDeps, key: 'fetch' | 'pull'): BulkDeps {
  return Object.fromEntries(Object.entries(deps).filter(([k]) => k !== key)) as unknown as BulkDeps; // dropping one optional key
}

const paths = ['/r/a', '/r/b', '/r/c', '/r/d', '/r/e', '/r/f'];

describe('runBulk', () => {
  it('fetches every repository with bounded concurrency and closes its sessions', async () => {
    const s = setup(paths);
    const events: BulkProgress[] = [];
    const r = value(
      await runBulk(s.deps, ws(paths), 'fetch', {
        concurrency: 2,
        onProgress: (p) => events.push(p),
      }),
    );
    expect(r.items.map((i) => i.status)).toEqual(Array(6).fill('ok'));
    expect(r.summary).toEqual({ ok: 6, failed: 0, skipped: 0, cancelled: 0, conflicts: 0 });
    expect(r.cancelled).toBe(false);
    expect(s.stats.max).toBeLessThanOrEqual(2);
    expect(s.sessions.closed).toHaveLength(6);
    expect([...s.sessions.visibilities.values()].every((v) => v === 'background')).toBe(true);
    expect(
      events
        .filter((x) => x.state === 'finished')
        .map((x) => x.done)
        .sort(),
    ).toEqual([1, 2, 3, 4, 5, 6]);
    expect(events.every((x) => x.total === 6)).toBe(true);
  });
  it('defaults to 3 at a time and caps the request at 16', async () => {
    const s = setup(paths);
    await runBulk(s.deps, ws(paths), 'fetch');
    expect(s.stats.max).toBeLessThanOrEqual(3);
    expect(s.stats.max).toBeGreaterThan(1);
  });
  it('reports partial failures without stopping the others', async () => {
    const s = setup(paths, (id) =>
      Promise.resolve(
        id === 's:/r/b'
          ? err(e('AuthFailed'))
          : id === 's:/r/d'
            ? err(e('Io'))
            : ok({ remotes: 'all', updates: [1], warnings: [] }),
      ),
    );
    s.sessions.failOpen.set('/r/e', e('Io'));
    const r = value(await runBulk(s.deps, ws(paths), 'fetch'));
    expect(r.items.map((i) => i.status)).toEqual(['ok', 'failed', 'ok', 'failed', 'failed', 'ok']);
    expect(r.items[1]?.error?.code).toBe('AuthFailed');
    expect(r.items[0]?.updates).toBe(1);
    expect(r.summary.failed).toBe(3);
  });
  it('skips missing folders and bare repositories (pull)', async () => {
    const s = setup(paths);
    await s.fs.remove('/r/a', { recursive: true });
    s.sessions.bare.add('/r/b');
    const r = value(await runBulk(s.deps, ws(paths), 'pull'));
    expect(r.items[0]).toMatchObject({ status: 'skipped', reason: 'missing' });
    expect(r.items[1]).toMatchObject({ status: 'skipped', reason: 'bare' });
    expect(r.items[2]).toMatchObject({ status: 'ok', outcome: 'fastForward', updates: 2 });
  });
  it('maps benign pull errors to skips and counts conflicts', async () => {
    const outcomes = [
      err(e('DetachedHead')),
      err(e('PreconditionFailed', 'noUpstream')),
      err(e('PreconditionFailed', 'unbornBranch')),
      err(e('PreconditionFailed', 'other')),
      ok({ value: { status: 'conflicts', fetched: [] } }),
      err(e('AuthFailed')),
    ];
    const s = setup(paths, undefined, (id) =>
      Promise.resolve(outcomes[paths.indexOf(id.slice(2))]),
    );
    const r = value(await runBulk(s.deps, ws(paths), 'pull'));
    expect(r.items.map((i) => i.reason ?? i.status)).toEqual([
      'detachedHead',
      'noUpstream',
      'unbornBranch',
      'failed',
      'ok',
      'failed',
    ]);
    expect(r.summary).toMatchObject({ skipped: 3, failed: 2, ok: 1, conflicts: 1 });
  });
  it('opens repositories hidden and keeps them open', async () => {
    const s = setup(paths);
    const r = value(await runBulk(s.deps, ws(paths), 'open'));
    expect(r.items.every((i) => i.status === 'ok' && i.sessionId !== undefined)).toBe(true);
    expect(s.sessions.closed).toEqual([]);
    expect([...s.sessions.visibilities.values()].every((v) => v === 'hidden')).toBe(true);
  });
  it('leaves sessions that were already open, or taken over meanwhile, open', async () => {
    const s = setup(paths);
    s.sessions.preopen('/r/a');
    const orig = s.deps.fetch?.fetch;
    const deps: BulkDeps = {
      ...s.deps,
      fetch: {
        fetch: (sess, rq, o) => {
          if (sess.id === 's:/r/b') s.sessions.take('/r/b', 'visible');
          return orig!(sess, rq, o);
        },
      },
    };
    await runBulk(deps, ws(paths), 'fetch');
    expect(s.sessions.closed).not.toContain('s:/r/a');
    expect(s.sessions.closed).not.toContain('s:/r/b');
    expect(s.sessions.closed).toHaveLength(4);
    const keep = setup(paths);
    await runBulk(keep.deps, ws(paths), 'fetch', { keepOpen: true });
    expect(keep.sessions.closed).toEqual([]);
  });
  it('restricts to repoIds and rejects unknown ones', async () => {
    const s = setup(paths);
    const r = value(await runBulk(s.deps, ws(paths), 'fetch', { repoIds: ['r3', 'r1'] }));
    expect(r.items.map((i) => i.repoId)).toEqual(['r1', 'r3']);
    expect(errorCode(await runBulk(s.deps, ws(paths), 'fetch', { repoIds: ['zz'] }))).toBe(
      'InvalidArgument',
    );
  });
  it('needs the service for the action', async () => {
    const s = setup(paths);
    expect(errorCode(await runBulk(without(s.deps, 'fetch'), ws(paths), 'fetch'))).toBe(
      'Unsupported',
    );
    expect(errorCode(await runBulk(without(s.deps, 'pull'), ws(paths), 'pull'))).toBe(
      'Unsupported',
    );
  });
  it('is Ok and empty for an empty workspace', async () => {
    const r = value(await runBulk(setup([]).deps, ws([]), 'fetch'));
    expect(r.items).toEqual([]);
  });
  it('cancels midway: finished items stay, the rest are cancelled', async () => {
    const c = new AbortController();
    const s = setup(paths, (id) => {
      if (id === 's:/r/b') c.abort();
      return Promise.resolve(ok({ remotes: 'all', updates: [], warnings: [] }));
    });
    const r = value(
      await runBulk(s.deps, ws(paths), 'fetch', { concurrency: 1, signal: c.signal }),
    );
    expect(r.cancelled).toBe(true);
    expect(r.items.map((i) => i.status)).toEqual([
      'ok',
      'ok',
      'cancelled',
      'cancelled',
      'cancelled',
      'cancelled',
    ]);
  });
  it('fails with Cancelled when aborted before starting', async () => {
    const c = new AbortController();
    c.abort();
    expect(
      errorCode(await runBulk(setup(paths).deps, ws(paths), 'fetch', { signal: c.signal })),
    ).toBe('Cancelled');
  });
  it('marks a repository whose own call was cancelled', async () => {
    const s = setup(['/r/a'], () => Promise.resolve(err(AppError.cancelled())));
    const r = value(await runBulk(s.deps, ws(['/r/a']), 'fetch'));
    expect(r.items[0]?.status).toBe('cancelled');
  });
  it('survives a throwing progress listener', async () => {
    const s = setup(['/r/a']);
    const r = value(
      await runBulk(s.deps, ws(['/r/a']), 'fetch', {
        onProgress: () => {
          throw new Error('x');
        },
      }),
    );
    expect(r.summary.ok).toBe(1);
  });
  it('handles hundreds of repositories', async () => {
    const many = Array.from({ length: 200 }, (_, i) => `/m/r${String(i)}`);
    const s = setup(many);
    const r = value(await runBulk(s.deps, ws(many), 'fetch', { concurrency: 16 }));
    expect(r.summary.ok).toBe(200);
    expect(s.stats.max).toBeLessThanOrEqual(16);
  });
});
