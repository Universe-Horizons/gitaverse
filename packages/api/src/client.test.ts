import { afterEach, describe, expect, it } from 'vitest';

import { AppError, ok } from '@git-averse/kernel';
import { FakeClock } from '@git-averse/testing';

import { flush, rig, type Rig, type ToyEvents, type ToyMethods } from './__fixtures__/harness.js';
import { ApiClient } from './client.js';
import type { Envelope, Transport } from './envelope.js';
import { InProcessTransport } from './transports/in-process.js';

const rigs: Rig[] = [];
function make(): Rig {
  const r = rig();
  rigs.push(r);
  return r;
}

afterEach(async () => {
  for (const r of rigs.splice(0)) await r.server.dispose();
});

/** A client whose frames the test answers by hand. */
function manual() {
  const [clientEnd, peer] = InProcessTransport.pair();
  const sent: Envelope[] = [];
  peer.onMessage((f) => sent.push(f));
  const client = new ApiClient<ToyMethods, ToyEvents>(clientEnd, { idPrefix: 'q' });
  return { client, peer, sent, clientEnd };
}

describe('ApiClient', () => {
  it('resolves with the result', async () => {
    const r = make();
    const { client } = r.connect();
    expect(await client.call('test.echo', { value: [1, 'two', { three: 3 }] })).toEqual(
      ok({ value: [1, 'two', { three: 3 }] }),
    );
    expect(client.pendingCount).toBe(0);
  });

  it('resolves with the server error DTO', async () => {
    const r = make();
    const { client } = r.connect();
    const answer = await client.call('test.fail', { code: 'NotFound' });
    expect(answer).toMatchObject({ ok: false, error: { code: 'NotFound', retryable: false } });
  });

  it('generates distinct request ids with the prefix and sends meta only when given', async () => {
    const { client, peer, sent } = manual();
    void client.call('test.echo', { value: 1 });
    void client.call(
      'test.echo',
      { value: 2 },
      {
        timeoutMs: 100,
        priority: 'background',
        correlationId: 'c-9',
      },
    );
    await flush();
    expect(sent).toEqual([
      { kind: 'request', id: 'q1', method: 'test.echo', params: { value: 1 } },
      {
        kind: 'request',
        id: 'q2',
        method: 'test.echo',
        params: { value: 2 },
        meta: { timeoutMs: 100, priority: 'background', correlationId: 'c-9' },
      },
    ]);
    peer.send({ kind: 'response', id: 'q2', result: { value: 2 } });
    peer.send({ kind: 'response', id: 'unknown', result: 0 });
    peer.send({ kind: 'request', id: 'x', method: 'm', params: {} });
    peer.send({ kind: 'cancel', id: 'q1' });
    await flush();
    expect(client.pendingCount).toBe(1);
  });

  it('aborting the signal answers Cancelled at once and sends a cancel envelope', async () => {
    const { client, sent } = manual();
    const controller = new AbortController();
    const pending = client.call('test.wait', { key: 'k' }, { signal: controller.signal });
    controller.abort();
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    await flush();
    expect(sent.map((f) => f.kind)).toEqual(['request', 'cancel']);
  });

  it('keeps the AppError reason of an aborted signal (Timeout)', async () => {
    const { client } = manual();
    const controller = new AbortController();
    const pending = client.call('test.wait', { key: 'k' }, { signal: controller.signal });
    controller.abort(AppError.timeout(10));
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Timeout' } });
  });

  it('enforces timeoutMs on the client when it has a clock (Timeout, cancel sent)', async () => {
    const [clientEnd, peer] = InProcessTransport.pair();
    const sent: Envelope[] = [];
    peer.onMessage((f) => sent.push(f));
    const clock = new FakeClock();
    const client = new ApiClient<ToyMethods, ToyEvents>(clientEnd, { clock });
    const pending = client.call('test.wait', { key: 'k' }, { timeoutMs: 100 });
    await clock.advance(99);
    expect(client.pendingCount).toBe(1);
    await clock.advance(1);
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Timeout' } });
    await flush();
    expect(sent.map((f) => f.kind)).toEqual(['request', 'cancel']);
    expect(sent[0]).toMatchObject({ kind: 'request', meta: { timeoutMs: 100 } });
    expect(clock.pendingTimers).toBe(0);

    // An answered call releases its timer; a caller signal still wins when it aborts first.
    const answered = client.call('test.echo', { value: 1 }, { timeoutMs: 100 });
    await flush();
    peer.send({ kind: 'response', id: 'r2', result: { value: 1 } });
    expect(await answered).toEqual(ok({ value: 1 }));
    expect(clock.pendingTimers).toBe(0);
    const controller = new AbortController();
    const both = client.call(
      'test.wait',
      { key: 'k' },
      { timeoutMs: 100, signal: controller.signal },
    );
    controller.abort();
    expect(await both).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(clock.pendingTimers).toBe(0);
    expect(await client.call('test.echo', { value: 1 }, { timeoutMs: 0 })).toMatchObject({
      ok: false,
      error: { code: 'Timeout' },
    });
    client.dispose();
  });

  it('does not send a request for an already aborted signal', async () => {
    const { client, sent } = manual();
    const answer = await client.call('test.echo', { value: 1 }, { signal: AbortSignal.abort() });
    expect(answer).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    await flush();
    expect(sent).toEqual([]);
  });

  it('cancel(id) answers Cancelled; a late response is ignored; unknown ids are ignored', async () => {
    const { client, peer, sent } = manual();
    const pending = client.call('test.wait', { key: 'k' }, { requestId: 'mine' });
    client.cancel('mine');
    client.cancel('mine');
    client.cancel('never-sent');
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    peer.send({ kind: 'response', id: 'mine', result: { done: true } });
    await flush();
    expect(sent.filter((f) => f.kind === 'cancel')).toEqual([{ kind: 'cancel', id: 'mine' }]);
  });

  it('refuses a request id that is still pending', async () => {
    const { client } = manual();
    void client.call('test.wait', { key: 'a' }, { requestId: 'same' });
    const second = await client.call('test.wait', { key: 'b' }, { requestId: 'same' });
    expect(second).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
  });

  it('answers InvalidArgument when the transport refuses the frame', async () => {
    const transport: Transport = {
      send: () => {
        throw new Error('DataCloneError: function could not be cloned');
      },
      onMessage: () => ({ release: () => undefined }),
      close: () => undefined,
    };
    const client = new ApiClient<ToyMethods>(transport);
    const answer = await client.call('test.echo', { value: () => 1 });
    expect(answer).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
    expect(client.pendingCount).toBe(0);
  });

  it('ignores a failing cancel send', async () => {
    let calls = 0;
    const transport: Transport = {
      send: (f) => {
        calls++;
        if (f.kind === 'cancel') throw new Error('port closed');
      },
      onMessage: () => ({ release: () => undefined }),
      close: () => undefined,
    };
    const client = new ApiClient<ToyMethods>(transport);
    const pending = client.call('test.wait', { key: 'k' }, { requestId: 'z' });
    client.cancel('z');
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(calls).toBe(2);
  });

  it('delivers events to subscribers until released', async () => {
    const { client, peer } = manual();
    const got: unknown[] = [];
    const sub = client.on('test.ping', (e) => got.push(e));
    peer.send({ kind: 'event', event: 'test.ping', payload: { n: 1 } });
    await flush();
    sub.release();
    peer.send({ kind: 'event', event: 'test.ping', payload: { n: 2 } });
    await flush();
    expect(got).toEqual([{ n: 1 }]);
  });

  it('dispose answers pending calls, closes the transport and is idempotent', async () => {
    const { client, clientEnd } = manual();
    let closed = false;
    clientEnd.onClose?.(() => {
      closed = true;
    });
    const pending = client.call('test.wait', { key: 'k' });
    client.dispose();
    client.dispose();
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(closed).toBe(true);
    expect(await client.call('test.echo', { value: 1 })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });

  it('a peer close answers pending calls with Io and later calls fail fast', async () => {
    const { client, peer } = manual();
    const pending = client.call('test.wait', { key: 'k' });
    peer.close();
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Io' } });
    expect(await client.call('test.echo', { value: 1 })).toMatchObject({
      ok: false,
      error: { code: 'Io' },
    });
  });

  it('works with a transport without onClose', async () => {
    let listener: ((f: Envelope) => void) | undefined;
    const transport: Transport = {
      send: (f) => {
        if (f.kind === 'request')
          listener?.({ kind: 'response', id: f.id, result: { value: 'ok' } });
      },
      onMessage: (fn) => {
        listener = fn;
        return { release: () => undefined };
      },
      close: () => undefined,
    };
    const client = new ApiClient<ToyMethods>(transport);
    expect(await client.call('test.echo', { value: 1 })).toEqual(ok({ value: 'ok' }));
    client.dispose();
  });
});
