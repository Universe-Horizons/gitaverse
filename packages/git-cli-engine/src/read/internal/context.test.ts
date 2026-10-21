import { describe, expect, it } from 'vitest';

import { GitCommandBuilder, type GitCommand } from '@git-averse/git-cli-exec';
import { AppError, createResultStream, err, ok, type Result } from '@git-averse/kernel';

import {
  drain,
  enc,
  errCode,
  fakeInstallation,
  fakeRepo,
  unitEngine,
  unwrap,
  type UnitEngine,
} from '../__fixtures__/helpers.js';

import {
  abortedResult,
  engineError,
  forwardStream,
  isAbort,
  lines,
  mapLimit,
  settledStream,
  streamParsed,
  type DrivenParser,
  type ReadContext,
} from './context.js';

/** A parser of LF-separated words; `bad` latches a parse error; `tail` is emitted by end(). */
class WordParser implements DrivenParser<string> {
  error: AppError | undefined;
  #rest = '';
  readonly #tailFails: boolean;
  constructor(tailFails = false) {
    this.#tailFails = tailFails;
  }
  push(chunk: Uint8Array): readonly string[] {
    const text = this.#rest + new TextDecoder().decode(chunk);
    const parts = text.split('\n');
    this.#rest = parts.pop() ?? '';
    if (parts.includes('bad')) {
      this.error = AppError.create({ code: 'ParseError', message: { key: 'p', fallback: 'bad' } });
      return parts.slice(0, parts.indexOf('bad'));
    }
    return parts;
  }
  end(): Result<readonly string[]> {
    if (this.#tailFails)
      return err(AppError.create({ code: 'ParseError', message: { key: 'p', fallback: 'tail' } }));
    return ok(this.#rest === '' ? [] : [this.#rest]);
  }
}

function ctxOf(u: UnitEngine): ReadContext {
  return {
    installation: u.installation,
    caps: u.engine.capabilities,
    executor: u.executor,
    fs: u.fs,
    clock: u.clock,
    logger: u.logger,
    pool: () => {
      throw new Error('no pool in helper tests');
    },
  };
}

const cmd = (): Result<GitCommand> =>
  GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub('log').readOnly().tryBuild();

describe('streamParsed', () => {
  it('maps, skips and limits client-side; a full stream kills git and completes Ok', async () => {
    const u = unitEngine();
    u.spawner.on(['log']).stdout(['a\nb\nc\n', 'd\ne\n']).hang();
    const s = streamParsed(ctxOf(u), cmd, new WordParser(), {
      map: (w) => (w === 'b' ? undefined : w.toUpperCase()),
      skip: 1,
      limit: 2,
    });
    expect(await drain(s)).toEqual(['C', 'D']);
    expect(unwrap(await s.completion)).toEqual({ count: 2, partial: false });
    await new Promise((resolve) => {
      setImmediate(resolve);
    });
    expect(u.spawner.calls[0]?.killed).toBe('tree');
  });

  it('a limit of 0 completes without spawning; end() records are emitted', async () => {
    const u = unitEngine();
    const zero = streamParsed(ctxOf(u), cmd, new WordParser(), { map: (w) => w, limit: 0 });
    expect(await drain(zero)).toEqual([]);
    expect(u.spawner.calls).toHaveLength(0);
    u.spawner.on(['log']).stdout('x\ny');
    expect(await drain(streamParsed(ctxOf(u), cmd, new WordParser(), { map: (w) => w }))).toEqual([
      'x',
      'y',
    ]);
  });

  it('build failures, parse errors (mid-stream and at end) and git errors end the stream', async () => {
    const u = unitEngine();
    const invalid = streamParsed(
      ctxOf(u),
      () => GitCommandBuilder.for(null, fakeInstallation()).tryBuild(),
      new WordParser(),
      { map: (w) => w },
    );
    await drain(invalid);
    expect(errCode(await invalid.completion)).toBe('InvalidArgument');

    u.spawner.on(['log']).stdout('a\nbad\nc\n').hang();
    const midway = streamParsed(ctxOf(u), cmd, new WordParser(), { map: (w) => w });
    expect(await drain(midway)).toEqual(['a']);
    const done = await midway.completion;
    expect(errCode(done)).toBe('ParseError');
    if (!done.ok) expect(done.error.details['partial']).toBe(true);

    u.spawner.on(['log']).stdout('a\n');
    const tail = streamParsed(ctxOf(u), cmd, new WordParser(true), { map: (w) => w });
    expect(await drain(tail)).toEqual(['a']);
    expect(errCode(await tail.completion)).toBe('ParseError');

    u.spawner.on(['log']).stderr("fatal: bad revision 'x'\n").exit(128).times(2);
    const failing = streamParsed(ctxOf(u), cmd, new WordParser(), { map: (w) => w });
    await drain(failing);
    expect(errCode(await failing.completion)).toBe('UnknownRevision');
    const replaced = streamParsed(ctxOf(u), cmd, new WordParser(), {
      map: (w) => w,
      onGitError: (e, delivered) =>
        e.code === 'UnknownRevision' && delivered === 0
          ? ok({ count: 0, partial: false })
          : undefined,
    });
    await drain(replaced);
    expect(unwrap(await replaced.completion)).toEqual({ count: 0, partial: false });
  });

  it('an abort while git runs is Cancelled with the delivered count', async () => {
    const u = unitEngine();
    u.spawner.on(['log']).stdout(['a\n', 'b\n']).hang();
    const ac = new AbortController();
    const s = streamParsed(
      ctxOf(u),
      cmd,
      new WordParser(),
      { map: (w) => w },
      { signal: ac.signal },
    );
    const got: string[] = [];
    for await (const w of s) {
      got.push(w);
      ac.abort();
    }
    expect(got).toEqual(['a']);
    expect(errCode(await s.completion)).toBe('Cancelled');
  });
});

describe('forwardStream', () => {
  it('forwards items and the outcome; an open failure completes the stream', async () => {
    const inner = createResultStream<number>(async (push) => {
      await push(1);
      await push(2);
      return ok({ count: 2, partial: false });
    });
    const s = forwardStream(() => Promise.resolve(ok(inner)));
    expect(await drain(s)).toEqual([1, 2]);
    expect(unwrap(await s.completion)).toEqual({ count: 2, partial: false });
    const failed = forwardStream<number>(() =>
      Promise.resolve(err(engineError('NotFound', 'k', 'x'))),
    );
    expect(await drain(failed)).toEqual([]);
    expect(errCode(await failed.completion)).toBe('NotFound');
    const innerFail = forwardStream<number>(() =>
      Promise.resolve(ok(settledStream<number>(err(engineError('Io', 'k', 'x'))))),
    );
    await drain(innerFail);
    expect(errCode(await innerFail.completion)).toBe('Io');
  });

  it('cancelling the outer stream cancels the source', async () => {
    let sourceCancelled = false;
    const source = createResultStream<number>(async (push, signal) => {
      signal.addEventListener('abort', () => {
        sourceCancelled = true;
      });
      for (let i = 0; i < 100 && !signal.aborted; i++) await push(i);
      return ok({ count: 100, partial: false });
    });
    const s = forwardStream(() => Promise.resolve(ok(source)));
    for await (const x of s) {
      if (x === 1) break;
    }
    expect(errCode(await s.completion)).toBe('Cancelled');
    expect(sourceCancelled).toBe(true);
    const ac = new AbortController();
    const late = forwardStream(
      () => {
        ac.abort();
        return Promise.resolve(ok(settledStream<number>(ok({ count: 0, partial: false }))));
      },
      { signal: ac.signal },
    );
    await drain(late);
    expect(errCode(await late.completion)).toBe('Cancelled');
  });
});

describe('mapLimit', () => {
  it('keeps order, respects the limit and stops at the first error', async () => {
    let running = 0;
    let peak = 0;
    const r = await mapLimit([5, 1, 4, 2, 3], 2, async (n) => {
      running++;
      peak = Math.max(peak, running);
      await new Promise((res) => setTimeout(res, n));
      running--;
      return ok(n * 10);
    });
    expect(unwrap(r)).toEqual([50, 10, 40, 20, 30]);
    expect(peak).toBe(2);
    let started = 0;
    const failed = await mapLimit([1, 2, 3, 4, 5, 6], 1, (n) => {
      started++;
      return Promise.resolve(n === 2 ? err(engineError('Io', 'k', 'x')) : ok(n));
    });
    expect(errCode(failed)).toBe('Io');
    expect(started).toBe(2);
    expect(unwrap(await mapLimit([], 4, () => Promise.resolve(ok(1))))).toEqual([]);
  });
});

describe('small helpers', () => {
  it('abortedResult, isAbort, lines, engineError', () => {
    expect(abortedResult(undefined)).toBeUndefined();
    expect(abortedResult({})).toBeUndefined();
    const ac = new AbortController();
    ac.abort();
    expect(errCode(abortedResult({ signal: ac.signal }) ?? ok(1))).toBe('Cancelled');
    expect(isAbort(AppError.cancelled())).toBe(true);
    expect(isAbort(AppError.timeout(5))).toBe(true);
    expect(isAbort(engineError('Io', 'k', 'x'))).toBe(false);
    expect(lines('a\r\nb\n\nc')).toEqual(['a', 'b', 'c']);
    const e = engineError('NotFound', 'key', 'Missing {x}', { x: 'y' }, { path: '/p' });
    expect(e.message).toEqual({
      key: 'error.readEngine.key',
      fallback: 'Missing {x}',
      params: { x: 'y' },
    });
    expect(e.details.path).toBe('/p');
    expect(enc('a')).toEqual(new Uint8Array([97]));
  });
});
