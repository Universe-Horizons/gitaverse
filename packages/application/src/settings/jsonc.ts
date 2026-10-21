/**
 * A small JSONC reader for user-edited files (`keybindings.json`, theme files): `//` and
 * `/* *\/` comments, trailing commas and a leading BOM are accepted, everything else is strict JSON.
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';

/** Largest accepted input (UTF-16 code units); user files are small. */
export const MAX_JSONC_LENGTH = 1_048_576;

function parseError(what: string, reason: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.settings.jsonc',
      fallback: 'The {what} file is not valid JSON: {reason}',
      params: { what, reason },
    },
  });
}

/**
 * Removes comments and trailing commas, keeping string contents (and line structure of the
 * result irrelevant: positions are not preserved).
 *
 * @returns Err `ParseError` for an unterminated comment or string.
 */
export function stripJsonc(text: string, what: string): Result<string> {
  let out = '';
  let pendingComma = false;
  /** Last significant character emitted (a comma directly after `[`, `{` or `,` is never a trailing one). */
  let prev = '';
  let i = text.charCodeAt(0) === 0xfeff ? 1 : 0;
  const n = text.length;
  while (i < n) {
    const ch = text[i] ?? '';
    const next = text[i + 1];
    if (ch === '"') {
      if (pendingComma) {
        out += ',';
        pendingComma = false;
      }
      let j = i + 1;
      let closed = false;
      while (j < n) {
        const c = text[j] ?? '';
        if (c === '\\') {
          j += 2;
          continue;
        }
        if (c === '"') {
          closed = true;
          break;
        }
        j++;
      }
      if (!closed) return err(parseError(what, 'unterminated string'));
      out += text.slice(i, j + 1);
      prev = '"';
      i = j + 1;
      continue;
    }
    if (ch === '/' && next === '/') {
      let j = i + 2;
      while (j < n && text[j] !== '\n' && text[j] !== '\r') j++;
      i = j;
      continue;
    }
    if (ch === '/' && next === '*') {
      const end = text.indexOf('*/', i + 2);
      if (end === -1) return err(parseError(what, 'unterminated comment'));
      i = end + 2;
      out += ' ';
      continue;
    }
    if (ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r') {
      out += ch;
      i++;
      continue;
    }
    if (ch === ',') {
      if (pendingComma) out += ',';
      if (prev === '' || prev === '[' || prev === '{' || prev === ',' || prev === ':') {
        // Not a trailing comma: keep it so JSON.parse reports the error.
        out += ',';
        pendingComma = false;
        prev = ',';
      } else {
        pendingComma = true;
      }
      i++;
      continue;
    }
    if (pendingComma) {
      if (ch !== ']' && ch !== '}') out += ',';
      pendingComma = false;
    }
    out += ch;
    prev = ch;
    i++;
  }
  if (pendingComma) out += ',';
  return ok(out);
}

/**
 * Parses JSONC text.
 *
 * @param what a short name of the file for messages (`keybindings`, `theme`).
 * @returns Err `ParseError` (without echoing the content) when the text is not valid JSONC or
 * is larger than {@link MAX_JSONC_LENGTH}.
 */
export function parseJsonc(text: string, what: string): Result<unknown> {
  if (text.length > MAX_JSONC_LENGTH) return err(parseError(what, 'the file is too large'));
  const stripped = stripJsonc(text, what);
  if (!stripped.ok) return stripped;
  try {
    return ok(JSON.parse(stripped.value) as unknown); // JSON.parse yields unknown data; callers validate
  } catch (e: unknown) {
    const m = /position (\d+)/.exec(e instanceof Error ? e.message : '');
    return err(
      parseError(what, m?.[1] === undefined ? 'syntax error' : `syntax error at offset ${m[1]}`),
    );
  }
}
