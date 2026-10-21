import { describe, expect, it } from 'vitest';

import { bool, isObj, num, obj, objs, parseJson, seconds, str } from './json.js';

describe('json guards', () => {
  it('only accept the right primitive types', () => {
    const o = {
      s: 'x',
      n: 1,
      b: false,
      o: { a: 1 },
      a: [{ x: 1 }, 2, null, 'z'],
      nan: Number.NaN,
      inf: Infinity,
    };
    expect(str(o, 's')).toBe('x');
    expect(str(o, 'n')).toBeUndefined();
    expect(num(o, 'n')).toBe(1);
    expect(num(o, 'nan')).toBeUndefined();
    expect(num(o, 'inf')).toBeUndefined();
    expect(bool(o, 'b')).toBe(false);
    expect(bool(o, 's')).toBeUndefined();
    expect(obj(o, 'o')).toEqual({ a: 1 });
    expect(obj(o, 'a')).toBeUndefined();
    expect(objs(o, 'a')).toEqual([{ x: 1 }]);
    expect(objs(o, 's')).toEqual([]);
    expect(str(undefined, 's')).toBeUndefined();
  });

  it('isObj rejects null, arrays and primitives', () => {
    expect([null, [], 1, 'a', undefined].some(isObj)).toBe(false);
    expect(isObj({})).toBe(true);
  });

  it('seconds parses ISO timestamps with microseconds and offsets', () => {
    expect(seconds('2024-05-01T10:00:00.123456+00:00')).toBe(1714557600);
    expect(seconds('2024-05-01T12:00:00+02:00')).toBe(1714557600);
    expect(seconds('garbage')).toBe(0);
    expect(seconds(undefined)).toBe(0);
  });

  it('parseJson returns undefined for empty or invalid bytes and decodes UTF-8', () => {
    const enc = new TextEncoder();
    expect(parseJson(new Uint8Array())).toBeUndefined();
    expect(parseJson(enc.encode('{oops'))).toBeUndefined();
    expect(parseJson(enc.encode('{"a":"é\u{1F600}"}'))).toEqual({ a: 'é\u{1F600}' });
    expect(parseJson(new Uint8Array([0xff, 0xfe]))).toBeUndefined();
  });
});
