/** `TerminalService` over a fake pty: lifecycle, replay, cwd, limits, errors, disposal. */
import { afterEach, describe, expect, it } from 'vitest';

import { createTestSession, type TestSession } from '@git-averse/application-testing';
import type { RepoPath } from '@git-averse/domain';
import { ok, err, AppError, type Release, type TimerSource } from '@git-averse/kernel';
import { FakeClock, RecordingLogger, scenarioBuilder } from '@git-averse/testing';

import { FakePtyPort } from './__fixtures__/fake-pty.js';
import { TerminalService, type TerminalServiceDeps } from './service.js';
import type { TerminalEventMap, TerminalId } from './types.js';

const sessions: TestSession[] = [];
const services: TerminalService[] = [];
afterEach(async () => {
  for (const s of services.splice(0)) await s.dispose();
  for (const s of sessions.splice(0)) await s.dispose();
});

async function session(path = '/repo'): Promise<TestSession> {
  const s = await createTestSession({
    readModel: scenarioBuilder({ path, id: path })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build(),
  });
  sessions.push(s);
  return s;
}

function setup(over: Partial<TerminalServiceDeps> = {}) {
  const pty = new FakePtyPort();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const svc = new TerminalService({
    pty,
    shell: { executable: '/bin/sh' },
    clock,
    logger,
    ...over,
  });
  services.push(svc);
  const events: { k: keyof TerminalEventMap; e: unknown }[] = [];
  for (const k of [
    'terminal.opened',
    'terminal.data',
    'terminal.cwd',
    'terminal.resized',
    'terminal.exited',
    'terminal.closed',
  ] as const) {
    svc.events.on(k, (e) => events.push({ k, e }));
  }
  return { svc, pty, clock, logger, events };
}

const kinds = (ev: { k: string }[]): string[] => ev.map((x) => x.k);

describe('open', () => {
  it('spawns the shell in the worktree and publishes the opened event', async () => {
    const { svc, pty, events } = setup();
    const s = await session();
    const id = await svc.open(s, { cols: 100, rows: 30, env: { FOO: 'bar' } });
    expect(id.ok).toBe(true);
    if (!id.ok) return;
    expect(pty.spawned[0]).toMatchObject({
      shell: { executable: '/bin/sh' },
      cwd: '/repo',
      env: { FOO: 'bar' },
    });
    const info = svc.get(id.value);
    expect(info).toMatchObject({
      repoId: s.id,
      worktree: '/repo',
      cwd: '/repo',
      state: 'running',
      cols: 100,
      rows: 30,
    });
    expect(kinds(events)).toEqual(['terminal.opened']);
  });

  it('issues distinct ids and lists by filter', async () => {
    const { svc } = setup();
    const a = await session('/a');
    const b = await session('/b');
    const ia = await svc.open(a);
    const ib = await svc.open(b);
    const ia2 = await svc.open(a);
    expect([ia, ib, ia2].every((r) => r.ok)).toBe(true);
    expect(svc.list()).toHaveLength(3);
    expect(svc.list({ repoId: a.id })).toHaveLength(2);
    expect(svc.list({ worktree: '/b/' })).toHaveLength(1);
    expect(svc.list({ repoId: b.id, worktree: '/a' })).toHaveLength(0);
  });

  it('rejects another worktree unless it is listed', async () => {
    const s = await session();
    const none = setup();
    const r = await none.svc.open(s, { worktree: '/elsewhere' });
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(none.pty.spawned).toHaveLength(0);

    const withList = setup({
      listWorktrees: () => Promise.resolve(ok(['/repo', '/repo-wt'] as RepoPath[])),
    });
    const good = await withList.svc.open(s, { worktree: '/repo-wt/' });
    expect(good.ok).toBe(true);
    expect(withList.pty.spawned[0]?.cwd).toBe('/repo-wt');
    const bad = await withList.svc.open(s, { worktree: '/etc' });
    expect(!bad.ok && bad.error.code).toBe('InvalidArgument');
  });

  it('accepts the session worktree spelled with a trailing slash or backslashes', async () => {
    const { svc } = setup();
    const s = await session();
    expect((await svc.open(s, { worktree: '/repo/' })).ok).toBe(true);
  });

  it('rejects relative, NUL and malformed worktree paths', async () => {
    const { svc } = setup();
    const s = await session();
    for (const w of ['repo', '', '/re\0po', '../x']) {
      const r = await svc.open(s, { worktree: w });
      expect(!r.ok && r.error.code, w).toBe('InvalidArgument');
    }
  });

  it('propagates a listWorktrees failure', async () => {
    const failure = AppError.create({ code: 'Io', message: { key: 'x', fallback: 'x' } });
    const { svc } = setup({ listWorktrees: () => Promise.resolve(err(failure)) });
    const r = await svc.open(await session(), { worktree: '/other' });
    expect(!r.ok && r.error).toBe(failure);
  });

  it.each([{ A_B: 'x', '1x': 'y' }, { 'A=B': 'x' }, { '': 'x' }, { OK: 'a\0b' }])(
    'rejects an invalid environment %j',
    async (env) => {
      const { svc, pty } = setup();
      const r = await svc.open(await session(), { env });
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
      expect(pty.spawned).toHaveLength(0);
    },
  );

  it('returns the pty port error and registers nothing', async () => {
    const { svc, pty, events } = setup();
    pty.failWith = err(
      AppError.create({ code: 'Unsupported', message: { key: 'u', fallback: 'u' } }),
    );
    const r = await svc.open(await session());
    expect(!r.ok && r.error.code).toBe('Unsupported');
    expect(svc.list()).toHaveLength(0);
    expect(events).toHaveLength(0);
  });

  it('honours a signal aborted before or during the worktree lookup', async () => {
    const pre = setup();
    const c = new AbortController();
    c.abort();
    const r1 = await pre.svc.open(await session(), { signal: c.signal });
    expect(!r1.ok && r1.error.code).toBe('Cancelled');
    expect(pre.pty.spawned).toHaveLength(0);

    const c2 = new AbortController();
    const during = setup({
      listWorktrees: () => {
        c2.abort();
        return Promise.resolve(ok(['/x'] as RepoPath[]));
      },
    });
    const r2 = await during.svc.open(await session(), { worktree: '/x', signal: c2.signal });
    expect(!r2.ok && r2.error.code).toBe('Cancelled');
    expect(during.pty.spawned).toHaveLength(0);
  });

  it('refuses a bare repository without a worktree', async () => {
    const { svc } = setup();
    const s = await session();
    const bare = { ...s, info: { ...s.info, worktree: null } } as typeof s;
    const r = await svc.open(bare);
    expect(!r.ok && r.error.code).toBe('PreconditionFailed');
  });

  it('enforces the per-worktree and total limits', async () => {
    const { svc } = setup({ maxPerWorktree: 2, maxTotal: 3 });
    const a = await session('/a');
    const b = await session('/b');
    expect((await svc.open(a)).ok).toBe(true);
    expect((await svc.open(a)).ok).toBe(true);
    const third = await svc.open(a);
    expect(!third.ok && third.error.message.key).toBe('terminal.tooManyInWorktree');
    expect((await svc.open(b)).ok).toBe(true);
    const fourth = await svc.open(b);
    expect(!fourth.ok && fourth.error.message.key).toBe('terminal.tooMany');
  });

  it('refuses after dispose', async () => {
    const { svc } = setup();
    await svc.dispose();
    const r = await svc.open(await session());
    expect(!r.ok && r.error.code).toBe('PreconditionFailed');
  });

  it('uses the injected id source', async () => {
    const { svc } = setup({ newId: () => 'custom' });
    const r = await svc.open(await session());
    expect(r.ok && r.value).toBe('custom');
  });

  it('refuses a duplicate id from the id source and kills the new process', async () => {
    const { svc, pty } = setup({ newId: () => 'same' });
    const s = await session();
    expect((await svc.open(s)).ok).toBe(true);
    const dup = await svc.open(s);
    expect(!dup.ok && dup.error.code).toBe('Internal');
    expect(pty.last.kills).toEqual(['SIGKILL']);
    expect(svc.list()).toHaveLength(1);
    expect(pty.spawned[0]?.pty.hasEnded).toBe(false);
  });
});

async function opened(over: Partial<TerminalServiceDeps> = {}, path = '/repo') {
  const ctx = setup(over);
  const s = await session(path);
  const r = await ctx.svc.open(s);
  if (!r.ok) throw new Error('open failed');
  return { ...ctx, s, id: r.value };
}

describe('output, replay and cwd', () => {
  it('buffers output for late subscribers and continues without a gap', async () => {
    const { svc, pty, id } = await opened();
    pty.last.emit('hello ');
    pty.last.emit('world');
    const got: [string, number][] = [];
    const a = svc.attach(id, (c, o) => got.push([c, o]));
    expect(a.ok && a.value.replay).toBe('hello world');
    expect(a.ok && a.value.offset).toBe(11);
    expect(a.ok && a.value.truncated).toBe(false);
    pty.last.emit('!');
    expect(got).toEqual([['!', 11]]);
    if (a.ok) a.value.release();
    pty.last.emit('?');
    expect(got).toHaveLength(1);
  });

  it('truncates the replay at the cap and says so', async () => {
    const { svc, pty, id } = await opened({ bufferChars: 8 });
    pty.last.emit('0123456789');
    const a = svc.attach(id, () => undefined);
    expect(a.ok && a.value.replay).toBe('23456789');
    expect(a.ok && a.value.truncated).toBe(true);
    expect(svc.get(id)?.bufferedChars).toBe(8);
  });

  it('emits data events with running offsets', async () => {
    const { pty, events } = await opened();
    pty.last.emit('ab');
    pty.last.emit('cd');
    const data = events.filter((e) => e.k === 'terminal.data').map((e) => e.e);
    expect(data).toMatchObject([
      { data: 'ab', offset: 0 },
      { data: 'cd', offset: 2 },
    ]);
  });

  it('keeps unicode and CRLF intact', async () => {
    const { svc, pty, id } = await opened();
    pty.last.emit('héllo 😀\r\n');
    const a = svc.attach(id, () => undefined);
    expect(a.ok && a.value.replay).toBe('héllo 😀\r\n');
  });

  it('tracks the working directory from OSC 7 and reports changes once', async () => {
    const { svc, pty, id, events } = await opened();
    pty.last.emit('\x1b]7;file://h/repo/src\x07$ ');
    pty.last.emit('\x1b]7;file://h/repo/src\x07');
    expect(svc.get(id)?.cwd).toBe('/repo/src');
    expect(events.filter((e) => e.k === 'terminal.cwd')).toHaveLength(1);
    expect(svc.get(id)?.worktree).toBe('/repo');
  });

  it('a throwing listener does not break others or the pty callback', async () => {
    const { svc, pty, id, logger } = await opened();
    const seen: string[] = [];
    svc.attach(id, () => {
      throw new Error('boom');
    });
    svc.attach(id, (c) => seen.push(c));
    svc.events.on('terminal.data', () => {
      throw new Error('boom2');
    });
    expect(() => {
      pty.last.emit('x');
    }).not.toThrow();
    expect(seen).toEqual(['x']);
    expect(logger.records.length).toBeGreaterThan(0);
    pty.last.emit('y');
    expect(svc.get(id)?.cwd).toBe('/repo');
  });

  it('never logs terminal output', async () => {
    const { pty, logger } = await opened();
    pty.last.emit('SECRET-TOKEN-123\x1b]7;file://h/x\x07');
    expect(JSON.stringify(logger.records)).not.toContain('SECRET-TOKEN-123');
  });

  it('attach to an unknown terminal is NotFound', async () => {
    const { svc } = setup();
    const a = svc.attach('nope' as TerminalId, () => undefined);
    expect(!a.ok && a.error.code).toBe('NotFound');
  });
});

describe('write and resize', () => {
  it('forwards input verbatim', async () => {
    const { svc, pty, id } = await opened();
    expect(svc.write(id, 'ls -la\r').ok).toBe(true);
    expect(svc.write(id, '\x03').ok).toBe(true);
    expect(pty.last.written).toEqual(['ls -la\r', '\x03']);
  });

  it('rejects oversized input and unknown ids', async () => {
    const { svc, pty, id } = await opened({ maxWriteChars: 4 });
    const big = svc.write(id, 'abcde');
    expect(!big.ok && big.error.code).toBe('InvalidArgument');
    expect(pty.last.written).toEqual([]);
    expect(svc.write(id, 'abcd').ok).toBe(true);
    const unknown = svc.write('x' as TerminalId, 'a');
    expect(!unknown.ok && unknown.error.code).toBe('NotFound');
  });

  it('resizes, publishes and validates', async () => {
    const { svc, pty, id, events } = await opened();
    expect(svc.resize(id, 120, 40).ok).toBe(true);
    expect(svc.get(id)).toMatchObject({ cols: 120, rows: 40 });
    expect(pty.last.cols).toBe(120);
    expect(events.at(-1)).toMatchObject({ k: 'terminal.resized', e: { cols: 120, rows: 40 } });
    for (const [c, r] of [
      [0, 10],
      [10, 0],
      [1.5, 2],
      [-1, 5],
      [Number.NaN, 5],
    ] as const) {
      const bad = svc.resize(id, c, r);
      expect(!bad.ok && bad.error.code, `${String(c)}x${String(r)}`).toBe('InvalidArgument');
    }
    const tooBig = svc.resize(id, 5000, 5);
    expect(!tooBig.ok && tooBig.error.code).toBe('InvalidArgument');
    expect(svc.get(id)).toMatchObject({ cols: 120, rows: 40 });
    const unknown = svc.resize('x' as TerminalId, 1, 1);
    expect(!unknown.ok && unknown.error.code).toBe('NotFound');
  });
});

describe('exit and close', () => {
  it('marks an exited terminal, keeps its output and refuses input', async () => {
    const { svc, pty, id, events } = await opened();
    pty.last.emit('bye');
    pty.last.end({ exitCode: 3 });
    expect(svc.get(id)).toMatchObject({ state: 'exited', exit: { exitCode: 3 } });
    expect(events.at(-1)).toMatchObject({ k: 'terminal.exited', e: { exit: { exitCode: 3 } } });
    const w = svc.write(id, 'x');
    expect(!w.ok && w.error.code).toBe('PreconditionFailed');
    const r = svc.resize(id, 5, 5);
    expect(!r.ok && r.error.code).toBe('PreconditionFailed');
    const a = svc.attach(id, () => undefined);
    expect(a.ok && a.value.replay).toBe('bye');
  });

  it('close ends the process, forgets the terminal and publishes closed once', async () => {
    const { svc, pty, id, events } = await opened();
    const r = await svc.close(id);
    expect(r.ok).toBe(true);
    expect(pty.last.kills).toEqual(['SIGHUP']);
    expect(svc.get(id)).toBeUndefined();
    expect(events.filter((e) => e.k === 'terminal.closed')).toEqual([
      { k: 'terminal.closed', e: { id, reason: 'requested' } },
    ]);
    expect(events.some((e) => e.k === 'terminal.exited')).toBe(false);
    const again = await svc.close(id);
    expect(!again.ok && again.error.code).toBe('NotFound');
  });

  it('close of an already exited terminal does not signal it', async () => {
    const { svc, pty, id } = await opened();
    pty.last.end();
    await svc.close(id);
    expect(pty.last.kills).toEqual([]);
    expect(svc.list()).toHaveLength(0);
  });

  it('escalates to SIGKILL after the grace period', async () => {
    const { svc, pty, id, clock } = await opened({ closeGraceMs: 500 }, '/repo');
    pty.last.endsOnHup = false;
    let done = false;
    const p = svc.close(id).then(() => {
      done = true;
    });
    await clock.advance(499);
    expect(done).toBe(false);
    expect(pty.last.kills).toEqual(['SIGHUP']);
    await clock.advance(1);
    await p;
    expect(pty.last.kills).toEqual(['SIGHUP', 'SIGKILL']);
    expect(svc.list()).toHaveLength(0);
  });

  it('does not wait forever for a backend that ignores SIGKILL', async () => {
    const ctx = await opened({ closeGraceMs: 10 });
    // A pty whose exit never resolves.
    const stuck = {
      pid: 1,
      cols: 80,
      rows: 24,
      exit: new Promise<never>(() => undefined),
      onData: () => ({ release: () => undefined }),
      onExit: () => ({ release: () => undefined }),
      write: () => ok(undefined),
      resize: () => ok(undefined),
      kill: () => undefined,
    };
    const svc = new TerminalService({
      pty: { spawn: () => ok(stuck) },
      shell: { executable: 'sh' },
      clock: ctx.clock,
      closeGraceMs: 10,
    });
    services.push(svc);
    const id = await svc.open(ctx.s);
    if (!id.ok) throw new Error('open');
    const p = svc.close(id.value);
    await ctx.clock.advance(10);
    await expect(p).resolves.toMatchObject({ ok: true });
  });

  it('concurrent closes of a stuck process share one shutdown and both resolve', async () => {
    const { svc, pty, id, clock, events } = await opened({ closeGraceMs: 50 });
    pty.last.endsOnHup = false;
    const a = svc.close(id);
    const b = svc.dispose();
    await clock.advance(50);
    await expect(a).resolves.toMatchObject({ ok: true });
    await b;
    expect(pty.last.kills).toEqual(['SIGHUP', 'SIGKILL']);
    expect(events.filter((e) => e.k === 'terminal.closed')).toHaveLength(1);
  });

  it('concurrent closes both resolve and emit one closed event', async () => {
    const { svc, id, events } = await opened();
    const [a, b] = await Promise.all([svc.close(id), svc.close(id)]);
    expect(a.ok).toBe(true);
    expect(b.ok || b.error.code === 'NotFound').toBe(true);
    expect(events.filter((e) => e.k === 'terminal.closed')).toHaveLength(1);
  });

  it('output arriving while closing is ignored', async () => {
    const { svc, pty, id } = await opened();
    pty.last.endsOnHup = false;
    const p = svc.close(id);
    pty.last.emit('late');
    pty.last.end();
    await p;
    expect(svc.get(id)).toBeUndefined();
  });
});

describe('session and service disposal', () => {
  it('closeSession closes only that repository terminals', async () => {
    const { svc, events } = setup();
    const a = await session('/a');
    const b = await session('/b');
    await svc.open(a);
    await svc.open(a);
    const ib = await svc.open(b);
    await svc.closeSession(a.id);
    expect(svc.list().map((i) => i.id)).toEqual([ib.ok ? ib.value : '']);
    const closed = events.filter((e) => e.k === 'terminal.closed');
    expect(closed).toHaveLength(2);
    expect(closed.every((c) => (c.e as { reason: string }).reason === 'sessionClosed')).toBe(true);
  });

  it('closes terminals when the registry closes the session', async () => {
    const { svc } = setup();
    const s = await session('/reg');
    await svc.open(s);
    const closedPromise = new Promise<void>((resolve) => {
      svc.events.on('terminal.closed', () => {
        resolve();
      });
    });
    const handle = svc.watchRegistry(s.registry);
    await s.registry.close(s.id);
    await closedPromise;
    expect(svc.list()).toHaveLength(0);
    handle.release();
  });

  it('closes terminals when the session is disposed directly', async () => {
    const { svc } = setup();
    const s = await session('/direct');
    await svc.open(s);
    const closed = new Promise<{ reason: string }>((resolve) => {
      svc.events.on('terminal.closed', resolve);
    });
    const handle = svc.watchRegistry(s.registry);
    const live = s.registry.get(s.id);
    expect(live).toBeDefined();
    await live?.dispose();
    expect((await closed).reason).toBe('sessionClosed');
    expect(svc.list()).toHaveLength(0);
    handle.release();
  });

  it('a released registry watch no longer closes terminals', async () => {
    const { svc } = setup();
    const s = await session('/reg2');
    await svc.open(s);
    svc.watchRegistry(s.registry).release();
    await s.registry.close(s.id);
    expect(svc.list()).toHaveLength(1);
  });

  it('dispose closes everything, is idempotent and silences events', async () => {
    const { svc, pty, events } = setup();
    const s = await session();
    await svc.open(s);
    await svc.open(s);
    await svc.dispose();
    await svc.dispose();
    expect(svc.list()).toHaveLength(0);
    expect(pty.spawned.every((x) => x.pty.hasEnded)).toBe(true);
    expect(events.filter((e) => e.k === 'terminal.closed')).toHaveLength(2);
  });
});

describe('timer hygiene', () => {
  it('releases the grace timer when the process ends in time', async () => {
    const timers: Release[] = [];
    const clock: TimerSource = {
      now: () => 0,
      setTimeout: () => {
        const r = { release: () => timers.push(r) };
        return r;
      },
    };
    const { svc, id } = await opened({ clock });
    await svc.close(id);
    expect(timers).toHaveLength(1);
  });
});
