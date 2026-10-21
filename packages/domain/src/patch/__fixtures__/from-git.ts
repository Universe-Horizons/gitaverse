/**
 * Test-only conversion of `git diff` output into `FileDiff` records: a minimal stand-in for the
 * M-05 `UnifiedDiffParser` (built in the same wave), sharing this module's section splitter.
 * It follows the contract the patch algebra relies on: `DiffLine.text` excludes the LF but
 * keeps the CR of a CRLF line; `\ No newline at end of file` sets `noNewline` on its line.
 */
import {
  unsafeRepoRelativePath,
  type DiffLine,
  type DiffStatus,
  type FileDiff,
  type Hunk,
} from '../../index.js';
import { parsePatch, type RawFileSection } from '../parse-patch.js';

const utf8 = new TextDecoder('utf-8', { fatal: true });

const escapes: Readonly<Record<string, number>> = {
  a: 7,
  b: 8,
  t: 9,
  n: 10,
  v: 11,
  f: 12,
  r: 13,
  '"': 34,
  '\\': 92,
};

/** Undoes git's C quoting (octal escapes are UTF-8 bytes). Unquoted names pass through. */
export function unquote(token: string): string {
  if (!token.startsWith('"')) return token;
  const inner = token.slice(1, -1);
  const enc = new TextEncoder();
  const bytes: number[] = [];
  let i = 0;
  while (i < inner.length) {
    if (inner.charAt(i) === '\\') {
      const next = inner.charAt(i + 1);
      if (/[0-7]/.test(next)) {
        bytes.push(parseInt(inner.slice(i + 1, i + 4), 8));
        i += 4;
      } else {
        bytes.push(escapes[next] ?? next.charCodeAt(0));
        i += 2;
      }
      continue;
    }
    const ch = String.fromCodePoint(inner.codePointAt(i) ?? 0);
    bytes.push(...enc.encode(ch));
    i += ch.length;
  }
  return utf8.decode(new Uint8Array(bytes));
}

function nameOf(raw: string): string | null {
  const token = raw.endsWith('\t') ? raw.slice(0, -1) : raw;
  if (token === '/dev/null') return null;
  const name = unquote(token);
  return name.replace(/^[ab]\//, '');
}

function value(header: readonly string[], prefix: string): string | undefined {
  return header.find((l) => l.startsWith(prefix))?.slice(prefix.length);
}

function hunkOf(raw: RawFileSection['hunks'][number]): Hunk {
  const [os = '0'] = raw.oldRange.split(',');
  const [ns = '0'] = raw.newRange.split(',');
  const lines: DiffLine[] = [];
  let o = raw.oldCount === 0 ? Number(os) : Number(os) - 1;
  let n = raw.newCount === 0 ? Number(ns) : Number(ns) - 1;
  for (const line of raw.body) {
    const m = line.charAt(0);
    const text = line.slice(1);
    if (m === '\\') {
      const prev = lines.pop();
      if (prev !== undefined) lines.push({ ...prev, noNewline: true });
    } else if (m === '-') {
      lines.push({ kind: 'del', text, oldNo: (o += 1) });
    } else if (m === '+') {
      lines.push({ kind: 'add', text, newNo: (n += 1) });
    } else {
      lines.push({ kind: 'context', text, oldNo: (o += 1), newNo: (n += 1) });
    }
  }
  const section = raw.rest.startsWith(' ') ? raw.rest.slice(1) : raw.rest;
  return {
    header: {
      oldStart: Number(os),
      oldLines: raw.oldCount,
      newStart: Number(ns),
      newLines: raw.newCount,
      ...(section === '' ? {} : { section }),
    },
    lines,
  };
}

function sectionToFileDiff(s: RawFileSection): FileDiff {
  const h = s.header;
  const renameFrom = value(h, 'rename from ');
  const renameTo = value(h, 'rename to ');
  const copyFrom = value(h, 'copy from ');
  const copyTo = value(h, 'copy to ');
  const minus = value(h, '--- ');
  const plus = value(h, '+++ ');
  let status: DiffStatus = 'M';
  if (value(h, 'new file mode ') !== undefined) status = 'A';
  else if (value(h, 'deleted file mode ') !== undefined) status = 'D';
  else if (renameFrom !== undefined) status = 'R';
  else if (copyFrom !== undefined) status = 'C';
  let path: string | null = null;
  let orig: string | null = null;
  if (renameTo !== undefined || copyTo !== undefined) {
    path = unquote(renameTo ?? copyTo ?? '');
    orig = unquote(renameFrom ?? copyFrom ?? '');
  } else if (plus !== undefined || minus !== undefined) {
    path = nameOf(plus ?? '') ?? nameOf(minus ?? '');
  } else {
    // `diff --git a/X b/X` without ---/+++ (mode change only): the two names are equal.
    const rest = (h[0] ?? '').slice('diff --git '.length);
    if (rest.startsWith('"')) {
      const end = rest.indexOf('" ');
      path = nameOf(rest.slice(0, end + 1));
    } else {
      path = rest.slice(2, (rest.length - 3) / 2 + 1);
    }
  }
  const hunks = s.hunks.map(hunkOf);
  const all = hunks.flatMap((x) => x.lines);
  const cr = all.filter((l) => l.text.endsWith('\r')).length;
  const similarity = value(h, 'similarity index ');
  const modeOld = value(h, 'old mode ') ?? value(h, 'deleted file mode ');
  const modeNew = value(h, 'new mode ') ?? value(h, 'new file mode ');
  const indexMode = /^index \S+ (\d+)$/.exec(h.find((l) => l.startsWith('index ')) ?? '')?.[1];
  return {
    path: unsafeRepoRelativePath(path ?? ''),
    ...(orig === null ? {} : { origPath: unsafeRepoRelativePath(orig) }),
    status,
    ...(similarity === undefined ? {} : { similarity: parseInt(similarity, 10) }),
    additions: all.filter((l) => l.kind === 'add').length,
    deletions: all.filter((l) => l.kind === 'del').length,
    binary: s.binary,
    ...(modeOld === undefined
      ? indexMode === undefined
        ? {}
        : { modeOld: indexMode }
      : { modeOld }),
    ...(modeNew === undefined
      ? indexMode === undefined
        ? {}
        : { modeNew: indexMode }
      : { modeNew }),
    hunks,
    eol: cr === 0 ? 'lf' : cr === all.length ? 'crlf' : 'mixed',
    truncated: false,
    noNewlineAtEof: {
      old: all.some((l) => l.kind !== 'add' && l.noNewline === true),
      new: all.some((l) => l.kind !== 'del' && l.noNewline === true),
    },
  };
}

/** Every file of `git diff` output, as `FileDiff`s. Throws on malformed input. */
export function fileDiffsFromGit(text: string): FileDiff[] {
  const parsed = parsePatch(text);
  if (!parsed.ok) throw new Error(`git produced an unparsable diff: ${parsed.error.code}`);
  return parsed.value.files.map(sectionToFileDiff);
}
