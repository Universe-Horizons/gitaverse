import { describe, expect, it } from 'vitest';

import {
  ControllableProcessSpawner,
  FakeClock,
  type ControllableProcess,
} from '@git-averse/testing';

import {
  dec,
  enc,
  expectPending,
  fakeInstallation,
  fakeRepo,
  makeExecutor,
  settle,
  unwrap,
  unwrapErr,
} from '../__fixtures__/helpers.js';
import { GitCommandBuilder } from '../command/builder.js';

import { ByteReader } from './byte-reader.js';
import { CatFileBatchPool, type CatFileBatchPoolOptions } from './cat-file-pool.js';

const OID = '0123456789abcdef0123456789abcdef01234567';
const OID2 = 'fedcba9876543210fedcba9876543210fedcba98';
const SHA256 = 'a'.repeat(64);

function setup(o: Partial<Omit<CatFileBatchPoolOptions, 'installation' | 'clock'>> = {}): {
  pool: CatFileBatchPool;
  spawner: ControllableProcessSpawner;
  clock: FakeClock;
} {
  const spawner = new ControllableProcessSpawner({ exitOnKill: true });
  const clock = new FakeClock();
  const { executor } = makeExecutor(spawner, { clock, maxConcurrent: 8 });
  const pool = new CatFileBatchPool(executor, fakeRepo(), {
    max: 2,
    idleMs: 1000,
    inlineMaxBytes: 64,
    installation: fakeInstallation(),
    clock,
    ...o,
  });
  return { pool, spawner, clock };
}

/** Waits until `proc` received `n` complete stdin lines and returns them. */
async function lines(proc: ControllableProcess, n: number): Promise<string[]> {
  for (let i = 0; i < 200; i++) {
    const all = dec(proc.stdin).split('\n');
    all.pop();
    if (all.length >= n) return all;
    await settle(1);
  }
  throw new Error(`process got ${dec(proc.stdin)}`);
}

describe('CatFileBatchPool', () => {
  it('spawns cat-file --batch-command with an open stdin and answers info', async () => {
    const { pool, spawner } = setup();
    const p = pool.info('HEAD');
    const proc = await spawner.next();
    expect(proc.spec.args).toContain('--batch-command');
    expect(proc.spec.args.slice(-2)).toEqual(['cat-file', '--batch-command']);
    expect(proc.spec.stdin).toBeUndefined();
    expect(proc.spec.env['GIT_OPTIONAL_LOCKS']).toBe('0');
    expect(await lines(proc, 1)).toEqual(['info HEAD']);
    proc.emitStdout(`${OID} commit 123\n`);
    expect(unwrap(await p)).toEqual({ oid: OID, type: 'commit', size: 123 });
    expect(pool.stats).toMatchObject({ processes: 1, busy: 0, spawned: 1 });
  });

  it('reads small objects inline, whatever the chunking', async () => {
    const { pool, spawner } = setup();
    const p = pool.read('HEAD:a.txt');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blo`);
    proc.emitStdout('b 11\n');
    expect(await lines(proc, 2)).toEqual(['info HEAD:a.txt', `contents ${OID}`]);
    const body = `${OID} blob 11\nhello\nworld\n`;
    for (const ch of body) proc.emitStdout(ch);
    const r = unwrap(await p);
    expect(dec(r.body)).toBe('hello\nworld');
    expect(r).toMatchObject({ oid: OID, type: 'blob', size: 11, truncated: false });
    // The same process serves the next request.
    const p2 = pool.info(OID2);
    await lines(proc, 3);
    proc.emitStdout(`${OID2} tree 0\n`);
    expect(unwrap(await p2).type).toBe('tree');
    expect(spawner.processes).toHaveLength(1);
  });

  it('handles empty and binary bodies and sha256 ids', async () => {
    const { pool, spawner } = setup();
    const p = pool.read('e');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${SHA256} blob 0\n`);
    await lines(proc, 2);
    proc.emitStdout(`${SHA256} blob 0\n\n`);
    const r = unwrap(await p);
    expect(r.body.length).toBe(0);
    expect(r.oid).toBe(SHA256);
    const p2 = pool.read('bin');
    await lines(proc, 3);
    proc.emitStdout(`${OID} blob 4\n`);
    await lines(proc, 4);
    proc.emitStdout(new Uint8Array([...enc(`${OID} blob 4\n`), 0, 10, 255, 13, 10]));
    expect([...unwrap(await p2).body]).toEqual([0, 10, 255, 13]);
  });

  it('maps missing and ambiguous objects without evicting the process', async () => {
    const { pool, spawner } = setup();
    const p = pool.info('nope');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout('nope missing\n');
    expect(unwrapErr(await p).code).toBe('NotFound');
    const p2 = pool.read('abc');
    await lines(proc, 2);
    proc.emitStdout('abc ambiguous\n');
    expect(unwrapErr(await p2).code).toBe('UnknownRevision');
    expect(pool.stats).toMatchObject({ processes: 1, evicted: 0 });
  });

  it('evicts a process that answers garbage', async () => {
    const { pool, spawner } = setup();
    const p = pool.info('x');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout('what is this\n');
    expect(unwrapErr(await p).code).toBe('ParseError');
    expect(await proc.killed).toBe('tree');
    expect(pool.stats).toMatchObject({ processes: 0, evicted: 1 });
    const p2 = pool.read('y');
    const proc2 = await spawner.next();
    await lines(proc2, 1);
    proc2.emitStdout(`${OID} blob 3\n`);
    await lines(proc2, 2);
    proc2.emitStdout(`${OID2} blob 3\nabc\n`);
    expect(unwrapErr(await p2).code).toBe('ParseError');
    const p3 = pool.read('z');
    const proc3 = await spawner.next();
    await lines(proc3, 1);
    proc3.emitStdout(`${OID} blob 3\n`);
    await lines(proc3, 2);
    proc3.emitStdout(`${OID} blob 3\nabcX`);
    expect(unwrapErr(await p3).code).toBe('ParseError');
  });

  it('refuses invalid specs without spawning', async () => {
    const { pool, spawner } = setup();
    for (const bad of ['', 'a\nb', 'a\rb', 'a\0b']) {
      expect(unwrapErr(await pool.info(bad)).code).toBe('InvalidArgument');
    }
    expect(spawner.processes).toHaveLength(0);
  });

  it('avoids head-of-line blocking: a slow request does not delay the next one', async () => {
    const { pool, spawner } = setup({ max: 2 });
    const slow = pool.info('slow');
    const p1 = await spawner.next();
    await lines(p1, 1);
    const fast = pool.info('fast');
    const p2 = await spawner.next();
    expect(await lines(p2, 1)).toEqual(['info fast']);
    p2.emitStdout(`${OID2} blob 1\n`);
    expect(unwrap(await fast).oid).toBe(OID2);
    await expectPending(slow);
    p1.emitStdout(`${OID} blob 2\n`);
    expect(unwrap(await slow).oid).toBe(OID);
  });

  it('queues beyond max (FIFO) and hands freed processes to waiters', async () => {
    const { pool, spawner } = setup({ max: 1 });
    const a = pool.info('a');
    const proc = await spawner.next();
    const b = pool.info('b');
    const c = pool.info('c');
    await settle();
    expect(pool.stats.waiting).toBe(2);
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 1\n`);
    unwrap(await a);
    expect(await lines(proc, 2)).toEqual(['info a', 'info b']);
    proc.emitStdout(`${OID} blob 2\n`);
    unwrap(await b);
    await lines(proc, 3);
    proc.emitStdout(`${OID} blob 3\n`);
    expect(unwrap(await c).size).toBe(3);
    expect(spawner.processes).toHaveLength(1);
  });

  it('a request cancelled while queued leaves the queue', async () => {
    const { pool, spawner } = setup({ max: 1 });
    const a = pool.info('a');
    const proc = await spawner.next();
    const ac = new AbortController();
    const b = pool.info('b', { signal: ac.signal });
    await settle();
    ac.abort();
    expect(unwrapErr(await b).code).toBe('Cancelled');
    expect(pool.stats.waiting).toBe(0);
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 1\n`);
    unwrap(await a);
    expect(unwrapErr(await pool.info('c', { signal: AbortSignal.abort() })).code).toBe('Cancelled');
    expect(dec(proc.stdin)).toBe('info a\n');
  });

  it('kills and evicts the process when a request is cancelled mid-body', async () => {
    const { pool, spawner } = setup();
    const ac = new AbortController();
    const p = pool.read('big', { signal: ac.signal });
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 50\n`);
    await lines(proc, 2);
    proc.emitStdout(`${OID} blob 50\n0123456789`);
    await settle();
    ac.abort();
    expect(unwrapErr(await p).code).toBe('Cancelled');
    expect(await proc.killed).toBe('tree');
    expect(pool.stats).toMatchObject({ processes: 0, evicted: 1 });
    // A fresh process serves the next request.
    const next = pool.info('x');
    const proc2 = await spawner.next();
    await lines(proc2, 1);
    proc2.emitStdout(`${OID} blob 1\n`);
    unwrap(await next);
  });

  it('a request deadline evicts the process with Timeout', async () => {
    const { pool, spawner, clock } = setup();
    const p = pool.info('slow', { timeoutMs: 100 });
    const proc = await spawner.next();
    await lines(proc, 1);
    await clock.advance(100);
    expect(unwrapErr(await p).code).toBe('Timeout');
    expect(await proc.killed).toBe('tree');
  });

  it('stops idle processes after idleMs (EOF on stdin)', async () => {
    const { pool, spawner, clock } = setup({ idleMs: 500 });
    const p = pool.info('a');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 1\n`);
    unwrap(await p);
    await clock.advance(499);
    expect(proc.stdinClosed).toBe(false);
    await clock.advance(1);
    await settle();
    expect(proc.stdinClosed).toBe(true);
    expect(proc.killMode).toBeUndefined();
    expect(pool.stats.processes).toBe(0);
    proc.exit(0);
    const q = pool.info('b');
    const proc2 = await spawner.next();
    await lines(proc2, 1);
    proc2.emitStdout(`${OID} blob 1\n`);
    unwrap(await q);
  });

  it('reuse cancels the idle timer', async () => {
    const { pool, spawner, clock } = setup({ idleMs: 500 });
    const p = pool.info('a');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 1\n`);
    unwrap(await p);
    await clock.advance(400);
    const q = pool.info('b');
    await lines(proc, 2);
    await clock.advance(400);
    expect(proc.stdinClosed).toBe(false);
    proc.emitStdout(`${OID} blob 1\n`);
    unwrap(await q);
  });

  it('routes objects above inlineMaxBytes to a streaming cat-file with a byte cap', async () => {
    const { pool, spawner } = setup({ inlineMaxBytes: 4 });
    const p = pool.read('HEAD:big.bin', { maxBytes: 6 });
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 10\n`);
    const big = await spawner.next();
    expect(big.spec.args.slice(-4)).toEqual(['cat-file', '--end-of-options', 'blob', OID]);
    expect(big.spec.stdin).toBe('ignore');
    big.emitStdout('0123');
    big.emitStdout('4567');
    const r = unwrap(await p);
    expect(dec(r.body)).toBe('012345');
    expect(r).toMatchObject({ size: 10, truncated: true });
    expect(await big.killed).toBe('tree');
    // The batch process was released before the stream and is reused.
    expect(dec(proc.stdin)).toBe('info HEAD:big.bin\n');
    expect(pool.stats.busy).toBe(0);
  });

  it('streams a big object completely when it fits the cap', async () => {
    const { pool, spawner } = setup({ inlineMaxBytes: 4, maxBodyBytes: 1024 });
    const p = pool.read('x');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 10\n`);
    const big = await spawner.next();
    big.emitStdout('01234');
    big.emitStdout('56789');
    big.exit(0);
    const r = unwrap(await p);
    expect(dec(r.body)).toBe('0123456789');
    expect(r.truncated).toBe(false);
  });

  it('reports a failing or short streaming read', async () => {
    const { pool, spawner } = setup({ inlineMaxBytes: 4 });
    const p = pool.read('x');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 10\n`);
    const big = await spawner.next();
    big.emitStderr(`fatal: Not a valid object name ${OID}\n`);
    big.exit(128);
    expect(unwrapErr(await p).code).toBe('UnknownRevision');
    const p2 = pool.read('y');
    await lines(proc, 2);
    proc.emitStdout(`${OID} blob 10\n`);
    const big2 = await spawner.next();
    big2.emitStdout('012');
    big2.exit(0);
    expect(unwrapErr(await p2).code).toBe('Io');
    const p3 = pool.read('z', { maxBytes: 0 });
    await lines(proc, 3);
    proc.emitStdout(`${OID} blob 10\n`);
    await spawner.next();
    const r = unwrap(await p3);
    expect(r).toMatchObject({ truncated: true });
    expect(r.body.length).toBe(0);
  });

  it('cancelling a streaming read returns Cancelled', async () => {
    const { pool, spawner } = setup({ inlineMaxBytes: 4 });
    const ac = new AbortController();
    const p = pool.read('x', { signal: ac.signal });
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 10\n`);
    const big = await spawner.next();
    big.emitStdout('01');
    await settle();
    ac.abort();
    expect(unwrapErr(await p).code).toBe('Cancelled');
    expect(await big.killed).toBe('tree');
  });

  it('a process that dies is evicted with Io and replaced', async () => {
    const { pool, spawner } = setup();
    const p = pool.info('a');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.exit(1);
    expect(unwrapErr(await p).code).toBe('Io');
    expect(pool.stats.processes).toBe(0);
    const q = pool.info('b');
    const proc2 = await spawner.next();
    await lines(proc2, 1);
    proc2.emitStdout(`${OID} blob 1\n`);
    unwrap(await q);
  });

  it('dispose stops every process, fails waiters and later calls, and is idempotent', async () => {
    const { pool, spawner } = setup({ max: 2 });
    const idle = pool.info('idle');
    const p1 = await spawner.next();
    await lines(p1, 1);
    p1.emitStdout(`${OID} blob 1\n`);
    unwrap(await idle);
    const busy = pool.info('busy');
    await lines(p1, 2);
    const busy2 = pool.info('busy2');
    const p2 = await spawner.next();
    await lines(p2, 1);
    const waiter = pool.info('waiter');
    await settle();
    expect(pool.stats.waiting).toBe(1);
    const disposed = pool.dispose();
    await settle();
    expect(unwrapErr(await waiter).code).toBe('Cancelled');
    expect(p1.killMode).toBe('tree');
    expect(p2.killMode).toBe('tree');
    await disposed;
    expect((await busy).ok).toBe(false);
    expect((await busy2).ok).toBe(false);
    expect(unwrapErr(await pool.read('after')).code).toBe('Cancelled');
    await pool.dispose();
    expect(pool.stats.processes).toBe(0);
  });

  it('dispose closes stdin of idle processes and waits for their exit', async () => {
    const { pool, spawner } = setup();
    const p = pool.info('a');
    const proc = await spawner.next();
    await lines(proc, 1);
    proc.emitStdout(`${OID} blob 1\n`);
    unwrap(await p);
    let done = false;
    const d = pool.dispose().then(() => {
      done = true;
    });
    await settle();
    expect(proc.stdinClosed).toBe(true);
    expect(done).toBe(false);
    proc.exit(0);
    await d;
    expect(done).toBe(true);
  });

  it('dispose() drops a process still queued in the scheduler without ever spawning it', async () => {
    const spawner = new ControllableProcessSpawner({ exitOnKill: true });
    const clock = new FakeClock();
    const { executor, scheduler } = makeExecutor(spawner, {
      clock,
      maxConcurrent: 1,
      reservedInteractive: 0,
    });
    const blocker = executor.run(
      GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub('status').readOnly().build(),
    );
    const first = await spawner.next();
    const pool = new CatFileBatchPool(executor, fakeRepo(), {
      max: 1,
      idleMs: 1000,
      inlineMaxBytes: 64,
      installation: fakeInstallation(),
      clock,
    });
    const req = pool.info('HEAD');
    await settle();
    expect(pool.stats).toMatchObject({ processes: 1, spawned: 1 });
    expect(scheduler.stats.queued).toBe(1);
    await pool.dispose();
    expect(unwrapErr(await req).code).toBe('Cancelled');
    expect(scheduler.stats.queued).toBe(0);
    first.exit(0);
    unwrap(await blocker);
    await settle();
    expect(spawner.processes).toHaveLength(1);
    expect(pool.stats.processes).toBe(0);
  });

  it('validates its options', () => {
    const { executor } = makeExecutor(new ControllableProcessSpawner());
    const base = {
      max: 1,
      idleMs: 1,
      inlineMaxBytes: 0,
      installation: fakeInstallation(),
      clock: new FakeClock(),
    };
    expect(() => new CatFileBatchPool(executor, fakeRepo(), { ...base, max: 0 })).toThrow(
      RangeError,
    );
    expect(() => new CatFileBatchPool(executor, fakeRepo(), { ...base, idleMs: 0 })).toThrow(
      RangeError,
    );
    expect(
      () => new CatFileBatchPool(executor, fakeRepo(), { ...base, inlineMaxBytes: -1 }),
    ).toThrow(RangeError);
  });
});

describe('ByteReader', () => {
  async function* chunks(...parts: string[]): AsyncGenerator<Uint8Array> {
    for (const p of parts) yield enc(p);
  }

  it('reads lines and exact byte counts across chunks', async () => {
    const r = new ByteReader(chunks('ab', 'c\nde', '', 'f\n', 'ghij'));
    expect(dec((await r.readLine()) ?? enc('?'))).toBe('abc');
    expect(dec((await r.readExact(2)) ?? enc('?'))).toBe('de');
    expect(dec((await r.readLine()) ?? enc('?'))).toBe('f');
    expect(dec((await r.readExact(3)) ?? enc('?'))).toBe('ghi');
    expect(r.buffered).toBe(1);
    expect(await r.readExact(2)).toBeUndefined();
    expect(await r.readLine()).toBeUndefined();
  });

  it('gives up on overlong lines and can be closed', async () => {
    const r = new ByteReader(chunks('x'.repeat(10), 'y'.repeat(10)));
    expect(await r.readLine(5)).toBeUndefined();
    const r2 = new ByteReader(chunks('a\n'));
    await r2.close();
    expect(await r2.readLine()).toBeUndefined();
  });
});
