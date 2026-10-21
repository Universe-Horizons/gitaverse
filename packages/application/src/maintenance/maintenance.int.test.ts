/**
 * Maintenance on real repositories: `gc` and commit-graph write through the real pipeline and
 * engine (pools disposed first), results, shallow and bare repositories, cancellation, history
 * and worktree untouched, no undo entries.
 */
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  nodeFileSystem,
  openLocalStack,
  realClock,
  type LocalStack,
} from '@git-averse/application-testing';
import type { Oid } from '@git-averse/domain';
import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import type { Result } from '@git-averse/kernel';

import type { OpEvents } from '../commands/index.js';

import { FakeExtras } from './__fixtures__/unit.js';
import { createMaintenanceServices, type MaintenanceServices } from './maintenance-service.js';
import type { MaintenanceReport } from './types.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

function expectOk<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

interface Setup {
  readonly s: LocalStack;
  readonly m: MaintenanceServices;
  readonly extras: FakeExtras | undefined;
  git(...args: string[]): Promise<string>;
  readonly finished: OpEvents['op.finished'][];
}

type Builder = ReturnType<typeof RepoFixture.in>;

async function open(build?: (b: Builder) => Builder, o: { extras?: boolean } = {}): Promise<Setup> {
  const base = RepoFixture.in(env)
    .commit('one', { files: { 'a.txt': 'a\n', 'src/b.ts': 'b\n' } })
    .commit('two', { files: { 'a.txt': 'a2\n' } })
    .branch('feature')
    .tag('v1');
  const s = await openLocalStack(build === undefined ? base : build(base));
  cleanups.push(() => s.dispose());
  const extras = o.extras === true ? new FakeExtras() : undefined;
  const m = createMaintenanceServices({
    executor: s.executor,
    clock: realClock,
    extras,
    fs: nodeFileSystem,
  });
  for (const h of m.handlers) s.registry.register(h);
  const finished: OpEvents['op.finished'][] = [];
  const sub = s.executor.events.on('op.finished', (e) => finished.push(e));
  cleanups.push(() => {
    sub.release();
    return Promise.resolve();
  });
  const dec = new TextDecoder();
  return {
    s,
    m,
    extras,
    finished,
    git: async (...args) => dec.decode((await s.repo.git(args)).stdout).trim(),
  };
}

const count = async (g: Setup): Promise<{ loose: number; packs: number }> => {
  const out = await g.git('count-objects', '-v');
  const n = (k: string): number => Number(new RegExp(`^${k}: (\\d+)$`, 'm').exec(out)?.[1] ?? NaN);
  return { loose: n('count'), packs: n('packs') };
};

describe('gc', () => {
  it('packs loose objects, reports the task, and leaves history, refs and worktree alone', async () => {
    const g = await open();
    expect((await count(g)).loose).toBeGreaterThan(0);
    const before = await g.s.state();
    const rep = expectOk(await g.m.maintenance.run(g.s.session, ['gc']));
    expect(rep.status).toBe('ok');
    expect(rep.tasks).toHaveLength(1);
    expect(rep.tasks[0]).toMatchObject({ task: 'gc', status: 'done' });
    const after = await count(g);
    expect(after.loose).toBe(0);
    expect(after.packs).toBeGreaterThanOrEqual(1);
    expect(await g.s.state()).toEqual(before);
    expect(await g.git('fsck', '--full', '--strict')).toBeDefined();
    expect(rep.objectsBytesBefore).toBeGreaterThan(0);
    expect(rep.objectsBytesAfter).toBeGreaterThan(0);
  });

  it('keeps uncommitted work, staged changes and untracked files', async () => {
    const g = await open((b) => b.files({ 'a.txt': 'dirty\n', 'new.txt': 'untracked\n' }));
    await g.git('add', 'a.txt');
    const before = await g.s.state();
    expectOk(await g.m.maintenance.run(g.s.session, ['gc', 'commit-graph']));
    expect(await g.s.state()).toEqual(before);
    expect(await g.git('status', '--porcelain')).toContain('new.txt');
  });

  it('prunes unreachable objects only with prune: now', async () => {
    const g = await open();
    const orphan = (await g.s.repo
      .git(['hash-object', '-w', '--stdin'], {
        stdin: 'orphan-object-content\n',
      })
      .then((r) => new TextDecoder().decode(r.stdout).trim())) as Oid;
    const exists = async (): Promise<boolean> =>
      (await g.s.repo.git(['cat-file', '-e', orphan], { expectFail: true })).code === 0;
    expect(await exists()).toBe(true);
    expectOk(await g.m.maintenance.run(g.s.session, ['gc']));
    expect(await exists()).toBe(true); // younger than the default expiry
    expectOk(await g.m.maintenance.run(g.s.session, ['gc'], { gc: { prune: 'now' } }));
    expect(await exists()).toBe(false);
  });

  it('works after the object readers were used (pools disposed first)', async () => {
    const g = await open();
    const head = await g.git('rev-parse', 'HEAD');
    expectOk(await g.s.engine.log.commit(g.s.session.info, head as Oid));
    expectOk(await g.s.engine.log.commits(g.s.session.info, [head as Oid]));
    const rep = expectOk(await g.m.maintenance.gc(g.s.session));
    expect(rep.status).toBe('ok');
    // readers reopen transparently afterwards
    expectOk(await g.s.engine.log.commit(g.s.session.info, head as Oid));
  });

  it('survives unicode paths and CRLF content', async () => {
    const g = await open((b) =>
      b.commit('uni', { files: { 'ünï/コード.txt': 'línea\r\nsegunda\r\n' } }),
    );
    const blobBefore = await g.git('rev-parse', 'HEAD:ünï/コード.txt');
    expectOk(await g.m.maintenance.run(g.s.session, ['gc', 'commit-graph']));
    expect(await g.git('rev-parse', 'HEAD:ünï/コード.txt')).toBe(blobBefore);
    await g.git('fsck', '--full');
  });
});

describe('commit-graph', () => {
  it('writes a graph with changed-path filters and says so', async () => {
    const g = await open();
    const rep = expectOk(await g.m.maintenance.commitGraph(g.s.session));
    expect(rep.tasks[0]).toMatchObject({
      task: 'commit-graph',
      status: 'done',
      details: { present: true, changedPaths: true },
    });
    const port = g.s.engine.maintenance;
    if (port === undefined) throw new Error('the real engine has a maintenance port');
    const has = expectOk(await port.hasCommitGraph(g.s.session.info));
    expect(has).toEqual({ present: true, changedPaths: true });
    expect(await g.git('commit-graph', 'verify')).toBeDefined();
  });

  it('can write without changed-path filters', async () => {
    const g = await open();
    const rep = expectOk(
      await g.m.maintenance.commitGraph(g.s.session, { commitGraph: { changedPaths: false } }),
    );
    expect(rep.tasks[0]?.details).toMatchObject({ present: true, changedPaths: false });
  });

  it('is skipped in a shallow repository while gc still runs', async () => {
    const g = await open((b) => b.commit('three', { files: { 'c.txt': 'c\n' } }).shallow(1));
    expect(g.s.session.info.isShallow).toBe(true);
    const rep = expectOk(await g.m.maintenance.run(g.s.session, ['gc', 'commit-graph']));
    expect(rep.tasks.map((t) => [t.task, t.status, t.reason])).toEqual([
      ['gc', 'done', undefined],
      ['commit-graph', 'skipped', 'shallow'],
    ]);
    expect(rep.status).toBe('ok');
  });
});

describe('bare repositories', () => {
  it('runs gc and the commit-graph', async () => {
    const g = await open((b) => b.init({ bare: true }));
    expect(g.s.session.info.isBare).toBe(true);
    const rep = expectOk(await g.m.maintenance.run(g.s.session, ['gc', 'commit-graph']));
    expect(rep.status).toBe('ok');
    expect(rep.tasks.every((t) => t.status === 'done')).toBe(true);
  });
});

describe('pipeline behaviour', () => {
  it('is not journaled or undoable and takes no undo snapshot', async () => {
    const g = await open();
    const before = await g.s.repo.git(['for-each-ref', 'refs/git-averse']);
    const rep = expectOk(await g.m.maintenance.run(g.s.session, ['gc', 'commit-graph']));
    expect(rep.status).toBe('ok');
    const after = await g.s.repo.git(['for-each-ref', 'refs/git-averse']);
    expect(new TextDecoder().decode(after.stdout)).toBe(new TextDecoder().decode(before.stdout));
    const undone = await g.s.undo();
    expect(undone.ok).toBe(false);
  });

  it('emits op.started and op.finished for maintenance.run', async () => {
    const g = await open();
    const started: string[] = [];
    const sub = g.s.executor.events.on('op.started', (e) => started.push(e.type));
    expectOk(await g.m.maintenance.gc(g.s.session));
    sub.release();
    expect(started).toEqual(['maintenance.run']);
    expect(g.finished.map((e) => e.result)).toEqual(['ok']);
  });

  it('rejects bad parameters at the boundary without running git', async () => {
    const g = await open();
    const before = await count(g);
    const r = await g.s.executor.run(g.s.session, {
      type: 'maintenance.run',
      params: { tasks: ['gc'], gc: { prune: '--aggressive' } },
    } as never);
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    const viaService = await g.m.maintenance
      .run(g.s.session, ['gc'], { gc: { prune: '--now' } })
      .catch((e: unknown) => e);
    expect((viaService as { ok: boolean }).ok).toBe(false);
    expect(await count(g)).toEqual(before);
  });

  it('is cancelled before it starts: nothing runs', async () => {
    const g = await open();
    const ac = new AbortController();
    ac.abort();
    const before = await count(g);
    const r = await g.m.maintenance.gc(g.s.session, { signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(await count(g)).toEqual(before);
  });

  it('can be cancelled while queued behind another write', async () => {
    const g = await open();
    let release!: () => void;
    const gate = new Promise<void>((res) => {
      release = res;
    });
    const holder = g.s.session.lock.write(
      async () => {
        await gate;
        return { ok: true as const, value: undefined };
      },
      { touches: [], priority: 'interactive' },
    );
    const ac = new AbortController();
    const queued = g.m.maintenance.gc(g.s.session, { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 20);
    const r = await queued;
    expect(!r.ok && r.error.code).toBe('Cancelled');
    release();
    await holder;
    expect(expectOk(await g.m.maintenance.gc(g.s.session)).status).toBe('ok');
  });

  it('serialises with other writes (maintenance holds the write lock)', async () => {
    const g = await open();
    const order: string[] = [];
    const a = g.m.maintenance.gc(g.s.session).then((r) => {
      order.push('gc');
      return r;
    });
    const b = g.s.run('branch.create', { name: 'other' } as never).then((r) => {
      order.push('branch');
      return r;
    });
    const [ra, rb] = await Promise.all([a, b]);
    expect(ra.ok).toBe(true);
    expect(rb.ok).toBe(true);
    expect(order).toEqual(['gc', 'branch']);
    expect(await g.git('rev-parse', '--verify', 'other')).toBeDefined();
  });

  it('refuses while a merge is in progress and changes nothing', async () => {
    const g = await open((b) => b.branch('side', { at: 'one' }));
    await g.git('checkout', '-q', 'side');
    await g.s.repo.git(['commit', '--allow-empty', '-qm', 'x']);
    await writeFile(join(g.s.repo.path, 'a.txt'), 'side\n');
    await g.git('commit', '-qam', 'side change');
    await g.git('checkout', '-q', 'feature');
    await writeFile(join(g.s.repo.path, 'a.txt'), 'feature\n');
    await g.git('commit', '-qam', 'feature change');
    await g.s.repo.git(['merge', 'side'], { expectFail: true });
    const before = await count(g);
    const r = await g.m.maintenance.gc(g.s.session);
    expect(!r.ok && r.error.code).toBe('OperationInProgress');
    expect(await count(g)).toEqual(before);
  });
});

describe('extra tasks', () => {
  it('runs injected extras after gc and commit-graph in canonical order', async () => {
    const g = await open(undefined, { extras: true });
    const rep = expectOk(
      await g.m.maintenance.run(g.s.session, ['lfs-prune', 'commit-graph', 'maintenance', 'gc']),
    );
    expect(rep.tasks.map((t) => t.task)).toEqual([
      'maintenance',
      'gc',
      'commit-graph',
      'lfs-prune',
    ]);
    expect(rep.tasks.every((t) => t.status === 'done')).toBe(true);
    expect(g.extras?.calls).toEqual(['runMaintenance', 'lfsPrune']);
  });

  it('reports lfs-prune and maintenance as unsupported without extras', async () => {
    const g = await open();
    const rep = expectOk(await g.m.maintenance.run(g.s.session, ['lfs-prune', 'maintenance']));
    expect(rep.status).toBe('nothingToDo');
    expect(rep.tasks.map((t) => t.reason)).toEqual(['unsupported', 'unsupported']);
  });
});

describe('capabilities', () => {
  it('reflects a fresh repository, then one with a graph', async () => {
    const g = await open();
    const first = expectOk(await g.m.maintenance.capabilities(g.s.session));
    expect(first.supported).toEqual(['gc', 'commit-graph']);
    expectOk(await g.m.maintenance.commitGraph(g.s.session));
    const second = expectOk(await g.m.maintenance.capabilities(g.s.session));
    expect(second.commitGraph).toEqual({ present: true, changedPaths: true });
  });
});

describe('report shape', () => {
  it('is plain JSON', async () => {
    const g = await open();
    const rep: MaintenanceReport = expectOk(
      await g.m.maintenance.run(g.s.session, ['gc', 'commit-graph']),
    );
    expect(JSON.parse(JSON.stringify(rep))).toEqual(rep);
  });
});
