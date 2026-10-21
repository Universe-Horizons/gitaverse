import { describe, expect, it } from 'vitest';

import {
  AppError,
  EventBus,
  deferred,
  err,
  ok,
  type Deferred,
  type Result,
} from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import type { RepositorySession } from '../session/index.js';
import type { RepoLockEvents } from '../session/repo-lock.js';

import { AutoFetchScheduler, type AutoFetchEvents } from './auto-fetch.js';
import type { FetchCallOptions, FetchOutcome, FetchRequest } from './services.js';

const minute = 60_000;

interface FakeSession {
  readonly session: RepositorySession;
  writer: boolean;
  readonly lockEvents: EventBus<RepoLockEvents>;
}

function fakeSession(id = 'repo-1'): FakeSession {
  const lockEvents = new EventBus<RepoLockEvents>();
  const fake: FakeSession = {
    writer: false,
    lockEvents,
    session: undefined as unknown as RepositorySession,
  };
  const session = {
    id,
    lock: {
      get state() {
        return { readers: 0, writer: fake.writer, queued: 0 };
      },
      events: lockEvents,
    },
  };
  // The scheduler reads `id`, `lock.state` and `lock.events` only.
  Object.assign(fake, { session: session as unknown as RepositorySession });
  return fake;
}

interface Call {
  readonly req: FetchRequest;
  readonly o: FetchCallOptions;
  readonly done: Deferred<Result<FetchOutcome>>;
}

function setup(o: { maxBackoffMs?: number } = {}) {
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const calls: Call[] = [];
  /** When true every fetch settles at once with this result. */
  let auto: Result<FetchOutcome> | undefined = ok({ remotes: 'all', updates: [], warnings: [] });
  const fetch = {
    fetch: (_s: RepositorySession, req: FetchRequest = {}, opts: FetchCallOptions = {}) => {
      const done = deferred<Result<FetchOutcome>>();
      calls.push({ req, o: opts, done });
      opts.signal?.addEventListener('abort', () => {
        done.resolve(err(AppError.cancelled()));
      });
      if (auto !== undefined) done.resolve(auto);
      return done.promise;
    },
  };
  const scheduler = new AutoFetchScheduler({
    fetch,
    clock,
    logger,
    ...(o.maxBackoffMs === undefined ? {} : { maxBackoffMs: o.maxBackoffMs }),
  });
  const events: [keyof AutoFetchEvents, unknown][] = [];
  for (const k of ['autoFetch.started', 'autoFetch.finished', 'autoFetch.failed'] as const) {
    scheduler.events.on(k, (e) => events.push([k, e]));
  }
  return {
    clock,
    logger,
    calls,
    scheduler,
    events,
    setAuto(r: Result<FetchOutcome> | undefined) {
      auto = r;
    },
  };
}

const failure = (code: 'Io' | 'AuthFailed' | 'NotARepository' = 'Io') =>
  err(AppError.create({ code, message: { key: 'x', fallback: 'x' } }));

describe('AutoFetchScheduler', () => {
  it('fetches every remote once per interval, in the background and without journaling', async () => {
    const t = setup();
    const s = fakeSession();
    expect(t.scheduler.configure(s.session, { intervalMin: 5 }).ok).toBe(true);
    await t.clock.advance(5 * minute - 1);
    expect(t.calls).toHaveLength(0);
    await t.clock.advance(1);
    expect(t.calls).toHaveLength(1);
    expect(t.calls[0]?.req).toEqual({ remotes: 'all' });
    expect(t.calls[0]?.o).toMatchObject({ record: false, priority: 'background' });
    await t.clock.advance(5 * minute);
    expect(t.calls).toHaveLength(2);
    expect(t.events.map(([k]) => k)).toEqual([
      'autoFetch.started',
      'autoFetch.finished',
      'autoFetch.started',
      'autoFetch.finished',
    ]);
  });

  it('fetches at once with immediate', async () => {
    const t = setup();
    t.scheduler.configure(fakeSession().session, { intervalMin: 10, immediate: true });
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(1);
  });

  it.each([-1, 61, Number.NaN, Number.POSITIVE_INFINITY])('rejects interval %s', (min) => {
    const t = setup();
    const r = t.scheduler.configure(fakeSession().session, { intervalMin: min });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('interval 0 turns auto-fetch off', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 1 });
    expect(t.scheduler.status(s.session)).toBeDefined();
    t.scheduler.configure(s.session, { intervalMin: 0 });
    expect(t.scheduler.status(s.session)).toBeUndefined();
    await t.clock.advance(10 * minute);
    expect(t.calls).toHaveLength(0);
    expect(s.lockEvents.listenerCount('writeEnd')).toBe(0);
  });

  it('reconfiguring restarts the interval from now', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 10 });
    await t.clock.advance(8 * minute);
    t.scheduler.configure(s.session, { intervalMin: 5 });
    await t.clock.advance(4 * minute);
    expect(t.calls).toHaveLength(0);
    await t.clock.advance(minute);
    expect(t.calls).toHaveLength(1);
    expect(t.scheduler.status(s.session)?.intervalMin).toBe(5);
  });

  it('backs off exponentially after failures, capped, and resets after a success', async () => {
    const t = setup({ maxBackoffMs: 8 * minute });
    const s = fakeSession();
    t.setAuto(failure());
    t.scheduler.configure(s.session, { intervalMin: 1 });
    await t.clock.advance(minute); // fails (1)
    expect(t.events.at(-1)).toEqual([
      'autoFetch.failed',
      expect.objectContaining({ retryInMs: 2 * minute }),
    ]);
    await t.clock.advance(2 * minute); // fails (2)
    expect(t.events.at(-1)?.[1]).toMatchObject({ retryInMs: 4 * minute });
    await t.clock.advance(4 * minute); // fails (3) → 8 min
    await t.clock.advance(8 * minute); // fails (4) → capped at 8
    expect(t.events.at(-1)?.[1]).toMatchObject({ retryInMs: 8 * minute });
    expect(t.scheduler.status(s.session)?.failures).toBe(4);
    t.setAuto(ok({ remotes: 'all', updates: [], warnings: [] }));
    await t.clock.advance(8 * minute);
    expect(t.scheduler.status(s.session)?.failures).toBe(0);
    const before = t.calls.length;
    await t.clock.advance(minute);
    expect(t.calls.length).toBe(before + 1);
  });

  it('stops for a repository that is gone (NotARepository)', async () => {
    const t = setup();
    const s = fakeSession();
    t.setAuto(failure('NotARepository'));
    t.scheduler.configure(s.session, { intervalMin: 1 });
    await t.clock.advance(minute);
    expect(t.scheduler.status(s.session)).toBeUndefined();
    expect(t.events.at(-1)?.[1]).toMatchObject({ retryInMs: -1 });
    await t.clock.advance(60 * minute);
    expect(t.calls).toHaveLength(1);
  });

  it('defers a due fetch while a write runs and fetches right after the write', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 1 });
    s.writer = true;
    await t.clock.advance(minute);
    expect(t.calls).toHaveLength(0);
    expect(t.scheduler.status(s.session)?.due).toBe(true);
    s.writer = false;
    s.lockEvents.emit('writeEnd', { touches: ['refs'] });
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(1);
    expect(t.scheduler.status(s.session)?.due).toBe(false);
  });

  it('a write ending with nothing due does not fetch', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 1 });
    s.lockEvents.emit('writeEnd', { touches: ['refs'] });
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(0);
  });

  it('pauses (offline), cancels a running fetch and repeats it after the last pause ends', async () => {
    const t = setup();
    const s = fakeSession();
    t.setAuto(undefined);
    t.scheduler.configure(s.session, { intervalMin: 1 });
    await t.clock.advance(minute);
    expect(t.calls).toHaveLength(1);
    expect(t.scheduler.status(s.session)?.running).toBe(true);
    t.scheduler.pause('offline');
    t.scheduler.pause('user');
    await t.clock.advance(0);
    expect(t.calls[0]?.o.signal?.aborted).toBe(true);
    expect(t.scheduler.pauses).toEqual(['offline', 'user']);
    await t.clock.advance(10 * minute);
    expect(t.calls).toHaveLength(1);
    t.scheduler.resume('offline');
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(1);
    t.scheduler.resume('user');
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(2);
    // A cancellation caused by a pause is not a failure.
    expect(t.events.some(([k]) => k === 'autoFetch.failed')).toBe(false);
  });

  it('a resume that arrives before the cancelled fetch has ended still fetches again', async () => {
    const t = setup();
    const s = fakeSession();
    t.setAuto(undefined);
    t.scheduler.configure(s.session, { intervalMin: 1, immediate: true });
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(1);
    // Pause and resume in the same tick: the cancelled fetch is still running at resume time.
    t.scheduler.pause('offline');
    t.scheduler.resume('offline');
    expect(t.scheduler.status(s.session)?.running).toBe(true);
    await t.clock.advance(0);
    expect(t.calls[0]?.o.signal?.aborted).toBe(true);
    expect(t.calls).toHaveLength(2);
    expect(t.scheduler.status(s.session)?.running).toBe(true);
  });

  it('resume() without a reason ends every pause', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.pause('a');
    t.scheduler.pause('b');
    t.scheduler.configure(s.session, { intervalMin: 1 });
    await t.clock.advance(minute);
    expect(t.calls).toHaveLength(0);
    t.scheduler.resume();
    await t.clock.advance(0);
    expect(t.calls).toHaveLength(1);
    expect(t.scheduler.pauses).toEqual([]);
  });

  it('never runs two fetches of one repository at once', async () => {
    const t = setup();
    const s = fakeSession();
    t.setAuto(undefined);
    t.scheduler.configure(s.session, { intervalMin: 1, immediate: true });
    await t.clock.advance(0);
    t.scheduler.configure(s.session, { intervalMin: 1, immediate: true });
    await t.clock.advance(5 * minute);
    expect(t.calls).toHaveLength(1);
    t.calls[0]?.done.resolve(ok({ remotes: 'all', updates: [], warnings: [] }));
    await t.clock.advance(0);
    await t.clock.advance(minute);
    expect(t.calls).toHaveLength(2);
  });

  it('schedules repositories independently', async () => {
    const t = setup();
    const a = fakeSession('a');
    const b = fakeSession('b');
    t.scheduler.configure(a.session, { intervalMin: 1 });
    t.scheduler.configure(b.session, { intervalMin: 2 });
    await t.clock.advance(2 * minute);
    const started = t.events.filter(([k]) => k === 'autoFetch.started').map(([, e]) => e);
    expect(started.filter((e) => (e as { repoId: string }).repoId === 'a')).toHaveLength(2);
    expect(started.filter((e) => (e as { repoId: string }).repoId === 'b')).toHaveLength(1);
  });

  it('unregister cancels a running fetch and stops scheduling', async () => {
    const t = setup();
    const s = fakeSession();
    t.setAuto(undefined);
    t.scheduler.configure(s.session, { intervalMin: 1, immediate: true });
    await t.clock.advance(0);
    t.scheduler.unregister(s.session);
    t.scheduler.unregister(s.session);
    await t.clock.advance(0);
    expect(t.calls[0]?.o.signal?.aborted).toBe(true);
    await t.clock.advance(10 * minute);
    expect(t.calls).toHaveLength(1);
    expect(t.events.some(([k]) => k === 'autoFetch.failed')).toBe(false);
  });

  it('dispose stops everything and ignores later configuration', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 1 });
    t.scheduler.dispose();
    t.scheduler.dispose();
    expect(t.scheduler.configure(s.session, { intervalMin: 1 }).ok).toBe(true);
    await t.clock.advance(10 * minute);
    expect(t.calls).toHaveLength(0);
    expect(t.scheduler.status(s.session)).toBeUndefined();
  });

  it('treats a throwing fetch as a failure (defect logged)', async () => {
    const clock = new FakeClock();
    const logger = new RecordingLogger();
    const scheduler = new AutoFetchScheduler({
      fetch: {
        fetch: () => {
          throw new Error('defect');
        },
      },
      clock,
      logger,
    });
    const failed: unknown[] = [];
    scheduler.events.on('autoFetch.failed', (e) => failed.push(e));
    const s = fakeSession();
    scheduler.configure(s.session, { intervalMin: 1 });
    await clock.advance(minute);
    expect(logger.messages('error')).toContain('auto-fetch threw');
    expect(failed).toHaveLength(1);
    expect(scheduler.status(s.session)?.failures).toBe(1);
  });

  it('survives a throwing event listener', async () => {
    const t = setup();
    t.scheduler.events.on('autoFetch.started', () => {
      throw new Error('listener');
    });
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 1 });
    await t.clock.advance(2 * minute);
    expect(t.calls).toHaveLength(2);
    expect(t.logger.messages('error')).toContain('auto-fetch listener threw');
  });

  it('reports nextAt and accepts fractional minutes', async () => {
    const t = setup();
    const s = fakeSession();
    t.scheduler.configure(s.session, { intervalMin: 0.5 });
    expect(t.scheduler.status(s.session)?.nextAt).toBe(t.clock.monotonic() + 30_000);
    await t.clock.advance(30_000);
    expect(t.calls).toHaveLength(1);
  });
});
