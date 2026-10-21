/**
 * Properties of `parseJournalLines`: a torn tail never fails and never loses earlier lines;
 * no input throws.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { journalFixtures, parseJournalLines } from './journal-fixtures.js';

describe('parseJournalLines properties', () => {
  const full = journalFixtures['undo-redo'] ?? [];
  const last = full[full.length - 1] ?? '';

  it('truncating the last line anywhere never fails and keeps the earlier lines', () => {
    fc.assert(
      fc.property(fc.integer({ min: 0, max: last.length - 1 }), (cut) => {
        const r = parseJournalLines([...full.slice(0, -1), last.slice(0, cut)]);
        expect(r.ok).toBe(true);
        expect(r.ok && r.value.length).toBe(full.length - 1);
      }),
    );
  });

  it('a torn last line is dropped whatever blank lines follow it', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 0, max: last.length - 1 }),
        fc.array(fc.constantFrom('', ' ', '\t'), { maxLength: 3 }),
        (cut, blanks) => {
          const r = parseJournalLines([...full.slice(0, -1), last.slice(0, cut), ...blanks]);
          expect(r.ok && r.value.length).toBe(full.length - 1);
        },
      ),
    );
  });

  it('arbitrary text lines never throw and a success starts with the header', () => {
    fc.assert(
      fc.property(fc.array(fc.string()), (lines) => {
        const r = parseJournalLines(lines);
        expect(typeof r.ok).toBe('boolean');
        if (r.ok && r.value.length > 0) expect(r.value[0]?.kind).toBe('header');
      }),
    );
  });
});
