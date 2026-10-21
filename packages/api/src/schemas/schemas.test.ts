import { describe, expect, it } from 'vitest';

import { isEnvelope } from '../envelope.js';

import { schemas } from './methods.js';

const m = schemas.methods;
const oid = 'a'.repeat(40);
const oid256 = 'b'.repeat(64);

function fields(r: { success: boolean; error?: { issues: { path: (string | number)[] }[] } }) {
  return r.success ? [] : (r.error?.issues.map((i) => i.path.join('.')) ?? []);
}

describe('envelope schema', () => {
  it('accepts well-formed envelopes', () => {
    const good = [
      { kind: 'request', id: '1', method: 'a.b', params: {} },
      {
        kind: 'request',
        id: '1',
        method: 'a.b',
        params: null,
        meta: { priority: 'background', timeoutMs: 5, correlationId: 'x' },
      },
      { kind: 'response', id: '1', result: new Uint8Array(1) },
      { kind: 'response', id: '', result: undefined },
      {
        kind: 'error',
        id: '1',
        error: {
          code: 'Internal',
          message: { key: 'k', fallback: 'f' },
          retryable: false,
          details: {},
        },
      },
      { kind: 'event', event: 'repo.changed', payload: { x: 1 } },
      { kind: 'cancel', id: 'x' },
    ];
    for (const e of good) expect(isEnvelope(e), JSON.stringify(e)).toBe(true);
  });

  it('rejects malformed envelopes', () => {
    const bad: unknown[] = [
      null,
      'request',
      { kind: 'request', id: '', method: 'a', params: {} },
      { kind: 'request', id: '1', method: '', params: {} },
      { kind: 'request', id: '1', method: 'a', params: {}, meta: { priority: 'urgent' } },
      { kind: 'request', id: '1', method: 'a', params: {}, meta: { timeoutMs: -1 } },
      { kind: 'request', id: '1', method: 'a', params: {}, meta: { extra: 1 } },
      { kind: 'request', id: 'x'.repeat(257), method: 'a', params: {} },
      {
        kind: 'error',
        id: '1',
        error: {
          code: 'Nope',
          message: { key: 'k', fallback: 'f' },
          retryable: false,
          details: {},
        },
      },
      { kind: 'event', event: '', payload: 1 },
      { kind: 'cancel', id: '' },
      { kind: 'other' },
    ];
    for (const e of bad) expect(isEnvelope(e), JSON.stringify(e)).toBe(false);
  });
});

describe('method parameter schemas', () => {
  it('validate object ids (sha1 and sha256), ref names, revisions and paths', () => {
    expect(m['commit.details'].params.safeParse({ repoId: 'r', oid }).success).toBe(true);
    expect(m['commit.details'].params.safeParse({ repoId: 'r', oid: oid256 }).success).toBe(true);
    // Upper-case hex is accepted (the domain parser lower-cases it); other text is not.
    expect(m['commit.details'].params.safeParse({ repoId: 'r', oid: 'A'.repeat(40) }).success).toBe(
      true,
    );
    expect(
      fields(m['commit.details'].params.safeParse({ repoId: 'r', oid: 'g'.repeat(40) })),
    ).toEqual(['oid']);
    expect(
      fields(m['commit.details'].params.safeParse({ repoId: 'r', oid: 'a'.repeat(39) })),
    ).toEqual(['oid']);
    expect(
      fields(
        m['refs.enrich'].params.safeParse({
          repoId: 'r',
          refs: ['refs/heads/ok', 'refs/heads/a..b', 'x.lock'],
        }),
      ),
    ).toEqual(['refs.1', 'refs.2']);
    expect(
      fields(m['blob.read'].params.safeParse({ repoId: 'r', rev: '--output=x', path: 'a' })),
    ).toEqual(['rev']);
    for (const path of ['/abs', '../up', 'a/../b', '']) {
      expect(
        m['blob.info'].params.safeParse({ repoId: 'r', rev: 'HEAD', path }).success,
        path,
      ).toBe(false);
    }
    for (const path of ['dir with space/ñ ü.txt', 'a/b/c', '.hidden', 'emoji 🚀.md']) {
      expect(
        m['blob.info'].params.safeParse({ repoId: 'r', rev: 'HEAD', path }).success,
        path,
      ).toBe(true);
    }
    expect(fields(m['status.get'].params.safeParse({ repoId: 'with space' }))).toEqual(['repoId']);
    expect(fields(m['status.get'].params.safeParse({ repoId: 'a\u0000b' }))).toEqual(['repoId']);
  });

  it('diff specs: every kind, unknown kinds and stray keys', () => {
    const p = m['diff.summary'].params;
    const ok = [
      { kind: 'worktree' },
      { kind: 'index' },
      { kind: 'head' },
      { kind: 'commit', oid },
      { kind: 'commit', oid, parent: 'first' },
      { kind: 'commit', oid, parent: 'all' },
      { kind: 'commit', oid, parent: oid256 },
      { kind: 'range', from: 'main~2', to: 'HEAD' },
      { kind: 'stash', index: 0 },
      { kind: 'commitVsWorktree', oid },
    ];
    for (const spec of ok)
      expect(p.safeParse({ repoId: 'r', spec }).success, JSON.stringify(spec)).toBe(true);
    const bad = [
      { kind: 'tree' },
      { kind: 'worktree', extra: 1 },
      { kind: 'commit', oid, parent: 'second' },
      { kind: 'stash', index: -1 },
      { kind: 'stash', index: 1.5 },
    ];
    for (const spec of bad)
      expect(p.safeParse({ repoId: 'r', spec }).success, JSON.stringify(spec)).toBe(false);
    expect(
      fields(
        p.safeParse({
          repoId: 'r',
          spec: { kind: 'head' },
          options: { context: -1, algorithm: 'fast' },
        }),
      ),
    ).toEqual(['options.context', 'options.algorithm']);
  });

  it('graph.rows window bounds', () => {
    const p = m['graph.rows'].params;
    expect(p.safeParse({ handle: 'g', from: 0, to: 1000 }).success).toBe(true);
    expect(fields(p.safeParse({ handle: 'g', from: 0, to: 1001 }))).toEqual(['to']);
    expect(fields(p.safeParse({ handle: 'g', from: 10, to: 9 }))).toEqual(['to']);
    expect(fields(p.safeParse({ handle: 'g', from: -1, to: 2 }))).toEqual(['from']);
    expect(fields(p.safeParse({ handle: 'g', from: 0.5, to: 2 }))).toEqual(['from']);
    expect(fields(p.safeParse({ handle: '', from: 0, to: 2 }))).toEqual(['handle']);
  });

  it('graph.open options and commit queries are strict', () => {
    expect(fields(m['graph.open'].params.safeParse({ repoId: 'r', order: 'random' }))).toEqual([
      'order',
    ]);
    expect(
      fields(
        m['graph.open'].params.safeParse({ repoId: 'r', layout: { compact: true, lanes: 3 } }),
      ),
    ).toEqual(['layout']);
    expect(fields(m['graph.open'].params.safeParse({ repoId: 'r', initialLimit: 0 }))).toEqual([
      'initialLimit',
    ]);
    const q = m['commits.search'].params;
    expect(
      q.safeParse({
        repoId: 'r',
        query: { pickaxe: { text: 'x', regex: true }, paths: [{ path: 'a', magic: 'glob' }] },
      }).success,
    ).toBe(true);
    expect(fields(q.safeParse({ repoId: 'r', query: { paths: [{ path: 'a\u0000b' }] } }))).toEqual([
      'query.paths.0.path',
    ]);
    expect(fields(q.safeParse({ repoId: 'r', query: { textIn: ['subject'] } }))).toEqual([
      'query.textIn.0',
    ]);
    expect(fields(q.safeParse({ repoId: 'r', query: { limit: 5 } }))).toEqual(['query']);
  });

  it('app-state set operations', () => {
    const p = m['appstate.set'].params;
    expect(
      p.safeParse({ key: 'tabs', op: 'set', tabs: [{ repoPath: '/a', order: 0 }] }).success,
    ).toBe(true);
    expect(p.safeParse({ key: 'tabs', op: 'add', tabs: [] }).success).toBe(false);
    expect(p.safeParse({ key: 'favourites', op: 'touch', path: '/a' }).success).toBe(false);
    expect(p.safeParse({ key: 'recents', op: 'touch', path: '' }).success).toBe(false);
    expect(
      p.safeParse({ key: 'repoUi', op: 'update', repoKey: '/a', patch: { unknown: 1 } }).success,
    ).toBe(false);
  });

  it('every method has params and result schemas; parameterless methods are strict', () => {
    for (const [name, s] of Object.entries(m)) {
      expect(typeof s.params.safeParse, name).toBe('function');
      expect(typeof s.result.safeParse, name).toBe('function');
    }
    expect(m['app.version'].params.safeParse({}).success).toBe(true);
    expect(m['app.version'].params.safeParse({ x: 1 }).success).toBe(false);
  });
});
