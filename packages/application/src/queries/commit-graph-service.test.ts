import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import {
  noGraphFilters,
  unsafeRefName,
  type GraphFilters,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import { AppError, deferred, type AsyncResult } from '@git-averse/kernel';
import type { GraphLayoutPort } from '@git-averse/ports';
import { InMemoryReadModel, scenarioBuilder, type ScenarioData } from '@git-averse/testing';

import {
  branchy,
  changed,
  graphOf,
  graphQueries,
  linear,
  openOpts,
  sessionOf,
} from './__fixtures__/harness.js';
import type { CommitGraphService, GraphEvents } from './commit-graph-service.js';
import { DomainGraphLayout } from './domain-graph-layout.js';

const sessions: TestSession[] = [];

async function open(data: ScenarioData | InMemoryReadModel, batchSize?: number) {
  const r = await sessionOf(data, batchSize === undefined ? {} : { batchSize });
  sessions.push(r.s);
  return r;
}

afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

function must<T>(r: { ok: true; value: T } | { ok: false; error: AppError }): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

function record<K extends keyof GraphEvents>(graph: CommitGraphService, k: K): GraphEvents[K][] {
  const out: GraphEvents[K][] = [];
  graph.events.on(k, (e) => {
    out.push(e);
  });
  return out;
}

describe('CommitGraphService.open and rows', () => {
  it('loads the first page, lays it out and answers windows of rows', async () => {
    const data = linear(30).build();
    const { s } = await open(data, 7);
    const { graph } = graphOf(s);
    const progress = record(graph, 'graph.progress');
    const h = must(await graph.open(s, openOpts({ initialLimit: 10 })));
    expect(h.total).toBeGreaterThanOrEqual(10);
    expect(h.complete).toBe(false);
    expect(h.order).toBe('topo');
    expect(h.commitGraph).toBe('present');
    expect(progress.at(-1)).toEqual({ handle: h.id, loaded: h.total, complete: false });
    const view = must(graph.rows(h.id, 0, 5));
    expect(view.from).toBe(0);
    expect(view.rows.map((r) => r.subject)).toEqual(['c29', 'c28', 'c27', 'c26', 'c25']);
    expect(view.rows[0]?.labels.map((l) => l.name)).toEqual(['main']);
    expect(view.rows.every((r) => r.lane === 0)).toBe(true);
    // Author ids resolve through the window's author table.
    for (const row of view.rows)
      expect(view.authors.get(row.authorId)?.email).toMatch(/@example\.com$/);
    expect(graphQueries(s)[0]).toMatchObject({ order: 'topo', limit: 10 });
  });

  it('clamps windows to the length and validates them', async () => {
    const { s } = await open(linear(3).build());
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts()));
    expect(h.total).toBe(3);
    expect(h.complete).toBe(true);
    expect(must(graph.rows(h.id, 1, 50)).rows).toHaveLength(2);
    expect(must(graph.rows(h.id, 10, 20))).toMatchObject({ from: 3, rows: [] });
    expect(graph.rows(h.id, -1, 2)).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
    expect(graph.rows(h.id, 5, 2)).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
    expect(graph.rows(h.id, 0.5, 2)).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
    expect(graph.rows(h.id, 0, 1001)).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', message: { params: { max: 1000 } } },
    });
    expect(graph.rows(h.id, 0, 1000).ok).toBe(true);
  });

  it('rejects bad options', async () => {
    const { s } = await open(linear(2).build());
    const { graph } = graphOf(s);
    for (const bad of [
      openOpts({ initialLimit: 0 }),
      openOpts({ initialLimit: 1.5 }),
      openOpts({ layout: { compact: false, maxLanes: 0 } }),
      // Untyped callers (the API) may send anything.
      { ...openOpts(), order: 'sideways' as unknown as 'topo' },
    ]) {
      expect(await graph.open(s, bad)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
  });

  it('uses date order without a commit-graph and with an explicit order keeps it', async () => {
    const { s } = await open(linear(4).build());
    const { graph, maintenance } = graphOf(s);
    maintenance.state = 'scheduled';
    const auto = must(await graph.open(s, openOpts()));
    expect(auto).toMatchObject({ order: 'date', commitGraph: 'absent' });
    maintenance.state = 'unsupported';
    const topo = must(await graph.open(s, openOpts({ order: 'topo' })));
    expect(topo).toMatchObject({ order: 'topo', commitGraph: 'absent' });
    expect(maintenance.calls).toBe(2);
    expect(graphQueries(s).map((q) => q.order)).toEqual(['date', 'topo']);
  });

  it('treats a failing probe as no commit-graph but propagates cancellation', async () => {
    const { s } = await open(linear(2).build());
    const { graph, maintenance, logger } = graphOf(s);
    maintenance.state = AppError.create({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'x' },
    });
    expect(must(await graph.open(s, openOpts()))).toMatchObject({ order: 'date' });
    expect(logger.messages('warn')).toContain('commit-graph probe failed');
    maintenance.state = AppError.cancelled();
    expect(await graph.open(s, openOpts())).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });

  it('an unborn repository has no commits, only its WIP row when it has changes', async () => {
    const empty = scenarioBuilder({ path: '/repo' }).worktree({ 'new.txt': 'x\n' }).build();
    const { s } = await open(empty);
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts()));
    expect(h.complete).toBe(true);
    const rows = must(graph.rows(h.id, 0, 10)).rows;
    expect(rows).toHaveLength(1);
    expect(rows[0]?.synthetic).toMatchObject({ kind: 'wip', counts: { untracked: 1 } });
    expect(rows[0]?.oid).toBe('0'.repeat(40));
    expect(rows[0]?.edges).toEqual([]);
    expect(graphQueries(s)).toEqual([]);
  });

  it('propagates source errors and cancellation from open', async () => {
    const { s, model } = await open(linear(3).build());
    const { graph } = graphOf(s);
    model.failNext('graph.stream', 'GitFailed');
    expect(await graph.open(s, openOpts())).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    changed(s, ['refs']);
    model.failNext('refs.list', 'NotARepository');
    expect(await graph.open(s, openOpts())).toMatchObject({
      ok: false,
      error: { code: 'NotARepository' },
    });
    const c = new AbortController();
    c.abort();
    expect(await graph.open(s, openOpts(), { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });

  it('honours timeoutMs as one deadline on the injected clock', async () => {
    const { s } = await open(linear(3).build());
    const { graph } = graphOf(s);
    const r = await graph.open(s, openOpts(), { timeoutMs: 0 });
    expect(r).toMatchObject({ ok: false, error: { code: 'Timeout' } });
  });
});

describe('CommitGraphService.loadMore', () => {
  it('pages with skip over pinned tips and joins pages into one walk', async () => {
    const data = linear(25).build();
    const { s } = await open(data, 4);
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ initialLimit: 8 })));
    expect(h.total).toBe(8);
    const more = must(await graph.loadMore(h.id, 8));
    expect(more).toEqual({ total: 16, complete: false });
    const all = must(await graph.loadMore(h.id, 'all'));
    expect(all).toEqual({ total: 25, complete: true });
    const subjects = [...must(graph.rows(h.id, 0, 25)).rows.map((r) => r.subject)];
    expect(subjects).toEqual(Array.from({ length: 25 }, (_, i) => `c${String(24 - i)}`));
    const qs = graphQueries(s);
    expect(qs.map((q) => [q.skip, q.limit])).toEqual([
      [undefined, 8],
      [8, 8],
      [16, undefined],
    ]);
    // Tips are pinned by object id.
    expect(qs.every((q) => q.include.every((t) => /^[0-9a-f]{40}$/.test(t)))).toBe(true);
    // Nothing left: no further walk.
    expect(must(await graph.loadMore(h.id, 5))).toEqual({ total: 25, complete: true });
    expect(graphQueries(s)).toHaveLength(3);
  });

  it('a page exactly at the end is detected by the next (empty) page', async () => {
    const { s } = await open(linear(6).build());
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ initialLimit: 6 })));
    expect(h.complete).toBe(false);
    expect(must(await graph.loadMore(h.id, 10))).toEqual({ total: 6, complete: true });
  });

  it('cancellation mid-stream returns Cancelled, keeps loaded rows and leaves the handle usable', async () => {
    const { s } = await open(linear(40).build(), 5);
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ initialLimit: 5 })));
    const c = new AbortController();
    let batches = 0;
    graph.events.on('graph.progress', () => {
      batches++;
      if (batches === 2) c.abort();
    });
    const r = await graph.loadMore(h.id, 'all', { signal: c.signal });
    expect(r).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    const mid = must(graph.handle(h.id));
    expect(mid.total).toBeGreaterThan(5);
    expect(mid.total).toBeLessThan(40);
    expect(must(graph.rows(h.id, 0, 40)).rows).toHaveLength(mid.total);
    expect(must(await graph.loadMore(h.id, 'all'))).toEqual({ total: 40, complete: true });
    const subjects = must(graph.rows(h.id, 0, 40)).rows.map((x) => x.subject);
    expect(subjects).toEqual(Array.from({ length: 40 }, (_, i) => `c${String(39 - i)}`));
  });

  it('a queued loadMore whose signal aborts never runs', async () => {
    const { s } = await open(linear(30).build(), 3);
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ initialLimit: 3 })));
    const first = graph.loadMore(h.id, 'all');
    const c = new AbortController();
    const second = graph.loadMore(h.id, 3, { signal: c.signal });
    c.abort();
    expect(await second).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(must(await first)).toEqual({ total: 30, complete: true });
    expect(graphQueries(s)).toHaveLength(2);
  });

  it('propagates source errors and validates the count', async () => {
    const { s, model } = await open(linear(10).build());
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ initialLimit: 2 })));
    model.failNext('graph.stream', 'Timeout');
    expect(await graph.loadMore(h.id, 2)).toMatchObject({ ok: false, error: { code: 'Timeout' } });
    for (const bad of [0, -1, 1.5, Number.NaN]) {
      expect(await graph.loadMore(h.id, bad)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
    expect(must(await graph.loadMore(h.id, 2)).total).toBe(4);
  });

  it('reports unknown and closed handles', async () => {
    const { s } = await open(linear(2).build());
    const { graph } = graphOf(s);
    expect(graph.rows('graph-1', 0, 1)).toMatchObject({ ok: false, error: { code: 'NotFound' } });
    expect(graph.rows('nonsense', 0, 1)).toMatchObject({ ok: false, error: { code: 'NotFound' } });
    const h = must(await graph.open(s, openOpts()));
    graph.close(h.id);
    graph.close(h.id);
    graph.close('graph-999');
    expect(graph.rows(h.id, 0, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
    expect(await graph.loadMore(h.id, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
    expect(await graph.setFilters(h.id, noGraphFilters)).toMatchObject({
      ok: false,
      error: { code: 'Stale' },
    });
    expect(graph.handle(h.id)).toMatchObject({ ok: false, error: { code: 'Stale' } });
  });
});

describe('CommitGraphService filters', () => {
  async function queryFor(filters: GraphFilters) {
    const b = branchy();
    const data = b.build();
    const { s } = await open(data);
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ filters })));
    const q = graphQueries(s).at(-1)!;
    return { b, q, rows: must(graph.rows(h.id, 0, 100)).rows, h };
  }

  it('no filter walks HEAD and every branch, remote branch and tag', async () => {
    const { b, q, rows } = await queryFor(noGraphFilters);
    expect(q.include).toEqual(
      [b.oid('m'), b.oid('f2'), b.oid('t1'), b.oid('b'), b.oid('a')].filter(
        (x, i, a) => a.indexOf(x) === i,
      ),
    );
    expect(rows.map((r) => r.subject)).toContain('t1');
  });

  it('hide removes a ref and the commits only it reaches', async () => {
    const { b, q, rows } = await queryFor({
      hidden: [unsafeRefName('refs/heads/topic')],
      soloed: [],
    });
    expect(q.include).not.toContain(b.oid('t1'));
    expect(rows.map((r) => r.subject)).not.toContain('t1');
    expect(rows.flatMap((r) => r.labels.map((l) => l.name))).not.toContain('topic');
  });

  it('solo shows only the soloed ref (HEAD excluded unless soloed)', async () => {
    const { b, q, rows } = await queryFor({
      hidden: [],
      soloed: [unsafeRefName('refs/heads/topic')],
    });
    expect(q.include).toEqual([b.oid('t1')]);
    expect(rows.map((r) => r.subject)).toEqual(['t1', 'b', 'a']);
  });

  it('smart visibility keeps HEAD, its target and upstreams', async () => {
    const { b, q } = await queryFor({ hidden: [], soloed: [], smart: true });
    expect(new Set(q.include)).toEqual(new Set([b.oid('m'), b.oid('b')]));
  });

  it('solo wins over hide and smart; tags and remotes can be hidden', async () => {
    const solo = await queryFor({
      hidden: [unsafeRefName('refs/heads/topic')],
      soloed: [unsafeRefName('refs/heads/topic')],
      smart: true,
    });
    expect(solo.q.include).toEqual([solo.b.oid('t1')]);
    const noTags = await queryFor({ hidden: [], soloed: [], hideTags: true, hideRemotes: true });
    const labels = noTags.rows.flatMap((r) => r.labels.map((l) => l.kind));
    expect(labels).not.toContain('tag');
    expect(labels).not.toContain('remoteBranch');
  });

  it('authors and first-parent reach the query', async () => {
    const { q, rows } = await queryFor({
      hidden: [],
      soloed: [],
      authors: ['nobody-matches', ' '],
      firstParent: true,
    });
    expect(q).toMatchObject({ authors: ['nobody-matches'], firstParent: true });
    expect(rows.filter((r) => r.synthetic === undefined)).toEqual([]);
  });

  it('setFilters returns a new handle and closes the old one', async () => {
    const { s } = await open(branchy().build());
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts()));
    const next = must(
      await graph.setFilters(h.id, { hidden: [], soloed: [unsafeRefName('refs/heads/topic')] }),
    );
    expect(next.id).not.toBe(h.id);
    expect(graph.rows(h.id, 0, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
    expect(must(graph.rows(next.id, 0, 10)).rows.map((r) => r.subject)).toEqual(['t1', 'b', 'a']);
  });
});

describe('CommitGraphService synthetic rows', () => {
  it('puts the WIP row above HEAD and stash rows above their base', async () => {
    const b = linear(4);
    b.stash({ message: 'saved', files: { 'f.txt': 'stashed\n' } });
    b.worktree({ 'f.txt': 'edited\n' });
    const { s } = await open(b.build());
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts()));
    const rows = must(graph.rows(h.id, 0, 10)).rows;
    expect(rows.map((r) => r.synthetic?.kind ?? r.subject)).toEqual([
      'wip',
      'stash',
      'c3',
      'c2',
      'c1',
      'c0',
    ]);
    expect(h.total).toBe(6);
    const [wip, stash, top] = rows;
    expect(wip?.synthetic).toMatchObject({ kind: 'wip', counts: { unstaged: 1 }, isMain: true });
    expect(stash?.subject).toBe('On main: saved');
    // Two stacked synthetic rows: the upper one in its own column, the lower one in HEAD's.
    expect(wip?.lane).toBe(1);
    expect(stash?.lane).toBe(0);
    expect(wip?.edges).toEqual([{ fromLane: 1, toLane: 1, toRow: 2, kind: 'parent' }]);
    expect(stash?.edges).toEqual([
      { fromLane: 1, toLane: 0, toRow: 2, kind: 'parent' },
      { fromLane: 0, toLane: 0, toRow: 2, kind: 'parent' },
    ]);
    // Store edges are re-targeted to view rows.
    expect(top?.edges).toEqual([{ fromLane: 0, toLane: 0, toRow: 3, kind: 'parent' }]);
  });

  it('hideStashes drops stash rows; a clean worktree has no WIP row', async () => {
    const b = linear(2);
    b.stash({ files: { 'f.txt': 'x\n' } });
    const { s } = await open(b.build());
    const { graph } = graphOf(s);
    const shown = must(await graph.open(s, openOpts()));
    expect(must(graph.rows(shown.id, 0, 5)).rows.map((r) => r.synthetic?.kind)).toEqual([
      'stash',
      undefined,
      undefined,
    ]);
    const hidden = must(
      await graph.open(s, openOpts({ filters: { hidden: [], soloed: [], hideStashes: true } })),
    );
    expect(hidden.total).toBe(2);
  });

  it('a failed status read only drops the WIP row; cancellation fails open', async () => {
    const { s, model } = await open(linear(2).worktree({ 'f.txt': 'z\n' }).build());
    const { graph, logger } = graphOf(s);
    model.failNext('status.status', 'GitFailed');
    const h = must(await graph.open(s, openOpts()));
    expect(h.total).toBe(2);
    expect(logger.messages('warn')).toContain('graph: status for the WIP row failed');
  });

  it('stash rows whose base is not loaded yet appear after loadMore', async () => {
    const b = linear(3);
    b.stash({ files: { 'f.txt': 'old\n' } });
    for (let i = 3; i < 10; i++)
      b.commit(`c${String(i)}`, { files: { 'f.txt': `${String(i)}\n` } });
    const { s } = await open(b.build(), 2);
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts({ initialLimit: 4 })));
    expect(must(graph.rows(h.id, 0, 20)).rows.some((r) => r.synthetic?.kind === 'stash')).toBe(
      false,
    );
    must(await graph.loadMore(h.id, 'all'));
    const rows = must(graph.rows(h.id, 0, 20)).rows;
    const i = rows.findIndex((r) => r.synthetic?.kind === 'stash');
    expect(rows[i + 1]?.subject).toBe('c2');
  });

  it('a bare repository has no WIP row and never reads status', async () => {
    const { s } = await open(
      scenarioBuilder({ path: '/repo.git', bare: true }).commit('a').build(),
    );
    const { graph } = graphOf(s);
    const h = must(await graph.open(s, openOpts()));
    expect(h.total).toBe(1);
    expect(s.recorded.calls.some((c) => c.port === 'status')).toBe(false);
  });
});

describe('CommitGraphService handles and replacement', () => {
  it('keeps at most two live handles per session, evicting the oldest', async () => {
    const { s } = await open(linear(3).build());
    const { graph } = graphOf(s);
    const a = must(await graph.open(s, openOpts()));
    const b = must(await graph.open(s, openOpts()));
    const c = must(await graph.open(s, openOpts()));
    expect(graph.rows(a.id, 0, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
    expect(graph.rows(b.id, 0, 1).ok).toBe(true);
    expect(graph.rows(c.id, 0, 1).ok).toBe(true);
    // Another session has its own budget.
    const other = await open(linear(2).build());
    const d = must(await graph.open(other.s, openOpts()));
    expect(graph.rows(b.id, 0, 1).ok).toBe(true);
    expect(graph.rows(d.id, 0, 1).ok).toBe(true);
  });

  it('new commits on top: fast path, graph.replaced with an anchorMap keeping the selection', async () => {
    const before = linear(6).build();
    const after = linear(8).build();
    const model = new InMemoryReadModel(before);
    const { s } = await open(model);
    const { graph } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    const h = must(await graph.open(s, openOpts()));
    must(graph.rows(h.id, 2, 4));
    const selected = must(graph.rows(h.id, 3, 4)).rows[0]!.oid;
    model.mutate((d) => Object.assign(d, structuredClone(after)));
    const queriesBefore = graphQueries(s).length;
    changed(s, ['refs', 'head']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(1);
    const e = replaced[0];
    if (e === undefined) throw new Error('no event');
    expect(e.old).toBe(h.id);
    expect(e.new.total).toBe(8);
    expect(e.new.refsGeneration).toBe(1);
    expect(e.anchorMap.get(selected)).toBe(5);
    const fresh = graphQueries(s).slice(queriesBefore);
    // Only the new commits were walked: `log <new> ^<old>`.
    expect(fresh).toHaveLength(1);
    expect(fresh[0]?.exclude).toEqual([before.commits.at(-1)?.oid]);
    expect(fresh[0]?.include).toEqual([after.commits.at(-1)?.oid]);
    const rows = must(graph.rows(e.new.id, 0, 10)).rows.map((r) => r.subject);
    expect(rows).toEqual(['c7', 'c6', 'c5', 'c4', 'c3', 'c2', 'c1', 'c0']);
    // The old handle still answers until closed.
    expect(must(graph.rows(h.id, 0, 10)).rows).toHaveLength(6);
  });

  it('the fast path keeps paging the old walk', async () => {
    const before = linear(20).build();
    const after = linear(22).build();
    const model = new InMemoryReadModel(before, undefined, { batchSize: 3 });
    const { s } = await open(model);
    const { graph } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    const h = must(await graph.open(s, openOpts({ initialLimit: 5 })));
    model.mutate((d) => Object.assign(d, structuredClone(after)));
    changed(s, ['refs']);
    await graph.whenIdle();
    const next = replaced[0]?.new;
    expect(next?.total).toBe(7);
    expect(next?.complete).toBe(false);
    must(await graph.loadMore(next?.id ?? '', 'all'));
    const rows = must(graph.rows(next?.id ?? '', 0, 30)).rows.map((r) => r.subject);
    expect(rows).toEqual(Array.from({ length: 22 }, (_, i) => `c${String(21 - i)}`));
    expect(graph.rows(h.id, 0, 1).ok).toBe(true);
  });

  it('a removed tip that is not an ancestor forces a full rebuild', async () => {
    const withTopic = branchy().build();
    const b2 = branchy();
    const withoutTopic = b2.build();
    withoutTopic.refs = withoutTopic.refs.filter((r) => r.name !== 'refs/heads/topic');
    const model = new InMemoryReadModel(withTopic);
    const { s } = await open(model);
    const { graph } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    const h = must(await graph.open(s, openOpts()));
    must(graph.rows(h.id, 0, 3));
    model.mutate((d) => Object.assign(d, structuredClone(withoutTopic)));
    const n = graphQueries(s).length;
    changed(s, ['refs']);
    await graph.whenIdle();
    const q = graphQueries(s).slice(n);
    expect(q).toHaveLength(1);
    expect(q[0]?.exclude).toEqual([]);
    const e = replaced[0];
    expect(e?.new.total).toBe(5);
    expect(must(graph.rows(e?.new.id ?? '', 0, 10)).rows.map((r) => r.subject)).not.toContain('t1');
    // Commits still shown keep an anchor; the removed one has none.
    expect(e?.anchorMap.get(b2.oid('m'))).toBe(0);
    expect(e?.anchorMap.has(b2.oid('t1'))).toBe(false);
  });

  it('moving a branch backwards (reset) rebuilds; a large new history rebuilds too', async () => {
    const long = linear(10).build();
    const short = linear(10).build();
    const main = short.refs.find((r) => r.name === 'refs/heads/main');
    const c5 = short.commits.find((c) => c.subject === 'c5')?.oid;
    if (main === undefined || c5 === undefined) throw new Error('fixture');
    short.refs = short.refs.map((r) => (r === main ? { ...r, oid: c5 } : r));
    short.status = { ...short.status, head: { ...short.status.head, oid: c5 } };
    const model = new InMemoryReadModel(long);
    const { s } = await open(model);
    const { graph } = graphOf(s, { fastPathMaxCommits: 1 });
    const replaced = record(graph, 'graph.replaced');
    must(await graph.open(s, openOpts()));
    model.mutate((d) => Object.assign(d, structuredClone(short)));
    changed(s, ['refs', 'head']);
    await graph.whenIdle();
    expect(replaced[0]?.new.total).toBe(6);
    // Two new commits exceed fastPathMaxCommits = 1: rebuild.
    model.mutate((d) => Object.assign(d, structuredClone(linear(12).build())));
    changed(s, ['refs', 'head']);
    await graph.whenIdle();
    expect(replaced[1]?.new.total).toBe(12);
    expect(graphQueries(s).at(-1)?.exclude).toEqual([]);
  });

  it('label or WIP changes share the walk; nothing changed means no event', async () => {
    const model = new InMemoryReadModel(linear(4).build());
    const { s } = await open(model);
    const { graph } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    const h = must(await graph.open(s, openOpts()));
    const n = graphQueries(s).length;
    changed(s, ['index']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(0);
    model.mutate((d) => {
      d.worktreeFiles = { 'f.txt': new TextEncoder().encode('dirty\n') };
      d.status = {
        ...d.status,
        entries: [
          {
            path: 'f.txt' as never,
            index: '.',
            worktree: 'M',
            modes: { head: '100644', index: '100644', worktree: '100644' },
            pathLossy: false,
          },
        ],
      };
    });
    changed(s, ['worktree']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(1);
    expect(graphQueries(s)).toHaveLength(n);
    const next = replaced[0]?.new;
    expect(next?.total).toBe(5);
    expect(must(graph.rows(next?.id ?? '', 0, 1)).rows[0]?.synthetic?.kind).toBe('wip');
    // The shared walk grows for both handles.
    expect(must(graph.rows(h.id, 0, 10)).rows).toHaveLength(4);
    // Unrelated areas do not replace anything.
    changed(s, ['config', 'objects']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(1);
  });

  it('coalesces bursts of changes and replaces only current handles', async () => {
    const model = new InMemoryReadModel(linear(3).build());
    const { s } = await open(model);
    const { graph } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    must(await graph.open(s, openOpts()));
    model.mutate((d) => Object.assign(d, structuredClone(linear(4).build())));
    changed(s, ['refs']);
    changed(s, ['refs']);
    changed(s, ['head']);
    await graph.whenIdle();
    expect(replaced.map((e) => e.new.total)).toEqual([4]);
  });

  it('a change arriving while a handle is built replaces it once built; the current handle stays live', async () => {
    const model = new InMemoryReadModel(linear(4).build());
    const { s } = await open(model);
    const { graph } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    const first = must(await graph.open(s, openOpts()));
    // Hold the status read of the next open; its refs are resolved by the time it runs.
    s.caches.status.invalidate();
    const entered = deferred<undefined>();
    const gate = deferred<undefined>();
    const original = model.status.status.bind(model.status);
    let held = false;
    model.status.status = async (repo, opts, o): AsyncResult<WorkingTreeStatus> => {
      if (!held) {
        held = true;
        entered.resolve(undefined);
        await gate.promise;
      }
      return original(repo, opts, o);
    };
    const opening = graph.open(s, openOpts());
    await entered.promise;
    model.mutate((d) => Object.assign(d, structuredClone(linear(6).build())));
    changed(s, ['refs', 'head']);
    // The first handle is replaced while the second one is still being built.
    await graph.whenIdle();
    expect(replaced).toHaveLength(1);
    gate.resolve(undefined);
    const second = must(await opening);
    expect(second.total).toBe(4);
    await graph.whenIdle();
    expect(replaced.map((e) => [e.old, e.new.total])).toEqual([
      [first.id, 6],
      [second.id, 6],
    ]);
    // The superseded handles were evicted, not the handle that replaced the first one.
    expect(graph.rows(replaced[0]?.new.id ?? '', 0, 1).ok).toBe(true);
    expect(graph.rows(replaced[1]?.new.id ?? '', 0, 1).ok).toBe(true);
    expect(graph.rows(first.id, 0, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
    expect(graph.rows(second.id, 0, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
  });

  it('closing every handle stops listening; replacement failures are logged, not thrown', async () => {
    const model = new InMemoryReadModel(linear(3).build());
    const { s } = await open(model);
    const { graph, logger } = graphOf(s);
    const replaced = record(graph, 'graph.replaced');
    const h = must(await graph.open(s, openOpts()));
    model.failNext('refs.list', 'GitFailed');
    changed(s, ['refs']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(0);
    expect(logger.messages('warn')).toContain('graph replacement failed');
    graph.close(h.id);
    expect(s.events.listenerCount('repo.changed')).toBe(2 - 1);
    changed(s, ['refs']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(0);
  });

  it('a throwing event listener does not break the service', async () => {
    const model = new InMemoryReadModel(linear(3).build());
    const { s } = await open(model);
    const { graph, logger } = graphOf(s);
    graph.events.on('graph.progress', () => {
      throw new Error('listener bug');
    });
    const h = must(await graph.open(s, openOpts()));
    expect(h.total).toBe(3);
    expect(logger.messages('error')).toContain('graph event listener threw');
    graph.dispose();
    expect(graph.rows(h.id, 0, 1)).toMatchObject({ ok: false, error: { code: 'Stale' } });
  });

  it('works with a custom layout implementation (GraphLayoutPort strategy)', async () => {
    const { s } = await open(linear(3).build());
    let calls = 0;
    const { graph } = graphOf(s, {
      layout: (store, opts) => {
        const inner = new DomainGraphLayout(store, opts, s.clock);
        const port: GraphLayoutPort = {
          extend: (st, from, to, o2, o) => {
            calls++;
            return inner.extend(st, from, to, o2, o);
          },
        };
        return port;
      },
    });
    must(await graph.open(s, openOpts()));
    expect(calls).toBeGreaterThan(0);
  });

  it('a layout failure fails open', async () => {
    const { s } = await open(linear(3).build());
    const failing: GraphLayoutPort = {
      extend: (): AsyncResult<never> =>
        Promise.resolve({
          ok: false,
          error: AppError.create({ code: 'Internal', message: { key: 'k', fallback: 'x' } }),
        }),
    };
    const { graph } = graphOf(s, { layout: () => failing });
    expect(await graph.open(s, openOpts())).toMatchObject({
      ok: false,
      error: { code: 'Internal' },
    });
  });

  it('streams from a source that yields nothing for an empty include', async () => {
    const { s } = await open(linear(2).build());
    const { graph } = graphOf(s);
    const h = must(
      await graph.open(
        s,
        openOpts({ filters: { hidden: [], soloed: [unsafeRefName('refs/heads/missing')] } }),
      ),
    );
    expect(h).toMatchObject({ total: 0, complete: true });
    expect(must(await graph.loadMore(h.id, 'all'))).toEqual({ total: 0, complete: true });
  });
});
