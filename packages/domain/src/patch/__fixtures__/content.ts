/**
 * Test-only model of file content and a strict, independent patch applier.
 *
 * A file is a list of lines (without LF, CR kept) plus whether the last line ends with LF. The
 * applier requires exact context at the stated position (no fuzz, no offset) and checks every
 * `\ No newline at end of file` marker against the content, so a patch it accepts is exactly
 * right, not merely acceptable to a lenient `git apply`.
 */
import type { FileDiff, HunkSelection } from '../../index.js';
import { parsePatch } from '../parse-patch.js';

export interface Content {
  readonly lines: readonly string[];
  /** Whether the last line ends with LF; true for an empty file. */
  readonly eofNewline: boolean;
}

export const emptyContent: Content = { lines: [], eofNewline: true };

export function contentOf(text: string): Content {
  if (text === '') return emptyContent;
  const eofNewline = text.endsWith('\n');
  const lines = text.split('\n');
  if (eofNewline) lines.pop();
  return { lines, eofNewline };
}

export function textOf(c: Content): string {
  if (c.lines.length === 0) return '';
  return c.lines.join('\n') + (c.eofNewline ? '\n' : '');
}

interface Item {
  readonly text: string;
  readonly nl: boolean;
}

function items(c: Content): Item[] {
  return c.lines.map((text, i) => ({
    text,
    nl: i < c.lines.length - 1 || c.eofNewline,
  }));
}

function fromItems(list: readonly Item[]): Content {
  list.forEach((it, i) => {
    if (!it.nl && i < list.length - 1) {
      throw new Error(`line ${String(i + 1)} lacks its newline but is not the last line`);
    }
  });
  const last = list[list.length - 1];
  return { lines: list.map((i) => i.text), eofNewline: last === undefined ? true : last.nl };
}

function count(range: string): [number, number] {
  const [s = '0', c] = range.split(',');
  return [Number(s), c === undefined ? 1 : Number(c)];
}

/**
 * Applies the single-file patch `patch` to `c` (with `reverse`, applies it backwards).
 * Throws on any mismatch; returns the new content.
 */
export function applyPatch(c: Content, patch: string, opts: { reverse?: boolean } = {}): Content {
  const parsed = parsePatch(patch);
  if (!parsed.ok) throw new Error(`unparsable patch: ${parsed.error.message.fallback}`);
  if (parsed.value.files.length !== 1) throw new Error('expected exactly one file section');
  const [file] = parsed.value.files;
  if (file === undefined) throw new Error('unreachable');
  const rev = opts.reverse === true;
  const src = items(c);
  const out: Item[] = [];
  let cursor = 0;
  for (const h of file.hunks) {
    const [oStart, oCount] = count(rev ? h.newRange : h.oldRange);
    const pos = oCount === 0 ? oStart : oStart - 1;
    if (pos < cursor || pos > src.length) {
      throw new Error(`hunk at ${String(pos)} out of order or beyond end`);
    }
    for (let k = cursor; k < pos; k += 1) out.push(src[k] ?? { text: '', nl: true });
    cursor = pos;
    const body = h.body;
    for (let i = 0; i < body.length; i += 1) {
      const line = body[i] ?? '';
      let m = line.charAt(0);
      if (m === '\\') continue;
      if (rev && m === '-') m = '+';
      else if (rev && m === '+') m = '-';
      const text = line.slice(1);
      const marked = body[i + 1]?.startsWith('\\') === true;
      if (m === ' ' || m === '-' || m === '') {
        const have = src[cursor];
        if (have?.text !== text) {
          throw new Error(
            `context mismatch at line ${String(cursor + 1)}: ${JSON.stringify(have?.text)} != ${JSON.stringify(text)}`,
          );
        }
        if (have.nl === marked) {
          throw new Error(`newline marker mismatch at line ${String(cursor + 1)}`);
        }
        cursor += 1;
      }
      if (m === ' ' || m === '+' || m === '') out.push({ text, nl: !marked });
    }
    if (cursor !== pos + oCount) throw new Error('hunk old count does not match its body');
  }
  for (let k = cursor; k < src.length; k += 1) out.push(src[k] ?? { text: '', nl: true });
  return fromItems(out);
}

function selectedSets(file: FileDiff, sel: HunkSelection): Map<number, Set<number>> {
  const m = new Map<number, Set<number>>();
  for (const e of sel.hunks) {
    const h = file.hunks[e.index];
    if (h === undefined) continue;
    const all = h.lines.map((_, i) => i);
    m.set(e.index, new Set(e.lines ?? all));
  }
  return m;
}

/**
 * The content expected after applying selection `sel` of `file`: forwards (`stage`) to
 * `base` = old side, or backwards (other modes) to `base` = new side. Computed by a direct
 * walk, without any patch text.
 */
export function expectedAfter(
  file: FileDiff,
  base: Content,
  sel: HunkSelection,
  forward: boolean,
): Content {
  const picked = selectedSets(file, sel);
  const src = items(base);
  const out: Item[] = [];
  let cursor = 0;
  file.hunks.forEach((h, hi) => {
    const start = forward ? h.header.oldStart : h.header.newStart;
    const n = forward ? h.header.oldLines : h.header.newLines;
    const pos = n === 0 ? start : start - 1;
    out.push(...src.slice(cursor, pos));
    cursor = pos;
    const set = picked.get(hi) ?? new Set<number>();
    h.lines.forEach((l, li) => {
      const realKind = forward ? 'del' : 'add';
      const isBaseLine = l.kind === 'context' || l.kind === realKind;
      const keep =
        l.kind === 'context' || (set.has(li) ? l.kind !== realKind : l.kind === realKind);
      if (isBaseLine) {
        const have = src[cursor];
        if (have === undefined) throw new Error('model: hunk beyond base content');
        cursor += 1;
        if (keep) out.push(have);
      } else if (keep) {
        out.push({ text: l.text, nl: l.noNewline !== true });
      }
    });
  });
  out.push(...src.slice(cursor));
  // Semantics: only the last line's newline matters; lines in the middle always have one.
  return {
    lines: out.map((i) => i.text),
    eofNewline: out.length === 0 ? true : (out[out.length - 1]?.nl ?? true),
  };
}
