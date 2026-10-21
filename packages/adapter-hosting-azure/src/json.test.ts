import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  asArray,
  asObject,
  bool,
  escapeHtml,
  htmlToText,
  isoSeconds,
  num,
  obj,
  objects,
  parseJson,
  str,
  textToHtml,
} from './json.js';

describe('narrowing helpers', () => {
  it('reads typed fields and ignores everything else', () => {
    const o = asObject({
      s: 'x',
      n: 3,
      b: false,
      o: { a: 1 },
      arr: [{ a: 1 }, 2, null, [1]],
      nan: Number.NaN,
    });
    expect(str(o, 's')).toBe('x');
    expect(str(o, 'n')).toBeUndefined();
    expect(num(o, 'n')).toBe(3);
    expect(num(o, 'nan')).toBeUndefined();
    expect(bool(o, 'b')).toBe(false);
    expect(obj(o, 'o')).toEqual({ a: 1 });
    expect(objects(o, 'arr')).toEqual([{ a: 1 }]);
    expect(str(undefined, 's')).toBeUndefined();
  });

  it('rejects arrays, null and primitives as objects', () => {
    for (const x of [null, [], 1, 'a', undefined, true]) expect(asObject(x)).toBeUndefined();
    expect(asArray('x')).toEqual([]);
  });

  it('parseJson returns undefined for malformed text and never throws', () => {
    expect(parseJson('{"a":1}')).toEqual({ a: 1 });
    expect(parseJson('{oops')).toBeUndefined();
    expect(parseJson('')).toBeUndefined();
    fc.assert(fc.property(fc.string(), (s) => void parseJson(s)));
  });
});

describe('isoSeconds', () => {
  it.each([
    ['1970-01-01T00:00:00Z', 0],
    ['2024-01-01T00:00:00Z', 1_704_067_200],
    ['2024-03-05T10:20:30.123Z', 1_709_634_030],
    ['2024-03-05T10:20:30.1234567Z', 1_709_634_030],
    ['2024-03-05T12:20:30+02:00', 1_709_634_030],
    ['2024-03-05T08:50:30-01:30', 1_709_634_030],
    ['2024-03-05T10:20:30', 1_709_634_030],
    ['2000-02-29T23:59:59Z', 951_868_799],
  ])('%s -> %i', (text, seconds) => {
    expect(isoSeconds(text)).toBe(seconds);
  });

  it.each(['0001-01-01T00:00:00Z', 'garbage', '', '2024-13-45', undefined, null, 5])(
    '%j is 0',
    (v) => {
      expect(isoSeconds(v)).toBe(0);
    },
  );

  it('agrees with Date for arbitrary instants (property)', () => {
    fc.assert(
      fc.property(
        fc.date({
          min: new Date('1970-01-01T00:00:00Z'),
          max: new Date('2200-01-01T00:00:00Z'),
          noInvalidDate: true,
        }),
        (d) => {
          expect(isoSeconds(d.toISOString())).toBe(Math.floor(d.getTime() / 1000));
        },
      ),
    );
  });
});

describe('rich text conversion', () => {
  it('converts breaks, blocks, lists and entities to text', () => {
    expect(htmlToText('<div>It <b>crashes</b><br>always &amp; ever</div>')).toBe(
      'It crashes\nalways & ever',
    );
    expect(htmlToText('<p>a</p><p>b</p>')).toBe('a\nb');
    expect(htmlToText('<ul><li>one</li><li>two</li></ul>')).toBe('- one\n- two');
    expect(htmlToText('&lt;tag&gt; &quot;q&quot; &#65;&#x42; &unknown; &#0; &#xD800;')).toBe(
      '<tag> "q" AB &unknown; &#0; &#xD800;',
    );
    expect(htmlToText('')).toBe('');
    expect(htmlToText('a\r\n\r\n\r\n\r\nb')).toBe('a\n\nb');
  });

  it('escapes and converts plain text to HTML', () => {
    expect(escapeHtml(`<a href="x">&</a>`)).toBe('&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;');
    expect(textToHtml('a\nb')).toBe('<div>a<br>b</div>');
    expect(textToHtml('')).toBe('');
    expect(textToHtml('<script>')).toBe('<div>&lt;script&gt;</div>');
  });

  it('round-trips plain text through HTML (property)', () => {
    fc.assert(
      fc.property(
        fc.string({ unit: 'binary' }).filter((s) => !s.includes('\r')),
        (s) => {
          const trimmed = s.replace(/\n{3,}/g, '\n\n').replace(/^\n+|\n+$/g, '');
          expect(htmlToText(textToHtml(s))).toBe(trimmed);
        },
      ),
    );
  });

  it('keeps unicode and never emits markup from text (property)', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'grapheme' }), (s) => {
        expect(textToHtml(s)).not.toMatch(/<(?!\/?div>|br>)/);
      }),
    );
  });
});
