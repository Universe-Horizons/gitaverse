/** A `Token: value` line of a commit message trailer block (git-interpret-trailers(1)). */
export interface Trailer {
  readonly token: string;
  /** The value; folded continuation lines are kept after a `\n` with their leading whitespace. */
  readonly value: string;
}

/** Result of {@link parseTrailers}. */
export interface ParsedTrailers {
  readonly trailers: Trailer[];
  /** The body without the trailer block and the blank lines that separated it. */
  readonly bodyWithoutTrailers: string;
}

/** Line breaks, captured so the kept part of a body can be re-assembled byte for byte. */
const lineBreak = /(\r\n|\n)/;
/** Blank per git's `is_blank_line` (ASCII `isspace` only; non-ASCII whitespace is content). */
const blankLine = /^[ \t\r\f\v]*$/;
const continuationLine = /^[ \t]+\S/;

function isTokenChar(code: number): boolean {
  return (
    (code >= 0x30 && code <= 0x39) || // 0-9
    (code >= 0x41 && code <= 0x5a) || // A-Z
    (code >= 0x61 && code <= 0x7a) || // a-z
    code === 0x2d // -
  );
}

/**
 * Splits `Token: value` like git's `find_separator`: a token of letters, digits and `-`
 * (starting with a letter or digit, stricter than git), optional spaces or tabs, then the `:`
 * separator. Returns `undefined` for any other line.
 */
function splitTrailerLine(text: string): { token: string; value: string } | undefined {
  if (text.charCodeAt(0) === 0x2d) return undefined;
  let i = 0;
  while (i < text.length && isTokenChar(text.charCodeAt(i))) i += 1;
  if (i === 0) return undefined;
  let j = i;
  while (text[j] === ' ' || text[j] === '\t') j += 1;
  if (text[j] !== ':') return undefined;
  return { token: text.slice(0, i), value: text.slice(j + 1).trim() };
}

/**
 * Splits trailers from a commit message body (the text after the subject).
 *
 * The trailer block is the last paragraph (text after the last blank line, trailing blank lines
 * ignored). It counts only when EVERY line is either `Token: value` (token: letters, digits,
 * `-`) or a continuation line (starts with whitespace, follows a trailer). This is stricter
 * than git's heuristic, which also accepts mixed blocks containing a known `Signed-off-by`
 * line; we never reinterpret prose as trailers. A trailer line directly below prose with no
 * blank line is therefore not a trailer. LF and CRLF are accepted; `bodyWithoutTrailers` is
 * always a prefix of `body` (line endings are preserved as they were); folded values use LF.
 *
 * @returns the trailers (empty when none) and the body without them (the input unchanged when
 *   there are no trailers).
 */
export function parseTrailers(body: string): ParsedTrailers {
  // Even indices hold lines, odd indices the line break that followed the preceding line.
  const parts = body.split(lineBreak);
  const lineCount = (parts.length + 1) / 2;
  const line = (i: number): string => parts[i * 2] ?? '';
  const isBlank = (i: number): boolean => blankLine.test(line(i));

  let end = lineCount;
  while (end > 0 && isBlank(end - 1)) end -= 1;
  let start = end;
  while (start > 0 && !isBlank(start - 1)) start -= 1;
  if (start === end) return { trailers: [], bodyWithoutTrailers: body };

  const trailers: { token: string; value: string }[] = [];
  for (let i = start; i < end; i += 1) {
    const text = line(i);
    const trailer = splitTrailerLine(text);
    if (trailer !== undefined) {
      trailers.push(trailer);
      continue;
    }
    const last = trailers[trailers.length - 1];
    if (last !== undefined && continuationLine.test(text)) {
      last.value = `${last.value}\n${text.trimEnd()}`;
      continue;
    }
    return { trailers: [], bodyWithoutTrailers: body };
  }

  let keep = start;
  while (keep > 0 && isBlank(keep - 1)) keep -= 1;
  // Lines 0..keep-1 with the breaks between them; the break after the last kept line is dropped.
  return { trailers, bodyWithoutTrailers: parts.slice(0, Math.max(0, keep * 2 - 1)).join('') };
}

/** Formats trailers as `Token: value` lines joined by `\n` (no trailing newline). Empty input gives `''`. */
export function formatTrailers(trailers: readonly Trailer[]): string {
  return trailers
    .map((t) => (t.value === '' ? `${t.token}:` : `${t.token}: ${t.value}`))
    .join('\n');
}
