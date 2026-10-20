import { describe, expect, it } from 'vitest';

import {
  isNullOid,
  nullOid,
  oidFormat,
  oidFromBytes,
  oidToBytes,
  parseOid,
  unsafeOid,
} from './oid.js';

const sha1 = 'a'.repeat(40);
const sha256 = '0123456789abcdef'.repeat(4);

describe('parseOid', () => {
  it('accepts 40 hex digits', () => {
    expect(parseOid(sha1)).toEqual({ ok: true, value: sha1 });
  });

  it('accepts 64 hex digits', () => {
    expect(parseOid(sha256)).toEqual({ ok: true, value: sha256 });
  });

  it('normalises upper case to lower case', () => {
    expect(parseOid('ABCDEF'.repeat(6) + 'ABCD')).toEqual({
      ok: true,
      value: 'abcdef'.repeat(6) + 'abcd',
    });
  });

  it.each([
    ['empty', ''],
    ['abbreviated (7)', 'abc1234'],
    ['39 digits', 'a'.repeat(39)],
    ['41 digits', 'a'.repeat(41)],
    ['63 digits', 'a'.repeat(63)],
    ['65 digits', 'a'.repeat(65)],
    ['non-hex letter', `${'a'.repeat(39)}g`],
    ['leading space', ` ${'a'.repeat(39)}`],
    ['trailing newline', `${'a'.repeat(40)}\n`],
    ['NUL', `${'a'.repeat(39)}\0`],
    ['unicode digit', `${'a'.repeat(39)}\u0661`],
    ['full-width hex', `${'a'.repeat(39)}\uff41`],
    ['0x prefix', `0x${'a'.repeat(38)}`],
  ])('rejects %s', (_label, input) => {
    const r = parseOid(input);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('truncates huge inputs in the error details', () => {
    const r = parseOid('a'.repeat(100_000));
    expect(r.ok).toBe(false);
    if (!r.ok) expect(String(r.error.details['input']).length).toBeLessThan(300);
  });
});

describe('oid helpers', () => {
  it('oidFormat follows the length', () => {
    expect(oidFormat(unsafeOid(sha1))).toBe('sha1');
    expect(oidFormat(unsafeOid(sha256))).toBe('sha256');
  });

  it('round-trips bytes for both formats', () => {
    for (const s of [sha1, sha256]) {
      const bytes = oidToBytes(unsafeOid(s));
      expect(bytes.length).toBe(s.length / 2);
      expect(oidFromBytes(bytes)).toEqual({ ok: true, value: s });
    }
  });

  it('decodes known bytes', () => {
    expect([...oidToBytes(unsafeOid('01ff'.repeat(10)))].slice(0, 4)).toEqual([1, 255, 1, 255]);
  });

  it('oidFromBytes rejects other lengths', () => {
    for (const n of [0, 1, 19, 21, 31, 33]) {
      const r = oidFromBytes(new Uint8Array(n));
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    }
  });

  it('nullOid / isNullOid', () => {
    expect(nullOid('sha1')).toBe('0'.repeat(40));
    expect(nullOid('sha256')).toBe('0'.repeat(64));
    expect(isNullOid(nullOid('sha256'))).toBe(true);
    expect(isNullOid(unsafeOid(sha1))).toBe(false);
  });

  it('unsafeOid throws on invalid input', () => {
    expect(() => unsafeOid('nope')).toThrow(/unsafeOid/);
  });
});
