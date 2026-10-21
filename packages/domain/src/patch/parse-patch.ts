import { ok, type Result } from '@git-averse/kernel';

import { patchParseError } from './errors.js';

/** One hunk of patch text, kept as raw lines. */
export interface RawHunk {
  /** Range text after `-`, e.g. `12,3` or `7`. */
  readonly oldRange: string;
  /** Range text after `+`. */
  readonly newRange: string;
  /** Everything after the closing `@@` (usually ` section`). */
  readonly rest: string;
  readonly oldCount: number;
  readonly newCount: number;
  /** Body lines including their marker; `\` lines follow the line they belong to. */
  readonly body: readonly string[];
}

/** One file of a patch: header lines (from `diff --git` or `---` on), hunks, trailing lines. */
export interface RawFileSection {
  readonly header: readonly string[];
  readonly hunks: readonly RawHunk[];
  /** Lines after the last hunk that start no new file (e.g. a mail signature). */
  readonly trailer: readonly string[];
  readonly binary: boolean;
}

/** A patch split into its file sections. */
export interface RawPatch {
  /** Lines before the first file section (e.g. a commit message). */
  readonly preamble: readonly string[];
  readonly files: readonly RawFileSection[];
  readonly finalNewline: boolean;
}

const hunkHeader = /^@@ -(\d+(?:,\d+)?) \+(\d+(?:,\d+)?) @@(.*)$/;

function count(range: string): number {
  const comma = range.indexOf(',');
  return comma === -1 ? 1 : Number(range.slice(comma + 1));
}

function isGitStart(line: string | undefined): boolean {
  return line?.startsWith('diff --git ') === true;
}

function isTraditionalStart(lines: readonly string[], i: number): boolean {
  return lines[i]?.startsWith('--- ') === true && lines[i + 1]?.startsWith('+++ ') === true;
}

function isBinaryLine(line: string): boolean {
  return line.startsWith('GIT binary patch') || line.startsWith('Binary files ');
}

class Cursor {
  i = 0;
  constructor(readonly lines: readonly string[]) {}
  peek(offset = 0): string | undefined {
    return this.lines[this.i + offset];
  }
  done(): boolean {
    return this.i >= this.lines.length;
  }
  sectionStart(): boolean {
    return isGitStart(this.peek()) || isTraditionalStart(this.lines, this.i);
  }
}

function parseHunk(c: Cursor, header: RegExpExecArray): Result<RawHunk> {
  const [, oldRange = '', newRange = '', rest = ''] = header;
  const oldCount = count(oldRange);
  const newCount = count(newRange);
  const at = c.i;
  c.i += 1;
  const body: string[] = [];
  let o = oldCount;
  let n = newCount;
  const fail = (key: string, fallback: string): Result<never> =>
    patchParseError(key, fallback, { line: c.i + 1, hunkLine: at + 1 });
  while (o > 0 || n > 0) {
    const line = c.peek();
    if (line === undefined) return fail('patch.truncatedHunk', 'A hunk ends before its counts.');
    const m = line.charAt(0);
    if (m === ' ' || m === '') {
      if (o === 0 || n === 0)
        return fail('patch.hunkCounts', 'A hunk has more lines than counted.');
      o -= 1;
      n -= 1;
    } else if (m === '-') {
      if (o === 0) return fail('patch.hunkCounts', 'A hunk has more lines than counted.');
      o -= 1;
    } else if (m === '+') {
      if (n === 0) return fail('patch.hunkCounts', 'A hunk has more lines than counted.');
      n -= 1;
    } else if (m !== '\\' || body.length === 0) {
      return fail('patch.hunkLine', 'A hunk contains a line that is not part of a diff.');
    }
    body.push(line);
    c.i += 1;
  }
  const after = c.peek();
  if (after?.startsWith('\\') === true && body.length > 0) {
    body.push(after);
    c.i += 1;
  }
  return ok({ oldRange, newRange, rest, oldCount, newCount, body });
}

function parseSection(c: Cursor): Result<RawFileSection> {
  const header: string[] = [];
  if (isGitStart(c.peek())) {
    header.push(c.peek() ?? '');
    c.i += 1;
    while (!c.done() && !hunkHeader.test(c.peek() ?? '') && !isGitStart(c.peek())) {
      header.push(c.peek() ?? '');
      c.i += 1;
    }
  } else {
    header.push(c.peek() ?? '', c.peek(1) ?? '');
    c.i += 2;
  }
  const hunks: RawHunk[] = [];
  for (;;) {
    const m = hunkHeader.exec(c.peek() ?? '');
    if (m === null) break;
    const h = parseHunk(c, m);
    if (!h.ok) return h;
    hunks.push(h.value);
  }
  const trailer: string[] = [];
  while (!c.done() && !c.sectionStart()) {
    trailer.push(c.peek() ?? '');
    c.i += 1;
  }
  return ok({ header, hunks, trailer, binary: header.some(isBinaryLine) });
}

/**
 * Splits patch text into file sections and hunks without interpreting names. Hunk bodies are
 * delimited by their header counts, so body lines that look like headers (`--- x` deleted
 * from a file) are read correctly. Lines are split on LF only; a CR stays in its line.
 *
 * @returns Err with ParseError when a hunk is shorter or longer than its counts, or contains a
 *   line that is not context, deletion, addition or `\` marker.
 */
export function parsePatch(text: string): Result<RawPatch> {
  const finalNewline = text.endsWith('\n');
  const lines = text === '' ? [] : text.split('\n');
  if (finalNewline) lines.pop();
  const c = new Cursor(lines);
  const preamble: string[] = [];
  while (!c.done() && !c.sectionStart()) {
    preamble.push(c.peek() ?? '');
    c.i += 1;
  }
  const files: RawFileSection[] = [];
  while (!c.done()) {
    const s = parseSection(c);
    if (!s.ok) return s;
    files.push(s.value);
  }
  return ok({ preamble, files, finalNewline });
}

/** Appends every line; spreading a 10^5+ line hunk body into `push` overflows the call stack. */
function append(out: string[], lines: readonly string[]): void {
  for (const l of lines) out.push(l);
}

/** Patch text of a parsed patch; `renderRawPatch(parsePatch(t)) === t` for every parsed `t`. */
export function renderRawPatch(p: RawPatch): string {
  const out: string[] = [...p.preamble];
  for (const f of p.files) {
    append(out, f.header);
    for (const h of f.hunks) {
      out.push(`@@ -${h.oldRange} +${h.newRange} @@${h.rest}`);
      append(out, h.body);
    }
    append(out, f.trailer);
  }
  if (out.length === 0) return '';
  return out.join('\n') + (p.finalNewline ? '\n' : '');
}
