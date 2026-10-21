import { describe, expect, it } from 'vitest';

import { REDACTED, secret } from '@git-averse/kernel';

import { ProgressParser, maxProgressLineBytes, parseProgressLine } from './progress-parser.js';
import type { ProgressEvent, ProgressUpdate } from './types.js';

const enc = new TextEncoder();

function parse(text: string | Uint8Array): ProgressEvent[] {
  const r = new ProgressParser().parseAll(typeof text === 'string' ? enc.encode(text) : text);
  if (!r.ok) throw new Error('unexpected parse error');
  return r.value;
}

function meter(e: ProgressEvent | undefined): ProgressUpdate {
  if (e?.kind !== 'progress') throw new Error(`not a meter: ${JSON.stringify(e)}`);
  return e;
}

describe('parseProgressLine', () => {
  it('parses a percentage meter with counts', () => {
    expect(parseProgressLine('Receiving objects:  40% (2/5)')).toEqual({
      kind: 'progress',
      source: 'local',
      phase: 'receiving',
      title: 'Receiving objects',
      current: 2,
      total: 5,
      percent: 40,
      bytes: null,
      bytesPerSecond: null,
      done: false,
    });
  });

  it('parses throughput and the done marker', () => {
    const e = meter(
      parseProgressLine('Receiving objects: 100% (604/604), 39.97 KiB | 1.82 MiB/s, done.'),
    );
    expect(e).toMatchObject({
      phase: 'receiving',
      current: 604,
      total: 604,
      percent: 100,
      bytes: Math.round(39.97 * 1024),
      bytesPerSecond: Math.round(1.82 * 1024 * 1024),
      done: true,
    });
  });

  it('parses size without rate and every unit', () => {
    expect(meter(parseProgressLine('Writing objects: 100% (3/3), 205 bytes, done.')).bytes).toBe(
      205,
    );
    expect(
      meter(parseProgressLine('Receiving objects:  5% (1/20), 2.00 GiB | 1.00 TiB/s')).bytes,
    ).toBe(2 * 1024 ** 3);
    expect(
      meter(parseProgressLine('Receiving objects:  5% (1/20), 2.00 GiB | 1.00 TiB/s'))
        .bytesPerSecond,
    ).toBe(1024 ** 4);
    expect(
      meter(parseProgressLine('Unpacking objects: 100% (3/3), 270 bytes | 270.00 KiB/s, done.')),
    ).toMatchObject({ phase: 'unpacking', bytes: 270, bytesPerSecond: 270 * 1024, done: true });
  });

  it('parses count-only meters of known titles', () => {
    expect(meter(parseProgressLine('Enumerating objects: 5, done.'))).toMatchObject({
      phase: 'enumerating',
      current: 5,
      total: null,
      percent: null,
      done: true,
    });
    expect(meter(parseProgressLine('Checking connectivity: 1234, done.')).phase).toBe(
      'connectivity',
    );
    expect(meter(parseProgressLine('Counting objects: 3')).done).toBe(false);
  });

  it('maps every title to its phase', () => {
    const cases: [string, string][] = [
      ['Enumerating objects', 'enumerating'],
      ['Counting objects', 'counting'],
      ['Compressing objects', 'compressing'],
      ['Receiving objects', 'receiving'],
      ['Resolving deltas', 'resolving'],
      ['Unpacking objects', 'unpacking'],
      ['Writing objects', 'writing'],
      ['Updating files', 'checkingOut'],
      ['Checking out files', 'checkingOut'],
      ['Checking connectivity', 'connectivity'],
      ['Filtering content', 'filtering'],
      ['Something else', 'other'],
    ];
    for (const [title, phase] of cases) {
      expect(meter(parseProgressLine(`${title}:  50% (1/2)`)).phase, title).toBe(phase);
    }
  });

  it('marks sideband lines as remote and strips padding and ANSI erase', () => {
    expect(meter(parseProgressLine('remote: Counting objects:  20% (1/5)        '))).toMatchObject({
      source: 'remote',
      phase: 'counting',
      current: 1,
    });
    expect(
      meter(parseProgressLine('remote: Compressing objects: 100% (2/2), done.\u001b[K')),
    ).toMatchObject({
      source: 'remote',
      done: true,
    });
    expect(parseProgressLine('remote:Total 3 (delta 0)')).toEqual({
      kind: 'message',
      source: 'remote',
      text: 'Total 3 (delta 0)',
    });
  });

  it('keeps other lines as messages and skips blank ones', () => {
    expect(parseProgressLine('From ../r')).toEqual({
      kind: 'message',
      source: 'local',
      text: 'From ../r',
    });
    expect(parseProgressLine(' * [new branch]      main       -> origin/main')).toEqual({
      kind: 'message',
      source: 'local',
      text: ' * [new branch]      main       -> origin/main',
    });
    expect(parseProgressLine('Total: 3')).toMatchObject({ kind: 'message' });
    expect(parseProgressLine('Delta compression using up to 8 threads')).toMatchObject({
      kind: 'message',
    });
    expect(parseProgressLine('   ')).toBeUndefined();
    expect(parseProgressLine('remote:        ')).toBeUndefined();
    expect(parseProgressLine('')).toBeUndefined();
  });

  it('caps the percentage at 100', () => {
    expect(meter(parseProgressLine('Receiving objects: 120% (12/10)')).percent).toBe(100);
  });

  it('redacts credentials in messages', () => {
    const token = secret('ghp_fakeTokenForTests0123456789');
    expect(parseProgressLine(`From https://user:pass@example.com/r.git`)).toEqual({
      kind: 'message',
      source: 'local',
      text: `From https://${REDACTED}@example.com/r.git`,
    });
    const e = parseProgressLine(`remote: token ${token} leaked`);
    expect(e?.kind === 'message' && e.text).toBe(`token ${REDACTED} leaked`);
  });
});

describe('ProgressParser', () => {
  it('splits on CR and LF and treats CRLF as one terminator', () => {
    const events = parse(
      'Counting objects:  50% (1/2)\rCounting objects: 100% (2/2)\rCounting objects: 100% (2/2), done.\nFrom x\r\nTo y\r\n',
    );
    expect(
      events.map((e) =>
        e.kind === 'progress' ? `${e.phase}:${String(e.current)}:${String(e.done)}` : e.text,
      ),
    ).toEqual(['counting:1:false', 'counting:2:false', 'counting:2:true', 'From x', 'To y']);
  });

  it('keeps a sideband message that interrupts a local meter', () => {
    const events = parse(
      'Receiving objects:  50% (302/604)\rremote: Total 604 (delta 528), reused 0 (delta 0)        \nReceiving objects:  51% (309/604)\r',
    );
    expect(events).toHaveLength(3);
    expect(events[1]).toEqual({
      kind: 'message',
      source: 'remote',
      text: 'Total 604 (delta 528), reused 0 (delta 0)',
    });
  });

  it('flushes an unterminated last line at end()', () => {
    const p = new ProgressParser();
    expect(p.push(enc.encode('Resolving deltas:  10% (1/10)'))).toEqual([]);
    const tail = p.end();
    expect(tail.ok && tail.value.map((e) => e.kind)).toEqual(['progress']);
  });

  it('produces the same events for any chunking (bytes split anywhere, incl. inside UTF-8)', () => {
    const text =
      'remote: Größe überprüfen… 50%\rremote: Counting objects:  50% (1/2)\r\nFrom ./ünï\r\n';
    const bytes = enc.encode(text);
    const whole = parse(bytes);
    for (let size = 1; size <= 7; size++) {
      const p = new ProgressParser();
      const got: ProgressEvent[] = [];
      for (let i = 0; i < bytes.length; i += size) got.push(...p.push(bytes.subarray(i, i + size)));
      const end = p.end();
      if (end.ok) got.push(...end.value);
      expect(got, `chunk ${String(size)}`).toEqual(whole);
    }
    expect(whole[0]).toEqual({ kind: 'message', source: 'remote', text: 'Größe überprüfen… 50%' });
  });

  it('treats a CR at a chunk end followed by LF in the next chunk as one terminator', () => {
    const p = new ProgressParser();
    const a = p.push(enc.encode('From x\r'));
    const b = p.push(enc.encode('\nTo y'));
    const c = p.end();
    expect([...a, ...b, ...(c.ok ? c.value : [])]).toEqual([
      { kind: 'message', source: 'local', text: 'From x' },
      { kind: 'message', source: 'local', text: 'To y' },
    ]);
  });

  it('bounds a huge line and resumes after its terminator', () => {
    const huge = 'x'.repeat(maxProgressLineBytes * 3);
    const events = parse(`${huge}\nFrom y\n`);
    expect(events).toHaveLength(2);
    expect(events[0]?.kind === 'message' && events[0].text.length).toBe(maxProgressLineBytes);
    expect(events[1]).toEqual({ kind: 'message', source: 'local', text: 'From y' });
    // Also when the huge line arrives in many chunks and is never terminated.
    const p = new ProgressParser();
    for (let i = 0; i < 10; i++) p.push(enc.encode('y'.repeat(maxProgressLineBytes)));
    const end = p.end();
    expect(end.ok && end.value[0]?.kind === 'message' && end.value[0].text.length).toBe(
      maxProgressLineBytes,
    );
  });

  it('decodes invalid UTF-8 lossily', () => {
    const events = parse(new Uint8Array([0x46, 0xff, 0xfe, 0x0a]));
    expect(events).toEqual([{ kind: 'message', source: 'local', text: 'F��' }]);
  });

  it('ignores empty chunks and is single use', () => {
    const p = new ProgressParser();
    expect(p.push(new Uint8Array())).toEqual([]);
    expect(p.end()).toEqual({ ok: true, value: [] });
    expect(() => p.push(enc.encode('x'))).toThrow();
    expect(() => p.end()).toThrow();
  });
});
