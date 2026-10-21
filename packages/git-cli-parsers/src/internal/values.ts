import {
  parseOid,
  parseRefName,
  parseRepoPath,
  parseRepoRelativePath,
  type Oid,
  type RefName,
  type RepoPath,
  type RepoRelativePath,
} from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { parseError } from './errors.js';

/**
 * Validated conversions of git output fields to domain values. A value git printed that does
 * not satisfy the domain invariant is a ParseError of the parser (not an InvalidArgument of the
 * caller).
 */

export function oidValue(parser: string, text: string, record?: number): Result<Oid> {
  const r = parseOid(text);
  if (r.ok) return r;
  return err(
    parseError(parser, 'invalid object id', {
      near: text,
      ...(record === undefined ? {} : { record }),
    }),
  );
}

/** A space separated OID list (`%P`); empty text is an empty list. */
export function oidListValue(parser: string, text: string, record?: number): Result<Oid[]> {
  if (text === '') return ok([]);
  const out: Oid[] = [];
  for (const part of text.split(' ')) {
    const r = oidValue(parser, part, record);
    if (!r.ok) return r;
    out.push(r.value);
  }
  return ok(out);
}

export function refNameValue(parser: string, text: string, record?: number): Result<RefName> {
  const r = parseRefName(text);
  if (r.ok) return r;
  return err(
    parseError(parser, 'invalid ref name', {
      near: text,
      ...(record === undefined ? {} : { record }),
    }),
  );
}

export function relPathValue(
  parser: string,
  text: string,
  record?: number,
): Result<RepoRelativePath> {
  const r = parseRepoRelativePath(text);
  if (r.ok) return r;
  return err(
    parseError(parser, 'invalid repository path', {
      near: text,
      ...(record === undefined ? {} : { record }),
    }),
  );
}

export function repoPathValue(parser: string, text: string, record?: number): Result<RepoPath> {
  const r = parseRepoPath(text);
  if (r.ok) return r;
  return err(
    parseError(parser, 'invalid absolute path', {
      near: text,
      ...(record === undefined ? {} : { record }),
    }),
  );
}
