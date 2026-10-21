import { describe, expect, it } from 'vitest';

import { unsafeRefName, type Oid } from '@git-averse/domain';

import { OID_A, OID_B, OID_C } from './__fixtures__/fake-stack.js';
import { chooseCommentChar, normaliseMessage, renderTodo } from './todo.js';
import type { RebaseTodo } from './types.js';

function text(todo: RebaseTodo): string {
  const r = renderTodo(todo);
  if (!r.ok) throw new Error(r.error.message.key);
  return r.value.text;
}

function errorKey(todo: unknown): string {
  const r = renderTodo(todo as RebaseTodo);
  return r.ok ? 'ok' : r.error.message.key;
}

describe('renderTodo', () => {
  it('renders every action with full ids, one line each', () => {
    expect(
      text([
        { action: 'label', label: 'onto' },
        { action: 'reset', label: 'onto' },
        { action: 'pick', oid: OID_A, subject: 'first\nline two\tand\u0007bell' },
        { action: 'reword', oid: OID_B, message: 'new' },
        { action: 'edit', oid: OID_C },
        { action: 'squash', oid: OID_A },
        { action: 'fixup', oid: OID_B },
        { action: 'fixup', oid: OID_C, fixupMessage: 'use' },
        { action: 'drop', oid: OID_A },
        { action: 'exec', command: '  make test  ' },
        { action: 'break' },
        { action: 'label', label: 'feat/x-1' },
        { action: 'merge', heads: ['feat/x-1'], original: OID_A },
        { action: 'merge', heads: ['a', 'b'] },
        { action: 'update-ref', ref: unsafeRefName('refs/heads/x') },
      ]),
    ).toBe(
      [
        'label onto',
        'reset onto',
        `pick ${OID_A} first line two\tand bell`,
        `reword ${OID_B}`,
        `edit ${OID_C}`,
        `squash ${OID_A}`,
        `fixup ${OID_B}`,
        `fixup -C ${OID_C}`,
        `drop ${OID_A}`,
        'exec make test',
        'break',
        'label feat/x-1',
        `merge -C ${OID_A} feat/x-1`,
        'merge a b',
        'update-ref refs/heads/x',
        '',
      ].join('\n'),
    );
  });

  it('collects messages: reword, squash group end (fixup -c), merge -c', () => {
    const r = renderTodo([
      { action: 'pick', oid: OID_A },
      { action: 'squash', oid: OID_B },
      { action: 'fixup', oid: OID_C, message: 'group\r\nmessage' },
      { action: 'reword', oid: 'd'.repeat(40) as Oid, message: 'r\n' },
      { action: 'merge', heads: ['x'], original: 'e'.repeat(40) as Oid, message: 'm' },
    ]);
    expect(r.ok && r.value.text.split('\n')[2]).toBe(`fixup -c ${OID_C}`);
    expect(r.ok && r.value.text.split('\n')[4]).toBe(`merge -c ${'e'.repeat(40)} x`);
    expect(r.ok && [...r.value.messages]).toEqual([
      [OID_C, 'group\nmessage\n'],
      ['d'.repeat(40), 'r\n'],
      ['e'.repeat(40), 'm\n'],
    ]);
  });

  it.each<[string, unknown, string]>([
    ['empty', [], 'empty'],
    ['not an array', 'pick', 'empty'],
    ['bad oid', [{ action: 'pick', oid: 'abc' }], 'oid'],
    ['non-string oid', [{ action: 'pick', oid: 5 }], 'oid'],
    ['squash first', [{ action: 'squash', oid: OID_A }], 'squashFirst'],
    [
      'fixup after drop only',
      [
        { action: 'drop', oid: OID_A },
        { action: 'fixup', oid: OID_B },
      ],
      'squashFirst',
    ],
    ['reword without message', [{ action: 'reword', oid: OID_A }], 'rewordMessage'],
    ['message on pick', [{ action: 'pick', oid: OID_A, message: 'm' }], 'messageNotAllowed'],
    [
      'message mid group',
      [
        { action: 'pick', oid: OID_A },
        { action: 'squash', oid: OID_B, message: 'm' },
        { action: 'squash', oid: OID_C },
      ],
      'messageNotAllowed',
    ],
    [
      'fixup keep and set',
      [
        { action: 'pick', oid: OID_A },
        { action: 'fixup', oid: OID_B, fixupMessage: 'use', message: 'm' },
      ],
      'fixupMessage',
    ],
    ['fixupMessage on pick', [{ action: 'pick', oid: OID_A, fixupMessage: 'use' }], 'fixupOnly'],
    ['empty message', [{ action: 'reword', oid: OID_A, message: ' \n ' }], 'messageEmpty'],
    ['NUL message', [{ action: 'reword', oid: OID_A, message: 'a\0b' }], 'messageNul'],
    ['non-string message', [{ action: 'reword', oid: OID_A, message: 3 }], 'messageNul'],
    [
      'two messages for one commit',
      [
        { action: 'reword', oid: OID_A, message: 'a' },
        { action: 'reword', oid: OID_A, message: 'b' },
      ],
      'duplicateMessage',
    ],
    ['empty exec', [{ action: 'exec', command: '  ' }], 'exec'],
    ['multi-line exec', [{ action: 'exec', command: 'a\nb' }], 'exec'],
    ['non-string exec', [{ action: 'exec', command: 1 }], 'exec'],
    ['label with space', [{ action: 'label', label: 'a b' }], 'label'],
    ['label with hash', [{ action: 'label', label: 'a#b' }], 'label'],
    ['label invalid ref', [{ action: 'reset', label: 'a..b' }], 'label'],
    ['empty label', [{ action: 'label', label: '' }], 'label'],
    ['merge without heads', [{ action: 'merge', heads: [] }], 'mergeHeads'],
    ['merge heads not array', [{ action: 'merge', heads: 'x' }], 'mergeHeads'],
    ['merge bad head', [{ action: 'merge', heads: ['a b'] }], 'label'],
    ['merge bad original', [{ action: 'merge', heads: ['a'], original: 'x' }], 'oid'],
    [
      'merge message without original',
      [{ action: 'merge', heads: ['a'], message: 'm' }],
      'mergeMessage',
    ],
    [
      'merge empty message',
      [{ action: 'merge', heads: ['a'], original: OID_A, message: '' }],
      'messageEmpty',
    ],
    [
      'merge duplicate message',
      [
        { action: 'reword', oid: OID_A, message: 'a' },
        { action: 'merge', heads: ['a'], original: OID_A, message: 'm' },
      ],
      'duplicateMessage',
    ],
    ['update-ref short name', [{ action: 'update-ref', ref: 'main' }], 'updateRef'],
    ['update-ref invalid', [{ action: 'update-ref', ref: 'refs/heads/a..b' }], 'updateRef'],
    ['update-ref non-string', [{ action: 'update-ref', ref: 1 }], 'updateRef'],
    ['unknown action', [{ action: 'noop' }], 'action'],
  ])('refuses %s', (_name, todo, key) => {
    expect(errorKey(todo)).toBe(`error.rewrite.todo.${key}`);
  });

  it('a reset gives later squashes a base; holes in the array are skipped', () => {
    expect(
      text([
        { action: 'reset', label: 'onto' },
        { action: 'squash', oid: OID_A },
      ]),
    ).toBe(`reset onto\nsquash ${OID_A}\n`);
    // eslint-disable-next-line no-sparse-arrays
    const sparse = [{ action: 'pick', oid: OID_A }, , { action: 'break' }] as unknown as RebaseTodo;
    expect(text(sparse)).toBe(`pick ${OID_A}\nbreak\n`);
  });
});

describe('chooseCommentChar', () => {
  it('keeps git default without messages and picks the first free candidate', () => {
    expect(chooseCommentChar([])).toEqual({ ok: true, value: undefined });
    expect(chooseCommentChar(['plain\n'])).toEqual({ ok: true, value: '#' });
    expect(chooseCommentChar(['#1\n', 'x\n;y\n'])).toEqual({ ok: true, value: '%' });
    expect(chooseCommentChar([' #indented is safe\n'])).toEqual({ ok: true, value: '#' });
  });
});

describe('normaliseMessage', () => {
  it('uses LF and ends with one LF', () => {
    expect(normaliseMessage('a\r\nb\rc')).toBe('a\nb\nc\n');
    expect(normaliseMessage('a\n')).toBe('a\n');
  });
});
