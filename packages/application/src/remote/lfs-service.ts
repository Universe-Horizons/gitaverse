/**
 * `LfsService` (F-068 basics): whether Git LFS is configured and used, and which patterns the
 * root `.gitattributes` routes through LFS (track/untrack edit that file).
 *
 * `git lfs` itself (install, pull, prune, locks) cannot run yet: `lfs` is not in the
 * git-cli-exec subcommand allowlist (M-25 limitation). Clones can leave LFS pointers in place
 * with `CloneOptions.lfsSkipSmudge`.
 */
import { parseRepoRelativePath, joinRepoPath } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { remoteFail } from './internal/support.js';
import type { LfsStatus, RemotePort } from './ports.js';

/** The attributes `git lfs track` writes. */
export const lfsAttributes = 'filter=lfs diff=lfs merge=lfs -text';

const maxPatternLength = 1024;

/** Whether `pattern` can be written to `.gitattributes` as one unquoted token. */
export function isValidLfsPattern(pattern: string): boolean {
  if (pattern.length === 0 || pattern.length > maxPatternLength) return false;
  if (pattern.startsWith('#') || pattern.startsWith('!') || pattern.startsWith('"')) return false;
  // eslint-disable-next-line no-control-regex -- whitespace and control characters split tokens
  return !/[\s\x00-\x1f\x7f]/.test(pattern);
}

/** Whether an attributes line routes its pattern through LFS. */
function isLfsLine(tokens: readonly string[]): boolean {
  return tokens.slice(1).includes('filter=lfs');
}

function tokensOf(line: string): readonly string[] {
  return line
    .trim()
    .split(/\s+/)
    .filter((t) => t.length > 0);
}

/**
 * Adds LFS lines for `patterns` to `.gitattributes` text (patterns already routed through LFS
 * are skipped), keeping its line endings. Pure.
 */
export function addLfsPatterns(
  text: string,
  patterns: readonly string[],
): { readonly text: string; readonly added: readonly string[] } {
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  const present = new Set<string>();
  for (const line of text.split(/\r?\n/)) {
    const t = tokensOf(line);
    if (t[0] !== undefined && isLfsLine(t)) present.add(t[0]);
  }
  const added: string[] = [];
  let out = text;
  for (const p of patterns) {
    if (present.has(p)) continue;
    present.add(p);
    if (out.length > 0 && !out.endsWith('\n')) out += eol;
    out += `${p} ${lfsAttributes}${eol}`;
    added.push(p);
  }
  return { text: out, added };
}

/** Removes the LFS lines of `patterns` from `.gitattributes` text, keeping the rest. Pure. */
export function removeLfsPatterns(
  text: string,
  patterns: readonly string[],
): { readonly text: string; readonly removed: readonly string[] } {
  const wanted = new Set(patterns);
  const removed: string[] = [];
  // Split keeping each line's own ending so mixed files stay byte-identical elsewhere.
  const parts = text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  const kept = parts.filter((line) => {
    const t = tokensOf(line);
    const first = t[0];
    if (first !== undefined && wanted.has(first) && isLfsLine(t)) {
      if (!removed.includes(first)) removed.push(first);
      return false;
    }
    return true;
  });
  return { text: kept.join(''), removed };
}

/** Git LFS status and tracked patterns. */
export class LfsService {
  readonly #remote: RemotePort;
  readonly #fs: FileSystemPort;

  constructor(deps: { readonly remote: RemotePort; readonly fs: FileSystemPort }) {
    this.#remote = deps.remote;
    this.#fs = deps.fs;
  }

  /** Whether LFS is installed (filter configured) and used (root `.gitattributes`). */
  status(session: RepositorySession, o?: CallOptions): AsyncResult<LfsStatus> {
    return this.#remote.lfsStatus(session.info, o);
  }

  /**
   * Routes `patterns` through LFS in the root `.gitattributes` (created when missing), under
   * the repository write lock. Stage and commit the file to share it.
   *
   * @returns the patterns added; Err with `InvalidArgument` (bad pattern), `Unsupported` (bare).
   */
  track(
    session: RepositorySession,
    patterns: readonly string[],
    o?: CallOptions,
  ): AsyncResult<{ readonly added: readonly string[] }> {
    return this.#edit(session, patterns, o, (text) => {
      const r = addLfsPatterns(text, patterns);
      return { text: r.text, changed: r.added };
    }).then((r) => (r.ok ? ok({ added: r.value }) : r));
  }

  /** Removes the LFS lines of `patterns` from the root `.gitattributes`. */
  untrack(
    session: RepositorySession,
    patterns: readonly string[],
    o?: CallOptions,
  ): AsyncResult<{ readonly removed: readonly string[] }> {
    return this.#edit(session, patterns, o, (text) => {
      const r = removeLfsPatterns(text, patterns);
      return { text: r.text, changed: r.removed };
    }).then((r) => (r.ok ? ok({ removed: r.value }) : r));
  }

  async #edit(
    session: RepositorySession,
    patterns: readonly string[],
    o: CallOptions | undefined,
    change: (text: string) => { text: string; changed: readonly string[] },
  ): AsyncResult<readonly string[]> {
    if (patterns.length === 0) {
      return remoteFail('InvalidArgument', 'lfs.noPatterns', 'Give at least one pattern.');
    }
    for (const p of patterns) {
      if (!isValidLfsPattern(p)) {
        return remoteFail(
          'InvalidArgument',
          'lfs.invalidPattern',
          'This pattern cannot be tracked.',
          {
            pattern: p,
          },
        );
      }
    }
    const worktree = session.info.worktree;
    if (worktree === null) {
      return remoteFail('Unsupported', 'lfs.bare', 'A bare repository has no working tree.');
    }
    const rel = parseRepoRelativePath('.gitattributes');
    if (!rel.ok) return rel;
    const path = joinRepoPath(worktree, rel.value);
    return session.lock.write(
      async (): AsyncResult<readonly string[]> => {
        const existing = await this.#read(path, o);
        if (!existing.ok) return existing;
        const next = change(existing.value);
        if (next.changed.length === 0) return ok([]);
        const written = await this.#fs.writeFileAtomic(path, next.text, o);
        return written.ok ? ok(next.changed) : written;
      },
      {
        touches: ['worktree'],
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        ...(o?.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs }),
      },
    );
  }

  async #read(path: string, o: CallOptions | undefined): AsyncResult<string> {
    const r: Result<string> = await this.#fs.readText(path, o);
    if (r.ok) return r;
    return r.error.code === 'NotFound' ? ok('') : r;
  }
}
