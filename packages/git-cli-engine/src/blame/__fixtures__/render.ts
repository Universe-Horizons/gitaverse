/** Test helpers: render hunks as `git blame --porcelain` text and chunk byte strings. */
import type { BlameHunk } from '../types.js';

const enc = new TextEncoder();

export const utf8 = (s: string): Uint8Array => enc.encode(s);

/** Formats `+HHMM` from minutes. */
export function tz(minutes: number): string {
  const sign = minutes < 0 ? '-' : '+';
  const m = Math.abs(minutes);
  return `${sign}${String(Math.floor(m / 60)).padStart(2, '0')}${String(m % 60).padStart(2, '0')}`;
}

/**
 * Renders `hunks` the way git does: commit headers on the first entry of each commit, a
 * `filename` header again when the path differs from the one shown before.
 */
export function renderPorcelain(hunks: readonly BlameHunk[]): string {
  const shown = new Map<string, string>();
  let out = '';
  for (const h of hunks) {
    out += `${h.oid} ${h.origStart} ${h.finalStart} ${h.lineCount}\n`;
    const seenPath = shown.get(h.oid);
    if (seenPath === undefined) {
      out += `author ${h.author.name}\nauthor-mail <${h.author.email}>\nauthor-time ${h.author.time}\n`;
      out += `author-tz ${tz(h.author.offsetMinutes)}\ncommitter ${h.committer.name}\n`;
      out += `committer-mail <${h.committer.email}>\ncommitter-time ${h.committer.time}\n`;
      out += `committer-tz ${tz(h.committer.offsetMinutes)}\nsummary ${h.summary}\n`;
      if (h.previous !== undefined) out += `previous ${h.previous.oid} ${h.previous.path}\n`;
      if (h.boundary) out += 'boundary\n';
      out += `filename ${h.path}\n`;
      shown.set(h.oid, h.path);
    } else if (seenPath !== h.path) {
      // git repeats `previous` with `filename` for each path of a multi-path commit.
      if (h.previous !== undefined) out += `previous ${h.previous.oid} ${h.previous.path}\n`;
      out += `filename ${h.path}\n`;
      shown.set(h.oid, h.path);
    }
    h.lines.forEach((line, i) => {
      if (i > 0) out += `${h.oid} ${h.origStart + i} ${h.finalStart + i}\n`;
      out += `\t${line}\n`;
    });
  }
  return out;
}

/** Splits `bytes` at the sorted, distinct `cuts`. */
export function splitAt(bytes: Uint8Array, cuts: readonly number[]): Uint8Array[] {
  const out: Uint8Array[] = [];
  let start = 0;
  for (const c of [...new Set(cuts)]
    .filter((x) => x > 0 && x < bytes.length)
    .sort((a, b) => a - b)) {
    out.push(bytes.subarray(start, c));
    start = c;
  }
  out.push(bytes.subarray(start));
  return out;
}

/** One chunk per byte. */
export function oneByteChunks(bytes: Uint8Array): Uint8Array[] {
  return Array.from(bytes, (_, i) => bytes.subarray(i, i + 1));
}
