import { isNullOid, parseRepoRelativePath, type Submodule } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { DQUOTE, LF, NUL, splitBytes } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidValue, relPathValue } from '../internal/values.js';
import { quotedLength, unquoteCPath } from '../text/c-quote.js';

import { splitConfigToken } from './config-list-parser.js';

const PARSER = 'submodule status';
const statusLine = /^([ +\-U])([0-9a-f]{40}|[0-9a-f]{64}) (.+)$/s;

interface Declared {
  readonly name: string;
  path?: string;
  url?: string;
}

function declaredSubmodules(config: Uint8Array): Declared[] {
  const byName = new Map<string, Declared>();
  for (const token of splitBytes(config, NUL)) {
    const { key, value } = splitConfigToken(token);
    // submodule.<name>.<var>; <name> may itself contain dots.
    if (!key.startsWith('submodule.')) continue;
    const last = key.lastIndexOf('.');
    if (last <= 'submodule.'.length) continue;
    const name = key.slice('submodule.'.length, last);
    const variable = key.slice(last + 1);
    const d = byName.get(name) ?? { name };
    byName.set(name, d);
    // Compare in normalised form (`lib/` and `lib` are the same submodule path).
    if (variable === 'path') d.path = normalized(value);
    else if (variable === 'url') d.url = value;
  }
  return [...byName.values()];
}

function normalized(path: string): string {
  const r = parseRepoRelativePath(path);
  return r.ok ? r.value : path;
}

/** The path of a status line remainder `path` or `path (describe)`, preferring declared paths. */
function statusPath(rest: string, known: readonly string[]): string {
  let best: string | undefined;
  for (const p of known) {
    if ((rest === p || rest.startsWith(`${p} (`)) && (best === undefined || p.length > best.length))
      best = p;
  }
  if (best !== undefined) return best;
  const m = / \([^()]*\)$/.exec(rest);
  return m === null ? rest : rest.slice(0, m.index);
}

/**
 * Parses `git submodule status` (one line per submodule: a state character, the commit, the
 * path and an optional `(describe)`) together with `git config -z --file .gitmodules --list`,
 * which supplies names and URLs and disambiguates paths containing spaces or parentheses.
 *
 * States: `-` uninitialized, `+` checked-out commit differs from the index (modified), `U`
 * merge conflict, space initialized; a submodule declared in `.gitmodules` without a status line
 * is `missing`. `head` is the commit of the status line (omitted when all zeros, as for
 * conflicts).
 *
 * @returns status entries in git's order followed by missing ones, or Err with ParseError for a
 *   malformed status line.
 */
export class SubmoduleStatusParser {
  parseAll(
    statusBytes: Uint8Array,
    gitmodulesConfigBytes: Uint8Array,
  ): Result<readonly Submodule[]> {
    const declared = declaredSubmodules(gitmodulesConfigBytes);
    const known = declared.flatMap((d) => (d.path === undefined ? [] : [d.path]));
    const out: Submodule[] = [];
    const seen = new Set<string>();
    let record = 0;
    for (const raw of splitBytes(statusBytes, LF)) {
      const lineBytes = raw[raw.length - 1] === 0x0d ? raw.subarray(0, -1) : raw;
      if (lineBytes.length === 0) continue;
      const text = decodeUtf8(lineBytes);
      const m = statusLine.exec(text);
      if (m === null)
        return err(parseError(PARSER, 'malformed status line', { record, near: text }));
      const [, flag = ' ', oidText = '', rest = ''] = m;
      // The state character and the hex id before the path are ASCII.
      const restBytes = lineBytes.subarray(2 + oidText.length);
      const quoted = restBytes[0] === DQUOTE ? quotedLength(restBytes) : -1;
      const pathText =
        quoted > 0 ? unquoteCPath(restBytes.subarray(0, quoted)).path : statusPath(rest, known);
      const path = relPathValue(PARSER, pathText, record);
      if (!path.ok) return path;
      const oid = oidValue(PARSER, oidText, record);
      if (!oid.ok) return oid;
      const d = declared.find((x) => x.path === path.value);
      seen.add(path.value);
      out.push({
        name: d?.name ?? path.value,
        path: path.value,
        ...(d?.url === undefined ? {} : { url: d.url }),
        ...(isNullOid(oid.value) ? {} : { head: oid.value }),
        state:
          flag === '-'
            ? 'uninitialized'
            : flag === '+'
              ? 'modified'
              : flag === 'U'
                ? 'conflict'
                : 'initialized',
      });
      record++;
    }
    for (const d of declared) {
      if (d.path === undefined || seen.has(d.path)) continue;
      const path = relPathValue(PARSER, d.path);
      if (!path.ok) return path;
      out.push({
        name: d.name,
        path: path.value,
        ...(d.url === undefined ? {} : { url: d.url }),
        state: 'missing',
      });
    }
    return ok(out);
  }
}
