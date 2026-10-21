import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { MAX_JSONC_LENGTH, parseJsonc, stripJsonc } from './jsonc.js';

const parse = (t: string) => parseJsonc(t, 'test');

describe('parseJsonc', () => {
  it('accepts plain JSON', () => {
    expect(parse('{"a":[1,2,{"b":null}]}')).toEqual({
      ok: true,
      value: { a: [1, 2, { b: null }] },
    });
  });

  it('strips line and block comments', () => {
    const r = parse('// head\n{ /* inline */ "a": 1, // tail\n "b": /* x */ 2 }\n/* end */');
    expect(r).toEqual({ ok: true, value: { a: 1, b: 2 } });
  });

  it('keeps comment markers inside strings', () => {
    expect(parse('{"url":"http://x/*y*/","c":"// not a comment"}')).toEqual({
      ok: true,
      value: { url: 'http://x/*y*/', c: '// not a comment' },
    });
  });

  it('handles escaped quotes inside strings', () => {
    expect(parse('{"a":"he said \\"//hi\\" // x"} // c')).toEqual({
      ok: true,
      value: { a: 'he said "//hi" // x' },
    });
  });

  it('accepts trailing commas in arrays and objects, also before comments', () => {
    expect(parse('[1,2,3,]')).toEqual({ ok: true, value: [1, 2, 3] });
    expect(parse('{"a":1,\n // c\n}')).toEqual({ ok: true, value: { a: 1 } });
    expect(parse('[[1,],{"a":[],},]')).toEqual({ ok: true, value: [[1], { a: [] }] });
  });

  it('rejects double commas and leading commas', () => {
    expect(parse('[1,,2]').ok).toBe(false);
    expect(parse('[,1]').ok).toBe(false);
    expect(parse('{,}').ok).toBe(false);
  });

  it('strips a BOM and accepts CRLF', () => {
    expect(parse('\ufeff{\r\n"a":1\r\n}\r\n')).toEqual({ ok: true, value: { a: 1 } });
  });

  it('reports unterminated comments and strings without echoing content', () => {
    for (const text of ['{"a":1 /* x', '{"a":"secret-token-123', '{"a":1} /* abc']) {
      const r = parse(text);
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.code).toBe('ParseError');
        expect(JSON.stringify(r.error)).not.toContain('secret-token-123');
      }
    }
  });

  it('reports syntax errors with an offset only', () => {
    const r = parse('{"a": tru}');
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.message.params?.['reason']).toMatch(/^syntax error/);
  });

  it('rejects huge inputs', () => {
    const r = parse(`"${'a'.repeat(MAX_JSONC_LENGTH)}"`);
    expect(r.ok).toBe(false);
  });

  it('handles unicode content', () => {
    expect(parse('{"名前":"値 \u{1F600}"} // コメント')).toEqual({
      ok: true,
      value: { 名前: '値 \u{1F600}' },
    });
  });

  it('empty input is a ParseError', () => {
    expect(parse('').ok).toBe(false);
    expect(parse('// only a comment').ok).toBe(false);
  });
});

describe('stripJsonc', () => {
  it('turns a block comment into whitespace so tokens stay separate', () => {
    const r = stripJsonc('[1/**/2]', 'x');
    expect(r.ok && r.value).toBe('[1 2]');
  });
});

describe('properties', () => {
  it('JSON.stringify output round-trips, with or without pretty printing', () => {
    fc.assert(
      fc.property(fc.jsonValue(), fc.boolean(), (v, pretty) => {
        const text = JSON.stringify(v, null, pretty ? 2 : undefined);
        const r = parse(text);
        expect(r.ok).toBe(true);
        if (r.ok) expect(r.value).toEqual(JSON.parse(text));
      }),
    );
  });

  it('adding comments and trailing commas never changes the value', () => {
    fc.assert(
      fc.property(fc.array(fc.integer(), { maxLength: 20 }), (nums) => {
        const text = `// c\n[${nums.map((n) => `/*x*/${String(n)}`).join(',')}${nums.length > 0 ? ',' : ''}] // end`;
        const r = parse(text);
        expect(r).toEqual({ ok: true, value: nums });
      }),
    );
  });

  it('never throws on arbitrary text', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 200 }), (text) => {
        const r = parse(text);
        expect(typeof r.ok).toBe('boolean');
      }),
    );
  });
});
