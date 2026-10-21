/** `RebasePlan`: building, editing, validation, todo rendering and parsing. */
import { describe, expect, it } from 'vitest';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { RebasePlan, isCommitEntry, oneLine, planMessagePrefix } from './plan.js';
import type { PlanEntry } from './types.js';

const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const C = 'c'.repeat(40);
const D = 'd'.repeat(40);

const picks = () =>
  RebasePlan.fromCommits(
    [
      { oid: A, subject: 'first' },
      { oid: B, subject: 'second' },
      { oid: C, subject: 'third' },
    ],
    { upstream: 'main' },
  );

describe('building and editing', () => {
  it('fromCommits makes a plain pick list that remembers its range', () => {
    const p = picks();
    expect(p.entries).toEqual([
      { action: 'pick', oid: A, subject: 'first' },
      { action: 'pick', oid: B, subject: 'second' },
      { action: 'pick', oid: C, subject: 'third' },
    ]);
    expect(p.range).toEqual({ upstream: 'main' });
    expect(p.original).toEqual([A, B, C]);
    expect(p.isPlain).toBe(true);
    expect(p.commits()).toEqual([A, B, C]);
    expect(Object.isFrozen(p.entries)).toBe(true);
  });

  it('every edit returns a new plan and leaves the old one unchanged', () => {
    const p = picks();
    const q = expectOk(p.drop(1));
    expect(p.entries[1]?.action).toBe('pick');
    expect(q.entries[1]?.action).toBe('drop');
    expect(q.isPlain).toBe(false);
    expect(q.commits()).toEqual([A, C]);
    expect(q.range).toEqual(p.range);
  });

  it('moves items (reorder) and reports out-of-range indices', () => {
    const p = picks();
    expect(expectOk(p.move(2, 0)).commits()).toEqual([C, A, B]);
    expect(expectOk(p.move(0, 2)).commits()).toEqual([B, C, A]);
    expect(expectOk(p.move(1, 1)).isPlain).toBe(true);
    expectErr(p.move(3, 0), 'InvalidArgument');
    expectErr(p.move(0, -1), 'InvalidArgument');
    expectErr(p.move(0.5, 1), 'InvalidArgument');
    expect(expectOk(p.move(2, 0)).isPlain).toBe(false);
  });

  it('sets actions; messages survive only on actions that carry them', () => {
    const p = expectOk(picks().reword(1, 'New\n'));
    expect(p.entries[1]).toEqual({ action: 'reword', oid: B, subject: 'second', message: 'New\n' });
    expect(expectOk(p.setAction(1, 'squash')).entries[1]).toEqual({
      action: 'squash',
      oid: B,
      subject: 'second',
      message: 'New\n',
    });
    expect(expectOk(p.pick(1)).entries[1]).toEqual({ action: 'pick', oid: B, subject: 'second' });
    expect(expectOk(p.edit(1)).entries[1]).toEqual({ action: 'edit', oid: B, subject: 'second' });
    const f = expectOk(picks().fixup(1, { keepMessage: true }));
    expect(f.entries[1]).toEqual({
      action: 'fixup',
      oid: B,
      subject: 'second',
      fixupMessage: 'use',
    });
    expect(expectOk(f.setAction(1, 'fixup')).entries[1]).toMatchObject({ fixupMessage: 'use' });
    expect(expectOk(f.setAction(1, 'squash')).entries[1]).not.toHaveProperty('fixupMessage');
    expect(expectOk(picks().fixup(1, { message: 'M\n' })).entries[1]).toMatchObject({
      message: 'M\n',
    });
    expect(expectOk(picks().squash(1)).entries[1]).not.toHaveProperty('message');
  });

  it('inserts and removes items; editing a non-commit item is refused', () => {
    const p = expectOk(picks().insert(3, { action: 'exec', command: '  make test  ' }));
    expect(p.entries[3]).toEqual({ action: 'exec', command: 'make test' });
    expectErr(p.reword(3, 'x'), 'InvalidArgument');
    expectErr(picks().insert(4, { action: 'break' }), 'InvalidArgument');
    expectErr(picks().insert(-1, { action: 'break' }), 'InvalidArgument');
    expect(expectOk(p.remove(3)).equals(picks())).toBe(true);
    expectErr(p.remove(9), 'InvalidArgument');
    expect(expectOk(picks().insert(0, { action: 'break' })).entries[0]).toEqual({
      action: 'break',
    });
  });

  it('normalises subjects to one trimmed line and ids to lower case', () => {
    const p = RebasePlan.of([
      { action: 'pick', oid: A.toUpperCase(), subject: '  multi\nline\tsubject \r\n' },
      { action: 'pick', oid: B, subject: '   ' },
      { action: 'merge', heads: ['x'], original: C.toUpperCase() },
    ]);
    expect(p.entries[0]).toEqual({ action: 'pick', oid: A, subject: 'multi line\tsubject' });
    expect(p.entries[1]).toEqual({ action: 'pick', oid: B });
    expect(p.entries[2]).toEqual({ action: 'merge', heads: ['x'], original: C });
    expect(oneLine('\u0000a\u0007b\n')).toBe('a b');
    expect(isCommitEntry({ action: 'break' })).toBe(false);
  });

  it('isPlain needs the original order, all picks and no messages', () => {
    expect(RebasePlan.of(picks().entries).isPlain).toBe(false);
    expect(expectOk(picks().remove(2)).isPlain).toBe(false);
    expect(picks().withRange({ root: true }).isPlain).toBe(true);
    expect(picks().withRange({ root: true }).range).toEqual({ root: true });
    expect(expectOk(picks().fixup(1)).isPlain).toBe(false);
  });

  it('equals compares items only', () => {
    expect(picks().equals(RebasePlan.of(picks().entries, { root: true }))).toBe(true);
    expect(picks().equals(expectOk(picks().drop(0)))).toBe(false);
    expect(picks().equals(expectOk(picks().remove(0)))).toBe(false);
  });
});

describe('validate', () => {
  const invalid = (entries: PlanEntry[], key: string) => {
    const e = expectErr(RebasePlan.of(entries).validate(), 'InvalidArgument');
    expect(e.message.key).toBe(`rewrite.plan.${key}`);
    return e;
  };

  it('accepts the plans git accepts', () => {
    const p = RebasePlan.of([
      { action: 'pick', oid: A },
      { action: 'squash', oid: B },
      { action: 'fixup', oid: C, message: 'Group\n' },
      { action: 'exec', command: 'npm test' },
      { action: 'break' },
      { action: 'label', label: 'onto' },
      { action: 'reset', label: 'onto' },
      { action: 'fixup', oid: D, fixupMessage: 'use' },
      { action: 'merge', heads: ['onto'], original: A, message: 'Merge\n' },
      { action: 'update-ref', ref: 'refs/heads/stacked' },
      { action: 'reword', oid: D, message: 'R\n' },
    ]);
    expect(expectOk(p.validate())).toBe(p);
  });

  it('refuses an empty plan', () => {
    invalid([], 'empty');
  });

  it('refuses abbreviated ids', () => {
    invalid([{ action: 'pick', oid: 'abc1234' }], 'oid');
    invalid([{ action: 'merge', heads: ['x'], original: 'abc' }], 'oid');
  });

  it('refuses squash/fixup without an earlier commit (also after only drops)', () => {
    invalid([{ action: 'squash', oid: A }], 'squashFirst');
    invalid(
      [
        { action: 'drop', oid: A },
        { action: 'fixup', oid: B },
      ],
      'squashFirst',
    );
    expectOk(
      RebasePlan.of([
        { action: 'reset', label: 'onto' },
        { action: 'fixup', oid: B },
      ]).validate(),
    );
  });

  it('enforces message rules', () => {
    invalid([{ action: 'reword', oid: A }], 'rewordMessage');
    invalid([{ action: 'pick', oid: A, message: 'x' }], 'messageNotAllowed');
    invalid(
      [
        { action: 'pick', oid: A },
        { action: 'squash', oid: B, message: 'not last' },
        { action: 'squash', oid: C },
      ],
      'messageNotAllowed',
    );
    invalid(
      [
        { action: 'pick', oid: A },
        { action: 'fixup', oid: B, message: 'x', fixupMessage: 'use' },
      ],
      'fixupMessage',
    );
    invalid([{ action: 'pick', oid: A, fixupMessage: 'use' }], 'fixupOnly');
    invalid([{ action: 'reword', oid: A, message: '  \n ' }], 'messageEmpty');
    invalid([{ action: 'reword', oid: A, message: 'a\u0000b' }], 'messageNul');
    invalid(
      [
        { action: 'reword', oid: A, message: 'one' },
        { action: 'reword', oid: A, message: 'two' },
      ],
      'duplicateMessage',
    );
    invalid([{ action: 'merge', heads: ['x'], message: 'm' }], 'mergeMessage');
    invalid(
      [
        { action: 'reword', oid: A, message: 'one' },
        { action: 'merge', heads: ['x'], original: A, message: 'two' },
      ],
      'duplicateMessage',
    );
    invalid([{ action: 'merge', heads: ['x'], original: A, message: '' }], 'messageEmpty');
  });

  it('enforces exec, label and ref rules', () => {
    invalid([{ action: 'exec', command: '   ' }], 'exec');
    invalid([{ action: 'exec', command: 'a\nb' }], 'exec');
    invalid([{ action: 'label', label: 'has space' }], 'label');
    invalid([{ action: 'reset', label: 'x#y' }], 'label');
    invalid([{ action: 'label', label: '' }], 'label');
    invalid([{ action: 'merge', heads: [] }], 'mergeHeads');
    invalid([{ action: 'merge', heads: ['a..b'] }], 'mergeHeads');
    invalid([{ action: 'update-ref', ref: 'heads/x' }], 'updateRef');
    invalid([{ action: 'update-ref', ref: 'refs/heads/a..b' }], 'updateRef');
  });

  it('names the item in the error', () => {
    const e = invalid(
      [
        { action: 'pick', oid: A },
        { action: 'reword', oid: B },
      ],
      'rewordMessage',
    );
    expect(e.details['item']).toBe(1);
  });
});

describe('toTodo', () => {
  it('renders git todo lines with full ids and message comments', () => {
    const p = RebasePlan.of([
      { action: 'pick', oid: A, subject: 'first' },
      { action: 'reword', oid: B, subject: 'second', message: 'New "msg"\nbody ✓\n' },
      { action: 'fixup', oid: C, fixupMessage: 'use' },
      { action: 'fixup', oid: D, message: 'Group\n' },
      { action: 'exec', command: 'make test' },
      { action: 'break' },
      { action: 'label', label: 'onto' },
      { action: 'reset', label: 'onto' },
      { action: 'merge', heads: ['x', 'y'] },
      { action: 'merge', heads: ['x'], original: A },
      { action: 'merge', heads: ['x'], original: B, message: 'Merged\n' },
      { action: 'update-ref', ref: 'refs/heads/s' },
      { action: 'drop', oid: C, subject: 'gone' },
      { action: 'edit', oid: D },
    ]);
    expect(p.toTodo()).toBe(
      [
        `pick ${A} first`,
        `reword ${B} second`,
        `${planMessagePrefix}"New \\"msg\\"\\nbody ✓\\n"`,
        `fixup -C ${C}`,
        `fixup -c ${D}`,
        `${planMessagePrefix}"Group\\n"`,
        'exec make test',
        'break',
        'label onto',
        'reset onto',
        'merge x y',
        `merge -C ${A} x`,
        `merge -c ${B} x`,
        `${planMessagePrefix}"Merged\\n"`,
        'update-ref refs/heads/s',
        `drop ${C} gone`,
        `edit ${D}`,
        '',
      ].join('\n'),
    );
    expect(RebasePlan.of([]).toTodo()).toBe('');
  });
});

describe('fromTodo', () => {
  it('parses git syntax: short commands, comments, noop, CRLF, blank lines', () => {
    const text = [
      '# Rebase 1234..5678 onto 1234 (3 commands)',
      `p ${A} first`,
      '',
      `  r ${B} second subject`,
      `s ${C}`,
      `f -C ${D} fixed`,
      `x  echo hi && echo there`,
      'b',
      'l onto',
      't onto',
      `m -C ${A} onto # Merge branch`,
      'u refs/heads/stacked',
      `d ${C}`,
      `e ${D}`,
      'noop',
      '#   a comment',
    ].join('\r\n');
    const p = expectOk(RebasePlan.fromTodo(text, { range: { upstream: 'x' } }));
    expect(p.range).toEqual({ upstream: 'x' });
    expect(p.entries).toEqual([
      { action: 'pick', oid: A, subject: 'first' },
      { action: 'reword', oid: B, subject: 'second subject' },
      { action: 'squash', oid: C },
      { action: 'fixup', oid: D, subject: 'fixed', fixupMessage: 'use' },
      { action: 'exec', command: 'echo hi && echo there' },
      { action: 'break' },
      { action: 'label', label: 'onto' },
      { action: 'reset', label: 'onto' },
      { action: 'merge', heads: ['onto'], original: A },
      { action: 'update-ref', ref: 'refs/heads/stacked' },
      { action: 'drop', oid: C },
      { action: 'edit', oid: D },
    ]);
  });

  it('reads message comments back onto their item', () => {
    const text = [
      `reword ${A} s`,
      `${planMessagePrefix}"line 1\\nline 2 ✓\\n"`,
      `fixup -c ${B}`,
      `${planMessagePrefix}"Fixed\\n"`,
      `merge -c ${C} x`,
      `${planMessagePrefix}"Merge msg"`,
    ].join('\n');
    const p = expectOk(RebasePlan.fromTodo(text));
    expect(p.entries).toEqual([
      { action: 'reword', oid: A, subject: 's', message: 'line 1\nline 2 ✓\n' },
      { action: 'fixup', oid: B, message: 'Fixed\n' },
      { action: 'merge', heads: ['x'], original: C, message: 'Merge msg' },
    ]);
  });

  it('expands abbreviated ids through `expand`', () => {
    const p = expectOk(
      RebasePlan.fromTodo('pick aaaaaaa one\npick BBBB two\n', {
        expand: (prefix) => [A, B].find((o) => o.startsWith(prefix)),
      }),
    );
    expect(p.commits()).toEqual([A, B]);
  });

  it('reports the line of every kind of error', () => {
    const line = (text: string, key: string, at: number) => {
      const e = expectErr(RebasePlan.fromTodo(text), 'InvalidArgument');
      expect(e.message.key).toBe(`rewrite.plan.${key}`);
      expect(e.details['line']).toBe(at);
    };
    line('pick', 'todoOid', 1);
    line(`pick ${A}\npick zzz`, 'todoOid', 2);
    line('pick abcdef1', 'todoAbbrev', 1);
    line('frobnicate x', 'todoCommand', 1);
    line('exec   ', 'todoExec', 1);
    line('label', 'todoLabel', 1);
    line('reset a#b', 'todoLabel', 1);
    line('merge', 'todoMerge', 1);
    line('merge -C', 'todoOid', 1);
    line('merge a..b', 'todoLabel', 1);
    line('update-ref heads/x', 'todoRef', 1);
    line(`${planMessagePrefix}"orphan"`, 'todoMessage', 1);
    line(`pick ${A}\n${planMessagePrefix}not json`, 'todoMessage', 2);
    line(`pick ${A}\n${planMessagePrefix}42`, 'todoMessage', 2);
    line(`exec x\n${planMessagePrefix}"m"`, 'todoMessage', 2);
    line(`merge x\n${planMessagePrefix}"m"`, 'todoMessage', 2);
    line(`pick ${A}\nbreak\n${planMessagePrefix}"m"`, 'todoMessage', 3);
  });

  it('an expander answering garbage is an unknown abbreviation', () => {
    const e = expectErr(RebasePlan.fromTodo('pick abcd', { expand: () => 'nope' }));
    expect(e.message.key).toBe('rewrite.plan.todoAbbrev');
  });

  it('round-trips a plan through its todo text', () => {
    const p = RebasePlan.of([
      { action: 'pick', oid: A, subject: 'a # not a comment' },
      { action: 'squash', oid: B, message: '# starts with hash\n\nbody' },
      { action: 'exec', command: 'echo "# in exec"' },
      { action: 'merge', heads: ['l1', 'l2'], original: C, message: 'm' },
    ]);
    expect(expectOk(RebasePlan.fromTodo(p.toTodo())).equals(p)).toBe(true);
  });
});
