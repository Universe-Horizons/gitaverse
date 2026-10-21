import { describe, expect, it } from 'vitest';

import { AppError, createLogger, err, ok, type LogRecord } from '@git-averse/kernel';

import {
  DiagnosticsService,
  diagnosticsSchemaVersion,
  serializeBundle,
  type DiagnosticsBundle,
  type DiagnosticsDeps,
  type DiagnosticSession,
} from './diagnostics.js';

const rec = (
  level: LogRecord['level'],
  msg: string,
  fields: Record<string, unknown> = {},
  time?: number,
): LogRecord => ({ level, msg, fields, ...(time === undefined ? {} : { time }) });

const clock = { now: () => 1_700_000_000_000 };

function service(d: Partial<DiagnosticsDeps> = {}): DiagnosticsService {
  return new DiagnosticsService({ clock, ...d });
}

async function bundle(d: Partial<DiagnosticsDeps> = {}, o = {}): Promise<DiagnosticsBundle> {
  const r = await service(d).export(o);
  if (!r.ok) throw new Error(`export failed: ${r.error.code}`);
  return r.value;
}

describe('DiagnosticsService.export', () => {
  it('produces an empty, versioned bundle with no sources', async () => {
    const b = await bundle();
    expect(b).toMatchObject({
      schema: diagnosticsSchemaVersion,
      createdAt: 1_700_000_000_000,
      logs: { available: 0, included: 0, records: [] },
      doctor: [],
      scheduler: null,
      governor: null,
      repositories: [],
      warnings: [],
    });
  });

  it('includes logs oldest first, filtered by level, keeping the newest when capped', async () => {
    const logs = {
      snapshot: () => [
        rec('trace', 't'),
        rec('debug', 'd'),
        rec('info', 'i1', {}, 1),
        rec('warn', 'w'),
        rec('error', 'e'),
      ],
    };
    const all = await bundle({ logs });
    expect(all.logs.records.map((r) => r.msg)).toEqual(['d', 'i1', 'w', 'e']);
    expect(all.logs.available).toBe(5);
    expect(all.logs.records[1]?.time).toBe(1);
    const warn = await bundle({ logs }, { minLevel: 'warn' });
    expect(warn.logs.records.map((r) => r.msg)).toEqual(['w', 'e']);
    const capped = await bundle({ logs }, { maxLogRecords: 2 });
    expect(capped.logs.records.map((r) => r.msg)).toEqual(['w', 'e']);
    expect(capped.logs).toMatchObject({ available: 5, included: 2 });
    const configured = await bundle({ logs, maxLogRecords: 1 });
    expect(configured.logs.records.map((r) => r.msg)).toEqual(['e']);
    expect((await bundle({ logs }, { maxLogRecords: 0 })).logs.records).toEqual([]);
    const none = await bundle({ logs }, { includeLogs: false });
    expect(none.logs).toEqual({ available: 0, included: 0, records: [] });
  });

  it('redacts secrets and home paths in logs, fields, doctor, stats and app info', async () => {
    const home = '/home/ana';
    const leaky = 'ghp_0123456789abcdefghijklmnopqrstuvwxyz';
    const b = await bundle({
      homeDir: home,
      logs: {
        snapshot: () => [
          rec('error', `clone https://ana:p4ssw0rdp4ss@example.com/r.git in ${home}/work failed`, {
            token: leaky,
            path: `${home}/work`,
            err: new Error(`cannot open ${home}/x with ${leaky}`),
          }),
        ],
      },
      doctor: () =>
        Promise.resolve(
          ok([
            {
              id: 'git',
              ok: true,
              details: { executable: `${home}/bin/git`, password: 'pw123456' },
            },
          ]),
        ),
      scheduler: { stats: () => ({ running: 1, note: `${home}/s` }) },
      governor: { stats: { usedBytes: 5, secret: 'zzzzzzzz' } },
      app: { name: 'git-averse', version: '1.0.0' },
    });
    const json = JSON.stringify(b);
    for (const leak of ['p4ssw0rdp4ss', leaky, 'pw123456', 'zzzzzzzz', '/home/ana']) {
      expect(json, leak).not.toContain(leak);
    }
    expect(json).toContain('~/work');
    expect(json).toContain('~/bin/git');
    expect(b.app).toEqual({ name: 'git-averse', version: '1.0.0' });
  });

  it('reads stats given as a property or as a method (with its receiver)', async () => {
    class Sched {
      readonly n = 4;
      stats(): { n: number } {
        return { n: this.n };
      }
    }
    const b = await bundle({ scheduler: new Sched(), governor: { stats: { x: 1 } } });
    expect(b.scheduler).toEqual({ n: 4 });
    expect(b.governor).toEqual({ x: 1 });
  });

  it('summarises sessions without leaking worktree paths under home', async () => {
    const s = {
      id: 'repo-1',
      visibility: 'visible',
      generations: {},
      info: {
        isBare: false,
        isShallow: true,
        objectFormat: 'sha1',
        worktree: '/home/ana/code/x',
        gitDir: '/home/ana/code/x/.git',
      },
      refresh: { stats: { refreshes: 3 } },
      caches: { stats: { bytes: 10 } },
    } as unknown as DiagnosticSession;
    const b = await bundle({ homeDir: '/home/ana', sessions: () => [s] });
    expect(b.repositories).toEqual([
      {
        id: 'repo-1',
        visibility: 'visible',
        bare: false,
        shallow: true,
        objectFormat: 'sha1',
        worktree: '~/code/x',
        gitDir: '~/code/x/.git',
        refresh: { refreshes: 3 },
        caches: { bytes: 10 },
      },
    ]);
  });

  it('reports a failing source as a warning and still exports the rest', async () => {
    const b = await bundle({
      logs: {
        snapshot: () => {
          throw new Error('ring broke');
        },
      },
      doctor: () =>
        Promise.resolve(err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } }))),
      scheduler: {
        get stats(): unknown {
          throw new Error('stats broke');
        },
      },
      governor: { stats: { ok: true } },
      sessions: () => {
        throw new Error('x');
      },
    });
    expect(b.warnings).toEqual([
      'logs: failed',
      'doctor: Io',
      'scheduler: failed',
      'sessions: failed',
    ]);
    expect(b.governor).toEqual({ ok: true });
  });

  it('survives a doctor that throws', async () => {
    const b = await bundle({ doctor: () => Promise.reject(new Error('x')) });
    expect(b.warnings).toEqual(['doctor: failed']);
  });

  it('is cancelled when the signal is already aborted', async () => {
    const ac = new AbortController();
    ac.abort();
    const r = await service().export({ signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('is cancelled when the signal aborts while the doctor runs', async () => {
    const ac = new AbortController();
    const r = await service({
      doctor: () => {
        ac.abort();
        return Promise.resolve(ok([]));
      },
    }).export({ signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('propagates a Cancelled answer of the doctor', async () => {
    const r = await service({ doctor: () => Promise.resolve(err(AppError.cancelled())) }).export();
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('copes with huge log fields and unicode/CRLF messages', async () => {
    const big = 'é😀'.repeat(100_000);
    const b = await bundle({
      logs: {
        snapshot: () => [
          rec('info', 'línea\r\nsegunda 😀', { big, arr: new Array(10_000).fill(1) }),
        ],
      },
    });
    const r = b.logs.records[0];
    expect(r?.msg).toBe('línea\r\nsegunda 😀');
    expect(JSON.stringify(r).length).toBeLessThan(10_000);
  });

  it('works end to end with a real logger writing to the ring buffer source', async () => {
    const written: LogRecord[] = [];
    const logger = createLogger([{ write: (r) => written.push(r) }], 'info');
    logger.info('fetch', { url: 'https://u:topsecretpw@h.example/r.git' });
    logger.child({ repoId: 'r1' }).warn('slow');
    const b = await bundle({ logs: { snapshot: () => written } });
    expect(b.logs.records.map((r) => r.msg)).toEqual(['fetch', 'slow']);
    expect(JSON.stringify(b)).not.toContain('topsecretpw');
    expect(b.logs.records[1]?.fields).toEqual({ repoId: 'r1' });
  });
});

describe('serializeBundle', () => {
  const base = async (n: number): Promise<DiagnosticsBundle> =>
    bundle({
      logs: {
        snapshot: () => Array.from({ length: n }, (_, i) => rec('info', `m${i}`.padEnd(200, 'x'))),
      },
    });

  it('pretty-prints within the limit unchanged', async () => {
    const b = await base(3);
    const s = serializeBundle(b);
    expect(s.ok && JSON.parse(s.value)).toEqual(JSON.parse(JSON.stringify(b)));
  });

  it('drops the oldest logs until it fits and keeps counts truthful', async () => {
    const b = await base(500);
    const s = serializeBundle(b, 30_000);
    expect(s.ok).toBe(true);
    if (!s.ok) return;
    expect(new TextEncoder().encode(s.value).byteLength).toBeLessThanOrEqual(30_000);
    const parsed = JSON.parse(s.value) as DiagnosticsBundle;
    expect(parsed.logs.available).toBe(500);
    expect(parsed.logs.included).toBe(parsed.logs.records.length);
    expect(parsed.logs.records.at(-1)?.msg.startsWith('m499')).toBe(true);
    expect(parsed.logs.records.length).toBeLessThan(500);
  });

  it('fails when even the bundle without logs is too large', async () => {
    const b = await base(2);
    const s = serializeBundle(b, 50);
    expect(!s.ok && s.error.code).toBe('InvalidArgument');
  });
});
