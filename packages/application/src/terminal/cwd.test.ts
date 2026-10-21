import { describe, expect, it } from 'vitest';

import { CwdTracker, maxCwdLength, parseCwdPayload } from './cwd.js';

const BEL = '\x07';
const ST = '\x1b\\';
const osc7 = (p: string, end = BEL): string => `\x1b]7;${p}${end}`;

describe('parseCwdPayload', () => {
  it('decodes OSC 7 file URIs', () => {
    expect(parseCwdPayload('7', 'file://host/home/me/a%20b')).toBe('/home/me/a b');
    expect(parseCwdPayload('7', 'file:///home/%C3%BC')).toBe('/home/ü');
  });

  it('understands Windows drive URIs and OSC 9;9 paths', () => {
    expect(parseCwdPayload('7', 'file:///C:/Users/me')).toBe('C:/Users/me');
    expect(parseCwdPayload('9;9', '"C:\\Users\\me"')).toBe('C:\\Users\\me');
    expect(parseCwdPayload('9;9', '/tmp/x')).toBe('/tmp/x');
  });

  it.each([
    ['7', ''],
    ['7', 'http://host/x'],
    ['7', 'file://host'],
    ['7', 'file:///bad%zz'],
    ['7', 'file:///a%00b'],
    ['7', 'file:///a%0Ab'],
    ['7', 'file://host/relative/../x%00'],
    ['9;9', 'relative/path'],
    ['9;9', ''],
  ] as const)('rejects %s %j', (k, p) => {
    expect(parseCwdPayload(k, p)).toBeUndefined();
  });

  it('rejects over-long paths', () => {
    expect(parseCwdPayload('9;9', '/' + 'a'.repeat(maxCwdLength))).toBeUndefined();
  });
});

describe('CwdTracker', () => {
  it('finds a sequence with either terminator and keeps the last one', () => {
    const t = new CwdTracker();
    expect(t.feed(`x${osc7('file:///a')}y${osc7('file:///b', ST)}z`)).toBe('/b');
  });

  it('reassembles a sequence split at any point', () => {
    const seq = `pre${osc7('file://h/dir/sub')}post`;
    for (let i = 1; i < seq.length; i++) {
      const t = new CwdTracker();
      const a = t.feed(seq.slice(0, i));
      const b = t.feed(seq.slice(i));
      expect(a ?? b, `split at ${String(i)}`).toBe('/dir/sub');
    }
  });

  it('reassembles an ST terminator split between ESC and backslash', () => {
    const t = new CwdTracker();
    expect(t.feed('\x1b]7;file:///a\x1b')).toBeUndefined();
    expect(t.feed('\\')).toBe('/a');
  });

  it('ignores other OSC sequences and plain text', () => {
    const t = new CwdTracker();
    expect(t.feed('\x1b]0;title\x07 hello \x1b[31mred\x1b[0m')).toBeUndefined();
  });

  it('drops an unterminated sequence that grows without bound', () => {
    const t = new CwdTracker();
    t.feed('\x1b]7;file://h/' + 'a'.repeat(maxCwdLength * 2));
    expect(t.feed('/ok' + BEL)).toBeUndefined();
    expect(t.feed(osc7('file:///fine'))).toBe('/fine');
  });

  it('is not confused by a stray ESC followed by text', () => {
    const t = new CwdTracker();
    expect(t.feed('\x1b')).toBeUndefined();
    expect(t.feed('[0m' + osc7('file:///x'))).toBe('/x');
  });

  it('handles very large output quickly', () => {
    const t = new CwdTracker();
    const big = 'x'.repeat(2_000_000);
    const start = Date.now();
    expect(t.feed(big + osc7('file:///end'))).toBe('/end');
    expect(Date.now() - start).toBeLessThan(2000);
  });
});
