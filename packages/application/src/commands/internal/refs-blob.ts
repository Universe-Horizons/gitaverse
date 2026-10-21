/**
 * The packed refs blob of a snapshot: one line per ref, so `'all'` costs one object however many
 * refs exist.
 *
 * ```
 * # git-averse refs v1 all|list
 * <oid> <refname>
 * - <refname>          (list mode: the ref did not exist)
 * ```
 *
 * Ref names cannot contain spaces, control characters or newlines (check-ref-format), so the
 * format needs no quoting.
 */
import { parseOid, parseRefName } from '@git-averse/domain';
import { ok, type Result } from '@git-averse/kernel';

import { fail } from './support.js';

const header = '# git-averse refs v1';

/** Decoded content of a refs blob: ref name to object id, `null` when absent. */
export interface RefsContent {
  readonly mode: 'all' | 'list';
  readonly refs: Readonly<Record<string, string | null>>;
}

/** Renders a refs blob (refs sorted by name, so equal content gives an equal blob). */
export function encodeRefs(content: RefsContent): string {
  const lines = [`${header} ${content.mode}`];
  for (const name of Object.keys(content.refs).sort()) {
    const oid = content.refs[name];
    lines.push(oid === null || oid === undefined ? `- ${name}` : `${oid} ${name}`);
  }
  return `${lines.join('\n')}\n`;
}

/** Parses a refs blob; `ParseError` on anything unexpected. */
export function decodeRefs(text: string): Result<RefsContent> {
  const lines = text.split('\n');
  if (lines.at(-1) === '') lines.pop();
  const first = lines.shift();
  const mode = first === `${header} all` ? 'all' : first === `${header} list` ? 'list' : undefined;
  if (mode === undefined) {
    return fail('ParseError', 'snapshot.refsHeader', 'The snapshot refs blob has no valid header.');
  }
  const refs: Record<string, string | null> = {};
  for (const [i, line] of lines.entries()) {
    const space = line.indexOf(' ');
    const left = line.slice(0, space);
    const name = line.slice(space + 1);
    const bad = () =>
      fail<RefsContent>('ParseError', 'snapshot.refsLine', 'A snapshot refs line is invalid.', {
        line: i + 2,
      });
    if (space <= 0 || !parseRefName(name).ok) return bad();
    if (left === '-') {
      refs[name] = null;
      continue;
    }
    const oid = parseOid(left);
    if (!oid.ok) return bad();
    refs[name] = oid.value;
  }
  return ok({ mode, refs });
}
