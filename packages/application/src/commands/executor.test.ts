import { afterEach, describe, expect, it, vi } from 'vitest';
import { z } from 'zod';

import { unsafeRefName } from '@git-averse/domain';
import { AppError, deferred, err, ok } from '@git-averse/kernel';

import { fakeGitDir } from './__fixtures__/fake-git.js';
import { probeHandler } from './__fixtures__/handlers.js';
import { makeHarness, type Harness } from './__fixtures__/harness.js';
import { commandsFinishedMetric } from './executor.js';
import { undoRefName } from './snapshot-store.js';
import type { CommandSpec, OpEvents } from './types.js';

let h: Harness | undefined;
afterEach(async () => {
  await h?.dispose();
  h = undefined;
});

const spec = (params: unknown = {}): CommandSpec => ({ type: 'branch.setUpstream', params });

function eventTypes(harness: Harness): string[] {
  return harness.events.map(([k]) => k);
}

describe('CommandExecutor pipeline order', () => {
  it('validates, locks, checks, snapshots, executes, journals, refreshes, emits, unlocks', async () => {
    const order: string[] = [];
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          refsTouched: [unsafeRefName('refs/heads/x')],
          onValidate: () => order.push('validate'),
          preconditions: () => {
            order.push('preconditions');
            return Promise.resolve(ok([]));
          },
          execute: async (ctx) => {
            order.push('execute');
            const oid = await ctx.engine.refUpdate.hashObject(
              ctx.session.info,
              new Uint8Array([1]),
              {
                write: true,
              },
            );
            if (!oid.ok) return oid;
            return ctx.engine.refUpdate.update(
              ctx.session.info,
              unsafeRefName('refs/heads/x'),
              oid.value,
              null,
              'x',
            );
          },
        }),
      ],
    });
    const harness = h;
    harness.fake.commitFiles({ 'a.txt': 'a\n' });
    harness.session.lock.events.on('writeStart', () => order.push('writeStart'));
    harness.session.lock.events.on('writeEnd', () => order.push('writeEnd'));
    const take = harness.snapshots.take.bind(harness.snapshots);
    vi.spyOn(harness.snapshots, 'take').mockImplementation((...a) => {
      order.push('snapshot');
      return take(...a);
    });
    const append = harness.journal.append.bind(harness.journal);
    vi.spyOn(harness.journal, 'append').mockImplementation((...a) => {
      order.push('journal');
      return append(...a);
    });
    const force = harness.session.refresh.forceRefresh.bind(harness.session.refresh);
    vi.spyOn(harness.session.refresh, 'forceRefresh').mockImplementation((...a) => {
      order.push('refresh');
      return force(...a);
    });
    harness.executor.events.on('op.started', () => order.push('op.started'));
    harness.executor.events.on('op.finished', () => order.push('op.finished'));
    harness.executor.events.on('journal.changed', () => order.push('journal.changed'));

    const r = await harness.executor.run(harness.session, spec());
    expect(r.ok).toBe(true);
    expect(order).toEqual([
      'validate',
      'op.started',
      'writeStart',
      'preconditions',
      'snapshot',
      'execute',
      'journal',
      'refresh',
      'op.finished',
      'journal.changed',
      'writeEnd',
    ]);
    if (!r.ok) return;
    expect(r.value.journalEntryId).toBe(r.value.opId);
    expect(r.value.value).toBeUndefined();
    expect(harness.journal.entries(harness.session).map((e) => e.id)).toEqual([r.value.opId]);
    expect(
      harness.session.metrics.counterValue(commandsFinishedMetric, {
        type: 'branch.setUpstream',
        result: 'ok',
      }),
    ).toBe(1);
  });
});

describe('CommandExecutor validation', () => {
  it('rejects an unknown kind with InvalidArgument and no events', async () => {
    h = await makeHarness({ samples: false });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('InvalidArgument');
    expect(h.events).toEqual([]);
  });

  it('rejects invalid params with field paths before locking', async () => {
    const executed = vi.fn();
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          schema: z.object({ name: z.string(), nested: z.object({ n: z.number() }) }),
          execute: () => {
            executed();
            return Promise.resolve(ok(1));
          },
        }),
      ],
    });
    let locked = false;
    h.session.lock.events.on('writeStart', () => {
      locked = true;
    });
    const r = await h.executor.run(h.session, spec({ name: 1, nested: { n: 'x' } }));
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.error.code).toBe('InvalidArgument');
    expect(r.error.details['issues']).toEqual([
      { path: 'name', message: expect.any(String) as unknown },
      { path: 'nested.n', message: expect.any(String) as unknown },
    ]);
    expect(locked).toBe(false);
    expect(executed).not.toHaveBeenCalled();
    expect(h.events).toEqual([]);
  });
});

describe('CommandExecutor defects and ids', () => {
  it('converts a throwing schema into Internal before anything runs', async () => {
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          onValidate: () => {
            throw new Error('schema bug');
          },
        }),
      ],
    });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('Internal');
    expect(h.events).toEqual([]);
  });

  it('refuses an operation id that is already in use', async () => {
    const gate = deferred<undefined>();
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: async () => {
            await gate.promise;
            return ok(undefined);
          },
        }),
      ],
    });
    const first = h.executor.run(h.session, spec(), { opId: 'same' });
    const second = await h.executor.run(h.session, spec(), { opId: 'same' });
    expect(second.ok ? undefined : second.error.code).toBe('InvalidArgument');
    gate.resolve(undefined);
    expect((await first).ok).toBe(true);
    // Free again once finished.
    expect((await h.executor.run(h.session, spec(), { opId: 'same' })).ok).toBe(true);
  });
});

describe('CommandExecutor preconditions', () => {
  it('a failing precondition leaves no snapshot and no journal entry', async () => {
    const executed = vi.fn();
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          preconditions: () =>
            Promise.resolve(
              err(
                AppError.create({
                  code: 'PreconditionFailed',
                  message: { key: 'k', fallback: 'no' },
                }),
              ),
            ),
          execute: () => {
            executed();
            return Promise.resolve(ok(1));
          },
        }),
      ],
    });
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('PreconditionFailed');
    expect(executed).not.toHaveBeenCalled();
    expect(h.fake.refs.has(undoRefName)).toBe(false);
    expect((await h.journal.load(h.session)).ok).toBe(true);
    expect(h.journal.entries(h.session)).toEqual([]);
    expect(h.events.at(-1)).toEqual([
      'op.finished',
      expect.objectContaining({ result: 'error', warnings: [] }),
    ]);
  });

  it('returns OperationInProgress while a merge runs unless the handler allows it', async () => {
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({ type: 'branch.setUpstream' }),
        probeHandler({ type: 'branch.rename', allowDuringOperation: ['merge'] }),
        probeHandler({ type: 'branch.delete', allowDuringOperation: true }),
        probeHandler({ type: 'tag.create', allowDuringOperation: false }),
      ],
    });
    h.fake.opState = { kind: 'merge', heads: [] };
    const blocked = await h.executor.run(h.session, spec());
    expect(blocked.ok ? undefined : blocked.error).toMatchObject({
      code: 'OperationInProgress',
      details: { operation: 'merge' },
    });
    const allowed = await h.executor.run(h.session, {
      type: 'branch.rename',
      params: {},
    });
    expect(allowed.ok).toBe(true);
    const any = await h.executor.run(h.session, {
      type: 'branch.delete',
      params: {},
    });
    expect(any.ok).toBe(true);
    const no = await h.executor.run(h.session, { type: 'tag.create', params: {} });
    expect(no.ok ? undefined : no.error.code).toBe('OperationInProgress');
    h.fake.opState = { kind: 'rebase', interactive: false };
    const rebase = await h.executor.run(h.session, {
      type: 'branch.rename',
      params: {},
    });
    expect(rebase.ok ? undefined : rebase.error.code).toBe('OperationInProgress');
  });

  it('propagates an operation-state read failure', async () => {
    h = await makeHarness({ samples: false, handlers: [probeHandler()] });
    h.fake.failNext('discovery.operationState', 'Io');
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('Io');
  });

  it('returns IndexLocked for a stale index.lock when the index may change', async () => {
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({ type: 'stage', touches: ['index'] }),
        probeHandler({ type: 'tag.create', touches: ['refs'] }),
      ],
    });
    h.fake.fs.seed({ [`${fakeGitDir}/index.lock`]: '' });
    const r = await h.executor.run(h.session, { type: 'stage', params: {} });
    expect(r.ok ? undefined : r.error).toMatchObject({ code: 'IndexLocked', retryable: true });
    const refsOnly = await h.executor.run(h.session, {
      type: 'tag.create',
      params: {},
    });
    expect(refsOnly.ok).toBe(true);
  });

  it('forwards precondition warnings in the result and op.finished', async () => {
    const warning = { code: 'commit.published', message: { key: 'w', fallback: 'published' } };
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({ undoable: false, preconditions: () => Promise.resolve(ok([warning])) }),
      ],
    });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? r.value.warnings : undefined).toEqual([warning]);
    expect(h.events.at(-1)?.[1]).toMatchObject({ result: 'ok', warnings: [warning] });
  });
});

describe('CommandExecutor journal and refresh', () => {
  it('journals before refreshing; a refresh failure still journals and emits refresh.failed', async () => {
    h = await makeHarness();
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    vi.spyOn(h.session.refresh, 'forceRefresh').mockRejectedValue(new Error('disk gone'));
    const r = await h.runner.run({ type: 'branch.create', params: { name: 'feature' } });
    expect(r.ok).toBe(true);
    const loaded = await h.journal.load(h.session);
    expect(loaded.ok ? loaded.value.map((e) => e.type) : undefined).toEqual(['branch.create']);
    const failed = h.session.recorded.events.ofType('refresh.failed');
    expect(failed).toHaveLength(1);
    expect(failed[0]?.error.code).toBe('Io');
  });

  it('passes an AppError rejection of the refresh through as refresh.failed', async () => {
    h = await makeHarness();
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    const appErr = AppError.create({
      code: 'NotARepository',
      message: { key: 'k', fallback: 'gone' },
    });
    vi.spyOn(h.session.refresh, 'recordFingerprint').mockRejectedValue(appErr);
    h.session.events.on('refresh.failed', () => {
      throw new Error('listener defect');
    });
    const r = await h.runner.run({ type: 'branch.create', params: { name: 'feature' } });
    expect(r.ok).toBe(true);
    expect(h.session.recorded.events.ofType('refresh.failed')[0]?.error.code).toBe(
      'NotARepository',
    );
  });

  it('warns when the journal cannot be written, and the command still succeeds', async () => {
    h = await makeHarness();
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    h.store.failNext('appendLine', 'Io');
    const r = await h.runner.run({ type: 'branch.create', params: { name: 'feature' } });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const result = r.value as { warnings: readonly { code: string }[]; journalEntryId?: string };
    expect(result.warnings.map((w) => w.code)).toEqual(['undo.unavailable']);
    expect(result.journalEntryId).toBeUndefined();
    expect(h.fake.refs.has('refs/heads/feature')).toBe(true);
    expect(eventTypes(h)).not.toContain('journal.changed');
  });

  it('warns when the post-command state cannot be read', async () => {
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          execute: () => Promise.resolve(ok('x')),
        }),
      ],
    });
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    const original = h.fake.engine.discovery.head.bind(h.fake.engine.discovery);
    let calls = 0;
    vi.spyOn(h.fake.engine.discovery, 'head').mockImplementation((...a) => {
      calls++;
      // 1: snapshot, 2: post-command state.
      if (calls === 2) {
        return Promise.resolve(
          err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'io' } })),
        );
      }
      return original(...a);
    });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? r.value.warnings.map((w) => w.code) : undefined).toEqual(['undo.unavailable']);
  });

  it('does not snapshot or journal a non-undoable command', async () => {
    h = await makeHarness({ samples: false, handlers: [probeHandler({ undoable: false })] });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok && r.value.journalEntryId).toBe(undefined);
    expect(h.fake.calls).not.toContain('refUpdate.mktree');
    expect(eventTypes(h)).toEqual(['op.started', 'op.finished']);
  });

  it('resolves refsTouched "head" to the checked-out branch, and nothing when detached', async () => {
    h = await makeHarness({ samples: false, handlers: [probeHandler({ refsTouched: 'head' })] });
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    const take = vi.spyOn(h.snapshots, 'take');
    await h.executor.run(h.session, spec());
    expect(take.mock.calls[0]?.[1].refs).toEqual(['refs/heads/main']);
    const head = h.fake.headOid();
    if (head !== undefined) h.fake.head = { kind: 'detached', oid: head };
    await h.executor.run(h.session, spec());
    expect(take.mock.calls[1]?.[1].refs).toEqual([]);
    h.fake.failNext('discovery.head', 'Io');
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('Io');
  });

  it('deduplicates explicit refs and stops when the snapshot fails', async () => {
    const executed = vi.fn();
    const x = unsafeRefName('refs/heads/x');
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          refsTouched: [x, x],
          execute: () => {
            executed();
            return Promise.resolve(ok(1));
          },
        }),
      ],
    });
    const take = vi.spyOn(h.snapshots, 'take');
    h.fake.failNext('refUpdate.mktree', 'Io');
    const r = await h.executor.run(h.session, spec());
    expect(take.mock.calls[0]?.[1].refs).toEqual(['refs/heads/x']);
    expect(r.ok ? undefined : r.error.code).toBe('Io');
    expect(executed).not.toHaveBeenCalled();
  });

  it('returns the execute error without journaling', async () => {
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          execute: () =>
            Promise.resolve(
              err(
                AppError.create({ code: 'HookRejected', message: { key: 'k', fallback: 'hook' } }),
              ),
            ),
        }),
      ],
    });
    const refresh = vi.spyOn(h.session.refresh, 'forceRefresh');
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('HookRejected');
    expect(await h.journal.load(h.session)).toEqual({ ok: true, value: [] });
    // A failed write may have changed the repository part-way: the touched areas are refreshed.
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(h.events.at(-1)?.[1]).toMatchObject({
      result: 'error',
      error: { code: 'HookRejected' },
    });
  });
});

describe('CommandExecutor events', () => {
  it('forwards output and progress in call order, and drops output after the end', async () => {
    let late: (() => void) | undefined;
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: (ctx) => {
            ctx.output({ stream: 'stdout', text: 'one\n' });
            ctx.output({ stream: 'stderr', text: 'two\n' });
            ctx.progress({ phase: 'hooks', done: 1, total: 2 });
            ctx.output({ stream: 'stdout', text: 'three ✓ \u{1F600}\r\n' });
            late = () => {
              ctx.output({ stream: 'stdout', text: 'late' });
              ctx.progress({ phase: 'late' });
            };
            return Promise.resolve(ok(undefined));
          },
        }),
      ],
    });
    const r = await h.executor.run(h.session, spec(), { opId: 'op-fixed' });
    expect(r.ok && r.value.opId).toBe('op-fixed');
    late?.();
    expect(h.events).toEqual([
      [
        'op.started',
        {
          opId: 'op-fixed',
          repoId: h.session.id,
          type: 'branch.setUpstream',
          description: { key: 'probe', fallback: 'Probe command' },
        },
      ],
      ['op.output', { opId: 'op-fixed', stream: 'stdout', text: 'one\n' }],
      ['op.output', { opId: 'op-fixed', stream: 'stderr', text: 'two\n' }],
      ['op.progress', { opId: 'op-fixed', progress: { phase: 'hooks', done: 1, total: 2 } }],
      ['op.output', { opId: 'op-fixed', stream: 'stdout', text: 'three ✓ \u{1F600}\r\n' }],
      ['op.finished', { opId: 'op-fixed', result: 'ok', warnings: [] }],
    ]);
  });

  it('keeps going when an event listener throws', async () => {
    h = await makeHarness({ samples: false, handlers: [probeHandler({ undoable: false })] });
    h.executor.events.on('op.started', () => {
      throw new Error('listener bug');
    });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok).toBe(true);
    expect(h.session.logger.find('op event listener threw')).toHaveLength(1);
  });

  it('converts a thrown defect into Internal and releases the lock', async () => {
    let throwIt = true;
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: () => {
            if (throwIt) throw new Error('boom');
            return Promise.resolve(ok(2));
          },
        }),
      ],
    });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error.code).toBe('Internal');
    expect(h.events.at(-1)).toEqual(['op.finished', expect.objectContaining({ result: 'error' })]);
    throwIt = false;
    const again = await h.executor.run(h.session, spec());
    expect(again.ok && again.value.value).toBe(2);
    expect(h.executor.active).toEqual([]);
  });
});

describe('CommandExecutor cancellation', () => {
  it('a queued-only command cancelled while queued never executes', async () => {
    const gate = deferred<undefined>();
    const executed: string[] = [];
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: async (_ctx, p) => {
            const n = (p as { n?: number }).n;
            executed.push(String(n));
            if (n === 1) await gate.promise;
            return ok(n);
          },
        }),
      ],
    });
    const first = h.executor.run(h.session, spec({ n: 1 }), { opId: 'first' });
    const second = h.executor.run(h.session, spec({ n: 2 }), { opId: 'second' });
    await vi.waitFor(() => {
      expect(executed).toEqual(['1']);
    });
    expect([...h.executor.active].sort()).toEqual(['first', 'second']);
    h.executor.cancel('second');
    // A running queued-only command ignores cancellation.
    h.executor.cancel('first');
    h.executor.cancel('unknown');
    gate.resolve(undefined);
    const [a, b] = await Promise.all([first, second]);
    expect(a.ok && a.value.value).toBe(1);
    expect(b.ok ? undefined : b.error.code).toBe('Cancelled');
    expect(executed).toEqual(['1']);
    const finished = h.events
      .filter(([k]) => k === 'op.finished')
      .map(([, e]) => e as OpEvents['op.finished']);
    // The cancelled command finishes at once, while the first one is still running.
    expect(finished.map((e) => [e.opId, e.result])).toEqual([
      ['second', 'cancelled'],
      ['first', 'ok'],
    ]);
  });

  it('the caller signal also cancels a queued command; a timeout while queued is Timeout', async () => {
    const gate = deferred<undefined>();
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: async (_ctx, p) => {
            if ((p as { n?: number }).n === 1) await gate.promise;
            return ok(undefined);
          },
        }),
      ],
    });
    const first = h.executor.run(h.session, spec({ n: 1 }));
    const ac = new AbortController();
    const second = h.executor.run(h.session, spec({ n: 2 }), { signal: ac.signal });
    const third = h.executor.run(h.session, spec({ n: 3 }), { timeoutMs: 50 });
    ac.abort();
    await h.clock.advance(60);
    gate.resolve(undefined);
    const [, b, c] = await Promise.all([first, second, third]);
    expect(b.ok ? undefined : b.error.code).toBe('Cancelled');
    expect(c.ok ? undefined : c.error.code).toBe('Timeout');
  });

  it('a cooperative command receives an aborting signal', async () => {
    const started = deferred<undefined>();
    let seen: AbortSignal | undefined;
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          cancellable: 'cooperative',
          execute: async (ctx) => {
            seen = ctx.signal;
            started.resolve(undefined);
            await new Promise<void>((resolve) => {
              ctx.signal.addEventListener('abort', () => {
                resolve();
              });
            });
            return err(AppError.cancelled());
          },
        }),
      ],
    });
    const run = h.executor.run(h.session, spec(), { opId: 'coop' });
    await started.promise;
    expect(seen?.aborted).toBe(false);
    h.executor.cancel('coop');
    const r = await run;
    expect(seen?.aborted).toBe(true);
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
    expect(h.events.at(-1)?.[1]).toMatchObject({ result: 'cancelled' });
    expect(h.fake.refs.has(undoRefName)).toBe(true);
    expect(await h.journal.load(h.session)).toEqual({ ok: true, value: [] });
  });

  it('a cooperative command cancelled after its snapshot does not execute', async () => {
    const executed = vi.fn();
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          cancellable: 'kill',
          preconditions: () => {
            h?.executor.cancel('kill-op');
            return Promise.resolve(ok([]));
          },
          execute: () => {
            executed();
            return Promise.resolve(ok(1));
          },
        }),
      ],
    });
    const r = await h.executor.run(h.session, spec(), { opId: 'kill-op' });
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
    expect(executed).not.toHaveBeenCalled();
  });

  it('passes the caller priority to the lock', async () => {
    h = await makeHarness({ samples: false, handlers: [probeHandler({ undoable: false })] });
    const write = vi.spyOn(h.session.lock, 'write');
    const r = await h.executor.run(h.session, spec(), { priority: 'interactive' });
    expect(r.ok).toBe(true);
    expect(write.mock.calls[0]?.[1]).toMatchObject({ priority: 'interactive', touches: ['refs'] });
  });

  it('a queued-only command sees a signal that never aborts', async () => {
    let seen: AbortSignal | undefined;
    const ac = new AbortController();
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: (ctx) => {
            seen = ctx.signal;
            ac.abort();
            return Promise.resolve(ok(1));
          },
        }),
      ],
    });
    const r = await h.executor.run(h.session, spec(), { signal: ac.signal });
    expect(r.ok).toBe(true);
    expect(seen?.aborted).toBe(false);
  });
});

describe('CommandExecutor engine', () => {
  it('answers Unsupported for write ports the engine lacks', async () => {
    h = await makeHarness({
      samples: false,
      handlers: [
        probeHandler({
          undoable: false,
          execute: (ctx) => ctx.engine.tag.delete(ctx.session.info, unsafeRefName('refs/tags/v1')),
        }),
      ],
    });
    const r = await h.executor.run(h.session, spec());
    expect(r.ok ? undefined : r.error).toMatchObject({
      code: 'Unsupported',
      details: { port: 'tag', method: 'delete' },
    });
  });
});
