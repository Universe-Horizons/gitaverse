/** Property tests of `RebasePlan`: serialisation round-trip, total parsing, edit invariants. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { RebasePlan } from './plan.js';
import type { PlanEntry } from './types.js';

const hex40 = fc
  .array(fc.constantFrom(...'0123456789abcdef'.split('')), { minLength: 40, maxLength: 40 })
  .map((a) => a.join(''));

/** One line of text without control characters, possibly with `#`, quotes and unicode. */
const lineText = fc
  .string({
    unit: fc.constantFrom('a', 'Z', ' ', '#', '"', '\\', '✓', 'ñ', '-', ':', '\t'),
    maxLength: 30,
  })
  .map((s) => s.trim())
  .filter((s) => s !== '' && !s.startsWith('#'));

/** Any message (multi-line, unicode, CR) that is non-empty after trimming. */
const messageText = fc
  .string({ unit: fc.constantFrom('a', ' ', '\n', '\r', '#', '"', '✓', '😀', '\\'), maxLength: 40 })
  .filter((s) => s.trim() !== '');

const label = fc
  .string({ unit: fc.constantFrom('a', 'b', 'c', '-', '_', '1'), minLength: 1, maxLength: 8 })
  .filter((s) => !s.startsWith('-'));

const subject = fc.option(lineText, { nil: undefined });

const commitEntry: fc.Arbitrary<PlanEntry> = fc
  .record({
    action: fc.constantFrom('pick', 'reword', 'edit', 'squash', 'fixup', 'drop' as const),
    oid: hex40,
    subject,
    message: fc.option(messageText, { nil: undefined }),
    keep: fc.boolean(),
  })
  .map((r) => {
    const base = {
      action: r.action,
      oid: r.oid,
      ...(r.subject === undefined ? {} : { subject: r.subject }),
    };
    if (r.action === 'fixup' && r.keep) return { ...base, fixupMessage: 'use' as const };
    if (r.message !== undefined && ['reword', 'squash', 'fixup'].includes(r.action)) {
      return { ...base, message: r.message };
    }
    return base;
  });

const otherEntry: fc.Arbitrary<PlanEntry> = fc.oneof(
  lineText.map((command) => ({ action: 'exec' as const, command })),
  fc.constant({ action: 'break' as const }),
  fc.record({ action: fc.constantFrom('label', 'reset' as const), label }),
  fc
    .record({
      action: fc.constant('merge' as const),
      heads: fc.array(label, { minLength: 1, maxLength: 3 }),
      original: fc.option(hex40, { nil: undefined }),
      message: fc.option(messageText, { nil: undefined }),
    })
    .map((m) => ({
      action: m.action,
      heads: m.heads,
      ...(m.original === undefined ? {} : { original: m.original }),
      ...(m.original === undefined || m.message === undefined ? {} : { message: m.message }),
    })),
  label.map((l) => ({ action: 'update-ref' as const, ref: `refs/heads/${l}` })),
);

const entries = fc.array(
  fc.oneof({ weight: 3, arbitrary: commitEntry }, { weight: 1, arbitrary: otherEntry }),
  {
    maxLength: 25,
  },
);

describe('RebasePlan properties', () => {
  it('fromTodo(toTodo(plan)) equals the plan, valid or not', () => {
    fc.assert(
      fc.property(entries, (es) => {
        const plan = RebasePlan.of(es);
        const back = RebasePlan.fromTodo(plan.toTodo());
        expect(back.ok).toBe(true);
        if (back.ok) expect(back.value.entries).toEqual(plan.entries);
      }),
      { numRuns: 400 },
    );
  });

  it('rendering is stable: toTodo(fromTodo(toTodo(p))) === toTodo(p)', () => {
    fc.assert(
      fc.property(entries, (es) => {
        const text = RebasePlan.of(es).toTodo();
        const back = RebasePlan.fromTodo(text);
        expect(back.ok && back.value.toTodo()).toBe(text);
      }),
    );
  });

  it('fromTodo never throws on arbitrary text', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 300 }), (text) => {
        const r = RebasePlan.fromTodo(text, { expand: () => undefined });
        expect(typeof r.ok).toBe('boolean');
      }),
      { numRuns: 500 },
    );
  });

  it('moving an item keeps the multiset of items; moving it back restores the plan', () => {
    fc.assert(
      fc.property(
        entries.filter((e) => e.length > 0),
        fc.nat(),
        fc.nat(),
        (es, a, b) => {
          const plan = RebasePlan.of(es);
          const from = a % es.length;
          const to = b % es.length;
          const moved = plan.move(from, to);
          expect(moved.ok).toBe(true);
          if (!moved.ok) return;
          const key = (e: PlanEntry) => JSON.stringify(e);
          expect(moved.value.entries.map(key).sort()).toEqual(plan.entries.map(key).sort());
          const back = moved.value.move(to, from);
          expect(back.ok && back.value.equals(plan)).toBe(true);
        },
      ),
    );
  });

  it('a pick list from commits is valid and plain; dropping any commit keeps it valid', () => {
    fc.assert(
      fc.property(fc.uniqueArray(hex40, { minLength: 1, maxLength: 20 }), fc.nat(), (oids, n) => {
        const plan = RebasePlan.fromCommits(oids.map((oid) => ({ oid, subject: 's' })));
        expect(plan.validate().ok).toBe(true);
        expect(plan.isPlain).toBe(true);
        const dropped = plan.drop(n % oids.length);
        expect(dropped.ok && dropped.value.validate().ok).toBe(true);
        expect(dropped.ok && dropped.value.commits().length).toBe(oids.length - 1);
      }),
    );
  });
});
