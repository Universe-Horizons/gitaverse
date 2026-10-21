import { MessageChannel, Worker } from 'node:worker_threads';
import type { MessagePort as NodeMessagePort } from 'node:worker_threads';

import { afterEach, describe, expect, expectTypeOf, it } from 'vitest';

import { ok } from '@git-averse/kernel';
import { eventually } from '@git-averse/testing';

import { flush, rig, type Rig, type ToyEvents, type ToyMethods } from '../__fixtures__/harness.js';
import { ApiClient } from '../client.js';
import type { Envelope } from '../envelope.js';

import { InProcessTransport } from './in-process.js';
import { MessagePortTransport, type MessagePortLike } from './message-port.js';

const cleanup: (() => unknown)[] = [];
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});

function make(): Rig {
  const r = rig();
  cleanup.push(() => r.server.dispose());
  return r;
}

describe('InProcessTransport', () => {
  it('delivers frames asynchronously and in order', async () => {
    const [a, b] = InProcessTransport.pair();
    const got: Envelope[] = [];
    b.onMessage((f) => got.push(f));
    a.send({ kind: 'cancel', id: '1' });
    a.send({ kind: 'cancel', id: '2' });
    expect(got).toEqual([]);
    await flush();
    expect(got.map((f) => (f.kind === 'cancel' ? f.id : ''))).toEqual(['1', '2']);
  });

  it('passes frames by reference by default and clones on request', async () => {
    const payload = { bytes: new Uint8Array([1, 2]) };
    const frame: Envelope = { kind: 'event', event: 'e', payload };
    for (const clone of [false, true]) {
      const [a, b] = InProcessTransport.pair({ clone });
      let got: Envelope | undefined;
      b.onMessage((f) => (got = f));
      a.send(frame);
      await flush();
      expect(got).toEqual(frame);
      expect(got === frame).toBe(!clone);
    }
  });

  it('closing one end closes both, fires onClose once and drops later frames', async () => {
    const [a, b] = InProcessTransport.pair();
    const events: string[] = [];
    a.onClose?.(() => events.push('a'));
    const sub = b.onClose?.(() => events.push('b'));
    const got: Envelope[] = [];
    b.onMessage((f) => got.push(f));
    a.send({ kind: 'cancel', id: 'in flight' });
    b.close();
    b.close();
    a.close();
    expect(events.sort()).toEqual(['a', 'b']);
    sub?.release();
    a.send({ kind: 'cancel', id: 'late' });
    await flush();
    expect(got).toEqual([]);
    let late = false;
    a.onClose?.(() => (late = true));
    expect(late).toBe(true);
  });

  it('released listeners and close listeners are not called', async () => {
    const [a, b] = InProcessTransport.pair();
    const got: Envelope[] = [];
    b.onMessage((f) => got.push(f)).release();
    let closed = false;
    b.onClose?.(() => (closed = true)).release();
    a.send({ kind: 'cancel', id: '1' });
    await flush();
    a.close();
    expect(got).toEqual([]);
    expect(closed).toBe(false);
  });
});

describe('MessagePortTransport (Node worker_threads)', () => {
  it('Node MessagePort satisfies MessagePortLike', () => {
    expectTypeOf<NodeMessagePort>().toExtend<MessagePortLike>();
  });

  it('carries requests, responses and typed arrays through a MessageChannel', async () => {
    const r = make();
    const channel = new MessageChannel();
    const serverEnd = new MessagePortTransport(channel.port1);
    const clientEnd = new MessagePortTransport(channel.port2);
    cleanup.push(() => {
      clientEnd.close();
    });
    r.server.attach(serverEnd);
    const client = new ApiClient<ToyMethods, ToyEvents>(clientEnd);
    const value = {
      a: new Uint32Array([1, 0xffffffff]),
      f: new Float64Array([0.5, -0]),
      s: 'ünï 🚀',
    };
    const answer = await client.call('test.echo', { value });
    expect(answer.ok).toBe(true);
    if (!answer.ok) return;
    const echoed = answer.value.value as typeof value;
    expect(echoed.a).toBeInstanceOf(Uint32Array);
    expect([...echoed.a]).toEqual([1, 0xffffffff]);
    expect(echoed.f).toBeInstanceOf(Float64Array);
    expect(Object.is(echoed.f[1], -0)).toBe(true);
    expect(echoed.s).toBe('ünï 🚀');
  });

  it('closing one port closes the peer transport and fails pending calls', async () => {
    const r = make();
    const channel = new MessageChannel();
    const serverEnd = new MessagePortTransport(channel.port1);
    const clientEnd = new MessagePortTransport(channel.port2);
    r.server.attach(serverEnd);
    const client = new ApiClient<ToyMethods, ToyEvents>(clientEnd);
    const pending = client.call('test.wait', { key: 'k' });
    await eventually(() => r.toy.waits.has('k'));
    serverEnd.close();
    expect(await pending).toMatchObject({ ok: false, error: { code: 'Io' } });
    expect(serverEnd.closed).toBe(true);
    expect(clientEnd.closed).toBe(true);
    expect(r.server.connectionCount).toBe(0);
    serverEnd.send({ kind: 'cancel', id: 'dropped' });
  });

  it('drops malformed messages and reports them', async () => {
    const channel = new MessageChannel();
    const invalid: unknown[] = [];
    const t = new MessagePortTransport(channel.port1, { onInvalid: (m) => invalid.push(m) });
    cleanup.push(() => {
      t.close();
    });
    const got: Envelope[] = [];
    t.onMessage((f) => got.push(f));
    channel.port2.postMessage({ kind: 'nope' });
    channel.port2.postMessage('text');
    channel.port2.postMessage({ kind: 'cancel', id: 'ok' });
    // Messages arrive in order: once the valid one is here, the invalid ones were seen.
    await eventually(() => got.length > 0);
    expect(got).toEqual([{ kind: 'cancel', id: 'ok' }]);
    expect(invalid).toEqual([{ kind: 'nope' }, 'text']);
  });

  it('round-trips typed arrays through a real worker thread', async () => {
    const worker = new Worker(
      "const { parentPort } = require('node:worker_threads'); parentPort.on('message', (m) => parentPort.postMessage(m));",
      { eval: true },
    );
    cleanup.push(() => worker.terminate());
    const channel = new MessageChannel();
    // The worker echoes on its parent port; bridge it to a channel end the transport owns.
    worker.on('message', (m: unknown) => {
      channel.port1.postMessage(m);
    });
    channel.port1.on('message', (m: unknown) => {
      worker.postMessage(m);
    });
    const t = new MessagePortTransport(channel.port2);
    cleanup.push(() => {
      t.close();
      channel.port1.close();
    });
    const got: Envelope[] = [];
    t.onMessage((f) => got.push(f));
    const frame: Envelope = {
      kind: 'response',
      id: 'w',
      result: { rows: new Int32Array([-1, 2]), bytes: new Uint8Array([0, 255]) },
    };
    t.send(frame);
    await eventually(() => got.length > 0);
    expect(got[0]).toEqual(frame);
    const result =
      got[0]?.kind === 'response' ? (got[0].result as { rows: Int32Array }) : undefined;
    expect(result?.rows).toBeInstanceOf(Int32Array);
  });
});

/** A fake Electron `MessagePortMain`: `{ data }` events, `start()`, `removeListener`. */
class FakeElectronPort implements MessagePortLike {
  readonly listeners = new Map<string, Set<(v: unknown) => void>>();
  peer: FakeElectronPort | undefined;
  started = false;
  closed = false;

  postMessage(value: unknown): void {
    const peer = this.peer;
    // Structured clone, then the `{ data, ports }` event shape.
    const data = structuredClone(value);
    void Promise.resolve().then(() => {
      if (peer?.started === true && !peer.closed) peer.fire('message', { data, ports: [] });
    });
  }

  on(event: 'message' | 'close', listener: (value: unknown) => void): this {
    let set = this.listeners.get(event);
    if (set === undefined) this.listeners.set(event, (set = new Set()));
    set.add(listener);
    return this;
  }

  removeListener(event: 'message' | 'close', listener: (value: unknown) => void): this {
    this.listeners.get(event)?.delete(listener);
    return this;
  }

  start(): void {
    this.started = true;
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.fire('close', undefined);
    this.peer?.close();
  }

  fire(event: string, value: unknown): void {
    for (const fn of [...(this.listeners.get(event) ?? [])]) fn(value);
  }

  static pair(): [FakeElectronPort, FakeElectronPort] {
    const a = new FakeElectronPort();
    const b = new FakeElectronPort();
    a.peer = b;
    b.peer = a;
    return [a, b];
  }
}

describe('MessagePortTransport (Electron MessagePortMain shape)', () => {
  it('starts the port, unwraps { data } events and serves calls', async () => {
    const r = make();
    const [p1, p2] = FakeElectronPort.pair();
    const serverEnd = new MessagePortTransport(p1, { shape: 'electron' });
    const clientEnd = new MessagePortTransport(p2);
    expect(p1.started && p2.started).toBe(true);
    r.server.attach(serverEnd);
    const client = new ApiClient<ToyMethods, ToyEvents>(clientEnd);
    expect(await client.call('test.echo', { value: new Uint16Array([7]) })).toEqual(
      ok({ value: new Uint16Array([7]) }),
    );
    client.dispose();
    expect(p1.closed && p2.closed).toBe(true);
    expect(p1.listeners.get('message')?.size).toBe(0);
  });

  it('electron shape drops messages without data; node shape takes values as they are', async () => {
    const invalid: unknown[] = [];
    const [p1, p2] = FakeElectronPort.pair();
    const t = new MessagePortTransport(p1, {
      shape: 'electron',
      onInvalid: (m) => invalid.push(m),
    });
    p1.fire('message', { kind: 'cancel', id: 'no-data-wrapper' });
    expect(invalid).toHaveLength(1);
    const [n1] = FakeElectronPort.pair();
    const nodeShaped = new MessagePortTransport(n1, { shape: 'node' });
    const got: Envelope[] = [];
    nodeShaped.onMessage((f) => got.push(f));
    n1.fire('message', { kind: 'cancel', id: 'direct' });
    n1.fire('message', { data: { kind: 'cancel', id: 'wrapped' } });
    expect(got).toEqual([{ kind: 'cancel', id: 'direct' }]);
    t.close();
    nodeShaped.close();
    p2.close();
  });

  it('closing the port from the peer notifies onClose once', () => {
    const [p1, p2] = FakeElectronPort.pair();
    const t = new MessagePortTransport(p1);
    let closes = 0;
    t.onClose(() => closes++);
    const released = t.onClose(() => closes++);
    released.release();
    p2.close();
    t.close();
    expect(closes).toBe(1);
    let late = false;
    t.onClose(() => (late = true));
    expect(late).toBe(true);
  });

  it('works with ports exposing off() instead of removeListener()', () => {
    const removed: string[] = [];
    const port: MessagePortLike = {
      postMessage: () => undefined,
      on: () => undefined,
      off: (event) => removed.push(event),
      close: () => undefined,
    };
    const t = new MessagePortTransport(port);
    t.onMessage(() => undefined).release();
    t.close();
    expect(removed).toEqual(['message', 'close']);
  });
});
