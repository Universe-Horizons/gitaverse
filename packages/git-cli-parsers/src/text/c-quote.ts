/**
 * git's C-style path quoting (`quote_c_style` in git's quote.c), used in patch headers and in
 * every non `-z` output. With `core.quotepath=false` (always set by GitCommandBuilder) bytes
 * >= 0x80 are written raw; control characters, `"` and `\` are escaped.
 */
import { BACKSLASH, DQUOTE } from '../internal/bytes.js';
import { decodeUtf8Checked, encodeUtf8 } from '../internal/utf8.js';

/** Single-letter escapes git writes (`\a \b \t \n \v \f \r \" \\`). */
const letterEscapes = new Map<number, number>([
  [0x61, 0x07], // a
  [0x62, 0x08], // b
  [0x74, 0x09], // t
  [0x6e, 0x0a], // n
  [0x76, 0x0b], // v
  [0x66, 0x0c], // f
  [0x72, 0x0d], // r
  [DQUOTE, DQUOTE],
  [BACKSLASH, BACKSLASH],
]);

const escapeLetters = new Map<number, string>([
  [0x07, 'a'],
  [0x08, 'b'],
  [0x09, 't'],
  [0x0a, 'n'],
  [0x0b, 'v'],
  [0x0c, 'f'],
  [0x0d, 'r'],
  [DQUOTE, '"'],
  [BACKSLASH, '\\'],
]);

function isOctal(c: number | undefined): c is number {
  return c !== undefined && c >= 0x30 && c <= 0x37;
}

/**
 * Decodes a path as git printed it: a `"`-enclosed C-quoted string (escapes `\a \b \t \n \v \f
 * \r \" \\` and three-digit octal `\ooo` bytes, so arbitrary bytes are representable) or, when
 * not enclosed in quotes, the raw bytes.
 *
 * The resulting bytes are decoded as UTF-8. `lossy` is true when they were not valid UTF-8
 * (invalid sequences became U+FFFD) or when the quoted form had a malformed escape (kept
 * verbatim). Never fails.
 */
export function unquoteCPath(bytes: Uint8Array): { path: string; lossy: boolean } {
  const n = bytes.length;
  if (n < 2 || bytes[0] !== DQUOTE || bytes[n - 1] !== DQUOTE) {
    const raw = decodeUtf8Checked(bytes);
    return { path: raw.text, lossy: raw.lossy };
  }
  const out = new Uint8Array(n);
  let len = 0;
  let malformed = false;
  for (let i = 1; i < n - 1; i++) {
    const c = bytes[i] ?? 0;
    if (c !== BACKSLASH) {
      if (c === DQUOTE) malformed = true;
      out[len++] = c;
      continue;
    }
    // Escape payload bytes must lie inside the quotes (indices 1 .. n - 2).
    const last = n - 2;
    const next = i + 1 <= last ? bytes[i + 1] : undefined;
    const b2 = i + 2 <= last ? bytes[i + 2] : undefined;
    const b3 = i + 3 <= last ? bytes[i + 3] : undefined;
    if (isOctal(next) && isOctal(b2) && isOctal(b3)) {
      const value = ((next - 0x30) << 6) | ((b2 - 0x30) << 3) | (b3 - 0x30);
      if (value > 0xff) {
        malformed = true;
        out[len++] = c;
        continue;
      }
      out[len++] = value;
      i += 3;
      continue;
    }
    const letter = next === undefined ? undefined : letterEscapes.get(next);
    if (letter === undefined) {
      // A lone or unknown escape: keep the backslash, report it.
      malformed = true;
      out[len++] = c;
      continue;
    }
    out[len++] = letter;
    i += 1;
  }
  const decoded = decodeUtf8Checked(out.subarray(0, len));
  return { path: decoded.text, lossy: decoded.lossy || malformed };
}

function needsQuoting(bytes: Uint8Array): boolean {
  for (const c of bytes) {
    if (c < 0x20 || c === 0x7f || c === DQUOTE || c === BACKSLASH) return true;
  }
  return false;
}

/**
 * Quotes a path the way git does with `core.quotepath=false`: unchanged when it has no control
 * character, `"` or `\`; otherwise enclosed in `"` with letter escapes for `\a \b \t \n \v \f \r
 * \" \\` and three-digit octal escapes for the other control characters and DEL. Non-ASCII
 * characters stay as they are. `unquoteCPath(utf8(cquotePath(p))).path === p` for every
 * well-formed string `p`.
 */
export function cquotePath(path: string): string {
  const bytes = encodeUtf8(path);
  if (!needsQuoting(bytes)) return path;
  let out = '"';
  let runStart = 0;
  for (let i = 0; i < path.length; i++) {
    const c = path.charCodeAt(i);
    if (c >= 0x20 && c !== 0x7f && c !== DQUOTE && c !== BACKSLASH) continue;
    out += path.slice(runStart, i);
    const letter = escapeLetters.get(c);
    out += letter === undefined ? `\\${c.toString(8).padStart(3, '0')}` : `\\${letter}`;
    runStart = i + 1;
  }
  return `${out}${path.slice(runStart)}"`;
}

/**
 * Length of the `"`-enclosed C-quoted token at the start of `bytes` (both quotes included), or
 * -1 when `bytes` does not start with a complete quoted token. Internal (not re-exported).
 */
export function quotedLength(bytes: Uint8Array): number {
  if (bytes[0] !== DQUOTE) return -1;
  for (let i = 1; i < bytes.length; i++) {
    if (bytes[i] === BACKSLASH) i++;
    else if (bytes[i] === DQUOTE) return i + 1;
  }
  return -1;
}
