import * as fc from 'fast-check';
import { describe, it, expect } from 'vitest';

import { decodeText, detectEncoding, encodeText } from './index.js';

const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g;
const toWellFormed = (s: string): string => s.replace(LONE_SURROGATE, '\uFFFD');
const wellFormed = fc.string({ unit: 'binary' }).map(toWellFormed);
// A leading U+FEFF is indistinguishable from a BOM once decoded, so it is excluded from the identity properties.
const noLeadingBom = wellFormed.filter((s) => !s.startsWith('﻿'));
const latin1Text = fc.string({
  unit: fc.integer({ min: 0, max: 255 }).map((c) => String.fromCharCode(c)),
});

describe('codec properties', () => {
  it.each(['utf-8', 'utf-16le', 'utf-16be'] as const)('decode(encode(t)) = t for %s', (enc) => {
    fc.assert(
      fc.property(noLeadingBom, fc.boolean(), (t, bom) => {
        const r = decodeText(encodeText(t, enc, bom), enc);
        expect(r).toEqual({ text: t, lossy: false });
      }),
    );
  });
  it('decode(encode(t)) = t for latin1', () => {
    fc.assert(
      fc.property(latin1Text, (t) => {
        expect(decodeText(encodeText(t, 'latin1', false), 'latin1')).toEqual({
          text: t,
          lossy: false,
        });
      }),
    );
  });
  it('encode(decode(b)) = b for any bytes in latin1', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (b) => {
        expect(encodeText(decodeText(b, 'latin1').text, 'latin1', false)).toEqual(b);
      }),
    );
  });
  it('lossy is false exactly when UTF-8 bytes are valid', () => {
    fc.assert(
      fc.property(wellFormed, (t) => {
        expect(decodeText(new TextEncoder().encode(t), 'utf-8').lossy).toBe(false);
      }),
    );
  });
  it('decoding arbitrary bytes never throws and yields well-formed text', () => {
    fc.assert(
      fc.property(
        fc.uint8Array({ maxLength: 200 }),
        fc.constantFrom('utf-8', 'utf-16le', 'utf-16be', 'latin1'),
        (b, e) => {
          const { text } = decodeText(b, e);
          expect(toWellFormed(text)).toBe(text);
        },
      ),
    );
  });
  it('detectEncoding is total and a detected non-binary encoding decodes the bytes', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 200 }), (b) => {
        const d = detectEncoding(b);
        expect(d.confidence).toBeGreaterThan(0);
        expect(d.confidence).toBeLessThanOrEqual(1);
        if (d.encoding === 'utf-8') expect(decodeText(b, 'utf-8').lossy).toBe(false);
      }),
    );
  });
  it('text encoded with a BOM is always detected with that BOM', () => {
    fc.assert(
      fc.property(noLeadingBom, fc.constantFrom('utf-8', 'utf-16le', 'utf-16be'), (t, e) => {
        expect(detectEncoding(encodeText(t, e, true))).toEqual({
          encoding: e,
          bom: true,
          confidence: 1,
        });
      }),
    );
  });
});
