import { afterEach, describe, expect, it } from 'vitest';

import {
  CommitGraphMaintenance,
  CommitGraphService,
  DomainGraphLayout,
} from '@git-averse/application';
import type { StatusService } from '@git-averse/application';
import { unsafeOid, type Oid } from '@git-averse/domain';
import { AppError, EventBus, createLogger, err, ok, onAbort } from '@git-averse/kernel';
import { RecordingLogger, type ScenarioData } from '@git-averse/testing';

import { flush } from '../__fixtures__/harness.js';
import { readRig, type ReadRig, type ReadRigOptions } from '../__fixtures__/read-rig.js';
import { ApiClient } from '../client.js';
import { graphRowsFromDto } from '../dto.js';
import { defaultApiLimits } from '../method-group.js';
import type { ApiEvents } from '../schemas/methods.js';
import { ApiServer } from '../server.js';
import { InProcessTransport } from '../transports/in-process.js';

import { readMethods, readMethodNames, type ReadRegistry } from './read-methods.js';

const rigs: ReadRig[] = [];
async function make(o: ReadRigOptions = {}): Promise<ReadRig> {
  const r = await readRig(o);
  rigs.push(r);
  return r;
}

afterEach(async () => {
  for (const r of rigs.splice(0)) await r.dispose();
});

function oidOf(data: ScenarioData, subject: string): string {
  const c = data.commits.find((x) => x.subject === subject);
  if (c === undefined) throw new Error(`no commit ${subject}`);
  return c.oid;
}

function must<T>(r: { ok: true; value: T } | { ok: false; error: { code: string } }): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}`);
  return r.value;
}

describe('read group: app.*', () => {
  it('app.version reports name, version and protocol', async () => {
    const r = await make();
    expect(must(await r.client.call('app.version', {}))).toEqual({
      name: 'git-averse',
      version: '0.1.0-test',
      protocol: 1,
    });
  });

  it('app.doctor reports sessions and the git capabilities by default', async () => {
    const r = await make();
    const report = must(await r.client.call('app.doctor', {}));
    expect(report.sessions.map((s) => s.id)).toEqual([r.repoId]);
    expect(report.checks[0]).toMatchObject({
      id: `git:${r.repoId}`,
      ok: true,
      details: { version: '2.43.0' },
    });
  });

  it('app.doctor uses host checks and propagates their failure', async () => {
    const r = await make({
      deps: {
        doctor: () =>
          Promise.resolve(
            ok([{ id: 'watcher', ok: false, message: { key: 'w', fallback: 'inotify limit' } }]),
          ),
      },
    });
    expect(must(await r.client.call('app.doctor', {})).checks).toEqual([
      { id: 'watcher', ok: false, message: { key: 'w', fallback: 'inotify limit' } },
    ]);
    const failing = await make({
      deps: {
        doctor: () =>
          Promise.resolve(
            err(
              AppError.create({ code: 'GitNotFound', message: { key: 'g', fallback: 'no git' } }),
            ),
          ),
      },
    });
    expect(await failing.client.call('app.doctor', {})).toMatchObject({
      ok: false,
      error: { code: 'GitNotFound' },
    });
  });
});

describe('read group: repositories', () => {
  it('repos.open answers id, info and summary; repos.list lists it', async () => {
    const r = await make({ open: false });
    const opened = must(
      await r.client.call('repos.open', { path: '/work/my repo', visibility: 'background' }),
    );
    expect(opened.repoId).toBe(r.s.id);
    expect(opened.info).toMatchObject({
      worktree: '/work/my repo',
      isBare: false,
      objectFormat: 'sha1',
    });
    expect(opened.summary?.id).toBe(r.s.id);
    expect(must(await r.client.call('repos.list', {})).repos.map((x) => x.id)).toEqual([r.s.id]);
  });

  it('repos.open with an empty path is InvalidArgument', async () => {
    const r = await make({ open: false });
    expect(await r.client.call('repos.open', { path: '' })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['path'] } },
    });
  });

  it('repos.close closes the session and emits registry.changed', async () => {
    const r = await make();
    const events: ApiEvents['registry.changed'][] = [];
    r.client.on('registry.changed', (e) => events.push(e));
    expect(must(await r.client.call('repos.close', { repoId: r.repoId }))).toBeNull();
    await flush();
    expect(events).toEqual([{ kind: 'closed', repoId: r.repoId }]);
    expect(await r.client.call('status.get', { repoId: r.repoId })).toMatchObject({
      ok: false,
      error: { code: 'NotFound', message: { key: 'error.api.repoNotOpen' } },
    });
  });

  it('rejects malformed repository ids', async () => {
    const r = await make();
    expect(await r.client.call('status.get', { repoId: 'has space' })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['repoId'] } },
    });
    expect(await r.client.call('refs.list', { repoId: 'unknown-repo' })).toMatchObject({
      ok: false,
      error: { code: 'NotFound' },
    });
  });

  it('forwards registry.changed for repositories opened by others', async () => {
    const r = await make();
    const events: ApiEvents['registry.changed'][] = [];
    r.client.on('registry.changed', (e) => events.push(e));
    const summary = r.s.registry.list()[0];
    expect(summary).toBeDefined();
    if (summary === undefined) return;
    r.s.registry.events.emit('repo.opened', { summary });
    await flush();
    expect(events).toEqual([{ kind: 'opened', summary: { ...summary } }]);
  });
});

describe('read group: graph', () => {
  it('graph.open, graph.rows (columnar, decodable) and graph.close', async () => {
    const r = await make();
    const h = must(await r.client.call('graph.open', { repoId: r.repoId, order: 'topo' }));
    expect(h).toMatchObject({ repoId: r.repoId, complete: true, order: 'topo' });
    const rows = must(await r.client.call('graph.rows', { handle: h.id, from: 0, to: 100 }));
    expect(rows.lanes).toBeInstanceOf(Uint32Array);
    const decoded = graphRowsFromDto(rows);
    expect(decoded.length).toBe(h.total);
    expect(decoded.some((x) => x.synthetic?.kind === 'wip')).toBe(true);
    expect(decoded.some((x) => x.synthetic?.kind === 'stash')).toBe(true);
    const main = decoded.find((x) => x.labels.some((l) => l.name === 'main'));
    expect(main?.isMerge).toBe(true);
    expect(decoded.find((x) => x.subject === 'Second commit')?.author?.name).toBe('Bob Ünïcode');
    expect(must(await r.client.call('graph.close', { handle: h.id }))).toBeNull();
    expect(await r.client.call('graph.rows', { handle: h.id, from: 0, to: 1 })).toMatchObject({
      ok: false,
      error: { code: 'Stale' },
    });
  });

  it('applies the configured window limit and the schema bound', async () => {
    const r = await make({ limits: { maxWindowRows: 3 } });
    const h = must(await r.client.call('graph.open', { repoId: r.repoId }));
    expect(must(await r.client.call('graph.rows', { handle: h.id, from: 1, to: 4 })).count).toBe(3);
    expect(await r.client.call('graph.rows', { handle: h.id, from: 0, to: 4 })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', message: { params: { max: 3 } } },
    });
    expect(await r.client.call('graph.rows', { handle: h.id, from: 0, to: 1001 })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['to'] } },
    });
    expect(await r.client.call('graph.rows', { handle: h.id, from: 5, to: 4 })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
    expect(
      await r.client.call('graph.rows', { handle: 'graph-999', from: 0, to: 1 }),
    ).toMatchObject({
      ok: false,
      error: { code: 'NotFound' },
    });
  });

  it('graph.open validates filters with field paths and applies options', async () => {
    const r = await make();
    expect(
      await r.client.call('graph.open', {
        repoId: r.repoId,
        filters: { hidden: ['refs/heads/ok', 'bad..ref'] },
      }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['filters.hidden[1]'] } },
    });
    const tip = oidOf(r.data, 'Second commit');
    const h = must(
      await r.client.call('graph.open', {
        repoId: r.repoId,
        initialLimit: 2,
        order: 'date',
        filters: {
          soloed: ['refs/heads/feature'],
          hideStashes: true,
          hideTags: true,
          hideRemotes: true,
          smart: false,
          authors: ['Bob'],
          firstParent: true,
        },
        layout: { compact: true, pinnedBranchTip: tip, maxLanes: 8 },
      }),
    );
    expect(h.order).toBe('date');
    expect(h.total).toBeLessThanOrEqual(3);
  });

  it('graph.loadMore pages and emits throttled progress to the opener', async () => {
    const r = await make();
    const progress: ApiEvents['graph.progress'][] = [];
    r.client.on('graph.progress', (e) => progress.push(e));
    const h = must(await r.client.call('graph.open', { repoId: r.repoId, initialLimit: 1 }));
    expect(h.complete).toBe(false);
    const more = must(await r.client.call('graph.loadMore', { handle: h.id, count: 'all' }));
    expect(more.complete).toBe(true);
    expect(more.total).toBeGreaterThan(h.total);
    await flush();
    await r.s.clock.advance(defaultApiLimits.progressThrottleMs);
    await flush();
    expect(progress.at(-1)).toMatchObject({ repoId: r.repoId, handle: h.id, complete: true });
    expect(await r.client.call('graph.loadMore', { handle: h.id, count: 0 })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['count'] } },
    });
  });

  it('graph.setFilters replaces the handle; unknown handles are refused', async () => {
    const r = await make();
    const h = must(await r.client.call('graph.open', { repoId: r.repoId }));
    const next = must(
      await r.client.call('graph.setFilters', {
        handle: h.id,
        filters: { hidden: ['refs/heads/feature'] },
      }),
    );
    expect(next.id).not.toBe(h.id);
    expect(next.repoId).toBe(r.repoId);
    expect(await r.client.call('graph.setFilters', { handle: h.id, filters: {} })).toMatchObject({
      ok: false,
      error: { code: 'Stale' },
    });
    expect(
      await r.client.call('graph.setFilters', { handle: 'graph-404', filters: {} }),
    ).toMatchObject({
      ok: false,
      error: { code: 'NotFound' },
    });
    expect(
      await r.client.call('graph.setFilters', { handle: next.id, filters: { soloed: ['-bad'] } }),
    ).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
  });

  it('a handle opened outside the API cannot be re-filtered through it', async () => {
    const logger = new RecordingLogger();
    const r = await make();
    const graph = new CommitGraphService({
      layout: DomainGraphLayout.factory(r.s.clock),
      maintenance: new CommitGraphMaintenance(),
      clock: r.s.clock,
      logger,
    });
    const server = new ApiServer({
      groups: [
        readMethods({
          registry: r.s.registry,
          clock: r.s.clock,
          logger,
          app: { version: 'x' },
          services: { graph },
        }),
      ],
      logger,
      clock: r.s.clock,
      limits: defaultApiLimits,
    });
    const direct = must(
      await graph.open(r.s, {
        initialLimit: 10,
        filters: { hidden: [], soloed: [] },
        order: 'auto',
        layout: { compact: false },
      }),
    );
    const [c, t] = InProcessTransport.pair();
    server.attach(t);
    const client = new ApiClient(c);
    expect(await client.call('graph.setFilters', { handle: direct.id, filters: {} })).toMatchObject(
      {
        ok: false,
        error: { code: 'NotFound', message: { key: 'error.api.graphHandle' } },
      },
    );
    client.dispose();
    await server.dispose();
    // A shared service is not disposed by the group.
    expect(graph.handle(direct.id).ok).toBe(true);
    graph.dispose();
  });

  it('forwards graph.replaced with the repository id and anchors, scoped to watchers', async () => {
    const logger = new RecordingLogger();
    const r = await make();
    const graph = new CommitGraphService({
      layout: DomainGraphLayout.factory(r.s.clock),
      maintenance: new CommitGraphMaintenance(),
      clock: r.s.clock,
      logger,
    });
    const server = new ApiServer({
      groups: [
        readMethods({
          registry: r.s.registry,
          clock: r.s.clock,
          logger,
          app: { version: 'x' },
          services: { graph },
        }),
      ],
      logger,
      clock: r.s.clock,
      limits: defaultApiLimits,
    });
    const connect = () => {
      const [c, t] = InProcessTransport.pair();
      server.attach(t);
      return new ApiClient(c);
    };
    const watcher = connect();
    const other = connect();
    must(await watcher.call('repos.open', { path: '/work/my repo' }));
    const h = must(await watcher.call('graph.open', { repoId: r.repoId }));
    const got: ApiEvents['graph.replaced'][] = [];
    const otherGot: unknown[] = [];
    watcher.on('graph.replaced', (e) => got.push(e));
    other.on('graph.replaced', (e) => otherGot.push(e));
    const a = unsafeOid('a'.repeat(40));
    const replacement = { ...must(graph.handle(h.id)), id: 'graph-next' };
    graph.events.emit('graph.replaced', {
      old: h.id,
      new: replacement,
      anchorMap: new Map<Oid, number>([[a, 4]]),
    });
    graph.events.emit('graph.replaced', {
      old: 'graph-unknown',
      new: replacement,
      anchorMap: new Map(),
    });
    graph.events.emit('graph.progress', { handle: 'graph-unknown', loaded: 1, complete: true });
    await flush();
    expect(got).toEqual([
      {
        repoId: r.repoId,
        old: h.id,
        new: { ...replacement, repoId: r.repoId },
        anchors: [{ oid: a, row: 4 }],
      },
    ]);
    expect(otherGot).toEqual([]);
    watcher.dispose();
    other.dispose();
    await server.dispose();
    graph.dispose();
  });
});

describe('read group: refs, status, diffs, commits', () => {
  it('refs.list and refs.enrich', async () => {
    const r = await make();
    const refs = must(await r.client.call('refs.list', { repoId: r.repoId }));
    expect(refs.local.map((x) => x.name)).toEqual(['refs/heads/feature', 'refs/heads/main']);
    expect(refs.remotes).toMatchObject([{ remote: 'origin' }]);
    expect(refs.tags.map((x) => x.name)).toEqual(['refs/tags/v1.0.0']);
    expect(refs.stashes).toHaveLength(1);
    expect(refs.head).toMatchObject({ kind: 'branch', ref: 'refs/heads/main' });
    expect(
      must(
        await r.client.call('refs.enrich', {
          repoId: r.repoId,
          refs: ['refs/tags/v1.0.0', 'refs/heads/feature'],
        }),
      ),
    ).toBeNull();
    const enriched = must(await r.client.call('refs.list', { repoId: r.repoId }));
    expect(enriched.tags[0]?.annotation?.subject).toBe('release');
    expect(
      await r.client.call('refs.enrich', { repoId: r.repoId, refs: ['not a ref'] }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['refs[0]'] } },
    });
  });

  it('status.get reports the dirty files', async () => {
    const r = await make();
    const status = must(await r.client.call('status.get', { repoId: r.repoId }));
    expect(status.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['README.md', '.', 'M'],
      ['new file.txt', '?', '?'],
    ]);
    expect(status.head.kind).toBe('branch');
  });

  it('diff.summary, diff.file (with words, CRLF) and diff.combinedSummary', async () => {
    const r = await make();
    const second = oidOf(r.data, 'Second commit');
    const summary = must(
      await r.client.call('diff.summary', {
        repoId: r.repoId,
        spec: { kind: 'commit', oid: second },
      }),
    );
    expect(summary.files.map((f) => f.path).sort()).toEqual(['README.md', 'bin.dat']);
    const wip = must(
      await r.client.call('diff.summary', {
        repoId: r.repoId,
        spec: { kind: 'worktree' },
        options: { renames: true, context: 3 },
      }),
    );
    expect(wip.files.map((f) => f.path)).toContain('README.md');
    const file = must(
      await r.client.call('diff.file', {
        repoId: r.repoId,
        spec: { kind: 'commit', oid: second, parent: 'first' },
        path: 'README.md',
        options: { intraline: true },
      }),
    );
    expect(file.hunks.length).toBeGreaterThan(0);
    const noWords = must(
      await r.client.call('diff.file', {
        repoId: r.repoId,
        spec: { kind: 'head' },
        path: 'README.md',
        options: { intraline: false },
      }),
    );
    expect(noWords.words).toBeUndefined();
    const combined = must(
      await r.client.call('diff.combinedSummary', {
        repoId: r.repoId,
        oids: [second, oidOf(r.data, 'a')],
        includeWip: true,
      }),
    );
    expect(combined.files.map((f) => f.path)).toContain('dir with space/ñ.txt');
    expect(
      await r.client.call('diff.combinedSummary', {
        repoId: r.repoId,
        oids: [],
        includeWip: false,
      }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
  });

  it('diff specs: range, stash, index, commitVsWorktree and explicit parents', async () => {
    const r = await make();
    const a = oidOf(r.data, 'a');
    const second = oidOf(r.data, 'Second commit');
    const specs = [
      { kind: 'range' as const, from: a, to: 'main' },
      { kind: 'stash' as const, index: 0 },
      { kind: 'index' as const },
      { kind: 'commitVsWorktree' as const, oid: a },
      { kind: 'commit' as const, oid: second, parent: a },
      { kind: 'commit' as const, oid: second, parent: 'all' as const },
    ];
    for (const spec of specs) {
      const res = await r.client.call('diff.summary', { repoId: r.repoId, spec });
      expect(res.ok, JSON.stringify(spec)).toBe(true);
    }
    expect(
      await r.client.call('diff.summary', {
        repoId: r.repoId,
        spec: { kind: 'range', from: '-x', to: 'main' },
      }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['spec.from'] } },
    });
    expect(
      await r.client.call('diff.summary', {
        repoId: r.repoId,
        spec: { kind: 'commit', oid: 'abc' },
      }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['spec.oid'] } },
    });
    expect(
      await r.client.call('diff.file', {
        repoId: r.repoId,
        spec: { kind: 'head' },
        path: '../etc/passwd',
      }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['path'] } },
    });
  });

  it('commit.details with trailers and co-authors', async () => {
    const r = await make();
    const second = oidOf(r.data, 'Second commit');
    const details = must(await r.client.call('commit.details', { repoId: r.repoId, oid: second }));
    expect(details.commit.subject).toBe('Second commit');
    expect(details.coAuthors).toEqual([{ name: 'Carol', email: 'carol@example.com' }]);
    expect(details.refs.map((x) => x.name)).toContain('refs/tags/v1.0.0');
    expect(
      await r.client.call('commit.details', { repoId: r.repoId, oid: 'f'.repeat(40) }),
    ).toMatchObject({ ok: false });
  });

  it('commits.search pages with a cursor', async () => {
    const r = await make();
    const first = must(
      await r.client.call('commits.search', { repoId: r.repoId, query: { refs: 'all' }, limit: 2 }),
    );
    expect(first.items).toHaveLength(2);
    expect(first.next).toBeDefined();
    const second = must(
      await r.client.call('commits.search', {
        repoId: r.repoId,
        query: { refs: 'all' },
        limit: 2,
        ...(first.next === undefined ? {} : { cursor: first.next }),
      }),
    );
    expect(second.items[0]?.oid).not.toBe(first.items[0]?.oid);
    const byAuthor = must(
      await r.client.call('commits.search', {
        repoId: r.repoId,
        query: {
          authors: ['Bob'],
          text: 'Second',
          textIn: ['message'],
          grepRegex: false,
          refs: ['main'],
          paths: [{ path: 'README.md', magic: 'literal' }, { path: '.' }],
          since: 0,
          until: 2 ** 40,
          pickaxe: { text: 'world', regex: false },
        },
      }),
    );
    expect(byAuthor.next).toBeUndefined();
    expect(
      await r.client.call('commits.search', { repoId: r.repoId, query: { shaPrefix: 'xyz' } }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
    expect(
      await r.client.call('commits.search', { repoId: r.repoId, query: { refs: ['--all'] } }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['query.refs[0]'] } },
    });
    expect(
      await r.client.call('commits.search', { repoId: r.repoId, query: {}, limit: 0 }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['limit'] } },
    });
  });

  it('history.file pages a file history', async () => {
    const r = await make();
    const page = must(
      await r.client.call('history.file', { repoId: r.repoId, path: 'README.md', limit: 1 }),
    );
    expect(page.items).toHaveLength(1);
    expect(page.next).toBeDefined();
    const all = must(await r.client.call('history.file', { repoId: r.repoId, path: 'README.md' }));
    expect(all.items.length).toBeGreaterThan(1);
    expect(all.next).toBeUndefined();
    expect(
      await r.client.call('history.file', {
        repoId: r.repoId,
        path: 'README.md',
        cursor: 'garbage',
      }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
  });

  it('blob.read (text, binary, byte cap) and blob.info', async () => {
    const r = await make();
    const text = must(
      await r.client.call('blob.read', {
        repoId: r.repoId,
        rev: 'main',
        path: 'dir with space/ñ.txt',
      }),
    );
    expect(text.text?.content).toBe('unicode\n');
    expect(text.bytes).toBeInstanceOf(Uint8Array);
    const bin = must(
      await r.client.call('blob.read', { repoId: r.repoId, rev: 'main', path: 'bin.dat' }),
    );
    expect([...bin.bytes]).toEqual([0, 1, 2, 0, 255]);
    expect(bin.text).toBeUndefined();
    const capped = must(
      await r.client.call('blob.read', {
        repoId: r.repoId,
        rev: 'main',
        path: 'README.md',
        maxBytes: 3,
      }),
    );
    expect(capped.truncated).toBe(true);
    expect(
      must(await r.client.call('blob.info', { repoId: r.repoId, rev: 'main', path: 'bin.dat' })),
    ).toMatchObject({
      isBinary: true,
      size: 5,
    });
    expect(
      await r.client.call('blob.read', { repoId: r.repoId, rev: 'main', path: 'missing.txt' }),
    ).toMatchObject({
      ok: false,
      error: { code: 'NotFound' },
    });
    expect(
      await r.client.call('blob.info', { repoId: r.repoId, rev: '-main', path: 'x' }),
    ).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['rev'] } },
    });
  });
});

describe('read group: config and avatars', () => {
  it('config.list with a repository, with a host reader, and from any open session', async () => {
    const r = await make();
    const local = must(await r.client.call('config.list', { repoId: r.repoId }));
    expect(local.entries).toContainEqual(
      expect.objectContaining({ key: 'user.name', value: 'Zoë' }),
    );
    expect(must(await r.client.call('config.list', {})).entries.length).toBeGreaterThanOrEqual(0);
    const hosted = await make({
      deps: {
        config: {
          list: () =>
            Promise.resolve(
              ok([
                {
                  key: 'core.editor',
                  value: 'vim',
                  scope: 'global' as const,
                  origin: 'file:~/.gitconfig',
                },
              ]),
            ),
        },
      },
    });
    expect(must(await hosted.client.call('config.list', {})).entries).toEqual([
      { key: 'core.editor', value: 'vim', scope: 'global', origin: 'file:~/.gitconfig' },
    ]);
  });

  it('config.list without any repository or reader is Unsupported', async () => {
    const r = await make();
    await r.client.call('repos.close', { repoId: r.repoId });
    expect(await r.client.call('config.list', {})).toMatchObject({
      ok: false,
      error: { code: 'Unsupported' },
    });
  });

  it('avatars.resolve answers initials offline and uses the avatar service when given', async () => {
    const r = await make();
    const res = must(
      await r.client.call('avatars.resolve', {
        identities: [
          { name: 'Zoë Ünïcode', email: 'zoe@example.com' },
          { name: '', email: 'x@example.com' },
        ],
      }),
    );
    expect(res.avatars.map((a) => a.kind)).toEqual(['initials', 'initials']);
    expect(res.avatars[0]).toMatchObject({ initials: expect.any(String) as string });
    const withService = await make({
      deps: {
        avatars: {
          resolve: (i) =>
            Promise.resolve(
              i.email === 'fail@example.com'
                ? err(AppError.cancelled())
                : ok({
                    kind: 'image' as const,
                    url: `https://img/${i.email}`,
                    provider: 'test',
                    initials: 'Z',
                    color: 1,
                  }),
            ),
        },
      },
    });
    expect(
      must(
        await withService.client.call('avatars.resolve', {
          identities: [{ name: 'Z', email: 'z@example.com' }],
        }),
      ).avatars,
    ).toEqual([
      {
        kind: 'image',
        url: 'https://img/z@example.com',
        provider: 'test',
        initials: 'Z',
        color: 1,
      },
    ]);
    expect(
      await withService.client.call('avatars.resolve', {
        identities: [{ name: 'F', email: 'fail@example.com' }],
      }),
    ).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(must(await r.client.call('avatars.resolve', { identities: [] })).avatars).toEqual([]);
  });
});

describe('read group: events', () => {
  it('repo.changed is coalesced and only reaches connections that opened the repository', async () => {
    const r = await make();
    const other = r.connect();
    const got: ApiEvents['repo.changed'][] = [];
    const otherGot: unknown[] = [];
    r.client.on('repo.changed', (e) => got.push(e));
    other.on('repo.changed', (e) => otherGot.push(e));
    r.s.readModel?.mutate((d) => {
      d.worktreeFiles = {
        ...d.worktreeFiles,
        'README.md': new TextEncoder().encode('changed again\n'),
      };
    });
    await r.s.emitChange(['README.md']);
    await r.s.emitChange(['.git/index']);
    await r.s.clock.advance(defaultApiLimits.changedCoalesceMs);
    await flush();
    expect(got.length).toBeGreaterThanOrEqual(1);
    expect(got.every((e) => e.repoId === r.repoId)).toBe(true);
    expect(got.flatMap((e) => e.areas)).toEqual(expect.arrayContaining(['worktree']));
    expect(otherGot).toEqual([]);
    const status = must(await r.client.call('status.get', { repoId: r.repoId }));
    expect(status.entries.map((e) => e.path)).toContain('README.md');
  });

  it('log events reach every connection', async () => {
    const r = await make();
    const other = r.connect();
    const got: ApiEvents['log'][] = [];
    other.on('log', (e) => got.push(e));
    const logger = createLogger([r.logs], 'trace');
    logger.warn('watcher degraded', { reason: 'inotify', token: 'abc' });
    logger.info('below threshold');
    await flush();
    expect(got).toEqual([
      expect.objectContaining({
        level: 'warn',
        msg: 'watcher degraded',
        fields: { reason: 'inotify', token: '[REDACTED]' },
      }),
    ]);
  });

  it('stopping the server releases the group subscriptions', async () => {
    const r = await make();
    const before = r.s.events.size;
    await r.server.dispose();
    expect(r.s.events.size).toBeLessThan(before);
    expect(r.s.registry.events.size).toBe(0);
  });
});

describe('read group with a stub registry', () => {
  function stubRegistry(over: Partial<ReadRegistry> = {}): ReadRegistry {
    return {
      events: new EventBus(),
      open: () =>
        Promise.resolve(
          err(
            AppError.create({
              code: 'NotARepository',
              message: { key: 'nar', fallback: 'not a repository' },
            }),
          ),
        ),
      get: () => undefined,
      close: () => Promise.resolve(),
      list: () => [],
      ...over,
    };
  }

  it('repos.open propagates NotARepository; config.list is Unsupported; doctor has no checks', async () => {
    const logger = new RecordingLogger();
    const r = await make({ open: false });
    const server = new ApiServer({
      groups: [
        readMethods({
          registry: stubRegistry(),
          clock: r.s.clock,
          logger,
          app: { name: 'core', version: '9' },
        }),
      ],
      logger,
      clock: r.s.clock,
      limits: defaultApiLimits,
    });
    const [c, t] = InProcessTransport.pair();
    server.attach(t);
    const client = new ApiClient(c);
    expect(await client.call('repos.open', { path: 'C:\\Users\\me\\not a repo' })).toMatchObject({
      ok: false,
      error: { code: 'NotARepository' },
    });
    expect(await client.call('config.list', {})).toMatchObject({
      ok: false,
      error: { code: 'Unsupported' },
    });
    expect(must(await client.call('app.doctor', {}))).toMatchObject({ checks: [], sessions: [] });
    expect(must(await client.call('app.version', {})).name).toBe('core');
    client.dispose();
    await server.dispose();
  });

  it('every read method is registered', () => {
    const group = readMethods({
      registry: stubRegistry(),
      clock: { now: () => 0, setTimeout: () => ({ release: () => undefined }) },
      logger: new RecordingLogger(),
      app: { version: '1' },
    });
    expect(Object.keys(group.methods).sort()).toEqual([...readMethodNames].sort());
    expect(Object.keys(group.events ?? {}).sort()).toEqual([
      'graph.progress',
      'graph.replaced',
      'log',
      'registry.changed',
      'repo.changed',
    ]);
    group.start?.({ emit: () => undefined }).release();
  });
});

describe('read group: failures and cancellation', () => {
  it('engine errors reach the client redacted, with their code and retryability', async () => {
    const r = await make();
    r.s.readModel?.failNext(
      'status.status',
      AppError.create({
        code: 'IndexLocked',
        message: { key: 'locked', fallback: 'index.lock exists' },
        details: { path: '.git/index.lock', stderrTail: 'fatal: Unable to create index.lock' },
        cause: new Error('spawn details'),
      }),
    );
    const res = await r.client.call('status.get', { repoId: r.repoId });
    expect(res).toMatchObject({
      ok: false,
      error: { code: 'IndexLocked', retryable: true, details: { path: '.git/index.lock' } },
    });
    expect(JSON.stringify(res)).not.toContain('spawn details');
  });

  it('a client abort cancels the running handler (the service sees its signal abort)', async () => {
    let seen: AbortSignal | undefined;
    // Only `get` is used by the read group; the stub waits until its call is aborted.
    const status = {
      get: (_session: unknown, o?: { signal?: AbortSignal }) =>
        new Promise((resolve) => {
          seen = o?.signal;
          if (seen === undefined) return;
          onAbort(seen, () => {
            resolve(err(AppError.cancelled()));
          });
        }),
    } as unknown as StatusService;
    const r = await make({ deps: { services: { status } } });
    const controller = new AbortController();
    const pending = r.client.call(
      'status.get',
      { repoId: r.repoId },
      { signal: controller.signal },
    );
    await flush();
    expect(seen?.aborted).toBe(false);
    controller.abort();
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    await flush();
    expect(seen?.aborted).toBe(true);
  });

  it('a server-side deadline answers Timeout', async () => {
    const status = {
      get: () => new Promise(() => undefined),
    } as unknown as StatusService;
    const r = await make({ deps: { services: { status } } });
    const pending = r.client.call('status.get', { repoId: r.repoId }, { timeoutMs: 1000 });
    await flush();
    await r.s.clock.advance(1000);
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Timeout' } });
  });
});
