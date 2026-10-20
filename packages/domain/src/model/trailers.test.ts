import { describe, expect, it } from 'vitest';

import { formatTrailers, parseTrailers } from './trailers.js';

describe('parseTrailers', () => {
  it('parses a trailer block after prose', () => {
    const r = parseTrailers('Explain why.\n\nSigned-off-by: A <a@b>\nFixes: #12\n');
    expect(r.trailers).toEqual([
      { token: 'Signed-off-by', value: 'A <a@b>' },
      { token: 'Fixes', value: '#12' },
    ]);
    expect(r.bodyWithoutTrailers).toBe('Explain why.');
  });

  it('parses Co-authored-by (several, same token)', () => {
    const r = parseTrailers('Body\n\nCo-authored-by: A <a@x>\nCo-authored-by: B <b@x>');
    expect(r.trailers.map((t) => t.token)).toEqual(['Co-authored-by', 'Co-authored-by']);
    expect(r.trailers[1]?.value).toBe('B <b@x>');
  });

  it('handles folded continuation lines', () => {
    const r = parseTrailers('Body\n\nFixes: first\n  second\n\tthird\nSigned-off-by: A <a@b>');
    expect(r.trailers).toEqual([
      { token: 'Fixes', value: 'first\n  second\n\tthird' },
      { token: 'Signed-off-by', value: 'A <a@b>' },
    ]);
  });

  it('accepts a body that is only trailers', () => {
    const r = parseTrailers('Signed-off-by: A <a@b>\n');
    expect(r.trailers).toHaveLength(1);
    expect(r.bodyWithoutTrailers).toBe('');
  });

  it('keeps earlier paragraphs and separators intact', () => {
    const r = parseTrailers('P1\n\nP2 line\nline2\n\n\nA: b');
    expect(r.bodyWithoutTrailers).toBe('P1\n\nP2 line\nline2');
  });

  it('ignores a non-trailer last paragraph', () => {
    const body = 'Signed-off-by: A <a@b>\n\nJust closing words.';
    expect(parseTrailers(body)).toEqual({ trailers: [], bodyWithoutTrailers: body });
  });

  it('rejects a block mixing prose and trailers', () => {
    const body = 'Some prose\nSigned-off-by: A <a@b>';
    expect(parseTrailers(body)).toEqual({ trailers: [], bodyWithoutTrailers: body });
  });

  it('requires a blank line before the trailers (missing blank line)', () => {
    const body = 'Fix the thing.\nFixes: #1';
    expect(parseTrailers(body).trailers).toEqual([]);
  });

  it('does not treat a leading continuation line as a trailer', () => {
    const body = 'Body\n\n  indented\nA: b';
    expect(parseTrailers(body).trailers).toEqual([]);
  });

  it.each(['', '\n', '\n\n  \n', 'plain text', 'Subject-ish: no\n\nand more'])(
    'returns no trailers for %j',
    (body) => {
      expect(parseTrailers(body)).toEqual({ trailers: [], bodyWithoutTrailers: body });
    },
  );

  it('allows spaces before the colon and empty values', () => {
    expect(parseTrailers('x\n\nKey : v\nEmpty:\nAlso:   ').trailers).toEqual([
      { token: 'Key', value: 'v' },
      { token: 'Empty', value: '' },
      { token: 'Also', value: '' },
    ]);
  });

  it('rejects tokens with spaces or invalid characters', () => {
    expect(parseTrailers('x\n\nNot a token: v').trailers).toEqual([]);
    expect(parseTrailers('x\n\n-Lead: v').trailers).toEqual([]);
    expect(parseTrailers('x\n\nUnder_score: v').trailers).toEqual([]);
  });

  it('handles CRLF', () => {
    const r = parseTrailers('Body\r\n\r\nSigned-off-by: A <a@b>\r\nFixes: 1\r\n');
    expect(r.trailers).toEqual([
      { token: 'Signed-off-by', value: 'A <a@b>' },
      { token: 'Fixes', value: '1' },
    ]);
    expect(r.bodyWithoutTrailers).toBe('Body');
  });

  it('preserves CRLF in the remaining body', () => {
    expect(parseTrailers('a\r\nb\r\n\r\nK: v').bodyWithoutTrailers).toBe('a\r\nb');
  });

  it('keeps mixed line endings byte for byte', () => {
    expect(parseTrailers('a\r\nb\n\r\n\nK: v\r\n').bodyWithoutTrailers).toBe('a\r\nb');
    expect(parseTrailers('a\nb\r\n\nK: v').bodyWithoutTrailers).toBe('a\nb');
  });

  it('treats a line of non-ASCII whitespace as content, not as a paragraph break (git isspace)', () => {
    const body = 'x\n \nK: v';
    expect(parseTrailers(body)).toEqual({ trailers: [], bodyWithoutTrailers: body });
    expect(parseTrailers('x\n\f\nK: v').trailers).toEqual([{ token: 'K', value: 'v' }]);
  });

  it('keeps unicode values', () => {
    expect(parseTrailers('x\n\nReviewed-by: Jos\u00e9 <j@x>').trailers[0]?.value).toBe(
      'Jos\u00e9 <j@x>',
    );
  });

  it('handles very large bodies', () => {
    const prose = 'line\n'.repeat(200_000);
    const r = parseTrailers(`${prose}\nA: b\n`);
    expect(r.trailers).toEqual([{ token: 'A', value: 'b' }]);
    expect(r.bodyWithoutTrailers.length).toBe(prose.length - 1);
  });
});

describe('formatTrailers', () => {
  it('formats lines', () => {
    expect(
      formatTrailers([
        { token: 'A', value: 'b' },
        { token: 'E', value: '' },
      ]),
    ).toBe('A: b\nE:');
  });
  it('returns an empty string for no trailers', () => {
    expect(formatTrailers([])).toBe('');
  });
  it('keeps folded values', () => {
    expect(formatTrailers([{ token: 'A', value: 'x\n  y' }])).toBe('A: x\n  y');
  });
});
