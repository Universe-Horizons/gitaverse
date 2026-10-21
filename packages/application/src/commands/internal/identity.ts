/**
 * Repository identity for journals: `realpath(commonDir)` until the first write, then the id
 * pinned in `<commonDir>/git-averse/id` (which survives moving the repository). The pinned id is
 * the hash of the realpath at that moment, so the journal's name does not change when it is pinned.
 */
import { joinRepoPath, parseRepoRelativePath, type RepositoryInfo } from '@git-averse/domain';
import { invariant, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import { isAbort, stableHash } from './support.js';

/** A pinned id: one document-name segment, so never `.`/`..` (the store rejects such names). */
const idPattern = /^(?!\.+$)[A-Za-z0-9._-]{1,128}$/;

const dirRel = parseRepoRelativePath('git-averse');
const fileRel = parseRepoRelativePath('git-averse/id');
invariant(dirRel.ok && fileRel.ok, 'identity paths are valid relative paths');
const rel = { dir: dirRel.value, file: fileRel.value };

function idFile(info: RepositoryInfo): { readonly dir: string; readonly file: string } {
  return {
    dir: joinRepoPath(info.commonDir, rel.dir),
    file: joinRepoPath(info.commonDir, rel.file),
  };
}

/** Normalises a path for hashing: forward slashes, no trailing slash, case-folded on Windows. */
export function normalizeForIdentity(path: string): string {
  const slashed = path.replace(/\\/g, '/').replace(/\/+$/, '');
  return /^[A-Za-z]:\//.test(slashed) || slashed.startsWith('//') ? slashed.toLowerCase() : slashed;
}

/** The identity derived from the real path of the common git dir. */
export async function derivedIdentity(
  fs: FileSystemPort,
  info: RepositoryInfo,
  o?: CallOptions,
): AsyncResult<string> {
  const real = await fs.realpath(info.commonDir, o);
  if (!real.ok && isAbort(real.error)) return real;
  const path = real.ok ? real.value : info.commonDir;
  return ok(`r-${stableHash(normalizeForIdentity(path))}`);
}

/** The pinned id when `<commonDir>/git-averse/id` exists and is valid, else the derived one. */
export async function readIdentity(
  fs: FileSystemPort,
  info: RepositoryInfo,
  o?: CallOptions,
): AsyncResult<string> {
  const pinned = await fs.readText(idFile(info).file, o);
  if (pinned.ok) {
    const id = pinned.value.trim();
    if (idPattern.test(id)) return ok(id);
  } else if (isAbort(pinned.error)) {
    return pinned;
  }
  return derivedIdentity(fs, info, o);
}

/**
 * Pins `identity` in `<commonDir>/git-averse/id` unless a valid id is already there. Called on
 * the first write operation only (opening a repository never writes into it).
 */
export async function pinIdentity(
  fs: FileSystemPort,
  info: RepositoryInfo,
  identity: string,
  o?: CallOptions,
): AsyncResult<void> {
  const { dir, file } = idFile(info);
  const existing = await fs.readText(file, o);
  if (existing.ok && idPattern.test(existing.value.trim())) return ok(undefined);
  if (!existing.ok && existing.error.code !== 'NotFound') return existing;
  const made = await fs.mkdirp(dir, o);
  if (!made.ok) return made;
  return fs.writeFileAtomic(file, `${identity}\n`, o);
}

/**
 * Key of the worktree inside a repository's journal: `main` for the main worktree, otherwise
 * the linked worktree's admin directory name (`.git/worktrees/<name>`, stable when the worktree
 * moves), hashed into the allowed document-name alphabet.
 */
export function worktreeKey(info: RepositoryInfo): string {
  const gitDir = normalizeForIdentity(info.gitDir);
  const commonDir = normalizeForIdentity(info.commonDir);
  if (gitDir === commonDir) return 'main';
  const name = gitDir.slice(gitDir.lastIndexOf('/') + 1);
  const safe = name
    .replace(/[^A-Za-z0-9._-]/g, '_')
    .replace(/^\.+/, '_')
    .slice(0, 64);
  return `wt-${safe}-${stableHash(name).slice(0, 8)}`;
}
