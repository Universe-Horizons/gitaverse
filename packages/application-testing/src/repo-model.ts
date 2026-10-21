/**
 * An `InMemoryReadModel` of a real fixture repository: its snapshot plus the file contents of
 * its commits (the snapshot carries no blobs), read with real git.
 */
import type { Repo } from '@git-averse/git-fixtures';
import { InMemoryReadModel, blobKey, scenarioFromSnapshot } from '@git-averse/testing';

/** Commits whose file contents are loaded into the model (larger histories keep HEAD's only). */
export const maxCommitsWithBlobs = 500;

interface TreeEntry {
  readonly mode: string;
  readonly oid: string;
  readonly path: string;
}

/** Blob entries of one tree (`ls-tree -r`); an empty list when the tree cannot be listed. */
async function treeEntries(repo: Repo, tree: string): Promise<readonly TreeEntry[]> {
  const r = await repo.git(['ls-tree', '-r', '-z', '--full-tree', tree], { expectFail: true });
  if (r.code !== 0) return [];
  const entries: TreeEntry[] = [];
  for (const record of new TextDecoder().decode(r.stdout).split('\0')) {
    const tab = record.indexOf('\t');
    if (tab < 0) continue;
    const [mode = '', type = '', oid = ''] = record.slice(0, tab).split(' ');
    if (type === 'blob') entries.push({ mode, oid, path: record.slice(tab + 1) });
  }
  return entries;
}

/**
 * File contents (`"<commit>:<path>"` -> bytes, plus non-default modes) of the given commits.
 * `ScenarioData.blobs` must list every file of a commit, so each commit's tree is listed once
 * (commits sharing a tree share the listing) and each blob is read once.
 */
async function blobsOf(
  repo: Repo,
  commits: readonly { readonly oid: string; readonly tree: string }[],
): Promise<{ blobs: Record<string, Uint8Array>; modes: Record<string, string> }> {
  const blobs: Record<string, Uint8Array> = {};
  const modes: Record<string, string> = {};
  const byTree = new Map<string, readonly TreeEntry[]>();
  const byOid = new Map<string, Uint8Array>();
  for (const commit of commits) {
    let entries = byTree.get(commit.tree);
    if (entries === undefined) {
      entries = await treeEntries(repo, commit.tree);
      byTree.set(commit.tree, entries);
    }
    for (const entry of entries) {
      let bytes = byOid.get(entry.oid);
      if (bytes === undefined) {
        bytes = (await repo.git(['cat-file', 'blob', entry.oid])).stdout;
        byOid.set(entry.oid, bytes);
      }
      const key = blobKey(commit.oid, entry.path);
      blobs[key] = bytes;
      if (entry.mode !== '100644') modes[key] = entry.mode;
    }
  }
  return { blobs, modes };
}

/**
 * Snapshots `repo` into an `InMemoryReadModel` with the file contents of every commit (HEAD's
 * only beyond {@link maxCommitsWithBlobs} commits). The model's `RepositoryInfo` is the
 * snapshot's default (`id` `fixture:<commonDir>`, real paths).
 */
export async function readModelOfRepo(repo: Repo): Promise<InMemoryReadModel> {
  const snapshot = await repo.snapshot();
  const headOid = snapshot.state.head.oid;
  const wanted =
    snapshot.commits.length <= maxCommitsWithBlobs
      ? snapshot.commits
      : snapshot.commits.filter((c) => c.oid === headOid);
  const { blobs, modes } = await blobsOf(repo, wanted);
  const data = scenarioFromSnapshot(snapshot, repo, { blobs });
  return new InMemoryReadModel(Object.keys(modes).length === 0 ? data : { ...data, modes });
}
