import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';
import type { ChildProcessHandle, ProcessSpec } from '@git-averse/ports';

import { collect, collectText, unwrapOk } from '../__fixtures__/helpers.js';
import { FakeClock } from '../clock/fake-clock.js';
import { bytesEqual, utf8 } from '../internal/bytes.js';

import { argsMatch, describeMatcher, describeSpec, matchesSpec } from './argv-matcher.js';
import { FakeProcessSpawner } from './fake-process-spawner.js';

const spec = (args: readonly string[], extra: Partial<ProcessSpec> = {}): ProcessSpec => ({
  executable: 'git',
  args,
  env: { LANG: 'C' },
  ...extra,
});

async function run(
  h: ChildProcessHandle,
): Promise<{ out: string; err: string; code: number | null; signal: string | null }> {
  const [out, err, exit] = await Promise.all([
    collectText(h.stdout),
    collectText(h.stderr),
    h.exit,
  ]);
  return { out, err, code: exit.code, signal: exit.signal };
}

describe('argv matching', () => {
  it('matches a contiguous run of tokens anywhere in args', () => {
    const args = ['-c', 'core.quotepath=off', 'status', '--porcelain=v2', '-z'];
    expect(argsMatch(['status', '--porcelain=v2'], args)).toBe(true);
    expect(argsMatch(['status', '-z'], args)).toBe(false);
    expect(argsMatch([], args)).toBe(true);
    expect(argsMatch(['-z', 'extra'], args)).toBe(false);
  });

  it('supports regular expressions (stateful global regexes too)', () => {
    const g = /^--format=/g;
    expect(argsMatch(['log', g], ['log', '--format=%H'])).toBe(true);
    expect(argsMatch(['log', g], ['log', '--format=%H'])).toBe(true);
  });

  it('exact matching needs the same length', () => {
    expect(argsMatch(['status'], ['status'], true)).toBe(true);
    expect(argsMatch(['status'], ['status', '-z'], true)).toBe(false);
    expect(argsMatch([], [], true)).toBe(true);
  });

  it('spec matchers constrain executable and cwd', () => {
    const s = spec(['status'], { cwd: '/repo with space' });
    expect(matchesSpec({ args: ['status'], cwd: '/repo with space' }, s)).toBe(true);
    expect(matchesSpec({ cwd: /space$/ }, s)).toBe(true);
    expect(matchesSpec({ executable: 'gpg' }, s)).toBe(false);
    expect(matchesSpec({ cwd: '/elsewhere' }, s)).toBe(false);
    expect(matchesSpec({ cwd: '/x' }, spec(['status']))).toBe(false);
    expect(matchesSpec({ args: ['status'], exact: true }, s)).toBe(true);
    expect(matchesSpec((p) => p.args.length === 1, s)).toBe(true);
  });

  it('describes matchers and specs for failure messages', () => {
    expect(describeMatcher(['a', /b/])).toBe('["a", /b/]');
    expect(describeMatcher(() => true)).toBe('<predicate>');
    expect(describeMatcher({ executable: 'git', cwd: /r/, args: ['x'], exact: true })).toBe(
      '{ executable=git, cwd=/r/, exact args=["x"] }',
    );
    expect(describeMatcher({})).toBe('{ args=[] }');
    expect(describeSpec(spec(['commit', '-m', 'two words']))).toBe('git commit -m "two words"');
  });
});

describe('FakeProcessSpawner', () => {
  it('plays scripted stdout chunks, stderr and exit code', async () => {
    const s = new FakeProcessSpawner();
    s.on(['status'])
      .stdout(['a', utf8('b'), 'c'])
      .stderr('warn')
      .exit(3);
    const h = unwrapOk(s.spawn(spec(['status', '-z'])));
    const chunks: string[] = [];
    const out = (async () => {
      for await (const c of h.stdout) chunks.push(new TextDecoder().decode(c));
    })();
    const [err, exit] = await Promise.all([collectText(h.stderr), h.exit, out]);
    expect(chunks).toEqual(['a', 'b', 'c']);
    expect(err).toBe('warn');
    expect(exit).toEqual({ code: 3, signal: null });
    expect(h.pid).toBeGreaterThan(0);
  });

  it('defaults to empty output and exit 0', async () => {
    const s = new FakeProcessSpawner();
    s.on(['noop']);
    const r = await run(unwrapOk(s.spawn(spec(['noop']))));
    expect(r).toEqual({ out: '', err: '', code: 0, signal: null });
  });

  it('serves the first registered unused response (matcher precedence)', async () => {
    const s = new FakeProcessSpawner();
    s.on(['log']).stdout('first');
    s.on(['log']).stdout('second');
    s.on(['log']).stdout('fallback').persist();
    const outs: string[] = [];
    for (let i = 0; i < 4; i++) outs.push((await run(unwrapOk(s.spawn(spec(['log']))))).out);
    expect(outs).toEqual(['first', 'second', 'fallback', 'fallback']);
    expect(s.calls.map((c) => c.responseIndex)).toEqual([0, 1, 2, 2]);
    s.verifyAllConsumed();
  });

  it('a broad persistent response registered first shadows later specific ones', async () => {
    const s = new FakeProcessSpawner();
    s.on([]).stdout('broad').persist();
    s.on(['status']).stdout('specific');
    expect((await run(unwrapOk(s.spawn(spec(['status']))))).out).toBe('broad');
    expect(() => {
      s.verifyAllConsumed();
    }).toThrow(/response #1 \["status"\] used 0 of 1/);
  });

  it('times(n) serves exactly n spawns', async () => {
    const s = new FakeProcessSpawner();
    s.on(['fetch']).times(2);
    unwrapOk(s.spawn(spec(['fetch'])));
    expect(() => {
      s.verifyAllConsumed();
    }).toThrow(/used 1 of 2/);
    unwrapOk(s.spawn(spec(['fetch'])));
    s.verifyAllConsumed();
    const third = s.spawn(spec(['fetch']));
    expect(third.ok).toBe(false);
    expect(() => {
      s.verifyAllConsumed();
    }).toThrow(/unexpected spawn: git fetch/);
  });

  it('times() rejects non-positive counts', () => {
    const s = new FakeProcessSpawner();
    expect(() => s.on(['x']).times(0)).toThrow(RangeError);
    expect(() => s.on(['x']).times(1.5)).toThrow(RangeError);
  });

  it('persist() responses must be used at least once', () => {
    const s = new FakeProcessSpawner();
    s.on(['gc']).persist();
    expect(() => {
      s.verifyAllConsumed();
    }).toThrow(/at least 1/);
  });

  it('an unmatched spawn is Err(Internal), recorded and reported', () => {
    const s = new FakeProcessSpawner();
    const r = s.spawn(spec(['push', '--force']));
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('Internal');
      expect(r.error.details.command).toEqual(['git', 'push', '--force']);
    }
    expect(s.calls).toHaveLength(1);
    expect(s.calls[0]?.failed).toBe(true);
    expect(s.calls[0]?.responseIndex).toBe(-1);
    expect(() => {
      s.verifyAllConsumed();
    }).toThrow(/unexpected spawn: git push --force/);
  });

  it('spawnError makes spawn itself fail', () => {
    const s = new FakeProcessSpawner();
    s.on({ executable: 'gpg' }).spawnError('NotFound');
    const r = s.spawn({ executable: 'gpg', args: [], env: {} });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('NotFound');
    expect(s.calls[0]?.failed).toBe(true);
    s.verifyAllConsumed();
  });

  it('spawnError accepts a full AppError', () => {
    const s = new FakeProcessSpawner();
    const e = AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } });
    s.on(['x']).spawnError(e);
    const r = s.spawn(spec(['x']));
    expect(r.ok ? undefined : r.error).toBe(e);
  });

  it('records argv, env, stdin bytes and exit for every spawn', async () => {
    const s = new FakeProcessSpawner();
    s.on(['apply']).awaitStdinClose();
    const h = unwrapOk(s.spawn(spec(['apply', '--cached'], { stdin: utf8('patch-1\n') })));
    await h.exit;
    const c = s.calls[0];
    expect(c?.args).toEqual(['apply', '--cached']);
    expect(c?.spec.env).toEqual({ LANG: 'C' });
    expect(new TextDecoder().decode(c?.stdin)).toBe('patch-1\n');
    expect(c?.stdinClosed).toBe(true);
    expect(c?.exit).toEqual({ code: 0, signal: null });
    expect(c?.killed).toBeUndefined();
    expect(s.argvs).toEqual([['apply', '--cached']]);
  });

  it('awaitStdinClose waits for writeStdin + closeStdin', async () => {
    const s = new FakeProcessSpawner();
    s.on(['hash-object']).stdout('oid\n').awaitStdinClose();
    const h = unwrapOk(s.spawn(spec(['hash-object', '--stdin'])));
    let exited = false;
    void h.exit.then(() => {
      exited = true;
    });
    await h.writeStdin(utf8('abc'));
    await h.writeStdin(utf8('déf'));
    await new Promise((r) => setImmediate(r));
    expect(exited).toBe(false);
    expect(s.calls[0]?.stdinClosed).toBe(false);
    h.closeStdin();
    h.closeStdin();
    const r = await run(h);
    expect(r.out).toBe('oid\n');
    expect(new TextDecoder().decode(s.calls[0]?.stdin)).toBe('abcdéf');
  });

  it("stdin 'ignore' counts as closed and records no bytes", async () => {
    const s = new FakeProcessSpawner();
    s.on(['x']).awaitStdinClose();
    const h = unwrapOk(s.spawn(spec(['x'], { stdin: 'ignore' })));
    await h.exit;
    expect(s.calls[0]?.stdin).toEqual(new Uint8Array(0));
  });

  it('delay() waits on the injected clock', async () => {
    const clock = new FakeClock();
    const s = new FakeProcessSpawner({ clock });
    s.on(['slow']).stdout('done').delay(1000);
    const h = unwrapOk(s.spawn(spec(['slow'])));
    let exited = false;
    void h.exit.then(() => {
      exited = true;
    });
    await clock.advance(999);
    expect(exited).toBe(false);
    await clock.advance(1);
    expect(exited).toBe(true);
    expect((await run(h)).out).toBe('done');
  });

  it('delay() without a clock waits in real time', async () => {
    const s = new FakeProcessSpawner();
    s.on(['slow']).delay(5);
    const h = unwrapOk(s.spawn(spec(['slow'])));
    await expect(h.exit).resolves.toEqual({ code: 0, signal: null });
  });

  it('kill during a delay ends the process with the kill signal and no output', async () => {
    const clock = new FakeClock();
    const s = new FakeProcessSpawner({ clock });
    s.on(['slow']).stdout('never').delay(1000);
    const h = unwrapOk(s.spawn(spec(['slow'])));
    h.kill('graceful');
    h.kill('tree');
    const r = await run(h);
    expect(r).toEqual({ out: '', err: '', code: null, signal: 'SIGTERM' });
    expect(s.calls[0]?.killed).toBe('graceful');
    await clock.runAll();
  });

  it('hang() produces output but exits only when killed', async () => {
    const s = new FakeProcessSpawner();
    s.on(['cat-file', '--batch']).stdout('partial').hang();
    const h = unwrapOk(s.spawn(spec(['cat-file', '--batch'])));
    expect(await collectText(h.stdout)).toBe('partial');
    let exited = false;
    void h.exit.then(() => {
      exited = true;
    });
    await new Promise((r) => setImmediate(r));
    expect(exited).toBe(false);
    h.kill('tree');
    expect(await h.exit).toEqual({ code: null, signal: 'SIGKILL' });
  });

  it('signal() ends the process by a signal', async () => {
    const s = new FakeProcessSpawner();
    s.on(['x']).signal('SIGSEGV');
    expect(await unwrapOk(s.spawn(spec(['x']))).exit).toEqual({ code: null, signal: 'SIGSEGV' });
  });

  it('an already aborted signal is Err(Cancelled) and recorded as failed', () => {
    const s = new FakeProcessSpawner();
    s.on(['x']);
    const ac = new AbortController();
    ac.abort();
    const r = s.spawn(spec(['x']), { signal: ac.signal });
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
    expect(s.calls[0]?.failed).toBe(true);
    expect(s.calls[0]?.stdinClosed).toBe(true);
    expect(() => {
      s.verifyAllConsumed();
    }).toThrow(/used 0 of 1/);
  });

  it('a later abort kills the process tree', async () => {
    const s = new FakeProcessSpawner();
    s.on(['x']).hang();
    const ac = new AbortController();
    const h = unwrapOk(s.spawn(spec(['x']), { signal: ac.signal }));
    ac.abort();
    expect(await h.exit).toEqual({ code: null, signal: 'SIGKILL' });
    expect(s.calls[0]?.killed).toBe('tree');
  });

  it('kill after exit is ignored', async () => {
    const s = new FakeProcessSpawner();
    s.on(['x']).exit(0);
    const h = unwrapOk(s.spawn(spec(['x'])));
    await h.exit;
    h.kill('tree');
    expect(s.calls[0]?.killed).toBeUndefined();
  });

  it('writes after close are dropped but still resolve', async () => {
    const s = new FakeProcessSpawner();
    s.on(['x']).hang();
    const h = unwrapOk(s.spawn(spec(['x'])));
    await h.writeStdin(utf8('a'));
    h.closeStdin();
    await h.writeStdin(utf8('b'));
    expect(new TextDecoder().decode(s.calls[0]?.stdin)).toBe('a');
    h.kill('graceful');
  });

  it('streams are single-consumer', () => {
    const s = new FakeProcessSpawner();
    s.on(['x']);
    const h = unwrapOk(s.spawn(spec(['x'])));
    h.stdout[Symbol.asyncIterator]();
    expect(() => h.stdout[Symbol.asyncIterator]()).toThrow(/only once/);
  });

  it('a consumer that breaks early does not block the process', async () => {
    const s = new FakeProcessSpawner();
    s.on(['log']).stdout(['1', '2', '3']);
    const h = unwrapOk(s.spawn(spec(['log'])));
    for await (const chunk of h.stdout) {
      expect(new TextDecoder().decode(chunk)).toBe('1');
      break;
    }
    expect(await h.exit).toEqual({ code: 0, signal: null });
  });

  it('delivers large binary output byte-exactly', async () => {
    const big = new Uint8Array(1 << 20);
    for (let i = 0; i < big.length; i++) big[i] = (i * 31) & 0xff;
    const chunks = [big.subarray(0, 1), big.subarray(1, 65536), big.subarray(65536)];
    const s = new FakeProcessSpawner();
    s.on(['cat-file']).stdout(chunks);
    const h = unwrapOk(s.spawn(spec(['cat-file'])));
    const got = await collect(h.stdout);
    expect(got.length).toBe(big.length);
    expect(bytesEqual(got, big)).toBe(true);
  });

  it('matches paths with spaces, unicode and Windows separators in args', async () => {
    const s = new FakeProcessSpawner();
    s.on({ args: ['--', 'C:\\Users\\dév\\my file.txt'], cwd: 'C:\\Users\\dév' }).stdout('ok');
    const h = unwrapOk(
      s.spawn(spec(['add', '--', 'C:\\Users\\dév\\my file.txt'], { cwd: 'C:\\Users\\dév' })),
    );
    expect((await run(h)).out).toBe('ok');
  });
});
