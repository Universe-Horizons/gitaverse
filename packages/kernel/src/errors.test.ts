import { describe, expect, it } from 'vitest';

import {
  AbortedError,
  AppError,
  STDERR_TAIL_MAX,
  errorCodes,
  type ErrorCode,
  type ErrorDetails,
} from './errors.js';
import { REDACTED, secret } from './secret.js';

const msg = { key: 'test.key', fallback: 'Something failed.' };

describe('errorCodes', () => {
  it('lists the 28 codes of architecture.md §10 without duplicates', () => {
    expect(errorCodes).toHaveLength(28);
    expect(new Set(errorCodes).size).toBe(errorCodes.length);
    expect(errorCodes).toContain('Cancelled');
    expect(errorCodes).toContain('Internal');
  });
});

describe('AppError.create', () => {
  it('fills defaults and freezes', () => {
    const e = AppError.create({ code: 'Io', message: msg });
    expect(e).toEqual({ code: 'Io', message: msg, retryable: false, details: {} });
    expect('cause' in e).toBe(false);
    expect(Object.isFrozen(e)).toBe(true);
    expect(Object.isFrozen(e.details)).toBe(true);
    expect(Object.isFrozen(e.message)).toBe(true);
  });

  it.each<[ErrorCode, boolean]>([
    ['IndexLocked', true],
    ['Timeout', true],
    ['Stale', true],
    ['Conflict', false],
    ['Internal', false],
  ])('defaults retryable for %s to %s', (code, retryable) => {
    expect(AppError.create({ code, message: msg }).retryable).toBe(retryable);
  });

  it('honours an explicit retryable', () => {
    expect(AppError.create({ code: 'Timeout', message: msg, retryable: false }).retryable).toBe(
      false,
    );
  });

  it('redacts URL credentials in every field', () => {
    const url = 'https://alice:hunter2@example.com/repo.git';
    const e = AppError.create({
      code: 'AuthFailed',
      message: { key: 'auth', fallback: `cannot reach ${url}`, params: { url, attempts: 2 } },
      details: {
        command: ['git', 'fetch', url],
        stderrTail: `fatal: unable to access '${url}/': 403`,
        nested: { deep: [url] },
      },
      cause: new Error(`fetch ${url}`),
    });
    const text = JSON.stringify(e) + (e.cause as Error).message;
    expect(text).not.toContain('hunter2');
    expect(text).not.toContain('alice');
    expect(e.message.params?.['url']).toBe(`https://${REDACTED}@example.com/repo.git`);
    expect(e.message.params?.['attempts']).toBe(2);
    expect(e.details.command).toEqual(['git', 'fetch', `https://${REDACTED}@example.com/repo.git`]);
    expect(e.message.key).toBe('auth');
  });

  it('redacts Authorization headers', () => {
    const e = AppError.create({
      code: 'GitFailed',
      message: msg,
      details: {
        stderrTail: '> GET /info/refs\r\n> Authorization: Bearer abc.def.ghi\r\n> Accept: */*',
        headers: { Authorization: 'Basic dXNlcjpwYXNz', accept: 'json' },
      },
    });
    expect(e.details.stderrTail).toBe(
      `> GET /info/refs\r\n> Authorization: Bearer ${REDACTED}\r\n> Accept: */*`,
    );
    expect(e.details['headers']).toEqual({ Authorization: REDACTED, accept: 'json' });
  });

  it('redacts Secret values wherever they appear', () => {
    const token = secret('ghp_0123456789abcdefSECRET');
    const e = AppError.create({
      code: 'AuthFailed',
      message: { key: 'k', fallback: `token ${token} rejected`, params: { t: token } },
      details: { stdin: [token], extra: new Map([['k', `x${token}y`]]) },
      cause: { response: token },
    });
    expect(JSON.stringify(e)).not.toContain(token);
    expect(e.message.fallback).toBe(`token ${REDACTED} rejected`);
    expect((e.details['extra'] as Map<string, string>).get('k')).toBe(`x${REDACTED}y`);
  });

  it('keeps only the last 4 KB of stderrTail, after redaction', () => {
    const long = 'x'.repeat(10_000) + 'END';
    const e = AppError.create({ code: 'GitFailed', message: msg, details: { stderrTail: long } });
    expect(e.details.stderrTail).toHaveLength(STDERR_TAIL_MAX);
    expect(e.details.stderrTail?.endsWith('END')).toBe(true);
  });

  it('does not mutate its input', () => {
    const details = { path: 'https://u:p@h/x' };
    AppError.create({ code: 'Io', message: msg, details });
    expect(details.path).toBe('https://u:p@h/x');
  });

  it('redacts details given as a class instance without touching the instance', () => {
    class Diagnostics {
      readonly url = 'https://u:p@h/x';
      readonly password = 'pw';
      readonly stderrTail = `${'x'.repeat(STDERR_TAIL_MAX)}tail`;
    }
    const diagnostics = new Diagnostics();
    // A class instance has no implicit index signature; the runtime shape is what is under test.
    const details = diagnostics as unknown as ErrorDetails;
    const e = AppError.create({ code: 'Io', message: msg, details });
    expect(e.details['url']).toBe(`https://${REDACTED}@h/x`);
    expect(e.details['password']).toBe(REDACTED);
    expect(e.details.stderrTail).toHaveLength(STDERR_TAIL_MAX);
    expect(Object.isFrozen(diagnostics)).toBe(false);
    expect(diagnostics.url).toBe('https://u:p@h/x');
    expect(diagnostics.stderrTail).toHaveLength(STDERR_TAIL_MAX + 4);
  });
});

describe('AppError.is', () => {
  it('accepts created and wire-round-tripped errors', () => {
    const e = AppError.create({ code: 'NotFound', message: msg, details: { path: 'a' } });
    expect(AppError.is(e)).toBe(true);
    expect(AppError.is(JSON.parse(JSON.stringify(e)))).toBe(true);
  });

  it.each([
    null,
    undefined,
    'Cancelled',
    new Error('x'),
    { code: 'Nope', message: msg, retryable: false, details: {} },
    { code: 'Io', message: { key: 1, fallback: 'x' }, retryable: false, details: {} },
    { code: 'Io', message: { key: 'k' }, retryable: false, details: {} },
    { code: 'Io', message: 'text', retryable: false, details: {} },
    { code: 'Io', message: msg, retryable: 'no', details: {} },
    { code: 'Io', message: msg, retryable: false },
    { code: 'Io', message: msg, retryable: false, details: null },
    { code: 1, message: msg, retryable: false, details: {} },
  ])('rejects %j', (x) => {
    expect(AppError.is(x)).toBe(false);
  });
});

describe('canonical errors', () => {
  it('cancelled', () => {
    const e = AppError.cancelled();
    expect(e.code).toBe('Cancelled');
    expect(e.retryable).toBe(false);
    expect(e.message.key).toBe('error.cancelled');
  });

  it('timeout carries the deadline', () => {
    const e = AppError.timeout(250);
    expect(e.code).toBe('Timeout');
    expect(e.retryable).toBe(true);
    expect(e.message.params).toEqual({ ms: 250 });
    expect(e.message.fallback).toContain('{ms}');
    expect(e.details['timeoutMs']).toBe(250);
  });
});

describe('AbortedError', () => {
  it('is an Error carrying the AppError', () => {
    const inner = AppError.timeout(5);
    const e = new AbortedError(inner);
    expect(e).toBeInstanceOf(Error);
    expect(e.name).toBe('AbortedError');
    expect(e.error).toBe(inner);
    expect(e.message).toBe(inner.message.fallback);
    expect(AppError.is(e)).toBe(false);
  });
});

describe('AppError.create stderr tail boundaries', () => {
  it('keeps a tail of exactly 4096 code units and trims 4097 by one', () => {
    const exact = 'a'.repeat(STDERR_TAIL_MAX);
    const e1 = AppError.create({ code: 'GitFailed', message: msg, details: { stderrTail: exact } });
    expect(e1.details.stderrTail).toBe(exact);
    const over = `b${exact}`;
    const e2 = AppError.create({ code: 'GitFailed', message: msg, details: { stderrTail: over } });
    expect(e2.details.stderrTail).toBe(exact);
  });

  it('skips a low surrogate at the cut so the tail starts on a whole code point', () => {
    const text = `${'😀'.repeat(STDERR_TAIL_MAX)}z`; // the cut lands on a low surrogate
    const e = AppError.create({ code: 'GitFailed', message: msg, details: { stderrTail: text } });
    const kept = e.details.stderrTail ?? '';
    expect(kept).toHaveLength(STDERR_TAIL_MAX - 1);
    expect(kept.codePointAt(0)).toBe(0x1f600);
    expect(kept.endsWith('z')).toBe(true);
  });

  it('a high surrogate at the cut is kept', () => {
    const text = `z${'😀'.repeat(STDERR_TAIL_MAX)}`; // cut lands on a high surrogate
    const e = AppError.create({ code: 'GitFailed', message: msg, details: { stderrTail: text } });
    expect(e.details.stderrTail).toHaveLength(STDERR_TAIL_MAX);
  });

  it('leaves a non-string stderrTail alone', () => {
    const e = AppError.create({
      code: 'GitFailed',
      message: msg,
      details: { exitCode: 128, other: 'x' },
    });
    expect(e.details.exitCode).toBe(128);
  });

  it('Internal default message from fromThrowable is stable', async () => {
    const { Result } = await import('./result.js');
    const r = Result.fromThrowable(() => {
      throw new Error('x');
    });
    expect(r.ok ? undefined : r.error.message).toEqual({
      key: 'error.internal',
      fallback: 'An unexpected error occurred.',
    });
  });
});
