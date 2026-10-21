import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { unsafeRevspec } from '@git-averse/domain';
import { arb } from '@git-averse/testing';

import { fakeRewriteStack, scriptSettle } from './__fixtures__/fake-stack.js';
import { expandToolArgs } from './mergetool.js';
import { conflictKindOf, parseMergeTree, parseUnmerged } from './parse.js';
import { chooseCommentChar, renderTodo } from './todo.js';
import type { RebaseTodoItem, StageInfo } from './types.js';

const enc = new TextEncoder();
const modes = fc.constantFrom('100644', '100755', '120000', '160000');
const stageInfo: fc.Arbitrary<StageInfo> = fc.record({ mode: modes, oid: arb.oid() });

/** A conflicted path model: at least one of the three stages. */
const conflictModel = fc
  .record({
    base: fc.option(stageInfo, { nil: undefined }),
    ours: fc.option(stageInfo, { nil: undefined }),
    theirs: fc.option(stageInfo, { nil: undefined }),
  })
  .filter((s) => s.base !== undefined || s.ours !== undefined || s.theirs !== undefined);

const models = fc.uniqueArray(fc.tuple(arb.repoRelativePath(), conflictModel), {
  selector: ([p]) => p,
  maxLength: 12,
});

function stageRecords(
  path: string,
  m: { base?: StageInfo | undefined; ours?: StageInfo | undefined; theirs?: StageInfo | undefined },
): string {
  return (['base', 'ours', 'theirs'] as const)
    .map((k, i) => {
      const s = m[k];
      return s === undefined ? '' : `${s.mode} ${s.oid} ${String(i + 1)}\t${path}\0`;
    })
    .join('');
}

describe('parseUnmerged', () => {
  it('render∘parse is the identity on stage models (property)', () => {
    fc.assert(
      fc.property(models, (list) => {
        const bytes = enc.encode(list.map(([p, m]) => stageRecords(p, m)).join(''));
        const r = parseUnmerged(bytes);
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        expect(r.value.map((e) => e.path)).toEqual(list.map(([p]) => p));
        r.value.forEach((e, i) => {
          const m = list[i]?.[1];
          expect(e.kind).toBe(conflictKindOf(m ?? {}));
          expect(e.base).toEqual(m?.base);
          expect(e.ours).toEqual(m?.ours);
          expect(e.theirs).toEqual(m?.theirs);
          expect(e.pathLossy).toBe(false);
        });
      }),
    );
  });
});

describe('parseMergeTree', () => {
  const message = fc.record({
    paths: fc.array(arb.repoRelativePath(), { maxLength: 3 }),
    type: fc.stringMatching(/^[A-Za-z][A-Za-z ()/-]{0,20}$/),
    message: fc.stringMatching(/^[^\0\n][^\0]{0,40}$/).map((s) => s.replace(/\n+$/, '')),
  });

  it('render∘parse is the identity on previews (property)', () => {
    fc.assert(
      fc.property(arb.oid(), models, fc.array(message, { maxLength: 4 }), (tree, list, msgs) => {
        let out = `${tree}\0`;
        if (list.length > 0 || msgs.length > 0) {
          out += list.map(([p, m]) => stageRecords(p, m)).join('');
          out += '\0';
          for (const m of msgs) {
            out += `${String(m.paths.length)}\0${m.paths.map((p) => `${p}\0`).join('')}${m.type}\0${m.message}\n\0`;
          }
        }
        const r = parseMergeTree(enc.encode(out));
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        expect(r.value.tree).toBe(tree);
        expect(r.value.conflicts.map((c) => c.path)).toEqual(list.map(([p]) => p));
        expect(r.value.messages).toEqual(msgs);
      }),
    );
  });

  it('never throws on arbitrary bytes (property)', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (b) => {
        expect(() => parseMergeTree(b)).not.toThrow();
        expect(() => parseUnmerged(b)).not.toThrow();
      }),
    );
  });
});

describe('renderTodo', () => {
  const oid = arb.oid();
  const text = fc.string({ maxLength: 30 });
  const item: fc.Arbitrary<RebaseTodoItem> = fc.oneof(
    fc.record({ action: fc.constant('pick' as const), oid, subject: text }),
    fc.record({ action: fc.constant('reword' as const), oid, message: text.map((t) => `m ${t}`) }),
    fc.record({ action: fc.constant('edit' as const), oid }),
    fc.record({ action: fc.constant('drop' as const), oid }),
    fc.record({ action: fc.constant('squash' as const), oid }),
    fc.record({ action: fc.constant('fixup' as const), oid }),
    fc.record({ action: fc.constant('exec' as const), command: text }),
    fc.constant({ action: 'break' as const }),
  );

  it('one line per item; no subject or command can inject a line (property)', () => {
    fc.assert(
      fc.property(fc.array(item, { minLength: 1, maxLength: 15 }), (todo) => {
        const r = renderTodo(todo);
        if (!r.ok) {
          expect(r.error.code).toBe('InvalidArgument');
          return;
        }
        const lines = r.value.text.split('\n');
        expect(lines.pop()).toBe('');
        expect(lines).toHaveLength(todo.length);
        lines.forEach((line, i) => {
          const it2 = todo[i];
          expect(line.startsWith(it2?.action ?? '?')).toBe(true);
          if (it2 !== undefined && 'oid' in it2) expect(line.split(' ')).toContain(it2.oid);
        });
        for (const k of r.value.messages.keys()) {
          expect(todo.some((t) => 'oid' in t && t.oid === k)).toBe(true);
        }
      }),
    );
  });

  it('the chosen comment char starts no line of any message (property)', () => {
    fc.assert(
      fc.property(fc.array(fc.string({ maxLength: 60 }), { maxLength: 6 }), (messages) => {
        const c = chooseCommentChar(messages);
        if (!c.ok || c.value === undefined) return;
        const ch = c.value;
        for (const m of messages) {
          for (const line of m.split('\n')) expect(line.startsWith(ch)).toBe(false);
        }
      }),
    );
  });
});

describe('expandToolArgs', () => {
  it('leaves arguments without $ unchanged and never leaves a whole placeholder (property)', () => {
    const files = { BASE: '/b', LOCAL: '/l', REMOTE: '/r', MERGED: '/m' };
    fc.assert(
      fc.property(fc.array(fc.string({ maxLength: 20 })), (args) => {
        const out = expandToolArgs(args, files);
        args.forEach((a, i) => {
          if (!a.includes('$')) expect(out[i]).toBe(a);
          expect(out[i]).not.toMatch(/\$\{(?:BASE|LOCAL|REMOTE|MERGED)\}/);
        });
      }),
    );
  });
});

describe('merge argv', () => {
  it('any valid revision follows --end-of-options and never becomes an option (property)', async () => {
    await fc.assert(
      fc.asyncProperty(arb.branchName, async (name) => {
        const s = fakeRewriteStack();
        s.spawner.on(['merge']).stdout('Merge made\n');
        scriptSettle(s);
        await s.engine.merge.merge(s.repo, { source: unsafeRevspec(name), ff: 'no' });
        const argv = s.argvs()[0] ?? [];
        expect(argv.slice(-2)).toEqual(['--end-of-options', name]);
      }),
      { numRuns: 40 },
    );
  });
});
