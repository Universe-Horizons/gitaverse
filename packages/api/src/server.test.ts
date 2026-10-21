import { afterEach, describe, expect, it } from 'vitest';
import { z } from 'zod';

import { AppError, ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { flush, rig, type Rig } from './__fixtures__/harness.js';
import type { Envelope, Transport } from './envelope.js';
import { defaultApiLimits, defineMethod, type MethodGroup } from './method-group.js';
import { ApiServer, invalidParams, issuePath } from './server.js';
import { InProcessTransport } from './transports/in-process.js';

const rigs: Rig[] = [];
function make(...args: Parameters<typeof rig>): Rig {
  const r = rig(...args);
  rigs.push(r);
  return r;
}

afterEach(async () => {
  for (const r of rigs.splice(0)) await r.server.dispose();
});

function request(method: string, params: unknown, id = '1', meta?: object): Envelope {
  return { kind: 'request', id, method, params, ...(meta === undefined ? {} : { meta }) };
}

describe('ApiServer.dispatch', () => {
  it('answers a valid request with the handler result', async () => {
    const { server } = make();
    const answer = await server.dispatch(request('test.echo', { value: 'héllo 🌍' }));
    expect(answer).toEqual({ kind: 'response', id: '1', result: { value: 'héllo 🌍' } });
  });

  it('maps an unknown method to NotFound', async () => {
    const { server } = make();
    const answer = await server.dispatch(request('nope.nothing', {}));
    expect(answer.kind).toBe('error');
    if (answer.kind !== 'error') return;
    expect(answer.error.code).toBe('NotFound');
    expect(answer.error.message.params).toEqual({ method: 'nope.nothing' });
  });

  it('maps schema validation errors to InvalidArgument with field paths', async () => {
    const { server } = make();
    const answer = await server.dispatch(
      request('test.nested', { a: { b: [{ c: 1 }, { c: 'x' }] }, name: '' }),
    );
    expect(answer.kind).toBe('error');
    if (answer.kind !== 'error') return;
    expect(answer.error.code).toBe('InvalidArgument');
    expect(answer.error.details['fields']).toEqual(['a.b[1].c', 'name']);
    expect(answer.error.message.params?.['fields']).toBe('a.b[1].c, name');
    expect(answer.error.details['method']).toBe('test.nested');
  });

  it('rejects unknown keys of strict parameter schemas', async () => {
    const { server } = make();
    const answer = await server.dispatch(request('test.echo', { value: 1, extra: true }));
    expect(answer.kind === 'error' && answer.error.code).toBe('InvalidArgument');
    if (answer.kind !== 'error') return;
    expect(answer.error.details['fields']).toEqual(['(root)']);
  });

  it('rejects missing parameters', async () => {
    const { server } = make();
    const answer = await server.dispatch(request('test.nested', undefined));
    expect(answer.kind === 'error' && answer.error.code).toBe('InvalidArgument');
  });

  it('refuses non-request envelopes', async () => {
    const { server } = make();
    const answer = await server.dispatch({ kind: 'cancel', id: '7' });
    expect(answer).toMatchObject({ kind: 'error', id: '7', error: { code: 'InvalidArgument' } });
    const event = await server.dispatch({ kind: 'event', event: 'x', payload: 1 });
    expect(event).toMatchObject({ kind: 'error', id: '' });
  });

  it('redacts handler errors and drops their cause', async () => {
    const { server } = make();
    const token = secret('tok-SECRET-123');
    const stderr = `${'x'.repeat(10_000)}\nfatal: auth failed for ${token}\n`;
    const answer = await server.dispatch(request('test.fail', { code: 'GitFailed', stderr }));
    expect(answer.kind).toBe('error');
    if (answer.kind !== 'error') return;
    const text = JSON.stringify(answer.error);
    expect(text).not.toContain('tok-SECRET-123');
    expect(text).not.toContain('internal cause');
    expect('cause' in answer.error).toBe(false);
    const tail = answer.error.details['stderrTail'];
    expect(typeof tail === 'string' && tail.length <= 4096).toBe(true);
    expect(answer.error.details['exitCode']).toBe(1);
  });

  it('converts a thrown defect to Internal without leaking its message', async () => {
    const { server, logger } = make();
    const answer = await server.dispatch(request('test.throw', {}));
    expect(answer).toMatchObject({ kind: 'error', error: { code: 'Internal' } });
    expect(JSON.stringify(answer)).not.toContain('boom');
    expect(logger.find('handler defect')).toHaveLength(1);
    expect(JSON.stringify(logger.records)).not.toContain('hunter2');
  });

  it('converts a thrown AbortedError back to its error', async () => {
    const { server } = make();
    const answer = await server.dispatch(request('test.aborted', {}));
    expect(answer).toMatchObject({ kind: 'error', error: { code: 'Timeout' } });
  });

  it('answers Internal when a result does not match its schema', async () => {
    const { server, logger } = make();
    const answer = await server.dispatch(request('test.badResult', {}));
    expect(answer).toMatchObject({ kind: 'error', error: { code: 'Internal' } });
    expect(logger.find('result does not match its schema')).toHaveLength(1);
  });

  it('answers Internal when a handler resolves with something that is not a Result', async () => {
    const { server } = make();
    const answer = await server.dispatch(request('test.nonResult', {}));
    expect(answer).toMatchObject({ kind: 'error', error: { code: 'Internal' } });
  });

  it('leaves results unchecked by default (a full parse per answer is for tests)', async () => {
    const toy = rig().toy;
    const server = new ApiServer({
      groups: [toy.group],
      logger: new RecordingLogger(),
      clock: new FakeClock(),
      limits: defaultApiLimits,
    });
    const answer = await server.dispatch(request('test.badResult', {}));
    expect(answer).toEqual({ kind: 'response', id: '1', result: { n: 'not a number' } });
    await server.dispose();
  });

  it('strips fields a result schema does not declare when validating', async () => {
    const group: MethodGroup = {
      name: 'strip',
      methods: {
        'x.get': defineMethod({ params: z.object({}), result: z.object({ a: z.number() }) }, () =>
          // An extra field slipped in by a careless mapper.
          Promise.resolve(ok({ a: 1, leaked: 'secret' } as { a: number })),
        ),
      },
    };
    const server = new ApiServer({
      groups: [group],
      logger: new RecordingLogger(),
      clock: new FakeClock(),
      limits: defaultApiLimits,
      validateResults: true,
    });
    expect(await server.dispatch(request('x.get', {}))).toEqual({
      kind: 'response',
      id: '1',
      result: { a: 1 },
    });
    await server.dispose();
  });

  it('aborts the handler on the caller signal and answers Cancelled at once', async () => {
    const { server, toy } = make();
    const controller = new AbortController();
    const answer = server.dispatch(request('test.wait', { key: 'k' }), {
      signal: controller.signal,
    });
    await flush();
    const wait = toy.waits.get('k');
    expect(wait?.ctx.signal.aborted).toBe(false);
    controller.abort();
    expect(await answer).toMatchObject({ kind: 'error', error: { code: 'Cancelled' } });
    expect(wait?.ctx.signal.aborted).toBe(true);
  });

  it('answers Cancelled for an already aborted signal without running the handler', async () => {
    const { server, toy } = make();
    const answer = await server.dispatch(request('test.wait', { key: 'k' }), {
      signal: AbortSignal.abort(),
    });
    expect(answer).toMatchObject({ kind: 'error', error: { code: 'Cancelled' } });
    expect(toy.waits.size).toBe(0);
  });

  it('enforces meta.timeoutMs with the server clock (Timeout, not Cancelled)', async () => {
    const { server, clock } = make();
    const answer = server.dispatch(request('test.wait', { key: 't' }, '1', { timeoutMs: 500 }));
    await flush();
    await clock.advance(499);
    await clock.advance(1);
    expect(await answer).toMatchObject({ kind: 'error', error: { code: 'Timeout' } });
    expect(clock.pendingTimers).toBe(0);
  });

  it('passes correlation id and priority to the handler', async () => {
    const { server } = make();
    const custom = await server.dispatch(
      request('test.ctx', {}, '9', { correlationId: 'corr-1', priority: 'background' }),
    );
    expect(custom).toMatchObject({ result: { correlationId: 'corr-1', priority: 'background' } });
    const fallback = await server.dispatch(request('test.ctx', {}, '10'));
    expect(fallback).toMatchObject({
      result: { correlationId: 'direct:10', priority: 'interactive' },
    });
  });

  it('refuses requests after dispose', async () => {
    const { server } = make();
    await server.dispose();
    const answer = await server.dispatch(request('test.echo', { value: 1 }));
    expect(answer).toMatchObject({ kind: 'error', error: { code: 'Cancelled' } });
  });

  it('answers in-flight direct requests with Cancelled on dispose', async () => {
    const { server } = make();
    const answer = server.dispatch(request('test.wait', { key: 'd' }));
    await flush();
    await server.dispose();
    expect(await answer).toMatchObject({ kind: 'error', error: { code: 'Cancelled' } });
  });
});

describe('ApiServer composition', () => {
  it('throws on a method registered twice', () => {
    const a = rig().toy.group;
    expect(
      () =>
        new ApiServer({
          groups: [
            a,
            {
              name: 'dup',
              methods: {
                'test.echo': defineMethod({ params: z.null(), result: z.null() }, () =>
                  Promise.resolve(ok(null)),
                ),
              },
            },
          ],
          logger: new RecordingLogger(),
          clock: new FakeClock(),
          limits: defaultApiLimits,
        }),
    ).toThrow(/test\.echo/);
  });

  it('throws on an event registered twice', () => {
    const a = rig().toy.group;
    expect(
      () =>
        new ApiServer({
          groups: [a, { name: 'dup', methods: {}, events: { 'test.ping': z.null() } }],
          logger: new RecordingLogger(),
          clock: new FakeClock(),
          limits: defaultApiLimits,
        }),
    ).toThrow(/test\.ping/);
  });

  it('rejects a window limit above the schema bound', () => {
    expect(
      () =>
        new ApiServer({
          groups: [],
          logger: new RecordingLogger(),
          clock: new FakeClock(),
          limits: { ...defaultApiLimits, maxWindowRows: 1001 },
        }),
    ).toThrow(/maxWindowRows/);
  });

  it('lists methods and events and starts/stops groups once', async () => {
    const r = rig();
    expect(r.server.methodNames).toContain('test.echo');
    expect(r.server.eventNames).toEqual(['graph.progress', 'repo.changed', 'test.ping']);
    expect(r.toy.started).toBe(1);
    await r.server.dispose();
    await r.server.dispose();
    expect(r.toy.stopped).toBe(1);
  });
});

describe('issuePath / invalidParams', () => {
  it('formats paths', () => {
    expect(issuePath([])).toBe('(root)');
    expect(issuePath(['a', 0, 'b', 12])).toBe('a[0].b[12]');
    expect(issuePath([3, 'x'])).toBe('[3].x');
  });

  it('caps the number of reported issues', () => {
    const schema = z.array(z.string());
    const parsed = schema.safeParse(Array.from({ length: 50 }, (_, i) => i));
    expect(parsed.success).toBe(false);
    if (parsed.success) return;
    const e = invalidParams('m', parsed.error);
    expect(e.details['fields']).toHaveLength(20);
  });
});

describe('connections', () => {
  it('serves requests over a transport and correlates per connection', async () => {
    const r = make();
    const { client } = r.connect();
    const answer = await client.call('test.ctx', {});
    expect(answer).toEqual(ok({ correlationId: 'c1:r1', priority: 'interactive' }));
  });

  it('aborts the handler when the client sends a cancel envelope', async () => {
    const r = make();
    const { client } = r.connect();
    const pending = client.call('test.wait', { key: 'w' }, { requestId: 'req-w' });
    await flush();
    const wait = r.toy.waits.get('w');
    expect(wait).toBeDefined();
    client.cancel('req-w');
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    await flush();
    expect(wait?.ctx.signal.aborted).toBe(true);
  });

  it('ignores a cancel envelope for an unknown id', async () => {
    const r = make();
    const [clientEnd, serverEnd] = InProcessTransport.pair();
    r.server.attach(serverEnd);
    const frames: Envelope[] = [];
    clientEnd.onMessage((f) => frames.push(f));
    clientEnd.send({ kind: 'cancel', id: 'nope' });
    clientEnd.send(request('test.echo', { value: 1 }, 'a'));
    await flush();
    expect(frames).toEqual([{ kind: 'response', id: 'a', result: { value: 1 } }]);
  });

  it('ignores responses and events sent by a client', async () => {
    const r = make();
    const [clientEnd, serverEnd] = InProcessTransport.pair();
    r.server.attach(serverEnd);
    const frames: Envelope[] = [];
    clientEnd.onMessage((f) => frames.push(f));
    clientEnd.send({ kind: 'response', id: 'x', result: 1 });
    clientEnd.send({ kind: 'event', event: 'test.ping', payload: { n: 1 } });
    await flush();
    expect(frames).toEqual([]);
    expect(r.logger.find('ignored frame from client')).toHaveLength(2);
  });

  it('rejects a duplicate in-flight request id', async () => {
    const r = make();
    const [clientEnd, serverEnd] = InProcessTransport.pair();
    r.server.attach(serverEnd);
    const frames: Envelope[] = [];
    clientEnd.onMessage((f) => frames.push(f));
    clientEnd.send(request('test.wait', { key: 'dup' }, 'same'));
    await flush();
    clientEnd.send(request('test.echo', { value: 2 }, 'same'));
    await flush();
    expect(frames).toMatchObject([
      { kind: 'error', id: 'same', error: { code: 'InvalidArgument' } },
    ]);
    r.toy.waits.get('dup')?.gate.resolve(undefined);
    await flush();
    expect(frames[1]).toEqual({ kind: 'response', id: 'same', result: { done: true } });
  });

  it('aborts in-flight requests when the transport closes', async () => {
    const r = make();
    const { client, clientEnd } = r.connect();
    void client.call('test.wait', { key: 'gone' });
    await flush();
    const wait = r.toy.waits.get('gone');
    clientEnd.close();
    expect(wait?.ctx.signal.aborted).toBe(true);
    expect(r.server.connectionCount).toBe(0);
  });

  it('release() detaches a connection without closing its transport', async () => {
    const r = make();
    const [clientEnd, serverEnd] = InProcessTransport.pair();
    const handle = r.server.attach(serverEnd);
    const frames: Envelope[] = [];
    clientEnd.onMessage((f) => frames.push(f));
    handle.release();
    handle.release();
    clientEnd.send(request('test.echo', { value: 1 }));
    await flush();
    expect(frames).toEqual([]);
    expect(r.server.connectionCount).toBe(0);
    let closed = false;
    clientEnd.onClose?.(() => {
      closed = true;
    });
    expect(closed).toBe(false);
  });

  it('closes a transport attached after dispose', async () => {
    const r = make();
    await r.server.dispose();
    const [clientEnd, serverEnd] = InProcessTransport.pair();
    let closed = false;
    clientEnd.onClose?.(() => {
      closed = true;
    });
    r.server.attach(serverEnd).release();
    expect(closed).toBe(true);
  });

  it('dispose closes transports, answers in-flight calls and releases listeners', async () => {
    const r = make();
    const a = r.connect();
    const b = r.connect();
    const pending = a.client.call('test.wait', { key: 'x' });
    await flush();
    let closedA = false;
    a.clientEnd.onClose?.(() => {
      closedA = true;
    });
    await r.server.dispose();
    expect(closedA).toBe(true);
    expect(r.server.connectionCount).toBe(0);
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Io' } });
    expect(await b.client.call('test.echo', { value: 1 })).toMatchObject({ ok: false });
    expect(r.toy.stopped).toBe(1);
  });

  it('answers Internal when the transport cannot send a response', async () => {
    const r = make();
    const sent: Envelope[] = [];
    let listener: ((f: Envelope) => void) | undefined;
    let fail = true;
    const transport: Transport = {
      send: (f) => {
        if (fail && f.kind === 'response') {
          fail = false;
          throw new Error('DataCloneError');
        }
        sent.push(f);
      },
      onMessage: (fn) => {
        listener = fn;
        return { release: () => undefined };
      },
      close: () => undefined,
    };
    r.server.attach(transport);
    listener?.(request('test.echo', { value: 1 }, 'q'));
    await flush();
    expect(sent).toMatchObject([{ kind: 'error', id: 'q', error: { code: 'Internal' } }]);
    expect(r.logger.find('transport send failed')).toHaveLength(1);
  });

  it('logs when the transport stays unusable', async () => {
    const r = make();
    let listener: ((f: Envelope) => void) | undefined;
    const transport: Transport = {
      send: () => {
        throw new Error('port closed');
      },
      onMessage: (fn) => {
        listener = fn;
        return { release: () => undefined };
      },
      close: () => {
        throw new Error('close failed');
      },
    };
    r.server.attach(transport);
    listener?.(request('test.echo', { value: 1 }, 'q'));
    await flush();
    expect(r.logger.find('transport unusable')).toHaveLength(1);
    await r.server.dispose();
    expect(r.logger.find('transport close failed')).toHaveLength(1);
  });
});

describe('events', () => {
  it('fans unscoped events out to every connection', async () => {
    const r = make();
    const a = r.connect();
    const b = r.connect();
    const got: string[] = [];
    a.client.on('test.ping', (e) => got.push(`a${String(e.n)}`));
    b.client.on('test.ping', (e) => got.push(`b${String(e.n)}`));
    r.server.emit('test.ping', { n: 1 });
    await flush();
    expect(got.sort()).toEqual(['a1', 'b1']);
  });

  it('sends repo-scoped events only to connections watching the repository', async () => {
    const r = make({ changedCoalesceMs: 0, progressThrottleMs: 0 });
    const a = r.connect();
    const b = r.connect();
    const got: string[] = [];
    a.client.on('test.ping', () => got.push('a'));
    b.client.on('test.ping', () => got.push('b'));
    await a.client.call('test.watch', { repoId: 'repo-1', on: true });
    r.server.emit('test.ping', { n: 1 }, { repoId: 'repo-1' });
    r.server.emit('test.ping', { n: 2 }, { repoId: 'repo-2' });
    await flush();
    expect(got).toEqual(['a']);
    await a.client.call('test.watch', { repoId: 'repo-1', on: false });
    r.server.emit('test.ping', { n: 3 }, { repoId: 'repo-1' });
    await flush();
    expect(got).toEqual(['a']);
  });

  it('lets handlers emit through the request context', async () => {
    const r = make();
    const { client } = r.connect();
    const got: number[] = [];
    client.on('test.ping', (e) => got.push(e.n));
    await client.call('test.emit', { event: 'test.ping', payload: { n: 5 } });
    await flush();
    expect(got).toEqual([5]);
  });

  it('drops unknown events and invalid payloads with a log record', async () => {
    const r = make();
    const { client } = r.connect();
    const got: unknown[] = [];
    client.on('test.ping', (e) => got.push(e));
    r.server.emit('test.unknown', {});
    r.server.emit('test.ping', { n: 'one' });
    await flush();
    expect(got).toEqual([]);
    expect(r.logger.find('unknown event dropped')).toHaveLength(1);
    expect(r.logger.find('invalid event payload dropped')).toHaveLength(1);
  });

  it('coalesces repo.changed per repository under the fake clock', async () => {
    const r = make({ changedCoalesceMs: 50 });
    const { client } = r.connect();
    await client.call('test.watch', { repoId: 'r1', on: true });
    await client.call('test.watch', { repoId: 'r2', on: true });
    const got: unknown[] = [];
    client.on('repo.changed', (e) => got.push(e));
    const gens = (n: number) => ({ refs: n, head: n, index: 0 });
    r.server.emit(
      'repo.changed',
      { repoId: 'r1', areas: ['worktree'], generations: gens(1), cause: 'watcher' },
      { repoId: 'r1' },
    );
    r.server.emit(
      'repo.changed',
      { repoId: 'r1', areas: ['refs', 'head'], generations: gens(2), cause: 'command' },
      { repoId: 'r1' },
    );
    r.server.emit(
      'repo.changed',
      { repoId: 'r2', areas: ['index'], generations: gens(7), cause: 'manual' },
      { repoId: 'r2' },
    );
    await flush();
    expect(got).toEqual([]);
    await r.clock.advance(49);
    await flush();
    expect(got).toEqual([]);
    await r.clock.advance(1);
    await flush();
    expect(got).toHaveLength(2);
    expect(got[0]).toEqual({
      repoId: 'r1',
      areas: ['refs', 'head', 'worktree'],
      generations: {
        refs: 2,
        head: 2,
        index: 0,
        worktree: 0,
        stash: 0,
        config: 0,
        opState: 0,
        objects: 0,
      },
      cause: 'command',
    });
    expect(got[1]).toMatchObject({ repoId: 'r2', areas: ['index'] });
    r.server.emit(
      'repo.changed',
      { repoId: 'r1', areas: ['stash'], generations: gens(3), cause: 'watcher' },
      { repoId: 'r1' },
    );
    await r.clock.advance(50);
    await flush();
    expect(got).toHaveLength(3);
  });

  it('throttles graph.progress per handle and flushes completion at once', async () => {
    const r = make({ progressThrottleMs: 100 });
    const { client } = r.connect();
    const got: { handle: string; loaded: number; complete: boolean }[] = [];
    client.on('graph.progress', (e) =>
      got.push(e as { handle: string; loaded: number; complete: boolean }),
    );
    const progress = (handle: string, loaded: number, complete = false) => {
      r.server.emit('graph.progress', { repoId: 'r', handle, loaded, complete });
    };
    progress('g1', 100);
    progress('g1', 200);
    progress('g1', 300);
    progress('g2', 10);
    await flush();
    expect(got.map((e) => `${e.handle}:${String(e.loaded)}`)).toEqual(['g1:100', 'g2:10']);
    await r.clock.advance(100);
    await flush();
    expect(got.map((e) => `${e.handle}:${String(e.loaded)}`)).toEqual([
      'g1:100',
      'g2:10',
      'g1:300',
    ]);
    progress('g1', 400);
    progress('g1', 500, true);
    await flush();
    expect(got.at(-1)).toEqual({ repoId: 'r', handle: 'g1', loaded: 500, complete: true });
    expect(got.some((e) => e.loaded === 400)).toBe(false);
    await r.clock.advance(1000);
    await flush();
    expect(got).toHaveLength(4);
  });

  it('drops events after dispose', async () => {
    const r = make();
    const { client } = r.connect();
    const got: unknown[] = [];
    client.on('test.ping', (e) => got.push(e));
    await r.server.dispose();
    r.server.emit('test.ping', { n: 1 });
    await flush();
    expect(got).toEqual([]);
  });
});

describe('AppError details on the wire', () => {
  it('keeps exit code and redacted, bounded stderr only', async () => {
    const r = make();
    const answer = await r.server.dispatch(
      request('test.fail', {
        code: 'Conflict',
        stderr: 'CONFLICT (content): Merge conflict in a.txt',
      }),
    );
    expect(answer).toMatchObject({
      kind: 'error',
      error: {
        code: 'Conflict',
        retryable: false,
        message: { key: 'test.fail', params: { code: 'Conflict' } },
        details: { exitCode: 1, stderrTail: 'CONFLICT (content): Merge conflict in a.txt' },
      },
    });
    expect(AppError.is(answer.kind === 'error' ? answer.error : null)).toBe(true);
  });
});
