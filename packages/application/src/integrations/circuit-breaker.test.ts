import { describe, expect, it } from 'vitest';

import { AppError, err, ok, type Result } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { FakeHostingWorld, fakeConnection } from './__fixtures__/fake-hosting.js';
import { codeOf } from './__fixtures__/fakes.js';
import {
  CircuitBreaker,
  isCircuitOpen,
  isTransientFailure,
  withCircuitBreaker,
  type CircuitEvents,
} from './circuit-breaker.js';

const io = (retryable = true, details: Record<string, unknown> = {}) =>
  AppError.create({ code: 'Io', message: { key: 'k', fallback: 'down' }, retryable, details });
const code = (c: 'AuthFailed' | 'NotFound' | 'Cancelled' | 'Timeout') =>
  AppError.create({ code: c, message: { key: 'k', fallback: c } });

function setup(o: ConstructorParameters<typeof CircuitBreaker>[2] = {}) {
  const clock = new FakeClock();
  const b = new CircuitBreaker('fake:host', clock, {
    failureThreshold: 3,
    resetTimeoutMs: 1000,
    ...o,
  });
  const events: string[] = [];
  for (const k of ['circuit.opened', 'circuit.halfOpened', 'circuit.closed'] as const) {
    b.events.on(k, (e: CircuitEvents[typeof k]) =>
      events.push(`${k}:${'reason' in e ? e.reason : ''}`),
    );
  }
  let calls = 0;
  const call = (r: Result<number>) =>
    b.run(() => {
      calls++;
      return Promise.resolve(r);
    });
  return { clock, b, events, call, calls: () => calls };
}

describe('CircuitBreaker', () => {
  it('classifies transient failures', () => {
    expect(isTransientFailure(io())).toBe(true);
    expect(isTransientFailure(io(false))).toBe(false);
    expect(isTransientFailure(io(false, { reason: 'rateLimited' }))).toBe(true);
    expect(isTransientFailure(code('Timeout'))).toBe(true);
    expect(isTransientFailure(code('AuthFailed'))).toBe(false);
  });

  it('opens after the threshold of consecutive transient failures and fails fast', async () => {
    const s = setup();
    for (let i = 0; i < 3; i++) expect(codeOf(await s.call(err(io())))).toBe('Io');
    expect(s.b.state).toBe('open');
    const fast = await s.call(ok(1));
    expect(fast.ok).toBe(false);
    if (!fast.ok) {
      expect(isCircuitOpen(fast.error)).toBe(true);
      expect(fast.error.retryable).toBe(true);
      expect(fast.error.details['retryAfterMs']).toBe(1000);
    }
    expect(s.calls()).toBe(3);
    expect(s.events).toEqual(['circuit.opened:failures']);
  });

  it('a success resets the failure count; non-transient errors do not count', async () => {
    const s = setup();
    await s.call(err(io()));
    await s.call(err(io()));
    await s.call(ok(1));
    expect(s.b.failures).toBe(0);
    await s.call(err(code('AuthFailed')));
    await s.call(err(code('NotFound')));
    await s.call(err(io()));
    await s.call(err(io()));
    expect(s.b.state).toBe('closed');
  });

  it('half-opens after the cool-down: a successful probe closes it', async () => {
    const s = setup();
    for (let i = 0; i < 3; i++) await s.call(err(io()));
    await s.clock.advance(999);
    expect(s.b.state).toBe('open');
    await s.clock.advance(1);
    expect(s.b.state).toBe('halfOpen');
    expect((await s.call(ok(7))).ok).toBe(true);
    expect(s.b.state).toBe('closed');
    expect(s.events).toEqual(['circuit.opened:failures', 'circuit.halfOpened:', 'circuit.closed:']);
  });

  it('a failed probe re-opens with a doubled cool-down (capped)', async () => {
    const s = setup({ maxResetTimeoutMs: 3000 });
    for (let i = 0; i < 3; i++) await s.call(err(io()));
    await s.clock.advance(1000);
    await s.call(err(io()));
    expect(s.b.state).toBe('open');
    await s.clock.advance(1999);
    expect(s.b.state).toBe('open');
    await s.clock.advance(1);
    await s.call(err(io()));
    await s.clock.advance(2999);
    expect(s.b.state).toBe('open');
    await s.clock.advance(1);
    expect(s.b.state).toBe('halfOpen');
    expect(s.events.filter((e) => e === 'circuit.opened:probeFailed')).toHaveLength(2);
  });

  it('only one probe runs at a time; others fail fast', async () => {
    const s = setup();
    for (let i = 0; i < 3; i++) await s.call(err(io()));
    await s.clock.advance(1000);
    let release: (r: Result<number>) => void = () => undefined;
    const probe = s.b.run(() => new Promise<Result<number>>((res) => (release = res)));
    const other = await s.call(ok(2));
    expect(other.ok).toBe(false);
    release(ok(1));
    expect((await probe).ok).toBe(true);
    expect(s.b.state).toBe('closed');
  });

  it('a cancelled probe neither closes nor re-opens for longer', async () => {
    const s = setup();
    for (let i = 0; i < 3; i++) await s.call(err(io()));
    await s.clock.advance(1000);
    await s.call(err(code('Cancelled')));
    expect(s.b.state).toBe('halfOpen');
    expect((await s.call(ok(1))).ok).toBe(true);
    expect(s.b.state).toBe('closed');
  });

  it('cancellation while closed resets nothing and counts nothing', async () => {
    const s = setup();
    await s.call(err(io()));
    await s.call(err(code('Cancelled')));
    expect(s.b.failures).toBe(1);
    expect(s.b.state).toBe('closed');
  });

  it('a rate limit opens at once until retryAfterMs', async () => {
    const s = setup();
    await s.call(err(io(true, { reason: 'rateLimited', retryAfterMs: 5000 })));
    expect(s.b.state).toBe('open');
    await s.clock.advance(4999);
    expect(s.b.state).toBe('open');
    await s.clock.advance(1);
    expect(s.b.state).toBe('halfOpen');
    expect(s.events).toEqual(['circuit.opened:rateLimited']);
  });

  it('a rate limit without retryAfter uses the cool-down', async () => {
    const s = setup();
    await s.call(err(io(true, { reason: 'rateLimited', retryAfterMs: -3 })));
    await s.clock.advance(1000);
    expect(s.b.state).toBe('halfOpen');
  });

  it('a throwing call releases the probe slot and rethrows', async () => {
    const s = setup();
    for (let i = 0; i < 3; i++) await s.call(err(io()));
    await s.clock.advance(1000);
    await expect(s.b.run(() => Promise.reject(new Error('defect')))).rejects.toThrow('defect');
    expect((await s.call(ok(1))).ok).toBe(true);
  });

  it('reset() closes; a throwing listener does not break calls', async () => {
    const s = setup();
    s.b.events.on('circuit.opened', () => {
      throw new Error('listener');
    });
    for (let i = 0; i < 3; i++) await s.call(err(io()));
    expect(s.b.state).toBe('open');
    s.b.reset();
    expect(s.b.state).toBe('closed');
    s.b.reset();
    expect(s.events.filter((e) => e === 'circuit.closed:')).toHaveLength(1);
  });

  it('a custom failure predicate and defaults', async () => {
    const clock = new FakeClock();
    const b = new CircuitBreaker('x', clock, {
      isFailure: (e) => e.code === 'NotFound',
      failureThreshold: 1,
    });
    await b.run(() => Promise.resolve(err(code('NotFound'))));
    expect(b.state).toBe('open');
    const d = new CircuitBreaker('d', clock);
    for (let i = 0; i < 4; i++) await d.run(() => Promise.resolve(err(io())));
    expect(d.state).toBe('closed');
    await d.run(() => Promise.resolve(err(io())));
    expect(d.state).toBe('open');
  });
});

describe('withCircuitBreaker', () => {
  it('guards every network method of a provider and passes id/matches through', async () => {
    const world = new FakeHostingWorld('h.example');
    world.addUser('ann', 'fake-token-x').addRepo('acme', 'app');
    const ctx = {
      http: { request: () => Promise.reject(new Error('unused')) },
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      host: 'h.example',
      token: () => Promise.resolve(ok('fake-token-x' as never)),
    };
    const clock = new FakeClock();
    const breaker = new CircuitBreaker('t', clock, { failureThreshold: 1 });
    const p = withCircuitBreaker(fakeConnection(world, 'fake', ctx), breaker);
    expect(p.id).toBe('fake');
    expect(p.matches('h.example')).toBe(true);
    const repo = { host: 'h.example', owner: 'acme', name: 'app' };
    const calls: (() => Promise<Result<unknown>>)[] = [
      () => p.currentUser(),
      () => p.repos({}),
      () => p.repo(repo),
      () => p.forks.list(repo),
      () => p.forks.create(repo, { owner: 'z' }),
      () => p.createRepo({ name: 'n', private: false }),
      () => p.pullRequests.list(repo, {}),
      () => p.pullRequests.get(repo, 1),
      () =>
        p.pullRequests.create(repo, {
          title: 't',
          body: '',
          head: { branch: 'b' },
          base: 'main',
          draft: false,
          reviewers: [],
          assignees: [],
          labels: [],
        }),
      () => p.pullRequests.merge(repo, 1, { method: 'merge' }),
      () => p.pullRequests.review(repo, 1, { event: 'comment', body: '', comments: [] }),
      () => p.pullRequests.diff(repo, 1),
      () => p.issues.list(repo, {}),
      () => p.issues.get(repo, 1),
      () => p.issues.create(repo, { title: 't', body: '', labels: [], assignees: [] }),
      () => p.issues.update(repo, 1, {}),
      () => p.ciStatus(repo, 'main'),
      () => p.templates(repo),
      () => p.uploadSshKey('k', 'ssh-ed25519 AAAA'),
    ];
    for (const c of calls) {
      world.failNext('*', io());
      expect(codeOf(await c())).toBe('Io');
      // Open now: the next call fails fast without reaching the world.
      const before = world.calls.length;
      const fast = await c();
      expect(fast.ok).toBe(false);
      expect(world.calls.length).toBe(before);
      breaker.reset();
    }
  });
});
