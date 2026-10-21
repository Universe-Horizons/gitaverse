import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { unsafeRefName, type Ref } from '@git-averse/domain';
import { deferred, ok } from '@git-averse/kernel';
import type { RefsPort } from '@git-averse/ports';
import { RecordingLogger, scenarioBuilder, type InMemoryReadModel } from '@git-averse/testing';

import { branchy, changed, linear, sessionOf } from './__fixtures__/harness.js';
import { RefsService, buildView } from './refs-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function open(b = branchy()) {
  const r = await sessionOf(b.build());
  sessions.push(r.s);
  return r;
}

function names(refs: readonly Ref[]): string[] {
  return refs.map((r) => r.name);
}

/** Replaces one method of a read-model port (the recorded engine reads it at call time). */
function patch<K extends keyof RefsPort>(model: InMemoryReadModel, key: K, fn: RefsPort[K]): void {
  (model.refs as Record<K, RefsPort[K]>)[key] = fn;
}

describe('RefsService.list', () => {
  it('groups branches, remote branches per remote, tags and stashes with counts', async () => {
    const b = branchy();
    b.remoteBranch('upstream', 'main', { at: 'a' });
    b.remoteBranch('origin', 'HEAD', { at: 'b' });
    b.stash({ message: 'one', files: { 'a.txt': 's1\n' } });
    b.stash({ message: 'two', files: { 'a.txt': 's2\n' } });
    const { s } = await open(b);
    const view = await new RefsService().list(s);
    if (!view.ok) throw new Error(view.error.code);
    const v = view.value;
    expect(names(v.local)).toEqual(['refs/heads/feature', 'refs/heads/main', 'refs/heads/topic']);
    expect(v.remotes.map((g) => [g.remote, names(g.refs)])).toEqual([
      ['origin', ['refs/remotes/origin/main']],
      ['upstream', ['refs/remotes/upstream/main']],
    ]);
    expect(names(v.tags)).toEqual(['refs/tags/v1']);
    expect(v.stashes.map((x) => x.index)).toEqual([0, 1]);
    expect(v.stashes[0]?.message).toBe('On main: two');
    expect(v.counts).toEqual({ local: 3, remote: 2, tags: 1, stashes: 2 });
    expect(v.head).toMatchObject({ kind: 'branch', ref: 'refs/heads/main' });
    expect(v.generations).toEqual({ refs: 0, head: 0, stash: 0 });
  });

  it('buildView leaves out notes, internal and other refs', () => {
    const oid = 'a'.repeat(40) as never;
    const ref = (name: string): Ref => ({
      name: unsafeRefName(name),
      oid,
      objectType: 'commit',
      isHead: false,
    });
    const v = buildView(
      [
        ref('refs/notes/commits'),
        ref('refs/git-averse/undo'),
        ref('refs/foo/bar'),
        ref('refs/heads/x'),
      ],
      { kind: 'unborn' },
      [],
      { refs: 1, head: 2, index: 0, worktree: 0, stash: 3, config: 0, opState: 0, objects: 0 },
    );
    expect(names(v.local)).toEqual(['refs/heads/x']);
    expect(v.counts).toEqual({ local: 1, remote: 0, tags: 0, stashes: 0 });
    expect(v.generations).toEqual({ refs: 1, head: 2, stash: 3 });
  });

  it('caches by the refs, head and stash generations only', async () => {
    const { s, model } = await open();
    const refs = new RefsService();
    const first = await refs.list(s);
    const again = await refs.list(s);
    expect(again).toEqual(first);
    if (first.ok && again.ok) expect(again.value).toBe(first.value);
    expect(model.callCount('refs.list')).toBe(1);
    changed(s, ['worktree', 'index', 'config', 'objects']);
    await refs.list(s);
    expect(model.callCount('refs.list')).toBe(1);
    expect(model.callCount('discovery.head')).toBe(1);
    changed(s, ['stash']);
    await refs.list(s);
    expect(model.callCount('refs.stashes')).toBe(2);
    // The refs list itself is still cached in SessionCaches (its area did not move).
    expect(model.callCount('refs.list')).toBe(1);
    changed(s, ['refs']);
    const after = await refs.list(s);
    expect(model.callCount('refs.list')).toBe(2);
    expect(after.ok && after.value.generations.refs).toBe(1);
    refs.invalidate(s);
    await refs.list(s);
    expect(model.callCount('discovery.head')).toBe(4);
  });

  it('shares concurrent reads; an aborting caller does not cancel the others', async () => {
    const { s, model } = await open();
    const gate = deferred<undefined>();
    const original = model.refs.list.bind(model.refs);
    patch(model, 'list', async (repo, opts, o) => {
      await gate.promise;
      return original(repo, opts, o);
    });
    const refs = new RefsService();
    const c = new AbortController();
    const a = refs.list(s, { signal: c.signal });
    const b = refs.list(s);
    c.abort();
    expect(await a).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    gate.resolve(undefined);
    const rb = await b;
    expect(rb.ok).toBe(true);
    expect(model.callCount('refs.list')).toBe(1);
  });

  it('does not store a view read while refs changed (compare-and-set)', async () => {
    const { s, model } = await open();
    const original = model.refs.stashes.bind(model.refs);
    let raced = false;
    patch(model, 'stashes', async (repo, o) => {
      if (!raced) {
        raced = true;
        s.generations.bump(['refs']);
      }
      return original(repo, o);
    });
    const refs = new RefsService();
    expect((await refs.list(s)).ok).toBe(true);
    await refs.list(s);
    expect(model.callCount('discovery.head')).toBe(2);
  });

  it('propagates engine errors and cancellation', async () => {
    const { s, model } = await open();
    const refs = new RefsService();
    model.failNext('refs.stashes', 'GitFailed');
    expect(await refs.list(s)).toMatchObject({ ok: false, error: { code: 'GitFailed' } });
    model.failNext('discovery.head', 'NotARepository');
    expect(await refs.list(s)).toMatchObject({ ok: false, error: { code: 'NotARepository' } });
    const c = new AbortController();
    c.abort();
    expect(await refs.list(s, { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
    expect((await refs.list(s)).ok).toBe(true);
  });

  it('an unborn repository has an empty view', async () => {
    const { s } = await open(scenarioBuilder({ path: '/repo' }));
    const v = await new RefsService().list(s);
    expect(v).toMatchObject({
      ok: true,
      value: { head: { kind: 'unborn' }, counts: { local: 0, remote: 0, tags: 0, stashes: 0 } },
    });
  });
});

describe('RefsService.enrichVisible', () => {
  it('loads annotations of annotated tags and ahead/behind of branches, once', async () => {
    const b = branchy();
    b.tag('light', { at: 'b' });
    const { s, model } = await open(b);
    const refs = new RefsService();
    const r = await refs.enrichVisible(s, [
      unsafeRefName('refs/tags/v1'),
      unsafeRefName('refs/tags/light'),
      unsafeRefName('refs/heads/topic'),
      unsafeRefName('refs/remotes/origin/main'),
      unsafeRefName('refs/heads/gone'),
      unsafeRefName('refs/heads/topic'),
    ]);
    expect(r).toEqual(ok(undefined));
    const enrichCalls = s.recorded.calls.filter((c) => c.method === 'enrich');
    expect(enrichCalls.map((c) => [c.args[1], c.args[2]])).toEqual([
      [['refs/tags/v1'], ['annotation']],
      [['refs/heads/topic', 'refs/remotes/origin/main'], ['aheadBehindHead']],
    ]);
    expect(
      enrichCalls.every((c) => (c.args[3] as { priority?: string }).priority === 'background'),
    ).toBe(true);
    const view = await refs.list(s);
    if (!view.ok) throw new Error('list');
    expect(view.value.tags.find((t) => t.name === 'refs/tags/v1')?.annotation?.subject).toBe(
      'release 1',
    );
    expect(view.value.local.find((t) => t.name === 'refs/heads/topic')?.aheadBehindHead).toEqual({
      ahead: 1,
      behind: 3,
    });
    // Already enriched: nothing asked again.
    await refs.enrichVisible(s, [unsafeRefName('refs/heads/topic')]);
    expect(model.callCount('refs.enrich')).toBe(2);
    // A rebuilt view (refs changed) keeps enrichments of unchanged refs.
    changed(s, ['refs']);
    const rebuilt = await refs.list(s);
    expect(
      rebuilt.ok && rebuilt.value.tags.find((t) => t.name === 'refs/tags/v1')?.annotation,
    ).toBeTruthy();
  });

  it('skips ahead/behind on an unborn HEAD and does nothing for nothing', async () => {
    const { s, model } = await open();
    const refs = new RefsService();
    expect(await refs.enrichVisible(s, [])).toEqual(ok(undefined));
    expect(model.callCount('refs.enrich')).toBe(0);
  });

  it('reports enrichment failures and logs them', async () => {
    const { s, model } = await open();
    const logger = new RecordingLogger();
    const refs = new RefsService({ logger });
    model.failNext('refs.enrich', 'GitFailed');
    expect(await refs.enrichVisible(s, [unsafeRefName('refs/tags/v1')])).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    expect(logger.messages('debug')).toContain('ref enrichment failed');
    model.failNext('refs.list', 'Io');
    changed(s, ['refs']);
    expect(await refs.enrichVisible(s, [unsafeRefName('refs/tags/v1')])).toMatchObject({
      ok: false,
      error: { code: 'Io' },
    });
  });

  it('chunks large requests', async () => {
    const b = linear(1);
    for (let i = 0; i < 230; i++) b.branch(`b${String(i).padStart(3, '0')}`);
    const { s, model } = await open(b);
    const all = await new RefsService().list(s);
    if (!all.ok) throw new Error('list');
    const refs = new RefsService();
    expect(
      await refs.enrichVisible(
        s,
        all.value.local.map((r) => r.name),
      ),
    ).toEqual(ok(undefined));
    expect(model.callCount('refs.enrich')).toBe(3);
  });
});
