import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { ManualTimers } from '../__fixtures__/helpers.js';

import { callScope, sleep, unrefTimers } from './call-scope.js';
import { compileIgnore, globToRegExp, normaliseRelative } from './ignore-matcher.js';
import { errnoCode, fsError, invalidArgument, isAbortError } from './node-errors.js';

describe('callScope', () => {
  it('is not aborted without signal or timeout', () => {
    const s = callScope(undefined);
    expect(s.aborted()).toBeUndefined();
    expect(s.signal.aborted).toBe(false);
    s.release();
  });

  it('reports Cancelled when the caller aborts', () => {
    const c = new AbortController();
    const s = callScope({ signal: c.signal });
    c.abort();
    expect(s.aborted()?.code).toBe('Cancelled');
    s.release();
  });

  it('reports Timeout when timeoutMs elapses', () => {
    const timers = new ManualTimers();
    const s = callScope({ timeoutMs: 100 }, timers);
    timers.advance(99);
    expect(s.aborted()).toBeUndefined();
    timers.advance(1);
    expect(s.aborted()?.code).toBe('Timeout');
    s.release();
  });

  it('uses the default timeout when the call has none, and the call value when given', () => {
    const timers = new ManualTimers();
    const a = callScope(undefined, timers, 10);
    const b = callScope({ timeoutMs: 50 }, timers, 10);
    timers.advance(10);
    expect(a.aborted()?.code).toBe('Timeout');
    expect(b.aborted()).toBeUndefined();
    a.release();
    b.release();
  });

  it('release cancels the deadline timer', () => {
    const timers = new ManualTimers();
    const s = callScope({ timeoutMs: 5 }, timers);
    expect(timers.pending).toBe(1);
    s.release();
    expect(timers.pending).toBe(0);
  });

  it('unrefTimers fire and can be released', async () => {
    let fired = 0;
    unrefTimers.setTimeout(() => fired++, 1);
    unrefTimers.setTimeout(() => fired++, 1).release();
    await sleep(20);
    expect(fired).toBe(1);
    expect(unrefTimers.now()).toBeGreaterThan(0);
  });
});

describe('sleep', () => {
  it('resolves early when the signal aborts and immediately when already aborted', async () => {
    const c = new AbortController();
    const p = sleep(60_000, c.signal);
    c.abort();
    await expect(p).resolves.toBeUndefined();
    await expect(sleep(60_000, c.signal)).resolves.toBeUndefined();
  });
});

describe('node errors', () => {
  it('reads errno codes defensively', () => {
    expect(errnoCode({ code: 'ENOENT' })).toBe('ENOENT');
    expect(errnoCode({ code: 42 })).toBeUndefined();
    expect(errnoCode(null)).toBeUndefined();
    expect(errnoCode('ENOENT')).toBeUndefined();
  });

  it('recognises abort errors', () => {
    expect(isAbortError({ name: 'AbortError' })).toBe(true);
    expect(isAbortError({ code: 'ABORT_ERR' })).toBe(true);
    expect(isAbortError(new Error('x'))).toBe(false);
    expect(isAbortError(undefined)).toBe(false);
  });

  it.each([
    ['ENOENT', 'NotFound', false],
    ['ENOTDIR', 'NotFound', false],
    ['EBUSY', 'Io', true],
    ['EMFILE', 'Io', true],
    ['EACCES', 'Io', false],
    ['EEXIST', 'Io', false],
  ] as const)('maps %s to %s (retryable %s)', (code, expected, retryable) => {
    const e = fsError({ code }, 'read', '/x y/ü');
    expect(e.code).toBe(expected);
    expect(e.retryable).toBe(retryable);
    expect(e.details.path).toBe('/x y/ü');
    expect(AppError.is(e)).toBe(true);
  });

  it('maps unknown exceptions to Io and honours an explicit transient flag', () => {
    const e = fsError(new Error('boom'), 'write', '/p');
    expect(e.code).toBe('Io');
    expect(e.message.params?.['errno']).toBe('unknown');
    expect(fsError({ code: 'EPERM' }, 'rename', '/p', true).retryable).toBe(true);
  });

  it('builds InvalidArgument with and without params', () => {
    expect(invalidArgument('k', 'f').message.params).toBeUndefined();
    expect(invalidArgument('k', 'f {a}', { a: 1 }).message.params).toEqual({ a: 1 });
  });
});

describe('ignore matcher', () => {
  it('normalises relative paths', () => {
    expect(normaliseRelative('./a\\b/')).toBe('a/b');
    expect(normaliseRelative('/a')).toBe('a');
    expect(normaliseRelative('')).toBe('');
  });

  it('treats plain patterns as paths covering their subtree', () => {
    const m = compileIgnore(['node_modules', '.git', 'build/out']);
    expect(m.ignores('node_modules')).toBe(true);
    expect(m.ignores('node_modules/x/y.js')).toBe(true);
    expect(m.ignores('src/node_modules')).toBe(false);
    expect(m.ignores('.git/index')).toBe(true);
    expect(m.ignores('.github/workflows')).toBe(false);
    expect(m.ignores('build/out/a')).toBe(true);
    expect(m.ignores('build/other')).toBe(false);
    expect(m.ignores('')).toBe(false);
  });

  it('supports *, ? and ** globs', () => {
    const m = compileIgnore(['*.log', '**/dist', 'tmp?', '**/*.tmp', 'a/**/z']);
    expect(m.ignores('x.log')).toBe(true);
    expect(m.ignores('sub/x.log')).toBe(false);
    expect(m.ignores('pkg/dist/index.js')).toBe(true);
    expect(m.ignores('dist')).toBe(true);
    expect(m.ignores('tmp1')).toBe(true);
    expect(m.ignores('tmp12')).toBe(false);
    expect(m.ignores('deep/er/f.tmp')).toBe(true);
    expect(m.ignores('a/z')).toBe(true);
    expect(m.ignores('a/b/c/z')).toBe(true);
  });

  it('escapes regex metacharacters', () => {
    expect(globToRegExp('a+b(c).txt').test('a+b(c).txt')).toBe(true);
    expect(globToRegExp('a+b(c).txt').test('aab(c)xtxt')).toBe(false);
    expect(compileIgnore(['', '/']).ignores('anything')).toBe(false);
  });

  it('handles Windows separators and unicode / spaces', () => {
    const m = compileIgnore(['my dir', 'ünï']);
    expect(m.ignores('my dir\\sub\\f.txt')).toBe(true);
    expect(m.ignores('ünï/x')).toBe(true);
  });

  it('property: a plain pattern ignores itself and everything below it, nothing beside it', () => {
    const segment = fc.stringMatching(/^[a-z0-9_-]{1,8}$/);
    fc.assert(
      fc.property(
        fc.array(segment, { minLength: 1, maxLength: 4 }),
        fc.array(segment, { maxLength: 3 }),
        (base, rest) => {
          const pattern = base.join('/');
          const m = compileIgnore([pattern]);
          expect(m.ignores([...base, ...rest].join('/'))).toBe(true);
          expect(m.ignores(`${pattern}x`)).toBe(false);
        },
      ),
    );
  });
});
