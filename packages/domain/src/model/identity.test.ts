import { describe, expect, it } from 'vitest';

import { formatIdentity, parseIdentity } from './identity.js';

describe('formatIdentity', () => {
  it('formats name and email', () => {
    expect(formatIdentity({ name: 'Ada Lovelace', email: 'ada@example.com' })).toBe(
      'Ada Lovelace <ada@example.com>',
    );
  });
  it('omits an empty name', () => {
    expect(formatIdentity({ name: '', email: 'a@b' })).toBe('<a@b>');
  });
  it('strips characters that would corrupt the header and trims', () => {
    expect(formatIdentity({ name: '  A <B>\n', email: ' x>@y\0 ' })).toBe('A B <x@y>');
  });
  it('keeps unicode', () => {
    expect(formatIdentity({ name: 'Jos\u00e9 \u65e5\u672c', email: 'j@x.io' })).toBe(
      'Jos\u00e9 \u65e5\u672c <j@x.io>',
    );
  });
});

describe('parseIdentity', () => {
  it('parses name and email', () => {
    expect(parseIdentity('Ada Lovelace <ada@example.com>')).toEqual({
      ok: true,
      value: { name: 'Ada Lovelace', email: 'ada@example.com' },
    });
  });
  it('parses an email only', () => {
    expect(parseIdentity('<a@b>')).toEqual({ ok: true, value: { name: '', email: 'a@b' } });
  });
  it('tolerates surrounding whitespace', () => {
    expect(parseIdentity('  A   <a@b>  ')).toEqual({
      ok: true,
      value: { name: 'A', email: 'a@b' },
    });
  });
  it('allows an empty email', () => {
    expect(parseIdentity('A <>')).toEqual({ ok: true, value: { name: 'A', email: '' } });
  });
  it.each([
    '',
    'Ada',
    'Ada ada@x',
    'Ada <a@b> trailing',
    'A <a<b>',
    'A <b>c> <d>',
    'A <b>>',
    'A> <b>',
    'Ada>',
    'A\n<a@b>',
    'A <a\0@b>',
    '<',
  ])('rejects %j', (s) => {
    const r = parseIdentity(s);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });
});
