import { describe, expect, it } from 'vitest';

import { parseRevspec, unsafeRevspec } from './revspec.js';

describe('parseRevspec', () => {
  it.each([
    'HEAD',
    'HEAD~3',
    'HEAD^^2',
    'main..topic',
    'main...topic',
    'v1.0^{commit}',
    'HEAD@{2 days ago}',
    ':/fix typo',
    'a'.repeat(40),
    'refs/heads/\u00fc',
    'HEAD:path with space.txt',
    '@',
  ])('accepts %j', (s) => {
    expect(parseRevspec(s)).toEqual({ ok: true, value: s });
  });

  it.each([
    ['empty', ''],
    ['leading dash', '-x'],
    ['option', '--upload-pack=evil'],
    ['single dash', '-'],
    ['NUL', 'a\0b'],
    ['newline', 'a\nb'],
    ['carriage return', 'a\rb'],
    ['tab', 'a\tb'],
    ['DEL', 'a\x7fb'],
    ['leading NUL', '\0'],
  ])('rejects %s', (_l, s) => {
    const r = parseRevspec(s);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('allows a dash that is not leading', () => {
    expect(parseRevspec('a-b').ok).toBe(true);
    expect(parseRevspec(' -x').ok).toBe(true);
  });

  it('unsafeRevspec throws for invalid input', () => {
    expect(unsafeRevspec('HEAD')).toBe('HEAD');
    expect(() => unsafeRevspec('-x')).toThrow(/unsafeRevspec/);
  });
});
