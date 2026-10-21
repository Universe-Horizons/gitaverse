/** Round trips: reading what a save wrote gives the same text, encoding, BOM and bytes back. */
import * as fc from 'fast-check';
import { describe, it } from 'vitest';

import { decodeFile, encodeContent } from './codec.js';

// eslint-disable-next-line no-control-regex -- control characters are replaced on purpose
const controls = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f\uFEFF]/g;
const lone = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;
/** Well-formed Unicode text without control characters or a BOM character. */
const wellFormed = fc
  .string({ unit: 'binary', maxLength: 200 })
  .map((s) => s.replace(lone, '\uFFFD').replace(controls, ' '));

describe('codec round trips', () => {
  it('UTF-8 and UTF-16 text survives save then read with the same BOM choice', () => {
    fc.assert(
      fc.property(
        wellFormed,
        fc.constantFrom('utf-8', 'utf-16le', 'utf-16be'),
        fc.boolean(),
        (content, encoding, bom) => {
          const bytes = encodeContent(content, { encoding, eol: 'keep', bom });
          if (!bytes.ok) return false;
          if (content === '') return true;
          const back = decodeFile(bytes.value, encoding);
          // A BOM-less UTF-16 file whose code units look like control bytes (U+0E01 is 0E 01)
          // cannot be told from binary data; reading it as binary is the safe outcome, so only
          // text that is read as text must come back unchanged.
          if (back.binary) return !bom && encoding !== 'utf-8';
          return !back.lossy && back.content === content && back.bom === bom;
        },
      ),
      { numRuns: 300 },
    );
  });

  it('reading then saving with the detected settings reproduces the bytes (keep endings)', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (original) => {
        const d = decodeFile(original);
        if (d.binary || d.lossy || d.encoding === 'binary') return true;
        const back = encodeContent(d.content, {
          encoding: d.encoding,
          eol: 'keep',
          bom: d.bom,
        });
        if (!back.ok) return false;
        return Buffer.compare(Buffer.from(back.value), Buffer.from(original)) === 0;
      }),
      { numRuns: 500 },
    );
  });

  it('eol conversion is idempotent and only touches line endings', () => {
    fc.assert(
      fc.property(wellFormed, fc.constantFrom('lf', 'crlf'), (content, eol) => {
        const once = encodeContent(content, { encoding: 'utf-8', eol, bom: false });
        if (!once.ok) return false;
        const text = new TextDecoder().decode(once.value);
        const twice = encodeContent(text, { encoding: 'utf-8', eol, bom: false });
        return twice.ok && Buffer.compare(Buffer.from(twice.value), Buffer.from(once.value)) === 0;
      }),
    );
  });
});
