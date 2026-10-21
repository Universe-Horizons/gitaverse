/**
 * Per-file fingerprints: what lets the refresh scheduler recognise the late watcher echo of a
 * change it has already refreshed (architecture.md §9.4: fingerprints, not timers).
 *
 * A fingerprint maps a file's comparison key to what was observed: `-` (missing), `d:<mtime>`
 * (directory), `c:<hash>` (content of a small file: HEAD, loose refs, state files, so coarse
 * mtime resolution cannot hide a change) or `s:<mtime>:<size>` (stat of a large file such as
 * the index or packed-refs).
 */
import {
  joinRepoPath,
  parseRefName,
  parseRepoRelativePath,
  type ChangeArea,
  type RefName,
  type RepoPath,
  type RepositoryInfo,
} from '@git-averse/domain';
import type { CallOptions } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import { pathKey } from './paths.js';

/** Comparison key → observed value. */
export type Fingerprint = ReadonlyMap<string, string>;

/** Files up to this size are fingerprinted by content. */
export const contentFingerprintMaxBytes = 4096;

/** Upper bound of remembered entries; beyond it the memory is reset (only costs a refresh). */
export const maxRememberedEntries = 4096;

/** `HEAD` is UTF-8 (branch names may be non-ASCII); invalid bytes become U+FFFD, never a throw. */
const utf8 = new TextDecoder('utf-8', { ignoreBOM: true });

/** A git-dir file that is fingerprinted when its areas are refreshed. */
export interface WatchedFile {
  readonly path: string;
  readonly areas: readonly ChangeArea[];
}

/**
 * The files whose state identifies the refs/HEAD/index state: HEAD, the index, packed-refs, the
 * reftable list, the loose ref HEAD points at and the loose `refs`.
 */
export function baseFiles(
  info: RepositoryInfo,
  headTarget: RefName | null | undefined,
  refs: Iterable<RefName>,
): readonly WatchedFile[] {
  const files: WatchedFile[] = [
    { path: join(info.gitDir, 'HEAD'), areas: ['head'] },
    { path: indexPath(info), areas: ['index'] },
    { path: join(info.commonDir, 'packed-refs'), areas: ['refs'] },
    { path: join(info.commonDir, 'reftable/tables.list'), areas: ['refs'] },
  ];
  const seen = new Set<string>();
  const addRef = (ref: RefName, areas: readonly ChangeArea[]): void => {
    if (seen.has(ref)) return;
    seen.add(ref);
    files.push({ path: refPath(info, ref), areas });
  };
  if (headTarget !== null && headTarget !== undefined) addRef(headTarget, ['refs', 'head']);
  for (const ref of refs) addRef(ref, ref === 'refs/stash' ? ['stash', 'refs'] : ['refs']);
  return files;
}

/**
 * Reads the fingerprint of `paths`.
 *
 * @returns `undefined` when a file could not be inspected (an I/O error other than "missing"):
 *   the caller must then treat the change as real.
 */
export async function fingerprintPaths(
  fs: FileSystemPort,
  paths: Iterable<string>,
  o?: CallOptions,
): Promise<Fingerprint | undefined> {
  const unique = new Map<string, string>();
  for (const p of paths) unique.set(pathKey(p), p);
  const entries = await Promise.all(
    [...unique].map(async ([key, path]) => {
      const value = await observe(fs, path, o);
      return value === undefined ? undefined : ([key, value] as const);
    }),
  );
  const out = new Map<string, string>();
  for (const e of entries) {
    if (e === undefined) return undefined;
    out.set(e[0], e[1]);
  }
  return out;
}

/** Whether every entry of `current` was already observed with the same value. */
export function isKnown(current: Fingerprint, remembered: Fingerprint): boolean {
  for (const [key, value] of current) {
    if (remembered.get(key) !== value) return false;
  }
  return true;
}

/** Adds `current` to `remembered`, resetting it first when it grew too large. */
export function remember(remembered: Map<string, string>, current: Fingerprint): void {
  if (remembered.size + current.size > maxRememberedEntries) remembered.clear();
  for (const [key, value] of current) remembered.set(key, value);
}

/** Native path of the worktree's index. */
export function indexPath(info: RepositoryInfo): string {
  return join(info.gitDir, 'index');
}

/** Native path of a loose ref: per-worktree refs live in the git dir, the rest in common. */
export function refPath(info: RepositoryInfo, ref: RefName): string {
  const perWorktree = ref.startsWith('refs/bisect/') || ref.startsWith('refs/worktree/');
  return join(perWorktree ? info.gitDir : info.commonDir, ref);
}

/**
 * Reads `HEAD` of the git dir: the branch it points at, `null` when detached (or not a valid
 * branch, e.g. the reftable stub `refs/heads/.invalid`), `undefined` when unreadable.
 */
export async function readHeadTarget(
  fs: FileSystemPort,
  info: RepositoryInfo,
  o?: CallOptions,
): Promise<RefName | null | undefined> {
  const r = await fs.readFile(join(info.gitDir, 'HEAD'), o);
  if (!r.ok) return undefined;
  const text = utf8.decode(r.value).trim();
  if (!text.startsWith('ref:')) return null;
  const name = parseRefName(text.slice(4).trim());
  return name.ok ? name.value : null;
}

async function observe(
  fs: FileSystemPort,
  path: string,
  o: CallOptions | undefined,
): Promise<string | undefined> {
  const st = await fs.stat(path, o);
  if (!st.ok) return st.error.code === 'NotFound' ? '-' : undefined;
  const s = st.value;
  if (s === null) return '-';
  if (s.kind === 'directory') return `d:${String(s.mtimeMs)}`;
  if (s.size > contentFingerprintMaxBytes) return `s:${String(s.mtimeMs)}:${String(s.size)}`;
  const content = await fs.readFile(path, o);
  if (content.ok) return `c:${hashBytes(content.value)}`;
  // Deleted between stat and read.
  return content.error.code === 'NotFound' ? '-' : undefined;
}

/**
 * 32-bit FNV-1a plus the length. Two different contents of equal length collide with
 * probability 2^-32; a collision would hide one change until the next one.
 */
export function hashBytes(bytes: Uint8Array): string {
  let h = 0x811c9dc5;
  for (const b of bytes) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return `${h.toString(16)}:${String(bytes.length)}`;
}

function join(base: RepoPath, rel: string): string {
  const parsed = parseRepoRelativePath(rel);
  // Callers pass fixed names and validated ref names, which are valid relative paths.
  return parsed.ok ? joinRepoPath(base, parsed.value) : `${base}/${rel}`;
}
