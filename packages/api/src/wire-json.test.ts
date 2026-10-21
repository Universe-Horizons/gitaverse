import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { Envelope } from './envelope.js';
import { envelopeFromJson, envelopeToJson, fromBase64, toBase64, wireJson } from './wire-json.js';

const enc = (s: string) => new TextEncoder().encode(s);

describe('base64', () => {
  it('matches the RFC 4648 test vectors', () => {
    const vectors: [string, string][] = [
      ['', ''],
      ['f', 'Zg=='],
      ['fo', 'Zm8='],
      ['foo', 'Zm9v'],
      ['foob', 'Zm9vYg=='],
      ['fooba', 'Zm9vYmE='],
      ['foobar', 'Zm9vYmFy'],
    ];
    for (const [plain, b64] of vectors) {
      expect(toBase64(enc(plain))).toBe(b64);
      expect(fromBase64(b64)).toEqual(enc(plain));
    }
    expect(toBase64(new Uint8Array([0xfb, 0xff]))).toBe('+/8=');
  });

  it('rejects malformed input', () => {
    for (const bad of ['Zg=', 'Z===', 'Zm9v!', 'Zm 9', 'é===', '=Zm9', 'Zg==Zg==']) {
      expect(fromBase64(bad)).toBeUndefined();
    }
  });

  it('round-trips any bytes', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (bytes) => {
        expect(fromBase64(toBase64(bytes))).toEqual(bytes);
      }),
    );
  });
});

describe('envelope JSON codec', () => {
  it('encodes typed arrays as base64 markers, keeping their type and a view’s window', () => {
    const backing = new Uint8Array([9, 1, 2, 3, 9]);
    const frame: Envelope = {
      kind: 'response',
      id: '1',
      result: { view: backing.subarray(1, 4), lanes: new Uint32Array([1, 0xffffffff]) },
    };
    const text = envelopeToJson(frame);
    expect(JSON.parse(text)).toEqual({
      kind: 'response',
      id: '1',
      result: {
        view: { $bin: 'Uint8Array', b64: 'AQID' },
        lanes: { $bin: 'Uint32Array', b64: 'AQAAAP////8=' },
      },
    });
    const back = envelopeFromJson(text);
    expect(back.ok && back.value).toEqual({
      ...frame,
      result: { view: new Uint8Array([1, 2, 3]), lanes: new Uint32Array([1, 0xffffffff]) },
    });
  });

  it('keeps special numbers, bigints and escapes $-keys', () => {
    const frame: Envelope = {
      kind: 'event',
      event: 'e',
      payload: {
        nums: [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, -0, 1.5],
        big: 12345678901234567890n,
        $bin: 'user data',
        $$x: 1,
        nested: [{ $num: 'NaN' }],
        skipped: undefined,
      },
    };
    const back = envelopeFromJson(envelopeToJson(frame));
    expect(back.ok).toBe(true);
    if (!back.ok) return;
    const p = (back.value as { payload: Record<string, unknown> }).payload;
    expect(p['nums']).toEqual([
      Number.NaN,
      Number.POSITIVE_INFINITY,
      Number.NEGATIVE_INFINITY,
      -0,
      1.5,
    ]);
    expect(Object.is((p['nums'] as number[])[3], -0)).toBe(true);
    expect(p['big']).toBe(12345678901234567890n);
    expect(p['$bin']).toBe('user data');
    expect(p['$$x']).toBe(1);
    expect(p['nested']).toEqual([{ $num: 'NaN' }]);
    expect('skipped' in p).toBe(false);
  });

  it('keeps a "__proto__" key as plain data', () => {
    const text = '{"kind":"event","event":"e","payload":{"__proto__":{"polluted":true}}}';
    const back = envelopeFromJson(text);
    expect(back.ok).toBe(true);
    if (!back.ok) return;
    const payload = (back.value as { payload: object }).payload;
    expect(Object.getPrototypeOf(payload)).toBe(Object.prototype);
    expect(Object.keys(payload)).toEqual(['__proto__']);
    expect(({} as { polluted?: boolean }).polluted).toBeUndefined();
  });

  it('answers ParseError for malformed text, markers and non-envelopes', () => {
    const cases = [
      'not json',
      '{"kind":"event","event":"e","payload":{"$bin":"Nope","b64":""}}',
      '{"kind":"event","event":"e","payload":{"$bin":"Uint32Array","b64":"AQI="}}',
      '{"kind":"event","event":"e","payload":{"$bin":"Uint8Array","b64":"!!!!"}}',
      '{"kind":"event","event":"e","payload":{"$bin":"Uint8Array","b64":5}}',
      '{"kind":"event","event":"e","payload":{"$num":"zero"}}',
      '{"kind":"event","event":"e","payload":{"$big":"1.5"}}',
      '{"kind":"event","event":"e","payload":{"$unknown":1}}',
      '{"kind":"nothing"}',
      '[1,2]',
    ];
    for (const text of cases) {
      const r = wireJson.decode(text);
      expect(r.ok, text).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('ParseError');
    }
  });

  it('encodes DataView bytes as Uint8Array', () => {
    const view = new DataView(new Uint8Array([1, 2, 3]).buffer, 1, 2);
    const text = wireJson.encode({ kind: 'event', event: 'e', payload: view });
    const back = wireJson.decode(text);
    expect(back.ok && (back.value as { payload: unknown }).payload).toEqual(new Uint8Array([2, 3]));
  });
});
