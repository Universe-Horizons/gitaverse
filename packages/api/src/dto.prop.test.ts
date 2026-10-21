/**
 * Properties of the boundary mappers: an error DTO never contains a registered `Secret` and
 * never more than the stderr tail; graph rows survive the columnar encoding.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { GraphRow } from '@git-averse/application';
import { UNLOADED_ROW, unsafeOid, type Edge } from '@git-averse/domain';
import { AppError, STDERR_TAIL_MAX, secret } from '@git-averse/kernel';

import { dto, graphRowsFromDto } from './dto.js';
import { errorDtoSchema, graphRowsSchema } from './schemas/common.js';

const secretText = fc.string({
  unit: fc.constantFrom(...'abcdefghijklmnopqrstuvwxyz0123456789'.split('')),
  minLength: 12,
  maxLength: 40,
});
const noise = fc.string({ maxLength: 200 });

describe('error DTO redaction', () => {
  it('never contains a registered secret nor more than the stderr tail', () => {
    fc.assert(
      fc.property(
        secretText,
        noise,
        noise,
        fc.integer({ min: 0, max: 3 * STDERR_TAIL_MAX }),
        fc.boolean(),
        (raw, before, after, padding, nested) => {
          const s = secret(raw);
          const leak = `${before}${s}${after}`;
          const inner = AppError.create({
            code: 'AuthFailed',
            message: { key: 'inner', fallback: leak },
            details: { stderrTail: leak },
          });
          const e = AppError.create({
            code: 'GitFailed',
            message: { key: 'k', fallback: leak, params: { arg: leak, n: padding } },
            details: {
              stderrTail: `${'x'.repeat(padding)}${leak}`,
              command: ['git', 'fetch', leak],
              extra: { deep: [leak, { leak }] },
              ...(nested ? { inner } : {}),
            },
            cause: new Error(leak),
          });
          const d = dto.error(e);
          expect(errorDtoSchema.safeParse(d).success).toBe(true);
          const text = JSON.stringify(d);
          expect(text.includes(raw)).toBe(false);
          expect('cause' in d).toBe(false);
          const tail = d.details['stderrTail'];
          expect(typeof tail === 'string' && tail.length <= STDERR_TAIL_MAX).toBe(true);
        },
      ),
    );
  });
});

const oidArb = fc.stringMatching(/^[0-9a-f]{40}$/).map((s) => unsafeOid(s));

const edgeArb: fc.Arbitrary<Edge> = fc.record({
  fromLane: fc.integer({ min: 0, max: 0xffff }),
  toLane: fc.integer({ min: 0, max: 0xffff }),
  toRow: fc.oneof(fc.integer({ min: 0, max: 0x7ffffffe }), fc.constant(UNLOADED_ROW)),
  kind: fc.constantFrom('parent' as const, 'merge' as const),
});

const rowArb: fc.Arbitrary<GraphRow> = fc.record({
  oid: oidArb,
  lane: fc.integer({ min: 0, max: 0xffff }),
  color: fc.integer({ min: 0, max: 1000 }),
  edges: fc.array(edgeArb, { maxLength: 6 }),
  authorId: fc.integer({ min: -1, max: 50 }),
  time: fc.integer({ min: 0, max: 2 ** 40 }),
  subject: fc.string({ unit: 'grapheme', maxLength: 30 }),
  isMerge: fc.boolean(),
  labels: fc.constant([]),
});

describe('graph rows columnar encoding', () => {
  it('decode(encode(rows)) == rows', () => {
    fc.assert(
      fc.property(fc.array(rowArb, { maxLength: 40 }), fc.nat(1_000_000), (rows, from) => {
        const d = dto.graphRows({ from, rows, authors: new Map() });
        expect(graphRowsSchema.safeParse(d).success).toBe(true);
        const back = graphRowsFromDto(d);
        expect(back).toHaveLength(rows.length);
        back.forEach((r, i) => {
          const original = rows[i];
          if (original === undefined) return;
          expect(r.row).toBe(from + i);
          expect(r.oid).toBe(original.oid);
          expect(r.lane).toBe(original.lane);
          expect(r.color).toBe(original.color);
          expect(r.authorId).toBe(original.authorId);
          expect(r.time).toBe(original.time);
          expect(r.subject).toBe(original.subject);
          expect(r.isMerge).toBe(original.isMerge);
          expect(r.edges).toEqual(
            original.edges.map((e) => ({ ...e, toRow: e.toRow === UNLOADED_ROW ? null : e.toRow })),
          );
        });
      }),
    );
  });
});
