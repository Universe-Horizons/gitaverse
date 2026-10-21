import { ok, type Result } from '@git-averse/kernel';

import { unsupportedPatch } from './errors.js';
import { parsePatch, renderRawPatch, type RawFileSection, type RawHunk } from './parse-patch.js';

function value(header: readonly string[], prefix: string): string | undefined {
  const line = header.find((l) => l.startsWith(prefix));
  return line?.slice(prefix.length);
}

/** Puts a/ or b/ in front of a (possibly quoted) name token. */
function withPrefix(prefix: string, token: string): string {
  return token.startsWith('"') ? `"${prefix}${token.slice(1)}` : prefix + token;
}

/** Replaces a leading `from` prefix of a (possibly quoted) `---`/`+++` token with `to`. */
function swapPrefix(token: string, from: string, to: string): string {
  if (token.startsWith(from)) return to + token.slice(from.length);
  if (token.startsWith(`"${from}`)) return `"${to}${token.slice(from.length + 1)}`;
  return token;
}

function reverseHeader(section: RawFileSection): Result<string[]> {
  const h = section.header;
  if (value(h, 'copy from ') !== undefined) {
    return unsupportedPatch('patch.reverseCopy', 'A copy cannot be reversed by a patch.');
  }
  const oldMode = value(h, 'old mode ');
  const newMode = value(h, 'new mode ');
  const renameFrom = value(h, 'rename from ');
  const renameTo = value(h, 'rename to ');
  const minus = value(h, '--- ');
  const plus = value(h, '+++ ');
  return ok(
    h.map((line) => {
      if (line.startsWith('diff --git ')) {
        if (renameFrom === undefined || renameTo === undefined) return line;
        return `diff --git ${withPrefix('a/', renameTo)} ${withPrefix('b/', renameFrom)}`;
      }
      if (line.startsWith('old mode ')) return `old mode ${newMode ?? ''}`;
      if (line.startsWith('new mode ')) return `new mode ${oldMode ?? ''}`;
      if (line.startsWith('new file mode ')) return `deleted file mode ${line.slice(14)}`;
      if (line.startsWith('deleted file mode ')) return `new file mode ${line.slice(18)}`;
      if (line.startsWith('rename from ')) return `rename from ${renameTo ?? ''}`;
      if (line.startsWith('rename to ')) return `rename to ${renameFrom ?? ''}`;
      if (line.startsWith('--- ')) return `--- ${swapPrefix(plus ?? '', 'b/', 'a/')}`;
      if (line.startsWith('+++ ')) return `+++ ${swapPrefix(minus ?? '', 'a/', 'b/')}`;
      const index = /^index ([0-9a-f]+)\.\.([0-9a-f]+)(.*)$/.exec(line);
      if (index !== null) {
        const [, a = '', b = '', rest = ''] = index;
        return `index ${b}..${a}${rest}`;
      }
      return line;
    }),
  );
}

/** Swaps the marker of a `+` or `-` line. */
function flip(line: string): string {
  return (line.startsWith('-') ? '+' : '-') + line.slice(1);
}

/**
 * Swaps the sides of a hunk body. Within each run of changed lines the (new) deletions are
 * written before the (new) additions, as git orders them, each with its `\` marker.
 */
function reverseBody(body: readonly string[]): string[] {
  const out: string[] = [];
  let dels: string[] = [];
  let adds: string[] = [];
  let current: string[] | null = null;
  const flush = (): void => {
    // A whole-file change is one run; spreading it into `push` would overflow the call stack.
    for (const l of dels) out.push(l);
    for (const l of adds) out.push(l);
    dels = [];
    adds = [];
  };
  for (const line of body) {
    const m = line.charAt(0);
    if (m === '\\') {
      (current ?? out).push(line);
      continue;
    }
    if (m === '+' || m === '-') {
      const flipped = flip(line);
      current = m === '+' ? dels : adds;
      current.push(flipped);
      continue;
    }
    flush();
    out.push(line);
    current = out;
  }
  flush();
  return out;
}

function reverseHunk(h: RawHunk): RawHunk {
  return {
    oldRange: h.newRange,
    newRange: h.oldRange,
    rest: h.rest,
    oldCount: h.newCount,
    newCount: h.oldCount,
    body: reverseBody(h.body),
  };
}

/**
 * The reverse of a patch: applying it undoes the original. Old and new sides are swapped in
 * every header (names, modes, new/deleted file, rename, `index`) and hunk; lines before the
 * first file and after the last hunk of a file are kept. For patches written with git's line
 * order, `reverse(reverse(p)) === p`. Lines are split on LF only, so CRLF content survives.
 *
 * @returns Err with ParseError for malformed hunks; Err with Unsupported for binary patches and
 *   copies (the reverse of a copy is a deletion whose content the patch does not carry).
 */
export function reverse(patch: string): Result<string> {
  const parsed = parsePatch(patch);
  if (!parsed.ok) return parsed;
  const files: RawFileSection[] = [];
  for (const f of parsed.value.files) {
    if (f.binary) {
      return unsupportedPatch('patch.reverseBinary', 'A binary patch cannot be reversed here.');
    }
    const header = reverseHeader(f);
    if (!header.ok) return header;
    files.push({ ...f, header: header.value, hunks: f.hunks.map(reverseHunk) });
  }
  return ok(renderRawPatch({ ...parsed.value, files }));
}
