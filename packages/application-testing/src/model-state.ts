/**
 * `ObservableState` derived from an in-memory scenario, for sessions without a real repository.
 */
import { createHash } from 'node:crypto';

import type { ObservableState } from '@git-averse/git-fixtures';
import type { ScenarioData } from '@git-averse/testing';

function blobOid(bytes: Uint8Array, format: 'sha1' | 'sha256'): string {
  return createHash(format)
    .update(`blob ${String(bytes.byteLength)}\0`)
    .update(bytes)
    .digest('hex');
}

/**
 * The same four facts a real repository reports: HEAD, refs, index entries and the hashes of
 * tracked worktree files. The index defaults to HEAD's files, the worktree to the index (as in
 * `ScenarioData`).
 */
export function observableStateOfScenario(data: ScenarioData): ObservableState {
  const format = data.repo.objectFormat;
  const refs: Record<string, string> = {};
  for (const r of data.refs) refs[r.name] = r.oid;
  const headRef = data.refs.find((r) => r.isHead);
  const head: ObservableState['head'] =
    headRef === undefined
      ? { kind: 'unborn' }
      : { kind: 'branch', ref: headRef.name, oid: headRef.oid };
  const headFiles = new Map<string, Uint8Array>();
  if (headRef !== undefined) {
    const prefix = `${headRef.oid}:`;
    for (const [key, bytes] of Object.entries(data.blobs)) {
      if (key.startsWith(prefix)) headFiles.set(key.slice(prefix.length), bytes);
    }
  }
  const indexFiles = data.index === undefined ? headFiles : new Map(Object.entries(data.index));
  const worktree =
    data.worktreeFiles === undefined ? indexFiles : new Map(Object.entries(data.worktreeFiles));
  // `modes` is keyed like the files it describes: `"<commit>:<path>"` for a commit's files
  // (the default index), a bare path for `index` entries.
  const modeOf = (path: string): string =>
    data.modes?.[path] ??
    (data.index === undefined && headRef !== undefined
      ? data.modes?.[`${headRef.oid}:${path}`]
      : undefined) ??
    '100644';
  const paths = [...indexFiles.keys()].sort();
  const index = paths.map((path) => {
    const bytes = indexFiles.get(path) ?? new Uint8Array();
    return `${modeOf(path)} ${blobOid(bytes, format)} 0\t${path}`;
  });
  const trackedHashes: Record<string, string> = {};
  for (const path of paths) {
    const bytes = worktree.get(path);
    if (bytes !== undefined) trackedHashes[path] = blobOid(bytes, format);
  }
  return { head, refs, index, trackedHashes };
}
