import type { ConfigEntry } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { LF, NUL, splitBytes } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { decodeUtf8 } from '../internal/utf8.js';

const PARSER = 'config list';
const scopes: ReadonlySet<string> = new Set(['system', 'global', 'local', 'worktree', 'command']);

/** One `key LF value` (or bare `key`) token of `git config -z`. */
export function splitConfigToken(token: Uint8Array): { key: string; value: string } {
  const lf = token.indexOf(LF);
  if (lf < 0) return { key: decodeUtf8(token), value: '' };
  return { key: decodeUtf8(token.subarray(0, lf)), value: decodeUtf8(token.subarray(lf + 1)) };
}

/**
 * Parses `git config --list -z --show-scope --show-origin` (in that form: each entry is `scope
 * NUL origin NUL key LF value NUL`). A key without a value (`[core] bare`, boolean true) has an
 * empty `value`. Values may contain LF.
 *
 * @returns entries in git's order (later entries override earlier ones), or Err with ParseError
 *   for an unknown scope (git's `unknown`, e.g. for blob or stdin config, is not supported), an
 *   empty key, or an incomplete entry.
 */
export class ConfigListParser {
  parseAll(bytes: Uint8Array): Result<readonly ConfigEntry[]> {
    const tokens = splitBytes(bytes, NUL);
    if (bytes.length > 0 && bytes[bytes.length - 1] !== NUL) {
      return err(parseError(PARSER, 'output does not end with NUL'));
    }
    if (tokens.length % 3 !== 0)
      return err(parseError(PARSER, 'incomplete entry (field count mismatch)'));
    const out: ConfigEntry[] = [];
    for (let i = 0; i < tokens.length; i += 3) {
      const scope = decodeUtf8(tokens[i] ?? new Uint8Array(0));
      const origin = decodeUtf8(tokens[i + 1] ?? new Uint8Array(0));
      const { key, value } = splitConfigToken(tokens[i + 2] ?? new Uint8Array(0));
      if (!scopes.has(scope))
        return err(parseError(PARSER, 'unknown config scope', { record: i / 3, near: scope }));
      if (key === '') return err(parseError(PARSER, 'empty config key', { record: i / 3 }));
      // Checked against the scope list above.
      out.push({ key, value, scope: scope as ConfigEntry['scope'], origin });
    }
    return ok(out);
  }
}
