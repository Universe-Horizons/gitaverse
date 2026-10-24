/**
 * Keybindings as data (F-135, F-138): chord normalisation, VS Code style user overrides
 * (`"command": "-id"` removes a binding), GitKraken-compatible defaults and conflict detection.
 */
import { z } from 'zod';

import { err, ok, type Result } from '@gitaverse/kernel';
import type { Platform } from '@gitaverse/ports';

import { invalid } from './internal/errors.js';

/** One keybinding entry as stored in `keybindings.json`. */
export const keybindingSchema = z
  .object({
    key: z.string().min(1).max(100),
    command: z.string().min(1).max(200),
    when: z.string().max(500).optional(),
    args: z.unknown().optional(),
  })
  .strict()
  .readonly();
export type Keybinding = z.infer<typeof keybindingSchema>;

/** A binding after chord normalisation. */
export interface ResolvedKeybinding {
  /** Normalised chord sequence, e.g. `ctrl+k ctrl+c`. */
  readonly chord: string;
  readonly command: string;
  /** Trimmed `when` clause; absent means always active. */
  readonly when?: string;
  readonly args?: unknown;
  readonly source: 'default' | 'user';
}

/** Two active bindings that cannot both fire. */
export interface KeybindingConflict {
  readonly chord: string;
  readonly when?: string;
  /** `duplicate`: same chord sequence; `prefix`: one sequence is the start of another. */
  readonly kind: 'duplicate' | 'prefix';
  readonly commands: readonly string[];
  /** For `prefix`: the longer sequence. */
  readonly with?: string;
}

/** A user entry that could not be used. */
export interface KeybindingIssue {
  /** Index in the user list. */
  readonly index: number;
  readonly reason: string;
}

/** Result of {@link resolveKeybindings}. */
export interface KeybindingResolution {
  readonly bindings: readonly ResolvedKeybinding[];
  /** Default bindings replaced by a user binding for the same chord and `when`, or removed. */
  readonly overridden: readonly ResolvedKeybinding[];
  readonly conflicts: readonly KeybindingConflict[];
  readonly issues: readonly KeybindingIssue[];
}

const modifierAliases: Readonly<Record<string, 'ctrl' | 'alt' | 'shift' | 'meta' | 'mod'>> = {
  ctrl: 'ctrl',
  control: 'ctrl',
  alt: 'alt',
  option: 'alt',
  opt: 'alt',
  shift: 'shift',
  meta: 'meta',
  cmd: 'meta',
  command: 'meta',
  super: 'meta',
  win: 'meta',
  windows: 'meta',
  mod: 'mod',
};

const keyAliases: Readonly<Record<string, string>> = {
  esc: 'escape',
  return: 'enter',
  del: 'delete',
  ins: 'insert',
  pgup: 'pageup',
  pgdn: 'pagedown',
  pagedn: 'pagedown',
  spacebar: 'space',
  arrowup: 'up',
  arrowdown: 'down',
  arrowleft: 'left',
  arrowright: 'right',
};

const namedKeys: ReadonlySet<string> = new Set([
  'enter',
  'escape',
  'tab',
  'space',
  'backspace',
  'delete',
  'insert',
  'up',
  'down',
  'left',
  'right',
  'home',
  'end',
  'pageup',
  'pagedown',
]);

const modifierOrder = ['ctrl', 'alt', 'shift', 'meta'] as const;

/** Maximum chords in one sequence (`ctrl+k ctrl+c` has two). */
export const MAX_CHORDS = 4;

/**
 * Normalises one chord (`Ctrl+Shift+P`, `cmd+,`, `mod+plus`) to `ctrl+shift+p` form.
 * `mod` is Cmd on macOS and Ctrl elsewhere. Modifiers are ordered ctrl, alt, shift, meta.
 */
export function normaliseChord(chord: string, platform: Platform): Result<string> {
  const text = chord.trim();
  const bad = (reason: string) =>
    err(invalid('keybinding', 'Invalid key chord: {reason}', { reason }));
  if (text === '') return bad('empty');
  let parts = text.split('+');
  let keyRaw: string;
  if (parts.length >= 2 && parts[parts.length - 1] === '' && parts[parts.length - 2] === '') {
    keyRaw = '+';
    parts = parts.slice(0, -2);
  } else {
    keyRaw = parts[parts.length - 1] ?? '';
    parts = parts.slice(0, -1);
  }
  const mods = new Set<string>();
  for (const p of parts) {
    const name = p.trim().toLowerCase();
    const alias = Object.hasOwn(modifierAliases, name) ? modifierAliases[name] : undefined;
    if (alias === undefined) return bad(`unknown modifier "${p.trim().slice(0, 20)}"`);
    mods.add(alias === 'mod' ? (platform === 'darwin' ? 'meta' : 'ctrl') : alias);
  }
  let key = keyRaw.trim().toLowerCase();
  if (key === 'plus') key = '+';
  key = (Object.hasOwn(keyAliases, key) ? keyAliases[key] : undefined) ?? key;
  const isSingle = Array.from(key).length === 1 && key.trim() !== '';
  const isFunction = /^f([1-9]|1\d|2[0-4])$/.test(key);
  if (!isSingle && !isFunction && !namedKeys.has(key)) {
    return bad(key === '' ? 'missing key' : `unknown key "${key.slice(0, 20)}"`);
  }
  const ordered = modifierOrder.filter((m) => mods.has(m));
  return ok([...ordered, key].join('+'));
}

/** Normalises a whitespace-separated chord sequence (`ctrl+k ctrl+c`). */
export function normaliseChordSequence(sequence: string, platform: Platform): Result<string> {
  const chords = sequence
    .trim()
    .split(/\s+/)
    .filter((c) => c !== '');
  if (chords.length === 0)
    return err(invalid('keybinding', 'Invalid key chord: {reason}', { reason: 'empty' }));
  if (chords.length > MAX_CHORDS) {
    return err(invalid('keybinding', 'Invalid key chord: {reason}', { reason: 'too many chords' }));
  }
  const out: string[] = [];
  for (const c of chords) {
    const n = normaliseChord(c, platform);
    if (!n.ok) return n;
    out.push(n.value);
  }
  return ok(out.join(' '));
}

const whenOf = (when: string | undefined): string | undefined => {
  const t = when?.trim().replace(/\s+/g, ' ');
  return t === undefined || t === '' ? undefined : t;
};

function resolveOne(
  b: Keybinding,
  platform: Platform,
  source: 'default' | 'user',
): Result<ResolvedKeybinding> {
  const chord = normaliseChordSequence(b.key, platform);
  if (!chord.ok) return chord;
  const when = whenOf(b.when);
  return ok({
    chord: chord.value,
    command: b.command,
    ...(when === undefined ? {} : { when }),
    ...(b.args === undefined ? {} : { args: b.args }),
    source,
  });
}

/**
 * Finds conflicting bindings: identical sequences (and `when`) for different commands, and a
 * sequence that is a strict prefix of another with the same `when` (the prefix would fire
 * before the longer sequence can be typed).
 */
export function detectKeybindingConflicts(
  bindings: readonly ResolvedKeybinding[],
): readonly KeybindingConflict[] {
  const conflicts: KeybindingConflict[] = [];
  const groups = new Map<string, ResolvedKeybinding[]>();
  for (const b of bindings) {
    const k = `${b.chord}\u0000${b.when ?? ''}`;
    const g = groups.get(k);
    if (g === undefined) groups.set(k, [b]);
    else g.push(b);
  }
  for (const g of groups.values()) {
    const commands = [...new Set(g.map((b) => b.command))];
    const first = g[0];
    if (commands.length > 1 && first !== undefined) {
      conflicts.push({
        chord: first.chord,
        ...(first.when === undefined ? {} : { when: first.when }),
        kind: 'duplicate',
        commands,
      });
    }
  }
  // Index by chord and, for every multi-chord sequence, by each of its proper prefixes (at most
  // MAX_CHORDS - 1), so the scan is linear in the number of bindings.
  const byChord = new Map<string, ResolvedKeybinding[]>();
  for (const b of bindings) {
    const list = byChord.get(b.chord);
    if (list === undefined) byChord.set(b.chord, [b]);
    else list.push(b);
  }
  const longerByPrefix = new Map<string, string[]>();
  for (const seq of byChord.keys()) {
    const chords = seq.split(' ');
    for (let n = 1; n < chords.length; n++) {
      const prefix = chords.slice(0, n).join(' ');
      const list = longerByPrefix.get(prefix);
      if (list === undefined) longerByPrefix.set(prefix, [seq]);
      else list.push(seq);
    }
  }
  for (const [a, shortsAll] of byChord) {
    const longers = longerByPrefix.get(a);
    if (longers === undefined) continue;
    const whens = new Set(shortsAll.map((b) => b.when ?? ''));
    for (const longer of longers) {
      const longsAll = byChord.get(longer) ?? [];
      for (const w of whens) {
        const shorts = shortsAll.filter((b) => (b.when ?? '') === w);
        const longs = longsAll.filter((b) => (b.when ?? '') === w);
        if (shorts.length === 0 || longs.length === 0) continue;
        conflicts.push({
          chord: a,
          ...(w === '' ? {} : { when: w }),
          kind: 'prefix',
          commands: [...new Set([...shorts, ...longs].map((b) => b.command))],
          with: longer,
        });
      }
    }
  }
  return conflicts;
}

/**
 * Combines defaults and user entries. User entries are applied in order: `"-command"` removes
 * earlier bindings of that command (for the same chord when `key` is given; entries without a
 * usable chord remove every binding of the command), any other entry replaces default bindings
 * with the same chord and `when`. Invalid user entries are skipped and reported.
 */
export function resolveKeybindings(
  defaults: readonly Keybinding[],
  user: readonly unknown[],
  platform: Platform,
): KeybindingResolution {
  const issues: KeybindingIssue[] = [];
  const overridden: ResolvedKeybinding[] = [];
  let active: ResolvedKeybinding[] = [];
  for (const d of defaults) {
    const r = resolveOne(d, platform, 'default');
    if (r.ok) active.push(r.value);
  }
  user.forEach((raw, index) => {
    const parsed = keybindingSchema.safeParse(raw);
    if (!parsed.success) {
      issues.push({ index, reason: parsed.error.issues[0]?.message ?? 'invalid entry' });
      return;
    }
    const b = parsed.data;
    if (b.command.startsWith('-')) {
      const command = b.command.slice(1);
      if (command === '') {
        issues.push({ index, reason: 'empty command' });
        return;
      }
      const chord = normaliseChordSequence(b.key, platform);
      const matches = (x: ResolvedKeybinding): boolean =>
        x.command === command && (!chord.ok || x.chord === chord.value);
      overridden.push(...active.filter((x) => x.source === 'default' && matches(x)));
      active = active.filter((x) => !matches(x));
      return;
    }
    const r = resolveOne(b, platform, 'user');
    if (!r.ok) {
      issues.push({
        index,
        reason: r.error.message.params?.['reason']?.toString() ?? 'invalid chord',
      });
      return;
    }
    overridden.push(
      ...active.filter(
        (x) => x.source === 'default' && x.chord === r.value.chord && x.when === r.value.when,
      ),
    );
    active = active.filter(
      (x) => !(x.source === 'default' && x.chord === r.value.chord && x.when === r.value.when),
    );
    active.push(r.value);
  });
  return { bindings: active, overridden, conflicts: detectKeybindingConflicts(active), issues };
}

/** Validates a whole user list strictly (for `setUserBindings`): the first bad entry is reported. */
export function validateUserKeybindings(
  user: readonly unknown[],
  platform: Platform,
): Result<readonly Keybinding[]> {
  const out: Keybinding[] = [];
  for (let index = 0; index < user.length; index++) {
    const parsed = keybindingSchema.safeParse(user[index]);
    if (!parsed.success) {
      return err(
        invalid('keybinding-entry', 'Keybinding {index} is not valid: {reason}', {
          index,
          reason: parsed.error.issues[0]?.message ?? 'invalid entry',
        }),
      );
    }
    const probe = parsed.data.command.startsWith('-')
      ? normaliseChordSequence(parsed.data.key, platform)
      : resolveOne(parsed.data, platform, 'user');
    if (!probe.ok && !parsed.data.command.startsWith('-')) {
      return err(
        invalid('keybinding-entry', 'Keybinding {index} is not valid: {reason}', {
          index,
          reason: probe.error.message.params?.['reason']?.toString() ?? 'invalid chord',
        }),
      );
    }
    out.push(parsed.data);
  }
  return ok(out);
}

const k = (key: string, command: string, when?: string): Keybinding => ({
  key,
  command,
  ...(when === undefined ? {} : { when }),
});

/**
 * GitKraken-style defaults (about 40 of the ~50 shortcuts; `mod` is Ctrl or Cmd). Command ids
 * are the application command names; hosts map the UI-only ones.
 */
export const defaultKeybindings: readonly Keybinding[] = [
  k('mod+p', 'palette.open'),
  k('mod+o', 'repo.open'),
  k('mod+shift+o', 'repo.clone'),
  k('mod+t', 'tab.new'),
  k('mod+w', 'tab.close'),
  k('ctrl+tab', 'tab.next'),
  k('ctrl+shift+tab', 'tab.previous'),
  k('mod+1', 'tab.select-1'),
  k('mod+2', 'tab.select-2'),
  k('mod+3', 'tab.select-3'),
  k('mod+4', 'tab.select-4'),
  k('mod+5', 'tab.select-5'),
  k('mod+6', 'tab.select-6'),
  k('mod+7', 'tab.select-7'),
  k('mod+8', 'tab.select-8'),
  k('mod+9', 'tab.select-last'),
  k('mod+shift+s', 'stage.all'),
  k('mod+shift+u', 'unstage.all'),
  k('mod+enter', 'commit.commit'),
  k('mod+shift+enter', 'commit.commit-and-push'),
  k('mod+shift+a', 'commit.amend'),
  k('mod+f', 'search.open'),
  k('mod+shift+f', 'search.commits'),
  k('mod+b', 'branch.create'),
  k('mod+l', 'remote.pull'),
  k('mod+shift+p', 'remote.push'),
  k('mod+shift+l', 'remote.fetch'),
  k('mod+z', 'undo.last'),
  k('mod+shift+z', 'undo.redo'),
  k('mod+,', 'settings.open'),
  k('mod+shift+d', 'diff.toggle-view'),
  k('mod+shift+h', 'history.file'),
  k('mod+shift+b', 'blame.toggle'),
  k('mod+shift+t', 'stash.push'),
  k('mod+shift+e', 'terminal.toggle'),
  k('alt+t', 'files.open-terminal'),
  k('alt+o', 'files.open-file-manager'),
  k('alt+e', 'files.open-editor'),
  k('f5', 'repo.refresh'),
  k('escape', 'ui.dismiss'),
];
