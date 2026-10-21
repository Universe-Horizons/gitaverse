/** Property tests of the wire schemas and DTO helpers. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { RebasePlan } from '@git-averse/application';

import { rewriteDto } from './dto.js';
import { hasControl, planEntrySchema, rewriteSchemas } from './schemas.js';

const m = rewriteSchemas.methods;
const repoId = 'r-1';

const badChar = fc.constantFrom('\0', '\n', '\r', '\t', '\x01', '\x1f', '\x7f');

describe('revision schemas', () => {
  it('accept every control-free revision that does not start with a dash', () => {
    fc.assert(
      fc.property(
        fc
          .string({ minLength: 1, maxLength: 1024, unit: 'binary' })
          .filter((s) => !hasControl(s) && !s.startsWith('-')),
        (source) => m['merge.run'].params.safeParse({ repoId, source }).success,
      ),
    );
  });

  it('refuse every revision with a leading dash or a control character', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 40 }),
        badChar,
        fc.string({ maxLength: 40 }),
        fc.boolean(),
        (a, bad, b, leading) => {
          const source = leading ? `-${a}${b}` : `${a}${bad}${b}`;
          return !m['merge.run'].params.safeParse({ repoId, source }).success;
        },
      ),
    );
  });

  it('refuse a control character in any path of a path list', () => {
    fc.assert(
      fc.property(
        fc.array(fc.string({ minLength: 1, maxLength: 20 }), { maxLength: 5 }),
        badChar,
        (xs, bad) => {
          fc.pre(xs.every((s) => !hasControl(s)));
          const paths = [...xs, `p${bad}q`];
          return !m['conflicts.markResolved'].params.safeParse({ repoId, paths }).success;
        },
      ),
    );
  });
});

const hex = fc.stringMatching(/^[0-9a-f]{40}$/);
const subject = fc.string({ maxLength: 40 }).filter((s) => !hasControl(s));
const entry = fc.oneof(
  fc.record({
    action: fc.constantFrom('pick', 'reword', 'edit', 'squash', 'fixup', 'drop'),
    oid: hex,
    subject: fc.option(subject, { nil: undefined }),
  }),
  fc.record({ action: fc.constant('exec'), command: fc.stringMatching(/^[a-z][a-z0-9 -]{0,30}$/) }),
  fc.record({ action: fc.constant('break') }),
);

describe('plan entries', () => {
  it('survive the schema, the plan and the DTO unchanged (modulo undefined members)', () => {
    fc.assert(
      fc.property(fc.array(entry, { minLength: 1, maxLength: 12 }), (raw) => {
        const clean = raw.map((e) =>
          Object.fromEntries(Object.entries(e).filter(([, v]) => v !== undefined)),
        );
        for (const e of clean) expect(planEntrySchema.safeParse(e).success).toBe(true);
        const plan = RebasePlan.of(clean as never);
        const wire = plan.entries.map(rewriteDto.planEntry);
        for (const e of wire) expect(planEntrySchema.safeParse(e).success).toBe(true);
        const again = RebasePlan.of(wire);
        expect(again.entries).toEqual(plan.entries);
      }),
    );
  });

  it('the todo of a dto plan parses back to the same entries', () => {
    fc.assert(
      fc.property(fc.array(entry, { minLength: 1, maxLength: 12 }), (raw) => {
        const clean = raw.map((e) =>
          Object.fromEntries(Object.entries(e).filter(([, v]) => v !== undefined)),
        );
        const plan = RebasePlan.of(clean as never);
        const dto = rewriteDto.plan(plan);
        const back = RebasePlan.fromTodo(dto.todo);
        expect(back.ok).toBe(true);
        if (back.ok) expect(back.value.entries).toEqual(plan.entries);
      }),
    );
  });
});
