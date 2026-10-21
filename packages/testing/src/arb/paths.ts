/** Arbitraries for repository-relative paths and git's C-style path quoting. */
import * as fc from 'fast-check';

import type { RepoRelativePath } from '@git-averse/domain';

import { concatBytes, utf8 } from '../internal/bytes.js';

const pathChars = [
  ...Array.from('abcdefghijklmnopqrstuvwxyz0123456789'),
  ...Array.from('ABCXYZ._-+=,;!@#$%&()[]{}*?~^\'"\\`'),
  ' ',
  '\t',
  '\n',
  '\r',
  '\u0001',
  '\u007f',
  'é',
  'ñ',
  'ü',
  '日',
  '本',
  'ф',
  '😀',
];

const arbSegmentText: fc.Arbitrary<string> = fc
  .array(fc.constantFrom(...pathChars), { minLength: 1, maxLength: 10 })
  .map((cs) => cs.join(''))
  .filter((s) => s !== '.' && s !== '..');

const arbSegmentBytes: fc.Arbitrary<Uint8Array> = fc
  .array(
    fc.oneof(
      arbSegmentText.map(utf8),
      // Lone continuation bytes, overlong lead bytes and Latin-1 text: invalid UTF-8.
      fc.uint8Array({ minLength: 1, maxLength: 4 }).map((b) => b.map((x) => 0x80 | (x & 0x7f))),
    ),
    { minLength: 1, maxLength: 3 },
  )
  .map(concatBytes)
  .filter(
    (b) =>
      !(b.length === 1 && b[0] === 0x2e) && !(b.length === 2 && b[0] === 0x2e && b[1] === 0x2e),
  );

/** Options of {@link arbRepoRelativePath}. */
export interface RepoRelativePathArbOptions {
  /** Produce raw path bytes that may be invalid UTF-8 (the result is a `Uint8Array`). */
  readonly allowInvalidUtf8?: boolean;
  readonly maxDepth?: number;
}

/**
 * Repository-relative paths with spaces, TAB, LF, CR, quotes, backslashes, glob characters,
 * control characters, non-ASCII and astral characters; never `.`/`..` segments or NUL.
 * With `allowInvalidUtf8` the raw bytes are produced instead (possibly invalid UTF-8).
 */
export function arbRepoRelativePath(
  o?: RepoRelativePathArbOptions & { readonly allowInvalidUtf8?: false },
): fc.Arbitrary<RepoRelativePath>;
export function arbRepoRelativePath(
  o: RepoRelativePathArbOptions & { readonly allowInvalidUtf8: true },
): fc.Arbitrary<Uint8Array>;
export function arbRepoRelativePath(
  o: RepoRelativePathArbOptions = {},
): fc.Arbitrary<RepoRelativePath> | fc.Arbitrary<Uint8Array> {
  const maxLength = Math.max(1, o.maxDepth ?? 4);
  if (o.allowInvalidUtf8 === true) {
    return fc.array(arbSegmentBytes, { minLength: 1, maxLength }).map((segs) => {
      const parts: Uint8Array[] = [];
      segs.forEach((s, i) => {
        if (i > 0) parts.push(new Uint8Array([0x2f]));
        parts.push(s);
      });
      return concatBytes(parts);
    });
  }
  return (
    fc
      .array(arbSegmentText, { minLength: 1, maxLength })
      // Non-empty segments without '/', '.', '..' or NUL joined by '/': the RepoRelativePath invariant.
      .map((segs) => segs.join('/') as RepoRelativePath)
  );
}

/** Paths of plain ASCII names (`[a-z0-9_-]` segments), for tests that are not about quoting. */
export const arbSimplePath: fc.Arbitrary<RepoRelativePath> = fc
  .array(fc.stringMatching(/^[a-z0-9_-]{1,8}$/), { minLength: 1, maxLength: 3 })
  // ASCII segments without '/' or dots: a valid repository-relative path.
  .map((segs) => segs.join('/') as RepoRelativePath);

const escapes: Readonly<Record<number, string>> = {
  0x07: '\\a',
  0x08: '\\b',
  0x09: '\\t',
  0x0a: '\\n',
  0x0b: '\\v',
  0x0c: '\\f',
  0x0d: '\\r',
  0x22: '\\"',
  0x5c: '\\\\',
};

/** True when git (with the default `core.quotePath=true`) quotes a path with these bytes. */
export function needsCQuote(bytes: Uint8Array): boolean {
  return bytes.some((b) => b < 0x20 || b === 0x22 || b === 0x5c || b >= 0x7f);
}

/**
 * Quotes `path` like git's `quote_c_style` with `core.quotePath=true`: unchanged when no byte
 * needs quoting, otherwise wrapped in `"` with `\a \b \t \n \v \f \r \" \\` escapes and
 * three-digit octal for other control bytes, DEL and every byte ≥ 0x80.
 */
export function cquotePath(path: Uint8Array | string): string {
  const bytes = typeof path === 'string' ? utf8(path) : path;
  if (!needsCQuote(bytes)) return new TextDecoder().decode(bytes);
  let out = '"';
  for (const b of bytes) {
    const e = escapes[b];
    if (e !== undefined) out += e;
    else if (b < 0x20 || b >= 0x7f) out += `\\${b.toString(8).padStart(3, '0')}`;
    else out += String.fromCharCode(b);
  }
  return `${out}"`;
}
