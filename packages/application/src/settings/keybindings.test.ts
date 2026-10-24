import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  MAX_CHORDS,
  defaultKeybindings,
  detectKeybindingConflicts,
  normaliseChord,
  normaliseChordSequence,
  resolveKeybindings,
  validateUserKeybindings,
  type ResolvedKeybinding,
} from './keybindings.js';

const chord = (c: string, p: 'linux' | 'darwin' | 'win32' = 'linux') => {
  const r = normaliseChord(c, p);
  return r.ok ? r.value : `ERR:${r.error.message.params?.['reason']}`;
};

describe('normaliseChord', () => {
  it('orders modifiers ctrl, alt, shift, meta and lowercases the key', () => {
    expect(chord('Shift+Ctrl+P')).toBe('ctrl+shift+p');
    expect(chord('meta+alt+shift+ctrl+X')).toBe('ctrl+alt+shift+meta+x');
  });

  it('resolves aliases', () => {
    expect(chord('Control+Option+Esc')).toBe('ctrl+alt+escape');
    expect(chord('cmd+Return')).toBe('meta+enter');
    expect(chord('super+pgup')).toBe('meta+pageup');
    expect(chord('ctrl+ArrowLeft')).toBe('ctrl+left');
  });

  it('maps mod to ctrl or meta by platform', () => {
    expect(chord('mod+s', 'linux')).toBe('ctrl+s');
    expect(chord('mod+s', 'win32')).toBe('ctrl+s');
    expect(chord('mod+s', 'darwin')).toBe('meta+s');
  });

  it('collapses duplicate modifiers', () => {
    expect(chord('ctrl+ctrl+a')).toBe('ctrl+a');
    expect(chord('mod+ctrl+a', 'linux')).toBe('ctrl+a');
  });

  it('supports the plus key and punctuation', () => {
    expect(chord('ctrl++')).toBe('ctrl++');
    expect(chord('ctrl+plus')).toBe('ctrl++');
    expect(chord('+')).toBe('+');
    expect(chord('mod+,')).toBe('ctrl+,');
    expect(chord('ctrl+\\')).toBe('ctrl+\\');
  });

  it('supports function keys 1 to 24 only', () => {
    expect(chord('F5')).toBe('f5');
    expect(chord('ctrl+f24')).toBe('ctrl+f24');
    expect(chord('f25')).toMatch(/^ERR/);
    expect(chord('f0')).toMatch(/^ERR/);
  });

  it('accepts a single unicode character key', () => {
    expect(chord('alt+é')).toBe('alt+é');
    expect(chord('ctrl+\u{1F600}')).toBe('ctrl+\u{1F600}');
  });

  it.each(['', '   ', 'ctrl', 'ctrl+', 'foo+a', 'ctrl+shift', 'ctrl+nokey', 'a b'])(
    'rejects %j',
    (c) => {
      expect(chord(c)).toMatch(/^ERR/);
    },
  );

  it('does not echo a long invalid key', () => {
    const r = normaliseChord(`ctrl+${'x'.repeat(500)}`, 'linux');
    expect(r.ok).toBe(false);
    if (!r.ok) expect(JSON.stringify(r.error).length).toBeLessThan(400);
  });
});

describe('normaliseChordSequence', () => {
  it('normalises each chord of a sequence', () => {
    const r = normaliseChordSequence('Ctrl+K   Ctrl+C', 'linux');
    expect(r).toEqual({ ok: true, value: 'ctrl+k ctrl+c' });
  });

  it('limits the length', () => {
    const ok = Array.from({ length: MAX_CHORDS }, () => 'a').join(' ');
    expect(normaliseChordSequence(ok, 'linux').ok).toBe(true);
    expect(normaliseChordSequence(`${ok} a`, 'linux').ok).toBe(false);
    expect(normaliseChordSequence('  ', 'linux').ok).toBe(false);
  });

  it('reports a bad chord inside a sequence', () => {
    expect(normaliseChordSequence('ctrl+k bogus+x', 'linux').ok).toBe(false);
  });
});

describe('defaults', () => {
  it.each(['linux', 'darwin', 'win32'] as const)(
    'are valid and conflict free on %s',
    (platform) => {
      const r = resolveKeybindings(defaultKeybindings, [], platform);
      expect(r.issues).toEqual([]);
      expect(r.conflicts).toEqual([]);
      expect(r.bindings).toHaveLength(defaultKeybindings.length);
    },
  );

  it('cover the staging, committing, panel and tab shortcuts', () => {
    const commands = new Set(defaultKeybindings.map((b) => b.command));
    for (const c of [
      'stage.all',
      'unstage.all',
      'commit.commit',
      'palette.open',
      'tab.new',
      'tab.close',
      'terminal.toggle',
    ]) {
      expect(commands.has(c)).toBe(true);
    }
    expect(defaultKeybindings.length).toBeGreaterThanOrEqual(35);
  });

  it('use alt+t and alt+o for the external terminal and file manager (F-137)', () => {
    const find = (k: string) => defaultKeybindings.find((b) => b.key === k)?.command;
    expect(find('alt+t')).toBe('files.open-terminal');
    expect(find('alt+o')).toBe('files.open-file-manager');
  });
});

describe('resolveKeybindings', () => {
  const defaults = [
    { key: 'ctrl+s', command: 'a.save' },
    { key: 'ctrl+o', command: 'a.open' },
    { key: 'ctrl+p', command: 'a.palette', when: 'focus' },
  ];

  it('user bindings replace default bindings for the same chord and when', () => {
    const r = resolveKeybindings(defaults, [{ key: 'Ctrl+S', command: 'b.save' }], 'linux');
    expect(r.bindings.map((b) => `${b.chord}:${b.command}:${b.source}`)).toEqual([
      'ctrl+o:a.open:default',
      'ctrl+p:a.palette:default',
      'ctrl+s:b.save:user',
    ]);
    expect(r.overridden.map((b) => b.command)).toEqual(['a.save']);
    expect(r.conflicts).toEqual([]);
  });

  it('a different when does not override', () => {
    const r = resolveKeybindings(
      defaults,
      [{ key: 'ctrl+p', command: 'b.p', when: 'other' }],
      'linux',
    );
    expect(r.bindings).toHaveLength(4);
    expect(r.overridden).toEqual([]);
  });

  it('"-command" removes the default binding of that command and chord', () => {
    const r = resolveKeybindings(defaults, [{ key: 'ctrl+s', command: '-a.save' }], 'linux');
    expect(r.bindings.map((b) => b.command)).toEqual(['a.open', 'a.palette']);
    expect(r.overridden.map((b) => b.command)).toEqual(['a.save']);
  });

  it('"-command" with another chord removes nothing', () => {
    const r = resolveKeybindings(defaults, [{ key: 'ctrl+q', command: '-a.save' }], 'linux');
    expect(r.bindings).toHaveLength(3);
  });

  it('"-command" can remove an earlier user binding', () => {
    const r = resolveKeybindings(
      [],
      [
        { key: 'ctrl+k', command: 'x.y' },
        { key: 'ctrl+k', command: '-x.y' },
      ],
      'linux',
    );
    expect(r.bindings).toEqual([]);
    expect(r.overridden).toEqual([]);
  });

  it('reports invalid entries and keeps the valid ones', () => {
    const r = resolveKeybindings(
      defaults,
      [
        { key: 'ctrl+t', command: 'ok.cmd' },
        { key: 'ctrl+', command: 'bad.chord' },
        { key: 'ctrl+u' },
        'nonsense',
        { key: 'ctrl+w', command: '-' },
        { key: 'ctrl+y', command: 'x', extra: 1 },
      ],
      'linux',
    );
    expect(r.issues.map((i) => i.index)).toEqual([1, 2, 3, 4, 5]);
    expect(r.bindings.some((b) => b.command === 'ok.cmd')).toBe(true);
  });

  it('detects duplicate chords between user entries', () => {
    const r = resolveKeybindings(
      [],
      [
        { key: 'ctrl+k', command: 'a' },
        { key: 'ctrl+k', command: 'b' },
        { key: 'ctrl+k', command: 'b' },
      ],
      'linux',
    );
    expect(r.conflicts).toEqual([{ chord: 'ctrl+k', kind: 'duplicate', commands: ['a', 'b'] }]);
  });

  it('does not report the same command twice for a chord as a conflict', () => {
    const r = resolveKeybindings(
      [],
      [
        { key: 'ctrl+k', command: 'a' },
        { key: 'ctrl+k', command: 'a' },
      ],
      'linux',
    );
    expect(r.conflicts).toEqual([]);
  });

  it('different when clauses do not conflict; equal ones (after trimming) do', () => {
    const user = [
      { key: 'ctrl+k', command: 'a', when: 'x  &&  y' },
      { key: 'ctrl+k', command: 'b', when: ' x && y ' },
      { key: 'ctrl+k', command: 'c', when: 'z' },
    ];
    const r = resolveKeybindings([], user, 'linux');
    expect(r.conflicts).toEqual([
      { chord: 'ctrl+k', when: 'x && y', kind: 'duplicate', commands: ['a', 'b'] },
    ]);
  });

  it('detects prefix conflicts between sequences', () => {
    const r = resolveKeybindings(
      [],
      [
        { key: 'ctrl+k', command: 'short' },
        { key: 'ctrl+k ctrl+c', command: 'long' },
      ],
      'linux',
    );
    expect(r.conflicts).toEqual([
      { chord: 'ctrl+k', kind: 'prefix', commands: ['short', 'long'], with: 'ctrl+k ctrl+c' },
    ]);
  });

  it('allows several sequences sharing a prefix that is not bound itself', () => {
    const r = resolveKeybindings(
      [],
      [
        { key: 'ctrl+k ctrl+c', command: 'a' },
        { key: 'ctrl+k ctrl+u', command: 'b' },
      ],
      'linux',
    );
    expect(r.conflicts).toEqual([]);
  });

  it('resolves mod per platform for defaults and user entries alike', () => {
    const r = resolveKeybindings(
      [{ key: 'mod+s', command: 'a' }],
      [{ key: 'mod+q', command: 'b' }],
      'darwin',
    );
    expect(r.bindings.map((b) => b.chord)).toEqual(['meta+s', 'meta+q']);
  });

  it('keeps args', () => {
    const r = resolveKeybindings([], [{ key: 'ctrl+k', command: 'a', args: { n: 1 } }], 'linux');
    expect(r.bindings[0]?.args).toEqual({ n: 1 });
  });

  it('a default shadowed by "-" and re-added by the user is not a conflict', () => {
    const r = resolveKeybindings(
      defaults,
      [
        { key: 'ctrl+s', command: '-a.save' },
        { key: 'ctrl+s', command: 'my.save' },
      ],
      'linux',
    );
    expect(r.conflicts).toEqual([]);
    expect(r.bindings.filter((b) => b.chord === 'ctrl+s').map((b) => b.command)).toEqual([
      'my.save',
    ]);
  });
});

describe('validateUserKeybindings', () => {
  it('accepts valid entries including removals', () => {
    const r = validateUserKeybindings(
      [
        { key: 'ctrl+k', command: 'x' },
        { key: 'ctrl+s', command: '-y' },
      ],
      'linux',
    );
    expect(r.ok && r.value).toHaveLength(2);
  });

  it('rejects the first bad entry with its index', () => {
    const r = validateUserKeybindings(
      [
        { key: 'ctrl+k', command: 'x' },
        { key: 'nope+', command: 'y' },
      ],
      'linux',
    );
    expect(!r.ok && r.error.message.params?.['index']).toBe(1);
    const r2 = validateUserKeybindings([42], 'linux');
    expect(!r2.ok && r2.error.code).toBe('InvalidArgument');
  });

  it('accepts a removal with an unparsable chord (it then matches by command)', () => {
    expect(validateUserKeybindings([{ key: 'bogus', command: '-x' }], 'linux').ok).toBe(true);
  });
});

describe('detectKeybindingConflicts', () => {
  const b = (chordText: string, command: string, when?: string): ResolvedKeybinding => ({
    chord: chordText,
    command,
    ...(when === undefined ? {} : { when }),
    source: 'user',
  });

  it('is empty for no bindings', () => {
    expect(detectKeybindingConflicts([])).toEqual([]);
  });

  it('finds every conflicting group', () => {
    const c = detectKeybindingConflicts([
      b('a', '1'),
      b('a', '2'),
      b('b', '3'),
      b('b', '4'),
      b('c', '5'),
    ]);
    expect(c.map((x) => x.chord)).toEqual(['a', 'b']);
  });

  it('finds prefix conflicts of every length, per when clause', () => {
    const c = detectKeybindingConflicts([
      b('ctrl+k', 'short'),
      b('ctrl+k ctrl+c', 'two'),
      b('ctrl+k ctrl+c ctrl+d', 'three'),
      b('ctrl+k', 'short-in-editor', 'editor'),
      b('ctrl+x ctrl+y', 'other'),
    ]);
    expect(c).toEqual([
      { chord: 'ctrl+k', kind: 'prefix', commands: ['short', 'two'], with: 'ctrl+k ctrl+c' },
      {
        chord: 'ctrl+k',
        kind: 'prefix',
        commands: ['short', 'three'],
        with: 'ctrl+k ctrl+c ctrl+d',
      },
      {
        chord: 'ctrl+k ctrl+c',
        kind: 'prefix',
        commands: ['two', 'three'],
        with: 'ctrl+k ctrl+c ctrl+d',
      },
    ]);
  });

  it('stays fast for thousands of bindings', () => {
    const many = Array.from({ length: 5000 }, (_, i) =>
      b(`ctrl+${String.fromCharCode(97 + (i % 26))} f${String((i % 24) + 1)}`, `cmd${String(i)}`),
    );
    many.push(b('ctrl+a', 'prefix'));
    const started = performance.now();
    const c = detectKeybindingConflicts(many);
    expect(performance.now() - started).toBeLessThan(1000);
    // i ≡ 0 (mod 26) gives 12 distinct function keys (26k mod 24 is even).
    expect(c.filter((x) => x.kind === 'prefix')).toHaveLength(12);
  });
});

describe('properties', () => {
  const modifier = fc.constantFrom(
    'ctrl',
    'alt',
    'shift',
    'meta',
    'cmd',
    'mod',
    'control',
    'option',
  );
  const key = fc.oneof(
    fc.constantFrom(
      'a',
      'z',
      '1',
      'enter',
      'esc',
      'tab',
      'space',
      'f1',
      'f12',
      ',',
      '.',
      'up',
      'pgdn',
    ),
    fc.integer({ min: 1, max: 24 }).map((n) => `f${String(n)}`),
  );
  const chordText = fc
    .tuple(fc.array(modifier, { maxLength: 4 }), key)
    .map(([m, k]) => [...m, k].join('+'));

  it('normalisation is idempotent and order independent', () => {
    fc.assert(
      fc.property(chordText, fc.constantFrom('linux', 'darwin', 'win32'), (c, p) => {
        const once = normaliseChord(c, p);
        expect(once.ok).toBe(true);
        if (!once.ok) return;
        expect(normaliseChord(once.value, p)).toEqual(once);
        const parts = c.split('+');
        const shuffled = [...parts.slice(0, -1).reverse(), parts[parts.length - 1]].join('+');
        expect(normaliseChord(shuffled, p)).toEqual(once);
        expect(normaliseChord(c.toUpperCase(), p)).toEqual(once);
      }),
    );
  });

  it('object prototype names are not treated as keys or modifiers', () => {
    for (const s of ['__proto__', 'ctrl+__proto__', '__proto__+k', 'constructor', 'toString+k']) {
      expect(normaliseChordSequence(s, 'linux').ok).toBe(false);
    }
  });

  it('never throws on arbitrary input', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 60 }), (s) => {
        expect(typeof normaliseChordSequence(s, 'linux').ok).toBe('boolean');
      }),
    );
  });

  it('resolution never reports a conflict among bindings with unique chords', () => {
    fc.assert(
      fc.property(fc.uniqueArray(chordText, { maxLength: 15 }), (chords) => {
        const user = chords.map((c, i) => ({ key: c, command: `cmd.${String(i)}` }));
        const r = resolveKeybindings([], user, 'linux');
        const unique = new Set(r.bindings.map((x) => x.chord));
        fc.pre(unique.size === r.bindings.length);
        expect(r.conflicts).toEqual([]);
      }),
    );
  });
});
