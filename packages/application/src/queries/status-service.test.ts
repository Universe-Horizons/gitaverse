import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import type { WorkingTreeStatus } from '@git-averse/domain';
import { deferred, type AsyncResult } from '@git-averse/kernel';
import { FakeClock, scenarioBuilder, type InMemoryReadModel } from '@git-averse/testing';

import { changed, linear, sessionOf } from './__fixtures__/harness.js';
import type { StatusSession } from './session-view.js';
import { StatusService } from './status-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function open() {
  const r = await sessionOf(linear(2).worktree({ 'f.txt': 'edited\n', 'new.txt': 'n\n' }).build());
  sessions.push(r.s);
  return r;
}

/** Holds status reads until released; records the signal each read got. */
function gateStatus(model: InMemoryReadModel) {
  const gate = deferred<undefined>();
  const signals: AbortSignal[] = [];
  const original = model.status.status.bind(model.status);
  model.status.status = async (repo, opts, o): AsyncResult<WorkingTreeStatus> => {
    if (o?.signal !== undefined) signals.push(o.signal);
    await gate.promise;
    return original(repo, opts, o);
  };
  return {
    release: () => {
      gate.resolve(undefined);
    },
    signals,
  };
}

describe('StatusService', () => {
  it('reads status with the untracked mode of the refresh scheduler and caches it', async () => {
    const { s, model } = await open();
    const status = new StatusService();
    const r = await status.get(s);
    if (!r.ok) throw new Error(r.error.code);
    expect(r.value.untrackedMode).toBe('all');
    expect(r.value.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['f.txt', '.', 'M'],
      ['new.txt', '?', '?'],
    ]);
    await status.get(s);
    expect(model.callCount('status.status')).toBe(1);
    changed(s, ['worktree']);
    await status.get(s);
    expect(model.callCount('status.status')).toBe(2);
    changed(s, ['objects']);
    await status.get(s);
    expect(model.callCount('status.status')).toBe(2);
  });

  it('single-flight: one subscriber aborting keeps the read alive for the other', async () => {
    const { s, model } = await open();
    const gate = gateStatus(model);
    const status = new StatusService();
    const c = new AbortController();
    const a = status.get(s, { signal: c.signal });
    const b = status.get(s);
    c.abort();
    expect(await a).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    gate.release();
    const rb = await b;
    expect(rb.ok).toBe(true);
    expect(model.callCount('status.status')).toBe(1);
    expect(gate.signals.every((sig) => !sig.aborted)).toBe(true);
  });

  it('the read is aborted when every subscriber aborted; the next call starts a new one', async () => {
    const { s, model } = await open();
    const gate = gateStatus(model);
    const status = new StatusService();
    const c1 = new AbortController();
    const c2 = new AbortController();
    const a = status.get(s, { signal: c1.signal });
    const b = status.get(s, { signal: c2.signal });
    c1.abort();
    c2.abort();
    expect(await a).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(await b).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    gate.release();
    expect(gate.signals.some((sig) => sig.aborted)).toBe(true);
    expect((await status.get(s)).ok).toBe(true);
    expect(model.callCount('status.status')).toBe(2);
  });

  it('a bare repository is Unsupported without touching the engine', async () => {
    const r = await sessionOf(scenarioBuilder({ path: '/r.git', bare: true }).commit('a').build());
    sessions.push(r.s);
    expect(await new StatusService().get(r.s)).toMatchObject({
      ok: false,
      error: { code: 'Unsupported' },
    });
    expect(r.model.callCount('status.status')).toBe(0);
  });

  it('a status cached in another untracked mode is not served', async () => {
    const { s, model } = await open();
    const status = new StatusService();
    await status.get(s);
    const degraded: StatusSession = { ...s, refresh: { untrackedMode: 'no' } };
    const r = await status.get(degraded);
    expect(r.ok && r.value.untrackedMode).toBe('no');
    expect(r.ok && r.value.entries.map((e) => e.path)).toEqual(['f.txt']);
    expect(model.callCount('status.status')).toBe(2);
    expect(s.recorded.calls.at(-1)?.args[1]).toEqual({ untracked: 'no' });
  });

  it('propagates errors and honours timeoutMs on the injected clock', async () => {
    const { s, model } = await open();
    model.failNext('status.status', 'IndexLocked');
    const status = new StatusService({ clock: new FakeClock() });
    expect(await status.get(s)).toMatchObject({ ok: false, error: { code: 'IndexLocked' } });
    expect(await status.get(s, { timeoutMs: 0 })).toMatchObject({
      ok: false,
      error: { code: 'Timeout' },
    });
    // Without a clock the timeout and priority go to the child calls.
    const plain = new StatusService();
    expect((await plain.get(s, { timeoutMs: 60_000, priority: 'background' })).ok).toBe(true);
    expect(s.recorded.calls.at(-1)?.args[2]).toMatchObject({
      timeoutMs: 60_000,
      priority: 'background',
    });
  });
});
