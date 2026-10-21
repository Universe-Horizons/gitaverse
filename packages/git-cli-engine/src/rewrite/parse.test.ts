import { describe, expect, it } from 'vitest';

import { unsafeOid, unsafeRepoRelativePath } from '@git-averse/domain';

import { OID_A, OID_B, OID_C, unmergedRecord } from './__fixtures__/fake-stack.js';
import {
  conflictKindOf,
  entryTypeOf,
  groupStages,
  parseMergeTree,
  parseUnmerged,
} from './parse.js';

const enc = new TextEncoder();
const NUL = '\x00';
const bytes = (s: string): Uint8Array => enc.encode(s);

describe('conflictKindOf', () => {
  it.each([
    [{ base: 1 }, 'bothDeleted'],
    [{ ours: 1 }, 'addedByUs'],
    [{ base: 1, ours: 1 }, 'deletedByThem'],
    [{ theirs: 1 }, 'addedByThem'],
    [{ base: 1, theirs: 1 }, 'deletedByUs'],
    [{ ours: 1, theirs: 1 }, 'bothAdded'],
    [{ base: 1, ours: 1, theirs: 1 }, 'bothModified'],
    [{}, undefined],
  ] as const)('%j → %s', (stages, kind) => {
    expect(conflictKindOf(stages)).toBe(kind);
  });
});

describe('entryTypeOf', () => {
  it('submodule wins over symlink over file', () => {
    const s = (mode: string): { mode: string; oid: typeof OID_A } => ({ mode, oid: OID_A });
    expect(entryTypeOf([s('100644'), s('120000'), s('160000')])).toBe('submodule');
    expect(entryTypeOf([undefined, s('120000'), s('100755')])).toBe('symlink');
    expect(entryTypeOf([s('100644'), undefined, undefined])).toBe('file');
  });
});

describe('groupStages', () => {
  const e = (stage: number, path = 'f'): Parameters<typeof groupStages>[0][number] => ({
    path: unsafeRepoRelativePath(path),
    pathLossy: false,
    mode: '100644',
    oid: OID_A,
    stage,
  });
  it('refuses stage 0 and duplicate stages', () => {
    expect(groupStages([e(0)], 'x').ok).toBe(false);
    expect(groupStages([e(4)], 'x').ok).toBe(false);
    const dup = groupStages([e(2), e(2)], 'x');
    expect(dup.ok ? 'ok' : dup.error.code).toBe('ParseError');
  });
  it('keeps first-seen path order and groups interleaved stages', () => {
    const r = groupStages([e(3, 'b'), e(1, 'a'), e(1, 'b'), e(2, 'a')], 'x');
    expect(r.ok && r.value.map((c) => [c.path, c.kind])).toEqual([
      ['b', 'deletedByUs'],
      ['a', 'deletedByThem'],
    ]);
  });
});

describe('parseUnmerged', () => {
  it('parses empty output', () => {
    expect(parseUnmerged(new Uint8Array())).toEqual({ ok: true, value: [] });
  });

  it('parses paths with spaces, tabs, newlines and unicode', () => {
    const r = parseUnmerged(
      bytes(
        unmergedRecord('100644', OID_A, 2, 'a\tb\nc') + unmergedRecord('100755', OID_B, 3, 'ü ✓'),
      ),
    );
    expect(r.ok && r.value.map((c) => [c.path, c.kind, c.ours?.mode ?? c.theirs?.mode])).toEqual([
      ['a\tb\nc', 'addedByUs', '100644'],
      ['ü ✓', 'addedByThem', '100755'],
    ]);
  });

  it('marks invalid UTF-8 paths lossy', () => {
    const head = bytes(`100644 ${OID_A} 2\t`);
    const input = new Uint8Array([...head, 0x66, 0xff, 0x00]);
    const r = parseUnmerged(input);
    expect(r.ok && r.value[0]?.pathLossy).toBe(true);
  });

  it('reads sha256 ids', () => {
    const oid = 'e'.repeat(64);
    const r = parseUnmerged(bytes(unmergedRecord('100644', oid, 1, 'f')));
    expect(r.ok && r.value[0]?.base?.oid).toBe(oid);
  });

  it.each([
    ['no stage', `100644 ${OID_A}\tf${NUL}`],
    ['stage 0', unmergedRecord('100644', OID_A, 0 as never, 'f')],
    ['unterminated', `100644 ${OID_A} 1\tf`],
    [
      'duplicate',
      unmergedRecord('100644', OID_A, 1, 'f') + unmergedRecord('100644', OID_B, 1, 'f'),
    ],
    ['plain ls-files', `f${NUL}`],
  ])('refuses %s', (_name, input) => {
    const r = parseUnmerged(bytes(input));
    expect(r.ok ? 'ok' : r.error.code).toBe('ParseError');
  });
});

describe('parseMergeTree', () => {
  it('parses a clean result', () => {
    expect(parseMergeTree(bytes(`${OID_A}${NUL}`))).toEqual({
      ok: true,
      value: { tree: OID_A, conflicts: [], messages: [] },
    });
  });

  it('parses messages without conflicted entries', () => {
    const r = parseMergeTree(
      bytes(`${OID_A}${NUL}${NUL}2${NUL}a${NUL}b${NUL}Auto-merging${NUL}Auto-merging a\n${NUL}`),
    );
    expect(r).toEqual({
      ok: true,
      value: {
        tree: OID_A,
        conflicts: [],
        messages: [{ paths: ['a', 'b'], type: 'Auto-merging', message: 'Auto-merging a' }],
      },
    });
  });

  it('parses entries, messages with zero paths, and trailing advice', () => {
    const input =
      `${OID_A}${NUL}100644 ${OID_B} 1\tdír/f${NUL}120000 ${OID_C} 2\tdír/f${NUL}${NUL}` +
      `0${NUL}INFO${NUL}just info${NUL}1${NUL}dír/f${NUL}CONFLICT (x)${NUL}text${NUL}` +
      'advice line 1\nadvice line 2\n';
    const r = parseMergeTree(bytes(input));
    expect(r).toEqual({
      ok: true,
      value: {
        tree: OID_A,
        conflicts: [
          {
            path: 'dír/f',
            pathLossy: false,
            kind: 'deletedByThem',
            type: 'symlink',
            base: { mode: '100644', oid: OID_B },
            ours: { mode: '120000', oid: OID_C },
          },
        ],
        messages: [
          { paths: [], type: 'INFO', message: 'just info' },
          { paths: ['dír/f'], type: 'CONFLICT (x)', message: 'text' },
          { paths: [], type: 'note', message: 'advice line 1\nadvice line 2' },
        ],
      },
    });
  });

  it('marks an invalid UTF-8 path lossy', () => {
    const head = bytes(`${OID_A}${NUL}100644 ${OID_B} 3\t`);
    const r = parseMergeTree(new Uint8Array([...head, 0x61, 0xfe, 0, 0]));
    expect(r.ok && r.value.conflicts[0]?.pathLossy).toBe(true);
  });

  it.each([
    ['empty', ''],
    ['no NUL after the tree', OID_A],
    ['bad tree', `xyz${NUL}`],
    ['bad entry', `${OID_A}${NUL}nonsense${NUL}${NUL}`],
    ['entry without tab', `${OID_A}${NUL}100644 ${OID_B} 1${NUL}${NUL}`],
    ['stage 0 entry', `${OID_A}${NUL}100644 ${OID_B} 0\tf${NUL}${NUL}`],
    ['bad entry path', `${OID_A}${NUL}100644 ${OID_B} 1\t/abs${NUL}${NUL}`],
    ['duplicate stage', `${OID_A}${NUL}100644 ${OID_B} 1\tf${NUL}100644 ${OID_B} 1\tf${NUL}${NUL}`],
    ['truncated message', `${OID_A}${NUL}${NUL}2${NUL}a${NUL}`],
    ['bad message path', `${OID_A}${NUL}${NUL}1${NUL}../x${NUL}T${NUL}m${NUL}`],
  ])('refuses %s', (_name, input) => {
    const r = parseMergeTree(bytes(input));
    expect(r.ok ? 'ok' : r.error.code).toBe('ParseError');
  });

  it('accepts sha256 trees', () => {
    const tree = unsafeOid('f'.repeat(64));
    expect(parseMergeTree(bytes(`${tree}${NUL}`))).toEqual({
      ok: true,
      value: { tree, conflicts: [], messages: [] },
    });
  });
});
