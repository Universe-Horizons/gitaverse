import { describe, expect, it } from 'vitest';

import { AppError, deferred, err, ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { FakeAskpass, fakeOperation } from '../__fixtures__/world.js';
import { CredentialRequestFlow } from '../credential-flow.js';
import type { NetworkOptions, ProgressEvent } from '../ports.js';

import { NetworkGate, runNetwork, withNetworkOptions, type NetworkRuntime } from './network.js';

function runtime(o: Partial<NetworkRuntime> = {}): NetworkRuntime & { logger: RecordingLogger } {
  return { gate: new NetworkGate(), logger: new RecordingLogger(), ...o } as NetworkRuntime & {
    logger: RecordingLogger;
  };
}

const msg: ProgressEvent = { kind: 'message', source: 'local', text: 'hi' };

describe('NetworkGate', () => {
  it('serialises holders of one key in FIFO order and lets other keys run', async () => {
    const gate = new NetworkGate();
    const order: string[] = [];
    const first = deferred<undefined>();
    const a = gate.run('r', undefined, async () => {
      order.push('a start');
      await first.promise;
      order.push('a end');
      return ok('a');
    });
    const b = gate.run('r', undefined, () => {
      order.push('b');
      return Promise.resolve(ok('b'));
    });
    const other = gate.run('s', undefined, () => {
      order.push('other');
      return Promise.resolve(ok('s'));
    });
    expect(await other).toEqual(ok('s'));
    expect(gate.busy('r')).toBe(true);
    first.resolve(undefined);
    expect(await a).toEqual(ok('a'));
    expect(await b).toEqual(ok('b'));
    expect(order).toEqual(['a start', 'other', 'a end', 'b']);
    expect(gate.busy('r')).toBe(false);
  });

  it('a waiter whose signal aborts leaves the queue with Cancelled and never runs', async () => {
    const gate = new NetworkGate();
    const hold = deferred<undefined>();
    const a = gate.run('r', undefined, async () => {
      await hold.promise;
      return ok(1);
    });
    const ac = new AbortController();
    let ran = false;
    const b = gate.run('r', ac.signal, () => {
      ran = true;
      return Promise.resolve(ok(2));
    });
    const c = gate.run('r', undefined, () => Promise.resolve(ok(3)));
    ac.abort();
    const rb = await b;
    expect(rb.ok).toBe(false);
    if (!rb.ok) expect(rb.error.code).toBe('Cancelled');
    hold.resolve(undefined);
    expect(await a).toEqual(ok(1));
    expect(await c).toEqual(ok(3));
    expect(ran).toBe(false);
  });

  it('refuses at once with an already-aborted signal', async () => {
    const gate = new NetworkGate();
    const ac = new AbortController();
    ac.abort();
    const r = await gate.run('r', ac.signal, () => Promise.resolve(ok(1)));
    expect(r.ok).toBe(false);
  });

  it('releases the key when the body throws (a defect)', async () => {
    const gate = new NetworkGate();
    await expect(
      gate.run('r', undefined, () => {
        throw new Error('defect');
      }),
    ).rejects.toThrow('defect');
    expect(await gate.run('r', undefined, () => Promise.resolve(ok('next')))).toEqual(ok('next'));
  });
});

describe('runNetwork / withNetworkOptions', () => {
  it('passes signal, priority, proxy, watchdog and an askpass session, then releases it', async () => {
    const askpass = new FakeAskpass();
    const flow = new CredentialRequestFlow({ clock: new FakeClock() });
    const rt = runtime({
      askpass,
      credentials: flow,
      proxy: () => ({ url: 'http://proxy.test:3128' }),
      stallTimeoutMs: 5000,
    });
    const ac = new AbortController();
    let seen: NetworkOptions | undefined;
    const r = await withNetworkOptions(
      rt,
      { operation: 'fetch', repoId: 'r1', signal: ac.signal, priority: 'background' },
      (o) => {
        seen = o;
        return Promise.resolve(ok(42));
      },
    );
    expect(r).toEqual(ok(42));
    expect(seen).toMatchObject({
      signal: ac.signal,
      priority: 'background',
      proxy: { url: 'http://proxy.test:3128' },
      stallTimeoutMs: 5000,
      askpass: { env: { GIT_ASKPASS: '/fake/askpass' } },
    });
    expect(askpass.released).toBe(1);
  });

  it('runs without askpass when the bridge cannot start (logged)', async () => {
    const askpass = new FakeAskpass();
    askpass.failStart = 'Io';
    const rt = runtime({
      askpass,
      credentials: new CredentialRequestFlow({ clock: new FakeClock() }),
    });
    let seen: NetworkOptions | undefined;
    const r = await withNetworkOptions(rt, { operation: 'fetch' }, (o) => {
      seen = o;
      return Promise.resolve(ok(1));
    });
    expect(r).toEqual(ok(1));
    expect(seen?.askpass).toBeUndefined();
    expect(rt.logger.messages('warn')).toContain('askpass unavailable');
  });

  it('runs without askpass when no credential flow is configured', async () => {
    const askpass = new FakeAskpass();
    const rt = runtime({ askpass });
    await withNetworkOptions(rt, { operation: 'fetch' }, () => Promise.resolve(ok(1)));
    expect(askpass.handlers).toHaveLength(0);
  });

  it('refuses an already-cancelled call without starting anything', async () => {
    const askpass = new FakeAskpass();
    const rt = runtime({
      askpass,
      credentials: new CredentialRequestFlow({ clock: new FakeClock() }),
    });
    const ac = new AbortController();
    ac.abort();
    let started = false;
    const r = await withNetworkOptions(rt, { operation: 'fetch', signal: ac.signal }, () => {
      started = true;
      return Promise.resolve(ok(1));
    });
    expect(r.ok).toBe(false);
    expect(started).toBe(false);
    expect(askpass.handlers).toHaveLength(0);
  });

  it('forgets remembered answers used by an operation that fails with AuthFailed', async () => {
    const clock = new FakeClock();
    const flow = new CredentialRequestFlow({ clock });
    const ids: string[] = [];
    flow.events.on('credential.requested', (e) => ids.push(e.requestId));
    const askpass = new FakeAskpass();
    const rt = runtime({ askpass, credentials: flow });
    const pass = { kind: 'password' as const, prompt: 'Password:', host: 'h.test' };
    // First operation: the user answers and asks to remember.
    await withNetworkOptions(rt, { operation: 'fetch' }, async () => {
      const a = askpass.ask(pass);
      await Promise.resolve();
      flow.respond(ids[0] ?? '', { password: secret('fake-pw'), remember: 'session' });
      await a;
      return ok(1);
    });
    expect(flow.remembered()).toEqual(['host:h.test']);
    // Second operation uses the remembered answer and fails to authenticate.
    const failed = await withNetworkOptions(rt, { operation: 'fetch' }, async () => {
      await askpass.ask(pass);
      return err(AppError.create({ code: 'AuthFailed', message: { key: 'a', fallback: 'a' } }));
    });
    expect(failed.ok).toBe(false);
    expect(flow.remembered()).toEqual([]);
  });

  it('forwards progress events in order and survives a throwing listener', async () => {
    const rt = runtime();
    const seen: ProgressEvent[] = [];
    let calls = 0;
    const r = await runNetwork(
      rt,
      {
        operation: 'fetch',
        onProgress: (e) => {
          calls++;
          if (calls === 1) throw new Error('listener defect');
          seen.push(e);
        },
      },
      () =>
        fakeOperation(async (_signal, emit) => {
          emit(msg);
          emit({ ...msg, text: 'second' });
          return Promise.resolve(ok('done'));
        }),
    );
    expect(r).toEqual(ok('done'));
    expect(seen.map((e) => (e.kind === 'message' ? e.text : ''))).toEqual(['second']);
    expect(rt.logger.messages('error')).toContain('progress listener threw');
  });

  it('returns the operation result without iterating when nobody listens', async () => {
    const rt = runtime();
    const r = await runNetwork(rt, { operation: 'fetch' }, () =>
      fakeOperation(() => Promise.resolve(err(AppError.cancelled()))),
    );
    expect(r.ok).toBe(false);
  });
});
