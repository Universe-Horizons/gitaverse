import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  baseName,
  isWithin,
  joinName,
  normalizeAbsolute,
  parentOf,
  pathKeyOf,
  resolveAgainst,
  isAbsolutePath,
} from './internal/paths.js';

describe('paths', () => {
  it('normalises POSIX paths', () => {
    expect(normalizeAbsolute('/a/b/../c/./d//')).toBe('/a/c/d');
    expect(normalizeAbsolute('/..')).toBe('/');
    expect(normalizeAbsolute('rel/x')).toBeUndefined();
  });
  it('normalises Windows paths keeping the separator style', () => {
    expect(normalizeAbsolute('C:\\a\\..\\b\\')).toBe('C:\\b');
    expect(normalizeAbsolute('C:/a/./b')).toBe('C:/a/b');
    expect(normalizeAbsolute('C:\\')).toBe('C:\\');
    expect(normalizeAbsolute('\\\\srv\\share\\x\\..\\y')).toBe('\\\\srv\\share\\y');
    expect(normalizeAbsolute('\\\\srv')).toBeUndefined();
  });
  it('resolves relative against a base', () => {
    expect(resolveAgainst('/w/ws', '../repo')).toBe('/w/repo');
    expect(resolveAgainst('C:\\w', 'a\\b')).toBe('C:\\w\\a\\b');
    expect(resolveAgainst('/w', '/abs')).toBe('/abs');
    expect(resolveAgainst('rel', 'x')).toBeUndefined();
  });
  it('parent, base name, join', () => {
    expect(parentOf('/a/b')).toBe('/a');
    expect(parentOf('/a')).toBe('/');
    expect(parentOf('/')).toBeUndefined();
    expect(parentOf('C:\\a')).toBe('C:\\');
    expect(baseName('/a/b.git')).toBe('b.git');
    expect(baseName('/')).toBe('');
    expect(joinName('/a', 'b')).toBe('/a/b');
    expect(joinName('/', 'b')).toBe('/b');
    expect(joinName('C:\\a', 'b')).toBe('C:\\a\\b');
  });
  it('path keys ignore case and separators on Windows only', () => {
    expect(pathKeyOf('C:\\Users\\Me\\')).toBe(pathKeyOf('c:/users/me'));
    expect(pathKeyOf('/Users/Me')).not.toBe(pathKeyOf('/users/me'));
  });
  it('isWithin', () => {
    expect(isWithin('/a', '/a/b')).toBe(true);
    expect(isWithin('/a', '/a')).toBe(true);
    expect(isWithin('/a', '/ab')).toBe(false);
    expect(isWithin('/', '/x')).toBe(true);
    expect(isAbsolutePath('D:\\x')).toBe(true);
    expect(isAbsolutePath('x')).toBe(false);
  });
});

describe('paths (properties)', () => {
  const seg = fc.stringMatching(/^[a-zA-Z0-9._ -]{1,8}$/).filter((s) => s !== '.' && s !== '..');
  it('normalisation is idempotent and never leaves dot segments', () => {
    fc.assert(
      fc.property(
        fc.array(fc.oneof(seg, fc.constant('..'), fc.constant('.')), { maxLength: 8 }),
        (segs) => {
          const n = normalizeAbsolute(`/${segs.join('/')}`);
          expect(n).toBeDefined();
          expect(normalizeAbsolute(n ?? '')).toBe(n);
          expect((n ?? '').split('/')).not.toContain('..');
        },
      ),
    );
  });
  it('parentOf(join(p, name)) is p', () => {
    fc.assert(
      fc.property(fc.array(seg, { minLength: 1, maxLength: 5 }), seg, (segs, name) => {
        const p = `/${segs.join('/')}`;
        expect(parentOf(joinName(p, name))).toBe(p);
        expect(baseName(joinName(p, name))).toBe(name);
      }),
    );
  });
});
