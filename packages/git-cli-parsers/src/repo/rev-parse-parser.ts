import { parseRepoId, type HeadState, type RepositoryInfo } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { parseError } from '../internal/errors.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidValue, refNameValue, repoPathValue } from '../internal/values.js';

const PARSER = 'rev-parse';

/** Repository facts plus HEAD, as discovered by {@link RevParseParser}. */
export type DiscoveredRepository = RepositoryInfo & { readonly head: HeadState };

const bool = (s: string): boolean | undefined =>
  s === 'true' ? true : s === 'false' ? false : undefined;

function lines(bytes: Uint8Array): string[] {
  const text = decodeUtf8(bytes).replace(/\r\n/g, '\n');
  const out = text.split('\n');
  if (out[out.length - 1] === '') out.pop();
  return out;
}

/** `path` with the trailing `prefix` (`sub/dir/`, forward slashes) removed; native separators kept. */
function stripPrefix(path: string, prefix: string): string | undefined {
  const norm = path.replace(/\\/g, '/');
  let end = norm.length;
  while (end > 1 && norm[end - 1] === '/') end--;
  const p = prefix.replace(/\/+$/, '');
  if (p === '') return path.slice(0, end);
  const tail = `/${p}`;
  if (!norm.slice(0, end).endsWith(tail)) return undefined;
  const top = end - tail.length;
  return top === 0 ? path.slice(0, 1) : path.slice(0, top);
}

/**
 * Parses repository discovery output.
 *
 * `bytes` is the stdout of `git` with {@link RevParseParser.args} run in `path` (exit status 1
 * is expected for an unborn HEAD, when the last line is absent); `symbolicRef` is the stdout of
 * `git symbolic-ref -q HEAD` (empty, exit 1, when HEAD is detached). `git rev-parse
 * --show-toplevel` is not used because it fails in bare repositories; the worktree root is
 * `path` minus `--show-prefix` instead, so `path` must be the absolute directory the command
 * ran in. `id` is the URI-encoded common git directory (stable per repository, shared by its
 * linked worktrees).
 */
export class RevParseParser {
  /** The `git` argv (after global options) whose stdout {@link parseAll} expects. */
  static readonly args: readonly string[] = [
    'rev-parse',
    '--path-format=absolute',
    '--git-dir',
    '--git-common-dir',
    '--is-bare-repository',
    '--is-shallow-repository',
    '--show-object-format',
    '--is-inside-work-tree',
    '--show-prefix',
    '--verify',
    '-q',
    'HEAD',
  ];

  /** The `git` argv for the `symbolicRef` input. */
  static readonly symbolicRefArgs: readonly string[] = ['symbolic-ref', '-q', 'HEAD'];

  /**
   * @returns the repository and HEAD, or Err with ParseError when a line is missing or
   *   malformed, the object format is unknown, or `path` does not end with the reported
   *   prefix.
   */
  parseAll(bytes: Uint8Array, path: string, symbolicRef: Uint8Array): Result<DiscoveredRepository> {
    const l = lines(bytes);
    if (l.length < 7 || l.length > 8) {
      return err(parseError(PARSER, 'expected 7 or 8 lines', { near: decodeUtf8(bytes) }));
    }
    const [
      gitDirText = '',
      commonDirText = '',
      bareText = '',
      shallowText = '',
      format = '',
      insideText = '',
      prefix = '',
      headOid,
    ] = l;
    const gitDir = repoPathValue(PARSER, gitDirText);
    if (!gitDir.ok) return gitDir;
    const commonDir = repoPathValue(PARSER, commonDirText);
    if (!commonDir.ok) return commonDir;
    const isBare = bool(bareText);
    const isShallow = bool(shallowText);
    const inside = bool(insideText);
    if (isBare === undefined || isShallow === undefined || inside === undefined) {
      return err(
        parseError(PARSER, 'expected true or false', {
          near: `${bareText} ${shallowText} ${insideText}`,
        }),
      );
    }
    if (format !== 'sha1' && format !== 'sha256') {
      return err(parseError(PARSER, 'unknown object format', { near: format }));
    }
    let worktree: RepositoryInfo['worktree'] = null;
    if (inside) {
      const top = stripPrefix(path, prefix);
      if (top === undefined)
        return err(
          parseError(PARSER, 'path does not end with the reported prefix', { near: prefix }),
        );
      const w = repoPathValue(PARSER, top);
      if (!w.ok) return w;
      worktree = w.value;
    } else if (!isBare) {
      return err(
        parseError(PARSER, 'discovery must run inside the worktree of a non-bare repository'),
      );
    }
    const id = parseRepoId(encodeURIComponent(commonDir.value));
    if (!id.ok) return id;
    const head = headState(headOid, decodeUtf8(symbolicRef).trim());
    if (!head.ok) return head;
    return ok({
      id: id.value,
      worktree,
      gitDir: gitDir.value,
      commonDir: commonDir.value,
      isBare,
      isShallow,
      objectFormat: format,
      head: head.value,
    });
  }
}

function headState(oidText: string | undefined, symbolic: string): Result<HeadState> {
  let oid;
  if (oidText !== undefined) {
    const o = oidValue(PARSER, oidText);
    if (!o.ok) return o;
    oid = o.value;
  }
  if (symbolic === '') {
    if (oid === undefined) return err(parseError(PARSER, 'HEAD is neither a branch nor a commit'));
    return ok({ kind: 'detached', oid });
  }
  const ref = refNameValue(PARSER, symbolic);
  if (!ref.ok) return ref;
  return ok(
    oid === undefined
      ? { kind: 'unborn', ref: ref.value }
      : { kind: 'branch', ref: ref.value, oid },
  );
}
