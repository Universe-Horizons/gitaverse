import { isNullOid, type Worktree } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { NUL, splitBytes } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidValue, refNameValue, repoPathValue } from '../internal/values.js';

const PARSER = 'worktree list';

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

/**
 * Parses `git worktree list --porcelain -z` (git 2.36+): attribute tokens per worktree, each
 * worktree ended by an empty token. Paths and lock/prune reasons may contain LF. The first
 * entry is the main worktree. An unborn HEAD (all-zero id) has no `head`. Unknown attributes
 * are ignored (forward compatible).
 *
 * @returns the worktrees in git's order, or Err with ParseError for an entry that does not start
 *   with `worktree`, an invalid path, id or branch, or a missing final terminator.
 */
export class WorktreeListParser {
  parseAll(bytes: Uint8Array): Result<readonly Worktree[]> {
    if (bytes.length === 0) return ok([]);
    if (bytes.length < 2 || bytes[bytes.length - 1] !== NUL || bytes[bytes.length - 2] !== NUL) {
      return err(parseError(PARSER, 'output does not end with an empty record terminator'));
    }
    const out: Worktree[] = [];
    let current: Mutable<Worktree> | undefined;
    for (const token of splitBytes(bytes, NUL)) {
      const record = out.length;
      if (token.length === 0) {
        if (current === undefined)
          return err(parseError(PARSER, 'empty worktree entry', { record }));
        out.push(current);
        current = undefined;
        continue;
      }
      const text = decodeUtf8(token);
      const sp = text.indexOf(' ');
      const key = sp < 0 ? text : text.slice(0, sp);
      const value = sp < 0 ? undefined : text.slice(sp + 1);
      if (current === undefined) {
        if (key !== 'worktree' || value === undefined) {
          return err(
            parseError(PARSER, 'entry does not start with "worktree"', { record, near: text }),
          );
        }
        const path = repoPathValue(PARSER, value, record);
        if (!path.ok) return path;
        current = { path: path.value, isBare: false, isDetached: false, isMain: record === 0 };
        continue;
      }
      switch (key) {
        case 'HEAD': {
          const oid = oidValue(PARSER, value ?? '', record);
          if (!oid.ok) return oid;
          if (!isNullOid(oid.value)) current.head = oid.value;
          break;
        }
        case 'branch': {
          const ref = refNameValue(PARSER, value ?? '', record);
          if (!ref.ok) return ref;
          current.branch = ref.value;
          break;
        }
        case 'bare':
          current.isBare = true;
          break;
        case 'detached':
          current.isDetached = true;
          break;
        case 'locked':
          current.locked = value === undefined ? {} : { reason: value };
          break;
        case 'prunable':
          current.prunable = value === undefined ? {} : { reason: value };
          break;
        default:
          break;
      }
    }
    return ok(out);
  }
}
