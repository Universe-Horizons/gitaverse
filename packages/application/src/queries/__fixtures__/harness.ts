/**
 * Unit-test harness of the query services: sessions over the in-memory read model
 * (`createTestSession`) and the collaborators of `CommitGraphService`.
 */
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import {
  oidToBytes,
  unsafeOid,
  unsafeRefName,
  type ChangeArea,
  type ColumnarBatch,
  type Commit,
  type Oid,
} from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { GraphQuery } from '@git-averse/ports';
import {
  InMemoryReadModel,
  RecordingLogger,
  scenarioBuilder,
  type ScenarioBuilder,
  type ScenarioData,
} from '@git-averse/testing';

import type { CommitGraphState } from '../../session/index.js';
import {
  CommitGraphService,
  type CommitGraphServiceDeps,
  type GraphOpenOptions,
} from '../commit-graph-service.js';
import { DomainGraphLayout } from '../domain-graph-layout.js';
import { sha256Hex } from '../internal/sha256.js';

/** A commit-graph probe whose answer the test sets. */
export class FakeMaintenance {
  state: CommitGraphState | AppError = 'present';
  calls = 0;

  ensure(_session: unknown, o?: CallOptions): AsyncResult<CommitGraphState> {
    this.calls++;
    if (o?.signal?.aborted === true) return Promise.resolve(err(AppError.cancelled()));
    const s = this.state;
    return Promise.resolve(typeof s === 'string' ? ok(s) : err(s));
  }
}

/** A linear history `c0 ← c1 ← ... ← c<n-1>` on `main`. */
export function linear(
  n: number,
  b: ScenarioBuilder = scenarioBuilder({ path: '/repo' }),
): ScenarioBuilder {
  for (let i = 0; i < n; i++) {
    b.commit(`c${String(i)}`, {
      files: { 'f.txt': `${String(i)}\n` },
      author: { name: `Author ${String(i % 3)}`, email: `a${String(i % 3)}@example.com` },
    });
  }
  return b;
}

/** A small branchy history: main (a, b, m), feature (f1, f2) merged as m, topic off b, tag v1. */
export function branchy(): ScenarioBuilder {
  const b = scenarioBuilder({ path: '/repo' });
  b.commit('a', { files: { 'a.txt': 'a\n' } });
  b.commit('b', { files: { 'a.txt': 'b\n' } });
  b.branch('feature', { at: 'b' });
  b.branch('topic', { at: 'b' });
  b.checkout('feature');
  b.commit('f1', { files: { 'f.txt': '1\n' } });
  b.commit('f2', { files: { 'f.txt': '2\n' } });
  b.checkout('topic');
  b.commit('t1', { files: { 't.txt': '1\n' } });
  b.checkout('main');
  b.merge('m', 'feature');
  b.tag('v1', { at: 'a', message: 'release 1' });
  b.remoteBranch('origin', 'main', { at: 'b' });
  b.upstream('main', 'origin');
  return b;
}

/** A session over `data` (or a model) with everything recorded. */
export async function sessionOf(
  data: ScenarioData | InMemoryReadModel,
  opts: { batchSize?: number } = {},
): Promise<{ s: TestSession; model: InMemoryReadModel }> {
  const model =
    data instanceof InMemoryReadModel
      ? data
      : new InMemoryReadModel(data, undefined, { batchSize: opts.batchSize ?? 256 });
  const s = await createTestSession({ readModel: model });
  return { s, model };
}

/** The graph service of `s` with a fake probe. */
export function graphOf(
  s: TestSession,
  over: Partial<CommitGraphServiceDeps> = {},
): { graph: CommitGraphService; maintenance: FakeMaintenance; logger: RecordingLogger } {
  const maintenance = new FakeMaintenance();
  const logger = new RecordingLogger();
  const graph = new CommitGraphService({
    layout: DomainGraphLayout.factory(s.clock),
    maintenance,
    clock: s.clock,
    logger,
    ...over,
  });
  return { graph, maintenance, logger };
}

/** Default open options. */
export function openOpts(over: Partial<GraphOpenOptions> = {}): GraphOpenOptions {
  return {
    initialLimit: 2000,
    filters: { hidden: [], soloed: [] },
    order: 'auto',
    layout: { compact: false },
    ...over,
  };
}

/** The graph queries the engine received, in order. */
export function graphQueries(s: TestSession): GraphQuery[] {
  return (
    s.recorded.calls
      .filter((c) => c.port === 'graph' && c.method === 'stream')
      // Recorded arguments of `GraphSourcePort.stream(repo, query, o)`.
      .map((c) => c.args[1] as GraphQuery)
  );
}

/** Bumps `areas` on the session and emits `repo.changed` as a refresh would. */
export function changed(s: TestSession, areas: readonly ChangeArea[]): void {
  const generations = s.generations.bump(areas);
  s.caches.invalidate(areas);
  s.events.emit('repo.changed', { areas, generations, cause: 'manual' });
}

/** `refs/heads/<name>`. */
export function head(name: string): ReturnType<typeof unsafeRefName> {
  return unsafeRefName(`refs/heads/${name}`);
}

/** Oids of rows as a compact list (for assertions). */
export function oids(rows: readonly { readonly oid: Oid }[]): Oid[] {
  return rows.map((r) => r.oid);
}

/** A columnar batch of `commits` in the given order (graph tests that bypass a source). */
export function batchOf(commits: readonly Commit[], oidLen: 20 | 32 = 20): ColumnarBatch {
  const count = commits.length;
  const oids = new Uint8Array(count * oidLen);
  const parentOffsets = new Uint32Array(count + 1);
  const parents: Uint8Array[] = [];
  commits.forEach((c, k) => {
    oids.set(oidToBytes(c.oid), k * oidLen);
    for (const p of c.parents) parents.push(oidToBytes(p));
    parentOffsets[k + 1] = parents.length;
  });
  const parentOids = new Uint8Array(parents.length * oidLen);
  parents.forEach((p, i) => {
    parentOids.set(p, i * oidLen);
  });
  return {
    count,
    oidLen,
    oids,
    parentOffsets,
    parentOids,
    authorTimes: Float64Array.from(commits.map((c) => c.author.time)),
    authorNames: commits.map((c) => c.author.name),
    authorEmails: commits.map((c) => c.author.email),
    subjects: commits.map((c) => c.subject),
    isMerge: Uint8Array.from(commits.map((c) => (c.parents.length > 1 ? 1 : 0))),
  };
}

/**
 * A linear chain of `n` commits, newest first, with uniformly distributed ids (the graph
 * store's OID index hashes leading bytes, so zero-padded test ids would all collide).
 */
export function chain(n: number): Commit[] {
  const id = (i: number): Oid => unsafeOid(sha256Hex(`commit ${String(i)}`).slice(0, 40));
  const out: Commit[] = [];
  for (let i = n - 1; i >= 0; i--) {
    const sig = {
      name: `A${String(i % 7)}`,
      email: `a${String(i % 7)}@x.org`,
      time: 1_700_000_000 + i,
      offsetMinutes: 0,
    };
    out.push({
      oid: id(i),
      tree: id(-1),
      parents: i === 0 ? [] : [id(i - 1)],
      author: sig,
      committer: sig,
      subject: `c${String(i)}`,
      body: '',
    });
  }
  return out;
}
