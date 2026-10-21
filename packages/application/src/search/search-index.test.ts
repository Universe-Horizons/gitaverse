import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { scenarioBuilder, RecordingLogger } from '@git-averse/testing';

import { changed, linear, sessionOf } from '../queries/__fixtures__/harness.js';

import { FakeProvider, entry, failure, gate } from './__fixtures__/fakes.js';
import { SearchIndex, searchLimit } from './search-index.js';
import { and, kindIs, not } from './spec.js';
import type { SearchEntry } from './types.js';

const sessions: TestSession[] = [];
const indexes: SearchIndex[] = [];
afterEach(async () => {
  for (const i of indexes.splice(0)) i.dispose();
  for (const s of sessions.splice(0)) await s.dispose();
});

function newIndex(over: ConstructorParameters<typeof SearchIndex>[0] = {}): SearchIndex {
  const i = new SearchIndex(over);
  indexes.push(i);
  return i;
}

async function open(path = '/repo'): Promise<TestSession> {
  const { s } = await sessionOf(linear(1, scenarioBuilder({ path, id: path })).build());
  sessions.push(s);
  return s;
}

const ids = (hits: readonly { id: string }[]): string[] => hits.map((h) => h.id);

async function loaded(entries: readonly SearchEntry[], kind: SearchEntry['kind'] = 'command') {
  const index = newIndex();
  index.register(new FakeProvider({ name: 'p', kind, entries }));
  await index.whenIdle();
  return index;
}

describe('SearchIndex queries', () => {
  it('is empty before anything is registered', () => {
    const index = newIndex();
    expect(index.query('x')).toEqual([]);
    expect(index.query('')).toEqual([]);
    expect(index.size).toBe(0);
  });

  it('loads a global provider in the background when it is registered', async () => {
    const p = new FakeProvider({
      name: 'cmd',
      kind: 'command',
      entries: [entry('command', 'a.b')],
    });
    const index = newIndex();
    index.register(p);
    await index.whenIdle();
    expect(p.calls).toEqual([undefined]);
    expect(ids(index.query('ab'))).toEqual(['a.b']);
    expect(index.sizeOf('command')).toBe(1);
    expect(index.sizeOf('file')).toBe(0);
  });

  it('returns hits with score and label ranges', async () => {
    const index = await loaded([entry('command', 'branch.create', { detail: 'ref' })]);
    const [hit] = index.query('bcr');
    expect(hit).toMatchObject({ kind: 'command', id: 'branch.create', label: 'branch.create' });
    expect(hit?.score).toBeGreaterThan(0);
    expect(hit?.ranges).toEqual([
      [0, 1],
      [7, 9],
    ]);
  });

  it('ranks by score, then kind, label length, label and id, whatever the insertion order', async () => {
    const all: SearchEntry[] = [
      entry('command', 'sync'),
      entry('branch', 'sync'),
      entry('tag', 'sync'),
      entry('file', 'sync'),
      entry('command', 'sync-all'),
      entry('command', 'async'),
      entry('command', 'Sync2'),
      entry('command', 'sync', { label: 'sync' }),
    ];
    const expected = ['command:sync', 'branch:sync', 'tag:sync', 'file:sync'];
    const results = new Set<string>();
    for (const order of [all, [...all].reverse(), [...all.slice(3), ...all.slice(0, 3)]]) {
      const index = newIndex();
      for (const kind of ['command', 'branch', 'tag', 'file'] as const) {
        index.register(
          new FakeProvider({
            name: kind,
            kind,
            entries: order.filter((e) => e.kind === kind),
          }),
        );
      }
      await index.whenIdle();
      const hits = index.query('sync', { limit: 100 });
      results.add(JSON.stringify(hits.map((h) => `${h.kind}:${h.id}`)));
      expect(hits.slice(0, 4).map((h) => `${h.kind}:${h.id}`)).toEqual(expected);
    }
    expect(results.size).toBe(1);
  });

  it('breaks exact ties by label then id', async () => {
    const index = await loaded([
      entry('command', 'b', { label: 'same' }),
      entry('command', 'a', { label: 'same' }),
      entry('command', 'c', { label: 'sam' + 'e' }),
    ]);
    expect(ids(index.query('same'))).toEqual(['a', 'b', 'c']);
  });

  it('lists in kind then alphabetical order for an empty query', async () => {
    const index = newIndex();
    index.register(
      new FakeProvider({
        name: 'f',
        kind: 'file',
        entries: [entry('file', 'b'), entry('file', 'a')],
      }),
    );
    index.register(
      new FakeProvider({ name: 'c', kind: 'command', entries: [entry('command', 'z')] }),
    );
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['z', 'a', 'b']);
    expect(ids(index.query('   '))).toEqual(['z', 'a', 'b']);
    expect(index.query('')[0]?.score).toBe(0);
  });

  it('applies limit with a default, a floor and a ceiling', async () => {
    const many = Array.from({ length: 1500 }, (_, i) => entry('file', `f${String(i)}`));
    const index = await loaded(many, 'file');
    expect(index.query('f')).toHaveLength(searchLimit.default);
    expect(index.query('f', { limit: 7 })).toHaveLength(7);
    expect(index.query('f', { limit: 0 })).toHaveLength(1);
    expect(index.query('f', { limit: -5 })).toHaveLength(1);
    expect(index.query('f', { limit: 99_999 })).toHaveLength(searchLimit.max);
    expect(index.query('f', { limit: 2.9 })).toHaveLength(2);
    // NaN must not lift the ceiling (an unbounded, quadratic insert on large indexes).
    expect(index.query('f', { limit: Number.NaN })).toHaveLength(searchLimit.default);
    expect(index.query('f', { limit: Number.POSITIVE_INFINITY })).toHaveLength(searchLimit.max);
    // The limited list is the prefix of the longer list.
    expect(ids(index.query('f', { limit: 5 }))).toEqual(
      ids(index.query('f', { limit: 50 })).slice(0, 5),
    );
  });

  it('filters by kind', async () => {
    const index = newIndex();
    index.register(
      new FakeProvider({ name: 'b', kind: 'branch', entries: [entry('branch', 'main')] }),
    );
    index.register(
      new FakeProvider({ name: 't', kind: 'tag', entries: [entry('tag', 'main-tag')] }),
    );
    await index.whenIdle();
    expect(ids(index.query('main', { kinds: ['tag'] }))).toEqual(['main-tag']);
    expect(ids(index.query('main', { kinds: ['tag', 'branch'] }))).toEqual(['main', 'main-tag']);
    expect(index.query('main', { kinds: [] })).toEqual([]);
  });

  it('filters with a specification', async () => {
    const index = newIndex();
    index.register(
      new FakeProvider({ name: 'b', kind: 'branch', entries: [entry('branch', 'main')] }),
    );
    index.register(
      new FakeProvider({ name: 't', kind: 'tag', entries: [entry('tag', 'main-tag')] }),
    );
    await index.whenIdle();
    expect(ids(index.query('main', { where: not(kindIs('branch')) }))).toEqual(['main-tag']);
    expect(
      ids(
        index.query('main', {
          where: and(kindIs('tag'), { isSatisfiedBy: (e) => e.id.endsWith('tag') }),
        }),
      ),
    ).toEqual(['main-tag']);
  });

  it('matches several words in any order, case-insensitively', async () => {
    const index = await loaded([
      entry('command', 'git.push', { label: 'Git: Push' }),
      entry('command', 'git.pull', { label: 'Git: Pull' }),
    ]);
    expect(ids(index.query('PUSH git'))).toEqual(['git.push']);
    expect(ids(index.query('git pu'))).toEqual(['git.pull', 'git.push']);
    expect(index.query('git nothing')).toEqual([]);
  });

  it('matches detail and keywords after the label, with a lower score and no label ranges', async () => {
    const index = await loaded([
      entry('command', 'a', { label: 'Alpha', detail: 'remote operation', keywords: ['sync'] }),
      entry('command', 'b', { label: 'remote' }),
    ]);
    const hits = index.query('remote');
    expect(ids(hits)).toEqual(['b', 'a']);
    expect(hits[0]?.score).toBeGreaterThan(hits[1]?.score ?? 0);
    expect(hits[1]?.ranges).toEqual([]);
    expect(ids(index.query('sync'))).toEqual(['a']);
    // One word in the label, one in the detail.
    const mixed = index.query('alp sync');
    expect(ids(mixed)).toEqual(['a']);
    expect(mixed[0]?.ranges).toEqual([[0, 3]]);
    expect(index.query('alp nothing')).toEqual([]);
  });

  it('handles unicode, CRLF and huge labels', async () => {
    const huge = 'x'.repeat(10_000);
    const index = await loaded(
      [
        entry('file', 'dir/日本語.txt'),
        entry('file', 'café.md'),
        entry('file', 'nai\u0308ve.md'),
        entry('file', 'crlf\r\nname'),
        entry('file', huge),
      ],
      'file',
    );
    expect(ids(index.query('日本'))).toEqual(['dir/日本語.txt']);
    expect(ids(index.query('café'))).toEqual(['café.md']);
    // Composed and decomposed spellings are the same text (NFC) in queries and labels.
    expect(ids(index.query('cafe\u0301'))).toEqual(['caf\u00e9.md']);
    expect(ids(index.query('naïve'))).toEqual(['nai\u0308ve.md']);
    expect(index.query('naïve')[0]?.label).toBe('na\u00efve.md');
    expect(ids(index.query('crlfname'))).toEqual(['crlf\r\nname']);
    expect(ids(index.query('xxx'))).toEqual([huge]);
    expect(index.query('q'.repeat(10_000))).toEqual([]);
  });

  it('is case insensitive for the query and the entry', async () => {
    const index = await loaded([entry('file', 'README.md')], 'file');
    expect(ids(index.query('readme'))).toEqual(['README.md']);
    expect(ids(index.query('README'))).toEqual(['README.md']);
  });

  it('drops duplicate ids of one provider (first wins)', async () => {
    const index = await loaded([
      entry('command', 'x', { label: 'first' }),
      entry('command', 'x', { label: 'second' }),
    ]);
    expect(index.size).toBe(1);
    expect(index.query('')[0]?.label).toBe('first');
  });

  it('stamps the provider kind on its entries', async () => {
    const index = await loaded([entry('file', 'x')], 'command');
    expect(index.query('x')[0]?.kind).toBe('command');
  });

  it('truncates an oversized provider list and warns', async () => {
    const logger = new RecordingLogger();
    const index = newIndex({ maxEntriesPerSegment: 3, logger });
    index.register(
      new FakeProvider({
        name: 'p',
        kind: 'file',
        entries: Array.from({ length: 10 }, (_, i) => entry('file', `f${String(i)}`)),
      }),
    );
    await index.whenIdle();
    expect(index.size).toBe(3);
    expect(logger.find('search segment truncated').length > 0).toBe(true);
  });
});

describe('SearchIndex providers', () => {
  it('rejects a second provider with the same name', () => {
    const index = newIndex();
    index.register(new FakeProvider({ name: 'p', kind: 'command' }));
    expect(() => index.register(new FakeProvider({ name: 'p', kind: 'tag' }))).toThrow();
  });

  it('removes a provider and its entries on release (idempotent), allowing re-registration', async () => {
    const index = newIndex();
    const r = index.register(
      new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'x')] }),
    );
    await index.whenIdle();
    expect(index.size).toBe(1);
    r.release();
    r.release();
    expect(index.size).toBe(0);
    index.register(
      new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'y')] }),
    );
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['y']);
    // Releasing the stale handle must not remove the new provider.
    r.release();
    expect(index.size).toBe(1);
  });

  it('refreshes a global provider when it reports a change, and stops after release', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'setting', entries: [entry('setting', 'a')] });
    const index = newIndex();
    const r = index.register(p);
    await index.whenIdle();
    expect(p.listeners).toBe(1);
    p.entries = [entry('setting', 'a'), entry('setting', 'b')];
    p.fire();
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['a', 'b']);
    r.release();
    expect(p.listeners).toBe(0);
  });

  it('applies the latest data when changes arrive during a refresh (one extra run)', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'setting', entries: [entry('setting', 'v1')] });
    const g = gate();
    p.gate = g;
    const index = newIndex({ providers: [p] });
    await Promise.resolve();
    expect(p.calls).toHaveLength(1);
    // Three changes while the first listing is in flight.
    p.entries = [entry('setting', 'v2')];
    p.fire();
    p.fire();
    p.fire();
    p.gate = undefined;
    g.resolve(undefined);
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['v2']);
    expect(p.calls).toHaveLength(2);
  });

  it('keeps the previous entries when a refresh fails, and logs it', async () => {
    const logger = new RecordingLogger();
    const p = new FakeProvider({ name: 'p', kind: 'setting', entries: [entry('setting', 'old')] });
    const index = newIndex({ providers: [p], logger });
    await index.whenIdle();
    p.failWith = failure();
    p.entries = [entry('setting', 'new')];
    p.fire();
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['old']);
    expect(logger.find('search refresh failed').length > 0).toBe(true);
    p.failWith = undefined;
    p.fire();
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['new']);
  });

  it('survives a provider that throws', async () => {
    const logger = new RecordingLogger();
    const bad = new FakeProvider({ name: 'bad', kind: 'setting' });
    bad.throwWith = new Error('defect');
    const good = new FakeProvider({
      name: 'good',
      kind: 'command',
      entries: [entry('command', 'ok')],
    });
    const index = newIndex({ providers: [bad, good], logger });
    await index.whenIdle();
    expect(ids(index.query(''))).toEqual(['ok']);
    const r = await index.rebuild();
    expect(r.ok && r.value.failures.map((f) => [f.provider, f.error.code])).toEqual([
      ['bad', 'Internal'],
    ]);
  });

  it('ignores a listing that finishes after its provider was released', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'x')] });
    const g = gate();
    p.gate = g;
    const index = newIndex();
    const r = index.register(p);
    r.release();
    g.resolve(undefined);
    await index.whenIdle();
    expect(index.size).toBe(0);
  });
});

describe('SearchIndex.rebuild', () => {
  it('refreshes global providers and reports counts', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'a')] });
    const index = newIndex({ providers: [p] });
    await index.whenIdle();
    p.entries = [entry('command', 'a'), entry('command', 'b')];
    const r = await index.rebuild();
    expect(r).toEqual({ ok: true, value: { entries: 2, failures: [] } });
    expect(ids(index.query(''))).toEqual(['a', 'b']);
  });

  it('lists repository providers only for the given session, tagging entries with its id', async () => {
    const s = await open();
    const p = new FakeProvider({
      name: 'r',
      kind: 'file',
      scope: 'repo',
      entries: [entry('file', 'a.ts')],
    });
    const index = newIndex({ providers: [p] });
    await index.whenIdle();
    expect(p.calls).toEqual([]);
    expect(index.query('')).toEqual([]);
    const r = await index.rebuild(s);
    expect(r.ok && r.value.entries).toBe(1);
    expect(p.calls).toEqual([s]);
    expect(index.query('a')[0]?.repo).toBe(s.id);
  });

  it('keeps entries of repositories apart and honours the repo context', async () => {
    const a = await open('/repo-a');
    const b = await open('/repo-b');
    expect(a.id).not.toBe(b.id);
    const p = new FakeProvider({
      name: 'r',
      kind: 'file',
      scope: 'repo',
      entries: [entry('file', 'x.ts')],
    });
    const g = new FakeProvider({
      name: 'g',
      kind: 'command',
      entries: [entry('command', 'x.cmd')],
    });
    const index = newIndex({ providers: [p, g] });
    await index.rebuild(a);
    await index.rebuild(b);
    expect(index.query('x').map((h) => [h.id, h.repo])).toEqual([
      ['x.cmd', undefined],
      ['x.ts', a.id],
      ['x.ts', b.id],
    ]);
    expect(index.query('x', { repo: a.id }).map((h) => [h.id, h.repo])).toEqual([
      ['x.cmd', undefined],
      ['x.ts', a.id],
    ]);
  });

  it('reports a failing provider, keeps its entries and still refreshes the others', async () => {
    const a = new FakeProvider({ name: 'a', kind: 'command', entries: [entry('command', 'a1')] });
    const b = new FakeProvider({ name: 'b', kind: 'setting', entries: [entry('setting', 'b1')] });
    const index = newIndex({ providers: [a, b] });
    await index.whenIdle();
    a.entries = [entry('command', 'a2')];
    b.failWith = failure();
    b.entries = [entry('setting', 'b2')];
    const r = await index.rebuild();
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.value.failures).toHaveLength(1);
    expect(r.value.failures[0]?.provider).toBe('b');
    expect(r.value.failures[0]?.error.code).toBe('GitFailed');
    expect(r.value.entries).toBe(1);
    expect(ids(index.query(''))).toEqual(['a2', 'b1']);
  });

  it('fails with Cancelled when the signal is already aborted, without listing', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'command' });
    const index = newIndex({ providers: [p] });
    await index.whenIdle();
    const before = p.calls.length;
    const c = new AbortController();
    c.abort();
    const r = await index.rebuild(undefined, { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(p.calls).toHaveLength(before);
  });

  it('cancels a running listing and keeps the previous entries', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'old')] });
    const index = newIndex({ providers: [p] });
    await index.whenIdle();
    p.entries = [entry('command', 'new')];
    const g = gate();
    p.gate = g;
    const c = new AbortController();
    const running = index.rebuild(undefined, { signal: c.signal });
    await Promise.resolve();
    c.abort();
    const r = await running;
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(p.aborted).toBe(1);
    expect(ids(index.query(''))).toEqual(['old']);
  });

  it('times out with Timeout when a clock is given', async () => {
    const s = await open();
    const p = new FakeProvider({ name: 'p', kind: 'command' });
    const index = newIndex({ providers: [p], clock: s.clock });
    await index.whenIdle();
    const g = gate();
    p.gate = g;
    const running = index.rebuild(undefined, { timeoutMs: 1000 });
    await Promise.resolve();
    await s.clock.advance(1001);
    const r = await running;
    expect(!r.ok && r.error.code).toBe('Timeout');
    g.resolve(undefined);
  });

  it('includes changes that happened before the rebuild', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'a')] });
    const g = gate();
    p.gate = g;
    const index = newIndex({ providers: [p] });
    await Promise.resolve();
    p.entries = [entry('command', 'b')];
    p.gate = undefined;
    const running = index.rebuild();
    g.resolve(undefined);
    const r = await running;
    expect(r.ok).toBe(true);
    expect(ids(index.query(''))).toEqual(['b']);
  });

  it('shares one listing between concurrent rebuilds', async () => {
    const p = new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'a')] });
    const index = newIndex({ providers: [p] });
    await index.whenIdle();
    const before = p.calls.length;
    const g = gate();
    p.gate = g;
    const one = index.rebuild();
    const two = index.rebuild();
    await Promise.resolve();
    g.resolve(undefined);
    await Promise.all([one, two]);
    expect(p.calls.length - before).toBeLessThanOrEqual(2);
  });
});

describe('incremental updates on repo.changed', () => {
  async function setup() {
    const s = await open();
    const refs = new FakeProvider({ name: 'refs', kind: 'branch', scope: 'repo', areas: ['refs'] });
    const files = new FakeProvider({ name: 'files', kind: 'file', scope: 'repo', areas: ['head'] });
    const any = new FakeProvider({ name: 'any', kind: 'tag', scope: 'repo' });
    refs.entries = [entry('branch', 'main')];
    files.entries = [entry('file', 'a.ts')];
    any.entries = [entry('tag', 'v1')];
    const index = newIndex({ providers: [refs, files, any] });
    await index.rebuild(s);
    return { s, refs, files, any, index };
  }

  it('refreshes only the providers whose areas changed (and those without areas)', async () => {
    const { s, refs, files, any, index } = await setup();
    const base = [refs.calls.length, files.calls.length, any.calls.length];
    refs.entries = [entry('branch', 'main'), entry('branch', 'topic')];
    changed(s, ['refs']);
    await index.whenIdle();
    expect(ids(index.query('topic'))).toEqual(['topic']);
    expect(refs.calls.length).toBe((base[0] ?? 0) + 1);
    expect(files.calls.length).toBe(base[1]);
    expect(any.calls.length).toBe((base[2] ?? 0) + 1);
  });

  it('picks up new files on head changes and ignores unrelated areas', async () => {
    const { s, files, index } = await setup();
    files.entries = [entry('file', 'a.ts'), entry('file', 'b.ts')];
    changed(s, ['worktree', 'index']);
    await index.whenIdle();
    expect(index.query('b.ts')).toEqual([]);
    changed(s, ['head']);
    await index.whenIdle();
    expect(ids(index.query('b.ts'))).toEqual(['b.ts']);
  });

  it('removes entries that disappeared', async () => {
    const { s, refs, index } = await setup();
    refs.entries = [];
    changed(s, ['refs']);
    await index.whenIdle();
    expect(index.query('main')).toEqual([]);
  });

  it('coalesces a burst of changes into the latest state', async () => {
    const { s, refs, index } = await setup();
    const before = refs.calls.length;
    for (let i = 0; i < 20; i++) {
      refs.entries = [entry('branch', `b${String(i)}`)];
      changed(s, ['refs']);
    }
    await index.whenIdle();
    expect(ids(index.query(''))).toContain('b19');
    expect(ids(index.query('')).filter((x) => x.startsWith('b') && x !== 'b19')).toEqual([]);
    expect(refs.calls.length - before).toBeLessThan(20);
  });

  it('stops following a released session but keeps its entries; forget drops them', async () => {
    const { s, refs, index } = await setup();
    index.attach(s).release();
    refs.entries = [entry('branch', 'late')];
    changed(s, ['refs']);
    await index.whenIdle();
    expect(index.query('late')).toEqual([]);
    expect(index.query('main')).toHaveLength(1);
    index.forget(s.id);
    expect(index.query('main')).toEqual([]);
    expect(index.query('a.ts')).toEqual([]);
  });

  it('forget stops updates and drops late results', async () => {
    const { s, refs, index } = await setup();
    const g = gate();
    refs.gate = g;
    changed(s, ['refs']);
    await Promise.resolve();
    index.forget(s.id);
    g.resolve(undefined);
    await index.whenIdle();
    expect(index.size).toBe(0);
  });

  it('attach is idempotent per session and a new provider is listed for attached sessions', async () => {
    const { s, index } = await setup();
    const r1 = index.attach(s);
    const r2 = index.attach(s);
    expect(r1).toBe(r2);
    const later = new FakeProvider({
      name: 'later',
      kind: 'tag',
      scope: 'repo',
      entries: [entry('tag', 'later')],
    });
    index.register(later);
    await index.whenIdle();
    expect(ids(index.query('later'))).toEqual(['later']);
    expect(later.calls).toEqual([s]);
  });

  it('survives a session whose events were cleared by dispose', async () => {
    const { s, index, refs } = await setup();
    await s.dispose();
    sessions.splice(sessions.indexOf(s), 1);
    refs.entries = [entry('branch', 'zzz')];
    expect(() => {
      changed(s, ['refs']);
    }).not.toThrow();
    await index.whenIdle();
    expect(index.query('zzz')).toEqual([]);
  });

  it('dispose cancels a running background listing', async () => {
    const index = newIndex();
    const p = new FakeProvider({ name: 'p', kind: 'command', entries: [entry('command', 'a')] });
    p.gate = gate();
    index.register(p);
    await new Promise((r) => setTimeout(r, 0));
    expect(p.calls).toHaveLength(1);
    index.dispose();
    await index.whenIdle();
    expect(p.aborted).toBe(1);
    expect(index.size).toBe(0);
  });

  it('dispose drops everything and ignores later triggers', async () => {
    const { s, index, refs } = await setup();
    index.dispose();
    index.dispose();
    expect(index.size).toBe(0);
    refs.entries = [entry('branch', 'zzz')];
    changed(s, ['refs']);
    await index.whenIdle();
    expect(index.size).toBe(0);
    expect(refs.listeners).toBe(0);
    expect(
      index.register(
        new FakeProvider({ name: 'n', kind: 'command', entries: [entry('command', 'q')] }),
      ),
    ).toBeDefined();
    await index.whenIdle();
    expect(index.size).toBe(0);
  });
});
