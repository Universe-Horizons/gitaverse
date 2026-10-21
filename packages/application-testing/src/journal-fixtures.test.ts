import { describe, expect, it } from 'vitest';

import { journalFixtures, journalSchemaVersion, parseJournalLines } from './journal-fixtures.js';

describe('journalFixtures', () => {
  it.each(Object.entries(journalFixtures))('%s parses under the current schema', (_name, lines) => {
    const r = parseJournalLines(lines);
    expect(r.ok).toBe(true);
    if (r.ok) {
      expect(r.value[0]?.kind).toBe('header');
      expect(r.value.every((l) => l.v === journalSchemaVersion)).toBe(true);
    }
  });

  it('has the documented scenarios', () => {
    expect(Object.keys(journalFixtures).sort()).toEqual(
      ['empty', 'single', 'torn-last-line', 'undo-redo', 'unicode-and-spaces'].sort(),
    );
  });

  it('keeps unicode, quotes and newlines of parameters intact', () => {
    const r = parseJournalLines(journalFixtures['unicode-and-spaces'] ?? []);
    expect(r.ok && r.value[1]).toMatchObject({
      kind: 'entry',
      params: { message: 'Änderung \u{1F600} "quoted"\nsecond line' },
    });
    expect(r.ok && r.value[0]).toMatchObject({ worktree: 'wt with space' });
  });

  it('drops a torn last line, as readLines does', () => {
    const r = parseJournalLines(journalFixtures['torn-last-line'] ?? []);
    expect(r.ok && r.value.map((l) => l.kind)).toEqual(['header', 'entry']);
  });

  it('drops a torn last line even when blank lines follow it', () => {
    const torn = [...(journalFixtures['torn-last-line'] ?? []), '', '  '];
    const r = parseJournalLines(torn);
    expect(r.ok && r.value.map((l) => l.kind)).toEqual(['header', 'entry']);
  });

  it('every line of every fixture is one physical line of JSON (no raw newlines)', () => {
    for (const lines of Object.values(journalFixtures)) {
      for (const l of lines) expect(l.includes('\n')).toBe(false);
    }
  });

  it('records undone and redone markers in order', () => {
    const r = parseJournalLines(journalFixtures['undo-redo'] ?? []);
    expect(r.ok && r.value.map((l) => l.kind)).toEqual([
      'header',
      'entry',
      'entry',
      'undone',
      'redone',
    ]);
  });
});

describe('parseJournalLines errors', () => {
  const header = journalFixtures['empty']?.[0] ?? '';
  const entry = journalFixtures['single']?.[1] ?? '';

  const code = (lines: string[]) => {
    const r = parseJournalLines(lines);
    return r.ok ? 'ok' : r.error.code;
  };

  it('accepts an empty file and blank lines', () => {
    expect(parseJournalLines([])).toEqual({ ok: true, value: [] });
    expect(code([header, '', '  ', entry])).toBe('ok');
  });

  it.each([
    ['entry before header', [entry]],
    ['second header', [header, header]],
    ['garbage in the middle', [header, 'not json', entry]],
    ['array line', [header, '[1]']],
    ['null line', [header, 'null']],
    ['wrong version', [header, '{"v":2,"kind":"undone","id":"a","at":1}']],
    ['unknown kind', [header, '{"v":1,"kind":"weird"}']],
    ['header without repo', ['{"v":1,"kind":"header","worktree":"m"}']],
    ['entry without snapshot', [header, '{"v":1,"kind":"entry","id":"a","at":1,"type":"t"}']],
    [
      'entry with bad touches',
      [
        header,
        '{"v":1,"kind":"entry","id":"a","at":1,"type":"t","snapshot":"s","touches":[1],"description":{"key":"k","fallback":"f"}}',
      ],
    ],
    [
      'entry without description',
      [header, '{"v":1,"kind":"entry","id":"a","at":1,"type":"t","snapshot":"s","touches":[]}'],
    ],
    ['marker without id', [header, '{"v":1,"kind":"undone","at":1}']],
    ['marker with NaN-like at', [header, '{"v":1,"kind":"redone","id":"a","at":"1"}']],
  ])('rejects %s with ParseError', (_name, lines) => {
    expect(code(lines)).toBe('ParseError');
  });

  it('reports the 1-based line number', () => {
    const r = parseJournalLines([header, 'garbage', entry]);
    expect(!r.ok && r.error.message.params).toEqual({ line: 2 });
  });
});

describe('parseJournalLines round trip', () => {
  it('is stable under re-serialisation of every parsed fixture', () => {
    for (const lines of Object.values(journalFixtures)) {
      const r = parseJournalLines(lines);
      if (!r.ok) throw new Error('fixture must parse');
      const again = parseJournalLines(r.value.map((l) => JSON.stringify(l)));
      expect(again).toEqual(r);
    }
  });
});
