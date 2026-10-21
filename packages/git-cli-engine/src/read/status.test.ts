import { afterEach, describe, expect, it } from 'vitest';

import {
  errCode,
  fakeRepo,
  unitEngine,
  unwrap,
  withClock,
  type UnitEngine,
} from './__fixtures__/helpers.js';

const A = 'a'.repeat(40);
const H = '1'.repeat(40);
const I = '2'.repeat(40);

const headers = (o: { upstream?: string; ab?: string; stash?: number } = {}): string[] => [
  `# branch.oid ${A}`,
  '# branch.head main',
  ...(o.upstream === undefined ? [] : [`# branch.upstream ${o.upstream}`]),
  ...(o.ab === undefined ? [] : [`# branch.ab ${o.ab}`]),
  ...(o.stash === undefined ? [] : [`# stash ${String(o.stash)}`]),
];
const out = (records: readonly string[]): string => records.map((r) => `${r}\0`).join('');

describe('StatusCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  it('runs porcelain v2 read-only and merges the operation state', async () => {
    u = unitEngine({ files: { '/repo/.git/MERGE_HEAD': `${H}\n` } });
    u.spawner
      .on(['status'])
      .stdout(
        out([
          ...headers({ stash: 2 }),
          `1 .M N... 100644 100644 100644 ${H} ${I} src/a b.ts`,
          '? new.txt',
        ]),
      );
    const st = unwrap(await u.engine.status.status(fakeRepo(), { untracked: 'all' }));
    expect(u.args(0)).toEqual([
      'status',
      '--porcelain=v2',
      '-z',
      '--branch',
      '--show-stash',
      '--renames',
      '--untracked-files=all',
      '--',
    ]);
    expect(u.spawner.calls[0]?.spec.env['GIT_OPTIONAL_LOCKS']).toBe('0');
    expect(u.spawner.calls[0]?.spec.cwd).toBe('/repo');
    expect(st.head).toEqual({ kind: 'branch', ref: 'refs/heads/main', oid: A });
    expect(st.stashCount).toBe(2);
    expect(st.entries.map((e) => `${e.index}${e.worktree} ${e.path}`)).toEqual([
      '.M src/a b.ts',
      '?? new.txt',
    ]);
    expect(st.operation).toEqual({ kind: 'merge', heads: [H] });
    expect(st.untrackedMode).toBe('all');
  });

  it('untracked modes, ignored files and pathspecs map to flags', async () => {
    u = unitEngine();
    u.spawner.on(['status']).stdout(out(headers())).times(2);
    unwrap(
      await u.engine.status.status(fakeRepo(), {
        untracked: 'no',
        ignored: true,
        paths: [{ path: 'docs' }, { path: '*.md', magic: 'glob' }],
      }),
    );
    expect(u.args(0)).toEqual([
      'status',
      '--porcelain=v2',
      '-z',
      '--branch',
      '--show-stash',
      '--renames',
      '--untracked-files=no',
      '--ignored',
      '--',
      ':(literal)docs',
      ':(glob)*.md',
    ]);
    unwrap(await u.engine.status.status(fakeRepo(), { untracked: 'normal' }));
    expect(u.args(1)).toContain('--untracked-files=normal');
  });

  it('a remote-tracking upstream is confirmed against git remote', async () => {
    u = unitEngine();
    u.spawner.on(['status']).stdout(out(headers({ upstream: 'origin/main', ab: '+1 -2' })));
    u.spawner.on(['remote']).stdout('origin\nupstream\n');
    const st = unwrap(await u.engine.status.status(fakeRepo(), { untracked: 'all' }));
    expect(st.upstream).toEqual({ ref: 'refs/remotes/origin/main', ahead: 1, behind: 2 });
    expect(u.args(1)).toEqual(['remote']);
  });

  it('a local upstream with "/" in its name is a local branch', async () => {
    u = unitEngine();
    u.spawner.on(['status']).stdout(out(headers({ upstream: 'feature/x', ab: '+0 -0' })));
    u.spawner.on(['remote']).stdout('origin\n');
    const st = unwrap(await u.engine.status.status(fakeRepo(), { untracked: 'all' }));
    expect(st.upstream?.ref).toBe('refs/heads/feature/x');
  });

  it('a local upstream without "/" needs no remote lookup', async () => {
    u = unitEngine();
    u.spawner.on(['status']).stdout(out(headers({ upstream: 'develop', ab: '+0 -3' })));
    const st = unwrap(await u.engine.status.status(fakeRepo(), { untracked: 'all' }));
    expect(st.upstream).toEqual({ ref: 'refs/heads/develop', ahead: 0, behind: 3 });
    expect(u.spawner.calls).toHaveLength(1);
  });

  it('retries once when index.lock is held, then succeeds', async () => {
    u = unitEngine();
    u.spawner
      .on(['status'])
      .stderr("fatal: Unable to create '/repo/.git/index.lock': File exists.\n")
      .exit(128);
    u.spawner.on(['status']).stdout(out(headers()));
    const st = unwrap(
      await withClock(u.clock, u.engine.status.status(fakeRepo(), { untracked: 'all' })),
    );
    expect(st.entries).toEqual([]);
    expect(u.spawner.calls).toHaveLength(2);
  });

  it('a lock held across the retry is IndexLocked', async () => {
    u = unitEngine();
    u.spawner
      .on(['status'])
      .stderr("fatal: Unable to create '/repo/.git/index.lock': File exists.\n")
      .exit(128)
      .times(2);
    expect(
      errCode(await withClock(u.clock, u.engine.status.status(fakeRepo(), { untracked: 'all' }))),
    ).toBe('IndexLocked');
  });

  it('bare repositories are Unsupported; unknown modes InvalidArgument; aborts Cancelled', async () => {
    u = unitEngine();
    expect(
      errCode(await u.engine.status.status(fakeRepo({ bare: true }), { untracked: 'all' })),
    ).toBe('Unsupported');
    expect(
      errCode(await u.engine.status.status(fakeRepo(), { untracked: 'everything' as 'all' })),
    ).toBe('InvalidArgument');
    const ac = new AbortController();
    ac.abort();
    expect(
      errCode(
        await u.engine.status.status(fakeRepo(), { untracked: 'all' }, { signal: ac.signal }),
      ),
    ).toBe('Cancelled');
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('parse errors and failing operation-state reads propagate', async () => {
    u = unitEngine();
    u.spawner.on(['status']).stdout('Z unknown entry\0');
    expect(errCode(await u.engine.status.status(fakeRepo(), { untracked: 'all' }))).toBe(
      'ParseError',
    );
    u.spawner.on(['status']).stdout(out(headers()));
    u.fs.failNext('stat', 'Io');
    expect(errCode(await u.engine.status.status(fakeRepo(), { untracked: 'all' }))).toBe('Io');
    u.spawner.on(['status']).stdout(out(headers({ upstream: 'origin/main', ab: '+0 -0' })));
    u.spawner.on(['remote']).stderr('fatal: boom\n').exit(128);
    expect(errCode(await u.engine.status.status(fakeRepo(), { untracked: 'all' }))).toBe(
      'GitFailed',
    );
  });
});
