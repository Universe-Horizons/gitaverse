import { describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';
import { InMemoryFileSystem } from '@git-averse/testing';

import { FakeSessions, entry, errorCode, seedRepos, status, value } from './__fixtures__/fakes.js';
import type { Workspace } from './model.js';
import { WipService, countStatus } from './wip-service.js';

const repoPaths = ['/r/clean', '/r/dirty', '/r/conf', '/r/bare', '/r/gone', '/r/boom'];
const workspace: Workspace = {
  id: 'w',
  name: 'W',
  kind: 'manual',
  hidden: false,
  favourite: false,
  order: 0,
  excluded: [],
  createdAt: 0,
  repos: repoPaths.map((p) => ({ id: p.slice(3), path: p, name: p.slice(3), favourite: false })),
};

function make() {
  const fs = new InMemoryFileSystem();
  seedRepos(fs, ...repoPaths.filter((p) => p !== '/r/gone'));
  const sessions = new FakeSessions();
  sessions.bare.add('/r/bare');
  const statuses: Record<string, ReturnType<typeof status>> = {
    's:/r/clean': status([]),
    's:/r/dirty': status(
      [entry('a', 'M', '.'), entry('a', '.', 'M'), entry('n', '?', '?'), entry('i', '!', '!')],
      {
        upstream: { ref: 'refs/remotes/origin/main', ahead: 2, behind: 1 },
        stashCount: 3,
      } as never,
    ),
    's:/r/conf': status([entry('c', 'U', 'U', 'bothModified')], {
      head: { kind: 'detached' },
      operation: { kind: 'merge', heads: [] },
    } as never),
    's:/r/boom': status([]),
  };
  const service = new WipService({
    workspaces: {
      get: (id) =>
        Promise.resolve(
          id === 'w'
            ? ok(workspace)
            : err(AppError.create({ code: 'NotFound', message: { key: 'k', fallback: 'f' } })),
        ),
    },
    sessions,
    fs,
    status: {
      get: (s) =>
        Promise.resolve(
          s.id === 's:/r/boom'
            ? err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } }))
            : ok(statuses[s.id] as never),
        ),
    },
  });
  return { service, sessions };
}

describe('countStatus', () => {
  it('counts staged, unstaged, untracked and conflicted; ignores ignored paths', () => {
    expect(
      countStatus([
        entry('a', 'M', 'M'),
        entry('b', 'A', '.'),
        entry('c', '?', '?'),
        entry('d', '!', '!'),
        entry('e', 'U', 'U'),
      ]),
    ).toEqual({
      staged: 2,
      unstaged: 1,
      untracked: 1,
      conflicted: 1,
      changed: 4,
    });
    expect(countStatus([])).toEqual({
      staged: 0,
      unstaged: 0,
      untracked: 0,
      conflicted: 0,
      changed: 0,
    });
  });
});

describe('WipService', () => {
  it('lists dirty repositories with counts, skips and failures', async () => {
    const { service, sessions } = make();
    const r = value(await service.repos('w'));
    expect(r.examined).toBe(6);
    expect(r.repos.map((x) => x.repoId)).toEqual(['dirty', 'conf']);
    expect(r.repos[0]).toMatchObject({
      branch: 'main',
      staged: 1,
      unstaged: 1,
      untracked: 1,
      conflicted: 0,
      changed: 3,
      stashCount: 3,
      upstream: { ahead: 2, behind: 1 },
      dirty: true,
    });
    expect(r.repos[1]).toMatchObject({
      head: 'detached',
      branch: null,
      conflicted: 1,
      operation: 'merge',
      dirty: true,
    });
    expect(r.skipped).toEqual([
      { repoId: 'bare', path: '/r/bare', reason: 'bare' },
      { repoId: 'gone', path: '/r/gone', reason: 'missing' },
    ]);
    expect(r.failures.map((f) => [f.repoId, f.error.code])).toEqual([['boom', 'Io']]);
    expect(sessions.closed).toHaveLength(5);
  });
  it('includes clean repositories on request and filters by id', async () => {
    const { service } = make();
    expect(
      value(
        await service.repos('w', { includeClean: true, repoIds: ['clean', 'dirty'] }),
      ).repos.map((x) => [x.repoId, x.dirty]),
    ).toEqual([
      ['clean', false],
      ['dirty', true],
    ]);
  });
  it('errors for an unknown workspace and on abort', async () => {
    const { service } = make();
    expect(errorCode(await service.repos('zz'))).toBe('NotFound');
    const c = new AbortController();
    c.abort();
    expect(errorCode(await service.repos('w', { signal: c.signal }))).toBe('Cancelled');
  });
});
